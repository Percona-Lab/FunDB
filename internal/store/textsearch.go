package store

import (
	"bytes"
	"cmp"
	"encoding/binary"
	"math"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// This file finds the rows for MATCH ... AGAINST. The entries of each word are read at
// once, long lists in many pieces, and combined in memory. They are sorted by primary
// key, so that takes one pass over each list.

// posting is one row in the list of a word.
type posting struct {
	key    string // primary key
	n      int    // how often the word is in the row
	places []byte // where, if that is needed
}

// wordSet is a set of numbers of terms.
type wordSet struct {
	low  uint64
	more []uint64
}

func (s *wordSet) add(i int) {
	if i < 64 {
		s.low |= 1 << i
		return
	}
	for len(s.more) < i/64 {
		s.more = append(s.more, 0)
	}
	s.more[i/64-1] |= 1 << (i % 64)
}

func (s *wordSet) has(i int) bool {
	if i < 64 {
		return s.low&(1<<i) != 0
	}
	return i/64 <= len(s.more) && s.more[i/64-1]&(1<<(i%64)) != 0
}

func (s *wordSet) join(o wordSet) {
	s.low |= o.low
	for i, w := range o.more {
		if i == len(s.more) {
			s.more = append(s.more, 0)
		}
		s.more[i] |= w
	}
}

// textRow is a row that fulfils a part of a query, with the words in it that count for
// its rank, and what the operators > and < add to that.
type textRow struct {
	key   string
	words wordSet
	extra float32
}

// TextResult has the rows that a search found.
type TextResult struct {
	keys  []string // primary keys, sorted
	ranks []float32
	once  sync.Once
	order []int32
}

// Len returns the number of rows.
func (r *TextResult) Len() int { return len(r.keys) }

// Rank returns the relevance of a row, 0 if the search did not find it.
func (r *TextResult) Rank(t *Table, row Row) float64 {
	if i, found := slices.BinarySearch(r.keys, string(packValues(nil, row, t.PrimaryKey))); found {
		return float64(r.ranks[i])
	}
	return 0
}

// KeyInOrder returns the key of the n-th row by primary key.
func (r *TextResult) KeyInOrder(t *Table, n int) fdb.Key {
	return append(slices.Clip(t.rowPrefix), r.keys[n]...)
}

// Range returns where all the rows are.
func (r *TextResult) Range(t *Table) (out []fdb.KeyRange) {
	if n := len(r.keys); n > 0 {
		out = append(out, fdb.KeyRange{Begin: r.KeyInOrder(t, 0), End: after(r.KeyInOrder(t, n-1))})
	}
	return out
}

// Key returns the key of the n-th row, the most relevant ones being first and those of the
// same relevance in the order of their primary keys.
func (r *TextResult) Key(t *Table, n int) fdb.Key {
	r.once.Do(func() {
		r.order = make([]int32, len(r.keys))
		for i := range r.order {
			r.order[i] = int32(i)
		}
		slices.SortFunc(r.order, func(a, b int32) int {
			return cmp.Or(cmp.Compare(r.ranks[b], r.ranks[a]), cmp.Compare(a, b))
		})
	})
	return append(slices.Clip(t.rowPrefix), r.keys[r.order[n]]...)
}

// expandedBy is how many of the best rows give the words for WITH QUERY EXPANSION. It is
// the default of MySQL's ft_query_expansion_limit.
const expandedBy = 20

// SearchText finds the rows for q. grow is told how many bytes of memory it takes.
func (t *Txn) SearchText(tab *Table, q *TextQuery, expand, locking bool, grow func(int) error) (*TextResult, error) {
	t.use(tab)
	s := &textSearch{tx: t, tab: tab, q: q, locking: locking, grow: grow}
	r, err := s.run()
	if err != nil || !expand || r.Len() == 0 {
		return r, err
	}
	keys := make([]string, min(r.Len(), expandedBy))
	for i := range keys {
		keys[i] = string(r.Key(tab, i)[len(tab.rowPrefix):])
	}
	rows, err := s.rows(keys)
	if err != nil {
		return nil, err
	}
	p := &textParser{q: q, known: map[string]int{}}
	wide := &TextQuery{index: q.index, coll: q.coll, terms: slices.Clone(q.terms), root: q.root}
	p.q = wide
	for i, x := range q.terms {
		p.known["false"+string(x.weight)] = i
	}
	wide.root.list = slices.Clone(q.root.list)
	for _, row := range rows {
		if row == nil {
			continue
		}
		for _, c := range q.index.Columns {
			q.index.Text.words(row[c].S, q.coll, func(w string, indexed bool) {
				if before := len(wide.terms); indexed {
					if i := p.term(w, false); i == before {
						wide.root.list = append(wide.root.list, &textNode{term: i})
					}
				}
			})
		}
	}
	s.q, s.lists = wide, nil
	return s.run()
}

type textSearch struct {
	tx      *Txn
	tab     *Table
	q       *TextQuery
	locking bool
	grow    func(int) error
	lists   [][]posting // by term
	docs    []int       // entries of each term, which for a prefix can be several in a row
}

func (s *textSearch) run() (*TextResult, error) {
	if err := s.read(); err != nil {
		return nil, err
	}
	rows, err := s.all(s.q.root.list)
	if err != nil {
		return nil, err
	}
	total, err := s.total()
	if err != nil {
		return nil, err
	}
	out := &TextResult{keys: make([]string, len(rows)), ranks: make([]float32, len(rows))}
	for i, r := range rows {
		out.keys[i], out.ranks[i] = r.key, r.extra
	}
	for i, list := range s.lists {
		if len(list) == 0 {
			continue
		}
		// As InnoDB does it.
		idf := math.Log10(1.0001)
		if n := float64(s.docs[i]); total != n {
			idf = math.Log10(total / n)
		}
		meet(len(rows), len(list), func(a, b int) int { return strings.Compare(rows[a].key, list[b].key) }, func(a, b int) {
			if rows[a].words.has(i) {
				out.ranks[a] += float32(float64(list[b].n) * idf * idf)
			}
		})
	}
	// MATCH is a number, and 0 means false.
	n := 0
	for i, r := range out.ranks {
		if r != 0 {
			out.keys[n], out.ranks[n] = out.keys[i], r
			n++
		}
	}
	out.keys, out.ranks = out.keys[:n], out.ranks[:n]
	return out, nil
}

// total returns the number of rows in the table.
func (s *textSearch) total() (float64, error) {
	if len(s.lists) == 0 {
		return 0, nil
	}
	if n, ok, err := s.tx.Count(s.tab); err != nil || ok {
		return float64(n), err
	}
	n, _, _, err := s.tx.Stats(s.tab)
	return float64(n), err
}

// meet calls fn for the places at which two sorted lists of n and m elements are equal. If
// one of them is much shorter, it looks its elements up in the other.
func meet(n, m int, compare func(a, b int) int, fn func(a, b int)) {
	a, b := 0, 0
	for a < n && b < m {
		c := compare(a, b)
		if c == 0 {
			fn(a, b)
			a, b = a+1, b+1
			continue
		}
		// Steps that double find what is far away fast, and cost little otherwise.
		if c < 0 {
			step := 1
			for a+step < n && compare(a+step, b) < 0 {
				a, step = a+step, step*2
			}
			lo, hi := a+1, min(a+step, n)
			for lo < hi {
				if mid := (lo + hi) / 2; compare(mid, b) < 0 {
					lo = mid + 1
				} else {
					hi = mid
				}
			}
			a = lo
		} else {
			step := 1
			for b+step < m && compare(a, b+step) > 0 {
				b, step = b+step, step*2
			}
			lo, hi := b+1, min(b+step, m)
			for lo < hi {
				if mid := (lo + hi) / 2; compare(a, mid) > 0 {
					lo = mid + 1
				} else {
					hi = mid
				}
			}
			b = lo
		}
	}
}

func clamped(x float32) float32 { return max(-1, min(1, x)) }

// all evaluates the parts of a query or of what is in brackets.
func (s *textSearch) all(list []*textNode) (out []textRow, err error) {
	parts := make([][]textRow, len(list))
	required := false
	for i, n := range list {
		if parts[i], err = s.one(n); err != nil {
			return nil, err
		}
		required = required || n.op == '+'
	}
	extra := func(op byte) float32 {
		switch op {
		case '>':
			return 1
		case '<':
			return -1
		}
		return 0
	}
	if required {
		first := true
		for i, n := range list {
			if n.op != '+' {
				continue
			}
			if first {
				out, first = parts[i], false
				continue
			}
			var both []textRow
			meet(len(out), len(parts[i]), func(a, b int) int { return strings.Compare(out[a].key, parts[i][b].key) }, func(a, b int) {
				r := out[a]
				r.words.join(parts[i][b].words)
				r.extra = clamped(r.extra + parts[i][b].extra)
				both = append(both, r)
			})
			out = both
		}
		for i, n := range list {
			if n.op == '+' || n.op == '-' || n.op == '~' {
				continue
			}
			meet(len(out), len(parts[i]), func(a, b int) int { return strings.Compare(out[a].key, parts[i][b].key) }, func(a, b int) {
				out[a].words.join(parts[i][b].words)
				out[a].extra = clamped(clamped(out[a].extra+parts[i][b].extra) + extra(n.op))
			})
		}
	} else {
		var wanted [][]textRow
		union := func() error {
			for len(wanted) > 1 { // in pairs, so that many words do not take many passes
				var next [][]textRow
				for i := 0; i < len(wanted); i += 2 {
					if i+1 == len(wanted) {
						next = append(next, wanted[i])
						break
					}
					if err := s.grow((len(wanted[i]) + len(wanted[i+1])) * 56); err != nil {
						return err
					}
					next = append(next, either(wanted[i], wanted[i+1]))
				}
				wanted = next
			}
			if len(wanted) == 1 {
				out = wanted[0]
			}
			return nil
		}
		for i, n := range list {
			if n.op == '-' || n.op == '~' || len(parts[i]) == 0 {
				continue
			}
			if x := extra(n.op); x != 0 {
				for j := range parts[i] {
					parts[i][j].extra = clamped(parts[i][j].extra + x)
				}
			}
			wanted = append(wanted, parts[i])
		}
		if err := union(); err != nil {
			return nil, err
		}
	}
	for i, n := range list {
		if len(parts[i]) == 0 || len(out) == 0 {
			continue
		}
		if n.op == '~' {
			// These rows count less. In MySQL that depends on what comes before ~, and at
			// times it makes no difference.
			meet(len(out), len(parts[i]), func(a, b int) int { return strings.Compare(out[a].key, parts[i][b].key) }, func(a, b int) {
				out[a].words.join(parts[i][b].words)
				out[a].extra = clamped(out[a].extra - 1)
			})
		}
		if n.op != '-' {
			continue
		}
		drop := make([]bool, len(out))
		meet(len(out), len(parts[i]), func(a, b int) int { return strings.Compare(out[a].key, parts[i][b].key) }, func(a, _ int) { drop[a] = true })
		kept := out[:0]
		for j, r := range out {
			if !drop[j] {
				kept = append(kept, r)
			}
		}
		out = kept
	}
	return out, nil
}

// either returns the rows of two lists.
func either(a, b []textRow) []textRow {
	out := make([]textRow, 0, len(a)+len(b))
	for len(a) > 0 && len(b) > 0 {
		switch c := strings.Compare(a[0].key, b[0].key); {
		case c < 0:
			out, a = append(out, a[0]), a[1:]
		case c > 0:
			out, b = append(out, b[0]), b[1:]
		default:
			r := a[0]
			r.words.join(b[0].words)
			r.extra = clamped(r.extra + b[0].extra)
			out, a, b = append(out, r), a[1:], b[1:]
		}
	}
	return append(append(out, a...), b...)
}

func (s *textSearch) one(n *textNode) (out []textRow, err error) {
	switch {
	case n.isList:
		return s.all(n.list)
	case n.phrase != nil:
		return s.phrase(n.phrase)
	case n.term < 0:
		return nil, nil
	}
	list := s.lists[n.term]
	if err := s.grow(len(list) * 56); err != nil {
		return nil, err
	}
	out = make([]textRow, len(list))
	for i, p := range list {
		out[i].key = p.key
		out[i].words.add(n.term)
	}
	return out, nil
}

// decodePlaces returns the places of a word in a row. some tells that there are more.
func (p *posting) decodePlaces(to []int) (places []int, some bool) {
	at := 0
	for b := p.places; len(b) > 0; {
		d, n := binary.Uvarint(b)
		if n <= 0 {
			break
		}
		at += int(d)
		to, b = append(to, at), b[n:]
	}
	return to, len(to) < p.n
}

func (s *textSearch) phrase(ph *textPhrase) (out []textRow, err error) {
	// Start with the shortest list.
	order := make([]int, len(ph.terms))
	for i := range order {
		order[i] = i
	}
	slices.SortFunc(order, func(a, b int) int { return len(s.lists[ph.terms[a]]) - len(s.lists[ph.terms[b]]) })
	type candidate struct {
		key string
		at  []int // in the list of each term
	}
	var rows []candidate
	for i, o := range order {
		list := s.lists[ph.terms[o]]
		if i == 0 {
			for j, p := range list {
				c := candidate{p.key, make([]int, len(order))}
				c.at[o] = j
				rows = append(rows, c)
			}
			if err := s.grow(len(list) * (40 + 8*len(order))); err != nil {
				return nil, err
			}
			continue
		}
		var both []candidate
		meet(len(rows), len(list), func(a, b int) int { return strings.Compare(rows[a].key, list[b].key) }, func(a, b int) {
			rows[a].at[o] = b
			both = append(both, rows[a])
		})
		rows = both
	}
	places := make([][]int, len(order))
	var ask []string // whose text has to tell
	asked := map[string]bool{}
	var found []string
	for _, c := range rows {
		more := false
		for i, t := range ph.terms {
			var some bool
			places[i], some = s.lists[t][c.at[i]].decodePlaces(places[i][:0])
			more = more || some
		}
		ok := ph.near(places, len(s.q.index.Columns))
		if ok && ph.text != nil || !ok && more && ph.within == 0 {
			ask = append(ask, c.key)
			asked[c.key] = true
		}
		if ok || asked[c.key] {
			found = append(found, c.key)
		}
	}
	refused := map[string]bool{}
	for part := range slices.Chunk(ask, readAhead) {
		rows, err := s.rows(part)
		if err != nil {
			return nil, err
		}
		for i, row := range rows {
			if row == nil || !s.contains(row, ph) {
				refused[part[i]] = true
			}
		}
	}
	for _, k := range found {
		if !refused[k] {
			r := textRow{key: k}
			for _, t := range ph.terms {
				r.words.add(t)
			}
			out = append(out, r)
		}
	}
	return out, nil
}

// near tells whether words with these places form the phrase, or are close enough.
func (ph *textPhrase) near(places [][]int, columns int) bool {
	if ph.within > 0 {
		// Move the first of the words on until all are close together.
		next := make([]int, len(places))
		for {
			first, last := 0, 0
			for i := range places {
				if places[i][next[i]] < places[first][next[first]] {
					first = i
				}
				if places[i][next[i]] > places[last][next[last]] {
					last = i
				}
			}
			if places[last][next[last]]/columns-places[first][next[first]]/columns < ph.within {
				return true
			}
			if next[first]++; next[first] == len(places[first]) {
				return false
			}
		}
	}
	for _, start := range places[0] {
		ok := true
		for i := 1; i < len(places) && ok; i++ {
			_, ok = slices.BinarySearch(places[i], start+(ph.at[i]-ph.at[0])*columns)
		}
		if ok {
			return true
		}
	}
	return false
}

// contains looks for a phrase in the text of a row.
func (s *textSearch) contains(row Row, ph *textPhrase) bool {
	want := ph.text
	if want == nil { // all are in the index
		want = make([]string, len(ph.terms))
	}
	weights := make([]string, len(want))
	for i := range want {
		if ph.text == nil {
			weights[i] = string(s.q.terms[ph.terms[i]].weight)
		} else {
			weights[i] = string(AppendWeight(nil, want[i], s.q.coll))
		}
	}
	for _, c := range s.q.index.Columns {
		var last []string // the words before, as many as the phrase has
		found := false
		s.q.index.Text.words(row[c].S, s.q.coll, func(w string, _ bool) {
			if found {
				return
			}
			if last = append(last, string(AppendWeight(nil, w, s.q.coll))); len(last) > len(weights) {
				last = last[1:]
			}
			found = slices.Equal(last, weights)
		})
		if found {
			return true
		}
	}
	return false
}

func (s *textSearch) view() (fdb.Snapshot, error) { return s.tx.view(s.tab, s.locking) }

// rows reads the rows with the given primary keys. One that is not there is nil.
func (s *textSearch) rows(keys []string) ([]Row, error) {
	view, err := s.view()
	if err != nil {
		return nil, err
	}
	reads := make([]fdb.FutureByteSlice, len(keys))
	for i, k := range keys {
		reads[i] = view.Get(fdb.Key(append(slices.Clip(s.tab.rowPrefix), k...)))
	}
	s.tx.countRequests(int64(len(keys)))
	out := make([]Row, len(keys))
	kvs := make([]fdb.KeyValue, len(keys))
	for i, k := range keys {
		if kvs[i].Value, err = reads[i].Get(); err != nil {
			return nil, err
		}
		kvs[i].Key = append(slices.Clip(s.tab.rowPrefix), k...)
	}
	if err := s.tab.completeAll(view, kvs, nil); err != nil {
		return nil, err
	}
	size := int64(0)
	for i, kv := range kvs {
		if kv.Value == nil {
			continue
		}
		size += int64(len(keys[i]) + len(kv.Value))
		if out[i], err = s.tab.DecodeRow(kv.Key, kv.Value); err != nil {
			return nil, err
		}
	}
	s.tx.countRows(int64(len(keys)), size)
	return out, nil
}

const (
	// firstPostings is how many entries of a word are read before looking how many
	// there are.
	firstPostings = 1000
	// postingPiece is the size of the pieces of longer lists, about what
	// FoundationDB returns at once.
	postingPiece = 128 << 10
)

// read reads the lists of all terms.
func (s *textSearch) read() error {
	s.lists = make([][]posting, len(s.q.terms))
	view, err := s.view()
	if err != nil {
		return err
	}
	ranges := make([]fdb.KeyRange, len(s.lists))
	first := make([]fdb.RangeResult, len(s.lists))
	for i := range s.lists {
		ranges[i] = s.q.index.wordRange(&s.q.terms[i], s.q.coll)
		first[i] = view.GetRange(ranges[i], fdb.RangeOptions{Limit: firstPostings, Mode: fdb.StreamingModeWantAll})
	}
	s.tx.countRequests(int64(len(ranges)))
	type rest struct {
		term  int
		r     fdb.KeyRange
		split fdb.FutureKeyArray
	}
	var long []rest
	for i := range s.lists {
		kvs, err := first[i].GetSliceWithError()
		if err != nil {
			return err
		}
		if s.lists[i], err = s.decode(nil, &s.q.terms[i], kvs); err != nil {
			return err
		}
		if len(kvs) == firstPostings {
			r := fdb.KeyRange{Begin: after(kvs[len(kvs)-1].Key), End: ranges[i].End}
			long = append(long, rest{i, r, view.GetRangeSplitPoints(r, postingPiece)})
		}
	}
	type piece struct {
		term int
		r    fdb.KeyRange
		list []posting
	}
	var pieces []piece
	for _, l := range long {
		points, err := l.split.Get()
		if err != nil {
			return err
		}
		begin := l.r.Begin.FDBKey()
		for _, p := range points {
			if bytes.Compare(p, begin) > 0 && bytes.Compare(p, l.r.End.FDBKey()) < 0 {
				pieces = append(pieces, piece{term: l.term, r: fdb.KeyRange{Begin: begin, End: p}})
				begin = p
			}
		}
		pieces = append(pieces, piece{term: l.term, r: fdb.KeyRange{Begin: begin, End: l.r.End}})
	}
	if len(pieces) > 0 {
		readers := []*Txn{s.tx}
		if !s.locking && len(pieces) > 1 {
			if readers, err = s.tx.Readers(len(pieces)); err != nil {
				return err
			}
		}
		var next atomic.Int64
		var wg sync.WaitGroup
		errs := make([]error, min(len(pieces), 2*runtime.GOMAXPROCS(0)))
		for w := range errs {
			reader := *s
			reader.tx = readers[w%len(readers)]
			wg.Go(func() {
				for i := int(next.Add(1)) - 1; i < len(pieces) && errs[w] == nil; i = int(next.Add(1)) - 1 {
					pieces[i].list, errs[w] = reader.piece(pieces[i].r, &s.q.terms[pieces[i].term])
				}
			})
		}
		wg.Wait()
		for _, err := range errs {
			if err != nil {
				return err
			}
		}
		for _, p := range pieces {
			s.lists[p.term] = append(s.lists[p.term], p.list...)
		}
	}
	s.docs = make([]int, len(s.lists))
	for i := range s.lists {
		s.docs[i] = len(s.lists[i])
		if s.q.terms[i].prefix {
			s.lists[i] = joined(s.lists[i])
		}
		s.tx.usePart(s.tab, s.q.index).read.Add(int64(len(s.lists[i])))
	}
	return nil
}

func (s *textSearch) piece(r fdb.KeyRange, t *textTerm) (out []posting, err error) {
	view, err := s.view()
	if err != nil {
		return nil, err
	}
	kvs, err := view.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	s.tx.countRequests(1)
	return s.decode(nil, t, kvs)
}

// joined puts the entries of different words in the same row together.
func joined(list []posting) []posting {
	slices.SortStableFunc(list, func(a, b posting) int { return strings.Compare(a.key, b.key) })
	out := list[:0]
	for _, p := range list {
		if n := len(out); n > 0 && out[n-1].key == p.key {
			out[n-1].n += p.n
			continue
		}
		out = append(out, p)
	}
	return out
}

// levels splits weights of a collation that also looks at accents or case. Those of
// the letters come first, then those of accents, then those of case.
func levels(w []byte, c Collation) [][]byte {
	if c.ByCode() || c == IgnoreCase || c == IgnoreCasePad {
		return [][]byte{w}
	}
	var out [][]byte
	for i := 0; ; i += 2 {
		if i+1 >= len(w) {
			return append(out, w)
		}
		if w[i] == 0 && w[i+1] == 0 {
			out, w, i = append(out, w[:i]), w[i+2:], -2
		}
	}
}

// wordRange returns the keys of the entries for a term.
func (ix *Index) wordRange(t *textTerm, c Collation) fdb.KeyRange {
	if !t.prefix {
		return prefixRange(ix.wordKey(t.weight, nil))
	}
	k := ix.wordKey(levels(t.weight, c)[0], nil)
	k = k[:len(k)-1] // the end of the word
	end := slices.Clone(k)
	for end[len(end)-1] == 0xff {
		end = end[:len(end)-1]
	}
	end[len(end)-1]++
	return fdb.KeyRange{Begin: fdb.Key(k), End: fdb.Key(end)}
}

// decode appends what entries say to list.
func (s *textSearch) decode(list []posting, t *textTerm, kvs []fdb.KeyValue) ([]posting, error) {
	list = slices.Grow(list, len(kvs))
	size, memory := 0, 0
	skip := len(s.q.index.prefix)
	want := levels(t.weight, s.q.coll)
	if !t.prefix {
		skip = len(s.q.index.wordKey(t.weight, nil))
	}
	for _, kv := range kvs {
		at := skip
		size += len(kv.Key) + len(kv.Value)
		if t.prefix {
			for at++; at+1 < len(kv.Key) && (kv.Key[at] != 0 || kv.Key[at+1] == 0xff); at++ {
				if kv.Key[at] == 0 {
					at++
				}
			}
			at++
			if at > len(kv.Key) {
				return nil, errCorruptRow
			}
			if len(want) > 1 {
				w, err := tuple.Unpack(kv.Key[skip:at])
				if err != nil {
					return nil, err
				}
				have := levels(w[0].([]byte), s.q.coll)
				if len(have) < len(want) || slices.ContainsFunc([]int{1, 2}, func(l int) bool { return l < len(want) && !bytes.HasPrefix(have[l], want[l]) }) {
					continue
				}
			}
		}
		n, used := binary.Uvarint(kv.Value)
		if used <= 0 {
			return nil, errCorruptRow
		}
		p := posting{key: string(kv.Key[at:]), n: int(n)}
		if t.places {
			p.places = kv.Value[used:]
			memory += len(p.places)
		}
		memory += len(p.key) + 48
		list = append(list, p)
	}
	s.tx.countRows(int64(len(kvs)), int64(size))
	return list, s.grow(memory)
}

// EstimateText returns about how many rows contain what q needs, without reading them.
func (d *DB) EstimateText(tab *Table, q *TextQuery) (rows float64, err error) {
	err = d.update(func(t *Txn) error {
		view, err := t.snapshot()
		if err != nil {
			return err
		}
		sizes := make([]fdb.FutureInt64, len(q.terms))
		for i := range q.terms {
			sizes[i] = view.GetEstimatedRangeSizeBytes(q.index.wordRange(&q.terms[i], q.coll))
		}
		counts := make([]float64, len(sizes))
		for i, f := range sizes {
			n, err := f.Get()
			if err != nil {
				return err
			}
			// An entry has the word, the primary key and a value of a few bytes.
			counts[i] = float64(n) / float64(len(q.index.prefix)+len(q.terms[i].weight)+20)
		}
		rows = estimateText(q.root.list, counts)
		return nil
	})
	return rows, err
}

func estimateText(list []*textNode, counts []float64) float64 {
	fewest, sum := math.Inf(1), 0.0
	for _, n := range list {
		rows := 0.0
		switch {
		case n.isList:
			rows = estimateText(n.list, counts)
		case n.phrase != nil:
			rows = math.Inf(1)
			for _, t := range n.phrase.terms {
				rows = min(rows, counts[t]/2)
			}
		case n.term >= 0:
			rows = counts[n.term]
		}
		switch n.op {
		case '-', '~':
			continue
		case '+':
			fewest = min(fewest, rows)
		}
		sum += rows
	}
	return min(fewest, sum)
}
