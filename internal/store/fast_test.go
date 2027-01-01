package store

import (
	"bytes"
	"math/rand/v2"
	"testing"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

// The short cuts for ASCII text give what the collation's own code does.
func TestASCIIWeights(t *testing.T) {
	c := collationData[IgnoreCase]
	text := func() string {
		b := make([]byte, rand.IntN(12))
		for i := range b {
			if b[i] = byte(rand.IntN(128)); rand.IntN(3) > 0 {
				b[i] = "aAbB 0-\t_"[rand.IntN(9)]
			}
		}
		return string(b)
	}
	sign := func(n int) int { return max(-1, min(1, n)) }
	for range 200000 {
		a, b := text(), text()
		if got, want := AppendWeight([]byte("x"), a, IgnoreCase), c.WeightString([]byte("x"), []byte(a), 0); !bytes.Equal(got, want) {
			t.Fatalf("weight of %q: %x, not %x", a, got, want)
		}
		if got, want := CompareText(a, b, IgnoreCase), sign(c.Collate([]byte(a), []byte(b), false)); got != want {
			t.Fatalf("%q and %q: %d, not %d", a, b, got, want)
		}
	}
}

func TestDecodeSimpleKey(t *testing.T) {
	table := &Table{Columns: []*Column{{Type: BigInt}, {Type: BigInt, Unsigned: true}, {Type: Varchar}, {Type: DateType}}}
	cols := []int{2, 0, 1, 3}
	numbers := []int64{0, 1, -1, 255, 256, -255, -256, -257, 65535, -65535, 1 << 40, -(1 << 40), 1<<63 - 1, -1 << 63, -1<<63 + 1, 1 << 55, -(1 << 56), 1 - 1<<56}
	for _, n := range numbers {
		for _, text := range [][]byte{nil, {0}, {0, 0xff}, {1, 0, 0, 2}, []byte("abc")} {
			u := uint64(n)
			key := tuple.Tuple{text, n, u, nil}.Pack()
			fast, slow := make(Row, 4), make(Row, 4)
			if !table.decodeSimpleKey(fast, key, cols, nil) && n > -1<<56 {
				t.Errorf("%d is not simple", n)
			}
			tup, err := tuple.Unpack(key)
			if err != nil {
				t.Fatal(err)
			}
			for i, c := range cols {
				if c != 2 {
					if slow[c], err = valueFromKey(tup[i], table.Columns[c]); err != nil {
						t.Fatal(err)
					}
				}
			}
			got := make(Row, 4)
			if err := table.decodeKey(got, key, cols, nil); err != nil {
				t.Fatal(err)
			}
			for c := range got {
				if got[c] != slow[c] {
					t.Errorf("%d %q: column %d is %v, not %v", n, text, c, got[c], slow[c])
				}
			}
		}
	}
}
