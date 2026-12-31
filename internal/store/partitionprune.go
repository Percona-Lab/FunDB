package store

import (
	"bytes"
	"errors"
	"math"
	"sort"
	"strings"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// What the planner has to know about partitions. A table has one or two divisions: into
// partitions and, for sub, of each of them into subpartitions.

func (t *Table) divider(sub bool) (*divider, error) {
	d := t.division()
	if sub {
		return d.sub, d.err
	}
	return d.main, d.err
}

// Spread returns how many partitions there are, and how many subpartitions each has.
func (t *Table) Spread() (parts, each int) {
	d := t.division()
	return len(t.Partitioning.Parts), d.each
}

// PartAt returns the partition or subpartition for a row of which only the columns of the
// division count, or -1 if there is none.
func (t *Table) PartAt(sub bool, row Row) (int, error) {
	d, err := t.divider(sub)
	if err != nil {
		return 0, err
	}
	for _, c := range d.reads() {
		row[c] = t.Columns[c].normal(row[c])
	}
	n, err := d.find(row)
	if _, none := err.(*NoPartitionError); none {
		return -1, nil
	}
	return n, err
}

// reads returns the columns that the division depends on.
func (d *divider) reads() []int {
	if d.eval == nil {
		return d.cols
	}
	var out []int
	for i := range d.table.Columns {
		out = append(out, i)
	}
	return out
}

// PartsOfColumns marks the parts by RANGE COLUMNS or LIST COLUMNS that can have rows with
// these values of the first columns and one of the next column between lo and hi. In is
// where to do it.
func (t *Table) PartsOfColumns(sub bool, prefix []Value, lo, hi *Bound, in []bool) error {
	d, err := t.divider(sub)
	if err != nil {
		return err
	}
	vals := make([]Value, len(prefix))
	for i, v := range prefix {
		vals[i] = t.Columns[d.cols[i]].normal(v)
	}
	base := d.pack(vals)
	with := func(b *Bound) []byte {
		return append(bytes.Clone(base), d.pack([]Value{t.Columns[d.cols[len(prefix)]].normal(b.Value)})...)
	}
	low, high := base, append(bytes.Clone(base), 0xff)
	if lo != nil {
		if low = with(lo); !lo.Inclusive {
			low = append(low, 0xff)
		}
	} else if hi != nil {
		low = append(bytes.Clone(base), 0x01) // without NULL
	}
	if hi != nil {
		if high = with(hi); hi.Inclusive {
			high = append(high, 0xff)
		}
	}
	if bytes.Compare(low, high) >= 0 {
		return nil
	}
	if d.by.Method == ByRange {
		first := sort.Search(len(d.keys), func(i int) bool { return bytes.Compare(low, d.keys[i]) < 0 })
		last := sort.Search(len(d.keys), func(i int) bool { return bytes.Compare(high, d.keys[i]) <= 0 })
		for i := first; i <= last && i < len(in); i++ {
			in[i] = true
		}
		return nil
	}
	if d.rest >= 0 {
		in[d.rest] = true
	}
	for key, i := range d.in {
		if key >= string(low) && key < string(high) {
			in[i] = true
		}
	}
	return nil
}

// PartsOfValues marks the parts by RANGE or LIST whose expression can have a value between
// lo and hi, both inclusive, and with null the one for NULL.
func (t *Table) PartsOfValues(sub bool, lo, hi *Value, null bool, in []bool) error {
	d, err := t.divider(sub)
	if err != nil {
		return err
	}
	if d.by.Method == ByRange {
		first, last := 0, len(d.below)-1
		if lo != nil {
			first = sort.Search(len(d.below), func(i int) bool { return d.below[i].Max || CompareInt(*lo, d.below[i].Value) < 0 })
		}
		if hi != nil {
			last = min(last, sort.Search(len(d.below), func(i int) bool { return d.below[i].Max || CompareInt(*hi, d.below[i].Value) < 0 }))
		}
		for i := first; i <= last; i++ {
			in[i] = true
		}
		if null {
			in[0] = true
		}
		return nil
	}
	if d.rest >= 0 {
		in[d.rest] = true
	}
	for i, p := range t.Partitioning.Parts {
		for _, vals := range p.In {
			switch v := vals[0]; {
			case v.IsNull():
				in[i] = in[i] || null
			case (lo == nil || CompareInt(*lo, v) <= 0) && (hi == nil || CompareInt(v, *hi) <= 0):
				in[i] = true
			}
		}
	}
	return nil
}

// Function computes the expression of a division for a row, and is nil if it has none.
func (t *Table) Function(sub bool) (func(Row) (Value, error), error) {
	d, err := t.divider(sub)
	if err != nil {
		return nil, err
	}
	return d.eval, nil
}

// Beside returns the next larger integer, or with n = -1 the next smaller one, and false
// if there is none.
func Beside(v Value, n int) (Value, bool) {
	switch {
	case v.K == Uint && n > 0:
		return UintValue(v.N + 1), v.N < math.MaxUint64
	case v.K == Uint:
		return UintValue(v.N - 1), v.N > 0
	case n > 0:
		return IntValue(v.Int() + 1), v.Int() < math.MaxInt64
	}
	return IntValue(v.Int() - 1), v.Int() > math.MinInt64
}

// PartOfKey returns the part for a primary key, or -1.
func (t *Table) PartOfKey(pk []Value) (int, error) {
	l, err := t.leafOfKey(pk)
	if l == nil {
		return -1, err
	}
	return l.part, err
}

// AlongParts reports whether all rows of a part come before those of the next one in the
// order of column c.
func (t *Table) AlongParts(c int) bool {
	p := t.Partitioning
	if p.Sub != nil || p.By.Method != ByRange || t.division().checking {
		return false
	}
	if p.By.Expr != "" {
		return t.Columns[c].Type.IsInteger() && p.By.Expr == "`"+strings.ReplaceAll(t.Columns[c].Name, "`", "``")+"`"
	}
	return len(p.By.Columns) == 1 && t.Column(p.By.Columns[0]) == c
}

// RowRanges returns the ranges of the rows of some parts, in this order. Neighbours share
// one, see Scan.
func (t *Table) RowRanges(parts []int) (out []fdb.KeyRange) {
	leaves, ks := t.Leaves(), t.divided.ks
	for i := 0; i < len(parts); {
		run := [2]int64{leaves[parts[i]].ID, leaves[parts[i]].ID}
		for i++; i < len(parts) && leaves[parts[i]].ID == run[1]+1; i++ {
			run[1]++
		}
		out = append(out, ks.span("r", run))
	}
	return out
}

// What VerifyParts finds.
var (
	ErrNotIncreasing  = errors.New("the limits of the partitions are not in order")
	ErrMaximumNotLast = errors.New("a partition without a limit is not the last one")
	ErrValueTwice     = errors.New("two partitions have the same value")
)

// VerifyParts checks that the limits or values of the partitions make sense together.
func (t *Table) VerifyParts() error {
	p := t.Partitioning
	d, err := newDivider(t, &p.By, p.Parts, len(p.Parts))
	if err != nil {
		return err
	}
	for i := range d.below {
		if i == 0 {
			continue
		}
		if d.below[i-1].Max {
			return ErrMaximumNotLast
		}
		if !d.below[i].Max && CompareInt(d.below[i-1].Value, d.below[i].Value) >= 0 {
			return ErrNotIncreasing
		}
	}
	for i := range d.keys {
		if i > 0 && bytes.Compare(d.keys[i-1], d.keys[i]) >= 0 {
			return ErrNotIncreasing
		}
	}
	n, rest := 0, 0
	for _, x := range p.Parts {
		if n += len(x.In); x.Rest {
			rest++
		}
	}
	if n > len(d.in) || rest > 1 {
		return ErrValueTwice
	}
	if p.Sub != nil {
		_, err = newDivider(t, p.Sub, nil, 1)
	}
	return err
}

// SameLimit reports whether the last rows of partition i and those of partition j of
// another definition end at the same place, and otherwise whether j goes further.
func (t *Table) SameLimit(o *Table, i, j int) (same, further bool) {
	a, b := t.Partitioning.Parts[i].Below, o.Partitioning.Parts[j].Below
	d := &divider{table: t}
	n := bytes.Compare(d.limit(a), d.limit(b))
	return n == 0, n < 0
}
