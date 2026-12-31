package export

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"math/big"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// These functions convert values for formats with types. lost tells that there is no
// equivalent, so that NULL has to do.

func wrongValue(c *Column, v store.Value) error {
	return fmt.Errorf("the value '%.80s' does not fit the type of column '%s'", v.String(), c.Name)
}

// wkbOf returns the SRID and the WKB of a geometry.
func wkbOf(v store.Value) (srid uint32, wkb string) {
	if len(v.S) < 4 {
		return 0, ""
	}
	return binary.LittleEndian.Uint32([]byte(v.S[:4])), v.S[4:]
}

func integerOf(c *Column, v store.Value) (uint64, error) {
	n := v
	if !v.IsInteger() {
		d, ok := v.ToDecimal()
		if !ok {
			return 0, wrongValue(c, v)
		}
		u := d.Rescale(0).Unscaled()
		switch {
		case u.IsInt64():
			n = store.IntValue(u.Int64())
		case u.IsUint64():
			n = store.UintValue(u.Uint64())
		default:
			return 0, wrongValue(c, v)
		}
	}
	bits := map[Type]uint{Int8: 8, Int16: 16, Int32: 32, Int64: 64}[c.Type]
	switch negative := n.K == store.Int && n.Int() < 0; {
	case c.Unsigned && (negative || bits < 64 && n.N>>bits != 0),
		!c.Unsigned && !negative && n.N>>(bits-1) != 0,
		!c.Unsigned && negative && n.Int() < -1<<(bits-1):
		return 0, wrongValue(c, v)
	}
	return n.N, nil
}

func floatOf(v store.Value) float64 { return v.Float() + 0 }

// decimalOf returns the digits without the point.
func decimalOf(c *Column, v store.Value) (small int64, large *big.Int, err error) {
	d, ok := v.ToDecimal()
	if !ok {
		return 0, nil, wrongValue(c, v)
	}
	if d = d.Rescale(c.Scale); d.S == "" {
		n := int64(d.N)
		if c.Precision < 19 && (n >= tens[c.Precision] || -n >= tens[c.Precision]) {
			return 0, nil, wrongValue(c, v)
		}
		return n, nil, nil
	}
	large = d.Unscaled()
	if new(big.Int).Abs(large).Cmp(new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(c.Precision)), nil)) >= 0 {
		return 0, nil, wrongValue(c, v)
	}
	return 0, large, nil
}

// tens are the powers of ten.
var tens = func() (t [19]int64) {
	t[0] = 1
	for i := range t[1:] {
		t[i+1] = t[i] * 10
	}
	return t
}()

// daysOf returns the days since 1970.
func daysOf(v store.Value) (days int64, lost bool) {
	if !v.IsTime() || !v.IsRealDate() {
		return 0, true
	}
	f := v.Fields()
	return days1970(f[0], f[1], f[2]), false
}

// days1970 counts the days of the Gregorian calendar, which MySQL uses for all years.
func days1970(y, m, d int) int64 {
	y += 399 // 400 years have 146097 days; without them, year 0 would need negative divisions
	if m <= 2 {
		m += 12
	} else {
		y++
	}
	return int64(365*y+y/4-y/100+y/400+(153*(m-3)+2)/5+d) - 719469 - 146097
}

// microsOf returns the microseconds since 1970.
func microsOf(v store.Value) (us int64, lost bool) {
	days, lost := daysOf(v)
	if lost {
		return 0, true
	}
	f := v.Fields()
	return ((days*24+int64(f[3]))*60+int64(f[4]))*60_000_000 + int64(f[5])*1_000_000 + int64(f[6]), false
}

const day = int64(24 * time.Hour / time.Microsecond)

// clockOf returns the microseconds since midnight. A TIME of MySQL can also be a span of
// up to 838 hours, for which other databases have no such type.
func clockOf(v store.Value) (us int64, lost bool) {
	if v.K != store.Time || v.Int() < 0 || v.Int() >= day {
		return 0, true
	}
	return v.Int(), false
}

// fixedBytes returns how many bytes a signed number of so many digits needs.
func fixedBytes(digits int) int {
	limit := new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(digits)), nil)
	return limit.BitLen()/8 + 1
}

// appendFixed appends a number as size bytes in two's complement, the highest first.
func appendFixed(b []byte, small int64, large *big.Int, size int) []byte {
	if large == nil {
		var eight [8]byte
		binary.BigEndian.PutUint64(eight[:], uint64(small))
		for n := size; n > 8; n-- {
			b = append(b, byte(small>>63))
		}
		return append(b, eight[max(8-size, 0):]...)
	}
	if large.Sign() < 0 {
		large = new(big.Int).Add(large, new(big.Int).Lsh(big.NewInt(1), uint(8*size)))
	}
	at := len(b)
	b = append(b, make([]byte, size)...)
	large.FillBytes(b[at:])
	return b
}

func floatBits(c *Column, v store.Value) uint64 {
	if c.Type == Float {
		return uint64(math.Float32bits(float32(floatOf(v))))
	}
	return math.Float64bits(floatOf(v))
}

var errTooLarge = errors.New("a value is too large for this format")
