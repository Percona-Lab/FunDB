package store

import (
	"bytes"
	"math"
	"reflect"
	"slices"
	"strings"
	"testing"
	"time"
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
		got, err := tab.DecodeRow(tab.RowKey(row), tab.EncodeRow(row, nil))
		if err != nil || !reflect.DeepEqual(got, row) {
			t.Errorf("round trip of %v = %v, %v", row, got, err)
		}
	}
}

func TestTextKeyAndOtherTypes(t *testing.T) {
	tab := &Table{ID: 1, Columns: []*Column{
		{ID: 1, Name: "s", Type: Varchar, Length: 10}, {ID: 2, Name: "d", Type: DecimalType, Length: 12, Scale: 2},
		{ID: 3, Name: "t", Type: DatetimeType}, {ID: 4, Name: "h", Type: DecimalType, Length: 40, Scale: 2}},
		PrimaryKey: []int{0, 1, 2}}
	tab.bind("ks", "db", "t")
	d, _ := ParseDecimal("-12.50")
	h, _ := ParseDecimal("12345678901234567890123.45")
	row := Row{StringValue("Žluť"), d, DatetimeValue(time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC), 0), h}
	if got, err := tab.DecodeRow(tab.RowKey(row), tab.EncodeRow(row, nil)); err != nil || !reflect.DeepEqual(got, row) {
		t.Errorf("got %v, %v", got, err)
	}
	same := slices.Clone(row)
	same[0] = StringValue("zlut")
	if !bytes.Equal(tab.RowKey(row), tab.RowKey(same)) {
		t.Error("texts equal by collation have different keys")
	}
}

func TestCorruptRowsAreErrors(t *testing.T) {
	tab := testTable()
	row := Row{IntValue(1), StringValue("hello"), UintValue(2), IntValue(300)}
	key, val := tab.RowKey(row), tab.EncodeRow(row, nil)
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
		k := tab.keyFor(nil, []Value{IntValue(n), UintValue(0)})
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
				r := tab.ScanRange(nil, nil, l, h)
				for _, n := range nums {
					want := (n > lo || n == lo && l.Inclusive) && (n < hi || n == hi && h.Inclusive)
					for _, b := range []uint64{0, 1, math.MaxUint64} {
						k := tab.keyFor(nil, []Value{IntValue(n), UintValue(b)})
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

func TestDecimal(t *testing.T) {
	dec := func(s string) Value {
		v, ok := ParseDecimal(s)
		if !ok {
			t.Fatalf("cannot parse %q", s)
		}
		return v
	}
	huge := "99999999999999999999999999999999.99"
	for _, c := range []struct{ got, want string }{
		{dec("-0.05").String(), "-0.05"}, {dec("007.50").String(), "7.50"}, {dec(".5").String(), "0.5"}, {dec(huge).String(), huge},
		{dec("2.345").Rescale(2).String(), "2.35"}, {dec("-2.345").Rescale(2).String(), "-2.35"}, {dec("2.344").Rescale(2).String(), "2.34"},
		{dec("-0.5").Rescale(0).String(), "-1"}, {dec("0.4").Rescale(0).String(), "0"}, {dec("7").Rescale(30).String(), "7." + strings.Repeat("0", 30)},
		{dec("9223372036854775807").Rescale(1).String(), "9223372036854775807.0"}, {dec("9223372036854775807.5").Rescale(0).String(), "9223372036854775808"},
		{AddDecimal(dec("0.1"), dec("0.25"), false).String(), "0.35"}, {AddDecimal(dec("0.1"), dec("0.25"), true).String(), "-0.15"},
		{AddDecimal(dec("9223372036854775807"), dec("1"), false).String(), "9223372036854775808"},
		{AddDecimal(dec("-9223372036854775807"), dec("5"), true).String(), "-9223372036854775812"},
		{MulDecimal(dec("-1.5"), dec("0.25")).String(), "-0.375"}, {MulDecimal(dec(huge), dec("2")).String(), "199999999999999999999999999999999.98"},
		{MulDecimal(dec("4294967296"), dec("4294967296")).String(), "18446744073709551616"},
		{DivDecimal(dec("1"), dec("3")).String(), "0.333333333"}, {DivDecimal(dec("2.00"), dec("-3")).String(), "-0.666666666"},
	} {
		if c.got != c.want {
			t.Errorf("got %s, want %s", c.got, c.want)
		}
	}
	for _, s := range []string{"", "-", "+-1", "1e5", "1.2.3", "x", "--1"} {
		if v, ok := ParseDecimal(s); ok {
			t.Errorf("%q parsed as %s", s, v)
		}
	}
	if CompareDecimal(dec("1.50"), dec("1.5")) != 0 || CompareDecimal(dec(huge), dec("1")) <= 0 || CompareDecimal(dec("-2"), dec("-1.99")) >= 0 {
		t.Error("wrong order")
	}
}

func TestDatetime(t *testing.T) {
	for in, want := range map[string]string{
		"2026-12-28 17:05:09": "2026-12-28 17:05:09.00", "2026-12-28": "2026-12-28 00:00:00.00",
		"2026-12-31 23:59:59.999": "2027-01-01 00:00:00.00", "2024-02-29T01:02:03.456": "2024-02-29 01:02:03.46",
	} {
		if v, ok := ParseDatetime(in, 2); !ok || v.String() != want {
			t.Errorf("%s: got %s, %v", in, v, ok)
		}
	}
	for _, in := range []string{"2026-02-30", "x", "", "2026-01-01 25:00:00"} {
		if v, ok := ParseDatetime(in, 0); ok {
			t.Errorf("%q parsed as %s", in, v)
		}
	}
	a, _ := ParseDatetime("1999-12-31 23:59:59.999999", 6)
	b, _ := ParseDatetime("2000-01-01", 0)
	if a.N >= b.N || !a.Time().Equal(time.Date(1999, 12, 31, 23, 59, 59, 999999000, time.UTC)) {
		t.Error("wrong encoding")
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

// TestCopiesOfDefinitions checks that binding a copy leaves the original alone,
// because transactions use it at the same time.
func TestCopiesOfDefinitions(t *testing.T) {
	tab, same := testTable(), testTable()
	one := IntValue(1)
	for _, x := range []*Table{tab, same} {
		x.Columns[3].Initial = &one
		x.bind("ks", "db", "t")
	}
	def := tab.Bound("other", "u")
	def.Columns = append(slices.Clone(def.Columns), &Column{ID: 9, Name: "z", Type: IntType, Initial: &one})
	def.bind("elsewhere", "other", "u")
	if !reflect.DeepEqual(tab, same) {
		t.Errorf("changed to %+v", tab)
	}
	if bytes.Equal(def.Indexes[0].prefix, tab.Indexes[0].prefix) {
		t.Error("the copy has the same keys")
	}
}
