//go:build reference

package store

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math/rand/v2"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

var columnTypes = []ColumnType{TinyInt, SmallInt, MediumInt, IntType, BigInt, DecimalType, DatetimeType, Char, Varchar, TimestampType, Text, DateType,
	FloatType, DoubleType, TimeType, YearType, BitType, EnumType, SetType, UUIDType, Inet6Type, Inet4Type, JSONType, VectorType, GeometryType}

func randomColumn(r *rand.Rand, id int) *Column {
	c := &Column{ID: id, Name: fmt.Sprintf("c%d", id), Type: columnTypes[r.IntN(len(columnTypes))], NotNull: r.IntN(3) == 0}
	if r.IntN(3) == 0 {
		c.Type = Varchar
	}
	switch c.Type {
	case TinyInt, SmallInt, MediumInt, IntType, BigInt:
		c.Unsigned = r.IntN(2) == 0
	case YearType:
		c.Unsigned = true
	case BitType:
		c.Unsigned, c.Length = true, 1+r.IntN(64)
	case DecimalType:
		c.Length = 1 + r.IntN(65)
		if r.IntN(2) == 0 {
			c.Length = 1 + r.IntN(20)
		}
		c.Scale = r.IntN(min(c.Length, 30) + 1)
	case DatetimeType, TimestampType, TimeType:
		if r.IntN(2) == 0 {
			c.Scale = r.IntN(7)
		}
	case Char, Varchar, Text:
		c.Length = 200
		if c.Binary = r.IntN(5) == 0; !c.Binary && r.IntN(2) == 0 {
			c.Collation = Collation(r.IntN(6))
		}
	case EnumType:
		for i := range []int{1 + r.IntN(5), 300}[r.IntN(2)] {
			c.Members = append(c.Members, fmt.Sprintf("m%d", i))
		}
		c.Collation = Collation(r.IntN(6))
	case SetType:
		for i := range 1 + r.IntN(63) { // Go cannot read the 64th in keys
			c.Members = append(c.Members, fmt.Sprintf("m%d", i))
		}
	}
	return c
}

// columnValue returns a value that the column can have. Texts have about so many characters at
// most.
func columnValue(r *rand.Rand, c *Column, most int) Value {
	if !c.NotNull && r.IntN(6) == 0 {
		return Value{}
	}
	return notNull(r, c, most)
}

func notNull(r *rand.Rand, c *Column, most int) Value {
	whole := func(bits int) Value {
		n := integer(r)
		if r.IntN(2) == 0 {
			n >>= r.IntN(64)
		}
		if c.Unsigned {
			return UintValue(n << (64 - bits) >> (64 - bits))
		}
		return IntValue(int64(n<<(64-bits)) >> (64 - bits))
	}
	switch c.Type {
	case TinyInt:
		return whole(8)
	case SmallInt:
		return whole(16)
	case MediumInt:
		return whole(24)
	case IntType:
		return whole(32)
	case BigInt:
		return whole(64)
	case BitType:
		return whole(c.Length)
	case YearType:
		return UintValue(uint64(1901 + r.IntN(255)))
	case DecimalType:
		s := digits(r, 1+r.IntN(c.Length))
		if c.Scale > 0 {
			s = digits(r, max(c.Scale, r.IntN(c.Length+1)))
			s = s[:len(s)-c.Scale] + "." + s[len(s)-c.Scale:]
		}
		if r.IntN(2) == 0 {
			s = "-" + s
		}
		v, ok := ParseDecimal(s)
		if !ok || int(v.Scale) != c.Scale {
			panic(s)
		}
		return v
	case DatetimeType, TimestampType:
		return moment(r, c.Scale)
	case DateType:
		return moment(r, 0).ToDate()
	case TimeType:
		return clockSpan(r, c.Scale)
	case FloatType, DoubleType:
		return c.FloatValue(floating(r))
	case EnumType:
		return c.Member(uint64(r.IntN(len(c.Members) + 1)))
	case SetType:
		n := integer(r) << (64 - len(c.Members)) >> (64 - len(c.Members))
		return c.Member(n)
	case UUIDType, Inet6Type, Inet4Type:
		for {
			if v := address(r); v.K == addresses[c.Type].kind {
				return v
			}
		}
	}
	s := text(r, most)
	if r.IntN(3) == 0 {
		s = randomWord(r)
	}
	if most > 200 && r.IntN(3) == 0 {
		s = largeText(r)
	}
	switch {
	case c.Type == JSONType:
		return Value{K: JSON, S: s}
	case c.Binary || !c.Type.IsText():
		return BytesValue(s)
	}
	return StringValue(s).Collated(c.Collation)
}

func randomWord(r *rand.Rand) string {
	return []string{"", "a", "Hello World", "user17@example.com", "FunDB", "x y ", "ABCdef-123_X", "2b1e7a44-3c11-4f2e-9a52-0123456789ab", "straße"}[r.IntN(9)]
}

func largeText(r *rand.Rand) string {
	n := 1 << (5 + r.IntN(13))
	n = n/2 + r.IntN(n)
	var b strings.Builder
	words := 1 + r.IntN(200)
	for b.Len() < n {
		if words < 20 {
			b.WriteString(digits(r, 50))
		} else {
			fmt.Fprintf(&b, "word%d ", r.IntN(words))
		}
	}
	return b.String()[:n]
}

// altered returns the definition after changes for which rows need not be written anew.
func altered(r *rand.Rand, t *Table) *Table {
	def := &Table{ID: t.ID, PrimaryKey: slices.Clone(t.PrimaryKey), Versioning: t.Versioning}
	for _, c := range t.Columns {
		x := *c
		def.Columns = append(def.Columns, &x)
	}
	next := 100
	for range 1 + r.IntN(4) {
		switch at := r.IntN(len(def.Columns)); r.IntN(4) {
		case 0: // drop
			if c := def.Columns[at]; !slices.Contains(def.PrimaryKey, at) && c.RowTime == "" {
				def.Columns = slices.Delete(def.Columns, at, at+1)
				for i, k := range def.PrimaryKey {
					if k > at {
						def.PrimaryKey[i]--
					}
				}
			}
		case 1, 2:
			c := randomColumn(r, next)
			next++
			if r.IntN(2) == 0 {
				v := notNull(r, c, 20)
				c.Initial = &v
			}
			def.Columns = slices.Insert(def.Columns, at, c)
			for i, k := range def.PrimaryKey {
				if k >= at {
					def.PrimaryKey[i]++
				}
			}
		case 3: // more room
			c := def.Columns[at]
			wider := map[ColumnType]ColumnType{TinyInt: SmallInt, SmallInt: IntType, MediumInt: IntType, IntType: BigInt}
			if to := wider[c.Type]; to != "" {
				c.Type = to
			} else if c.Type == EnumType {
				for range 300 {
					c.Members = append(slices.Clip(c.Members), "new")
				}
			} else if c.Type == DecimalType {
				c.Length = min(65, c.Length+r.IntN(20))
			}
		}
	}
	return def
}

func randomIndex(r *rand.Rand, t *Table, id int64) *Index {
	ix := &Index{ID: id, Name: fmt.Sprintf("i%d", id), Unique: r.IntN(3) == 0, State: IndexPublic, Bare: r.IntN(4) == 0}
	for range 1 + r.IntN(3) {
		c := r.IntN(len(t.Columns))
		if x := t.Columns[c]; x.Type == JSONType || x.Type == VectorType || x.Type == GeometryType || slices.Contains(ix.Columns, c) {
			continue
		}
		cut := 0
		if t.Columns[c].Type.IsText() && r.IntN(4) == 0 {
			cut = 1 + r.IntN(8)
		}
		ix.Columns, ix.Prefixes = append(ix.Columns, c), append(ix.Prefixes, cut)
	}
	if len(ix.Columns) == 0 {
		return nil
	}
	for range r.IntN(3) {
		if c := r.IntN(len(t.Columns)); !slices.Contains(ix.Include, c) {
			ix.Include = append(ix.Include, c)
		}
	}
	t.LayOut(ix)
	return ix
}

func sign(n int) byte { return byte(1 + max(-1, min(1, n))) }

// orders compares each key with each.
func orders(keys []fdb.Key) (out []byte) {
	for _, a := range keys {
		for _, b := range keys {
			out = append(out, sign(bytes.Compare(a, b)))
		}
	}
	return out
}

func must[T any](v T, err error) T {
	if err != nil {
		panic(err)
	}
	return v
}

// TestWriteRows writes tables of all types with rows: how they are decoded, also after the
// table was altered, in which order their keys are, what index entries have, and which rows
// are in the range of a scan. Each record is a table:
//
//	definition, altered definition, rows, decoded rows, rows decoded after the change, past
//	rows decoded, order of the primary keys, number of indexes,
//	for each index: what it holds, which columns it has, what is unique, order, decoded entries,
//	for each scan: index or -1, number of equal columns, 0 none, 1 exclusive, 2 inclusive for
//	both limits, the values, which rows are found
func TestWriteRows(t *testing.T) {
	r := newRand()
	var out vectors
	for range times(t, 3000) {
		def := &Table{ID: 1 + int64(r.IntN(100000))}
		for i := range 1 + r.IntN(14) {
			def.Columns = append(def.Columns, randomColumn(r, i+1))
		}
		for range 1 + r.IntN(3) {
			c := r.IntN(len(def.Columns))
			if x := def.Columns[c]; x.Type != JSONType && x.Type != VectorType && x.Type != GeometryType && !slices.Contains(def.PrimaryKey, c) {
				x.NotNull = true
				def.PrimaryKey = append(def.PrimaryKey, c)
			}
		}
		if len(def.PrimaryKey) == 0 {
			def.Columns = append(def.Columns, &Column{ID: 50, Name: "id", Type: BigInt, NotNull: true})
			def.PrimaryKey = []int{len(def.Columns) - 1}
		}
		long := r.IntN(6) == 0
		if long {
			for _, c := range def.Columns {
				if c.Type.IsText() || c.Type == JSONType {
					c.Storage = []string{"", "", External, Inline}[r.IntN(4)]
					if r.IntN(3) == 0 {
						c.Compression = &Compression{Method: Method(r.IntN(3))}
					}
				}
			}
		}
		if r.IntN(8) == 0 {
			def.Versioning = &Versioning{ID: 90, Parts: 91}
			def.Columns = append(def.Columns, &Column{ID: 51, Name: "s", Type: TimestampType, Scale: 6, NotNull: true, RowTime: RowStart},
				&Column{ID: 52, Name: "e", Type: TimestampType, Scale: 6, NotNull: true, RowTime: RowEnd})
		}
		if def.Versioning == nil {
			for i := range int64(r.IntN(4)) {
				if ix := randomIndex(r, def, i+1); ix != nil {
					def.Indexes = append(def.Indexes, ix)
				}
			}
		}
		def2 := altered(r, def)
		stored, stored2 := must(json.Marshal(def)), must(json.Marshal(def2))
		tab, tab2 := def.Bound("s", "t"), def2.Bound("s", "t")

		n := 1 + r.IntN(8)
		var given, got, got2, past Row
		var rows []Row
		var keys []fdb.Key
		for i := range n {
			most := 12
			if long {
				most = 300
			}
			row := make(Row, len(def.Columns))
			for j, c := range def.Columns {
				if row[j] = columnValue(r, c, most); i > 0 && r.IntN(3) == 0 {
					row[j] = rows[i-1][j]
					if x := row[j]; x.K == String && r.IntN(2) == 0 {
						row[j].S = variant(r, x.S)
					}
				}
				if c.RowTime == RowEnd {
					row[j] = EndOfTime
				}
			}
			rows, given = append(rows, row), append(given, row...)
			key := tab.RowKey(row)
			keys = append(keys, key)
			decode := func(t, by *Table, key fdb.Key) Row {
				val, parts := t.storedRow(t.EncodeRow(row, &UsualPacking))
				written := map[string][]byte{}
				for i, p := range parts {
					written[string(t.partKey(key, i))] = p
				}
				return must(by.DecodeRow(key, must(t.assembled(key, val, written))))
			}
			got = append(got, decode(tab, tab, key)...)
			got2 = append(got2, decode(tab, tab2, key)...)
			if p := tab.Past(); p != nil {
				row = slices.Clone(row)
				row[len(row)-1] = moment(r, 6)
				given = append(given[:len(given)-len(row)], row...)
				past = append(past, decode(p, p, p.RowKey(row))...)
			}
		}
		rec := []any{stored, stored2, given, got, got2, past, orders(keys), len(tab.Indexes)}
		all := [][]fdb.Key{keys}
		for _, ix := range tab.Indexes {
			var has, unique []byte
			var entries Row
			var list []fdb.Key
			for c := range def.Columns {
				has = append(has, b2i(ix.Has(c)))
			}
			for _, row := range rows {
				key, val, one := tab.indexEntry(ix, row)
				list, unique = append(list, key), append(unique, b2i(one))
				_, back, err := tab.decodeIndexEntry(ix, fdb.KeyValue{Key: key, Value: val}, true)
				if err != nil {
					t.Fatal(err)
				}
				for c := range back {
					if !ix.Has(c) {
						back[c] = Value{}
					}
				}
				entries = append(entries, back...)
				owner, _, err := tab.decodeIndexEntry(ix, fdb.KeyValue{Key: key, Value: val}, false)
				if err != nil || !bytes.Equal(owner, tab.RowKey(row)) {
					t.Fatal("wrong row ", err)
				}
			}
			all = append(all, list)
			rec = append(rec, string(must(json.Marshal(ix.Holds))), has, unique, orders(list), entries)
		}
		for range r.IntN(5) {
			at := r.IntN(len(all))
			var ix *Index
			cols := tab.PrimaryKey
			if at > 0 {
				ix = tab.Indexes[at-1]
				if cols = ix.Columns; !ix.Unique {
					cols = tab.KeyColumns(ix)
				}
			}
			equal := r.IntN(len(cols) + 1)
			from := func(i int) Value { return rows[r.IntN(n)][cols[i]] }
			var vals Row
			some := rows[r.IntN(n)]
			for i := range equal {
				vals = append(vals, some[cols[i]])
			}
			var limits [2]*Bound
			how := [2]byte{}
			for i := range limits {
				v := Value{}
				if equal < len(cols) && r.IntN(2) == 0 {
					if v = from(equal); !v.IsNull() {
						limits[i] = &Bound{v, r.IntN(2) == 0}
						how[i] = 1 + b2i(limits[i].Inclusive)
					}
				}
				vals = append(vals, v)
			}
			kr := tab.ScanRange(ix, vals[:equal], limits[0], limits[1])
			var found []byte
			for _, k := range all[at] {
				found = append(found, b2i(bytes.Compare(k, kr.Begin.FDBKey()) >= 0 && bytes.Compare(k, kr.End.FDBKey()) < 0))
			}
			rec = append(rec, at-1, equal, how[:], vals, found)
		}
		out.add(rec...)
	}
	out.write(t, "rows")
}

func b2i(b bool) byte {
	if b {
		return 1
	}
	return 0
}

func ptr[T any](v T) *T { return &v }

// TestWriteCatalog writes definitions in which every field has a value.
func TestWriteCatalog(t *testing.T) {
	times(t, 1)
	at := time.Date(2026, 12, 31, 23, 59, 58, 123456000, time.UTC)
	part := func(name string, id int64) *Partition {
		return &Partition{Name: name, ID: id, Below: []Limit{{Value: IntValue(5)}, {Max: true}}, In: [][]Value{{StringValue("a"), {}}, {BytesValue("\xff\x00")}},
			Rest: true, Shown: "x", Comment: "c", MaxRows: 5, MinRows: 6, Unchecked: true,
			Layout: &Layout{Columns: map[int]int{1: 2, 3: 4}, Initial: map[int]*Value{1: ptr(IntValue(-7))}, Indexes: map[int64]IndexLayout{5: {ID: 6, Epoch: 7}}}}
	}
	sub := part("outer", 0)
	sub.Sub = []*Partition{part("s1", 21), part("s2", 22)}
	table := &Table{ID: 7, NextIndexID: 9, NextColumnID: 12, Created: at, Counting: Counted, LogCopy: LogCopying, Collation: IgnoreCasePad, Comment: "<é & \"x\">",
		PrimaryKey: []int{0}, KeyPeriod: true, Period: &Period{Name: "p", Start: 1, End: 2},
		Columns: []*Column{
			{ID: 1, Name: "a", Type: BigInt, Unsigned: true, NotNull: true, AutoInc: true, Display: 20, ZeroFill: true},
			{ID: 2, Name: "b", Type: DecimalType, Length: 65, Scale: 30, Default: ptr(DecimalValue(bigPower(40), 3)), Initial: ptr(Value{K: Decimal, Scale: 30, N: 5}), Comment: "x"},
			{ID: 3, Name: "c", Type: Varchar, Length: 10, Binary: true, Collation: Binary, Default: ptr(BytesValue("\xff\xfea")), Invisible: true, Compression: &Compression{Method: Zstd, Dictionary: 8}, Storage: External},
			{ID: 4, Name: "d", Type: DatetimeType, Scale: 6, DefaultNow: true, UpdateNow: true, RowTime: RowStart, Implicit: true, Unversioned: true},
			{ID: 5, Name: "e", Type: EnumType, Members: []string{"x", "ÿ"}, Hidden: true, Default: ptr(Value{})},
			{ID: 6, Name: "f", Type: GeometryType, Shape: 3, SRID: ptr(uint32(0)), DefaultExpr: "uuid()"},
			{ID: 7, Name: "g", Type: VectorType, Exact: true, Generated: "a + 1", Stored: true},
		},
		Indexes: []*Index{{ID: 1, Name: "i", Unique: true, Columns: []int{1, 2}, Prefixes: []int{0, 5}, Desc: []bool{true, false}, Comment: "c", Invisible: true, State: IndexPublic,
			Epoch: 3, Past: 4, Period: true, Include: []int{3}, Bare: true, Holds: []int{3}}},
		FullText: []*Index{{ID: 2, Name: "t", Columns: []int{2}, State: IndexBuilding, Text: &TextIndex{Ngram: true, AllWords: true}},
			{ID: 3, Name: "v", Columns: []int{6}, State: IndexPublic, Vector: &VectorIndex{Cosine: true}},
			{ID: 4, Name: "s", Columns: []int{5}, State: IndexPublic, Spatial: &SpatialIndex{Axis: 6378137, Flattening: 298.257223563, Unit: 0.017453292519943278}}},
		Checks:       []*Check{{Name: "c", Expr: "a > 1", NotEnforced: true, Column: "a", Period: true}},
		View:         &View{Query: "select 1", Schema: "s", Columns: []string{"a"}, Listed: true, Algorithm: "MERGE", Security: "INVOKER", Definer: "u@h", Collation: "x", Check: "LOCAL"},
		Sequence:     &Sequence{Origin: 1, Start: 2, Min: -3, Max: 4, Increment: 5, Cache: 6, Cycle: true},
		ForeignKeys:  []*ForeignKey{{Name: "f", Columns: []int{1}, Schema: "s", Table: "t", Parent: []string{"x"}, OnDelete: "CASCADE", OnUpdate: "SET NULL"}},
		Triggers:     []*Trigger{{Name: "t", Timing: "BEFORE", Event: "UPDATE", Columns: []string{"a"}, Body: "set @a = 1", Definer: "u@h", Mode: "ANSI", Collation: "x", Created: at}},
		Rewrite:      &Rewrite{ID: 5, Closing: true, Parts: [][2]int64{{1, 2}}, From: [][2]int64{{3, 4}, {5, 6}}},
		Versioning:   &Versioning{ID: 1, Parts: 2, Implicit: true},
		Partitioning: &Partitioning{By: Division{Method: ByRange, Columns: []string{"a", "c"}}, Sub: &Division{Method: ByKey, Linear: true, Algorithm: 2, MariaDB: true, Expr: "x", Chosen: []string{"a"}, Named: true, Counted: true}, Parts: []*Partition{sub}, Interval: "1"},
	}
	many := &Table{ID: 8, Columns: table.Columns[:1], PrimaryKey: []int{0}, Partitioning: &Partitioning{By: Division{Method: ByHash, Expr: "a"}}}
	for i := range MaxPartitions {
		many.Partitioning.Parts = append(many.Partitioning.Parts, &Partition{Name: fmt.Sprintf("p%d", i), ID: int64(100 + i)})
	}
	var v vectors
	add := func(kind string, x any) { v.add(kind, must(json.Marshal(x))) }
	add("table", table)
	add("table", &Table{})
	v.add("table", must(encodeTable(many)))
	add("schema", &Schema{Collation: CaseSensitive})
	add("routine", &Routine{Name: "r", Params: "a int", Returns: "int", Characteristics: "c", Body: "begin end", Deterministic: true, Access: "READS SQL DATA", Security: "DEFINER", Comment: "c",
		Definer: "u@h", Mode: "m", Collation: "x", Created: at, Altered: at, Language: "JAVASCRIPT", Libraries: []LibraryUse{{"s", "n", "a"}}})
	add("event", &Event{ID: 1, Name: "e", Body: "b", Definer: "d", Mode: "m", Zone: "+00:00", Collation: "c", Comment: "x", Preserve: true, Status: "DISABLED", Originator: 5, At: &at, Every: 3, Unit: "DAY", Starts: &at, Ends: &at, Created: at, Altered: at})
	limits := TenantLimits{Connections: 1, Storage: 2, Units: 3, BurstUnits: 4, BurstSeconds: 5}
	add("account", &Account{Plugin: "caching_sha2_password", Hash: []byte("h\xff"), Older: []byte{1}, Locked: true, Expired: true, Lifetime: ptr(0), Changed: at, TLS: true, Comment: "{}", Limits: limits, Global: 1 << 40,
		Dynamic: map[string]bool{"X": true}, Schemas: map[string]Privilege{"s%": 5}, Tables: map[string]map[string]TableGrant{"s": {"t": {All: 3, Columns: map[string]Privilege{"c": 1}}}},
		Routines: map[string]map[string]Privilege{"s": {"FUNCTION f": 8}}, Roles: map[AccountName]bool{{"r@x", "%"}: true}, DefaultRoles: []AccountName{{"r", "h"}}})
	add("tenant", &Tenant{ID: 1, Name: "n", Port: 3307, User: "u", State: TenantDropping, Limits: limits, Created: at, Changed: at, Promoted: &at,
		Branch: &Branch{Parent: 1, Snapshot: "s", Epoch: 2, Below: 3, Expires: &at, Lifetime: time.Hour, Script: "x", Promoting: true, Slowdown: 5}})
	add("binlog", &Binlog{On: true, Epoch: 1, Expire: 2, Minimal: true, Copying: true, UUID: "u"})
	add("dictionary", &Dictionary{ID: 1, Name: "d", Data: []byte("abc\x00\xff")})
	add("system", &SpatialSystem{ID: 1, Name: "n", Organization: ptr("o"), OrganizationID: 2, Definition: "d", Description: ptr(""), Dropped: true})
	add("snapshots", &snapshots{Last: 1, List: []*Snapshot{{Epoch: 1, Name: "s", Created: at, Below: 2, MaxHistory: 3, Expires: &at, Implicit: true, Lost: &at, Promoted: []int64{1}, Released: &at}}, Free: []freed{{1, at}}})
	add("long", &Long{On: true, MaxHistory: 5, Large: true, MaxLarge: 6})
	add("pending", []*pending{{ID: 1, Open: true, Bytes: 2, Speed: 1.5, Tables: []pendingTable{{1, "s", "t", true}}}})
	v.write(t, "catalog")
}

// TestWriteBlocks writes values compressed by Go without a frame, so that others have to read
// them.
func TestWriteBlocks(t *testing.T) {
	r := newRand()
	var v vectors
	dictionaries := []*Dictionary{nil}
	for range 4 {
		dictionaries = append(dictionaries, &Dictionary{Data: []byte(largeText(r))})
	}
	dictionaries[1].Data = []byte("word1 word2 {\"name\": \"")
	for i, d := range dictionaries {
		v.add("dictionary", i, d.data())
	}
	for range times(t, 2000) {
		i, s := r.IntN(len(dictionaries)), largeText(r)
		if r.IntN(3) > 0 {
			s = s[:min(len(s), 20+r.IntN(500))]
		}
		for _, m := range []Method{Zlib, LZ4} {
			b := must((&Compression{Method: m, with: dictionaries[i]}).squeeze([]byte(s), &UsualPacking))
			if len(b) > 0 {
				v.add(i, int(m), b, s)
			}
		}
	}
	v.write(t, "blocks")
}
