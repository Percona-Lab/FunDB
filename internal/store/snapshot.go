package store

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"slices"
	"strings"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A snapshot is the state of an instance at some moment. Creating one copies
// nothing. From then on, a transaction that changes a key for the first time also
// stores its old value in the history:
//
//	(ks, "m", "e")                       the list of snapshots (JSON)
//	(ks, "h", epoch, rest of the key)    value from before the first change in the epoch
//	(ks, "g", epoch, table)              a table that was dropped in the epoch, but not its data
//	(ks, "g", epoch, table, index)       the same for an index
//
// Each snapshot begins an epoch. To see it, look for a key in the history of its
// epoch, then in that of each later one, and at last where the key lives. The epoch
// comes first, so what only the oldest snapshot needs is one range to clear.
//
// The numbers of rows are not read before they change, see counts.go. Their history
// has what was added since, with the opposite sign.
type Snapshot struct {
	Epoch   int64     `json:"epoch"`
	Name    string    `json:"name"`
	Created time.Time `json:"created"`
	// Below is the next table id at that time.
	Below int64 `json:"below"`
	// MaxHistory is how many bytes of history it may need, 0 for any number.
	MaxHistory int64      `json:"max_history,omitempty"`
	Expires    *time.Time `json:"expires,omitempty"`
	// Implicit snapshots are made for one branch and go with it.
	Implicit bool `json:"implicit,omitempty"`
	// Lost tells that it had to go because its history was too large.
	Lost *time.Time `json:"lost,omitempty"`
	// Promoted are the tenants that were branches of it and need it no more. The
	// last one became so at Released.
	Promoted []int64    `json:"promoted,omitempty"`
	Released *time.Time `json:"released,omitempty"`
}

// snapshots is the list. It is part of the catalog.
type snapshots struct {
	Last int64       `json:"last"` // epoch
	List []*Snapshot `json:"list"`
	// Free are tenants that were branches of a snapshot which is gone, as a server may
	// not know yet that they are independent.
	Free []freed `json:"free,omitempty"`

	oldest int64 // epoch of a snapshot that is not lost, 0 if there is none
	newest *Snapshot
}

type freed struct {
	Tenant int64     `json:"tenant"`
	Since  time.Time `json:"since"`
}

// Errors about snapshots.
var (
	ErrSnapshotExists = errors.New("snapshot exists")
	ErrNoSnapshot     = errors.New("no such snapshot")
	ErrSnapshotLost   = errors.New("the snapshot is gone")
	ErrSnapshotUsed   = errors.New("the snapshot has branches")
	ErrManySnapshots  = errors.New("too many snapshots")
	ErrOfBranch       = errors.New("not possible in a branch")
)

const (
	// maxEpochs limits how many places there are to look for a key.
	maxEpochs = 64
	// branchIndexes is where the ids of indexes begin that a branch adds.
	branchIndexes = 1 << 20
	// DefaultMaxHistory is how large the history of a snapshot may get.
	DefaultMaxHistory = 10 << 30
)

func (k keyspace) snapshots() fdb.Key         { return k.key("m", "e") }
func (k keyspace) histories() []byte          { return k.key("h") }
func (k keyspace) history(epoch int64) []byte { return k.key("h", epoch) }
func (k keyspace) graves() []byte             { return k.key("g") }
func (k keyspace) grave(epoch int64, id ...int64) fdb.Key {
	e := []tuple.TupleElement{"g", epoch}
	for _, x := range id {
		e = append(e, x)
	}
	return k.key(e...)
}

func decodeSnapshots(b []byte) (*snapshots, error) {
	s := &snapshots{}
	if b == nil {
		return s, nil
	}
	if err := json.Unmarshal(b, s); err != nil {
		return nil, fmt.Errorf("list of snapshots: %w", err)
	}
	s.sum()
	return s, nil
}

func (s *snapshots) sum() {
	s.oldest, s.newest = 0, nil
	for _, x := range s.List { // they are in order
		if x.Lost == nil {
			if s.newest = x; s.oldest == 0 {
				s.oldest = x.Epoch
			}
		}
	}
}

func (s *snapshots) named(name string) *Snapshot {
	if i := slices.IndexFunc(s.List, func(x *Snapshot) bool { return strings.EqualFold(x.Name, name) }); i >= 0 {
		return s.List[i]
	}
	return nil
}

func (s *snapshots) at(epoch int64) *Snapshot {
	if i := slices.IndexFunc(s.List, func(x *Snapshot) bool { return x.Epoch == epoch }); i >= 0 {
		return s.List[i]
	}
	return nil
}

// has tells whether a snapshot has the table with that id.
func (s *snapshots) has(table int64) bool {
	return s.newest != nil && max(table, -table) < s.newest.Below
}

// hasIndex does so for an index that was added when epoch was the last one.
func (s *snapshots) hasIndex(table, epoch int64) bool { return s.has(table) && s.newest.Epoch > epoch }

func (t *Txn) putSnapshots(s *snapshots) error {
	s.sum()
	b, err := json.Marshal(s)
	if err == nil {
		t.set(t.db.ks.snapshots(), b)
	}
	return err
}

// tupleInt decodes a number at the start of a packed tuple.
func tupleInt(b []byte) (n int64, rest []byte, ok bool) {
	if len(b) == 0 || b[0] < 0x0c || b[0] > 0x1c {
		return 0, nil, false
	}
	size := int(b[0]) - 0x14
	negative := size < 0
	size = max(size, -size)
	if len(b) <= size {
		return 0, nil, false
	}
	for _, x := range b[1 : 1+size] {
		n = n<<8 | int64(x)
	}
	if negative && size < 8 {
		n -= 1<<(8*size) - 1
	}
	return n, b[1+size:], !negative || size < 8
}

// part is what a key belongs to that snapshots have.
type part struct {
	kind         byte
	table, index int64 // 0 if it has none
}

// partOf looks at a key without the prefix of its keyspace, or at where a range
// of keys begins. ok is false for what is no part of a snapshot, such as the binary
// log and what servers tell each other.
func partOf(suffix []byte) (p part, ok bool) {
	if len(suffix) < 4 || suffix[0] != 0x02 || suffix[2] != 0 {
		return p, false
	}
	rest := suffix[3:]
	switch p.kind = suffix[1]; p.kind {
	case 'r', 'b', 'i', 'c', 'a':
		if p.table, rest, ok = tupleInt(rest); ok && p.kind == 'i' {
			p.index, _, _ = tupleInt(rest)
		}
	case 'm':
		ok = len(rest) > 2 && rest[0] == 0x02 && rest[2] == 0 && bytes.IndexByte([]byte("stpud"), rest[1]) >= 0 ||
			bytes.Equal(rest, []byte{0x02, 'i', 'd', 0})
	case 'o':
		ok = bytes.Equal(rest, []byte{0x02, 'c', 0})
	}
	return p, ok
}

// remember stores the old values of the keys that the transaction has written,
// unless they are in the history already. It has to run right before the commit.
//
// Nobody else can store other values at the same time: either the transaction that
// does it is seen, or both store the same key, and one of them fails.
//
// If the instance has long transactions, the old values of all keys go into another
// history too, see long.go.
func (t *Txn) remember() error {
	written := len(t.touched)
	if t.long && t.keep { // others may rely on such rows
		t.touched = append(t.touched, t.guarded...)
	}
	prefix := len(t.db.ks.key())
	parts := make([]part, 0, len(t.touched))
	keys := t.touched[:0]
	for i, k := range t.touched {
		p, ok := partOf(k[prefix:])
		if bytes.Equal(k, t.db.ks.pending()) {
			p, ok = part{kind: 'u'}, true
		}
		if ok && p.kind != 'c' { // counts are up to addCount
			parts, keys = append(parts, p), append(keys, k)
		}
		if i == written-1 {
			written = len(keys)
		}
	}
	t.touched = nil
	if len(keys) == 0 {
		return nil
	}
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	// The next snapshot must not miss what this transaction does. For the tables
	// in use, the conflict with CreateSnapshot is about their definitions.
	if !slices.ContainsFunc(t.used, func(tab *Table) bool { return !tab.Temporary }) {
		if err := t.tr.AddReadConflictKey(t.db.ks.snapshots()); err != nil {
			return err
		}
	}
	s := c.snapshots
	long := c.long.On && !t.working
	if s.newest == nil && !long {
		return nil
	}
	v, err := t.readVersion()
	if err != nil {
		return err
	}
	tr, err := t.handle.CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	tr.SetReadVersion(v)
	view := tr.Snapshot()
	type old struct {
		key         fdb.Key
		at          fdb.Key // nil: only for long transactions
		saved, live fdb.FutureByteSlice
		long        bool
		sure        bool // cannot change without a conflict already
		aside       bool // stored by a large transaction
	}
	var reads []old
	history, past := t.db.ks.history(s.Last), t.db.ks.past(fdb.PastPart(v))
	if t.moving != nil {
		past = t.db.ks.past(fdb.PastPart(int64(binary.BigEndian.Uint64(t.moving))))
	}
	seen := map[string]bool{}
	since := map[part]bool{}  // indexes that are too new
	unused := map[part]bool{} // indexes that nobody reads
	plain := map[part]bool{}  // indexes whose entries change only with their row
	temporary := map[int64]bool{}
	for _, tab := range t.used {
		if tab.Temporary {
			temporary[tab.ID] = true
		}
	}
	for i, k := range keys {
		p := parts[i]
		if temporary[max(p.table, -p.table)] || seen[string(k)] {
			continue
		}
		kept := s.newest != nil && i < written && p.kind != 'u' && (p.table == 0 || s.has(p.table))
		forLong := false
		if long {
			forLong, _ = inPast(k[prefix:])
			if forLong && p.index != 0 {
				no, known := unused[p]
				if !known {
					no = c.holder(p.table) != nil && !c.has(p.table, p.index)
					unused[p] = no
					if tab := c.holder(p.table); tab != nil {
						plain[p] = slices.ContainsFunc(tab.everyIndex(), func(x *Index) bool { return x.ID == p.index && !x.Unique && x.Text == nil && x.Vector == nil })
					}
				}
				forLong = !no
			}
		}
		if kept && p.index != 0 {
			fresh, known := since[p]
			if !known {
				if tab := c.holder(p.table); tab != nil {
					fresh = slices.ContainsFunc(tab.everyIndex(), func(x *Index) bool { return x.ID == p.index && !s.hasIndex(p.table, x.Epoch) })
				}
				since[p] = fresh
			}
			kept = !fresh
		}
		if !kept && !forLong {
			continue
		}
		seen[string(k)] = true
		r := old{key: k, live: view.Get(k), long: forLong, sure: i < written && plain[p]}
		if kept {
			r.at = appendKey(history, k[prefix:]...)
			r.saved = view.Get(r.at)
		}
		reads = append(reads, r)
		if !forLong || t.moving != nil {
			continue
		}
		for _, o := range c.over { // see fdb.Over; it is going to be removed
			if aside := o.Key(k); aside != nil {
				reads = append(reads, old{key: aside, live: view.Get(aside), long: true, aside: true})
			}
		}
	}
	for _, r := range reads {
		live, err := r.live.Get()
		if err != nil {
			return err
		}
		if r.aside {
			if live != nil {
				at := fdb.PastKey(past, r.key[prefix:])
				t.written += len(at) + len(live)
				t.tr.SetPast(at, fdb.OldValue(live))
			}
			continue
		}
		if r.long && t.moving != nil {
			// The old value has not counted since the large transaction has committed.
			at, val := fdb.PastKeyAt(past, r.key[prefix:], t.moving), fdb.OldValue(live)
			t.written += len(at) + len(val)
			t.tr.SetQuietly(at, val)
		} else if r.long {
			if !r.sure {
				if err := t.tr.AddReadConflictKey(r.key); err != nil {
					return err
				}
			}
			at, val := fdb.PastKey(past, r.key[prefix:]), fdb.OldValue(live)
			t.written += len(at) + len(val)
			t.tr.SetPast(at, val)
		}
		if r.at == nil {
			continue
		}
		saved, err := r.saved.Get()
		if err != nil {
			return err
		}
		if saved != nil {
			continue
		}
		live = fdb.OldValue(live)
		t.written += len(r.at) + len(live)
		if t.moving != nil {
			t.tr.SetQuietly(r.at, live)
			continue
		}
		if err := t.tr.AddReadConflictKey(r.at); err != nil {
			return err
		}
		t.tr.Set(r.at, live)
	}
	return nil
}

// addCount changes the stored number of rows of a table.
func (t *Txn) addCount(id int64, slot int, rows int64) error {
	c, err := t.Catalog()
	if err != nil {
		return err
	}
	key := t.db.ks.count(id, slot)
	t.dirty = true
	t.tr.Add(key, binary.LittleEndian.AppendUint64(nil, uint64(rows)))
	if c.snapshots.has(id) {
		at := appendKey(t.db.ks.history(c.snapshots.Last), key[len(t.db.ks.key()):]...)
		t.tr.Add(at, binary.LittleEndian.AppendUint64(nil, uint64(-rows)))
	}
	return nil
}

// clearEach removes the keys of a small range one by one, so that snapshots and
// branches notice.
func (t *Txn) clearEach(r fdb.KeyRange) error {
	kvs, err := t.tr.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	for _, kv := range kvs {
		t.clear(kv.Key)
	}
	return err
}

// clearIndex removes the entries of an index that is not in use any more, now or
// once no snapshot needs them.
func (t *Txn) clearIndex(tab *Table, ix *Index) {
	if tab.divided != nil {
		for _, l := range tab.Leaves() {
			t.clearIndex(l, l.indexOf(ix))
		}
		return
	}
	if !tab.Temporary {
		if s := t.catalog.snapshots; s.hasIndex(tab.ID, ix.Epoch) {
			t.set(t.db.ks.grave(s.Last, tab.ID, ix.ID), nil)
			return
		}
	}
	t.clearRange(prefixRange(t.db.ks.index(tab.ID, ix.ID)))
}

// graves returns what waits for the end of snapshots, by epoch.
func (t *Txn) graves(before int64) (list []tuple.Tuple, err error) {
	prefix := t.db.ks.graves()
	r := prefixRange(prefix)
	r.End = t.db.ks.grave(before)
	kvs, err := t.tr.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	for _, kv := range kvs {
		e, err := tuple.Unpack(kv.Key[len(prefix):])
		if err != nil {
			return nil, err
		}
		list = append(list, e)
	}
	return list, err
}

// forget removes what no snapshot needs any more.
func (t *Txn) forget(s *snapshots) error {
	s.sum()
	oldest := s.oldest
	if oldest == 0 {
		oldest = s.Last + 1
	}
	list, err := t.graves(oldest)
	if err != nil {
		return err
	}
	for _, g := range list {
		if id := g[1].(int64); len(g) > 2 {
			t.clearRange(prefixRange(t.db.ks.index(id, g[2].(int64))))
		} else {
			t.clearStored(id)
		}
	}
	t.clearRange(fdb.KeyRange{Begin: fdb.Key(t.db.ks.graves()), End: t.db.ks.grave(oldest)})
	t.clearRange(fdb.KeyRange{Begin: fdb.Key(t.db.ks.histories()), End: fdb.Key(t.db.ks.history(oldest))})
	return nil
}

// CreateSnapshot takes a snapshot. Transactions that write and are about to commit
// at that moment have to be repeated.
func (d *DB) CreateSnapshot(x Snapshot) (*Snapshot, error) {
	if d.IsBranch() {
		return nil, ErrOfBranch
	}
	err := d.quiet().ddl(func(t *Txn, c *Catalog) error {
		if len(c.pending) > 0 { // a branch would not see all of them
			return largeBusy{c.pending[0]}
		}
		s, err := t.snapshotList()
		if err != nil {
			return err
		}
		if s.named(x.Name) != nil {
			return ErrSnapshotExists
		}
		if s.oldest != 0 && s.Last-s.oldest >= maxEpochs-1 {
			return ErrManySnapshots
		}
		b, err := t.tr.Get(d.ks.nextID()).Get()
		if err != nil {
			return err
		}
		if x.Below = 1; len(b) == 8 {
			x.Below = int64(binary.BigEndian.Uint64(b))
		}
		if s.newest == nil {
			if err := t.forget(s); err != nil { // what late transactions may have left
				return err
			}
		}
		s.Last++
		x.Epoch, x.Created, x.Lost = s.Last, time.Now().UTC().Truncate(time.Second), nil
		y := x
		s.List = append(s.List, &y)
		if err := t.tr.AddWriteConflictRange(prefixRange(d.ks.tables())); err != nil {
			return err
		}
		return t.putSnapshots(s)
	})
	return &x, err
}

// snapshotList reads the list for a change.
func (t *Txn) snapshotList() (*snapshots, error) {
	b, err := t.tr.Get(t.db.ks.snapshots()).Get()
	if err != nil {
		return nil, err
	}
	return decodeSnapshots(b)
}

// ChangeSnapshot lets fn change the limits of a snapshot.
func (d *DB) ChangeSnapshot(name string, fn func(*Snapshot)) error {
	return d.quiet().ddl(func(t *Txn, _ *Catalog) error {
		s, err := t.snapshotList()
		if err != nil {
			return err
		}
		x := s.named(name)
		if x == nil {
			return ErrNoSnapshot
		}
		fn(x)
		return t.putSnapshots(s)
	})
}

// dropSnapshots drops those that unwanted says, unless they have branches, and
// returns how many. The list of branches is in the keyspace of system.
func (d *DB) dropSnapshots(system *DB, unwanted func(*Snapshot) bool) (dropped, used int, err error) {
	err = d.quiet().ddl(func(t *Txn, _ *Catalog) error {
		dropped, used = 0, 0
		s, err := t.snapshotList()
		if err != nil || !slices.ContainsFunc(s.List, unwanted) {
			return err
		}
		branches, err := t.branches(system)
		if err != nil {
			return err
		}
		s.Free = slices.DeleteFunc(s.Free, func(x freed) bool { return time.Since(x.Since) > dropWait })
		s.List = slices.DeleteFunc(s.List, func(x *Snapshot) bool {
			if !unwanted(x) {
				return false
			}
			if slices.ContainsFunc(branches, func(b *Tenant) bool { return b.Branch.Epoch == x.Epoch }) {
				used++
				return false
			}
			dropped++
			for _, id := range x.Promoted {
				s.Free = append(s.Free, freed{id, time.Now().UTC().Truncate(time.Second)})
			}
			return true
		})
		if dropped == 0 {
			return nil
		}
		if err := t.forget(s); err != nil {
			return err
		}
		return t.putSnapshots(s)
	})
	return dropped, used, err
}

// DropSnapshot drops a snapshot that has no branches.
func (d *DB) DropSnapshot(system *DB, name string) error {
	dropped, used, err := d.dropSnapshots(system, func(x *Snapshot) bool { return strings.EqualFold(x.Name, name) })
	switch {
	case err != nil:
		return err
	case used > 0:
		return ErrSnapshotUsed
	case dropped == 0:
		return ErrNoSnapshot
	}
	return nil
}

// SnapshotState is a snapshot and how much there is in its history now.
type SnapshotState struct {
	*Snapshot
	History int64 // bytes, estimated
}

// Snapshots returns all snapshots, ordered by time.
func (d *DB) Snapshots() (out []SnapshotState, err error) {
	err = d.update(func(t *Txn) error {
		out = nil
		s, err := t.snapshotList()
		if err != nil || len(s.List) == 0 {
			return err
		}
		sizes, err := t.historySizes(s)
		if err != nil {
			return err
		}
		for _, x := range s.List {
			y := SnapshotState{Snapshot: x}
			for epoch, n := range sizes {
				if epoch >= x.Epoch && x.Lost == nil {
					y.History += n
				}
			}
			out = append(out, y)
		}
		return nil
	})
	return out, err
}

// historySizes estimates what each epoch keeps.
func (t *Txn) historySizes(s *snapshots) (map[int64]int64, error) {
	out := map[int64]int64{}
	if s.oldest == 0 {
		return out, nil
	}
	view, ks := t.tr.Snapshot(), t.db.ks
	list, err := t.graves(s.Last + 1)
	if err != nil {
		return nil, err
	}
	type size struct {
		epoch int64
		read  fdb.FutureInt64
	}
	var sizes []size
	ask := func(epoch int64, prefix []byte) {
		sizes = append(sizes, size{epoch, view.GetEstimatedRangeSizeBytes(prefixRange(prefix))})
	}
	for epoch := s.oldest; epoch <= s.Last; epoch++ {
		ask(epoch, ks.history(epoch))
	}
	for _, g := range list {
		if epoch, id := g[0].(int64), g[1].(int64); len(g) > 2 {
			ask(epoch, ks.index(id, g[2].(int64)))
		} else {
			ask(epoch, ks.rows(id))
			ask(epoch, ks.big(id))
			ask(epoch, ks.indexes(id))
		}
	}
	for _, x := range sizes {
		n, err := x.read.Get()
		if err != nil {
			return nil, err
		}
		out[x.epoch] += n
	}
	return out, nil
}

// CheckSnapshots gives up snapshots whose history has become too large: what
// happens in the instance matters more than its past. It returns the names of
// those and of the ones that have used up 80 % of what they may.
func (d *DB) CheckSnapshots() (lost, almost []string, err error) {
	c := d.CachedCatalog()
	if d.IsBranch() || c != nil && c.snapshots.newest == nil {
		return nil, nil, nil
	}
	list, err := d.Snapshots()
	if err != nil {
		return nil, nil, err
	}
	large := map[int64]bool{}
	for _, x := range list {
		if x.Lost == nil && x.MaxHistory > 0 && x.History > x.MaxHistory {
			large[x.Epoch] = true
		} else if x.Lost == nil && x.MaxHistory > 0 && x.History > x.MaxHistory/5*4 {
			almost = append(almost, x.Name)
		}
	}
	if len(large) == 0 {
		return nil, almost, nil
	}
	err = d.quiet().ddl(func(t *Txn, _ *Catalog) error {
		lost = nil
		s, err := t.snapshotList()
		if err != nil {
			return err
		}
		now := time.Now().UTC().Truncate(time.Second)
		for _, x := range s.List {
			if large[x.Epoch] && x.Lost == nil {
				x.Lost = &now
				lost = append(lost, x.Name)
			}
		}
		if len(lost) == 0 {
			return nil
		}
		if err := t.forget(s); err != nil {
			return err
		}
		return t.putSnapshots(s)
	})
	for _, name := range lost {
		slog.Warn("gave up a snapshot, whose history had become too large", "snapshot", name)
	}
	return lost, almost, err
}

// HistoryKeys counts what is kept for snapshots, for tests.
func (d *DB) HistoryKeys() (n int, err error) {
	err = d.update(func(t *Txn) error {
		n = 0
		for _, p := range [][]byte{d.ks.histories(), d.ks.graves()} {
			kvs, err := t.tr.Snapshot().GetRange(prefixRange(p), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			n += len(kvs)
		}
		return nil
	})
	return n, err
}
