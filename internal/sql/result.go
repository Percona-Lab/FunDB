package sql

import (
	"encoding/binary"
	"fmt"
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	multipleKeyFlag = 8 // first column of a non-unique index
	collationBinary = 63
)

var wireTypes = map[store.ColumnType]struct {
	typ    uint8
	length uint32
}{
	store.TinyInt:   {mysql.MYSQL_TYPE_TINY, 4},
	store.SmallInt:  {mysql.MYSQL_TYPE_SHORT, 6},
	store.MediumInt: {mysql.MYSQL_TYPE_INT24, 9},
	store.IntType:   {mysql.MYSQL_TYPE_LONG, 11},
	store.BigInt:    {mysql.MYSQL_TYPE_LONGLONG, 20},

	store.DecimalType:   {mysql.MYSQL_TYPE_NEWDECIMAL, 0},
	store.DatetimeType:  {mysql.MYSQL_TYPE_DATETIME, 19},
	store.TimestampType: {mysql.MYSQL_TYPE_TIMESTAMP, 19},
	store.DateType:      {mysql.MYSQL_TYPE_DATE, 10},
	store.FloatType:     {mysql.MYSQL_TYPE_FLOAT, 12},
	store.DoubleType:    {mysql.MYSQL_TYPE_DOUBLE, 22},

	store.TimeType: {mysql.MYSQL_TYPE_TIME, 10},
	store.YearType: {mysql.MYSQL_TYPE_YEAR, 4},
	store.BitType:  {mysql.MYSQL_TYPE_BIT, 0},
	store.EnumType: {mysql.MYSQL_TYPE_STRING, 0},
	store.SetType:  {mysql.MYSQL_TYPE_STRING, 0},
	store.JSONType: {mysql.MYSQL_TYPE_JSON, math.MaxUint32},

	store.VectorType:   {mysql.MYSQL_TYPE_VAR_STRING, 0},
	store.GeometryType: {mysql.MYSQL_TYPE_GEOMETRY, longBytes},
	store.UUIDType:     {mysql.MYSQL_TYPE_STRING, 4 * 36},
	store.Inet6Type:    {mysql.MYSQL_TYPE_STRING, 4 * 39},
	store.Inet4Type:    {mysql.MYSQL_TYPE_STRING, 4 * 15},

	store.Char:    {mysql.MYSQL_TYPE_STRING, 0},
	store.Varchar: {mysql.MYSQL_TYPE_VAR_STRING, 0},
	store.Text:    {mysql.MYSQL_TYPE_BLOB, 0},
}

func seal(f *mysql.Field) *mysql.Field {
	f.Data = f.Dump() // encode once; result sets share the field
	return f
}

// columnField describes a table column in a result set; vt is its type there.
func columnField(t *store.Table, pos int, alias string, vt typ) *mysql.Field {
	c := t.Columns[pos]
	w := wireTypes[c.Type]
	f := &mysql.Field{
		Schema: []byte(t.Schema), Table: []byte(t.Name), OrgTable: []byte(t.Name),
		Name: []byte(alias), OrgName: []byte(c.Name),
		Charset: collationBinary, ColumnLength: w.length, Type: w.typ, Flag: mysql.BINARY_FLAG,
	}
	switch {
	case c.Binary:
		f.ColumnLength = uint32(min(c.Length, math.MaxUint32))
		if c.Type == store.Text {
			f.Flag |= mysql.BLOB_FLAG
		}
	case c.Type == store.GeometryType:
		f.Flag |= mysql.BLOB_FLAG
	case c.Type == store.VectorType:
		f.ColumnLength = uint32(4 * c.Length)
	case c.Type.IsAddress():
		f.Charset, f.Flag = uint16(store.IgnoreCase.ID()), mysql.UNSIGNED_FLAG
	case c.Type == store.BitType:
		f.ColumnLength = uint32(c.Length)
	case c.Type.IsList():
		f.Charset, f.ColumnLength, f.Flag = uint16(c.Collation.ID()), uint32(vt.length)*4, mysql.ENUM_FLAG
		if c.Type == store.SetType {
			f.Flag = mysql.SET_FLAG
		}
	case c.Type == store.Text:
		f.Charset, f.ColumnLength, f.Flag = uint16(c.Collation.ID()), uint32(min(c.Length*4, math.MaxUint32)), mysql.BLOB_FLAG
	case c.Type.IsText():
		f.Charset, f.ColumnLength, f.Flag = uint16(c.Collation.ID()), uint32(c.Length)*4, 0
	case c.Type == store.DecimalType:
		f.ColumnLength, f.Decimal = decimalWidth(c.Length, c.Scale), uint8(c.Scale)
	case c.Type.IsFloat():
		if f.Decimal = 31; c.Length > 0 {
			f.ColumnLength, f.Decimal = uint32(c.Length), uint8(c.Scale)
		}
	case (c.Type.IsTime() || c.Type == store.TimeType) && c.Scale > 0:
		f.ColumnLength, f.Decimal = w.length+1+uint32(c.Scale), uint8(c.Scale)
	}
	if vt.notNull {
		f.Flag |= mysql.NOT_NULL_FLAG
	}
	if c.Unsigned {
		f.Flag |= mysql.UNSIGNED_FLAG
	}
	if c.ZeroFill {
		f.Flag |= mysql.ZEROFILL_FLAG
		f.ColumnLength = uint32(c.Display)
	} else if c.Display > 0 {
		f.ColumnLength = uint32(c.Display)
	}
	if c.AutoInc {
		f.Flag |= mysql.AUTO_INCREMENT_FLAG
	}
	if t.InPrimaryKey(pos) {
		f.Flag |= mysql.PRI_KEY_FLAG
	}
	for _, ix := range t.Indexes {
		if ix.Columns[0] != pos {
			continue
		}
		if ix.Unique && len(ix.Columns) == 1 {
			f.Flag |= mysql.UNIQUE_KEY_FLAG
		} else {
			f.Flag |= multipleKeyFlag
		}
	}
	return seal(f)
}

// decimalWidth counts the digits, a sign and a decimal point.
func decimalWidth(digits, scale int) uint32 {
	if scale > 0 {
		digits++
	}
	return uint32(digits) + 1
}

// typeField describes a computed column.
func typeField(name string, t typ) *mysql.Field {
	f := &mysql.Field{Name: []byte(name), Charset: collationBinary, Flag: mysql.BINARY_FLAG}
	switch t.kind {
	case store.Int, store.Uint:
		f.Type, f.ColumnLength = mysql.MYSQL_TYPE_LONGLONG, 21
		if t.width != "" {
			f.Type, f.ColumnLength = wireTypes[t.width].typ, wireTypes[t.width].length
		}
		if t.width == store.BitType {
			f.ColumnLength = uint32(t.length)
		}
		if t.kind == store.Uint {
			f.Flag |= mysql.UNSIGNED_FLAG
		}
		if t.fill > 0 {
			f.Flag |= mysql.ZEROFILL_FLAG
			f.ColumnLength = uint32(t.fill)
		}
	case store.Decimal:
		f.Type, f.ColumnLength, f.Decimal = mysql.MYSQL_TYPE_NEWDECIMAL, decimalWidth(max(t.length, t.scale+1), t.scale), uint8(t.scale)
	case store.Float:
		f.Type, f.ColumnLength, f.Decimal = mysql.MYSQL_TYPE_DOUBLE, 23, 31
		if t.scale > 0 {
			f.Decimal = uint8(t.scale)
		}
	case store.Datetime:
		f.Type, f.ColumnLength, f.Decimal = mysql.MYSQL_TYPE_DATETIME, 19, uint8(t.scale)
		if t.scale > 0 {
			f.ColumnLength += 1 + uint32(t.scale)
		}
	case store.Date:
		f.Type, f.ColumnLength = mysql.MYSQL_TYPE_DATE, 10
	case store.Time:
		f.Type, f.ColumnLength, f.Decimal = mysql.MYSQL_TYPE_TIME, 10, uint8(t.scale)
		if t.scale > 0 {
			f.ColumnLength += 1 + uint32(t.scale)
		}
	case store.JSON:
		f.Type, f.ColumnLength = mysql.MYSQL_TYPE_JSON, math.MaxUint32
	case store.String, store.Enum, store.Set:
		f.Type, f.ColumnLength, f.Charset, f.Flag = mysql.MYSQL_TYPE_VAR_STRING, uint32(min(max(t.length, 1)*4, math.MaxUint32)), uint16(t.coll.ID()), 0
	case store.UUID, store.Inet6, store.Inet4:
		w := wireTypes[t.kind.AddressType()]
		f.Type, f.ColumnLength, f.Charset, f.Flag = w.typ, w.length, uint16(store.IgnoreCase.ID()), mysql.UNSIGNED_FLAG
	case store.Bytes:
		f.Type, f.ColumnLength = mysql.MYSQL_TYPE_VAR_STRING, uint32(min(max(t.length, 1), math.MaxUint32))
		if t.isGeometry() {
			f.Type, f.ColumnLength, f.Flag = mysql.MYSQL_TYPE_GEOMETRY, math.MaxUint32, f.Flag|mysql.BLOB_FLAG
		}
	default:
		f.Type = mysql.MYSQL_TYPE_NULL
	}
	if t.notNull {
		f.Flag |= mysql.NOT_NULL_FLAG
	}
	return seal(f)
}

// resultBuilder encodes rows for the text or the binary protocol.
type resultBuilder struct {
	fields []*mysql.Field
	binary bool
	rows   []mysql.RowData
	// special tells for which fields the number is not simply written out.
	special []func(uint64) string
	scales  []int // of floating point numbers with a fixed number of decimals
	checked bool
	space   []byte // for the next rows
}

// check looks for fields with their own way to show numbers.
func (b *resultBuilder) check() {
	b.checked = true
	for i, f := range b.fields {
		var show func(uint64) string
		switch {
		case (f.Type == mysql.MYSQL_TYPE_DOUBLE || f.Type == mysql.MYSQL_TYPE_FLOAT) && f.Decimal > 0 && f.Decimal < 31 && !b.binary:
			if b.scales == nil {
				b.scales = make([]int, len(b.fields))
			}
			b.scales[i] = int(f.Decimal)
			continue
		case f.Type == mysql.MYSQL_TYPE_BIT:
			size := (int(f.ColumnLength) + 7) / 8
			show = func(n uint64) string {
				return string(binary.BigEndian.AppendUint64(nil, n)[8-min(max(size, 1), 8):])
			}
		case f.Type == mysql.MYSQL_TYPE_YEAR && f.Flag&mysql.ZEROFILL_FLAG == 0 && len(f.OrgTable) == 0: // YEAR()
			continue
		case f.Type == mysql.MYSQL_TYPE_YEAR:
			show = func(n uint64) string { return fmt.Sprintf("%04d", n) }
		case f.Flag&mysql.ZEROFILL_FLAG != 0 && !b.binary:
			show = func(n uint64) string { return fmt.Sprintf("%0*d", int(f.ColumnLength), n) }
		default:
			continue
		}
		if b.special == nil {
			b.special = make([]func(uint64) string, len(b.fields))
		}
		b.special[i] = show
	}
}

// shown returns vals with the texts of numbers that are not simply written out.
func (b *resultBuilder) shown(vals []store.Value) []store.Value {
	if !b.checked {
		b.check()
	}
	if b.scales != nil {
		vals = slices.Clone(vals)
		for i, scale := range b.scales {
			if scale > 0 && vals[i].K == store.Float && math.Abs(vals[i].Float()) < 1e15 {
				vals[i] = store.BytesValue(strconv.FormatFloat(vals[i].Float(), 'f', scale, 64))
			}
		}
	}
	if b.special != nil {
		vals = slices.Clone(vals)
		for i, show := range b.special {
			if show != nil && vals[i].IsInteger() && !(b.binary && b.fields[i].Type == mysql.MYSQL_TYPE_YEAR) {
				vals[i] = store.BytesValue(show(vals[i].N))
			} else if show != nil && vals[i].K == store.Decimal && b.fields[i].Flag&mysql.ZEROFILL_FLAG != 0 {
				s := vals[i].String()
				vals[i] = store.BytesValue(strings.Repeat("0", max(int(b.fields[i].ColumnLength)-len(s), 0)) + s)
			}
		}
	}
	return vals
}

func (b *resultBuilder) add(vals []store.Value) {
	vals = b.shown(vals)
	size := 1 + (len(vals)+9)/8
	for _, v := range vals {
		size += 9 + max(len(v.S), 19)
	}
	if cap(b.space)-len(b.space) < size {
		b.space = make([]byte, 0, max(size, min(2*cap(b.space), 1<<15)))
	}
	row := b.space[len(b.space) : len(b.space) : len(b.space)+size]
	defer func() { // the text of some values is longer than was reserved
		if last := b.rows[len(b.rows)-1]; len(last) <= size {
			b.space = b.space[:len(b.space)+len(last)]
		}
	}()
	if !b.binary {
		var num [20]byte
		for _, v := range vals {
			switch v.K {
			case store.Null:
				row = append(row, 0xfb)
			case store.Int:
				n := strconv.AppendInt(num[:0], v.Int(), 10)
				row = append(append(row, byte(len(n))), n...)
			case store.Uint:
				n := strconv.AppendUint(num[:0], v.N, 10)
				row = append(append(row, byte(len(n))), n...)
			default:
				s := v.String()
				row = append(appendLenEnc(row, uint64(len(s))), s...)
			}
		}
		b.rows = append(b.rows, row)
		return
	}
	bitmap := (len(vals) + 9) / 8
	row = row[:1+bitmap] // header 0x00 and an all-clear NULL bitmap
	for i, v := range vals {
		if v.IsNull() {
			row[1+(i+2)/8] |= 1 << ((i + 2) % 8)
			continue
		}
		switch b.fields[i].Type {
		case mysql.MYSQL_TYPE_TINY:
			row = append(row, byte(v.N))
		case mysql.MYSQL_TYPE_TIME:
			row = appendBinaryClock(row, v.Int())
		case mysql.MYSQL_TYPE_SHORT, mysql.MYSQL_TYPE_YEAR:
			row = binary.LittleEndian.AppendUint16(row, uint16(v.N))
		case mysql.MYSQL_TYPE_INT24, mysql.MYSQL_TYPE_LONG:
			row = binary.LittleEndian.AppendUint32(row, uint32(v.N))
		case mysql.MYSQL_TYPE_FLOAT:
			row = binary.LittleEndian.AppendUint32(row, math.Float32bits(float32(v.Float())))
		case mysql.MYSQL_TYPE_LONGLONG, mysql.MYSQL_TYPE_DOUBLE:
			row = binary.LittleEndian.AppendUint64(row, v.N)
		case mysql.MYSQL_TYPE_DATETIME, mysql.MYSQL_TYPE_TIMESTAMP, mysql.MYSQL_TYPE_DATE:
			row = appendBinaryTime(row, v.Fields())
		default:
			s := v.String()
			row = append(appendLenEnc(row, uint64(len(s))), s...)
		}
	}
	b.rows = append(b.rows, row)
}

// appendBinaryTime leaves out fields that are zero at the end, as MySQL does.
func appendBinaryTime(b []byte, f [7]int) []byte {
	size := 11
	switch {
	case f[6] > 0:
	case f[3] > 0 || f[4] > 0 || f[5] > 0:
		size = 7
	case f[0] > 0 || f[1] > 0 || f[2] > 0:
		size = 4
	default:
		return append(b, 0) // the zero date
	}
	b = binary.LittleEndian.AppendUint16(append(b, byte(size)), uint16(f[0]))
	b = append(b, byte(f[1]), byte(f[2]))
	if size > 4 {
		b = append(b, byte(f[3]), byte(f[4]), byte(f[5]))
	}
	if size > 7 {
		b = binary.LittleEndian.AppendUint32(b, uint32(f[6]))
	}
	return b
}

func appendBinaryClock(b []byte, us int64) []byte {
	if us == 0 {
		return append(b, 0)
	}
	size, neg := byte(8), byte(0)
	if us < 0 {
		us, neg = -us, 1
	}
	if us%1e6 != 0 {
		size = 12
	}
	b = binary.LittleEndian.AppendUint32(append(b, size, neg), uint32(us/86400e6))
	b = append(b, byte(us/3600e6%24), byte(us/60e6%60), byte(us/1e6%60))
	if size == 12 {
		b = binary.LittleEndian.AppendUint32(b, uint32(us%1e6))
	}
	return b
}

func (b *resultBuilder) result() *mysql.Result {
	return mysql.NewResult(&mysql.Resultset{Fields: b.fields, RowDatas: b.rows})
}

func appendLenEnc(b []byte, n uint64) []byte {
	switch {
	case n < 251:
		return append(b, byte(n))
	case n < 1<<16:
		return binary.LittleEndian.AppendUint16(append(b, 0xfc), uint16(n))
	case n < 1<<24:
		return append(b, 0xfd, byte(n), byte(n>>8), byte(n>>16))
	}
	return binary.LittleEndian.AppendUint64(append(b, 0xfe), n)
}

// stringResult builds a result of strings, as SHOW statements return.
func stringResult(binary bool, names []string, rows ...[]string) *mysql.Result {
	b := &resultBuilder{binary: binary}
	for i, n := range names {
		length := 64
		for _, r := range rows {
			length = max(length, len(r[i]))
		}
		b.fields = append(b.fields, typeField(n, typ{kind: store.String, length: length}))
	}
	for _, r := range rows {
		vals := make([]store.Value, len(r))
		for i, s := range r {
			vals[i] = store.StringValue(s)
		}
		b.add(vals)
	}
	return b.result()
}

func ok(affected, insertID uint64) *mysql.Result {
	r := mysql.NewResultReserveResultset(0)
	r.AffectedRows, r.InsertId = affected, insertID
	return r
}

// informed adds the message of a statement that has changed rows, for mysql_info() and the
// like. The number of its warnings is not known yet.
func informed(res *mysql.Result, format string, counts ...any) *mysql.Result {
	res.StatusMessage = fmt.Sprintf(format, counts...) + warningsMark
	return res
}

// rebuilt is informed for the definition of a table, which changes without a copy of the rows.
func rebuilt(res *mysql.Result) *mysql.Result {
	if res == nil || res.Resultset != nil && len(res.Fields) > 0 {
		return res
	}
	return informed(res, insertedRows, 0, 0)
}

const (
	insertedRows = "Records: %d  Duplicates: %d"
	matchedRows  = "Rows matched: %d  Changed: %d"
	loadedRows   = "Records: %d  Deleted: %d  Skipped: %d"
	warningsMark = "  Warnings: "
)

// countsFound reports whether the client wants to know how many rows an UPDATE has found,
// not how many it has changed.
func (s *Session) countsFound() bool {
	return s.conn != nil && s.conn.HasCapability(mysql.CLIENT_FOUND_ROWS)
}
