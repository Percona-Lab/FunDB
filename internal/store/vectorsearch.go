package store

import (
	"bytes"
	"errors"
	"log/slog"
	"math"
	"slices"
	"sync"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/vector"
)

// VectorSearch asks for the rows whose vectors are nearest to another one.
type VectorSearch struct {
	Table *Table
	Index *Index
	// Query is the vector, as it is stored, with as many dimensions as those in the index.
	Query string
	// Want is how many rows to find.
	Want int
	// Recall is the part of the nearest rows that should be among them, on average.
	// With 1 the search reads all clusters and finds all.
	Recall float64
	// Within is the square of the largest distance that counts: twice the cosine distance
	// if the index is about that.
	Within float64
	// Most is how many rows it may read. Beyond that it gives up.
	Most int
	// Columns marks the columns that the rows need to have, nil for all.
	Columns []bool
	// Keep tells whether a row counts, nil if all do.
	Keep func(Row) (bool, error)
	// Check is called now and then, and ends the search with an error.
	Check func() error
	// Grow is told how many bytes of memory it takes.
	Grow func(int) error
}

// VectorResult has the rows, the nearest one first.
type VectorResult struct {
	Rows []Row
	// GaveUp tells that it takes too many rows. There are none then.
	GaveUp bool
	// Clusters, Entries and Read are how many of them the search has read.
	Clusters, Entries, Read int
}

// CanSearch tells whether a search for a vector makes sense: with none, or in the
// wrong number of dimensions, no row has a distance to it.
func (t *Table) CanSearch(ix *Index, query string) bool {
	return len(query) == 4*t.Columns[ix.Columns[0]].Length &&
		(!ix.Vector.Cosine || slices.ContainsFunc(vector.Decode(query), func(x float32) bool { return x != 0 }))
}

// candidate is a row in a cluster that was read.
type candidate struct {
	least  float64 // that the square of its distance can be
	pk     []byte
	square float64 // once the row is read
	from   float64 // the square of the distance between the query and the centre of its cluster
	row    Row
}

type vectorSearch struct {
	*VectorSearch
	tx    *Txn
	x     *clusters
	view  fdb.Snapshot
	seen  map[string]bool // rows that were read, or are not to be
	wait  []candidate     // not read, the most promising ones first
	best  []candidate     // at most Want, the nearest one first
	near  []float64       // squares of the shortest distances to any rows, sorted
	res   *VectorResult
	order []ranked
	reach float64 // see enough; 0 for what the index has learned
}

// ranked is a cluster and the square of the distance to its centre.
type ranked struct {
	*cluster
	square float64
}

// firstClusters is how many clusters a search reads before it knows how far away the
// nearest rows are. These reads run at once, so more of them would hardly save time.
const firstClusters = 6

// certain makes the bounds of estimates so wide (six standard deviations) that no row is
// missed, for searches that have to find all.
const certain = 3.2

// SearchVectors finds the nearest rows.
func (t *Txn) SearchVectors(o *VectorSearch) (*VectorResult, error) {
	s, err := t.searchVectors(o, 0)
	if err != nil {
		return nil, err
	}
	if !s.res.GaveUp {
		for _, c := range s.best {
			s.res.Rows = append(s.res.Rows, c.row)
		}
	}
	t.usePart(o.Table, o.Index).read.Add(int64(s.res.Entries))
	return s.res, nil
}

func (t *Txn) searchVectors(o *VectorSearch, reach float64) (*vectorSearch, error) {
	t.use(o.Table)
	view, err := t.view(o.Table, false)
	if err != nil {
		return nil, err
	}
	s := &vectorSearch{VectorSearch: o, tx: t, x: t.db.clustersOf(o.Table, o.Index), view: view, seen: map[string]bool{}, res: &VectorResult{}, reach: reach}
	list, err := s.x.at(view, o.Index)
	if err != nil {
		return nil, err
	}
	turned := s.x.turned(o.Query)
	for _, c := range list.all {
		r := ranked{c, 0}
		if c.centre != nil {
			r.square = float64(vector.Square(turned, c.centre))
		} else {
			r.square = -1 // the first cluster of all: it can have anything
		}
		s.order = append(s.order, r)
	}
	slices.SortFunc(s.order, func(a, b ranked) int { return compareFloat(float32(a.square), float32(b.square)) })
	if t.dirty {
		if err := s.own(); err != nil {
			return nil, err
		}
	}
	if s.x.cosine {
		s.order = slices.Insert(s.order, 0, ranked{&cluster{id: zeroCluster}, -1})
	}
	for at, n := 0, firstClusters; at < len(s.order); {
		n = min(n, len(s.order)-at)
		if err := s.clusters(turned, s.order[at:at+n]); err != nil {
			return nil, err
		}
		at += n
		if err := s.rows(); err != nil {
			return nil, err
		}
		if s.res.GaveUp {
			return s, nil
		}
		if math.IsInf(s.farthest(), 1) {
			n = at // twice as many in total
			continue
		}
		// What was found so far tells more and more exactly how far the search has to go.
		if n = min(s.enough()-at, 3*at); n <= 0 {
			break
		}
	}
	if s.reach == 0 {
		s.x.search(s)
	}
	return s, nil
}

// own looks at the rows that this transaction has written.
func (s *vectorSearch) own() error {
	prefix := s.Index.vectorKey("n")
	kvs, err := s.view.GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	if err != nil {
		return err
	}
	for _, kv := range kvs {
		pk := kv.Key[len(prefix):]
		if len(kv.Value) == 0 {
			s.seen[string(pk)] = true
		} else {
			s.wait = append(s.wait, candidate{least: math.Inf(-1), pk: pk})
		}
	}
	return s.Grow(len(kvs) * 80)
}

// clusters reads clusters and notes the rows in them that may be near enough.
func (s *vectorSearch) clusters(turned []float32, list []ranked) error {
	prefixes := make([]fdb.Key, len(list))
	reads := make([]fdb.RangeResult, len(list))
	for i, c := range list {
		prefixes[i] = s.Index.vectorKey("e", c.id)
		reads[i] = s.view.GetRange(prefixRange(prefixes[i]), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll})
	}
	s.tx.countRequests(int64(len(list)))
	var q vector.Query
	length := math.Sqrt(float64(vector.Dot(turned, turned)))
	most := s.farthest()
	var look []int64
	for i, c := range list {
		kvs, err := reads[i].GetSliceWithError()
		if err != nil {
			return err
		}
		if len(kvs) == 0 {
			continue
		}
		q.Prepare(turned, c.centre)
		size, before := 0, len(s.wait)
		for _, kv := range kvs {
			size += len(kv.Key) + len(kv.Value)
			least := math.Inf(-1)
			if c.id != zeroCluster {
				if len(kv.Value) != s.x.turn.CodeSize() {
					return errCorruptRow
				}
				square, margin := q.Estimate(kv.Value)
				if s.Recall >= 1 {
					margin *= certain
				}
				// Turned vectors are a bit off, in proportion to how long they are.
				least = square - margin - 1e-6*length*(math.Sqrt(max(square, 0))+1e-6*length)
			}
			if least <= most {
				s.wait = append(s.wait, candidate{least: least, pk: kv.Key[len(prefixes[i]):], from: c.square})
			}
		}
		s.res.Clusters++
		s.res.Entries += len(kvs)
		s.tx.countRows(int64(len(kvs)), int64(size))
		if err := s.Grow((len(s.wait) - before) * 72); err != nil {
			return err
		}
		if len(kvs) > LargestCluster && c.closed == 0 && c.id != zeroCluster {
			look = append(look, c.id)
		}
	}
	s.x.look(look...)
	if err := s.Check(); err != nil {
		return err
	}
	slices.SortFunc(s.wait, func(a, b candidate) int {
		if c := compareFloat(float32(a.least), float32(b.least)); c != 0 {
			return c
		}
		return bytes.Compare(a.pk, b.pk)
	})
	return nil
}

// farthest returns the square of the distance beyond which rows do not count any more.
func (s *vectorSearch) farthest() float64 {
	if len(s.best) < s.Want {
		return s.Within
	}
	return min(s.best[len(s.best)-1].square, s.Within)
}

// nearer orders rows by distance, and by primary key if that is the same.
func nearer(a, b candidate) int {
	switch {
	case a.square < b.square:
		return -1
	case a.square > b.square:
		return 1
	}
	return bytes.Compare(a.pk, b.pk)
}

// rows reads those rows that can be nearer than what was found so far.
func (s *vectorSearch) rows() error {
	for n := max(2*s.Want, 16); len(s.wait) > 0 && s.wait[0].least <= s.farthest(); n = min(2*n, readAhead) {
		var part []candidate
		var keys []fdb.Key
		for len(part) < n && len(s.wait) > 0 && s.wait[0].least <= s.farthest() {
			c := s.wait[0]
			if s.wait = s.wait[1:]; !s.seen[string(c.pk)] {
				s.seen[string(c.pk)] = true
				part, keys = append(part, c), append(keys, withKey(s.Table.rowPrefix, c.pk))
			}
		}
		if s.res.Read += len(part); s.res.Read > s.Most {
			s.res.GaveUp = true
			return nil
		}
		rows, err := s.tx.rowsAt(s.view, s.Table, keys, s.Columns)
		if err != nil {
			return err
		}
		if err := s.Check(); err != nil {
			return err
		}
		for i, row := range rows {
			if row == nil {
				continue // the entry was left behind
			}
			c := part[i]
			c.row, c.square = row, s.exact(row)
			if at, _ := slices.BinarySearch(s.near, c.square); at < 32 {
				s.near = slices.Insert(s.near, at, c.square)
				s.near = s.near[:min(len(s.near), 32)]
			}
			if c.square > s.farthest() || len(s.best) == s.Want && nearer(s.best[len(s.best)-1], c) < 0 {
				continue
			}
			if s.Keep != nil {
				if ok, err := s.Keep(row); err != nil {
					return err
				} else if !ok {
					continue
				}
			}
			at, _ := slices.BinarySearchFunc(s.best, c, nearer)
			s.best = slices.Insert(s.best, at, c)
			s.best = s.best[:min(len(s.best), s.Want)]
		}
	}
	return nil
}

// exact returns the square of the distance of a row, in the space of the index.
func (s *vectorSearch) exact(row Row) float64 {
	sums := vector.SumsOf(row[s.Index.Columns[0]].S, s.Query)
	if !s.x.cosine {
		return sums.Square
	}
	c, ok := sums.Cosine()
	if !ok {
		return -1 // NULL comes first
	}
	return 2 * c // of vectors with the length 1
}

// enough returns how many of the clusters are likely to have the part of the nearest rows
// that is asked for. These are the ones whose centres are not much farther away than the
// nearest centre, compared to how far away the rows are that were found.
func (s *vectorSearch) enough() int {
	if s.Recall >= 1 {
		return len(s.order)
	}
	first := max(slices.IndexFunc(s.order, func(c ranked) bool { return c.square >= 0 }), 0)
	reach := s.reach
	if reach == 0 {
		reach = s.x.lessons.reach(s.Recall, s.dimensions())
	}
	most := math.Sqrt(max(s.order[first].square, 0)) + reach*math.Sqrt(max(s.farthest(), 0))
	n, _ := slices.BinarySearchFunc(s.order, most*most, func(c ranked, most float64) int {
		if c.square <= most {
			return -1
		}
		return 1
	})
	return max(n, first+1)
}

// dimensions estimates how many dimensions the data really has around the query, from how
// fast the number of rows grows with the distance (Levina and Bickel, 2004).
func (s *vectorSearch) dimensions() float64 {
	all := float64(s.x.dims)
	if len(s.near) < 8 {
		return all
	}
	last := s.near[len(s.near)-1]
	sum, n := 0.0, 0
	for _, x := range s.near[:len(s.near)-1] {
		if x > 0 && last > 0 {
			sum += math.Log(last/x) / 2
			n++
		}
	}
	if sum == 0 || n < 4 {
		return all
	}
	return max(1, min(all, float64(n)/sum))
}

// lessons are what an index has learned about how far searches have to go. Now and then it
// repeats one in the background and goes much farther, to see where the nearest rows are.
type lessons struct {
	mu      sync.Mutex
	reaches []float64 // that some of the nearest rows needed, the last ones
	next    int       // to replace
	read    int64     // entries that searches have read
	spent   int64     // entries that were read to learn
	busy    bool
	dims    float64 // see dimensions; an average
}

const (
	// manyLessons is how many rows it remembers.
	manyLessons = 2048
	// learning costs at most one part of so many of all reads.
	learningShare = 20
)

// usual has how far searches had to go for a recall, times the number of dimensions. This
// was much the same in collections of images and of words, with 100 thousand and 1 million
// vectors.
var usual = []struct{ recall, reach float64 }{{0, 0.5}, {0.8, 3.4}, {0.9, 4.3}, {0.95, 5.2}, {0.99, 7}, {1, 12}}

// reach returns that for an index, as a multiple of the distance of the farthest row that
// is wanted.
func (l *lessons) reach(recall, dims float64) float64 {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.dims != 0 {
		dims = l.dims
	}
	i := 1
	for usual[i].recall < recall {
		i++
	}
	a, b := usual[i-1], usual[i]
	guess := (a.reach + (b.reach-a.reach)*(recall-a.recall)/(b.recall-a.recall)) / dims
	n := len(l.reaches)
	if n == 0 {
		return guess
	}
	sorted := slices.Sorted(slices.Values(l.reaches))
	seen := sorted[min(int(math.Ceil(recall*float64(n))), n-1)]
	// How sure that is depends on how many rows there were beyond it.
	trust := float64(n) * (1 - recall) / (float64(n)*(1-recall) + 8)
	return trust*seen + (1-trust)*guess
}

// search takes note of one, and may learn from it.
func (x *clusters) search(s *vectorSearch) {
	l := &x.lessons
	dims := s.dimensions()
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.read += int64(s.res.Entries); l.dims == 0 {
		l.dims = dims
	}
	l.dims += (dims - l.dims) / 64
	if l.busy || l.spent*learningShare > l.read || len(s.order) < 4*firstClusters || s.Want > 100 || s.Recall >= 1 {
		return
	}
	l.busy = true
	query, want := s.Query, s.Want
	go func() {
		err := x.learn(query, want)
		if err != nil && !errors.Is(err, errIndexGone) && !errors.Is(err, errNotYet) && !errors.Is(err, ErrSnapshotLost) {
			slog.Warn("cannot learn from a search", "table", x.table, "index", x.index, "error", err)
		}
		l.mu.Lock()
		l.busy = false
		l.mu.Unlock()
	}()
}

// learn repeats a search and goes farther.
func (x *clusters) learn(query string, want int) error {
	return x.db.update(func(t *Txn) error {
		t.Unlogged = true
		tab, ix, err := x.definition(t)
		if err != nil {
			return err
		}
		columns := make([]bool, len(tab.Columns))
		columns[x.column] = true
		s, err := t.searchVectors(&VectorSearch{Table: tab, Index: ix, Query: query, Want: want, Recall: 0.99, Within: math.Inf(1), Most: math.MaxInt, Columns: columns,
			Check: func() error { return nil }, Grow: func(int) error { return nil }}, 1.5*x.lessons.reach(0.99, float64(x.dims)))
		if err != nil {
			return err
		}
		l := &x.lessons
		l.mu.Lock()
		defer l.mu.Unlock()
		l.spent += int64(s.res.Entries)
		radius := math.Sqrt(s.farthest())
		if len(s.best) < want || radius == 0 {
			return nil
		}
		first := math.Sqrt(max(s.order[max(slices.IndexFunc(s.order, func(c ranked) bool { return c.square >= 0 }), 0)].square, 0))
		for _, c := range s.best {
			reach := max(math.Sqrt(max(c.from, 0))-first, 0) / radius
			if len(l.reaches) < manyLessons {
				l.reaches = append(l.reaches, reach)
			} else {
				l.reaches[l.next%manyLessons] = reach
				l.next++
			}
		}
		return nil
	})
}
