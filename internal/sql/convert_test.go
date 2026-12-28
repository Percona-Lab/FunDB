package sql

import (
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
	str, num := store.StringValue, store.IntValue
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
		{vchar, str("ab "), "ab "}, {vchar, str("abc   "), "abc"}, {vchar, str("\xff"), "!"},
	} {
		got, err := assign(c.col, c.in, 1)
		if (err != nil) != (c.want == "!") || err == nil && got.String() != c.want {
			t.Errorf("assign(%s, %v) = %v, %v; want %s", c.col.Type, c.in, got, err, c.want)
		}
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
		if like(c.p, c.s) != c.want {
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
