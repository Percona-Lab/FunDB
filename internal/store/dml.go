package store

import (
	"bytes"
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/geo"
)

// DuplicateKeyError reports a primary or unique key violation. Entry has bytes of
// binary columns that are not printable as \xNN.
type DuplicateKeyError struct {
	Table *Table
	Index string
	Entry string
}

func (e *DuplicateKeyError) Error() string {
	return fmt.Sprintf("Duplicate entry '%s' for key '%s.%s'", e.Entry, e.Table.Name, e.Index)
}

func (t *Table) duplicate(ix *Index, row Row) error {
	name, cols := "PRIMARY", t.PrimaryKey
	if ix != nil {
		name, cols = ix.Name, ix.Columns
	}
	var entry bytes.Buffer
	for i, c := range cols {
		if i > 0 {
			entry.WriteByte('-')
		}
		text := row[c].String()
		if row[c].K != Bytes {
			entry.WriteString(text)
			continue
		}
		if t.Columns[c].Type == Char { // as the servers do for BINARY
			text = strings.TrimRight(text, "\x00")
		}
		for _, b := range []byte(text[:min(len(text), 100)]) {
			if b < ' ' || b > '~' {
				fmt.Fprintf(&entry, "\\x%02X", b)
			} else {
				entry.WriteByte(b)
			}
		}
	}
	return &DuplicateKeyError{Table: t, Index: name, Entry: entry.String()}
}

// weigh returns what a write counts for the limit of FoundationDB: each key is also in a
// conflict range, which has it twice, and in the history.
func weigh(key, value int) int { return 4*key + value }

func (t *Txn) set(k fdb.Key, v []byte) {
	t.dirty = true
	t.written += len(k) + len(v)
	t.weight += weigh(len(k), len(v))
	t.touched = append(t.touched, k)
	t.tr.Set(k, v)
}

// put is set, or clear if v is nil, for a key and a value that never change.
func (t *Txn) put(k string, v []byte) {
	t.dirty = true
	t.written += len(k) + len(v)
	t.weight += weigh(len(k), len(v))
	if !t.tr.Detached() {
		t.touched = append(t.touched, fdb.Bytes(k))
	}
	t.tr.Put(k, v)
}

func (t *Txn) clear(k fdb.Key) {
	t.dirty = true
	t.written += len(k)
	t.weight += weigh(len(k), 0)
	t.touched = append(t.touched, k)
	t.tr.Clear(k)
}

// clearRange removes keys that belong to nothing any more. Neither snapshots nor
// branches notice, see clearEach.
func (t *Txn) clearRange(r fdb.KeyRange) {
	t.dirty = true
	t.tr.ClearRange(r)
}

// ScanOptions controls a scan.
type ScanOptions struct {
	// Locking makes the transaction conflict with concurrent writers of what
	// it reads; otherwise it reads the transaction's snapshot.
	Locking bool
	// Lock also locks the rows, waiting for their owners unless NoWait is set.
	Lock   bool
	NoWait bool
	// Guard keeps other transactions from committing that lock the same rows without
	// waiting for this one: a row can stand for data elsewhere.
	Guard bool
	// Skip leaves out rows that others have locked. The transaction then relies
	// only on the rows it gets and not on the range, in which others are at work.
	Skip    bool
	Reverse bool
	// All tells that the caller needs all rows, which can share memory then.
	All bool
	// Firm tells that the statement would not have been allowed if there were other rows.
	Firm bool
	// Limit is the most entries to read, 0 for all.
	Limit int
	// Partial tells that the caller may stop early, so that FoundationDB
	// starts with small batches.
	Partial bool
	// KeysOnly returns only the columns an index entry holds and does not
	// read the rows.
	KeysOnly bool
	// Once tells that the transaction does not read the same again as far as the caller
	// knows. What it does read twice costs more, the rest does not stay in memory.
	Once bool
	// Columns marks the columns the caller looks at, nil for all. The others
	// may be left NULL.
	Columns []bool
	// Near tells by the bounding box whether a row may count, for a SPATIAL index.
	Near func(geo.Box) bool
	// Tally counts what the reads take, if it is wanted.
	Tally *Tally
}

// Tally is what one step of a statement reads.
type Tally struct{ Requests, Rows, Read int64 }

// asked counts requests.
func (r *Rows) asked(n int64) {
	r.tx.countRequests(n)
	if t := r.opts.Tally; t != nil {
		t.Requests += n
	}
}

// readAhead is how many rows an index scan requests at once.
const readAhead = 128

type iterator interface {
	Advance() bool
	Get() (fdb.KeyValue, error)
}

// Rows is a running read. Its first request is already on its way when it is
// created, so several reads can be started before any is awaited.
type Rows struct {
	table   *Table
	index   *Index
	view    fdb.Snapshot
	it      iterator // nil for a point read
	opts    ScanOptions
	pending []pendingRow
	drained bool

	tx   *Txn
	err  error
	r    fdb.KeyRange
	span *span // the part of r consumed so far, for locking reads
	seen int
	// ranges is how many requests for the range have been counted.
	ranges int64
	whole  *Table // if a scan can go over several parts
	last   fdb.Key
	row    fdb.Key // see Key

	space Space[Value] // if all rows are needed

	rows, size int64 // for the tenant's usage, not yet added
}

// count notes that so many bytes were read for a row.
func (r *Rows) count(size int) {
	r.rows++
	if r.size += int64(size); r.it == nil || r.size > 32<<10 || r.drained && len(r.pending) == 0 || r.opts.Tally != nil {
		r.settle()
	}
}

func (r *Rows) settle() {
	if it, ok := r.it.(interface{ Requests() int }); ok {
		if n := int64(it.Requests()); n > r.ranges {
			r.asked(n - max(r.ranges, 1)) // the first one is counted already
			r.ranges = n
		}
	}
	if r.rows > 0 {
		r.tx.countRows(r.rows, r.size)
		if t := r.opts.Tally; t != nil {
			t.Rows += r.rows
			t.Read += r.size
		}
		if !r.table.Temporary {
			r.tx.usePart(r.table, r.index).read.Add(r.rows)
		}
		r.rows, r.size = 0, 0
	}
}

// Space provides memory for slices that are all needed for the same time: for more
// of them at once the more there are.
type Space[T any] struct {
	free   []T
	blocks int
}

// Make returns n zero values.
func (s *Space[T]) Make(n int) []T {
	if len(s.free) < n {
		s.free = make([]T, n<<min(s.blocks, 5))
		s.blocks++
	}
	out := s.free[:n:n]
	s.free = s.free[n:]
	return out
}

// Clone returns a copy of list.
func (s *Space[T]) Clone(list []T) []T {
	out := s.Make(len(list))
	copy(out, list)
	return out
}

type pendingRow struct {
	entry fdb.Key // in the index
	key   fdb.Key
	val   fdb.FutureByteSlice // nil: got is the value
	got   []byte
	rest  func() ([]byte, error) // gives the whole value, if a part of it is stored apart
	lock  *lockAsked             // nil if it was not asked for yet
	// locked is set if the row is locked, and the transaction relies on it.
	locked bool
}

// view returns where to read ranges. Locking reads are snapshot reads for
// FoundationDB too, because KeepReads adds what they consumed. Reads of single
// keys are not: FoundationDB notes those by itself, at less cost.
func (t *Txn) view(tab *Table, locking bool) (fdb.Snapshot, error) {
	if locking {
		return t.tr.Snapshot(), nil
	}
	view, err := t.snapshot()
	if err == nil && t.split {
		err = t.unaltered(tab)
	}
	return view, err
}

// Point starts reading the row with the given complete primary key.
func (t *Txn) Point(tab *Table, pk []Value, o ScanOptions) *Rows {
	if tab.divided != nil {
		l, err := tab.leafOfKey(pk)
		if l == nil {
			t.use(tab)
			return &Rows{table: tab, drained: true, tx: t, err: err}
		}
		tab = l
	}
	return t.pointAt(tab, tab.keyFor(nil, pk), o)
}

// PointAt is Point for the key of a row.
func (t *Txn) PointAt(tab *Table, k fdb.Key, o ScanOptions) *Rows {
	if tab.divided != nil {
		l := tab.leafAt(k)
		if l == nil {
			return &Rows{table: tab, drained: true, tx: t, err: errUnknownPart}
		}
		tab = l
	}
	return t.pointAt(tab, k, o)
}

func (t *Txn) pointAt(tab *Table, k fdb.Key, o ScanOptions) *Rows {
	t.use(tab)
	if tab.unchecked && o.Locking {
		o.Columns = nil // see checkPart
	}
	rows := &Rows{table: tab, drained: true, tx: t, opts: o}
	var asked *lockAsked
	if o.Lock && !o.NoWait && t.sharesLocks() {
		asked = &t.askLocks([]fdb.Key{k})[0]
	} else if o.Lock {
		if rows.err = t.lockRow(k, !o.NoWait); rows.err != nil {
			if o.Skip && errors.Is(rows.err, ErrLockNoWait) {
				rows.err = nil
			}
			return rows
		}
	}
	view, err := t.view(tab, o.Locking)
	if rows.err = err; err != nil {
		return rows
	}
	rows.view = view
	rows.asked(1)
	if asked != nil {
		rows.pending = []pendingRow{{key: k, val: view.Get(k), lock: asked}}
	} else if o.Locking {
		// FoundationDB notes this read by itself, which is cheaper than
		// telling it afterwards.
		t.relyOn(&span{begin: k, noted: true})
		rows.pending = []pendingRow{{key: k, val: t.tr.Get(k), locked: true}}
	} else {
		rows.pending = []pendingRow{{key: k, val: view.Get(k)}}
	}
	return rows
}

// Scan starts reading a range of tab, or of its index ix, in key order. If tab has parts,
// the range is that of one of them, see Rebase, or of the rows of several.
func (t *Txn) Scan(tab *Table, ix *Index, r fdb.KeyRange, o ScanOptions) *Rows {
	if tab.main != nil && !tab.holds(ix, r.Begin.FDBKey()) {
		tab, ix = tab.main, tab.main.presentIndex(ix)
	}
	t.use(tab)
	whole := tab
	if tab.divided == nil {
		whole = nil
	} else if tab = whole.leafAt(r.Begin.FDBKey()); tab == nil {
		return &Rows{table: whole, tx: t, err: errUnknownPart}
	} else {
		ix = tab.indexOf(ix)
		if whole.divided.checking && o.Locking {
			o.Columns, o.KeysOnly = nil, false // see checkPart
		}
	}
	rows := &Rows{table: tab, index: ix, opts: o, tx: t, r: r, whole: whole}
	if bytes.Compare(r.Begin.FDBKey(), r.End.FDBKey()) >= 0 {
		rows.drained = true
		return rows
	}
	opts := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Reverse: o.Reverse, Limit: o.Limit}
	if o.Partial {
		opts.Mode = fdb.StreamingModeIterator
	}
	view, err := t.view(tab, o.Locking)
	if rows.err = err; err != nil {
		return rows
	}
	if o.Locking && !o.Skip {
		rows.span = &span{firm: o.Firm}
		t.relyOn(rows.span)
	}
	if o.Once {
		view = view.Once()
	}
	rows.view = view
	rows.asked(1)
	it := view.GetRange(r, opts).Iterator()
	if rows.it = it; ix == nil {
		from := tab
		if whole != nil {
			from = whole
		}
		w := from.wholeRows(view, it, o.Columns)
		if o.Partial {
			w.most = 1
		}
		rows.it = w
	}
	return rows
}

// consumed notes that the caller has seen the scan up to key k, or up to its
// end if k is nil.
func (r *Rows) consumed(k fdb.Key) {
	if r.span == nil {
		return
	}
	if k != nil {
		r.seen++
	} else if r.opts.Limit > 0 && r.seen >= r.opts.Limit {
		return // the scan did not look further than its last key
	}
	begin, end := r.r.Begin.FDBKey(), r.r.End.FDBKey()
	if k != nil && r.opts.Reverse {
		begin = k
	} else if k != nil {
		end = after(k)
	}
	r.span.begin, r.span.end = begin, end
}

// Next returns the next row, or nil after the last one.
func (r *Rows) Next() (Row, error) {
	for {
		row, err := r.next()
		if !r.opts.Skip || !errors.Is(err, ErrLockNoWait) || r.err != nil {
			return row, err
		}
	}
}

// asksAhead reports whether the locks of all rows of a scan are asked for before
// they are needed, so that not every row has to wait for an answer.
func (r *Rows) asksAhead() bool {
	return r.opts.Lock && !r.opts.NoWait && !r.opts.Partial && r.tx.sharesLocks()
}

func (r *Rows) askLocks() {
	keys := make([]fdb.Key, len(r.pending))
	for i, p := range r.pending {
		keys[i] = p.key
	}
	for i, a := range r.tx.askLocks(keys) {
		r.pending[i].lock = &a
	}
}

// looksUp tells whether an index leads to the rows, and nobody has to know which ones
// the caller has seen.
func (r *Rows) looksUp() bool {
	return r.index != nil && r.it != nil && !r.opts.KeysOnly && !r.opts.Locking
}

// Prefetch asks for the rows of the next entries of an index, so that several scans can wait for
// theirs at the same time. It returns how many are on their way. Once half of them have been used it
// asks for more, which then arrive while the caller works on the others.
func (r *Rows) Prefetch() int {
	ahead, before := readAhead, len(r.pending)
	if r.opts.Partial {
		ahead = 8
	}
	if !r.looksUp() || r.err != nil || r.drained || before > ahead/2 {
		return before
	}
	for len(r.pending) < ahead {
		if r.drained = !r.it.Advance(); r.drained {
			break
		}
		kv, err := r.it.Get()
		if r.err = err; err != nil {
			break
		}
		if !r.isNear(kv) {
			continue
		}
		var key fdb.Key
		if key, _, r.err = r.table.decodeIndexEntry(r.index, kv, false); r.err != nil {
			break
		}
		r.pending = append(r.pending, pendingRow{entry: kv.Key, key: key, val: r.view.Get(key)})
	}
	r.asked(int64(len(r.pending) - before))
	return len(r.pending)
}

func (r *Rows) next() (Row, error) {
	if r.looksUp() {
		r.Prefetch()
	}
	if r.err != nil {
		return nil, r.err
	}
	for !r.drained && (r.index == nil || r.opts.KeysOnly || len(r.pending) == 0) {
		if !r.it.Advance() {
			r.drained = true
			r.settle()
			break
		}
		kv, err := r.it.Get()
		if err != nil {
			return nil, err
		}
		if r.index == nil && r.asksAhead() {
			r.pending = append(r.pending, pendingRow{entry: kv.Key, key: kv.Key, got: kv.Value})
			for len(r.pending) < readAhead {
				if r.drained = !r.it.Advance(); r.drained {
					break
				}
				if kv, err = r.it.Get(); err != nil {
					return nil, err
				}
				r.pending = append(r.pending, pendingRow{entry: kv.Key, key: kv.Key, got: kv.Value})
			}
			r.askLocks()
			break
		}
		if r.index == nil {
			r.last = kv.Key
			r.consumed(kv.Key)
			if r.opts.Lock {
				if err := r.tx.lockRow(kv.Key, !r.opts.NoWait); err != nil {
					return nil, err
				}
				if r.opts.Skip {
					r.tx.relyOn(&span{begin: kv.Key})
				}
			}
			return r.decode(kv.Key, kv.Value)
		}
		if !r.isNear(kv) {
			r.consumed(kv.Key)
			continue
		}
		key, row, err := r.table.decodeIndexEntry(r.index, kv, r.opts.KeysOnly)
		if err != nil || row != nil {
			r.last = kv.Key
			r.consumed(kv.Key)
			r.count(len(kv.Key) + len(kv.Value))
			return row, err
		}
		r.pending = append(r.pending, pendingRow{entry: kv.Key, key: key, val: r.view.Get(key)})
		ahead := readAhead
		if r.opts.Partial {
			ahead = 8
		}
		for len(r.pending) < ahead {
			// An iterator must not be asked again after it has ended.
			if r.drained = !r.it.Advance(); r.drained {
				break
			}
			if kv, err = r.it.Get(); err != nil {
				return nil, err
			}
			if !r.isNear(kv) {
				continue
			}
			if key, _, err = r.table.decodeIndexEntry(r.index, kv, false); err != nil {
				return nil, err
			}
			r.pending = append(r.pending, pendingRow{entry: kv.Key, key: key, val: r.view.Get(key)})
		}
		r.asked(int64(len(r.pending)))
		if r.asksAhead() {
			r.askLocks()
		}
	}
	if len(r.pending) == 0 {
		if r.it != nil {
			r.consumed(nil)
		}
		return nil, nil
	}
	if r.index != nil {
		r.startApart()
	}
	p := r.pending[0]
	r.last, r.pending = p.entry, r.pending[1:]
	if r.opts.Locking && !p.locked {
		r.consumed(p.entry)
		if r.opts.Lock {
			var err error
			if p.lock != nil {
				err = r.tx.awaitLock(*p.lock, p.key)
			} else {
				err = r.tx.lockRow(p.key, !r.opts.NoWait)
			}
			if err != nil {
				if !r.opts.Skip {
					r.tx.relyOn(&span{begin: p.key})
				}
				return nil, err
			}
		}
		r.tx.relyOn(&span{begin: p.key})
	}
	v := p.got
	if p.val != nil {
		var err error
		if p.rest != nil {
			v, err = p.rest()
		} else {
			v, err = p.val.Get()
		}
		if err != nil {
			return nil, err
		}
	}
	if v == nil {
		if r.index != nil {
			return nil, fmt.Errorf("index %s of table %s refers to a missing row", r.index.Name, r.table.Name)
		}
		return nil, nil
	}
	return r.decode(p.key, v)
}

// isNear tells whether the row of an entry may count.
func (r *Rows) isNear(kv fdb.KeyValue) bool {
	if r.opts.Near == nil {
		return true
	}
	box, ok := geo.ReadBox(kv.Value)
	if ok = !ok || r.opts.Near(box); !ok { // reading it costs something too
		r.count(len(kv.Key) + len(kv.Value))
	}
	return ok
}

// Last returns the key of the last row without what is the same for all of the table, or
// of the index. So rows of several parts can be put in order.
func (r *Rows) Last() []byte {
	if r.index != nil {
		return r.last[len(r.index.prefix):]
	}
	if r.whole != nil && !bytes.HasPrefix(r.last, r.table.rowPrefix) {
		return r.last[len(r.whole.leafAt(r.last).rowPrefix):]
	}
	return r.last[len(r.table.rowPrefix):]
}

// checkPart fails if a row that was read in order to change it is in the wrong partition:
// it would not be found there afterwards.
func (r *Rows) checkPart(row Row) error {
	if l, err := r.table.whole.leaf(row); err != nil || l != r.table {
		return ErrWrongPartition
	}
	return nil
}

// Key returns the key of the last row itself, also if an index led to it.
func (r *Rows) Key() fdb.Key { return r.row }

func (r *Rows) decode(key fdb.Key, val []byte) (Row, error) {
	r.row = key
	if r.whole != nil && !bytes.HasPrefix(key, r.table.rowPrefix) {
		if r.table = r.whole.leafAt(key); r.table == nil {
			return nil, errUnknownPart
		}
	}
	if r.table.unchecked && r.opts.Locking {
		row, err := r.decoded(key, val)
		if err == nil {
			err = r.checkPart(row)
		}
		return row, err
	}
	return r.decoded(key, val)
}

func (r *Rows) decoded(key fdb.Key, val []byte) (Row, error) {
	size, err := r.table.lacks(val, r.opts.Columns, nil)
	if err == nil && size > 0 {
		val, err = r.table.completing(r.view, key, val, r.opts.Columns)()
	}
	if err != nil {
		return nil, err
	}
	r.count(len(key) + len(val))
	if r.opts.Guard {
		r.tx.guard(key)
	}
	n := len(r.table.Columns)
	if r.opts.All {
		return r.table.decodeRow(r.space.Make(n), key, val, r.opts.Columns)
	}
	return r.table.decodeRow(make(Row, n), key, val, r.opts.Columns)
}

// Batch collects the writes of one statement. Nothing reaches the FoundationDB
// transaction until Apply, so a statement that fails halfway has no effect.
type Batch struct {
	tx      *Txn
	overlay map[string][]byte // nil value: cleared
	changes []rowChange
	size    int
	weight  int
	ends    []originMark
	ahead   map[string]fdb.FutureByteSlice // reads for Conflicts that are on their way
	// Later has Update not wait for the read of each key that has to be unique. Checked
	// tells whether one is taken.
	Later bool
	later []laterCheck
	// unknown is called after the commit, see putSpatial.
	unknown []func()

	// quiet tells that nobody else reads or writes there, see Load.
	quiet bool

	// Given tells that rows come with the time of their version, and past ones by themselves.
	Given bool

	// For versioned tables: the time of the statement, when rows ended that it has changed,
	// by their keys, and which tables have no past rows.
	now   Value
	ended map[string]Value
	fresh map[*Table]bool

	// periods are the entries added to keys WITHOUT OVERLAPS, by the columns before the period.
	periods map[string][]fdb.Key
}

type laterCheck struct {
	uniqueCheck
	table *Table
	row   Row
}

// checkLater is after how many keys Update waits for the first one.
const checkLater = 1000

// Checked waits for the keys that Update has looked for.
func (b *Batch) Checked() error { return b.checked(0) }

func (b *Batch) checked(left int) error {
	for ; len(b.later) > left; b.later = b.later[1:] {
		c := b.later[0]
		if c.lock != nil {
			if err := b.tx.awaitLock(*c.lock, c.key); err != nil {
				return err
			}
		}
		if v, err := c.val.Get(); err != nil {
			return err
		} else if v != nil {
			return b.stored(c.table, c.uniqueCheck, c.row)
		}
	}
	return nil
}

// NewBatch returns an empty batch for one statement.
func (t *Txn) NewBatch() *Batch { return &Batch{tx: t, overlay: map[string][]byte{}} }

// put notes a write. Neither k nor v may change afterwards.
func (b *Batch) put(k fdb.Key, v []byte) {
	s := fdb.Text(k)
	b.size += len(k) + len(v)
	b.weight += weigh(len(k), len(v))
	b.overlay[s] = v
}

// packFrom is from how many bytes on a transaction does not keep rows as such.
const packFrom = 1 << 20

// putRow stores row under key k, or deletes it if row is nil. old is what was
// stored there, nil if nothing was.
func (b *Batch) putRow(tab *Table, k fdb.Key, old, row Row) {
	b.tx.use(tab)
	var val []byte
	var parts [][]byte
	var enc []byte
	if row != nil {
		enc = tab.EncodeRow(row, b.tx.packing())
	}
	if tab.packs {
		b.tx.unpacked += max(row.textBytes()+old.textBytes()-len(enc), 0)
	}
	large := func() bool { return b.tx.written+b.tx.unpacked+b.size > packFrom }
	if row != nil {
		if cap(enc) > len(enc)*5/4 && large() {
			enc = bytes.Clone(enc)
		}
		val, parts = tab.storedRow(enc)
	}
	b.put(k, val)
	for i, p := range parts {
		b.put(tab.partKey(k, i), p)
	}
	if old != nil {
		for i := len(parts); i < tab.parts(old); i++ {
			b.put(tab.partKey(k, i), nil)
		}
	}
	if tab.Rewrite != nil {
		b.put(b.tx.db.touched(tab, k), newMark())
	}
	c := rowChange{table: tab, key: k, row: row, old: old, added: added(old, row)}
	if large() {
		c.row, c.old, c.packed = nil, nil, noRows
		if !b.tx.split && b.tx.catalog != nil && !b.tx.logs() {
			if tab.Counting != CountBuilding {
				c.key, c.count = nil, 1
				if n := len(b.changes) - 1; n >= 0 && b.changes[n].table == tab && b.changes[n].count > 0 {
					b.changes[n].added += c.added
					b.changes[n].count++
					return
				}
			}
		} else {
			c.packed = &packedRows{row: enc}
			if old != nil {
				c.packed.old = tab.EncodeRow(old, b.tx.packing())
			}
		}
	}
	b.changes = append(b.changes, c)
}

// taken reports whether key k exists, given the pending read of its stored
// value and the statement's own earlier writes.
func (b *Batch) taken(k fdb.Key, stored fdb.FutureByteSlice) (bool, error) {
	if v, ok := b.overlay[string(k)]; ok {
		return v != nil, nil
	}
	v, err := stored.Get()
	return v != nil, err
}

type uniqueCheck struct {
	index *Index // nil: primary key
	key   fdb.Key
	val   fdb.FutureByteSlice
	over  *overlap   // instead of val for a key WITHOUT OVERLAPS
	lock  *lockAsked // if it was asked for and is not there yet
}

// duplicate returns the error for a key that exists. It waits first for whoever is
// at work on the row that has it, and who may delete it.
func (b *Batch) duplicate(tab *Table, c uniqueCheck, row Row) error {
	if _, own := b.overlay[string(c.key)]; own {
		return tab.duplicate(c.index, row)
	}
	return b.stored(tab, c, row)
}

// stored is duplicate for a key that other statements have written.
func (b *Batch) stored(tab *Table, c uniqueCheck, row Row) error {
	if c.index != nil {
		v, err := c.val.Get()
		if err != nil {
			return err
		}
		owner, err := tab.ownerKey(v)
		if err != nil {
			return err
		}
		if err := b.tx.lockRow(owner, true); err != nil {
			return err
		}
	}
	return tab.duplicate(c.index, row)
}

func (b *Batch) check(ix *Index, k fdb.Key) uniqueCheck {
	b.tx.relyOn(&span{begin: k, noted: true})
	b.tx.countRequests(1)
	return uniqueCheck{index: ix, key: k, val: b.tx.tr.Get(k)}
}

// checkRow starts to look whether row can have the key k of ix.
func (b *Batch) checkRow(tab *Table, ix *Index, k fdb.Key, row Row) uniqueCheck {
	if tab.noOverlaps(ix) {
		return uniqueCheck{index: ix, key: k, over: b.searchOverlap(tab, ix, row)}
	}
	return b.check(ix, k)
}

// Insert adds rows, failing on the first duplicate key.
func (b *Batch) Insert(tab *Table, rows []Row) error {
	b.tx.use(tab)
	keys := make([]fdb.Key, len(rows))
	leaves, err := tab.leavesOf(rows)
	if err != nil {
		return err
	}
	at := func(i int) *Table {
		if leaves != nil {
			return leaves[i]
		}
		return tab
	}
	for i, row := range rows {
		keys[i] = at(i).RowKey(row)
	}
	if err := b.tx.lockNew(b.tx.newKeys(tab, leaves, keys, rows)); err != nil {
		return err
	}
	// The reads for uniqueness run in parallel, but not further ahead than necessary: with
	// very many rows, the last ones would otherwise be too old when it is their turn.
	const ahead = 1000
	checks := make([][]uniqueCheck, min(len(rows), ahead))
	var lasts []lastRead
	if tab.past != nil {
		lasts = make([]lastRead, len(checks))
	}
	sent := 0
	for i, row := range rows {
		for ; sent < len(rows) && sent < i+ahead; sent++ {
			tab := at(sent)
			list := append(checks[sent%ahead][:0], b.checkRow(tab, nil, keys[sent], rows[sent]))
			for _, ix := range tab.Indexes {
				if k, _, unique := tab.indexEntry(ix, rows[sent]); unique {
					list = append(list, b.checkRow(tab, ix, k, rows[sent]))
				}
			}
			checks[sent%ahead] = list
			if lasts != nil && rows[sent][tab.start].IsNull() {
				lasts[sent%ahead] = b.lastEnded(tab, keys[sent])
			}
		}
		for _, c := range checks[i%ahead] {
			if c.over != nil {
				if err := b.apart(c.over, nil); err != nil {
					return err
				}
				continue
			}
			if dup, err := b.taken(c.key, c.val); err != nil {
				return err
			} else if dup {
				return b.duplicate(at(i), c, row)
			}
		}
		if lasts != nil {
			if err := b.beginNew(tab, row, lasts[i%ahead]); err != nil {
				return err
			}
		}
		b.add(at(i), keys[i], row)
	}
	return nil
}

// InsertNew adds a row for which Conflicts has just found nothing.
func (b *Batch) InsertNew(tab *Table, row Row) error {
	if tab = b.leaf(tab, row); tab == nil {
		return b.tx.broken
	}
	k := tab.RowKey(row)
	if tab.past != nil {
		if err := b.beginNew(tab, row, b.lastEnded(tab, k)); err != nil {
			return err
		}
	}
	b.add(tab, k, row)
	return nil
}

// leaf returns the part for a row that is known to have one. Should there be none
// nevertheless, the transaction cannot commit.
func (b *Batch) leaf(tab *Table, row Row) *Table {
	l, err := tab.leaf(row)
	if err != nil {
		b.tx.broken = err
		return nil
	}
	return l
}

func (b *Batch) add(tab *Table, k fdb.Key, row Row) {
	b.putRow(tab, k, nil, row)
	for _, ix := range tab.Indexes {
		k, v, _ := tab.indexEntry(ix, row)
		b.putIndex(k, v)
	}
	b.putTexts(tab, nil, row)
	if !tab.Temporary {
		b.tx.usePart(tab, nil).inserted.Add(1)
	}
}

func (b *Batch) putIndex(k fdb.Key, v []byte) {
	if v == nil {
		v = []byte{} // present but empty, as opposed to cleared
	}
	b.put(k, v)
}

// Update replaces old by row.
func (b *Batch) Update(tab *Table, old, row Row) error {
	to := tab // the part to which the row goes
	if tab.divided != nil {
		var err error
		if to, err = tab.leaf(row); err != nil {
			return err
		}
		whole := tab
		if tab = b.leaf(tab, old); tab == nil {
			return b.tx.broken
		}
		// A hidden key may be in use in the other part.
		if h := tab.hiddenColumn(); h >= 0 && to != tab {
			ids := whole
			if whole.rowIDs != nil {
				ids = whole.rowIDs
			}
			id, err := b.tx.db.AllocateIDs(ids, 1)
			if err != nil {
				return err
			}
			row = slices.Clone(row)
			row[h].N = id
		}
	}
	unused := func(ix *Index, k fdb.Key) error {
		if tab.noOverlaps(ix) {
			return b.apart(b.searchOverlap(tab, ix, row), tab.RowKey(old))
		}
		var lock *lockAsked
		if b.tx.sharesLocks() {
			lock = &b.tx.askLocks([]fdb.Key{k})[0]
		} else if err := b.tx.lockNew([]fdb.Key{k}); err != nil {
			return err
		}
		c := b.check(ix, k)
		c.lock = lock
		if _, own := b.overlay[string(k)]; !own && b.Later {
			b.later = append(b.later, laterCheck{c, to, row})
			return b.checked(checkLater)
		}
		if lock != nil {
			if err := b.tx.awaitLock(*lock, k); err != nil {
				return err
			}
		}
		dup, err := b.taken(c.key, c.val)
		if err == nil && dup {
			err = b.duplicate(to, c, row)
		}
		return err
	}
	ok, nk := tab.RowKey(old), to.RowKey(row)
	if tab.past != nil && !b.Given {
		if err := b.renewVersion(tab, old, row, nk, !bytes.Equal(ok, nk)); err != nil {
			return err
		}
	}
	if bytes.Equal(ok, nk) {
		b.putRow(tab, ok, old, row)
	} else {
		if err := unused(nil, nk); err != nil {
			return err
		}
		b.putRow(tab, ok, old, nil)
		b.putRow(to, nk, nil, row)
	}
	for i, from := range tab.Indexes {
		ix := to.Indexes[i]
		ok, ov, _ := tab.indexEntry(from, old)
		nk, nv, unique := to.indexEntry(ix, row)
		if bytes.Equal(ok, nk) && bytes.Equal(ov, nv) {
			continue
		}
		if !bytes.Equal(ok, nk) {
			if unique {
				if err := unused(ix, nk); err != nil {
					return err
				}
			}
			b.put(ok, nil)
		}
		b.putIndex(nk, nv)
	}
	b.putTexts(tab, old, row)
	if !tab.Temporary {
		b.tx.usePart(tab, nil).updated.Add(1)
	}
	return nil
}

// Delete removes a row and its index entries.
func (b *Batch) Delete(tab *Table, row Row) {
	if tab = b.leaf(tab, row); tab == nil {
		return
	}
	if tab.past != nil && !b.Given {
		b.end(tab, row)
	}
	b.remove(tab, row)
}

// remove is Delete without a trace among the past rows, for tables without partitions and
// parts of others.
func (b *Batch) remove(tab *Table, row Row) {
	b.putRow(tab, tab.RowKey(row), row, nil)
	for _, ix := range tab.Indexes {
		k, _, _ := tab.indexEntry(ix, row)
		b.put(k, nil)
	}
	b.putTexts(tab, row, nil)
	if !tab.Temporary {
		b.tx.usePart(tab, nil).deleted.Add(1)
	}
}

// Expect starts what Conflicts needs for rows, so that it does not have to wait for each
// of them.
func (b *Batch) Expect(tab *Table, rows []Row) error {
	b.tx.use(tab)
	keys := make([]fdb.Key, len(rows))
	leaves, err := tab.leavesOf(rows)
	if err != nil {
		return err
	}
	for i, row := range rows {
		if leaves != nil {
			tab = leaves[i]
		}
		keys[i] = tab.RowKey(row)
	}
	if err := b.tx.lockNew(b.tx.newKeys(tab, leaves, keys, rows)); err != nil {
		return err
	}
	view := b.tx.tr.Snapshot()
	b.ahead = make(map[string]fdb.FutureByteSlice, len(rows))
	read := func(k fdb.Key) {
		if b.ahead[string(k)] == nil {
			b.tx.countRequests(1)
			b.ahead[string(k)] = view.Get(k)
		}
	}
	for i, row := range rows {
		read(keys[i])
		if leaves != nil {
			tab = leaves[i]
		}
		for _, ix := range tab.Indexes {
			if k, _, unique := tab.indexEntry(ix, row); unique {
				read(k)
			}
		}
	}
	return nil
}

// Conflicts returns the rows that keep row from being inserted because they have
// the same primary or unique key, in the order of the keys. They are locked.
func (b *Batch) Conflicts(tab *Table, row Row) (out []Row, err error) {
	b.tx.use(tab)
	if tab, err = tab.leaf(row); err != nil {
		return nil, err
	}
	view := b.tx.tr.Snapshot()
	read := func(k fdb.Key) ([]byte, error) {
		if v, ok := b.overlay[string(k)]; ok {
			return v, nil
		}
		b.tx.relyOn(&span{begin: k})
		if f := b.ahead[string(k)]; f != nil {
			return f.Get()
		}
		return view.Get(k).Get()
	}
	keys := []fdb.Key{tab.RowKey(row)}
	if b.ahead[string(keys[0])] == nil { // else Expect has the locks
		if err := b.tx.lockNew(b.tx.newKeys(tab, nil, keys, []Row{row})); err != nil {
			return nil, err
		}
	}
	for _, ix := range tab.Indexes {
		if tab.noOverlaps(ix) {
			continue
		}
		if k, _, unique := tab.indexEntry(ix, row); unique {
			v, err := read(k)
			if err != nil {
				return nil, err
			}
			if v != nil {
				owner, err := tab.ownerKey(v)
				if err != nil {
					return nil, err
				}
				keys = append(keys, owner)
			}
		}
	}
	for _, ix := range tab.periodKeys(row) {
		found, err := b.owners(b.searchOverlap(tab, ix, row), math.MaxInt, true)
		if err != nil {
			return nil, err
		}
		for _, pk := range found {
			keys = append(keys, appendKey(tab.rowPrefix, pk...))
		}
	}
	for i, k := range keys {
		if slices.ContainsFunc(keys[:i], func(o fdb.Key) bool { return bytes.Equal(o, k) }) {
			continue
		}
		if err := b.tx.lockRow(k, true); err != nil {
			return nil, err
		}
		v, err := read(k)
		if err != nil {
			return nil, err
		}
		if v == nil {
			continue
		}
		if _, own := b.overlay[string(k)]; own {
			v, err = tab.assembled(k, v, b.overlay)
		} else {
			v, err = tab.complete(view, k, v)
		}
		if err != nil {
			return nil, err
		}
		old, err := tab.DecodeRow(k, v)
		if err != nil {
			return nil, err
		}
		out = append(out, old)
	}
	return out, nil
}

// Duplicate returns the error for row, which cannot be stored because of old.
func (t *Table) Duplicate(old, row Row) error {
	for _, ix := range t.periodKeys(row) {
		if t.overlapping(ix, old, row) {
			return t.duplicate(ix, row)
		}
	}
	if !bytes.Equal(t.RowKey(old), t.RowKey(row)) {
		for _, ix := range t.Indexes {
			if k, _, unique := t.indexEntry(ix, row); unique {
				if o, _, _ := t.indexEntry(ix, old); bytes.Equal(k, o) {
					return t.duplicate(ix, row)
				}
			}
		}
	}
	return t.duplicate(nil, row)
}

// Apply moves the collected writes into the transaction.
func (b *Batch) Apply() {
	for i := 0; i < len(b.changes); {
		tab, n := b.changes[i].table, 0
		for ; i < len(b.changes) && b.changes[i].table == tab; i++ {
			n += max(b.changes[i].count, 1)
		}
		b.tx.db.noteChanges(tab, n)
	}
	b.tx.tally(b.changes, 1)
	b.tx.placed = append(b.tx.placed, b.unknown...)
	b.unknown = nil
	if b.tx.split {
		b.tx.behind = append(b.tx.behind, b.changes...)
	}
	for _, e := range b.ends {
		b.tx.origins = append(b.tx.origins, originMark{len(b.tx.changes) + e.changes, e.origin, e.server})
	}
	if b.tx.keep || b.tx.catalog == nil || b.tx.logs() {
		if len(b.tx.changes) == 0 {
			b.tx.changes = b.changes
		} else {
			b.tx.changes = append(b.tx.changes, b.changes...)
		}
	}
	if b.tx.keep {
		b.tx.log = slices.Grow(b.tx.log, len(b.overlay))
		for k, v := range b.overlay {
			b.tx.log = append(b.tx.log, write{fdb.Bytes(k), v})
		}
	}
	if b.quiet {
		b.tx.dirty = true
		for k, v := range b.overlay {
			b.tx.written += len(k) + len(v)
			b.tx.tr.SetQuietly(fdb.Bytes(k), v)
		}
	} else if b.tx.tr.Detached() && b.tx.tr.Take(b.overlay) {
		b.tx.dirty = true
		for k, v := range b.overlay {
			b.tx.written += len(k) + len(v)
			b.tx.weight += weigh(len(k), len(v))
		}
	} else {
		for k, v := range b.overlay {
			b.tx.put(k, v)
		}
	}
	b.overlay, b.changes = nil, nil
}

// Violation describes an inconsistency found by CheckTable.
type Violation string

// CheckTable verifies that the table's indexes and rows agree. It reads
// everything in one transaction, so it is meant for tests on small tables.
func (d *DB) CheckTable(schema, name string) (rows int, bad []Violation, err error) {
	err = d.update(func(tx *Txn) error {
		rows, bad = 0, nil
		c, err := tx.Catalog()
		if err != nil {
			return err
		}
		tab := c.Table(schema, name)
		if tab == nil {
			return ErrNoTable
		}
		want := map[string][]byte{}
		var all []Row // for VECTOR indexes
		began := map[string]Value{}
		var kvs []fdb.KeyValue
		for _, l := range tab.Leaves() {
			scan, inLeaf := tx.Scan(l, nil, l.ScanRange(nil, nil, nil, nil), ScanOptions{}), 0
			for {
				r, err := scan.Next()
				if err != nil {
					return err
				}
				if r == nil {
					break
				}
				inLeaf++
				if tab.past != nil {
					began[string(tab.RowKey(r))] = r[tab.start]
				}
				if o, err := tab.leaf(r); tab.Divided() && !l.unchecked && (err != nil || o != l) {
					bad = append(bad, Violation(fmt.Sprintf("row %s is not in the partition where it belongs", describe(l.RowKey(r)))))
				}
				for _, ix := range l.everyIndex() {
					if ix.Vector != nil {
						all = append(all, r)
						continue
					}
					l.entries(ix, r, func(k fdb.Key, v []byte) { want[string(k)] = v })
				}
			}
			rows += inLeaf
			wrong, err := tx.checkParts(l)
			if err != nil {
				return err
			}
			bad = append(bad, wrong...)
			if wrong, err = tx.checkCount(l, inLeaf); err != nil {
				return err
			}
			bad = append(bad, wrong...)
			entries, err := tx.tr.Snapshot().GetRange(prefixRange(d.ks.indexes(l.ID)),
				fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			kvs = append(kvs, entries...)
		}
		if tab.Divided() {
			wrong, err := tx.checkCount(tab, rows)
			if err != nil {
				return err
			}
			bad = append(bad, wrong...)
		}
		for _, check := range []func() ([]Violation, error){
			func() ([]Violation, error) { return tx.checkVersions(tab, want, began) },
			func() ([]Violation, error) { return tx.checkPeriods(tab) },
		} {
			wrong, err := check()
			if err != nil {
				return err
			}
			bad = append(bad, wrong...)
		}
		// Dropped indexes may still be there for snapshots, and in a branch those that
		// the instance has added.
		others := map[[2]int64]bool{}
		buried, err := tx.graves(math.MaxInt64)
		if err != nil {
			return err
		}
		for _, g := range buried {
			if len(g) > 2 {
				others[[2]int64{g[1].(int64), g[2].(int64)}] = true
			}
		}
		for _, ix := range tab.FullText {
			if ix.Vector != nil {
				wrong, err := tx.checkVectors(tab, ix, all)
				if err != nil {
					return err
				}
				bad = append(bad, wrong...)
				others[[2]int64{tab.ID, ix.ID}] = true
			}
		}
		for _, kv := range kvs {
			p, _ := partOf(kv.Key[len(d.ks.key()):])
			own := tab
			if tab.Divided() {
				own = tab.leafAt(kv.Key)
			}
			if others[[2]int64{p.table, p.index}] || d.IsBranch() && !slices.Contains(tab.pastParts(), p.index) && !slices.ContainsFunc(own.everyIndex(), func(x *Index) bool { return x.ID == p.index }) {
				continue
			}
			v, ok := want[string(kv.Key)]
			if !ok && isLevelOf(tab, kv.Key) {
				continue // of rows that were there
			}
			if !ok || !bytes.Equal(v, kv.Value) {
				bad = append(bad, Violation(fmt.Sprintf("index entry %s without matching row", describe(kv.Key))))
			}
			delete(want, string(kv.Key))
		}
		for k := range want {
			bad = append(bad, Violation(fmt.Sprintf("missing index entry %s", describe(fdb.Key(k)))))
		}
		return nil
	})
	return rows, bad, err
}

func describe(k fdb.Key) (text string) {
	defer func() {
		if recover() != nil { // the entries of spatial indexes are no tuples
			text = k.String()
		}
	}()
	if t, err := tuple.Unpack(k); err == nil {
		return t.String()
	}
	return k.String()
}

// Orphans counts the keys of rows and indexes that belong to no table. They
// remain if a server stops while sessions have temporary tables. Like
// CheckTable it is meant for tests.
func (d *DB) Orphans() (n int, err error) {
	err = d.update(func(tx *Txn) error {
		n = 0
		c, err := tx.Catalog()
		if err != nil {
			return err
		}
		known := map[int64]bool{}
		for _, s := range c.Schemas {
			for _, t := range s.Tables {
				known[t.ID] = true
				for _, id := range t.Partitioning.ids() {
					known[id] = true
				}
				if t.Rewrite != nil {
					known[t.Rewrite.ID] = true
					for _, run := range t.Rewrite.Parts {
						for id := run[0]; id <= run[1]; id++ {
							known[id] = true
						}
					}
				}
			}
		}
		buried, err := tx.graves(math.MaxInt64)
		if err != nil {
			return err
		}
		for _, g := range buried {
			known[g[1].(int64)] = true
		}
		for _, kind := range []string{"r", "b", "i", "c", "p", "w"} {
			prefix := d.ks.key(kind)
			kvs, err := tx.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			for _, kv := range kvs {
				if id, _, ok := tupleInt(kv.Key[len(prefix):]); !ok || !known[id] {
					n++
				}
			}
		}
		return nil
	})
	return n, err
}
