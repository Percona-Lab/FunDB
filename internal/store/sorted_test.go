package store

import (
	"bytes"
	"fmt"
	"math/rand/v2"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// TestPile: the shares have all entries, in ranges that do not overlap, and equal keys are
// in the same one.
func TestPile(t *testing.T) {
	for _, n := range []int{1, 1000, 400_000} {
		all := &pile{}
		for from := 0; from < n; {
			p := &pile{}
			for range 5000 {
				if from == n {
					break
				}
				k := rand.IntN(n)
				p.add(fdb.Key(fmt.Sprintf("key %09d", k)), fmt.Appendf(nil, "value of %d", k))
				from++
			}
			all.take(p)
		}
		if n > 1 {
			all.add(fdb.Key("key long"), make([]byte, 2*pileBlock))
			n++
		}
		size := all.size
		shares := all.divide()
		if want := int(size/shareSize) + 1; len(shares) != want {
			t.Errorf("%d entries: %d shares, not %d", n, len(shares), want)
		}
		found, last := 0, []byte(nil)
		for i, s := range shares {
			s.of.sort(s.refs)
			if first := s.of.key(s.refs[0]); bytes.Compare(first, last) <= 0 {
				t.Errorf("share %d begins with %s after %s", i, first, last)
			}
			for _, r := range s.refs {
				k, v := s.of.key(r), s.of.value(r)
				if bytes.Compare(k, last) < 0 {
					t.Fatalf("%s after %s", k, last)
				}
				var number int
				if _, err := fmt.Sscanf(string(k), "key %d", &number); err == nil && string(v) != fmt.Sprintf("value of %d", number) {
					t.Fatalf("%s has %s", k, v)
				}
				last = k
				found++
			}
		}
		if found != n {
			t.Errorf("%d entries of %d", found, n)
		}
	}
}
