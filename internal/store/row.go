package store

import (
	"encoding/binary"
	"errors"
	"fmt"
	"unsafe"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

// Row holds one value per table column, in column order.
type Row []Value

const rowFormat = 1

const (
	tagNull = iota
	tagInt
	tagUint
	tagString
)

var errCorruptRow = errors.New("corrupt row encoding")

func packValues(prefix []byte, row Row, cols []int) []byte {
	tup := make(tuple.Tuple, len(cols))
	for i, c := range cols {
		tup[i] = row[c].tupleElement()
	}
	return appendKey(prefix, tup.Pack()...)
}

// PrimaryKey returns the key under which row is stored.
func (t *Table) RowKey(row Row) fdb.Key { return packValues(t.rowPrefix, row, t.PrimaryKey) }

// PointKey returns the row key for complete primary key values.
func (t *Table) PointKey(pk []Value) fdb.Key { return t.keyFor(pk) }

func (t *Table) keyFor(vals []Value) fdb.Key {
	tup := make(tuple.Tuple, len(vals))
	for i, v := range vals {
		tup[i] = v.tupleElement()
	}
	return appendKey(t.rowPrefix, tup.Pack()...)
}

// Bound limits a scan on one side.
type Bound struct {
	Value     Value
	Inclusive bool
}

// ScanRange returns the keys of the rows whose leading primary key columns
// equal prefix and whose next column lies within lo and hi (nil: unbounded).
func (t *Table) ScanRange(prefix []Value, lo, hi *Bound) fdb.KeyRange {
	base := t.keyFor(prefix)
	r := prefixRange(base)
	with := func(b *Bound) []byte {
		return appendKey(base, tuple.Tuple{b.Value.tupleElement()}.Pack()...)
	}
	// An encoded integer is followed by nothing (last column) or by another
	// element, whose type code is always below 0xff.
	if lo != nil {
		if lo.Inclusive {
			r.Begin = fdb.Key(with(lo))
		} else {
			r.Begin = appendKey(with(lo), 0xff)
		}
	}
	if hi != nil {
		if hi.Inclusive {
			r.End = appendKey(with(hi), 0xff)
		} else {
			r.End = fdb.Key(with(hi))
		}
	}
	return r
}

// EncodeRow encodes the columns that are not part of the primary key.
//
//	format byte, count, then per column: column id, tag, payload
func (t *Table) EncodeRow(row Row) []byte {
	size := 8
	for _, v := range row {
		size += 12 + len(v.S)
	}
	b := make([]byte, 0, size)
	b = append(b, rowFormat)
	b = binary.AppendUvarint(b, uint64(len(row)-len(t.PrimaryKey)))
	for i, v := range row {
		if t.inPK[i] {
			continue
		}
		b = binary.AppendUvarint(b, uint64(t.Columns[i].ID))
		switch v.K {
		case Null:
			b = append(b, tagNull)
		case Int:
			b = append(b, tagInt)
			b = binary.AppendVarint(b, int64(v.N))
		case Uint:
			b = append(b, tagUint)
			b = binary.AppendUvarint(b, v.N)
		case String:
			b = append(b, tagString)
			b = binary.AppendUvarint(b, uint64(len(v.S)))
			b = append(b, v.S...)
		}
	}
	return b
}

// DecodeRow rebuilds a row from its key and value. The row's strings share
// val's memory, so val must not be modified afterwards.
func (t *Table) DecodeRow(key fdb.Key, val []byte) (Row, error) {
	row := make(Row, len(t.Columns))
	if len(key) < len(t.rowPrefix) {
		return nil, errCorruptRow
	}
	pk, err := tuple.Unpack(key[len(t.rowPrefix):])
	if err != nil {
		return nil, fmt.Errorf("corrupt row key: %w", err)
	}
	if len(pk) != len(t.PrimaryKey) {
		return nil, errCorruptRow
	}
	for i, c := range t.PrimaryKey {
		if row[c], err = valueFromTuple(pk[i], t.Columns[c].Unsigned); err != nil {
			return nil, err
		}
	}
	if len(val) == 0 || val[0] != rowFormat {
		return nil, errCorruptRow
	}
	b := val[1:]
	uvarint := func() (uint64, bool) {
		u, n := binary.Uvarint(b)
		if n <= 0 {
			return 0, false
		}
		b = b[n:]
		return u, true
	}
	n, ok := uvarint()
	if !ok {
		return nil, errCorruptRow
	}
	for ; n > 0; n-- {
		id, ok := uvarint()
		if !ok || len(b) == 0 {
			return nil, errCorruptRow
		}
		tag := b[0]
		b = b[1:]
		var v Value
		switch tag {
		case tagNull:
		case tagInt:
			i, m := binary.Varint(b)
			if m <= 0 {
				return nil, errCorruptRow
			}
			b = b[m:]
			v = IntValue(i)
		case tagUint:
			u, ok := uvarint()
			if !ok {
				return nil, errCorruptRow
			}
			v = UintValue(u)
		case tagString:
			l, ok := uvarint()
			if !ok || l > uint64(len(b)) {
				return nil, errCorruptRow
			}
			if l > 0 {
				v = StringValue(unsafe.String(&b[0], l))
			} else {
				v = StringValue("")
			}
			b = b[l:]
		default:
			return nil, errCorruptRow
		}
		if pos, ok := t.byID[int(id)]; ok {
			row[pos] = v
		}
	}
	return row, nil
}

// indexEntry returns the key and value of row's entry in ix. unique is true
// when no other row may have the same key (NULLs never collide in MySQL).
func (t *Table) indexEntry(ix *Index, row Row) (key fdb.Key, val []byte, unique bool) {
	unique = ix.Unique
	for _, c := range ix.Columns {
		unique = unique && !row[c].IsNull()
	}
	if unique {
		return packValues(ix.prefix, row, ix.Columns), packValues(nil, row, t.PrimaryKey), true
	}
	cols := append(append(make([]int, 0, len(ix.Columns)+len(t.PrimaryKey)), ix.Columns...), t.PrimaryKey...)
	return packValues(ix.prefix, row, cols), nil, false
}
