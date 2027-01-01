package sql

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"math/big"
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
		case mysql.MYSQL_TYPE_DATE:
			if len(x.Bytes) == 0 {
				return store.Value{K: store.Date}, nil
			}
			if t, ok := binaryTime(x.Bytes); ok && len(x.Bytes) == 4 {
				v := store.DatetimeValue(t, 0)
				v.K = store.Date
				return v, nil
			}
			return store.Value{}, mysql.NewError(1835, "Malformed communication packet.")
		case mysql.MYSQL_TYPE_DATETIME, mysql.MYSQL_TYPE_TIMESTAMP:
			if len(x.Bytes) == 0 {
				return store.Value{K: store.Datetime}, nil
			}
			if t, ok := binaryTime(x.Bytes); ok {
				return store.DatetimeValue(t, 6), nil
			}
		case mysql.MYSQL_TYPE_TIME:
			if len(x.Bytes) == 0 {
				return store.TimeValue(0, 0), nil
			}
			if b := append(slices.Clone(x.Bytes), make([]byte, 4)...); len(x.Bytes) == 8 || len(x.Bytes) == 12 {
				us := ((int64(binary.LittleEndian.Uint32(b[1:]))*24+int64(b[5]))*3600+int64(b[6])*60+int64(b[7]))*1e6 + int64(binary.LittleEndian.Uint32(b[8:]))
				if b[0] == 1 {
					us = -us
				}
				return store.TimeValue(us, 6), nil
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
	switch c.Type {
	case store.YearType:
		return 2155
	case store.BitType:
		return math.MaxUint64 >> (64 - uint(c.Length))
	}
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
			return v, badNull(c)
		}
		return v, nil
	}
	if c.Type.IsAddress() {
		return assignAddress(c, v, row)
	}
	if v.IsAddress() {
		var err error
		if v, err = fromAddress(c, v); err != nil {
			return v, err
		}
	}
	if v.K == store.Float && (c.Type == store.BitType || c.Type == store.YearType || c.Type.IsList()) {
		v = store.FloatValue(math.Trunc(v.Float())) // others are rounded
	}
	if v.K == store.JSON && !c.Type.IsText() && !c.Type.IsList() && c.Type != store.JSONType {
		var err error
		if v, err = fromDocument(c, v, row); err != nil {
			return v, err
		}
	}
	switch {
	case c.Type.IsText():
		if v.K == store.Float {
			return assignString(c, v.FloatText(c.Length), row)
		}
		return assignString(c, v.String(), row)
	case c.Type == store.DecimalType:
		return assignDecimal(c, v, row)
	case c.Type.IsTime():
		return assignTime(c, v, row)
	case c.Type.IsFloat():
		return assignFloat(c, v, row)
	case c.Type == store.TimeType:
		return assignClock(c, v, row)
	case c.Type.IsList():
		return assignMember(c, v, row)
	case c.Type == store.JSONType:
		return assignJSON(c, v, row)
	case c.Type == store.GeometryType:
		return assignGeometry(c, v, row)
	case c.Type == store.VectorType:
		return assignVector(c, v, row)
	case c.Type == store.YearType:
		return assignYear(c, v, row)
	case c.Type == store.BitType:
		if v.IsText() {
			if len(v.S) > 8 {
				return v, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
			}
			v = store.UintValue(v.Number())
		}
		if out, err := assignInteger(c, v, row); err == nil {
			return out, nil
		}
		return v, mysql.NewDefaultError(mysql.ER_DATA_TOO_LONG, c.Name, row)
	}
	return assignInteger(c, v, row)
}

// fromDocument returns what a document is for a column of another type.
func fromDocument(c *store.Column, v store.Value, row int) (store.Value, error) {
	if c.Type == store.BitType { // the bytes of its text
		return store.StringValue(v.String()), nil
	}
	doc, err := jsonOf(v)
	if err != nil {
		return v, err
	}
	name := "INTEGER"
	switch {
	case c.Type == store.DecimalType:
		name = "DECIMAL"
	case c.Type.IsFloat():
		name = "DOUBLE"
	case c.Type.IsTime(), c.Type == store.TimeType:
		if s, isString := doc.(string); isString && looksLikeTime(s, c.Type == store.TimeType) {
			return store.StringValue(s), nil
		}
		if name = strings.ToUpper(string(c.Type)); name == "DATETIME" || name == "TIMESTAMP" {
			name = "DATETIME/TIMESTAMP"
		}
		doc = nil
	case c.Type != store.YearType && !c.Type.IsInteger():
		return v, nil
	}
	switch d := doc.(type) {
	case bool:
		return boolean(d), nil
	case string:
		if entire(d, name != "INTEGER") {
			return store.StringValue(d), nil
		}
	case int64, uint64, float64, store.Value:
		return jsonNumeric(doc), nil
	}
	return v, stated(erInvalidJSONForCast, "22018", "Invalid JSON value for CAST to "+name+" from column "+c.Name+" at row "+strconv.Itoa(row))
}

// looksLikeTime tells whether s begins with a date, or with a time of day where that is enough.
func looksLikeTime(s string, clock bool) bool {
	if clock && (!strings.Contains(s, ":") || strings.Contains(s, "T")) {
		return false
	}
	if _, _, ok := store.ParseLooseDatetime(s, 6, false); ok || !clock {
		return ok
	}
	_, _, ok := store.ParseTime(s, 6)
	return ok
}

func assignInteger(c *store.Column, v store.Value, row int) (store.Value, error) {
	if v.Scale > 0 && v.K == store.Time { // round to seconds first
		half := int64(500000)
		if v.Int() < 0 {
			half = -half
		}
		v = store.TimeValue(v.Int()+half, 0)
	} else if v.Scale > 0 && v.K == store.Datetime {
		v, _ = store.ParseExactDatetime(v.String(), 0)
	}
	if v.K >= store.Bytes {
		if v = toNumber(v); v.K == store.Decimal && v.Scale > 0 {
			v = v.Rescale(0)
		}
	}
	if !v.IsInteger() {
		d, ok := exactNumber(v)
		if !ok {
			if tooLarge(v) {
				return v, outOfRange(c, row)
			}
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
	if what == "integer" && startsNumber(v.String()) {
		return mysql.NewDefaultError(mysql.WARN_DATA_TRUNCATED, c.Name, row)
	}
	return mysql.NewError(code, "Incorrect "+what+" value: '"+printable(v.String())+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
}

// exactNumber converts numbers, and text that is entirely a number.
func exactNumber(v store.Value) (store.Value, bool) {
	if v.K > store.Bytes || v.K == store.Bytes && v.Scale == 1 || v.IsTime() {
		v = toNumber(v)
	}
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

// tooLarge reports whether v is a number that no DECIMAL can hold.
func tooLarge(v store.Value) bool {
	f, err := strconv.ParseFloat(strings.TrimSpace(v.String()), 64)
	return (err == nil || errors.Is(err, strconv.ErrRange)) && math.Abs(f) > 1e65
}

func assignFloat(c *store.Column, v store.Value, row int) (store.Value, error) {
	f := toNumber(v).Float()
	if v.IsText() {
		var err error
		if f, err = strconv.ParseFloat(strings.TrimSpace(v.S), 64); err != nil && !math.IsInf(f, 0) {
			return v, mysql.NewError(mysql.WARN_DATA_TRUNCATED, "Data truncated for column '"+c.Name+"' at row "+strconv.Itoa(row))
		}
	}
	if c.Length > 0 { // FLOAT(M,D)
		unit := math.Pow10(c.Scale)
		if r := math.RoundToEven(f*unit) / unit; !math.IsInf(r, 0) {
			f = r
		}
		if math.Abs(f) >= math.Pow10(c.Length-c.Scale) {
			return v, outOfRange(c, row)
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
		if tooLarge(v) {
			return v, outOfRange(c, row)
		}
		return v, incorrect("decimal", c, v, row)
	}
	if d = d.Rescale(c.Scale); d.Digits() > c.Length || c.Unsigned && d.Unscaled().Sign() < 0 {
		return v, outOfRange(c, row)
	}
	return d, nil
}

const day = 24 * 3600

// dateDigits returns the text of a value to read as a date. Numbers may lack
// zeros at the start: 10101 is 2001-01-01.
func dateDigits(v store.Value) string {
	s := v.String()
	if !v.IsInteger() && v.K != store.Decimal {
		return s
	}
	whole, _, _ := strings.Cut(s, ".")
	for _, n := range []int{6, 8, 12, 14} {
		if len(whole) <= n && len(whole) > 2 {
			return strings.Repeat("0", n-len(whole)) + s
		}
	}
	return s
}

func assignTime(c *store.Column, v store.Value, row int) (store.Value, error) {
	if v.K == store.Time { // of today
		t := time.Now().UTC().Truncate(24 * time.Hour).Add(time.Duration(v.Int()) * time.Microsecond)
		v = store.DatetimeValue(t, 6)
	}
	d, ok := v, v.IsTime()
	if !ok || int(v.Scale) > c.Scale {
		d, ok = store.ParseExactDatetime(dateDigits(v), c.Scale) // of text or a number like 20261228
	}
	if ok && c.Type == store.DateType {
		return d.ToDate(), nil
	}
	if ok && c.Type == store.TimestampType && !d.IsZeroDate() {
		s := d.Time().Unix()
		ok = d.IsRealDate() && s > -day && s <= math.MaxUint32+day // see assignIn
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

func assignClock(c *store.Column, v store.Value, row int) (store.Value, error) {
	switch {
	case v.K == store.Time:
		if int(v.Scale) == c.Scale {
			return v, nil
		}
	case v.IsTime():
		v = v.TimeOfDay()
	default:
		s := v.String()
		if v.K == store.Float {
			d, _ := v.ToDecimal()
			s = d.String()
		}
		t, exact, ok := store.ParseTime(s, c.Scale)
		if !ok || !exact {
			return v, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, "Incorrect time value: '"+printable(s)+"' for column '"+c.Name+"' at row "+strconv.Itoa(row))
		}
		return t, nil
	}
	unit := int64(math.Pow10(6 - c.Scale))
	n := v.Int()
	if n < 0 {
		n = -((-n + unit/2) / unit * unit)
	} else {
		n = (n + unit/2) / unit * unit
	}
	return store.TimeValue(n, c.Scale), nil
}

func assignYear(c *store.Column, v store.Value, row int) (store.Value, error) {
	text := v.IsText()
	switch {
	case v.IsTime():
		return store.UintValue(uint64(v.Fields()[0])), nil
	case v.K == store.Time:
		return store.UintValue(uint64(time.Now().UTC().Year())), nil
	}
	d, ok := exactNumber(v)
	if !ok {
		return v, incorrect("integer", c, v, row)
	}
	n := d.Rescale(0).Unscaled()
	if !n.IsInt64() {
		return v, outOfRange(c, row)
	}
	y := n.Int64()
	switch {
	case y == 0 && text && len(strings.TrimSpace(v.S)) < 4:
		y = 2000
	case y == 0:
	case y > 0 && y < 70:
		y += 2000
	case y >= 70 && y < 100:
		y += 1900
	case y < 1901 || y > 2155:
		return v, outOfRange(c, row)
	}
	return store.UintValue(uint64(y)), nil
}

// assignMember finds v among the members of an ENUM or SET column.
func assignMember(c *store.Column, v store.Value, row int) (store.Value, error) {
	bad := mysql.NewError(mysql.WARN_DATA_TRUNCATED, "Data truncated for column '"+c.Name+"' at row "+strconv.Itoa(row))
	find := func(s string) int {
		s = strings.TrimRight(s, " ")
		return slices.IndexFunc(c.Members, func(m string) bool { return m == s || store.CompareText(m, s, c.Collation) == 0 })
	}
	most := uint64(len(c.Members))
	if c.Type == store.SetType {
		most = math.MaxUint64 >> (64 - len(c.Members))
	}
	if !v.IsText() && v.K != store.Enum && v.K != store.Set && v.K != store.JSON && !v.IsTime() && v.K != store.Time {
		d, ok := toNumber(v).ToDecimal()
		if !ok {
			return v, bad
		}
		n := new(big.Int).Quo(d.Unscaled(), new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(d.Scale)), nil)) // not rounded
		if !n.IsUint64() || n.Uint64() > most || n.Sign() == 0 && c.Type == store.EnumType {
			return v, bad
		}
		return c.Member(n.Uint64()), nil
	}
	s := v.String()
	if c.Type == store.EnumType {
		if i := find(s); i >= 0 {
			return c.Member(uint64(i + 1)), nil
		}
		if n, err := strconv.ParseUint(s, 10, 16); err == nil && n > 0 && n <= most {
			return c.Member(n), nil
		}
		return v, bad
	}
	if s == "" {
		return c.Member(0), nil
	}
	bits := uint64(0)
	for _, part := range strings.Split(s, ",") {
		i := find(part)
		if i < 0 {
			if n, err := strconv.ParseUint(s, 10, 64); err == nil && n <= most {
				return c.Member(n), nil
			}
			return v, bad
		}
		bits |= 1 << i
	}
	return c.Member(bits), nil
}

func assignJSON(c *store.Column, v store.Value, row int) (store.Value, error) {
	if v.K == store.String {
		x, e := parseJSON(v.S)
		if e != nil && e.text == tooDeep {
			return v, mysql.NewError(erJSONTooDeep, tooDeep)
		} else if e != nil {
			return v, mysql.NewError(erInvalidJSON, "Invalid JSON text: \""+e.text+"\" at position "+strconv.Itoa(e.at)+" in value for column '"+c.Name+"'.")
		}
		return jsonValue(x), nil
	}
	if v.K == store.Bytes {
		return v, mysql.NewError(erInvalidJSONCharset, "Cannot create a JSON value from a string with CHARACTER SET 'binary'.")
	}
	if v.K == store.JSON {
		if tooNested(v.S) { // functions can make what could not be read again
			return v, mysql.NewError(erJSONTooDeep, tooDeep)
		}
		v.N = 0
		return v, nil
	}
	return v, mysql.NewError(erInvalidJSON, "Invalid JSON text: \"not a JSON text, may need CAST\" at position 0 in value for column '"+c.Name+"'.")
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
		return store.StringValue(s).Collated(c.Collation), nil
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
	return store.StringValue(s).Collated(c.Collation), nil
}

// printable shortens a rejected value for an error message.
// inWarning is a value as it is in warnings about it: bytes that are no text are numbers.
func inWarning(v store.Value) string {
	s := v.String()
	if v.K != store.Bytes && (v.K != store.String || utf8.ValidString(s)) {
		if r := []rune(s); len(r) > 128 {
			return string(r[:128])
		}
		return s
	}
	var b strings.Builder
	for i := range len(s) {
		if b.Len() >= 125 {
			break
		}
		if c := s[i]; c < ' ' || c >= 0x7f {
			fmt.Fprintf(&b, `\x%02X`, c)
		} else {
			b.WriteByte(c)
		}
	}
	return b.String()
}

func printable(s string) string {
	s = strings.ToValidUTF8(s, "?")
	if r := []rune(s); len(r) > 64 {
		return string(r[:64]) + "..."
	}
	return s
}
