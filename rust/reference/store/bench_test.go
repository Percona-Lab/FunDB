//go:build reference

package store

import (
	"encoding/json"
	"fmt"
	"math/big"
	"os"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The tables, rows and operations are the same as in rust/crates/store/benches/store.rs.

func benchTables() []*Table {
	var defs []*Table
	must(0, json.Unmarshal(must(os.ReadFile("../../rust/reference/store/bench.json")), &defs))
	for i, d := range defs {
		for _, ix := range d.Indexes {
			d.LayOut(ix)
		}
		defs[i] = d.Bound("s", "t")
	}
	return defs
}

func (r *numbers) word(alphabet string, n int) string { return r.texts(1, alphabet, n)[0] }

const lower, upper = "abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ"

func benchRows(t *Table, n int) (rows []Row) {
	r := numbers(7)
	for i := range n {
		if t.ID == 7 {
			rows = append(rows, Row{IntValue(int64(i + 1)), IntValue(int64(i+1) * 7919 % 100003), StringValue(r.digits(119)), StringValue(r.digits(59))})
			continue
		}
		name := func() string { return r.word(upper, 1) + r.word(lower, 4+int(r.next(5))) }
		at, _ := ParseDatetime(fmt.Sprintf("2026-%02d-%02d %02d:%02d:%02d", 1+r.next(12), 1+r.next(28), r.next(24), r.next(60), r.next(60)), 0)
		who := name() + " " + name()
		row := Row{UintValue(uint64(1000000 + i)), IntValue(int64(r.next(200000))), t.Columns[2].Member(1 + r.next(4)), at,
			DecimalValue(big.NewInt(int64(r.next(1000000))), 2), StringValue(who), StringValue(strings.ToLower(strings.Replace(who, " ", ".", 1)) + "@example.com"),
			IntValue(int64(1 + r.next(20))), FloatValue(float64(r.next(100000)) / 100), StringValue(r.word(lower+"    ", 40+int(r.next(80)))), IntValue(int64(r.next(2))),
			{}, {}, StringValue(name())}
		row[11] = at
		row[11].Scale = 6
		if r.next(3) > 0 {
			row[12] = at.ToDate()
		}
		if r.next(4) == 0 {
			row[9] = Value{}
		}
		rows = append(rows, row)
	}
	return rows
}

func BenchmarkStore(b *testing.B) {
	const n = 1024
	for _, t := range benchTables() {
		what, some, cover := "sysbench", []int{1}, 0
		if t.ID == 8 {
			what, some, cover = "orders", []int{1, 4}, 1
		}
		rows := benchRows(t, n)
		run := func(name string, f func(i int) int) {
			b.Run(name+"/"+what, func(b *testing.B) {
				b.ReportAllocs()
				for i := range b.N {
					sink += f(i & (n - 1))
				}
			})
		}
		var keys []fdb.Key
		var vals [][]byte
		size := 0
		for _, row := range rows {
			keys, vals = append(keys, t.RowKey(row)), append(vals, t.EncodeRow(row, &UsualPacking))
			size += len(vals[len(vals)-1])
		}
		fmt.Printf("row bytes of %s: %.1f\n", what, float64(size)/n)
		wanted := make([]bool, len(t.Columns))
		for _, c := range some {
			wanted[c] = true
		}
		out := make(Row, len(t.Columns))
		run("encode", func(i int) int { return len(t.EncodeRow(rows[i], &UsualPacking)) })
		run("rowkey", func(i int) int { return len(t.RowKey(rows[i])) })
		run("read", func(i int) int { must(t.decodeRow(out, keys[i], vals[i], nil)); return int(out[1].N) })
		run("read_new", func(i int) int { return int(must(t.DecodeRow(keys[i], vals[i]))[1].N) })
		run("read_some", func(i int) int { must(t.decodeRow(out, keys[i], vals[i], wanted)); return int(out[1].N) })
		run("entries", func(i int) int {
			n := 0
			for _, ix := range t.Indexes {
				k, v, _ := t.indexEntry(ix, rows[i])
				n += len(k) + len(v)
			}
			return n
		})
		for i, ix := range t.Indexes {
			var kvs []fdb.KeyValue
			size, held := 0, 0
			for _, row := range rows {
				k, v, _ := t.indexEntry(ix, row)
				kvs = append(kvs, fdb.KeyValue{Key: k, Value: v})
				size, held = size+len(k), held+len(v)
			}
			fmt.Printf("entry bytes of %s.%s: key %.1f value %.1f\n", what, ix.Name, float64(size)/n, float64(held)/n)
			if i == cover {
				run("read_entry", func(i int) int { _, r, err := t.decodeIndexEntry(ix, kvs[i], true); must(0, err); return len(r) })
				run("owner", func(i int) int { k, _, err := t.decodeIndexEntry(ix, kvs[i], false); must(0, err); return len(k) })
			}
		}
		def := must(json.Marshal(t))
		run("definition", func(int) int { var d Table; must(0, json.Unmarshal(def, &d)); return len(d.Bound("s", "t").Columns) })
		if t.ID == 7 {
			benchScan(b, t, keys, vals)
		}
	}
	benchValues(b)
}

// benchScan is WHERE k > 20000 AND pad LIKE '%77%' GROUP BY k % 1000 with COUNT(*), SUM(k) and
// SUM(LENGTH(c)).
func benchScan(b *testing.B, t *Table, keys []fdb.Key, vals [][]byte) {
	wanted := []bool{false, true, true, true}
	b.Run("scan/sysbench", func(b *testing.B) {
		b.ReportAllocs()
		out := make(Row, 4)
		type group struct{ n, k, c uint64 }
		groups := map[uint64]*group{}
		for i := range b.N {
			i &= len(vals) - 1
			must(t.decodeRow(out, keys[i], vals[i], wanted))
			if int64(out[1].N) <= 20000 || !strings.Contains(out[3].S, "77") {
				continue
			}
			g := groups[out[1].N%1000]
			if g == nil {
				g = &group{}
				groups[out[1].N%1000] = g
			}
			g.n, g.k, g.c = g.n+1, g.k+out[1].N, g.c+uint64(len(out[2].S))
		}
		sink += len(groups)
	})
}

func benchValues(b *testing.B) {
	run := func(name string, f func(i int) int) {
		b.Run(name, func(b *testing.B) {
			b.ReportAllocs()
			for i := range b.N {
				sink += f(i & 255)
			}
		})
	}
	r := numbers(3)
	var nums, times []string
	var decs, ats []Value
	for range 256 {
		nums = append(nums, fmt.Sprintf("%d.%02d", r.next(1000000), r.next(100)))
		times = append(times, fmt.Sprintf("2026-%02d-%02d %02d:%02d:%02d", 1+r.next(12), 1+r.next(28), r.next(24), r.next(60), r.next(60)))
		d, _ := ParseDecimal(nums[len(nums)-1])
		at, _ := ParseDatetime(times[len(times)-1], 0)
		decs, ats = append(decs, d), append(ats, at)
	}
	run("value/parse_decimal", func(i int) int { d, _ := ParseDecimal(nums[i]); return int(d.N) })
	run("value/add_decimal", func(i int) int { return int(AddDecimal(decs[i], decs[(i+1)&255], false).N) })
	run("value/mul_decimal", func(i int) int { return int(MulDecimal(decs[i], decs[(i+1)&255]).N) })
	run("value/decimal_text", func(i int) int { return len(decs[i].String()) })
	run("value/parse_datetime", func(i int) int { d, _ := ParseDatetime(times[i], 0); return int(d.N) })
	run("value/datetime_text", func(i int) int { return len(ats[i].String()) })
	words := strings.Fields("customer order status delivered pending address street city country amount price quantity discount total currency shipping method payment card")
	r = numbers(11)
	var docs []string
	size := 0
	for range 256 {
		s := "{"
		for range 60 {
			s += fmt.Sprintf("%q: %q, ", words[r.next(uint64(len(words)))], words[r.next(uint64(len(words)))]+fmt.Sprint(r.next(1000)))
		}
		docs = append(docs, s+"}")
		size += len(s) + 1
	}
	for _, m := range []Method{Zlib, LZ4, Zstd} {
		for _, d := range []*Dictionary{nil, {ID: 1, Data: []byte(docs[0] + docs[1])}} {
			how := &Compression{Method: m, with: d}
			name := fmt.Sprintf("%d", m)
			if d != nil {
				name += "_dictionary"
			}
			var small [][]byte
			packed := 0
			for _, s := range docs {
				x := must(how.squeeze([]byte(s), &UsualPacking))
				small = append(small, x)
				packed += len(x)
			}
			fmt.Printf("packed bytes with %s: %.1f of %.1f\n", name, float64(packed)/256, float64(size)/256)
			run("pack/"+name, func(i int) int { b, _ := how.pack(nil, 2, docs[i], &UsualPacking); return len(b) })
			run("unpack/"+name, func(i int) int { return len(must(d.unpack(m, small[i], len(docs[i])))) })
		}
	}
}
