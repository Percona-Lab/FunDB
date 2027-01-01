package store

import (
	"bytes"
	"slices"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Keys WITHOUT OVERLAPS end with the end and the start of a period: rows with the same
// columns before them must not have periods that overlap. As none do, the entries of such
// rows are in the order of both. The first one that ends after a new period starts is the
// only one that has to be looked at.

// noOverlaps tells whether ix, nil for the primary key, is such a key.
func (t *Table) noOverlaps(ix *Index) bool {
	if ix == nil {
		return t.KeyPeriod
	}
	return ix.Period
}

// Overlaps tells whether t has a key WITHOUT OVERLAPS.
func (t *Table) Overlaps() bool {
	for _, ix := range t.Indexes {
		if ix.Period {
			return true
		}
	}
	return t.KeyPeriod
}

// periodKey returns the columns of a key WITHOUT OVERLAPS, and how many come before the period.
func (t *Table) periodKey(ix *Index) (cols []int, n int) {
	cols = t.PrimaryKey
	if ix != nil {
		cols = ix.Columns
	}
	return cols, len(cols) - 2
}

// overlap is a running search for rows whose periods overlap that of row.
type overlap struct {
	table  *Table
	index  *Index
	row    Row
	prefix fdb.Key // of the entries with the same columns before the period
	it     *fdb.RangeIterator
	span   *span
	begin  fdb.Key
}

func (b *Batch) searchOverlap(tab *Table, ix *Index, row Row) *overlap {
	cols, n := tab.periodKey(ix)
	vals := make([]Value, n)
	for i := range vals {
		vals[i] = row[cols[i]]
	}
	o := &overlap{table: tab, index: ix, row: row, prefix: tab.keyFor(ix, vals), span: &span{}}
	r := tab.ScanRange(ix, vals, &Bound{Value: row[cols[n+1]]}, nil)
	o.begin = r.Begin.FDBKey()
	b.tx.relyOn(o.span)
	b.tx.countRequests(1)
	o.it = b.tx.tr.Snapshot().GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeIterator}).Iterator()
	return o
}

// starts tells whether the period with the given key starts before that of o ends, and
// whether it ends after that of o starts.
func (o *overlap) starts(k fdb.Key) (early, late bool, err error) {
	cols, n := o.table.periodKey(o.index)
	at := o.table.rowPrefix
	if o.index != nil {
		at = o.index.prefix
	}
	other := make(Row, len(o.table.Columns))
	if err := o.table.decodeKey(other, k[len(at):], cols, nil); err != nil {
		return false, false, err
	}
	end, start := cols[n], cols[n+1]
	less := func(a, b Value) bool {
		return bytes.Compare(packValues(nil, Row{a}, []int{0}), packValues(nil, Row{b}, []int{0})) < 0
	}
	return less(other[start], o.row[end]), less(o.row[start], other[end]), nil
}

// owners returns the primary keys, as in row keys, of up to limit rows that overlap. Those
// that the batch has removed do not count, those that it has added do. add tells that the
// row of the search is about to be one of them.
func (b *Batch) owners(o *overlap, limit int, add bool) (out [][]byte, err error) {
	owner := func(k fdb.Key, v []byte) []byte {
		if o.index == nil {
			return k[len(o.table.rowPrefix):]
		}
		pk, _, _ := splitEntry(v)
		return pk
	}
	seen := false
	for len(out) < limit {
		if !o.it.Advance() {
			seen = true
			break
		}
		kv, err := o.it.Get()
		if err != nil {
			return nil, err
		}
		o.span.begin, o.span.end = o.begin, after(kv.Key)
		if early, _, err := o.starts(kv.Key); err != nil {
			return nil, err
		} else if !early {
			break
		}
		if _, own := b.overlay[string(kv.Key)]; !own {
			out = append(out, owner(kv.Key, kv.Value))
		}
	}
	if seen {
		o.span.begin, o.span.end = o.begin, prefixRange(o.prefix).End.FDBKey()
	}
	near := b.periods[string(o.prefix)]
	for _, k := range near {
		if v := b.overlay[string(k)]; v != nil && len(out) < limit {
			if early, late, err := o.starts(k); err != nil {
				return nil, err
			} else if early && late {
				out = append(out, owner(k, v))
			}
		}
	}
	if add {
		if b.periods == nil {
			b.periods = map[string][]fdb.Key{}
		}
		k := o.table.RowKey(o.row)
		if o.index != nil {
			k, _, _ = o.table.indexEntry(o.index, o.row)
		}
		b.periods[string(o.prefix)] = append(near, k)
	}
	return out, nil
}

// apart fails if a row overlaps that of the search, except the one with the key old.
func (b *Batch) apart(o *overlap, old fdb.Key) error {
	found, err := b.owners(o, 2, true)
	if err != nil {
		return err
	}
	for _, pk := range found {
		k := appendKey(o.table.rowPrefix, pk...)
		if old != nil && bytes.Equal(k, old) {
			continue
		}
		if _, own := b.overlay[string(k)]; !own {
			if err := b.tx.lockRow(k, true); err != nil {
				return err
			}
		}
		return o.table.duplicate(o.index, o.row)
	}
	return nil
}

// checkCopy is checkRow for a table that nobody uses yet.
func (b *Batch) checkCopy(tab *Table, ix *Index, k fdb.Key, row Row) uniqueCheck {
	if tab.noOverlaps(ix) {
		return uniqueCheck{index: ix, key: k, over: b.searchOverlap(tab, ix, row)}
	}
	return uniqueCheck{index: ix, key: k, val: b.tx.tr.Snapshot().Get(k)}
}

// overlapping tells whether two rows cannot both be in the table because of ix.
func (t *Table) overlapping(ix *Index, a, b Row) bool {
	if !t.noOverlaps(ix) {
		return false
	}
	cols, n := t.periodKey(ix)
	for _, c := range cols {
		if a[c].IsNull() || b[c].IsNull() {
			return false
		}
	}
	at := func(r Row, c int) []byte { return packValues(nil, r, []int{c}) }
	return bytes.Equal(packIndex(nil, a, cols[:n], ix), packIndex(nil, b, cols[:n], ix)) &&
		bytes.Compare(at(a, cols[n+1]), at(b, cols[n])) < 0 && bytes.Compare(at(b, cols[n+1]), at(a, cols[n])) < 0
}

// periodKeys returns the keys WITHOUT OVERLAPS that apply to row, nil for the primary one.
func (t *Table) periodKeys(row Row) (out []*Index) {
	if t.KeyPeriod {
		out = append(out, nil)
	}
	for _, ix := range t.Indexes {
		if ix.Period {
			if _, _, unique := t.indexEntry(ix, row); unique {
				out = append(out, ix)
			}
		}
	}
	return out
}

// allApart fails if rows overlap.
func (t *Table) allApart(rows []Row) error {
	if !t.Overlaps() {
		return nil
	}
	type entry struct {
		key fdb.Key
		row Row
	}
	for _, ix := range append([]*Index{nil}, t.Indexes...) {
		if !t.noOverlaps(ix) {
			continue
		}
		var list []entry
		for _, r := range rows {
			if ix == nil {
				list = append(list, entry{t.RowKey(r), r})
			} else if k, _, unique := t.indexEntry(ix, r); unique {
				list = append(list, entry{k, r})
			}
		}
		slices.SortFunc(list, func(a, b entry) int { return bytes.Compare(a.key, b.key) })
		for i := 1; i < len(list); i++ {
			if t.overlapping(ix, list[i-1].row, list[i].row) {
				return t.duplicate(ix, list[i].row)
			}
		}
	}
	return nil
}

// checkPeriods reports rows of a table that overlap.
func (t *Txn) checkPeriods(tab *Table) (bad []Violation, err error) {
	keys := []*Index{}
	if tab.KeyPeriod {
		keys = append(keys, nil)
	}
	for _, ix := range tab.Indexes {
		if ix.Period {
			keys = append(keys, ix)
		}
	}
	for _, ix := range keys {
		rows := t.Scan(tab, ix, tab.ScanRange(ix, nil, nil, nil), ScanOptions{})
		var last Row
		for {
			row, err := rows.Next()
			if err != nil {
				return nil, err
			}
			if row == nil {
				break
			}
			if last != nil && tab.overlapping(ix, last, row) {
				bad = append(bad, Violation("periods that overlap: "+describe(tab.RowKey(row))))
			}
			last = row
		}
	}
	return bad, nil
}

// KeepsID tells whether what remains of a row keeps its AUTO_INCREMENT value when only a
// portion of its period changes: the key that the values are for is one WITHOUT OVERLAPS.
func (t *Table) KeepsID() bool {
	auto := t.AutoIncrement()
	if auto < 0 || t.PrimaryKey[0] == auto {
		return auto >= 0 && t.KeyPeriod
	}
	for _, unique := range []bool{true, false} {
		for _, ix := range t.Indexes {
			if ix.Unique == unique && ix.Columns[0] == auto {
				return ix.Period
			}
		}
	}
	return false
}
