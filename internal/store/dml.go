package store

import (
	"bytes"
	"errors"
	"fmt"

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
	t.tr.Set(k, v)
}

func (t *Txn) clear(k fdb.Key) {
	t.dirty = true
	t.tr.Clear(k)
}

func (t *Txn) clearRange(r fdb.KeyRange) {
	t.dirty = true
	t.tr.ClearRange(r)
}

// PendingRow is a row read that has been sent but not awaited.
type PendingRow struct {
	table *Table
	key   fdb.Key
	val   fdb.FutureByteSlice
}

// GetRow starts reading one row by its complete primary key. A locking read
// makes the transaction conflict with concurrent writers of the row; a plain
// one reads the transaction's snapshot.
func (t *Txn) GetRow(tab *Table, pk []Value, locking bool) PendingRow {
	k := tab.PointKey(pk)
	if locking {
		return PendingRow{tab, k, t.tr.Get(k)}
	}
	return PendingRow{tab, k, t.tr.Snapshot().Get(k)}
}

// Wait returns the row, or nil if it does not exist.
func (p PendingRow) Wait() (Row, error) {
	v, err := p.val.Get()
	if err != nil || v == nil {
		return nil, err
	}
	return p.table.DecodeRow(p.key, v)
}

// Cancel abandons the read.
func (p PendingRow) Cancel() { p.val.Cancel() }

// Scan calls fn for each row in r, in primary key order, until it returns
// false. whole tells that the caller expects to read all of r, which lets
// FoundationDB send large batches from the start.
func (t *Txn) Scan(tab *Table, r fdb.KeyRange, locking, whole bool, fn func(Row) (bool, error)) error {
	if bytes.Compare(r.Begin.FDBKey(), r.End.FDBKey()) >= 0 {
		return nil
	}
	opts := fdb.RangeOptions{Mode: fdb.StreamingModeIterator}
	if whole {
		opts.Mode = fdb.StreamingModeWantAll
	}
	var it *fdb.RangeIterator
	if locking {
		it = t.tr.GetRange(r, opts).Iterator()
	} else {
		it = t.tr.Snapshot().GetRange(r, opts).Iterator()
	}
	for it.Advance() {
		kv, err := it.Get()
		if err != nil {
			return err
		}
		row, err := tab.DecodeRow(kv.Key, kv.Value)
		if err != nil {
			return err
		}
		if more, err := fn(row); err != nil || !more {
			return err
		}
	}
	return nil
}

// Batch collects the writes of one statement. Nothing reaches the FoundationDB
// transaction until Apply, so a statement that fails halfway has no effect.
type Batch struct {
	tx      *Txn
	overlay map[string][]byte // nil value: cleared
	order   []string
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
	return uniqueCheck{ix, k, b.tx.tr.Get(k)}
}

// Insert adds rows, failing on the first duplicate key.
func (b *Batch) Insert(tab *Table, rows []Row) error {
	// Send all uniqueness reads first so that they run in parallel.
	checks := make([][]uniqueCheck, len(rows))
	for i, row := range rows {
		checks[i] = append(checks[i], b.check(nil, tab.RowKey(row)))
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
		b.put(checks[i][0].key, tab.EncodeRow(row))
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

// Update replaces old by row. The primary key must be the same.
func (b *Batch) Update(tab *Table, old, row Row) error {
	for _, ix := range tab.Indexes {
		ok, _, _ := tab.indexEntry(ix, old)
		nk, nv, unique := tab.indexEntry(ix, row)
		if bytes.Equal(ok, nk) {
			continue
		}
		if unique {
			c := b.check(ix, nk)
			if dup, err := b.taken(c.key, c.val); err != nil {
				return err
			} else if dup {
				return tab.duplicate(ix, row)
			}
		}
		b.put(ok, nil)
		b.putIndex(nk, nv)
	}
	b.put(tab.RowKey(row), tab.EncodeRow(row))
	return nil
}

// Delete removes a row and its index entries.
func (b *Batch) Delete(tab *Table, row Row) {
	b.put(tab.RowKey(row), nil)
	for _, ix := range tab.Indexes {
		k, _, _ := tab.indexEntry(ix, row)
		b.put(k, nil)
	}
}

// Apply moves the collected writes into the transaction.
func (b *Batch) Apply() {
	for _, k := range b.order {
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
			return errors.New("no such table")
		}
		want := map[string][]byte{}
		err = tx.Scan(tab, tab.ScanRange(nil, nil, nil), false, true, func(r Row) (bool, error) {
			rows++
			for _, ix := range tab.Indexes {
				k, v, _ := tab.indexEntry(ix, r)
				want[string(k)] = v
			}
			return true, nil
		})
		if err != nil {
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
