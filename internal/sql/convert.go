package sql

import (
	"math"
	"strconv"
	"strings"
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
		return fromFloat(float64(x))
	case float64:
		return fromFloat(x)
	case mysql.TypedBytes:
		switch x.Type {
		case mysql.MYSQL_TYPE_VARCHAR, mysql.MYSQL_TYPE_VAR_STRING, mysql.MYSQL_TYPE_STRING,
			mysql.MYSQL_TYPE_TINY_BLOB, mysql.MYSQL_TYPE_MEDIUM_BLOB, mysql.MYSQL_TYPE_LONG_BLOB, mysql.MYSQL_TYPE_BLOB:
			return store.StringValue(string(x.Bytes)), nil
		}
		return store.Value{}, unsupported("this parameter type")
	case []byte:
		return store.StringValue(string(x)), nil
	case string:
		return store.StringValue(x), nil
	}
	return store.Value{}, unsupported("this parameter type")
}

func fromFloat(f float64) (store.Value, error) {
	if f != math.Trunc(f) || math.Abs(f) > 1<<53 {
		return store.Value{}, unsupported("fractional numbers")
	}
	return store.IntValue(int64(f)), nil
}

// parseInteger converts text that is exactly one integer.
func parseInteger(s string) (store.Value, bool) {
	s = strings.TrimSpace(s)
	if i, err := strconv.ParseInt(s, 10, 64); err == nil {
		return store.IntValue(i), true
	}
	if u, err := strconv.ParseUint(s, 10, 64); err == nil {
		return store.UintValue(u), true
	}
	return store.Value{}, false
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
	if !c.Type.IsInteger() {
		return assignString(c, v.String(), row)
	}
	if v.K == store.String {
		i, ok := parseInteger(v.S)
		if !ok {
			return v, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD,
				"Incorrect integer value: '"+printable(v.S)+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
		}
		v = i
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

func assignString(c *store.Column, s string, row int) (store.Value, error) {
	if !utf8.ValidString(s) {
		return store.Value{}, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD,
			"Incorrect string value: '"+printable(s)+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
	}
	if c.Type == store.Char {
		s = strings.TrimRight(s, " ") // CHAR never returns trailing spaces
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
