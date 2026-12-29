package sql

import (
	"bytes"
	"cmp"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/store"
)

func TestAssign(t *testing.T) {
	i8 := &store.Column{Name: "c", Type: store.TinyInt, NotNull: true}
	u8 := &store.Column{Name: "c", Type: store.TinyInt, Unsigned: true}
	big := &store.Column{Name: "c", Type: store.BigInt}
	ubig := &store.Column{Name: "c", Type: store.BigInt, Unsigned: true}
	char := &store.Column{Name: "c", Type: store.Char, Length: 3}
	vchar := &store.Column{Name: "c", Type: store.Varchar, Length: 3}
	dec := &store.Column{Name: "c", Type: store.DecimalType, Length: 4, Scale: 2}
	when := &store.Column{Name: "c", Type: store.DatetimeType}
	stamp := &store.Column{Name: "c", Type: store.TimestampType}
	str, num, float := store.StringValue, store.IntValue, store.FloatValue
	for _, c := range []struct {
		col  *store.Column
		in   store.Value
		want string // "!" for an error
	}{
		{i8, num(127), "127"}, {i8, num(128), "!"}, {i8, num(-128), "-128"}, {i8, num(-129), "!"},
		{i8, store.Value{}, "!"}, {i8, str("12"), "12"}, {i8, str("12x"), "!"}, {i8, str(""), "!"},
		{u8, num(255), "255"}, {u8, num(256), "!"}, {u8, num(-1), "!"}, {u8, store.Value{}, "NULL"},
		{big, num(-1 << 63), "-9223372036854775808"}, {big, store.UintValue(1 << 63), "!"},
		{ubig, store.UintValue(1<<64 - 1), "18446744073709551615"},
		{char, str("ab  "), "ab"}, {char, str("abcd"), "!"}, {char, str("äöü"), "äöü"}, {char, num(42), "42"},
		{i8, float(2.5), "3"}, {i8, str("-2.5"), "-3"}, {i8, str("1e2"), "100"}, {i8, float(1e30), "!"},
		{dec, float(12.345), "12.35"}, {dec, str("-99.994"), "-99.99"}, {dec, str("99.995"), "!"}, {dec, num(7), "7.00"},
		{dec, str("x"), "!"}, {dec, num(100), "!"}, {dec, str("1e1"), "10.00"},
		{when, str("2026-12-28 10:00:00.5"), "2026-12-28 10:00:01"}, {when, str("2026-13-01"), "!"}, {when, num(5), "!"},
		{stamp, str("1969-01-01"), "!"}, {stamp, str("2030-01-01"), "2030-01-01 00:00:00"},
		{vchar, str("ab "), "ab "}, {vchar, str("abc   "), "abc"}, {vchar, str("\xff"), "!"},
	} {
		got, err := assign(c.col, c.in, 1)
		if (err != nil) != (c.want == "!") || err == nil && got.String() != c.want {
			t.Errorf("assign(%s, %v) = %v, %v; want %s", c.col.Type, c.in, got, err, c.want)
		}
	}
}

// TestWeights checks that sort keys agree with comparison.
func TestWeights(t *testing.T) {
	var decimals, floats []store.Value
	for _, s := range []string{"-100.5", "-100", "-9.99", "-9.9", "-0.01", "-0.001", "0", "0.001", "0.01", "0.1", "0.11", "1", "9.99", "10", "10.01",
		"123456789012345678901234567890"} {
		d, _ := store.ParseDecimal(s)
		decimals = append(decimals, d)
		floats = append(floats, store.FloatValue(d.Float()))
	}
	for _, list := range [][]store.Value{decimals, floats} {
		for i, a := range list {
			for j, b := range list {
				up, down := bytes.Compare(appendWeight(nil, a, false), appendWeight(nil, b, false)), bytes.Compare(appendWeight(nil, a, true), appendWeight(nil, b, true))
				if c := cmp.Compare(i, j); up != c || down != -c {
					t.Errorf("%s and %s: %d up, %d down, want %d", a, b, up, down, c)
				}
			}
		}
	}
	a, _ := store.ParseDecimal("1.5")
	if !bytes.Equal(appendWeight(nil, a, false), appendWeight(nil, a.Rescale(4), false)) {
		t.Error("1.5 and 1.5000 differ")
	}
}

func TestLike(t *testing.T) {
	for _, c := range []struct {
		p, s string
		want bool
	}{
		{"a%", "abc", true}, {"%c", "abc", true}, {"a_c", "abc", true}, {"a_", "abc", false},
		{"", "", true}, {"", "a", false}, {"%", "", true}, {`a\_c`, "abc", false}, {`a\_c`, "a_c", true},
	} {
		if store.LikePattern(c.p, '\\', store.IgnoreCase)(c.s) != c.want {
			t.Errorf("like(%q, %q) != %v", c.p, c.s, c.want)
		}
	}
}

func TestLenEnc(t *testing.T) {
	for n, size := range map[uint64]int{0: 1, 250: 1, 251: 3, 65535: 3, 65536: 4, 1 << 24: 9} {
		if got := len(appendLenEnc(nil, n)); got != size {
			t.Errorf("length %d takes %d bytes, want %d", n, got, size)
		}
	}
}

func TestUnsupportedMessage(t *testing.T) {
	if msg := unsupported("X").Error(); !strings.Contains(msg, "1235") || !strings.Contains(msg, "FunDB") {
		t.Error(msg)
	}
}
