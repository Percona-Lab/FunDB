package store

import (
	"cmp"
	"math"
	"math/big"
	"math/bits"
	"strconv"
	"strings"
)

// A Decimal value is unscaled / 10^Scale. The unscaled number is in N if it
// fits an int64 and otherwise, as digits, in S.

const (
	MaxDecimalDigits = 65
	MaxDecimalScale  = 30
)

var powers = func() (p [19]int64) {
	p[0] = 1
	for i := 1; i < len(p); i++ {
		p[i] = p[i-1] * 10
	}
	return p
}()

func bigPower(n int) *big.Int { return new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(n)), nil) }

// DecimalValue returns unscaled / 10^scale.
func DecimalValue(unscaled *big.Int, scale int) Value {
	v := Value{K: Decimal, Scale: uint8(scale)}
	if unscaled.IsInt64() {
		v.N = uint64(unscaled.Int64())
	} else {
		v.S = unscaled.String()
	}
	return v
}

// Unscaled returns the digits of a Decimal, or the value of an integer.
func (v Value) Unscaled() *big.Int {
	switch {
	case v.K == Uint:
		return new(big.Int).SetUint64(v.N)
	case v.S != "":
		b, _ := new(big.Int).SetString(v.S, 10)
		return b
	}
	return big.NewInt(int64(v.N))
}

// ParseDecimal converts text like -12.50. It rejects exponents.
func ParseDecimal(s string) (Value, bool) {
	s = strings.TrimSpace(s)
	digits := strings.TrimLeft(s, "+-")
	if len(s)-len(digits) > 1 {
		return Value{}, false
	}
	whole, frac, _ := strings.Cut(digits, ".")
	if whole+frac == "" || strings.Trim(whole+frac, "0123456789") != "" {
		return Value{}, false
	}
	if len(frac) > MaxDecimalScale {
		v, ok := ParseDecimal(s[:len(s)-len(frac)+MaxDecimalScale])
		if ok && frac[MaxDecimalScale] >= '5' {
			n := v.Unscaled()
			if s[0] == '-' {
				n.Sub(n, big.NewInt(1))
			} else {
				n.Add(n, big.NewInt(1))
			}
			v = DecimalValue(n, MaxDecimalScale)
		}
		return v, ok
	}
	n, ok := new(big.Int).SetString(whole+frac, 10)
	if !ok {
		return Value{}, false
	}
	if s[0] == '-' {
		n.Neg(n)
	}
	return DecimalValue(n, len(frac)), true
}

// ToDecimal converts any number.
func (v Value) ToDecimal() (Value, bool) {
	switch v.K {
	case Decimal:
		return v, true
	case Int:
		return Value{K: Decimal, N: v.N}, true
	case Uint:
		return DecimalValue(v.Unscaled(), 0), true
	case Float:
		f := math.Float64frombits(v.N)
		if math.IsNaN(f) || math.IsInf(f, 0) || math.Abs(f) >= 1e65 {
			return Value{}, false
		}
		return ParseDecimal(strconv.FormatFloat(f, 'f', -1, 64))
	}
	return Value{}, false
}

// Rescale rounds a Decimal, half away from zero, to scale digits.
func (v Value) Rescale(scale int) Value {
	from := int(v.Scale)
	if from == scale {
		return v
	}
	if v.S == "" {
		n := int64(v.N)
		if d := from - scale; d > 0 && d < len(powers) {
			p := powers[d]
			q, r := n/p, n%p
			if r >= p-r && r > 0 {
				q++
			} else if -r >= p+r && r < 0 {
				q--
			}
			return Value{K: Decimal, Scale: uint8(scale), N: uint64(q)}
		}
		if d := scale - from; d > 0 && d < len(powers) {
			if m := n * powers[d]; m/powers[d] == n && !(n == math.MinInt64) {
				return Value{K: Decimal, Scale: uint8(scale), N: uint64(m)}
			}
		}
	}
	u := v.Unscaled()
	if scale > from {
		return DecimalValue(u.Mul(u, bigPower(scale-from)), scale)
	}
	return DecimalValue(roundedQuotient(u, bigPower(from-scale)), scale)
}

func roundedQuotient(a, b *big.Int) *big.Int {
	q, r := new(big.Int).QuoRem(a, b, new(big.Int))
	if r.Abs(r).Lsh(r, 1).CmpAbs(b) >= 0 {
		q.Add(q, big.NewInt(int64(a.Sign()*b.Sign())))
	}
	return q
}

// CompareDecimal orders two Decimals.
func CompareDecimal(a, b Value) int {
	if a.Scale == b.Scale && a.S == "" && b.S == "" {
		return cmp.Compare(int64(a.N), int64(b.N))
	}
	s := int(max(a.Scale, b.Scale))
	return a.Rescale(s).Unscaled().Cmp(b.Rescale(s).Unscaled())
}

// AddDecimal returns a + b, or a - b if neg.
func AddDecimal(a, b Value, neg bool) Value {
	s := int(max(a.Scale, b.Scale))
	a, b = a.Rescale(s), b.Rescale(s)
	if a.S == "" && b.S == "" && int64(b.N) != math.MinInt64 {
		x, y := int64(a.N), int64(b.N)
		if neg {
			y = -y
		}
		if sum := x + y; (sum > x) == (y > 0) {
			return Value{K: Decimal, Scale: uint8(s), N: uint64(sum)}
		}
	}
	x, y := a.Unscaled(), b.Unscaled()
	if neg {
		return DecimalValue(x.Sub(x, y), s)
	}
	return DecimalValue(x.Add(x, y), s)
}

// MulDecimal returns a * b.
func MulDecimal(a, b Value) Value {
	s := int(a.Scale) + int(b.Scale)
	if a.S == "" && b.S == "" {
		x, y := int64(a.N), int64(b.N)
		if hi, lo := bits.Mul64(uint64(max(x, -x)), uint64(max(y, -y))); hi == 0 && lo <= math.MaxInt64 && s <= MaxDecimalScale {
			return Value{K: Decimal, Scale: uint8(s), N: uint64(x * y)}
		}
	}
	x := a.Unscaled()
	return DecimalValue(x.Mul(x, b.Unscaled()), s).Rescale(min(s, MaxDecimalScale))
}

// DivDecimal returns a / b with four digits more than a, as MySQL does. b must
// not be zero.
func DivDecimal(a, b Value) Value {
	words := func(digits int) int { return (digits + 8) / 9 * 9 }
	x, y := words(int(a.Scale)), words(int(b.Scale))
	more := max(4-(x-int(a.Scale)+y-int(b.Scale)), 0)
	s := min(words(x+y+more), 72)
	n := a.Unscaled()
	n.Mul(n, bigPower(s-int(a.Scale)+int(b.Scale)))
	return DecimalValue(n.Quo(n, b.Unscaled()), s)
}

// Digits returns the number of significant digits of a Decimal.
func (v Value) Digits() int {
	return len(strings.TrimLeft(v.unscaledText(), "-"))
}

func (v Value) unscaledText() string {
	if v.S != "" {
		return v.S
	}
	return strconv.FormatInt(int64(v.N), 10)
}

func (v Value) decimalText() string {
	d := v.unscaledText()
	if v.Scale == 0 {
		return d
	}
	sign := ""
	if d[0] == '-' {
		sign, d = "-", d[1:]
	}
	if pad := int(v.Scale) + 1 - len(d); pad > 0 {
		d = strings.Repeat("0", pad) + d
	}
	point := len(d) - int(v.Scale)
	return sign + d[:point] + "." + d[point:]
}
