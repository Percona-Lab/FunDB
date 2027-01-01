//go:build reference

package store

import (
	"encoding/json"
	"fmt"
	"math"
	"math/big"
	"math/rand/v2"
	"slices"
	"strings"
	"testing"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"
)

func integer(r *rand.Rand) uint64 {
	n := r.Uint64()
	switch r.IntN(6) {
	case 0:
		n = uint64(r.IntN(300))
	case 1:
		n = -uint64(r.IntN(300))
	case 2:
		n = 1<<r.IntN(64) + uint64(r.IntN(3)) - 1
	case 3:
		n = -(1<<r.IntN(64) + uint64(r.IntN(3)) - 1)
	case 4:
		n = uint64(math.Pow10(r.IntN(20))) + uint64(r.IntN(3)) - 1
	}
	return n
}

func digits(r *rand.Rand, n int) string {
	b := make([]byte, n)
	for i := range b {
		b[i] = '0' + byte(r.IntN(10))
		if r.IntN(3) == 0 {
			b[i] = "09"[r.IntN(2)]
		}
	}
	return string(b)
}

func decimalNumber(r *rand.Rand) Value {
	s := digits(r, r.IntN(20))
	if r.IntN(3) == 0 {
		s = digits(r, r.IntN(66))
	}
	if r.IntN(2) == 0 {
		s = "-" + s
	}
	if r.IntN(2) == 0 {
		s += "." + digits(r, r.IntN(12))
	} else if r.IntN(3) == 0 {
		s += "." + digits(r, r.IntN(31))
	}
	v, _ := ParseDecimal(s)
	if v.K == Null {
		return Value{K: Decimal}
	}
	return v
}

func floating(r *rand.Rand) float64 {
	switch r.IntN(6) {
	case 0:
		return float64(int64(integer(r)))
	case 1:
		return float64(r.IntN(100000)) / 100
	case 2:
		return float64(float32(r.NormFloat64()))
	case 3:
		return r.NormFloat64() * math.Pow10(r.IntN(40)-20)
	case 4:
		return []float64{0, math.Inf(1), math.Inf(-1), 1e15, 1e-15, 999999999999999.9, 5e-324, math.MaxFloat64, 0.1, 1e65, 1e64}[r.IntN(11)]
	}
	for {
		if f := math.Float64frombits(r.Uint64()); f == f {
			return f
		}
	}
}

func moment(r *rand.Rand, scale int) Value {
	for {
		v := Value{K: Datetime, Scale: uint8(scale), N: uint64(r.IntN(10000))}
		if r.IntN(3) > 0 {
			v.N = uint64(1950 + r.IntN(100))
		}
		for _, f := range [][2]int{{4, 1 + r.IntN(12)}, {5, 1 + r.IntN(31)}, {5, r.IntN(24)}, {6, r.IntN(60)}, {6, r.IntN(60)}, {20, r.IntN(1000000)}} {
			v.N = v.N<<f[0] | uint64(f[1])
		}
		if v.IsRealDate() {
			return DatetimeValue(v.Time(), scale)
		}
	}
}

func clockSpan(r *rand.Rand, scale int) Value {
	us := r.Int64N(2*3020399000000) - 3020399000000
	if r.IntN(2) == 0 {
		us = r.Int64N(200000000000) - 100000000000
	}
	return TimeValue(us, scale)
}

func address(r *rand.Rand) Value {
	kind := UUID + Kind(r.IntN(3))
	size := 16
	if kind == Inet4 {
		size = 4
	}
	b := make([]byte, size)
	for i := range b {
		if b[i] = byte(r.Uint32()); r.IntN(5) == 0 || kind == Inet6 && r.IntN(2) == 0 {
			b[i] = 0
		}
	}
	if kind == Inet6 && r.IntN(5) == 0 {
		copy(b, "\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\xff\xff")
	}
	v, ok := AddressFromBytes(kind, string(b))
	if !ok {
		return address(r)
	}
	return v
}

func anyValue(r *rand.Rand) Value {
	switch r.IntN(12) {
	case 0:
		return IntValue(int64(integer(r)))
	case 1:
		return UintValue(integer(r))
	case 2:
		return FloatValue(floating(r))
	case 3:
		return (&Column{Type: FloatType}).FloatValue(floating(r))
	case 4:
		return moment(r, r.IntN(7))
	case 5:
		return moment(r, 0).ToDate()
	case 6:
		return clockSpan(r, r.IntN(7))
	case 7:
		return address(r)
	case 8:
		v := BytesValue(text(r, 12))
		v.Scale = uint8(r.IntN(2))
		return v
	case 9:
		return StringValue(numberText(r)).Collated(Collation(r.IntN(6)))
	}
	return decimalNumber(r)
}

func numberText(r *rand.Rand) string {
	switch r.IntN(5) {
	case 0:
		return fmt.Sprint(floating(r)) + text(r, 3)
	case 1:
		return strings.Repeat(" ", r.IntN(3)) + decimalNumber(r).String() + []string{"", " ", "x", "e5", "e", "e+", "E-3", "."}[r.IntN(8)]
	case 2:
		return digits(r, r.IntN(5)) + []string{"", "-", "+", ".", "e"}[r.IntN(5)] + digits(r, r.IntN(5))
	case 3:
		return fmt.Sprint(int64(integer(r)))
	}
	return text(r, 10)
}

func timeText(r *rand.Rand) string {
	v := moment(r, r.IntN(7))
	s := v.String()
	switch r.IntN(12) {
	case 0:
		s = v.ToDate().String()
	case 1:
		s = strings.Replace(s, " ", "T", 1)
	case 2:
		s = strings.NewReplacer("-", "", ":", "", " ", "").Replace(s)
	case 3:
		s = s[2:]
	case 4:
		s = strings.NewReplacer("-", []string{"/", ".", "--", "", "^"}[r.IntN(5)]).Replace(s)
	case 5:
		s += []string{"+02:00", "-11:30", "+25:00", "+0200", "Z", " +01:00", "-00:60", "+1:00", "+24:60"}[r.IntN(9)]
	case 6:
		s = strings.SplitN(s, ".", 2)[0] + "." + digits(r, r.IntN(9))
	case 7:
		f := v.Fields()
		s = fmt.Sprintf("%d-%d-%d %d:%d:%d", f[0], r.IntN(14), r.IntN(33), r.IntN(25), r.IntN(61), r.IntN(61))
	case 8:
		s = digits(r, 1+r.IntN(20)) + []string{"", ".5", "T1", "x", "-1"}[r.IntN(5)]
	case 9:
		s = []string{"0000-00-00", "0000-00-00 00:00:00", "9999-12-31 23:59:59.9999999", "2026-02-30 23:59:59.9999995", "00-0-0", "0-0-0 1", "70-01-01", "69-12-31", "0000-01-01 00:00:00+01:00", ""}[r.IntN(10)]
	}
	switch r.IntN(8) {
	case 0:
		at := r.IntN(len(s) + 1)
		s = s[:at] + text(r, 2) + s[at:]
	case 1:
		if s != "" {
			at := r.IntN(len(s))
			s = s[:at] + s[at+1:]
		}
	case 2:
		s = " " + s + "\n"
	}
	return s
}

func clockText(r *rand.Rand) string {
	s := clockSpan(r, r.IntN(7)).String()
	switch r.IntN(9) {
	case 0:
		s = fmt.Sprintf("%d %s", r.IntN(40), strings.TrimPrefix(s, "-"))
	case 1:
		s = []string{"", "-"}[r.IntN(2)] + digits(r, 1+r.IntN(14)) + []string{"", ".5", ".9999999", ":", ".", " ", " 1"}[r.IntN(7)]
	case 2:
		s = fmt.Sprintf("%d:%d", r.IntN(900), r.IntN(70))
	case 3:
		return timeText(r)
	case 4:
		s = fmt.Sprintf("%d:%d:%d.%s", r.Uint64()>>r.IntN(64), r.IntN(60), r.IntN(61), digits(r, r.IntN(9)))
	case 5:
		s = []string{".5", "-.5", "-", "", ":", "1:", "1::2", "838:59:59.5", "839:0:0", "4294967296:00", "34 22:59:59", "3 4", "12-3"}[r.IntN(13)]
	}
	if r.IntN(10) == 0 {
		at := r.IntN(len(s) + 1)
		s = s[:at] + text(r, 2) + s[at:]
	}
	return s
}

// TestWriteValues writes what values are as text, as numbers and in definitions, and how
// decimals, dates, times and addresses are read and computed with.
func TestWriteValues(t *testing.T) {
	r := newRand()
	var values, decimals, dates, clocks, addrs vectors
	for range times(t, 20000) {
		v := anyValue(r)
		b, err := json.Marshal(v)
		if err != nil {
			t.Fatal(err)
		}
		width := 3 + r.IntN(20)
		short := ""
		if v.K == Float {
			short = v.FloatText(width)
		}
		x, y := IntValue(int64(integer(r))), UintValue(integer(r))
		order := CompareInt(x, y)
		values.add(v, v.String(), math.Float64bits(v.Float()), b, width, short, x, y, order, v.Number())
	}
	for range times(t, 30000) {
		a, b := decimalNumber(r), decimalNumber(r)
		if r.IntN(4) == 0 {
			b = a.Rescale(r.IntN(31))
		}
		scale := r.IntN(31)
		s := numberText(r)
		p, ok := ParseDecimal(s)
		n := anyValue(r)
		d, converts := n.ToDecimal()
		q := Value{}
		if b.Unscaled().Sign() != 0 {
			q = DivDecimal(a, b)
		}
		decimals.add(a, b, scale, a.Rescale(scale), CompareDecimal(a, b), AddDecimal(a, b, false), AddDecimal(a, b, true), MulDecimal(a, b), q, a.Digits(),
			s, ok, p, n, converts, d)
	}
	for range times(t, 40000) {
		s, scale, invalid := timeText(r), r.IntN(7), r.IntN(2) == 0
		v, ok := ParseDatetime(s, scale)
		e, exact := ParseExactDatetime(s, scale)
		l, rest, loose := ParseLooseDatetime(s, scale, invalid)
		if !ok {
			v = Value{}
		}
		if !exact {
			e = Value{}
		}
		if !loose {
			l, rest = Value{}, ""
		}
		m := moment(r, r.IntN(7))
		back := DatetimeValue(m.Time(), scale)
		dates.add(s, scale, ok, v, exact, e, invalid, loose, l, rest, m, m.ToDate(), m.TimeOfDay(), m.Time().UnixMicro(), back, l.K != Null && l.IsRealDate())
	}
	for range times(t, 40000) {
		s, scale := clockText(r), r.IntN(7)
		v, exact, ok := ParseTime(s, scale)
		if !ok {
			v, exact = Value{}, false
		}
		us := r.Int64N(2*4000000000000) - 4000000000000
		x := TimeValue(us, scale)
		clocks.add(s, scale, ok, exact, v, us, x, x.ClockNumber())
	}
	for range times(t, 20000) {
		v := address(r)
		s := v.String()
		switch r.IntN(6) {
		case 0:
			at := r.IntN(len(s))
			s = s[:at] + s[at+1:]
		case 1:
			at := r.IntN(len(s) + 1)
			s = s[:at] + string("0123456789abcdefABCDEF:.-%x"[r.IntN(27)]) + s[at:]
		case 2:
			s = strings.ToUpper(strings.ReplaceAll(s, "-", ""))
		case 3:
			s = string([]rune(strings.Repeat("0:ff.1", 8))[:1+r.IntN(40)])
		}
		kind := UUID + Kind(r.IntN(3))
		if r.IntN(4) > 0 {
			kind = v.K
		}
		p, ok := ParseAddress(kind, s)
		raw := make([]byte, 16)
		for i := range raw {
			raw[i] = byte(r.Uint32()) & byte(r.Uint32())
		}
		f, fits := AddressFromBytes(UUID, string(raw))
		addrs.add(v, v.String(), v.AddressBytes(), int(kind), s, ok, p, raw, fits, f)
	}
	values.write(t, "values")
	decimals.write(t, "decimals")
	dates.write(t, "dates")
	clocks.write(t, "clocks")
	addrs.write(t, "addresses")
}

func element(r *rand.Rand, nested bool) tuple.TupleElement {
	switch r.IntN(12) {
	case 0:
		return nil
	case 1:
		return []byte(text(r, 8))
	case 2:
		return text(r, 8)
	case 3, 4:
		return int64(integer(r))
	case 5:
		return integer(r)
	case 6:
		n, _ := new(big.Int).SetString(digits(r, 1+r.IntN(64)), 10)
		if r.IntN(2) == 0 {
			n.Neg(n)
		}
		return n
	case 7:
		return float32(floating(r))
	case 8:
		return floating(r)
	case 9:
		return r.IntN(2) == 0
	case 10:
		var u tuple.UUID
		for i := range u {
			u[i] = byte(r.Uint32())
		}
		return u
	}
	if nested {
		return nil
	}
	var in tuple.Tuple
	for range r.IntN(4) {
		in = append(in, element(r, true))
	}
	return in
}

// described is a tuple as text, to compare it.
func described(t tuple.Tuple) string {
	var b strings.Builder
	for _, e := range t {
		switch e := e.(type) {
		case nil:
			b.WriteString("nil ")
		case []byte:
			fmt.Fprintf(&b, "b%x ", e)
		case string:
			fmt.Fprintf(&b, "s%x ", e)
		case int64, uint64, *big.Int:
			fmt.Fprintf(&b, "%d ", e)
		case float32:
			fmt.Fprintf(&b, "f%x ", math.Float32bits(e))
		case float64:
			fmt.Fprintf(&b, "d%x ", math.Float64bits(e))
		case bool:
			fmt.Fprintf(&b, "%v ", e)
		case tuple.UUID:
			fmt.Fprintf(&b, "u%x ", [16]byte(e))
		case tuple.Tuple:
			b.WriteString("( " + described(e) + ") ")
		default:
			panic(fmt.Sprintf("%T", e))
		}
	}
	return b.String()
}

// TestWriteTuples writes tuples as bytes and as text, also damaged ones with what Go makes of
// them.
func TestWriteTuples(t *testing.T) {
	r := newRand()
	var v vectors
	for range times(t, 30000) {
		var tup tuple.Tuple
		for range r.IntN(5) {
			tup = append(tup, element(r, false))
		}
		b := tup.Pack()
		damaged := r.IntN(4) == 0 && len(b) > 0
		if damaged {
			switch at := r.IntN(len(b)); r.IntN(3) {
			case 0:
				b = b[:at]
			case 1:
				b[at] = byte(r.Uint32())
			case 2:
				b = append(b[:at], b[at+1:]...)
			}
		}
		b = slices.Clip(slices.Clone(b)) // Go reads on behind a slice if there is room
		s, ok := func() (s string, ok bool) {
			defer func() { recover() }() // it panics for some damaged ones
			back, err := tuple.Unpack(b)
			if err != nil {
				return "", false
			}
			return described(back), true
		}()
		v.add(b, ok, s, damaged)
	}
	v.write(t, "tuples")
}
