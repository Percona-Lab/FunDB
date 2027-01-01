package store

import (
	"fmt"
	"reflect"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Texts that follow from their weights have to come back as they were, and entries have to give
// back what they hold.
func TestIndexHolds(t *testing.T) {
	texts := []string{"", "a", "slug-1_2.html", "Zug", "é", "a b", "a ", " ", "a\x00b", "\x00", "\x00\xff", "ß", "ss", "ａ", "a\tb", "~!@#$%^&*()[]{}|\\;:'\"<>,./?`=+-_", "日本", "0", "🙂"}
	for b := range 128 {
		texts = append(texts, string(rune(b)), "x"+string(rune(b))+"y")
	}
	for c := range collationCount {
		for _, binary := range []bool{false, true} {
			tab := &Table{ID: 1, PrimaryKey: []int{0}, Columns: []*Column{
				{ID: 1, Name: "k", Type: Varchar, Length: 50, NotNull: true, Collation: c, Binary: binary},
				{ID: 2, Name: "s", Type: Varchar, Length: 50, Collation: c, Binary: binary},
				{ID: 3, Name: "n", Type: IntType},
				{ID: 4, Name: "v", Type: Varchar, Length: 50}, {ID: 5, Name: "w", Type: Varchar, Length: 50}},
				Indexes: []*Index{{ID: 1, Columns: []int{1, 2}}, {ID: 2, Unique: true, Columns: []int{1}, Include: []int{2, 3}}, {ID: 3, Columns: []int{0, 1}, Prefixes: []int{1, 0}},
					{ID: 4, Columns: []int{1}, Bare: true, Include: []int{1}}}}
			for _, ix := range tab.Indexes {
				tab.LayOut(ix)
			}
			tab.bind("ks", "db", "t")
			for i, s := range texts {
				value := func(s string) Value {
					if binary {
						return BytesValue(s)
					}
					return StringValue(s).Collated(c)
				}
				row := Row{value(s), value(texts[(i*7+3)%len(texts)]), IntValue(int64(i)), StringValue(s), Value{}}
				if i%5 == 0 {
					row[1], row[3] = Value{}, Value{}
				}
				for _, ix := range tab.Indexes {
					k, v, _ := tab.indexEntry(ix, row)
					_, got, err := tab.decodeIndexEntry(ix, fdb.KeyValue{Key: k, Value: v}, true)
					if err != nil {
						t.Fatalf("%v %q: %v", c, row, err)
					}
					for i := range row {
						if ix.Has(i) && !reflect.DeepEqual(got[i], row[i]) {
							t.Errorf("%v, binary %v, index %d: column %d is %#v, not %#v", c, binary, ix.ID, i, got[i], row[i])
						}
					}
					if key, _, err := tab.decodeIndexEntry(ix, fdb.KeyValue{Key: k, Value: v}, false); err != nil || string(key) != string(tab.RowKey(row)) {
						t.Errorf("index %d leads to %q, %v", ix.ID, key, err)
					}
				}
			}
			has := ""
			for _, ix := range tab.Indexes {
				has += " "
				for i := range tab.Columns {
					if ix.Has(i) {
						has += fmt.Sprint(i)
					}
				}
			}
			want := " 012 0123 01 1"
			if binary || c == Binary {
				want = " 012 0123 01 01"
			}
			if has != want {
				t.Errorf("%v, binary %v: the indexes have%s, not%s", c, binary, has, want)
			}
		}
	}
	if c := (&Column{Type: Varchar}); !c.follows("slug-1_2.html") || c.follows("Zug") || c.follows("é") {
		t.Error("the wrong texts follow from their weights")
	}
}
