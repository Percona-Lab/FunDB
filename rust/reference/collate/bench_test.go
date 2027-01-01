//go:build reference

package store

import (
	"bytes"
	"fmt"
	"testing"
)

// These are the same as in rust/crates/collate/benches/collate.rs.

type numbers uint64

func (r *numbers) next(n uint64) uint64 {
	*r = *r*6364136223846793005 + 1442695040888963407
	return uint64(*r) >> 33 % n
}

func (r *numbers) digits(n int) string {
	b := make([]byte, n)
	for i := range b {
		if b[i] = '-'; i%12 != 11 {
			b[i] = '0' + byte(r.next(10))
		}
	}
	return string(b)
}

func (r *numbers) texts(n int, alphabet string, length int) (out []string) {
	all := []rune(alphabet)
	for range n {
		s := ""
		for range length {
			s += string(all[r.next(uint64(len(all)))])
		}
		out = append(out, s)
	}
	return out
}

var sink int

func BenchmarkCollate(b *testing.B) {
	r := numbers(1)
	names := r.texts(256, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -_.", 12)
	accents := r.texts(256, "aáàâäãåæéèêëçñöøßÿÀÉsSbcdefgh", 12)
	han := r.texts(256, "日本語漢字東京都大阪市名古屋", 12)
	var long []string
	for range 256 {
		long = append(long, r.digits(119))
	}
	key := make([]byte, 0, 4096)
	for _, x := range []struct {
		what  string
		texts []string
	}{{"names", names}, {"accents", accents}, {"han", han}, {"sysbench", long}} {
		for _, c := range []Collation{IgnoreCase, CaseSensitive} {
			run := func(what string, f func(i int) int) {
				b.Run(fmt.Sprintf("%s/%s/%d", what, x.what, c), func(b *testing.B) {
					b.ReportAllocs()
					for i := range b.N {
						sink += f(i & 255)
					}
				})
			}
			other := x.texts
			if c == IgnoreCase {
				other = nil
				for _, s := range x.texts {
					other = append(other, string(bytes.ToUpper([]byte(s))))
				}
			}
			run("sortkey", func(i int) int { key = AppendWeight(key[:0], x.texts[i], c); return len(key) })
			run("compare", func(i int) int { return CompareText(x.texts[i], x.texts[(i+1)&255], c) })
			run("equal", func(i int) int { return CompareText(x.texts[i], x.texts[0], c) })
			run("same", func(i int) int { return CompareText(x.texts[i], other[i], c) })
		}
	}
	for _, p := range [][2]string{{"contains", "%77-1%"}, {"begins", "77%"}, {"middle", "1%2_3%4"}} {
		like := LikePattern(p[1], '\\', IgnoreCase)
		b.Run("like/"+p[0], func(b *testing.B) {
			b.ReportAllocs()
			for i := range b.N {
				if like(long[i&255]) {
					sink++
				}
			}
		})
	}
	for _, l := range [][]string{names, long} {
		n := 0
		for _, s := range l {
			n += len(AppendWeight(nil, s, CaseSensitive))
		}
		fmt.Println("bytes of sort keys with case:", float64(n)/256)
	}
}
