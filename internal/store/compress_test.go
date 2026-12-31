package store

import (
	"bytes"
	"math/rand/v2"
	"strings"
	"testing"
)

// TestCompression checks that values come back, whatever they are.
func TestCompression(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	words := strings.Fields(`{"name": "status": "delivered", "customer" "address" "street" 1 22 333 null, true] [ of the and berlin paris`)
	text := func(n int) []byte {
		var b bytes.Buffer
		for b.Len() < n {
			if r.IntN(20) == 0 {
				b.WriteByte(byte(r.Uint32()))
			}
			b.WriteString(words[r.IntN(len(words))])
		}
		return b.Bytes()[:n]
	}
	noise := func(n int) []byte {
		b := make([]byte, n)
		for i := range b {
			b[i] = byte(r.Uint32())
		}
		return b
	}
	var values [][]byte
	for n := range 80 {
		values = append(values, text(n), noise(n), bytes.Repeat([]byte("ab"), n))
	}
	for range 100 {
		n := 1 << r.IntN(18)
		n += r.IntN(n)
		values = append(values, text(n), append(noise(n/2), text(n/2)...))
	}
	values = append(values, noise(200000), bytes.Repeat([]byte{0}, 1<<20), text(1<<20))
	dictionaries := []*Dictionary{nil, {Data: []byte{}}, {Data: []byte("x")}, {Data: []byte(strings.Join(words, ""))}, {Data: text(LongestDictionary)}, {Data: text(100000)}}
	for m := range Method(len(methodNames)) {
		for i, x := range dictionaries {
			if m == Zlib && i == len(dictionaries)-1 {
				continue // too long for it
			}
			for _, zstd := range []int{1, 3, 7, 19} {
				if m != Zstd && zstd > 1 {
					break
				}
				total, small := 0, 0
				for _, v := range values {
					c := &Compression{Method: m, with: x}
					b, packed := c.pack(nil, tagBytes, string(v), &Packing{Zlib: 6, Zstd: zstd})
					total += len(v)
					if !packed {
						small += len(v)
						if len(v) > 1000 && !bytes.Equal(v, values[len(values)-3]) && bytes.Count(v, []byte("ab")) == len(v)/2 {
							t.Errorf("%v: %d bytes do not get smaller", m, len(v))
						}
						continue
					}
					small += len(b)
					tab := &Table{Columns: []*Column{{ID: 1, Type: Text, Binary: true, Length: 1 << 30, Compression: c}}}
					tab.bind("", "a", "b")
					row, err := tab.decodeRow(make(Row, 1), tab.rowPrefix, append([]byte{rowFormat, 1, 1}, b...), nil)
					if err != nil {
						t.Fatalf("%v, dictionary %d, level %d: %d bytes: %v", m, i, zstd, len(v), err)
					}
					if row[0].S != string(v) || row[0].K != Bytes {
						t.Fatalf("%v, dictionary %d, level %d: %d bytes came back as %d", m, i, zstd, len(v), len(row[0].S))
					}
					for _, n := range []int{len(b) / 2, len(b) - 1} { // damaged ones are noticed
						if _, err := tab.decodeRow(make(Row, 1), tab.rowPrefix, append([]byte{rowFormat, 1, 1}, b[:n]...), nil); err == nil {
							t.Fatalf("%v: no error for %d of %d bytes", m, n, len(b))
						}
					}
				}
				t.Logf("%v, dictionary %d, level %d: %d%%", m, i, zstd, 100*small/total)
			}
		}
	}
}

func BenchmarkCompression(b *testing.B) {
	doc := []byte(`{"id": 18231, "customer": {"name": "Maria Lopez", "email": "maria.lopez@example.com", "address": {"street": "12 Long Road", "city": "Madrid", "country": "ES"}}, "items": [{"sku": "A-1201", "qty": 2, "price": 19.99}, {"sku": "B-7788", "qty": 1, "price": 5.49}], "status": "delivered", "created": "2026-12-01T10:11:12Z"}`)
	like := &Dictionary{Data: bytes.Replace(doc, []byte("Maria Lopez"), []byte("Peter"), 1)}
	for m := range Method(len(methodNames)) {
		for name, x := range map[string]*Dictionary{"plain": nil, "dictionary": like} {
			c := &Compression{Method: m, with: x}
			small, _ := c.squeeze(doc, &UsualPacking)
			b.Run(m.String()+"/"+name+"/compress", func(b *testing.B) {
				b.SetBytes(int64(len(doc)))
				b.ReportMetric(float64(len(small))/float64(len(doc)), "ratio")
				for b.Loop() {
					c.squeeze(doc, &UsualPacking)
				}
			})
			b.Run(m.String()+"/"+name+"/decompress", func(b *testing.B) {
				b.SetBytes(int64(len(doc)))
				for b.Loop() {
					x.unpack(m, small, len(doc))
				}
			})
		}
	}
}
