package export

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/klauspost/compress/zstd"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// write exports rows into a new directory and returns that.
func write(t *testing.T, name string, columns []Column, o Options, rows ...[]store.Value) string {
	t.Helper()
	dir := t.TempDir()
	w, err := NewWriter(Directory{dir}, name, columns, o)
	if err != nil {
		t.Fatal(err)
	}
	for _, r := range rows {
		if err := w.Write(r); err != nil {
			t.Fatal(err)
		}
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	if err := w.Commit(); err != nil {
		t.Fatal(err)
	}
	return dir
}

func read(t *testing.T, path ...string) string {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(path...))
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func usual() Fields { return Fields{Terminator: "\t", End: "\n", Enclosed: -1, Escaped: '\\'} }

func TestText(t *testing.T) {
	columns := []Column{{Name: "id", Type: Int32, Number: true, Width: 4}, {Name: "s", Width: 6}, {Name: "b", Type: Binary, Width: 3}}
	row := []store.Value{store.IntValue(-1), store.StringValue("a\tb\\\nü\"n"), store.BytesValue("\x00\xff")}
	null := []store.Value{{}, {}, {}}
	for _, c := range []struct {
		change func(*Fields)
		want   string
	}{
		{func(f *Fields) {}, "-1\ta\\\tb\\\\\\\nü\"n\t\\0\xff\n\\N\t\\N\t\\N\n"},
		{func(f *Fields) { f.Escaped = -1 }, "-1\ta\tb\\\nü\"n\t\x00\xff\nNULL\tNULL\tNULL\n"},
		{func(f *Fields) { f.Terminator, f.Enclosed, f.Optionally = ",", '"', true }, "-1,\"a\tb\\\\\\\nü\\\"n\",\"\\0\xff\"\n\\N,\\N,\\N\n"},
		{func(f *Fields) { f.Terminator, f.Enclosed = ",", 'n' }, "n-1n,na\tb\\\\\\\nü\"nnn,n\\0\xffn\n\\N,\\N,\\N\n"},
		{func(f *Fields) { f.Terminator, f.Start, f.End = "n", ">", "<" }, ">-1na\tb\\\\\nü\"nn\\0\xff<>\\Nn\\Nn\\N<"},
		{func(f *Fields) { f.Terminator, f.Escaped = "", -1 }, "-1  a\tb\\\n\xc3\x00\xff \n             \n"},
		{func(f *Fields) { f.Charset = "ascii" }, "-1\ta\\\tb\\\\\\\n?\"n\t\\0\xff\n\\N\t\\N\t\\N\n"},
		{func(f *Fields) { f.Charset = "latin1" }, "-1\ta\\\tb\\\\\\\n\xfc\"n\t\\0\xff\n\\N\t\\N\t\\N\n"},
	} {
		f := usual()
		c.change(&f)
		if got := read(t, write(t, "f", columns, Options{Format: Text, Fields: f}, row, null), "f"); got != c.want {
			t.Errorf("%+v:\n%q, want\n%q", f, got, c.want)
		}
	}
	f := usual()
	f.Terminator = ","
	rows := [][]store.Value{row, null, {store.IntValue(5), store.StringValue(""), store.BytesValue("x,y")}}
	want := "id,s,b\n-1,\"a\tb\\\nü\"\"n\",\x00\xff\n,,\n5,\"\",\"x,y\"\n"
	if got := read(t, write(t, "f", columns, Options{Format: CSV, Header: true, Fields: f}, rows...), "f"); got != want {
		t.Errorf("%q, want %q", got, want)
	}
	if got := read(t, write(t, "f", columns, Options{Format: Dump}, []store.Value{store.IntValue(1), {}, store.BytesValue("\n")}), "f"); got != "1\x00\n" {
		t.Errorf("%q", got)
	}
}

// Large files are compressed in pieces, which the usual programs read as one.
func TestCompression(t *testing.T) {
	columns := []Column{{Name: "id", Type: Int32, Number: true}, {Name: "s"}}
	var rows [][]store.Value
	var want strings.Builder
	for i := range 200_000 {
		s := fmt.Sprintf("text %d", i*7919%1000)
		rows = append(rows, []store.Value{store.IntValue(int64(i)), store.StringValue(s)})
		fmt.Fprintf(&want, "%d\t%s\n", i, s)
	}
	for _, c := range []struct {
		kind  Compression
		level int
		open  func(io.Reader) (io.Reader, error)
	}{
		{None, 0, func(r io.Reader) (io.Reader, error) { return r, nil }},
		{Gzip, 0, func(r io.Reader) (io.Reader, error) { return gzip.NewReader(r) }},
		{Gzip, 9, func(r io.Reader) (io.Reader, error) { return gzip.NewReader(r) }},
		{Zstd, 0, func(r io.Reader) (io.Reader, error) { return zstd.NewReader(r) }},
		{Zstd, 19, func(r io.Reader) (io.Reader, error) { return zstd.NewReader(r) }},
	} {
		text := read(t, write(t, "f", columns, Options{Format: Text, Compression: c.kind, Level: c.level, Fields: usual()}, rows...), "f")
		r, err := c.open(strings.NewReader(text))
		if err != nil {
			t.Fatal(err)
		}
		if got, err := io.ReadAll(r); err != nil || string(got) != want.String() {
			t.Errorf("%s %d: %d bytes, want %d: %v", c.kind, c.level, len(got), want.Len(), err)
		}
	}
}

func TestParts(t *testing.T) {
	for name, want := range map[string]string{"a": "a.part_00003", "d/a.csv.gz": "d/a.part_00003.csv.gz", "a.b/c.PARQUET": "a.b/c.part_00003.PARQUET", ".csv": ".csv.part_00003", "x.v1": "x.v1.part_00003"} {
		if got := PartName(name, 3); got != want {
			t.Errorf("%s: %s, want %s", name, got, want)
		}
	}
	columns := []Column{{Name: "id", Type: Int32, Number: true}}
	var rows [][]store.Value
	for i := range 1000 {
		rows = append(rows, []store.Value{store.IntValue(int64(i + 1000))})
	}
	dir := write(t, "f.txt", columns, Options{Format: Text, Fields: usual(), MaxSize: 1000}, rows...)
	all := ""
	for n := range 5 {
		text := read(t, dir, PartName("f.txt", n))
		if len(text) != 1000 {
			t.Error(n, len(text))
		}
		all += text
	}
	if !strings.HasPrefix(all, "1000\n1001\n") || !strings.HasSuffix(all, "\n1999\n") {
		t.Error("rows are missing")
	}
	if files, _ := os.ReadDir(dir); len(files) != 5 {
		t.Error(files)
	}
}

// Nothing remains of an export that fails.
func TestAbort(t *testing.T) {
	dir := t.TempDir()
	columns := []Column{{Name: "s"}}
	os.WriteFile(filepath.Join(dir, "f.part_00002"), []byte("other"), 0o644)
	for _, format := range []Format{Text, Parquet} {
		w, err := NewWriter(Directory{dir}, "f", columns, Options{Format: format, Fields: usual(), MaxSize: 10})
		for i := 0; err == nil && i < 10; i++ {
			err = w.Write([]store.Value{store.StringValue(strings.Repeat("x", 1<<20) + fmt.Sprint(i))})
		}
		if !errors.Is(err, ErrExists) {
			t.Error(err)
		}
		w.Abort()
		if files, _ := os.ReadDir(dir); len(files) != 1 {
			t.Error(files)
		}
	}
	if _, err := NewWriter(Directory{dir}, "../f", columns, Options{Format: Text, Fields: usual()}); err == nil {
		t.Error("a file outside of the directory")
	}
}

func TestDays(t *testing.T) {
	for at := time.Date(0, 1, 1, 0, 0, 0, 0, time.UTC); at.Year() < 10000; at = at.AddDate(0, 0, 17) {
		if got := days1970(at.Year(), int(at.Month()), at.Day()); got != at.Unix()/86400 {
			t.Fatal(at, got)
		}
	}
}

// types are a column and values of each type, for which there are texts that DuckDB
// understands.
var types = []struct {
	Column
	values []store.Value
	sql    []string
}{
	{Column{Type: Int8}, []store.Value{store.IntValue(-128), store.IntValue(127)}, []string{"-128", "127"}},
	{Column{Type: Int8, Unsigned: true}, []store.Value{store.IntValue(255), store.IntValue(0)}, []string{"255", "0"}},
	{Column{Type: Int16}, []store.Value{store.IntValue(-32768), store.IntValue(1)}, []string{"-32768", "1"}},
	{Column{Type: Int32}, []store.Value{store.IntValue(-1 << 31), store.IntValue(1<<31 - 1)}, []string{"-2147483648", "2147483647"}},
	{Column{Type: Int32, Unsigned: true}, []store.Value{store.IntValue(1<<32 - 1), store.IntValue(7)}, []string{"4294967295", "7"}},
	{Column{Type: Int64}, []store.Value{store.IntValue(-1 << 63), store.IntValue(1<<63 - 1)}, []string{"-9223372036854775808", "9223372036854775807"}},
	{Column{Type: Int64, Unsigned: true}, []store.Value{store.UintValue(1<<64 - 1), store.UintValue(3)}, []string{"18446744073709551615", "3"}},
	{Column{Type: Float}, []store.Value{store.FloatValue(1.5), store.FloatValue(-0.25)}, []string{"1.5", "-0.25"}},
	{Column{Type: Double}, []store.Value{store.FloatValue(1e300), store.FloatValue(-1e-300)}, []string{"1e300::DOUBLE", "-1e-300::DOUBLE"}},
	{Column{Type: Date}, dates("2024-02-29", "0000-01-01"), []string{"DATE '2024-02-29'", "DATE '0001-01-01' - 366"}},
	{Column{Type: Datetime}, dates("2024-02-29 12:34:56.123456", "1969-12-31 23:59:59.5"), []string{"TIMESTAMP '2024-02-29 12:34:56.123456'", "TIMESTAMP '1969-12-31 23:59:59.5'"}},
	{Column{Type: Timestamp}, dates("2024-02-29 12:34:56", "1970-01-01 00:00:01"), []string{"TIMESTAMPTZ '2024-02-29 12:34:56+00'", "TIMESTAMPTZ '1970-01-01 00:00:01+00'"}},
	{Column{Type: Time}, []store.Value{store.TimeValue(day-1, 6), store.TimeValue(0, 6)}, []string{"TIME '23:59:59.999999'", "TIME '00:00:00'"}},
	{Column{Type: String}, []store.Value{store.StringValue("ü€'"), store.StringValue("")}, []string{"'ü€'''", "''"}},
	{Column{Type: Binary}, []store.Value{store.BytesValue("\x00\xffA"), store.BytesValue("")}, []string{`'\x00\xFFA'::BLOB`, "''::BLOB"}},
}

func dates(texts ...string) (vals []store.Value) {
	for _, s := range texts {
		v, _, _ := store.ParseLooseDatetime(s, 6, false)
		vals = append(vals, v)
	}
	return vals
}

func allTypes() (columns []Column, rows [][]store.Value) {
	rows = make([][]store.Value, 3) // the last of NULLs
	for i, c := range types {
		c.Name = fmt.Sprintf("c%d", i)
		columns = append(columns, c.Column)
		for j := range rows {
			v := store.Value{}
			if j < len(c.values) {
				v = c.values[j]
			}
			rows[j] = append(rows[j], v)
		}
	}
	return columns, rows
}

// The bytes of a file without compression only change with the writer. Those here were
// found to be right by DuckDB, see the next test.
func TestParquetBytes(t *testing.T) {
	columns, rows := allTypes()
	text := read(t, write(t, "f", columns, Options{Format: Parquet, Compression: None}, rows...), "f")
	if !strings.HasPrefix(text, "PAR1") || !strings.HasSuffix(text, "PAR1") {
		t.Error("no Parquet file")
	}
	if got := fmt.Sprintf("%x", sha256.Sum256([]byte(text)))[:16]; got != parquetSum {
		t.Errorf("the file is another: %s", got)
	}
}

const parquetSum = "4444077e901dd0ed"

// DuckDB reads what was written, if its library is there: DUCKDB_LIBRARY names it.
func TestDuckDB(t *testing.T) {
	library := os.Getenv("DUCKDB_LIBRARY")
	if _, err := loadDuckDB(library); err != nil {
		t.Skip(err)
	}
	columns, rows := allTypes()
	many := []Column{{Name: "id", Type: Int32}, {Name: "d", Type: Decimal, Precision: 12, Scale: 2}, {Name: "s"}, {Name: "few"}, {Name: "sometimes", Type: Int64}}
	var lots [][]store.Value
	for i := range 300_000 {
		v := store.Value{}
		if i%5 == 0 {
			v = store.IntValue(int64(i) << 20)
		}
		lots = append(lots, []store.Value{store.IntValue(int64(i)), store.Value{K: store.Decimal, N: uint64(int64(i) - 1000), Scale: 2}, store.StringValue(fmt.Sprintf("%0*d", i%40, i)), store.StringValue([]string{"a", "bc", ""}[i%3]), v})
	}
	files := func(columns []Column, rows [][]store.Value) (list []string) {
		for _, c := range []Compression{None, Gzip, Zstd, Snappy} {
			list = append(list, "'"+write(t, "f.parquet", columns, Options{Format: Parquet, Compression: c, Memory: 2 << 20}, rows...)+"/f.parquet'")
		}
		return append(list, "'"+write(t, "f.duckdb", columns, Options{Format: DuckDB, Table: "a \"b", Library: library}, rows...)+"/f.duckdb'")
	}
	w, err := newDuckDB(&bytes.Buffer{}, many[:1], Options{Table: "t", Library: library}, new(int64))
	if err != nil {
		t.Fatal(err)
	}
	defer w.stop()
	check := func(from, condition string) {
		t.Helper()
		q := "SELECT CASE WHEN " + condition + " THEN 0 ELSE error('not so') END FROM " + from
		if i := strings.Index(from, ".duckdb"); i >= 0 {
			if err := w.query("ATTACH " + from + " AS other (READ_ONLY)"); err != nil {
				t.Fatal(err)
			}
			defer w.query("DETACH other")
			q = strings.Replace(q, from, `other."a ""b"`, 1)
		}
		if err := w.query(q); err != nil {
			t.Errorf("%s: %s: %v", from, condition, err)
		}
	}
	for _, f := range files(columns, rows) {
		order := "rowid"
		if strings.Contains(f, "parquet") {
			f, order = "read_parquet("+f+", file_row_number = true)", "file_row_number"
		}
		check(f, "count(*) = 3")
		for i, c := range types {
			check(f, fmt.Sprintf("list(c%d ORDER BY %s) = [%s, NULL]", i, order, strings.Join(c.sql, ", ")))
		}
	}
	for _, f := range files(many, lots) {
		check(f, "count(*) = 300000 AND sum(id) = 44999850000 AND count(sometimes) = 60000 AND sum(d) = 446998500 AND max(length(s)) = 39 AND count(DISTINCT few) = 3 AND bool_and(s = lpad(id::VARCHAR, greatest(length(id::VARCHAR), id % 40)::INTEGER, '0')) AND bool_and(sometimes IS NULL OR sometimes = id::BIGINT * 1048576) AND bool_and(few = ['a', 'bc', ''][id % 3 + 1])")
	}
}
