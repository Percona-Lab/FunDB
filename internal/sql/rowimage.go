package sql

import (
	"fmt"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"
	"github.com/pingcap/tidb/pkg/parser/charset"
	"golang.org/x/text/encoding"
	"golang.org/x/text/encoding/charmap"
	"golang.org/x/text/encoding/japanese"
	"golang.org/x/text/encoding/korean"
	"golang.org/x/text/encoding/simplifiedchinese"
	"golang.org/x/text/encoding/traditionalchinese"
	"golang.org/x/text/encoding/unicode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// rowImage turns the rows of a source's table into those of FunDB's.
type rowImage struct {
	table   *store.Table
	program *program
	kids    []store.Child
	// cascades tells that a foreign key of the table deletes rows.
	cascades bool
	hasKey   bool  // a primary key that the source knows, too
	columns  []int // the column for each of the source's, or -1
	texts    []*encoding.Decoder
	lacks    []bool // columns that the source does not send
	raw      []bool // columns with the bytes of a UUID or an address
	// times tells that the source sends when the versions of rows began and ended. It then
	// sends all that it writes to the history, too.
	times bool
}

// encodings are the character sets that differ from UTF-8.
var encodings = map[string]encoding.Encoding{
	"latin1": charmap.Windows1252, "latin2": charmap.ISO8859_2, "latin5": charmap.ISO8859_9, "latin7": charmap.ISO8859_13, "greek": charmap.ISO8859_7,
	"hebrew": charmap.ISO8859_8, "cp1250": charmap.Windows1250, "cp1251": charmap.Windows1251, "cp1256": charmap.Windows1256, "cp1257": charmap.Windows1257,
	"koi8r": charmap.KOI8R, "koi8u": charmap.KOI8U, "cp850": charmap.CodePage850, "cp852": charmap.CodePage852, "cp866": charmap.CodePage866, "macroman": charmap.Macintosh,
	"tis620": charmap.Windows874, "gbk": simplifiedchinese.GBK, "gb2312": simplifiedchinese.GBK, "gb18030": simplifiedchinese.GB18030, "big5": traditionalchinese.Big5,
	"sjis": japanese.ShiftJIS, "cp932": japanese.ShiftJIS, "ujis": japanese.EUCJP, "eucjpms": japanese.EUCJP, "euckr": korean.EUCKR,
	"ucs2": unicode.UTF16(unicode.BigEndian, unicode.IgnoreBOM), "utf16": unicode.UTF16(unicode.BigEndian, unicode.IgnoreBOM),
	"utf16le": unicode.UTF16(unicode.LittleEndian, unicode.IgnoreBOM),
}

// decoderFor returns what converts text with a collation of MySQL to UTF-8, or
// nil if there is nothing to do.
func decoderFor(id uint64) (*encoding.Decoder, error) {
	name := ""
	if c, err := charset.GetCollationByID(int(id)); err == nil {
		name = c.CharsetName
	}
	switch {
	case name == "binary", name == "ascii", strings.HasPrefix(name, "utf8"), id >= 192 && id <= 255 && name == "":
		return nil, nil
	}
	e := encodings[name]
	if e == nil {
		return nil, fmt.Errorf("the source has text in a character set that FunDB does not know (collation %d, %s)", id, name)
	}
	return e.NewDecoder(), nil
}

func (a *applier) image(c *store.Catalog, t *replication.TableMapEvent) (*rowImage, error) {
	schema, name := string(t.Schema), string(t.Table)
	table := c.Table(schema, name)
	if table == nil || table.View != nil || table.Sequence != nil {
		return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
	}
	m := &rowImage{table: table, kids: c.Children(schema, name), lacks: make([]bool, len(table.Columns)), columns: make([]int, t.ColumnCount), texts: make([]*encoding.Decoder, t.ColumnCount), raw: make([]bool, t.ColumnCount)}
	var err error
	if m.program, err = a.session.programFor(table); err != nil {
		return nil, err
	}
	for _, k := range table.ForeignKeys {
		m.cascades = m.cascades || k.OnDelete == "CASCADE"
	}
	for i := range m.lacks {
		m.lacks[i] = true
	}
	names := t.ColumnNameString() // with binlog_row_metadata=FULL
	var order []int               // of the columns of the source. Those that nobody has named are always the last.
	for _, implicit := range []bool{false, true} {
		for i, c := range table.Columns {
			if !c.Hidden && c.Implicit == implicit {
				order = append(order, i)
			}
		}
	}
	for i := range m.columns {
		m.columns[i] = -1
		if len(names) == len(m.columns) {
			m.columns[i] = table.Column(names[i])
		} else if i < len(order) {
			m.columns[i] = order[i]
		}
		at := m.columns[i]
		if at < 0 {
			return nil, mysql.NewError(1677, fmt.Sprintf("Column %d of table '%s.%s' cannot be converted: the table has no such column here", i, schema, name))
		}
		m.lacks[at] = table.Columns[at].Generated != ""
		if _, size, _ := table.Columns[at].Type.AddressKind(); size > 0 && t.ColumnType[i] == mysql.MYSQL_TYPE_STRING {
			// A BINARY(16), which MariaDB's own columns are in the log, too
			m.raw[i] = t.ColumnMeta[i] == uint16(mysql.MYSQL_TYPE_STRING)<<8|uint16(size)
		}
	}
	if start, end := table.RowTimes(); table.Past() != nil {
		m.times = !m.lacks[start] && !m.lacks[end]
	}
	known := t.CollationMap()
	for i, id := range known {
		if m.texts[i], err = decoderFor(id); err != nil {
			return nil, err
		}
	}
	if len(known) == 0 && a.flavor == mysql.MariaDBFlavor && slices.ContainsFunc(m.columns, func(at int) bool { return table.Columns[at].Type.IsText() && !table.Columns[at].Binary }) {
		sets, err := a.charsetsOf(schema, name)
		if err != nil {
			return nil, err
		}
		for i := range m.texts {
			if len(sets) == len(m.texts) && encodings[sets[i]] != nil {
				m.texts[i] = encodings[sets[i]].NewDecoder()
			}
		}
	}
	m.hasKey = !slices.ContainsFunc(table.PrimaryKey, func(c int) bool { return m.lacks[c] })
	return m, nil
}

// charsetsOf asks the source for the character sets of a table's columns, "" for those that
// have none. MariaDB logs them only with binlog_row_metadata=MINIMAL or FULL.
func (a *applier) charsetsOf(schema, name string) ([]string, error) {
	at := [2]string{schema, name}
	if sets, known := a.charsets[at]; known {
		return sets, nil
	}
	c, _, _, err := a.connect()
	if err != nil {
		return nil, err
	}
	defer c.Close()
	r, err := c.Execute("SELECT COALESCE(CHARACTER_SET_NAME, '') FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = " + quoteText(schema) + " AND TABLE_NAME = " + quoteText(name) + " ORDER BY ORDINAL_POSITION")
	if err != nil {
		return nil, err
	}
	sets := make([]string, r.RowNumber())
	for i := range sets {
		sets[i], _ = r.GetString(i, 0)
	}
	a.charsets[at] = sets
	return sets, nil
}

// missing tells which columns have no value if the source left some out.
func (m *rowImage) missing(without []int) []bool {
	if len(without) == 0 {
		return m.lacks
	}
	out := slices.Clone(m.lacks)
	for _, i := range without {
		out[m.columns[i]] = true
	}
	return out
}

func (m *rowImage) row(vals []any, without []int) (store.Row, error) {
	row := make(store.Row, len(m.table.Columns))
	for i, v := range vals {
		at := m.columns[i]
		if v == nil || m.lacks[at] {
			continue
		}
		var err error
		c := m.table.Columns[at]
		s, isText := v.(string)
		if b, isBytes := v.([]byte); isBytes {
			s, isText = string(b), true
		}
		if isText && m.raw[i] {
			kind, size, _ := c.Type.AddressKind()
			var ok bool // the source leaves out zeros at the end
			if row[at], ok = store.AddressFromBytes(kind, s+strings.Repeat("\x00", max(size-len(s), 0))); !ok {
				return nil, incorrect(string(c.Type), c, store.BytesValue(s), 1)
			}
			continue
		}
		if row[at], err = m.value(c, m.texts[i], v); err != nil {
			return nil, err
		}
	}
	return row, nil
}

// value converts what the binary log has for a column.
func (m *rowImage) value(c *store.Column, text *encoding.Decoder, v any) (store.Value, error) {
	var in store.Value
	switch x := v.(type) {
	case int8:
		in = signed(c, int64(x), 8)
	case int16:
		in = signed(c, int64(x), 16)
	case int32:
		if c.Type == store.MediumInt {
			in = signed(c, int64(x), 24)
		} else {
			in = signed(c, int64(x), 32)
		}
	case int64:
		if c.Type.IsList() {
			return c.Member(uint64(x)), nil
		}
		in = signed(c, x, 64)
	case int:
		in = store.IntValue(int64(x)) // YEAR
	case uint8:
		in = store.UintValue(uint64(x))
	case uint16:
		in = store.UintValue(uint64(x))
	case uint32:
		in = store.UintValue(uint64(x))
	case uint64:
		in = store.UintValue(x)
	case float32:
		if c.Type == store.FloatType {
			return c.FloatValue(float64(x)), nil
		}
		in = store.FloatValue(float64(x))
	case float64:
		if c.Type == store.DoubleType {
			return c.FloatValue(x), nil
		}
		in = store.FloatValue(x)
	case []byte:
		if c.Type == store.VectorType || c.Type == store.GeometryType {
			return store.BytesValue(string(x)), nil
		}
		in = store.StringValue(string(x))
	case string:
		in = store.StringValue(x)
	default:
		return in, fmt.Errorf("the source sends a value of a type that FunDB does not know for column '%s' of table '%s.%s'", c.Name, m.table.Schema, m.table.Name)
	}
	switch {
	case c.Type.IsTime() && in.K == store.String:
		d, _, valid := store.ParseLooseDatetime(in.S, c.Scale, true)
		if !valid {
			return in, incorrect("datetime", c, in, 1)
		}
		if c.Type == store.DateType {
			d = d.ToDate()
		}
		return d, nil
	case c.Type.IsText() && text != nil && in.K == store.String:
		s, err := text.String(in.S)
		if err != nil {
			return in, err
		}
		in.S = s
	}
	return assign(c, in, 1)
}

// signed is a number of so many bits, which the binary log does not tell apart
// from unsigned ones if the source is old.
func signed(c *store.Column, n int64, bits int) store.Value {
	if c.Unsigned || c.Type == store.BitType {
		return store.UintValue(uint64(n) << (64 - bits) >> (64 - bits))
	}
	return store.IntValue(n)
}

// key returns the primary key of a row, or nil if the source does not send it.
func (m *rowImage) key(row store.Row, without []int) []store.Value {
	if !m.hasKey {
		return nil
	}
	lacks := m.missing(without)
	key := make([]store.Value, len(m.table.PrimaryKey))
	for i, c := range m.table.PrimaryKey {
		if lacks[c] {
			return nil
		}
		key[i] = row[c]
	}
	return key
}

// past tells whether a row that the source has sent is a version that has ended.
func (m *rowImage) past(row store.Row) bool {
	if !m.times || row == nil {
		return false
	}
	_, end := m.table.RowTimes()
	return !row[end].IsNull() && row[end] != store.EndOfTime
}

func (m *rowImage) at(row store.Row) string { return string(m.table.RowKey(row)) }

// complete fills in what the source does not send of a new row.
func (m *rowImage) complete(x *execution, row store.Row, lacks []bool) (store.Row, error) {
	for i, c := range m.table.Columns {
		if !lacks[i] || c.Generated != "" || c.Hidden || c.RowTime != "" {
			continue
		}
		switch e := m.program.defaults[i]; {
		case e != nil:
			v, err := e.eval(&env{execution: x, rows: []store.Row{row}})
			if err != nil {
				return nil, err
			}
			if row[i], err = assign(c, e.coerce(v), 1); err != nil {
				return nil, err
			}
		case c.DefaultNow:
			row[i] = x.current(c)
		case c.Default != nil:
			row[i] = *c.Default
		case c.NotNull:
			row[i] = implicitDefault(c)
		}
	}
	return row, m.program.finish(x, row, 1, false)
}

// find looks for a row of table, which is that of the image or that of its past rows,
// without a primary key.
func (m *rowImage) find(t *store.Txn, table *store.Table, want store.Row, lacks []bool) (store.Row, error) {
	// The index with the most columns that have a value makes it quickest.
	var best *store.Index
	var prefix []store.Value
	for _, ix := range table.Indexes {
		var vals []store.Value
		for i, c := range ix.Columns {
			if lacks[c] || want[c].IsNull() || ix.Prefix(i) > 0 {
				break
			}
			vals = append(vals, want[c])
		}
		if ix.State == store.IndexPublic && len(vals) > len(prefix) {
			best, prefix = ix, vals
		}
	}
	all := table.ScanRange(best, prefix, nil, nil)
	if !table.Divided() {
		return findIn(t.Scan(table, best, all, store.ScanOptions{Locking: true}), want, lacks)
	}
	only := -1 // the part that it is in, if all columns that decide about that were sent
	if !slices.ContainsFunc(deciding(table), func(c int) bool { return lacks[c] }) {
		i, err := table.Locate(want)
		if err != nil {
			return nil, err
		}
		only = i
	}
	for i := range table.Leaves() {
		if only >= 0 && i != only {
			continue
		}
		row, err := findIn(t.Scan(table, best, table.Rebase(best, all, i), store.ScanOptions{Locking: true}), want, lacks)
		if row != nil || err != nil {
			return row, err
		}
	}
	return nil, nil
}

func findIn(rows *store.Rows, want store.Row, lacks []bool) (store.Row, error) {
	for {
		row, err := rows.Next()
		if row == nil || err != nil {
			return nil, err
		}
		same := true
		for i := range row {
			if same = lacks[i] || row[i] == want[i]; !same {
				break
			}
		}
		if same {
			return slices.Clone(row), nil
		}
	}
}
