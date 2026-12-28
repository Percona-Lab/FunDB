package sql

import (
	"encoding/binary"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// fromArg converts a bound parameter of the binary protocol.
func fromArg(a any) (store.Value, error) {
	switch x := a.(type) {
	case nil:
		return store.Value{}, nil
	case int8:
		return store.IntValue(int64(x)), nil
	case int16:
		return store.IntValue(int64(x)), nil
	case int32:
		return store.IntValue(int64(x)), nil
	case int64:
		return store.IntValue(x), nil
	case uint8:
		return store.UintValue(uint64(x)), nil
	case uint16:
		return store.UintValue(uint64(x)), nil
	case uint32:
		return store.UintValue(uint64(x)), nil
	case uint64:
		return store.UintValue(x), nil
	case float32:
		return store.FloatValue(float64(x)), nil
	case float64:
		return store.FloatValue(x), nil
	case mysql.TypedBytes:
		switch x.Type {
		case mysql.MYSQL_TYPE_VARCHAR, mysql.MYSQL_TYPE_VAR_STRING, mysql.MYSQL_TYPE_STRING,
			mysql.MYSQL_TYPE_TINY_BLOB, mysql.MYSQL_TYPE_MEDIUM_BLOB, mysql.MYSQL_TYPE_LONG_BLOB, mysql.MYSQL_TYPE_BLOB:
			return store.StringValue(string(x.Bytes)), nil
		case mysql.MYSQL_TYPE_NEWDECIMAL:
			if d, ok := store.ParseDecimal(string(x.Bytes)); ok {
				return d, nil
			}
		case mysql.MYSQL_TYPE_DATETIME, mysql.MYSQL_TYPE_TIMESTAMP, mysql.MYSQL_TYPE_DATE:
			if len(x.Bytes) == 0 {
				return store.Value{K: store.Datetime}, nil
			}
			if t, ok := binaryTime(x.Bytes); ok {
				return store.DatetimeValue(t, 6), nil
			}
		}
		return store.Value{}, unsupported("this parameter type")
	case []byte:
		return store.StringValue(string(x)), nil
	case string:
		return store.StringValue(x), nil
	}
	return store.Value{}, unsupported("this parameter type")
}

func binaryTime(b []byte) (t time.Time, ok bool) {
	if len(b) != 4 && len(b) != 7 && len(b) != 11 {
		return t, false
	}
	b = append(slices.Clone(b), make([]byte, 11-len(b))...)
	t = time.Date(int(binary.LittleEndian.Uint16(b)), time.Month(b[2]), int(b[3]), int(b[4]), int(b[5]), int(b[6]),
		int(binary.LittleEndian.Uint32(b[7:]))*1000, time.UTC)
	return t, t.Month() == time.Month(b[2]) && t.Day() == int(b[3])
}

var intBits = map[store.ColumnType]uint{
	store.TinyInt: 8, store.SmallInt: 16, store.MediumInt: 24, store.IntType: 32, store.BigInt: 64,
}

// maxUnsigned returns the largest value an integer column can hold.
func maxInteger(c *store.Column) uint64 {
	bits := intBits[c.Type]
	if !c.Unsigned {
		bits--
	}
	return math.MaxUint64 >> (64 - bits)
}

// assign converts v for storage in column c with strict SQL mode rules. row is
// the 1-based row number for messages.
func assign(c *store.Column, v store.Value, row int) (store.Value, error) {
	if v.IsNull() {
		if c.NotNull {
			return v, mysql.NewDefaultError(mysql.ER_BAD_NULL_ERROR, c.Name)
		}
		return v, nil
	}
	switch {
	case c.Type.IsText():
		return assignString(c, v.String(), row)
	case c.Type == store.DecimalType:
		return assignDecimal(c, v, row)
	case c.Type.IsTime():
		return assignTime(c, v, row)
	case c.Type.IsFloat():
		return assignFloat(c, v, row)
	}
	if !v.IsInteger() {
		d, ok := exactNumber(v)
		if !ok {
			return v, incorrect("integer", c, v, row)
		}
		switch n := d.Rescale(0).Unscaled(); { // fractions are rounded
		case n.IsInt64():
			v = store.IntValue(n.Int64())
		case n.IsUint64():
			v = store.UintValue(n.Uint64())
		default:
			return v, outOfRange(c, row)
		}
	}
	limit := maxInteger(c)
	if v.K == store.Int && v.Int() < 0 {
		if c.Unsigned || v.Int() < -int64(limit)-1 {
			return v, outOfRange(c, row)
		}
		return v, nil
	}
	if v.N > limit {
		return v, outOfRange(c, row)
	}
	if c.Unsigned {
		return store.UintValue(v.N), nil
	}
	return store.IntValue(int64(v.N)), nil
}

func outOfRange(c *store.Column, row int) error {
	return mysql.NewDefaultError(mysql.ER_WARN_DATA_OUT_OF_RANGE, c.Name, row)
}

func incorrect(what string, c *store.Column, v store.Value, row int) error {
	code := uint16(mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD)
	if c.Type.IsTime() {
		code = mysql.ER_TRUNCATED_WRONG_VALUE
	}
	return mysql.NewError(code, "Incorrect "+what+" value: '"+printable(v.String())+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
}

// exactNumber converts numbers, and text that is entirely a number.
func exactNumber(v store.Value) (store.Value, bool) {
	if v.IsText() {
		if d, ok := store.ParseDecimal(v.S); ok {
			return d, true
		}
		f, err := strconv.ParseFloat(strings.TrimSpace(v.S), 64)
		if err != nil {
			return v, false
		}
		v = store.FloatValue(f)
	}
	return v.ToDecimal() // fails for Datetime
}

func assignFloat(c *store.Column, v store.Value, row int) (store.Value, error) {
	f := toNumber(v).Float()
	if v.IsText() {
		var err error
		if f, err = strconv.ParseFloat(strings.TrimSpace(v.S), 64); err != nil && !math.IsInf(f, 0) {
			return v, mysql.NewError(mysql.WARN_DATA_TRUNCATED, "Data truncated for column '"+c.Name+"' at row "+strconv.Itoa(row))
		}
	}
	d := c.FloatValue(f)
	if math.IsInf(d.Float(), 0) || c.Unsigned && f < 0 {
		return v, outOfRange(c, row)
	}
	return d, nil
}

func assignDecimal(c *store.Column, v store.Value, row int) (store.Value, error) {
	d, ok := exactNumber(v)
	if !ok {
		return v, incorrect("decimal", c, v, row)
	}
	if d = d.Rescale(c.Scale); d.Digits() > c.Length {
		return v, outOfRange(c, row)
	}
	return d, nil
}

func assignTime(c *store.Column, v store.Value, row int) (store.Value, error) {
	d, ok := v, v.IsTime()
	if !ok || int(v.Scale) > c.Scale {
		d, ok = store.ParseExactDatetime(v.String(), c.Scale) // of text or a number like 20261228
	}
	if ok && c.Type == store.DateType {
		return d.ToDate(), nil
	}
	if ok && c.Type == store.TimestampType && !d.IsZeroDate() {
		s := d.Time().Unix()
		ok = s > 0 && s <= math.MaxInt32
	}
	if !ok {
		what := "datetime"
		if c.Type == store.DateType {
			what = "date"
		}
		return v, incorrect(what, c, v, row)
	}
	d.K, d.Scale = store.Datetime, uint8(c.Scale)
	return d, nil
}

func assignString(c *store.Column, s string, row int) (store.Value, error) {
	if c.Binary {
		if c.Type == store.Char && len(s) < c.Length { // BINARY is padded with zero bytes
			s += strings.Repeat("\x00", c.Length-len(s))
		}
		if len(s) > c.Length {
			return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
		}
		return store.BytesValue(s), nil
	}
	if !utf8.ValidString(s) {
		return store.Value{}, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD,
			"Incorrect string value: '"+printable(s)+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
	}
	if c.Type == store.Char {
		s = strings.TrimRight(s, " ") // CHAR never returns trailing spaces
	}
	if c.Type == store.Text {
		if len(s) > c.Length {
			return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
		}
		return store.StringValue(s), nil
	}
	if len(s) > c.Length {
		if n := utf8.RuneCountInString(s); n > c.Length {
			// Excess trailing spaces of a VARCHAR are cut, anything else fails.
			cut := s
			for ; n > c.Length && strings.HasSuffix(cut, " "); n-- {
				cut = cut[:len(cut)-1]
			}
			if n > c.Length {
				return store.Value{}, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
			}
			s = cut
		}
	}
	return store.StringValue(s), nil
}

// printable shortens a rejected value for an error message.
func printable(s string) string {
	s = strings.ToValidUTF8(s, "?")
	if r := []rune(s); len(r) > 64 {
		return string(r[:64]) + "..."
	}
	return s
}
