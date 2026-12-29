package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"slices"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

// DuplicateKeyError reports a primary or unique key violation.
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
		entry.WriteString(row[c].String())
	}
	return &DuplicateKeyError{Table: t, Index: name, Entry: entry.String()}
}

func (t *Txn) set(k fdb.Key, v []byte) {
	t.dirty = true
	t.written += len(k) + len(v)
	t.tr.Set(k, v)
}

func (t *Txn) clear(k fdb.Key) {
	t.dirty = true
	t.written += len(k)
	t.tr.Clear(k)
}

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
	// Skip leaves out rows that others have locked. The transaction then relies
	// only on the rows it gets and not on the range, in which others are at work.
	Skip    bool
	Reverse bool
	// All tells that the caller needs all rows, which can share memory then.
	All bool
	// Limit is the most entries to read, 0 for all.
	Limit int
	// Partial tells that the caller may stop early, so that FoundationDB
	// starts with small batches.
	Partial bool
	// KeysOnly returns only the columns an index entry holds and does not
	// read the rows.
	KeysOnly bool
	// Columns marks the columns the caller looks at, nil for all. The others
	// may be left NULL.
	Columns []bool
}

// readAhead is how many rows an index scan requests at once.
const readAhead = 128

// Rows is a running read. Its first request is already on its way when it is
// created, so several reads can be started before any is awaited.
type Rows struct {
	table   *Table
	index   *Index
	view    fdb.Snapshot
	it      *fdb.RangeIterator // nil for a point read
	opts    ScanOptions
	pending []pendingRow
	drained bool

	tx   *Txn
	err  error
	r    fdb.KeyRange
	span *span // the part of r consumed so far, for locking reads
	seen int

	space Space[Value] // if all rows are needed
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
	val   fdb.FutureByteSlice
}

// view returns where to read. Locking reads are snapshot reads for
// FoundationDB too, because KeepReads adds what they consumed.
func (t *Txn) view(locking bool) (fdb.Snapshot, error) {
	if locking {
		return t.tr.Snapshot(), nil
	}
	return t.snapshot()
}

// Point starts reading the row with the given complete primary key.
func (t *Txn) Point(tab *Table, pk []Value, o ScanOptions) *Rows {
	t.use(tab)
	k := tab.keyFor(nil, pk)
	rows := &Rows{table: tab, drained: true, tx: t, opts: o}
	if o.Lock {
		if rows.err = t.lockRow(k, !o.NoWait); rows.err != nil {
			if o.Skip && errors.Is(rows.err, ErrLockNoWait) {
				rows.err = nil
			}
			return rows
		}
	}
	view, err := t.view(o.Locking)
	if rows.err = err; err != nil {
		return rows
	}
	if o.Locking {
		t.relyOn(&span{k, after(k)})
	}
	rows.view = view
	rows.pending = []pendingRow{{nil, k, view.Get(k)}}
	return rows
}

// Scan starts reading a range of tab, or of its index ix, in key order.
func (t *Txn) Scan(tab *Table, ix *Index, r fdb.KeyRange, o ScanOptions) *Rows {
	t.use(tab)
	rows := &Rows{table: tab, index: ix, opts: o, tx: t, r: r}
	if bytes.Compare(r.Begin.FDBKey(), r.End.FDBKey()) >= 0 {
		rows.drained = true
		return rows
	}
	opts := fdb.RangeOptions{Mode: fdb.StreamingModeWantAll, Reverse: o.Reverse, Limit: o.Limit}
	if o.Partial {
		opts.Mode = fdb.StreamingModeIterator
	}
	view, err := t.view(o.Locking)
	if rows.err = err; err != nil {
		return rows
	}
	if o.Locking && !o.Skip {
		rows.span = &span{}
		t.relyOn(rows.span)
	}
	rows.view = view
	rows.it = view.GetRange(r, opts).Iterator()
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

func (r *Rows) next() (Row, error) {
	if r.err != nil {
		return nil, r.err
	}
	for !r.drained && (r.index == nil || r.opts.KeysOnly || len(r.pending) == 0) {
		if !r.it.Advance() {
			r.drained = true
			break
		}
		kv, err := r.it.Get()
		if err != nil {
			return nil, err
		}
		if r.index == nil {
			r.consumed(kv.Key)
			if r.opts.Lock {
				if err := r.tx.lockRow(kv.Key, !r.opts.NoWait); err != nil {
					return nil, err
				}
				if r.opts.Skip {
					r.tx.relyOn(&span{kv.Key, after(kv.Key)})
				}
			}
			return r.decode(kv.Key, kv.Value)
		}
		key, row, err := r.table.decodeIndexEntry(r.index, kv, r.opts.KeysOnly)
		if err != nil || row != nil {
			r.consumed(kv.Key)
			return row, err
		}
		r.pending = append(r.pending, pendingRow{kv.Key, key, r.view.Get(key)})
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
			if key, _, err = r.table.decodeIndexEntry(r.index, kv, false); err != nil {
				return nil, err
			}
			r.pending = append(r.pending, pendingRow{kv.Key, key, r.view.Get(key)})
		}
	}
	if len(r.pending) == 0 {
		if r.it != nil {
			r.consumed(nil)
		}
		return nil, nil
	}
	p := r.pending[0]
	r.pending = r.pending[1:]
	if r.opts.Locking {
		r.consumed(p.entry)
		if r.opts.Lock {
			if err := r.tx.lockRow(p.key, !r.opts.NoWait); err != nil {
				if !r.opts.Skip {
					r.tx.relyOn(&span{p.key, after(p.key)})
				}
				return nil, err
			}
		}
		r.tx.relyOn(&span{p.key, after(p.key)})
	}
	v, err := p.val.Get()
	if err != nil {
		return nil, err
	}
	if v == nil {
		if r.index != nil {
			return nil, fmt.Errorf("index %s of table %s refers to a missing row", r.index.Name, r.table.Name)
		}
		return nil, nil
	}
	return r.decode(p.key, v)
}

func (r *Rows) decode(key fdb.Key, val []byte) (Row, error) {
	val, err := r.table.complete(r.view, key, val)
	if err != nil {
		return nil, err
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
	order   []string
	changes []rowChange
	ends    []originMark
}

// NewBatch returns an empty batch for one statement.
func (t *Txn) NewBatch() *Batch { return &Batch{tx: t, overlay: map[string][]byte{}} }

func (b *Batch) put(k fdb.Key, v []byte) {
	s := string(k)
	if _, seen := b.overlay[s]; !seen {
		b.order = append(b.order, s)
	}
	b.overlay[s] = v
}

// putRow stores row under key k, or deletes it if row is nil. old is what was
// stored there, nil if nothing was.
func (b *Batch) putRow(tab *Table, k fdb.Key, old, row Row) {
	b.tx.use(tab)
	var val []byte
	var parts [][]byte
	if row != nil {
		val, parts = storedRow(tab.EncodeRow(row))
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
	b.changes = append(b.changes, rowChange{tab, k, row, old, added(old, row)})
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
}

func (b *Batch) check(ix *Index, k fdb.Key) uniqueCheck {
	b.tx.relyOn(&span{k, after(k)})
	return uniqueCheck{ix, k, b.tx.tr.Snapshot().Get(k)}
}

// Insert adds rows, failing on the first duplicate key.
func (b *Batch) Insert(tab *Table, rows []Row) error {
	// Send all uniqueness reads first so that they run in parallel.
	checks := make([][]uniqueCheck, len(rows))
	for i, row := range rows {
		k := tab.RowKey(row)
		// Whoever has just written this row decides whether it is a duplicate.
		if waited, err := b.tx.db.locks.acquire(b.tx, string(k), true); err != nil {
			return err
		} else if waited {
			if err := b.tx.checkStale(k); err != nil {
				return err
			}
		}
		checks[i] = append(checks[i], b.check(nil, k))
		for _, ix := range tab.Indexes {
			if k, _, unique := tab.indexEntry(ix, row); unique {
				checks[i] = append(checks[i], b.check(ix, k))
			}
		}
	}
	for i, row := range rows {
		for _, c := range checks[i] {
			if dup, err := b.taken(c.key, c.val); err != nil {
				return err
			} else if dup {
				return tab.duplicate(c.index, row)
			}
		}
		b.putRow(tab, checks[i][0].key, nil, row)
		for _, ix := range tab.Indexes {
			k, v, _ := tab.indexEntry(ix, row)
			b.putIndex(k, v)
		}
	}
	return nil
}

func (b *Batch) putIndex(k fdb.Key, v []byte) {
	if v == nil {
		v = []byte{} // present but empty, as opposed to cleared
	}
	b.put(k, v)
}

// Update replaces old by row.
func (b *Batch) Update(tab *Table, old, row Row) error {
	unused := func(ix *Index, k fdb.Key) error {
		c := b.check(ix, k)
		dup, err := b.taken(c.key, c.val)
		if err == nil && dup {
			err = tab.duplicate(ix, row)
		}
		return err
	}
	ok, nk := tab.RowKey(old), tab.RowKey(row)
	if bytes.Equal(ok, nk) {
		b.putRow(tab, ok, old, row)
	} else {
		if err := unused(nil, nk); err != nil {
			return err
		}
		b.putRow(tab, ok, old, nil)
		b.putRow(tab, nk, nil, row)
	}
	for _, ix := range tab.Indexes {
		ok, ov, _ := tab.indexEntry(ix, old)
		nk, nv, unique := tab.indexEntry(ix, row)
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
	return nil
}

// Delete removes a row and its index entries.
func (b *Batch) Delete(tab *Table, row Row) {
	b.putRow(tab, tab.RowKey(row), row, nil)
	for _, ix := range tab.Indexes {
		k, _, _ := tab.indexEntry(ix, row)
		b.put(k, nil)
	}
}

// Conflicts returns the rows that keep row from being inserted because they have
// the same primary or unique key, in the order of the keys. They are locked.
func (b *Batch) Conflicts(tab *Table, row Row) (out []Row, err error) {
	view := b.tx.tr.Snapshot()
	read := func(k fdb.Key) ([]byte, error) {
		if v, ok := b.overlay[string(k)]; ok {
			return v, nil
		}
		b.tx.relyOn(&span{k, after(k)})
		return view.Get(k).Get()
	}
	keys := []fdb.Key{tab.RowKey(row)}
	for _, ix := range tab.Indexes {
		if k, _, unique := tab.indexEntry(ix, row); unique {
			pk, err := read(k)
			if err != nil {
				return nil, err
			}
			if pk != nil {
				keys = append(keys, appendKey(tab.rowPrefix, pk...))
			}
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
		if v[0] == bigFormat {
			if _, own := b.overlay[string(k)]; own {
				size, _ := binary.Uvarint(v[1:])
				v = nil
				for n := 0; uint64(len(v)) < size; n++ {
					v = append(v, b.overlay[string(tab.partKey(k, n))]...)
				}
			} else if v, err = tab.complete(view, k, v); err != nil {
				return nil, err
			}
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
		from := i
		for i++; i < len(b.changes) && b.changes[i].table == b.changes[from].table; i++ {
		}
		b.tx.db.noteChanges(b.changes[from].table, i-from)
	}
	b.tx.tally(b.changes, 1)
	if b.tx.split {
		b.tx.behind = append(b.tx.behind, b.changes...)
	}
	for _, e := range b.ends {
		b.tx.origins = append(b.tx.origins, originMark{len(b.tx.changes) + e.changes, e.origin, e.server})
	}
	if b.tx.keep || b.tx.catalog == nil || b.tx.logs() {
		b.tx.changes = append(b.tx.changes, b.changes...)
	}
	for _, k := range b.order {
		if b.tx.keep {
			b.tx.log = append(b.tx.log, write{fdb.Key(k), b.overlay[k]})
		}
		if v := b.overlay[k]; v == nil {
			b.tx.clear(fdb.Key(k))
		} else {
			b.tx.set(fdb.Key(k), v)
		}
	}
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
		scan := tx.Scan(tab, nil, tab.ScanRange(nil, nil, nil, nil), ScanOptions{})
		for {
			r, err := scan.Next()
			if err != nil {
				return err
			}
			if r == nil {
				break
			}
			rows++
			for _, ix := range tab.Indexes {
				k, v, _ := tab.indexEntry(ix, r)
				want[string(k)] = v
			}
		}
		if bad, err = tx.checkCount(tab, rows); err != nil {
			return err
		}
		kvs, err := tx.tr.Snapshot().GetRange(prefixRange(d.ks.indexes(tab.ID)),
			fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
		if err != nil {
			return err
		}
		for _, kv := range kvs {
			v, ok := want[string(kv.Key)]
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

func describe(k fdb.Key) string {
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
			}
		}
		for _, kind := range []string{"r", "b", "i", "c", "p"} {
			prefix := d.ks.key(kind)
			kvs, err := tx.tr.Snapshot().GetRange(prefixRange(prefix), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			for _, kv := range kvs {
				t, err := tuple.Unpack(kv.Key[len(prefix):])
				if err != nil {
					return err
				}
				if id, ok := t[0].(int64); !ok || !known[id] {
					n++
				}
			}
		}
		return nil
	})
	return n, err
}
