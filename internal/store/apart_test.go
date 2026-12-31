package store

import (
	"encoding/binary"
	"math/rand/v2"
	"reflect"
	"slices"
	"strings"
	"testing"
)

// Whatever is stored of a long row, together it is the row again, and its key alone is
// enough for the columns that are not apart.
func TestRowsStoredApart(t *testing.T) {
	tab := &Table{ID: 3, PrimaryKey: []int{0}, Columns: []*Column{
		{ID: 1, Name: "id", Type: BigInt}, {ID: 2, Name: "s", Type: Varchar, Length: 100}, {ID: 5, Name: "x", Type: Text},
		{ID: 6, Name: "d", Type: DecimalType, Length: 40, Scale: 2}, {ID: 7, Name: "y", Type: Text},
		{ID: 9, Name: "f", Type: DoubleType}, {ID: 10, Name: "z", Type: Text, Compression: &Compression{Method: LZ4}},
		{ID: 11, Name: "e", Type: Text, Storage: External}, {ID: 12, Name: "i", Type: Text, Storage: Inline}}}
	tab.bind("ks", "db", "t")
	big, _ := ParseDecimal("12345678901234567890123.45")
	r := rand.New(rand.NewPCG(1, 2))
	sizes := []int{0, 1, shortValue, shortValue + 1, 127, 128, largeValue - 1, largeValue, longRow - 100, longRow, partSize - 50, partSize, partSize + 1, 3 * partSize}
	text := func() Value {
		n := sizes[r.IntN(len(sizes))]
		switch r.IntN(8) {
		case 0:
			return Value{}
		case 1:
			return StringValue(strings.Repeat("ab", n/2))
		}
		b := make([]byte, n)
		for i := range b {
			b[i] = byte(' ' + r.IntN(90))
		}
		return StringValue(string(b))
	}
	used := [4]int{}
	for range 400 {
		row := Row{IntValue(r.Int64()), StringValue("short"), text(), big, text(), FloatValue(1.5), text(), text(), text()}
		var p *Packing
		if r.IntN(2) == 0 {
			p = &Packing{Threshold: 96}
		}
		key, enc := tab.RowKey(row), tab.EncodeRow(row, p)
		val, parts := tab.storedRow(enc)
		used[val[0]]++
		if len(val) > partSize || len(parts) > tab.parts(row) || val[0] == rowFormat && len(parts) > 0 {
			t.Fatalf("%d bytes, %d parts of at most %d", len(val), len(parts), tab.parts(row))
		}
		written := map[string][]byte{}
		for i, x := range parts {
			if len(x) > partSize {
				t.Fatal("a part is too large")
			}
			written[string(tab.partKey(key, i))] = x
		}
		if val[0] != bigFormat {
			got, err := tab.lacks(val, []bool{8: false, 7: true}[:9], nil)
			if want := row[7].K == String && len(row[7].S) > shortValue; err != nil || want != (got > 0) {
				t.Fatalf("external value of %d bytes: %d apart, %v", len(row[7].S), got, err)
			}
			if got, err = tab.lacks(val, []bool{8: true}, nil); err != nil || got > 0 && len(enc)-len(row[8].S) < partSize-len(row[8].S)-1000 {
				t.Fatalf("inline value of %d bytes in %d: %d apart, %v", len(row[8].S), len(enc), got, err)
			}
		}
		if n, err := partsOf(val); err != nil || n != len(parts) {
			t.Fatal(n, len(parts), err)
		}
		whole, err := tab.assembled(key, val, written)
		if err != nil || !slices.Equal(whole, enc) {
			t.Fatal("not the same row again", err)
		}
		for range 5 {
			wanted := make([]bool, len(row))
			for i := range wanted {
				wanted[i] = r.IntN(3) == 0
			}
			lacks, err := tab.lacks(val, wanted, nil)
			if err != nil {
				t.Fatal(err)
			}
			got, err := tab.decodeRow(make(Row, len(row)), key, val, wanted)
			if lacks > 0 {
				if err == nil {
					t.Fatal("a value is missing without an error")
				}
				// Only the parts that are needed are read.
				some := make([][]byte, len(parts))
				if _, err := tab.lacks(val, wanted, func(from, to int) { copy(some[from:to], parts[from:to]) }); err != nil {
					t.Fatal(err)
				}
				var joined []byte
				if joined, err = tab.rejoined(val, some, wanted); err != nil {
					t.Fatal(err)
				}
				if n, err := tab.lacks(joined, wanted, nil); n != 0 || err != nil {
					t.Fatal(n, err)
				}
				got, err = tab.decodeRow(make(Row, len(row)), key, joined, wanted)
			}
			if err != nil {
				t.Fatal(err)
			}
			for i, w := range wanted {
				if w && !reflect.DeepEqual(got[i], row[i]) {
					t.Fatalf("column %d: %v", i, got[i].K)
				}
			}
		}
		if val[0] == apartFormat {
			if len(whole) > 100 && len(parts) > 0 {
				first := string(tab.partKey(key, 0))
				written[first] = written[first][1:]
				if _, err := tab.assembled(key, val, written); err == nil {
					t.Fatal("a part is short, without an error")
				}
			}
			for n := range min(len(val), 60) {
				if _, err := tab.DecodeRow(key, val[:n]); err == nil {
					t.Fatal("cut without an error")
				}
				tab.lacks(val[:n], make([]bool, len(row)), nil)
				tab.rejoined(append(slices.Clip(val[:n]), make([]byte, 60-n)...), nil, nil)
			}
		}
	}
	if used[rowFormat] == 0 || used[apartFormat] == 0 {
		t.Error(used)
	}
	// Many values, none of them large.
	wide := &Table{ID: 4, PrimaryKey: []int{0}}
	row := Row{}
	for i := range 200 {
		wide.Columns = append(wide.Columns, &Column{ID: i + 1, Name: "c", Type: Varchar, Length: 900})
		row = append(row, StringValue(strings.Repeat("x", 900)))
	}
	row[0], wide.Columns[0].Type = IntValue(1), BigInt
	wide.bind("ks", "db", "w")
	val, parts := wide.storedRow(wide.EncodeRow(row, nil))
	only := make([]bool, len(row))
	only[0] = true
	if n, err := wide.lacks(val, only, nil); val[0] != bigFormat || len(parts) != 2 || n != 0 || err != nil {
		t.Error(val[0], len(parts), n, err)
	}
	if got, err := wide.decodeRow(make(Row, len(row)), wide.RowKey(row), val, only); err != nil || got[0] != row[0] {
		t.Error(got[0], err)
	}
}

// Rows that older versions have stored can be read.
func TestOlderLongRows(t *testing.T) {
	tab := testTable()
	tab.Columns[3] = &Column{ID: 4, Name: "x", Type: Text}
	tab.Indexes = nil
	tab.bind("ks", "db", "t")
	for _, size := range []int{longRow + 1, 50000, partSize - 100, partSize + 1, 5*partSize + 7} {
		row := Row{IntValue(1), StringValue("s"), UintValue(2), StringValue(strings.Repeat("ab", size/2))}
		key, enc := tab.RowKey(row), tab.EncodeRow(row, nil)
		val, written := enc, map[string][]byte{}
		if len(enc) > partSize {
			val = binary.AppendUvarint([]byte{bigFormat}, uint64(len(enc)))
			for part := range slices.Chunk(enc, partSize) {
				written[string(tab.partKey(key, len(written)))] = part
			}
		}
		if len(written) > tab.parts(row) {
			t.Error("some parts would stay after the row is deleted")
		}
		whole, err := tab.assembled(key, val, written)
		if err != nil {
			t.Fatal(err)
		}
		if got, err := tab.DecodeRow(key, whole); err != nil || !reflect.DeepEqual(got, row) {
			t.Error(size, err)
		}
	}
}
