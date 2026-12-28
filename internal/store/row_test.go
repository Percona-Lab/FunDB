package store

import (
	"bytes"
	"math"
	"reflect"
	"slices"
	"testing"
)

func testTable() *Table {
	t := &Table{
		ID: 7,
		Columns: []*Column{
			{ID: 1, Name: "a", Type: BigInt},
			{ID: 2, Name: "s", Type: Varchar, Length: 10},
			{ID: 3, Name: "b", Type: BigInt, Unsigned: true},
			{ID: 4, Name: "n", Type: IntType},
		},
		PrimaryKey: []int{0, 2},
		Indexes: []*Index{
			{ID: 1, Name: "n", Columns: []int{3}},
			{ID: 2, Name: "un", Columns: []int{3}, Unique: true},
		},
	}
	t.bind("ks", "db", "t")
	return t
}

func TestRowRoundTrip(t *testing.T) {
	tab := testTable()
	for _, row := range []Row{
		{IntValue(1), StringValue("x"), UintValue(2), IntValue(-5)},
		{IntValue(math.MinInt64), StringValue(""), UintValue(math.MaxUint64), Value{}},
		{IntValue(math.MaxInt64), Value{}, UintValue(0), IntValue(0)},
		{IntValue(-1), StringValue("naïve\x00é"), UintValue(math.MaxInt64 + 1), IntValue(math.MaxInt32)},
	} {
		got, err := tab.DecodeRow(tab.RowKey(row), tab.EncodeRow(row))
		if err != nil || !reflect.DeepEqual(got, row) {
			t.Errorf("round trip of %v = %v, %v", row, got, err)
		}
	}
}

func TestCorruptRowsAreErrors(t *testing.T) {
	tab := testTable()
	row := Row{IntValue(1), StringValue("hello"), UintValue(2), IntValue(300)}
	key, val := tab.RowKey(row), tab.EncodeRow(row)
	for n := range val {
		if _, err := tab.DecodeRow(key, val[:n]); err == nil {
			t.Errorf("row cut to %d of %d bytes decoded without error", n, len(val))
		}
	}
}

func TestKeysSortLikeIntegers(t *testing.T) {
	tab := testTable()
	nums := []int64{math.MinInt64, -1 << 40, -65536, -256, -255, -1, 0, 1, 255, 256, 65535, 1 << 32, math.MaxInt64}
	var prev []byte
	for _, n := range nums {
		k := tab.PointKey([]Value{IntValue(n), UintValue(0)})
		if prev != nil && bytes.Compare(prev, k) >= 0 {
			t.Errorf("key of %d does not sort after its predecessor", n)
		}
		prev = k
	}
}

func TestScanRange(t *testing.T) {
	tab := testTable()
	nums := []int64{-300, -2, -1, 0, 1, 2, 255, 256, 257, 70000}
	for _, lo := range nums {
		for _, hi := range nums {
			for mode := range 4 {
				l := &Bound{IntValue(lo), mode&1 != 0}
				h := &Bound{IntValue(hi), mode&2 != 0}
				r := tab.ScanRange(nil, l, h)
				for _, n := range nums {
					want := (n > lo || n == lo && l.Inclusive) && (n < hi || n == hi && h.Inclusive)
					for _, b := range []uint64{0, 1, math.MaxUint64} {
						k := tab.PointKey([]Value{IntValue(n), UintValue(b)})
						got := bytes.Compare(k, r.Begin.FDBKey()) >= 0 && bytes.Compare(k, r.End.FDBKey()) < 0
						if got != want {
							t.Fatalf("(%d,%d) in range lo=%v hi=%v: %v, want %v", n, b, l, h, got, want)
						}
					}
				}
			}
		}
	}
}

func TestIndexEntries(t *testing.T) {
	tab := testTable()
	a := Row{IntValue(1), Value{}, UintValue(1), IntValue(5)}
	b := Row{IntValue(2), Value{}, UintValue(1), IntValue(5)}
	null1 := Row{IntValue(1), Value{}, UintValue(1), Value{}}
	null2 := Row{IntValue(2), Value{}, UintValue(1), Value{}}
	key := func(ix int, r Row) (string, bool) { k, _, u := tab.indexEntry(tab.Indexes[ix], r); return string(k), u }

	ka, _ := key(0, a)
	kb, _ := key(0, b)
	if ka == kb {
		t.Error("non-unique entries of different rows collide")
	}
	ka, ua := key(1, a)
	kb, ub := key(1, b)
	if ka != kb || !ua || !ub {
		t.Error("equal values in a unique index must share one key")
	}
	ka, ua = key(1, null1)
	kb, ub = key(1, null2)
	if ka == kb || ua || ub {
		t.Error("NULLs in a unique index must not collide")
	}
}

func TestCompareInt(t *testing.T) {
	sorted := []Value{IntValue(math.MinInt64), IntValue(-1), IntValue(0), UintValue(1), IntValue(math.MaxInt64), UintValue(math.MaxUint64)}
	if !slices.IsSortedFunc(sorted, CompareInt) {
		t.Error("values are not ordered")
	}
	if CompareInt(IntValue(5), UintValue(5)) != 0 {
		t.Error("5 signed differs from 5 unsigned")
	}
}
