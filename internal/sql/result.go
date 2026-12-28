package sql

import (
	"encoding/binary"
	"strconv"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	multipleKeyFlag  = 8 // first column of a non-unique index
	collationBinary  = 63
	collationUTF8MB4 = 255 // utf8mb4_0900_ai_ci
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
	store.Char:      {mysql.MYSQL_TYPE_STRING, 0},
	store.Varchar:   {mysql.MYSQL_TYPE_VAR_STRING, 0},
}

func seal(f *mysql.Field) *mysql.Field {
	f.Data = f.Dump() // encode once; result sets share the field
	return f
}

// columnField describes a table column in a result set.
func columnField(t *store.Table, pos int, alias string) *mysql.Field {
	c := t.Columns[pos]
	w := wireTypes[c.Type]
	f := &mysql.Field{
		Schema: []byte(t.Schema), Table: []byte(t.Name), OrgTable: []byte(t.Name),
		Name: []byte(alias), OrgName: []byte(c.Name),
		Charset: collationBinary, ColumnLength: w.length, Type: w.typ,
	}
	if c.Type.IsInteger() {
		f.Flag |= mysql.BINARY_FLAG
	} else {
		f.Charset, f.ColumnLength = collationUTF8MB4, uint32(c.Length)*4
	}
	if c.NotNull {
		f.Flag |= mysql.NOT_NULL_FLAG
	}
	if c.Unsigned {
		f.Flag |= mysql.UNSIGNED_FLAG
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

// valueField describes a computed column holding values like v.
func valueField(name string, v store.Value) *mysql.Field {
	f := &mysql.Field{Name: []byte(name)}
	switch v.K {
	case store.Int, store.Uint:
		f.Type, f.ColumnLength, f.Charset = mysql.MYSQL_TYPE_LONGLONG, 21, collationBinary
		f.Flag = mysql.BINARY_FLAG | mysql.NOT_NULL_FLAG
		if v.K == store.Uint {
			f.Flag |= mysql.UNSIGNED_FLAG
		}
	case store.String:
		f.Type, f.ColumnLength, f.Charset = mysql.MYSQL_TYPE_VAR_STRING, uint32(max(len(v.S), 64)*4), collationUTF8MB4
	default:
		f.Type, f.Charset, f.Flag = mysql.MYSQL_TYPE_NULL, collationBinary, mysql.BINARY_FLAG
	}
	return seal(f)
}

// resultBuilder encodes rows for the text or the binary protocol.
type resultBuilder struct {
	fields []*mysql.Field
	binary bool
	rows   []mysql.RowData
}

func (b *resultBuilder) add(get func(i int) store.Value) {
	size := 1 + (len(b.fields)+9)/8
	for i := range b.fields {
		size += 9 + max(len(get(i).S), 11)
	}
	row := make([]byte, 0, size)
	if !b.binary {
		var num [20]byte
		for i := range b.fields {
			v := get(i)
			switch v.K {
			case store.Null:
				row = append(row, 0xfb)
			case store.String:
				row = appendLenEnc(row, uint64(len(v.S)))
				row = append(row, v.S...)
			case store.Int:
				n := strconv.AppendInt(num[:0], v.Int(), 10)
				row = append(append(row, byte(len(n))), n...)
			case store.Uint:
				n := strconv.AppendUint(num[:0], v.N, 10)
				row = append(append(row, byte(len(n))), n...)
			}
		}
		b.rows = append(b.rows, row)
		return
	}
	bitmap := (len(b.fields) + 9) / 8
	row = row[:1+bitmap] // header 0x00 and an all-clear NULL bitmap
	for i, f := range b.fields {
		v := get(i)
		if v.IsNull() {
			row[1+(i+2)/8] |= 1 << ((i + 2) % 8)
			continue
		}
		switch f.Type {
		case mysql.MYSQL_TYPE_TINY:
			row = append(row, byte(v.N))
		case mysql.MYSQL_TYPE_SHORT:
			row = binary.LittleEndian.AppendUint16(row, uint16(v.N))
		case mysql.MYSQL_TYPE_INT24, mysql.MYSQL_TYPE_LONG:
			row = binary.LittleEndian.AppendUint32(row, uint32(v.N))
		case mysql.MYSQL_TYPE_LONGLONG:
			row = binary.LittleEndian.AppendUint64(row, v.N)
		default:
			row = appendLenEnc(row, uint64(len(v.S)))
			row = append(row, v.S...)
		}
	}
	b.rows = append(b.rows, row)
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

// table builds a result of strings, as SHOW statements return.
func stringResult(binary bool, names []string, rows ...[]string) *mysql.Result {
	b := &resultBuilder{binary: binary}
	for i, n := range names {
		longest := ""
		for _, r := range rows {
			if len(r[i]) > len(longest) {
				longest = r[i]
			}
		}
		b.fields = append(b.fields, valueField(n, store.StringValue(longest)))
	}
	for _, r := range rows {
		b.add(func(i int) store.Value { return store.StringValue(r[i]) })
	}
	return b.result()
}

func ok(affected, insertID uint64) *mysql.Result {
	r := mysql.NewResultReserveResultset(0)
	r.AffectedRows, r.InsertId = affected, insertID
	return r
}
