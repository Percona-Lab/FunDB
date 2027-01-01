package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"log/slog"
	"math"
	"math/rand/v2"
	"runtime"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/vector"
)

// A VECTOR index divides rows into clusters of vectors that are near each other. A search
// reads the clusters whose centres are nearest to what it looks for. Its keys follow the
// prefix of the index:
//
//	"e", cluster, pk...  a row in a cluster -> its code, from which distances are estimated
//	"l", pk...           the cluster that a row is in
//	"h", cluster         the centre of a cluster, and since when it is closed
//	"g"                  how often the list of clusters has changed: its generation
//	"v", generation      the clusters that changed then
//	"n", pk...           a row that the transaction has written, with its vector
//
// Statements only write the last kind. Commit replaces it by the entries for the nearest
// cluster, so that is chosen from a list which is at most five seconds old, and other
// transactions never see it. Until then, searches of the same transaction compare such
// rows one by one.
//
// All servers keep the list of clusters in memory. Each search or commit reads the
// generation that its transaction sees, and gets the list for it.
//
// A cluster that has become too large is divided in the background, without conflicts with
// those who write rows: it is closed, and new clusters are open instead. Its rows then
// move to these in small transactions. As transactions under way may still add rows to it,
// it goes only after they cannot commit any more.
//
// Writers do not notice either if a row moves at the same time. They may then leave its
// new entry behind. A search compares the vector in the row itself in any case, and moving
// entries drops those of rows that are elsewhere.
//
// The method is that of SPANN and SPFresh (arxiv.org/abs/2111.08566 and 2410.14452).

// VectorIndex is what makes an index a VECTOR index.
type VectorIndex struct {
	// Cosine compares directions, else it is the Euclidean distance.
	Cosine bool `json:"cosine,omitempty"`
}

const (
	// smallestCluster is how few rows are not worth a cluster.
	smallestCluster = 12
	// moveAtOnce is how many rows one transaction moves.
	moveAtOnce = 256
	// closing is for how long rows can appear in a closed cluster, in versions, of which
	// there are a million in a second: a transaction has five seconds, and so has the one
	// that has closed the cluster.
	closing = 15_000_000
	// rootCluster is there as long as there is no other.
	rootCluster = 0
	// zeroCluster has vectors without a direction, for cosine distances.
	zeroCluster = -1
	// keptGenerations is how many changes of the list others can catch up with.
	keptGenerations = 1000
)

// LargestCluster is how many rows make a cluster too large. What a search reads at once
// should not take many packets. Tests use small clusters to have many of them.
var LargestCluster = 512

func (ix *Index) vectorKey(kind string, e ...tuple.TupleElement) fdb.Key {
	return append(append(slices.Clip(ix.prefix), tuple.Tuple{kind}.Pack()...), tuple.Tuple(e).Pack()...)
}

func withKey(prefix fdb.Key, pk []byte) fdb.Key { return append(slices.Clip(prefix), pk...) }

type cluster struct {
	id     int64
	centre []float32 // nil: zero
	closed int64     // a version, 0 if it is open
}

// clusterList is an immutable list of clusters.
type clusterList struct {
	generation int64
	all        []*cluster // by id
	open       []*cluster
	since      time.Time
}

func newClusterList(generation int64, all []*cluster) *clusterList {
	l := &clusterList{generation: generation, all: all, since: time.Now()}
	if len(all) == 0 {
		l.all = []*cluster{{id: rootCluster}}
	}
	for _, c := range l.all {
		if c.closed == 0 {
			l.open = append(l.open, c)
		}
	}
	return l
}

func (l *clusterList) find(id int64) *cluster {
	if i, found := slices.BinarySearchFunc(l.all, id, func(c *cluster, id int64) int { return int(max(-1, min(1, c.id-id))) }); found {
		return l.all[i]
	}
	return nil
}

// nearest returns the best of the clusters for a vector.
func nearest(v []float32, list []*cluster) (best *cluster) {
	least := float32(math.Inf(1))
	for _, c := range list {
		if c.centre == nil {
			if best == nil {
				best = c
			}
			continue
		}
		if d := vector.Square(v, c.centre); d < least || best == nil {
			best, least = c, d
		}
	}
	return best
}

// clusters is what a server knows of an index.
type clusters struct {
	db           *DB
	table, index int64
	cosine       bool
	dims, column int
	turn         *vector.Rotation

	loading sync.Mutex
	recent  atomic.Pointer[[]*clusterList] // the last one is the newest

	mu    sync.Mutex
	added map[int64]int  // rows since somebody looked at a cluster
	todo  map[int64]bool // clusters to look at
	later map[int64]bool // closed ones that a timer waits for
	busy  bool

	lessons lessons
}

type indexID struct{ table, index int64 }

func (d *DB) clustersOf(tab *Table, ix *Index) *clusters {
	id := indexID{tab.ID, ix.ID}
	if x, ok := d.vectors.Load(id); ok {
		return x.(*clusters)
	}
	c := ix.Columns[0]
	x, _ := d.vectors.LoadOrStore(id, &clusters{db: &DB{engine: d.engine}, table: tab.ID, index: ix.ID, cosine: ix.Vector.Cosine,
		dims: tab.Columns[c].Length, column: c, turn: vector.NewRotation(tab.Columns[c].Length),
		added: map[int64]int{}, todo: map[int64]bool{}, later: map[int64]bool{}})
	return x.(*clusters)
}

// turned prepares a stored vector. It is nil if that has no direction.
func (x *clusters) turned(v string) []float32 {
	list := vector.Decode(v)
	if x.cosine {
		if !slices.ContainsFunc(list, func(f float32) bool { return f != 0 }) {
			return nil
		}
		vector.Normalize(list)
	}
	return x.turn.Turn(list)
}

func decodeCluster(id int64, b []byte) (*cluster, error) {
	if len(b) < 8 || len(b)%4 != 0 {
		return nil, errCorruptRow
	}
	c := &cluster{id: id, closed: int64(binary.BigEndian.Uint64(b))}
	if len(b) > 8 {
		c.centre = vector.Decode(string(b[8:]))
	}
	return c, nil
}

func (c *cluster) encode() []byte {
	return vector.Append(binary.BigEndian.AppendUint64(nil, uint64(c.closed)), c.centre)
}

func (l *clusterList) isGeneration(n int64) bool { return l.generation == n }

func (x *clusters) known(generation int64) *clusterList {
	if list := x.recent.Load(); list != nil {
		for _, l := range slices.Backward(*list) {
			if l.isGeneration(generation) {
				return l
			}
		}
	}
	return nil
}

// at returns the list of clusters that a transaction sees.
func (x *clusters) at(view fdb.Snapshot, ix *Index) (*clusterList, error) {
	b, err := view.Get(ix.vectorKey("g")).Get()
	if err != nil {
		return nil, err
	}
	generation := int64(0)
	if len(b) == 8 {
		generation = int64(binary.BigEndian.Uint64(b))
	}
	if l := x.known(generation); l != nil {
		return l, nil
	}
	x.loading.Lock()
	defer x.loading.Unlock()
	if l := x.known(generation); l != nil {
		return l, nil
	}
	l, err := x.load(view, ix, generation)
	if err != nil {
		return nil, err
	}
	var list []*clusterList
	if old := x.recent.Load(); old != nil {
		for i, o := range *old { // transactions that see older ones may still be under way
			if i == len(*old)-1 || time.Since((*old)[i+1].since) < 10*time.Second {
				list = append(list, o)
			}
		}
	}
	i, _ := slices.BinarySearchFunc(list, generation, func(l *clusterList, n int64) int { return int(l.generation - n) })
	list = slices.Insert(list, i, l)
	x.recent.Store(&list)
	for _, c := range l.all { // whoever has closed it may be gone
		if c.closed != 0 {
			x.lookLater(c.id, time.Duration(20+rand.IntN(20))*time.Second)
		}
	}
	return l, nil
}

func (x *clusters) load(view fdb.Snapshot, ix *Index, generation int64) (*clusterList, error) {
	all := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}
	var base *clusterList
	if list := x.recent.Load(); list != nil {
		for _, l := range *list {
			if l.generation < generation && generation-l.generation < keptGenerations/2 {
				base = l
			}
		}
	}
	if base != nil {
		changes, err := view.GetRange(fdb.KeyRange{Begin: ix.vectorKey("v", base.generation+1), End: ix.vectorKey("v", generation+1)}, all).GetSliceWithError()
		if err != nil {
			return nil, err
		}
		if int64(len(changes)) == generation-base.generation {
			reads := map[int64]fdb.FutureByteSlice{}
			for _, kv := range changes {
				for b := kv.Value; len(b) >= 8; b = b[8:] {
					id := int64(binary.BigEndian.Uint64(b))
					if reads[id] == nil {
						reads[id] = view.Get(ix.vectorKey("h", id))
					}
				}
			}
			var out []*cluster
			for _, c := range base.all {
				if _, changed := reads[c.id]; !changed && !(c.id == rootCluster && c.closed == 0) {
					out = append(out, c)
				}
			}
			for id, f := range reads {
				b, err := f.Get()
				if err != nil {
					return nil, err
				}
				if b == nil {
					continue
				}
				c, err := decodeCluster(id, b)
				if err != nil {
					return nil, err
				}
				out = append(out, c)
			}
			slices.SortFunc(out, func(a, b *cluster) int { return int(max(-1, min(1, a.id-b.id))) })
			return newClusterList(generation, out), nil
		}
	}
	prefix := ix.vectorKey("h")
	kvs, err := view.GetRange(prefixRange(prefix), all).GetSliceWithError()
	if err != nil {
		return nil, err
	}
	var out []*cluster
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(prefix):])
		if err != nil {
			return nil, err
		}
		c, err := decodeCluster(t[0].(int64), kv.Value)
		if err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return newClusterList(generation, out), nil
}

// vectorEntries returns what a statement writes for a row.
func (t *Table) vectorEntry(ix *Index, row Row) (fdb.Key, []byte) {
	v := row[ix.Columns[0]]
	if v.IsNull() {
		return nil, nil
	}
	return withKey(ix.vectorKey("n"), packValues(nil, row, t.PrimaryKey)), []byte(v.S)
}

// putVector is putText for a VECTOR index.
func (b *Batch) putVector(tab *Table, ix *Index, old, row Row) {
	var before, now fdb.Key
	var was, is []byte
	if old != nil {
		before, was = tab.vectorEntry(ix, old)
	}
	if row != nil {
		now, is = tab.vectorEntry(ix, row)
	}
	if bytes.Equal(before, now) && bytes.Equal(was, is) {
		return
	}
	b.tx.places(tab)
	if before != nil && !bytes.Equal(before, now) {
		b.put(before, []byte{}) // not there any more
	}
	if now != nil {
		b.put(now, is)
	}
}

// places notes that rows of a table have to be placed before the commit.
func (t *Txn) places(tab *Table) {
	if !slices.Contains(t.placing, tab) {
		t.placing = append(t.placing, tab)
	}
}

// place puts the rows that the transaction has written into clusters.
func (t *Txn) place() error {
	if len(t.placing) == 0 {
		return nil
	}
	type group struct {
		ix     *Index
		x      *clusters
		prefix fdb.Key
		keys   [][]byte
		vals   []fdb.FutureByteSlice
		homes  []fdb.FutureByteSlice
	}
	groups := map[string]*group{}
	var order []*group
	for _, tab := range t.placing {
		for _, ix := range tab.FullText {
			if ix.Vector == nil {
				continue
			}
			g := &group{ix: ix, prefix: ix.vectorKey("n")}
			if groups[string(g.prefix)] == nil {
				g.x = t.db.clustersOf(tab, ix)
				groups[string(g.prefix)] = g
				order = append(order, g)
			}
		}
	}
	rest := t.touched[:0]
	seen := map[string]bool{}
	view := t.tr.Snapshot()
	for _, k := range t.touched {
		var own *group
		for _, g := range order {
			if bytes.HasPrefix(k, g.prefix) {
				own = g
				break
			}
		}
		if own == nil {
			rest = append(rest, k)
			continue
		}
		if seen[string(k)] {
			continue
		}
		seen[string(k)] = true
		pk := k[len(own.prefix):]
		own.keys = append(own.keys, pk)
		own.vals = append(own.vals, view.Get(k))
		own.homes = append(own.homes, view.Get(withKey(own.ix.vectorKey("l"), pk)))
	}
	t.touched = rest
	for _, g := range order {
		if len(g.keys) == 0 {
			continue
		}
		t.countRequests(int64(len(g.keys)))
		list, err := g.x.at(view, g.ix)
		if err != nil {
			return err
		}
		vals := make([][]byte, len(g.keys))
		for i, f := range g.vals {
			if vals[i], err = f.Get(); err != nil {
				return err
			}
		}
		homes := make([]int64, len(g.keys))
		codes := make([][]byte, len(g.keys))
		atOnce(len(g.keys), func(i int) {
			if len(vals[i]) > 0 {
				homes[i], codes[i] = g.x.home(string(vals[i]), list.open)
			}
		})
		placed := map[int64]int{}
		for i, pk := range g.keys {
			if vals[i] == nil {
				continue // undone by ROLLBACK TO SAVEPOINT
			}
			before, err := g.homes[i].Get()
			if err != nil {
				return err
			}
			at := withKey(g.ix.vectorKey("l"), pk)
			if len(before) == 8 && (codes[i] == nil || int64(binary.BigEndian.Uint64(before)) != homes[i]) {
				t.clear(withKey(g.ix.vectorKey("e", int64(binary.BigEndian.Uint64(before))), pk))
			}
			if codes[i] != nil {
				t.set(withKey(g.ix.vectorKey("e", homes[i]), pk), codes[i])
				t.set(at, binary.BigEndian.AppendUint64(nil, uint64(homes[i])))
				placed[homes[i]]++
			} else if before != nil {
				t.clear(at)
			}
			t.tr.Clear(withKey(g.prefix, pk))
		}
		t.placed = append(t.placed, func() { g.x.note(placed) })
	}
	return nil
}

// placedRows are the rows of a large transaction that a VECTOR index has. They are placed
// before the commit, which may take longer than clusters stay: replace looks after those
// rows whose cluster is gone.
type placedRows struct {
	x     *clusters
	ix    *Index
	rows  []write // with the keys and values of the kind "n"
	homes []int64 // of those that have one
}

// takeVectors removes from the writes what is about the rows in a VECTOR index.
func (l *large) takeVectors(tab *Table, ix *Index) {
	prefix := ix.vectorKey("n")
	from, _ := slices.BinarySearchFunc(l.writes, prefix, func(w write, k fdb.Key) int { return bytes.Compare(w.key, k) })
	to := from
	for to < len(l.writes) && bytes.HasPrefix(l.writes[to].key, prefix) {
		to++
	}
	p := &placedRows{x: l.d.clustersOf(tab, ix), ix: ix}
	for _, w := range l.writes[from:to] {
		l.bytes -= int64(len(w.key) + len(w.val))
		if w.val != nil { // else undone by ROLLBACK TO SAVEPOINT
			p.rows = append(p.rows, w)
		}
	}
	l.writes = slices.Delete(l.writes, from, to)
	if len(p.rows) > 0 {
		l.placed = append(l.placed, p)
	}
}

const placeAtOnce = 1000

// place chooses the clusters, and adds the entries to the writes.
func (l *large) place() error {
	if len(l.placed) == 0 {
		return nil
	}
	for _, p := range l.placed {
		prefix := len(p.ix.vectorKey("n"))
		var with []write
		for some := range slices.Chunk(p.rows, placeAtOnce) {
			if err := l.t.stopped(); err != nil {
				return err
			}
			homes, codes := make([]int64, len(some)), make([][]byte, len(some))
			before := make([][]byte, len(some))
			if err := l.d.update(func(t *Txn) error {
				view := t.tr.Snapshot()
				reads := make([]fdb.FutureByteSlice, len(some))
				for i, w := range some {
					reads[i] = view.Get(withKey(p.ix.vectorKey("l"), w.key[prefix:]))
				}
				list, err := p.x.at(view, p.ix)
				if err != nil {
					return err
				}
				for i, f := range reads {
					if before[i], err = f.Get(); err != nil {
						return err
					}
				}
				atOnce(len(some), func(i int) {
					if len(some[i].val) > 0 {
						homes[i], codes[i] = p.x.home(string(some[i].val), list.open)
					}
				})
				return nil
			}); err != nil {
				return err
			}
			for i, w := range some {
				pk := w.key[prefix:]
				at := withKey(p.ix.vectorKey("l"), pk)
				if b := before[i]; len(b) == 8 && (codes[i] == nil || int64(binary.BigEndian.Uint64(b)) != homes[i]) {
					l.writes = append(l.writes, write{key: withKey(p.ix.vectorKey("e", int64(binary.BigEndian.Uint64(b))), pk)})
				}
				if codes[i] != nil {
					l.writes = append(l.writes, write{key: withKey(p.ix.vectorKey("e", homes[i]), pk), val: codes[i]},
						write{key: at, val: binary.BigEndian.AppendUint64(nil, uint64(homes[i]))})
					with, p.homes = append(with, w), append(p.homes, homes[i])
				} else if before[i] != nil {
					l.writes = append(l.writes, write{key: at})
				}
			}
		}
		p.rows = with
	}
	l.bytes = 0
	for _, w := range l.writes {
		l.bytes += int64(len(w.key) + len(w.val))
	}
	l.entry.Bytes = l.bytes
	inOrder(l.writes)
	return nil
}

// replace chooses other clusters for rows whose cluster is gone, in what is stored aside.
// A cluster that is just closed will do: once the rows are there for all, they move on.
func (l *large) replace() error {
	for _, p := range l.placed {
		var list *clusterList
		if err := l.d.update(func(t *Txn) (err error) {
			list, err = p.x.at(t.tr.Snapshot(), p.ix)
			return err
		}); err != nil {
			return err
		}
		prefix := len(p.ix.vectorKey("n"))
		var lost []int
		for i, id := range p.homes {
			if id != zeroCluster && list.find(id) == nil {
				lost = append(lost, i)
			}
		}
		for some := range slices.Chunk(lost, placeAtOnce) {
			if err := l.t.stopped(); err != nil {
				return err
			}
			homes, codes := make([]int64, len(some)), make([][]byte, len(some))
			atOnce(len(some), func(i int) { homes[i], codes[i] = p.x.home(string(p.rows[some[i]].val), list.open) })
			var writes []write
			for i, n := range some {
				pk := p.rows[n].key[prefix:]
				writes = append(writes, write{key: withKey(p.ix.vectorKey("e", p.homes[n]), pk)},
					write{key: withKey(p.ix.vectorKey("e", homes[i]), pk), val: codes[i]},
					write{key: withKey(p.ix.vectorKey("l"), pk), val: binary.BigEndian.AppendUint64(nil, uint64(homes[i]))})
				p.homes[n] = homes[i]
			}
			if err := l.put(writes, nil); err != nil {
				return err
			}
		}
	}
	return nil
}

// home chooses a cluster for a vector, and returns its code there.
func (x *clusters) home(v string, open []*cluster) (int64, []byte) {
	var turned []float32
	if len(v) == 4*x.dims { // else it is not from this server
		turned = x.turned(v)
	}
	if turned == nil {
		return zeroCluster, []byte{}
	}
	c := nearest(turned, open)
	return c.id, vector.Encode(turned, c.centre)
}

// atOnce calls fn for 0 to n-1, on several cores if that is worth it.
func atOnce(n int, fn func(int)) {
	workers := min(runtime.GOMAXPROCS(0), n/8)
	if workers < 2 {
		for i := range n {
			fn(i)
		}
		return
	}
	var next atomic.Int64
	var wg sync.WaitGroup
	for range workers {
		wg.Go(func() {
			for i := int(next.Add(1)) - 1; i < n; i = int(next.Add(1)) - 1 {
				fn(i)
			}
		})
	}
	wg.Wait()
}

// note counts rows added to clusters, to look now and then at how large they are.
func (x *clusters) note(placed map[int64]int) {
	x.mu.Lock()
	var full []int64
	for id, n := range placed {
		if x.added[id] += n; x.added[id] >= LargestCluster/8 && id != zeroCluster {
			delete(x.added, id)
			full = append(full, id)
		}
	}
	x.mu.Unlock()
	x.look(full...)
}

// look has somebody look at clusters in the background.
func (x *clusters) look(ids ...int64) {
	if len(ids) == 0 {
		return
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	for _, id := range ids {
		x.todo[id] = true
	}
	if !x.busy {
		x.busy = true
		go x.tend()
	}
}

func (x *clusters) lookLater(id int64, wait time.Duration) {
	x.mu.Lock()
	defer x.mu.Unlock()
	if x.later[id] {
		return
	}
	x.later[id] = true
	time.AfterFunc(wait, func() {
		x.mu.Lock()
		delete(x.later, id)
		x.mu.Unlock()
		x.look(id)
	})
}

var errIndexGone = errors.New("the index is gone")

// index finds the current definition.
func (x *clusters) definition(t *Txn) (*Table, *Index, error) {
	c, err := t.Catalog()
	if err != nil {
		return nil, nil, err
	}
	tab := c.byID(x.table)
	if tab == nil {
		// It may belong to the new version of a table that is being rewritten.
		if !c.rewrites(x.table) {
			return nil, nil, errIndexGone
		}
		return nil, nil, errNotYet
	}
	for _, ix := range tab.FullText {
		if ix.ID == x.index && ix.Vector != nil {
			t.use(tab)
			return tab, ix, nil
		}
	}
	return nil, nil, errIndexGone
}

var errNotYet = errors.New("the table is not in use yet")

// rewrites tells whether a table is being rewritten to one with that id.
func (c *Catalog) rewrites(id int64) bool {
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			if t.Rewrite != nil && t.Rewrite.ID == id {
				return true
			}
		}
	}
	return false
}

var errStopped = errors.New("stopped by a test")

// step runs one transaction that changes clusters.
func (x *clusters) step(fn func(*Txn) error) error {
	if s := x.db.stop.Load(); s != nil && s.left.Add(-1) < 0 {
		s.once.Do(func() { close(s.reached) })
		return errStopped
	}
	return x.db.update(fn)
}

type stopper struct {
	left    atomic.Int64
	once    sync.Once
	reached chan struct{}
}

// StopVectorsAfter lets n more transactions divide clusters and then none, as if the
// server was gone. The channel is closed when that is so. It is for tests.
func (d *DB) StopVectorsAfter(n int) <-chan struct{} {
	s := &stopper{reached: make(chan struct{})}
	s.left.Store(int64(n))
	d.stop.Store(s)
	return s.reached
}

// tend looks at clusters until there is nothing to do.
func (x *clusters) tend() {
	for {
		x.mu.Lock()
		var ids []int64
		for id := range x.todo {
			ids = append(ids, id)
		}
		clear(x.todo)
		if len(ids) == 0 {
			x.busy = false
			x.mu.Unlock()
			return
		}
		x.mu.Unlock()
		err := x.round(ids)
		if errors.Is(err, errIndexGone) || errors.Is(err, ErrSnapshotLost) {
			x.db.vectors.Delete(indexID{x.table, x.index})
			x.mu.Lock()
			clear(x.todo)
			x.busy = false
			x.mu.Unlock()
			return
		}
		if errors.Is(err, errStopped) {
			return
		}
		if err != nil {
			wait := 5 * time.Second
			if !errors.Is(err, errNotYet) {
				slog.Warn("cannot look after a vector index", "table", x.table, "index", x.index, "error", err)
			}
			for _, id := range ids {
				x.lookLater(id, wait)
			}
			time.Sleep(100 * time.Millisecond)
		}
	}
}

// plan is what is to become of a cluster.
type plan struct {
	id      int64
	centres [][]float32 // of the clusters that replace it
	news    []int64     // their ids, once they are there
	move    bool        // it is closed already
	known   map[string]*known
	err     error
}

// known is a vector that has been read.
type known struct {
	code   []byte
	turned []float32
}

func (x *clusters) round(ids []int64) error {
	plans := make([]*plan, len(ids))
	slots := max(runtime.GOMAXPROCS(0)/2, 1)
	for part := range slices.Chunk(ids, 4*slots) {
		plans = plans[:len(part)]
		var wg sync.WaitGroup
		limit := make(chan struct{}, slots)
		for i, id := range part {
			wg.Go(func() {
				limit <- struct{}{}
				defer func() { <-limit }()
				plans[i] = x.inspect(id)
			})
		}
		wg.Wait()
		var changed []*plan
		for _, p := range plans {
			if p.err != nil {
				return p.err
			}
			if p.centres != nil {
				changed = append(changed, p)
			}
		}
		if err := x.replace(changed); err != nil {
			return err
		}
		errs := make([]error, len(plans))
		for i, p := range plans {
			if p.centres == nil && !p.move {
				continue
			}
			wg.Go(func() {
				limit <- struct{}{}
				defer func() { <-limit }()
				errs[i] = x.empty(p)
			})
		}
		wg.Wait()
		for _, err := range errs {
			if err != nil {
				return err
			}
		}
	}
	return nil
}

// inspect finds out what to do with a cluster.
func (x *clusters) inspect(id int64) *plan {
	p := &plan{id: id}
	var keys [][]byte
	var codes [][]byte
	var others int
	p.err = x.step(func(t *Txn) error {
		t.Unlogged = true
		p.move, p.centres, keys, codes = false, nil, nil, nil
		_, ix, err := x.definition(t)
		if err != nil {
			return err
		}
		list, err := x.at(t.tr.Snapshot(), ix)
		if err != nil {
			return err
		}
		c := list.find(id)
		if c == nil {
			return nil
		}
		if others = len(list.open) - 1; c.closed != 0 {
			p.move = true
			return nil
		}
		prefix := ix.vectorKey("e", id)
		// Of a very large cluster, some rows tell enough.
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Limit: 256 * LargestCluster, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			keys, codes = append(keys, kv.Key[len(prefix):]), append(codes, kv.Value)
		}
		return nil
	})
	if p.err != nil || p.move || len(keys) <= LargestCluster && (len(keys) >= smallestCluster || others < 1 || id == rootCluster || x.young(id)) {
		return p
	}
	if len(keys) < smallestCluster { // its rows go elsewhere
		p.centres = [][]float32{}
		return p
	}
	n := (len(keys) + LargestCluster/2 - 1) / (LargestCluster / 2)
	if len(keys) < 2*LargestCluster {
		n = 2
	}
	sample := make([]int, len(keys))
	for i := range sample {
		sample[i] = i
	}
	if most := 64 * n; len(sample) > most && len(sample) > 2*LargestCluster {
		rand.Shuffle(len(sample), func(i, j int) { sample[i], sample[j] = sample[j], sample[i] })
		sample = sample[:most]
	}
	p.known = map[string]*known{}
	var vectors [][]float32
	for part := range slices.Chunk(sample, moveAtOnce) {
		pks := make([][]byte, len(part))
		for i, s := range part {
			pks[i] = keys[s]
		}
		var found [][]float32
		if p.err = x.step(func(t *Txn) error {
			tab, _, err := x.definition(t)
			if err == nil {
				found, err = x.read(t, tab, pks)
			}
			return err
		}); p.err != nil {
			return p
		}
		for i, v := range found {
			if v != nil {
				vectors = append(vectors, v)
				p.known[string(pks[i])] = &known{codes[part[i]], v}
			}
		}
	}
	if len(vectors) == 0 {
		return p // only leftovers; they do no harm
	}
	if p.centres = vector.Cluster(vectors, n); len(p.centres) < 2 {
		p.centres = nil // all are equal
	}
	return p
}

// young tells whether a cluster is so new that it may be about to be filled.
func (x *clusters) young(id int64) bool {
	list := x.recent.Load()
	if list == nil {
		return true
	}
	for _, l := range *list {
		if l.find(id) == nil {
			return true
		}
	}
	return time.Since((*list)[0].since) < time.Minute
}

// read returns the vectors of rows, turned. Those that are not there are nil.
func (x *clusters) read(t *Txn, tab *Table, pks [][]byte) ([][]float32, error) {
	keys := make([]fdb.Key, len(pks))
	for i, pk := range pks {
		keys[i] = withKey(tab.rowPrefix, pk)
	}
	columns := make([]bool, len(tab.Columns))
	columns[x.column] = true
	rows, err := t.rowsAt(t.tr.Snapshot(), tab, keys, columns)
	if err != nil {
		return nil, err
	}
	out := make([][]float32, len(rows))
	atOnce(len(rows), func(i int) {
		if row := rows[i]; row != nil && len(row[x.column].S) == 4*x.dims {
			if out[i] = x.turned(row[x.column].S); out[i] == nil {
				out[i] = make([]float32, x.turn.Size())
			}
		}
	})
	return out, nil
}

// rowsAt reads rows at once. One that is not there is nil.
func (t *Txn) rowsAt(view fdb.Snapshot, tab *Table, keys []fdb.Key, columns []bool) ([]Row, error) {
	reads := make([]fdb.FutureByteSlice, len(keys))
	for i, k := range keys {
		reads[i] = view.Get(k)
	}
	t.countRequests(int64(len(keys)))
	out := make([]Row, len(keys))
	kvs := make([]fdb.KeyValue, len(keys))
	for i, k := range keys {
		v, err := reads[i].Get()
		if err != nil {
			return nil, err
		}
		kvs[i] = fdb.KeyValue{Key: k, Value: v}
	}
	if err := tab.completeAll(view, kvs, columns); err != nil {
		return nil, err
	}
	size := int64(0)
	for i, kv := range kvs {
		if kv.Value == nil {
			continue
		}
		size += int64(len(kv.Key) + len(kv.Value))
		var err error
		if out[i], err = tab.decodeRow(make(Row, len(tab.Columns)), kv.Key, kv.Value, columns); err != nil {
			return nil, err
		}
	}
	t.countRows(int64(len(keys)), size)
	return out, nil
}

// change begins a new generation, in which clusters are different.
func (t *Txn) changeClusters(ix *Index, list []*cluster, gone []int64) error {
	k := ix.vectorKey("g")
	b, err := t.tr.Get(k).Get()
	if err != nil {
		return err
	}
	generation := int64(1)
	if len(b) == 8 {
		generation = int64(binary.BigEndian.Uint64(b)) + 1
	}
	var ids []byte
	for _, c := range list {
		t.set(ix.vectorKey("h", c.id), c.encode())
		ids = binary.BigEndian.AppendUint64(ids, uint64(c.id))
	}
	for _, id := range gone {
		t.clear(ix.vectorKey("h", id))
		ids = binary.BigEndian.AppendUint64(ids, uint64(id))
	}
	t.set(k, binary.BigEndian.AppendUint64(nil, uint64(generation)))
	t.set(ix.vectorKey("v", generation), ids)
	if generation > keptGenerations {
		t.clear(ix.vectorKey("v", generation-keptGenerations))
	}
	return nil
}

// replace closes clusters and opens others in their places.
func (x *clusters) replace(plans []*plan) error {
	size := 4*x.turn.Size() + 100
	for len(plans) > 0 {
		n, sum := 0, 0
		for n < len(plans) && (n == 0 || sum < 1<<20) {
			sum += (len(plans[n].centres) + 1) * size
			n++
		}
		part := plans[:n]
		plans = plans[n:]
		if err := x.step(func(t *Txn) error {
			t.Unlogged = true
			_, ix, err := x.definition(t)
			if err != nil {
				return err
			}
			version, err := t.readVersion()
			if err != nil {
				return err
			}
			list, err := x.at(t.tr.Snapshot(), ix)
			if err != nil {
				return err
			}
			var changed []*cluster
			for _, p := range part {
				p.news = nil
				c := list.find(p.id)
				if c == nil || c.closed != 0 || len(p.centres) == 0 && len(list.open) < 2+len(part) {
					continue
				}
				changed = append(changed, &cluster{id: c.id, centre: c.centre, closed: version})
				for _, centre := range p.centres {
					id := rand.Int64N(math.MaxInt64-1) + 1
					p.news = append(p.news, id)
					changed = append(changed, &cluster{id: id, centre: centre})
				}
			}
			if len(changed) == 0 {
				return nil
			}
			return t.changeClusters(ix, changed, nil)
		}); err != nil {
			return err
		}
	}
	return nil
}

// empty moves the rows of a closed cluster. If it has been closed for long enough, it goes.
func (x *clusters) empty(p *plan) error {
	for {
		moved, wait := 0, time.Duration(0)
		if err := x.step(func(t *Txn) error {
			t.Unlogged = true
			moved, wait = 0, 0
			tab, ix, err := x.definition(t)
			if err != nil {
				return err
			}
			view := t.tr.Snapshot()
			list, err := x.at(view, ix)
			if err != nil {
				return err
			}
			c := list.find(p.id)
			if c == nil || c.closed == 0 {
				return nil
			}
			prefix := ix.vectorKey("e", c.id)
			kvs, err := view.GetRange(prefixRange(prefix), fdb.RangeOptions{Limit: moveAtOnce, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			if moved = len(kvs); moved > 0 {
				return x.move(t, tab, ix, list, c, kvs, p)
			}
			version, err := t.readVersion()
			if err != nil {
				return err
			}
			if left := c.closed + closing - version; left > 0 {
				wait = time.Duration(left)*time.Microsecond + time.Duration(rand.IntN(1000))*time.Millisecond
				return nil
			}
			// Nobody can add rows any more.
			return t.changeClusters(ix, nil, []int64{c.id})
		}); err != nil {
			return err
		}
		if wait > 0 {
			x.lookLater(p.id, wait)
		}
		if moved < moveAtOnce {
			if moved > 0 {
				continue
			}
			return nil
		}
	}
}

// neighbours is among how many of the clusters near a closed one its rows are divided,
// besides those that replace it.
const neighbours = 32

func (x *clusters) move(t *Txn, tab *Table, ix *Index, list *clusterList, from *cluster, kvs []fdb.KeyValue, p *plan) error {
	prefix := len(ix.vectorKey("e", from.id))
	pks := make([][]byte, len(kvs))
	homes := make([]fdb.FutureByteSlice, len(kvs))
	for i, kv := range kvs {
		pks[i] = kv.Key[prefix:]
		homes[i] = t.tr.Get(withKey(ix.vectorKey("l"), pks[i])) // fails if somebody writes the row
	}
	vectors := make([][]float32, len(kvs))
	var missing []int
	var ask [][]byte
	for i, kv := range kvs {
		b, err := homes[i].Get()
		if err != nil {
			return err
		}
		if len(b) != 8 || int64(binary.BigEndian.Uint64(b)) != from.id {
			t.clear(kv.Key) // left behind
			pks[i] = nil
		} else if k := p.known[string(pks[i])]; k != nil && bytes.Equal(k.code, kv.Value) {
			vectors[i] = k.turned
		} else {
			missing, ask = append(missing, i), append(ask, pks[i])
		}
	}
	found, err := x.read(t, tab, ask)
	if err != nil {
		return err
	}
	for i, v := range found {
		vectors[missing[i]] = v
	}
	open, reach := list.open, float32(math.Inf(1))
	if from.centre != nil && len(open) > 4*neighbours {
		type near struct {
			c      *cluster
			square float32
		}
		all := make([]near, 0, len(open))
		for _, c := range open {
			if c.centre != nil {
				all = append(all, near{c, vector.Square(from.centre, c.centre)})
			}
		}
		slices.SortFunc(all, func(a, b near) int { return compareFloat(a.square, b.square) })
		open = make([]*cluster, 0, neighbours*2)
		for _, n := range all[:min(len(all), neighbours*2)] {
			open, reach = append(open, n.c), n.square
		}
		// Without these, the rows of a cluster that has a few far from the others would all
		// go to the same new one, which would have to be divided again, and so on.
		for _, id := range p.news {
			if c := list.find(id); c != nil && c.closed == 0 && !slices.Contains(open, c) {
				open = append(open, c)
			}
		}
	}
	to := make([]*cluster, len(kvs))
	codes := make([][]byte, len(kvs))
	atOnce(len(kvs), func(i int) {
		if vectors[i] != nil {
			near := open
			if len(open) < len(list.open) && vector.Square(vectors[i], from.centre) > reach { // it does not belong here
				near = list.open
			}
			to[i] = nearest(vectors[i], near)
			codes[i] = vector.Encode(vectors[i], to[i].centre)
		}
	})
	placed := map[int64]int{}
	for i, kv := range kvs {
		if pks[i] == nil {
			continue
		}
		t.clear(kv.Key)
		at := withKey(ix.vectorKey("l"), pks[i])
		if to[i] == nil { // there is no such row
			t.clear(at)
			continue
		}
		t.set(withKey(ix.vectorKey("e", to[i].id), pks[i]), codes[i])
		t.set(at, binary.BigEndian.AppendUint64(nil, uint64(to[i].id)))
		placed[to[i].id]++
	}
	t.placed = append(t.placed, func() { x.note(placed) })
	return nil
}

func compareFloat(a, b float32) int {
	switch {
	case a < b:
		return -1
	case a > b:
		return 1
	}
	return 0
}

// seed opens clusters for a table that has rows already, before these are indexed. A
// sample of the rows tells where. Dividing one cluster over and over would move every row
// many times.
func (d *DB) seed(table, index int64) error {
	var x *clusters
	if err := d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if tab := c.byID(table); tab != nil {
			for _, ix := range tab.FullText {
				if ix.ID == index {
					x = d.clustersOf(tab, ix)
				}
			}
		}
		return nil
	}); err != nil || x == nil {
		return err
	}
	rows, points := int64(0), []fdb.Key(nil)
	if err := x.db.update(func(t *Txn) error {
		tab, _, err := x.definition(t)
		if err != nil {
			return err
		}
		if rows, _, _, err = t.Stats(tab); err != nil || rows <= int64(2*LargestCluster) {
			return err
		}
		r := prefixRange(tab.rowPrefix)
		size, err := t.tr.Snapshot().GetEstimatedRangeSizeBytes(r).Get()
		if err != nil {
			return err
		}
		points, err = t.tr.Snapshot().GetRangeSplitPoints(r, max(size/2000, 10_000)).Get()
		return err
	}); err != nil {
		return err
	}
	if rows <= int64(2*LargestCluster) || len(points) < 2 {
		return nil
	}
	// The memory for the sample decides how many there can be.
	most := min(int64(256<<20/(4*x.turn.Size())), rows)
	n := int(min(rows/int64(LargestCluster/2), most/32))
	want := min(int64(n)*32, rows)
	each := int(want/int64(len(points)-1)) + 1
	list := make([][][]float32, len(points)-1)
	errs := make([]error, len(list))
	var next atomic.Int64
	var wg sync.WaitGroup
	for range 2 * runtime.GOMAXPROCS(0) {
		wg.Go(func() {
			for i := int(next.Add(1)) - 1; i < len(list); i = int(next.Add(1)) - 1 {
				errs[i] = x.db.update(func(t *Txn) error {
					tab, _, err := x.definition(t)
					if err != nil {
						return err
					}
					kvs, err := t.tr.Snapshot().GetRange(fdb.KeyRange{Begin: points[i], End: points[i+1]}, fdb.RangeOptions{Limit: each, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
					if err != nil {
						return err
					}
					pks := make([][]byte, len(kvs))
					for i, kv := range kvs {
						pks[i] = kv.Key[len(tab.rowPrefix):]
					}
					found, err := x.read(t, tab, pks)
					list[i] = slices.DeleteFunc(found, func(v []float32) bool { return v == nil })
					return err
				})
			}
		})
	}
	wg.Wait()
	if err := errors.Join(errs...); err != nil {
		return err
	}
	sample := slices.Concat(list...)
	if len(sample) < 64 {
		return nil
	}
	centres := vector.Cluster(sample, min(n, len(sample)/16))
	for len(centres) > 0 {
		part := centres[:min(len(centres), max(1<<20/(4*x.turn.Size()), 1))]
		centres = centres[len(part):]
		if err := x.db.persist(func() error {
			return x.db.update(func(t *Txn) error {
				_, ix, err := x.definition(t)
				if err != nil {
					return err
				}
				view := t.tr.Snapshot()
				clusters, err := x.at(view, ix)
				if err != nil {
					return err
				}
				var opened []*cluster
				if c := clusters.find(rootCluster); c != nil && c.closed == 0 { // others may be writing rows into it
					version, err := t.readVersion()
					if err != nil {
						return err
					}
					opened = append(opened, &cluster{id: rootCluster, closed: version})
				}
				for _, c := range part {
					opened = append(opened, &cluster{id: rand.Int64N(math.MaxInt64-1) + 1, centre: c})
				}
				return t.changeClusters(ix, opened, nil)
			})
		}); err != nil {
			return err
		}
	}
	return nil
}

// checkVectors looks for rows that a VECTOR index does not have. Entries without a row are
// possible for some time and do no harm.
func (t *Txn) checkVectors(tab *Table, ix *Index, rows []Row) (bad []Violation, err error) {
	x := t.db.clustersOf(tab, ix)
	view := t.tr.Snapshot()
	list, err := x.at(view, ix)
	if err != nil {
		return nil, err
	}
	pks, places := make([][]byte, len(rows)), make([]fdb.FutureByteSlice, len(rows)) // all at once, as there are 5 seconds
	for i, row := range rows {
		pks[i] = packValues(nil, row, tab.PrimaryKey)
		places[i] = view.Get(withKey(ix.vectorKey("l"), pks[i]))
	}
	codes := make([]fdb.FutureByteSlice, len(rows))
	for i := range rows {
		b, err := places[i].Get()
		if err != nil {
			return nil, err
		}
		if len(b) == 8 {
			codes[i] = view.Get(withKey(ix.vectorKey("e", int64(binary.BigEndian.Uint64(b))), pks[i]))
		}
	}
	for i, row := range rows {
		b, err := places[i].Get()
		if err != nil {
			return nil, err
		}
		if len(b) != 8 {
			bad = append(bad, Violation("a row is in no cluster of "+ix.Name))
			continue
		}
		id := int64(binary.BigEndian.Uint64(b))
		code, err := codes[i].Get()
		if err != nil {
			return nil, err
		}
		turned, c := x.turned(row[ix.Columns[0]].S), list.find(id)
		switch {
		case code == nil:
			bad = append(bad, Violation("a row is missing in its cluster of "+ix.Name))
		case id == zeroCluster && turned == nil:
		case c == nil || turned == nil:
			bad = append(bad, Violation("a row is in a cluster of "+ix.Name+" that does not exist"))
		case !bytes.Equal(code, vector.Encode(turned, c.centre)):
			bad = append(bad, Violation("a row has another vector in "+ix.Name))
		}
	}
	return bad, nil
}

// VectorClusters returns how many clusters an index has and how many entries, for tests.
func (d *DB) VectorClusters(schema, name, index string) (open, closed, entries int, err error) {
	err = d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		tab := c.Table(schema, name)
		if tab == nil || tab.Index(index) == nil {
			return ErrNoIndex
		}
		ix := tab.Index(index)
		list, err := d.clustersOf(tab, ix).at(t.tr.Snapshot(), ix)
		if err != nil {
			return err
		}
		open, closed = len(list.open), len(list.all)-len(list.open)
		kvs, err := t.tr.Snapshot().GetRange(prefixRange(ix.vectorKey("e")), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		entries = len(kvs)
		return err
	})
	return open, closed, entries, err
}
