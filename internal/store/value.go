package store

import (
	"cmp"
	"encoding/json"
	"fmt"
	"math"
	"math/big"
	"strconv"
	"strings"
	"unicode/utf8"
)

// Kind is the runtime type of a Value.
type Kind uint8

const (
	Null     Kind = iota
	Int           // signed 64-bit integer
	Uint          // unsigned 64-bit integer
	String        // UTF-8 text
	Decimal       // exact number, see decimal.go
	Float         // 64-bit floating point
	Datetime      // date and time, see datetime.go
	Date          // date, in the format of Datetime
	Bytes         // binary string, compared byte by byte
	Time          // span of time, see time.go
	Enum          // member of a list: its number from 1 in N, its text in S; 0 is the invalid value ''
	Set           // members of a list: a bit for each in N, their texts in S
	JSON          // document in MySQL's normal form, see sql/json.go
	UUID          // see address.go
	Inet6         // address, see address.go
	Inet4         // address, see address.go
)

// Value is a single SQL value. Equal values of one column compare equal with ==.
type Value struct {
	K Kind `json:"k"`
	// Scale is, for a Decimal, the digits after the point; for a Datetime or Time,
	// those of the seconds; for a Float, 1 if of a FLOAT column; for a String its
	// Collation; for Bytes, 1 if they are a literal like x'41', which is also a
	// number.
	Scale uint8  `json:"d,omitempty"`
	N     uint64 `json:"n,omitempty"` // Int, Decimal (two's complement), Uint, Float (bits), Datetime (packed)
	S     string `json:"s,omitempty"` // String, Bytes; Decimal: unscaled digits if they do not fit N
}

// plainValue is a Value without methods. The other field of storedValue is for bytes that
// are not text, which JSON cannot have in a string.
type plainValue Value

type storedValue struct {
	*plainValue
	Raw []byte `json:"b,omitempty"`
}

// MarshalJSON writes a value as definitions have it.
func (v Value) MarshalJSON() ([]byte, error) {
	if v.S == "" || utf8.ValidString(v.S) {
		return json.Marshal(plainValue(v))
	}
	raw := []byte(v.S)
	v.S = ""
	return json.Marshal(storedValue{(*plainValue)(&v), raw})
}

// UnmarshalJSON reads what MarshalJSON has written.
func (v *Value) UnmarshalJSON(b []byte) error {
	x := storedValue{plainValue: (*plainValue)(v)}
	err := json.Unmarshal(b, &x)
	if x.Raw != nil {
		v.S = string(x.Raw)
	}
	return err
}

func IntValue(i int64) Value     { return Value{K: Int, N: uint64(i)} }
func UintValue(u uint64) Value   { return Value{K: Uint, N: u} }
func BytesValue(s string) Value  { return Value{K: Bytes, S: s} }
func StringValue(s string) Value { return Value{K: String, S: s} }
func FloatValue(f float64) Value { return Value{K: Float, N: math.Float64bits(f)} }

// FloatValue returns f as column c, a FLOAT or DOUBLE, holds it.
func (c *Column) FloatValue(f float64) Value {
	if c.Type == FloatType {
		f = float64(float32(f))
	}
	v := FloatValue(f + 0) // no negative zero
	if c.Type == FloatType {
		v.Scale = 1
	}
	return v
}

func (v Value) IsNull() bool    { return v.K == Null }
func (v Value) IsInteger() bool { return v.K == Int || v.K == Uint }

// IsText reports whether v is a string of characters or of bytes.
func (v Value) IsText() bool { return v.K == String || v.K == Bytes }
func (v Value) IsTime() bool { return v.K == Datetime || v.K == Date }
func (v Value) Int() int64   { return int64(v.N) }

func (v Value) String() string {
	switch v.K {
	case Int:
		return strconv.FormatInt(int64(v.N), 10)
	case Uint:
		return strconv.FormatUint(v.N, 10)
	case String, Bytes, Enum, Set, JSON:
		return v.S
	case Time:
		return v.clockText()
	case Decimal:
		return v.decimalText()
	case Float:
		f := math.Float64frombits(v.N)
		if v.Scale == 1 { // six digits, as MySQL shows a FLOAT
			f, _ = strconv.ParseFloat(strconv.FormatFloat(f, 'g', 6, 64), 64)
		}
		return formatFloat(f)
	case Datetime, Date:
		return v.datetimeText()
	case UUID, Inet6, Inet4:
		return v.addressText()
	}
	return "NULL"
}

func (v Value) negative() bool { return v.K == Int && int64(v.N) < 0 }

// CompareInt orders two integer values, whatever their signedness.
func CompareInt(a, b Value) int {
	switch {
	case a.negative() && b.negative():
		return cmp.Compare(int64(a.N), int64(b.N))
	case a.negative():
		return -1
	case b.negative():
		return 1
	}
	return cmp.Compare(a.N, b.N)
}

// FloatText returns the text of a Float with as many digits as fit into width
// characters.
func (v Value) FloatText(width int) string {
	s := v.String()
	f, _ := strconv.ParseFloat(s, 64)
	for digits := 17; len(s) > width && digits > 0; digits-- {
		g, _ := strconv.ParseFloat(strconv.FormatFloat(f, 'e', digits-1, 64), 64)
		if t := formatFloat(g); len(t) <= width {
			return t
		}
		t := strings.Replace(strings.Replace(strconv.FormatFloat(g, 'e', -1, 64), "e+0", "e", 1), "e-0", "e-", 1)
		if t = strings.Replace(t, "e+", "e", 1); len(t) <= width {
			return t
		}
	}
	return s
}

// Float returns a number as a floating point value; text counts as its longest
// numeric prefix, as in MySQL.
func (v Value) Float() float64 {
	switch v.K {
	case Int:
		return float64(int64(v.N))
	case Uint, Enum, Set:
		return float64(v.N)
	case Time:
		return v.ClockNumber().Float()
	case Float:
		return math.Float64frombits(v.N)
	case Decimal:
		f, _ := strconv.ParseFloat(v.decimalText(), 64)
		return f
	case String, JSON:
		return numericPrefix(v.S)
	case Bytes:
		if v.Scale == 1 {
			return float64(v.Number())
		}
		return numericPrefix(v.S)
	}
	return 0
}

// Number returns bytes as an unsigned integer, the first one being the highest.
func (v Value) Number() (n uint64) {
	for i := range len(v.S) {
		n = n<<8 | uint64(v.S[i])
	}
	return n
}

func numericPrefix(s string) float64 {
	s = strings.TrimLeft(s, " \t\r\n")
	end, digits, point := 0, false, false
scan:
	for i := 0; i < len(s); i++ {
		switch c := s[i]; {
		case c >= '0' && c <= '9':
			digits, end = true, i+1
		case (c == '+' || c == '-') && i == 0:
		case c == '.' && !point:
			point = true
		case (c == 'e' || c == 'E') && digits:
			j := i + 1
			if j < len(s) && (s[j] == '+' || s[j] == '-') {
				j++
			}
			for ; j < len(s) && s[j] >= '0' && s[j] <= '9'; j++ {
				end = j + 1
			}
			break scan
		default:
			break scan
		}
	}
	f, _ := strconv.ParseFloat(s[:end], 64)
	return f
}

func formatFloat(f float64) string {
	if a := math.Abs(f); a != 0 && (a < 1e-15 || a >= 1e15) {
		s := strconv.FormatFloat(f, 'e', -1, 64) // 1e+20 and 1e-07 are 1e20 and 1e-7 in MySQL
		s = strings.Replace(s, "e+", "e", 1)
		return strings.Replace(s, "e-0", "e-", 1)
	}
	return strconv.FormatFloat(f, 'f', -1, 64)
}

// keyElement converts v for the FoundationDB tuple layer, whose encoding sorts
// as MySQL sorts the column: NULL first, numbers and times by value, text by
// collation weight.
func (v Value) keyElement() any {
	switch v.K {
	case Decimal: // with the scale of the column
		if v.S != "" {
			return v.Unscaled()
		}
		return int64(v.N)
	case Int, Time:
		return int64(v.N)
	case Uint, Datetime, Date, Enum, Set:
		return v.N
	case Float:
		return math.Float64frombits(v.N)
	case String:
		return AppendWeight(nil, v.S, v.Collation())
	case Bytes, UUID, Inet6, Inet4:
		return []byte(v.S)
	}
	return nil
}

// valueFromKey reverses keyElement for column c. Text cannot be recovered.
func valueFromKey(e any, c *Column) (Value, error) {
	var n uint64
	switch x := e.(type) {
	case nil:
		return Value{}, nil
	case []byte:
		if v, ok := StoredAddress(addresses[c.Type].kind, string(x)); ok && c.Type.IsAddress() {
			return v, nil
		}
		return Value{}, fmt.Errorf("unexpected bytes in the key of column %s", c.Name)
	case float64:
		if !c.Type.IsFloat() {
			return Value{}, fmt.Errorf("unexpected floating point key in column %s", c.Name)
		}
		return c.FloatValue(x), nil
	case int64:
		n = uint64(x)
		if x < 0 && (c.Unsigned || c.Type.IsTime() || c.Type.IsList()) {
			return Value{}, fmt.Errorf("negative key %d in column %s", x, c.Name)
		}
	case *big.Int:
		if c.Type != DecimalType {
			return Value{}, fmt.Errorf("key %s overflows column %s", x, c.Name)
		}
		return DecimalValue(x, c.Scale), nil
	case uint64:
		if c.Type == DecimalType {
			return DecimalValue(new(big.Int).SetUint64(x), c.Scale), nil
		}
		n = x
		if !c.Unsigned && x > math.MaxInt64 {
			return Value{}, fmt.Errorf("key %d overflows column %s", x, c.Name)
		}
	default:
		return Value{}, fmt.Errorf("unexpected key element %T", e)
	}
	return integerFromKey(n, c), nil
}

// integerFromKey returns the value that n stands for in the key of column c.
func integerFromKey(n uint64, c *Column) Value {
	switch {
	case c.Type.IsList():
		return c.Member(n)
	case c.Type == TimeType:
		return Value{K: Time, Scale: uint8(c.Scale), N: n}
	case c.Type == DecimalType:
		return Value{K: Decimal, Scale: uint8(c.Scale), N: n}
	case c.Type == DateType:
		return Value{K: Date, N: n}
	case c.Type.IsTime():
		return Value{K: Datetime, Scale: uint8(c.Scale), N: n}
	case c.Unsigned:
		return UintValue(n)
	}
	return Value{K: Int, N: n}
}
