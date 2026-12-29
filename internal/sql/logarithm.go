package sql

import "math"

// wide is a number with twice the digits of a float64, the sum of its parts.
type wide struct{ hi, lo float64 }

func (a wide) normal() wide {
	s := a.hi + a.lo
	return wide{s, a.lo - (s - a.hi)}
}

func (a wide) times(b wide) wide {
	p := a.hi * b.hi
	return wide{p, math.FMA(a.hi, b.hi, -p) + a.hi*b.lo + a.lo*b.hi}.normal()
}

func (a wide) plus(b wide) wide {
	s := a.hi + b.hi
	t := s - a.hi
	return wide{s, (a.hi - (s - t)) + (b.hi - t) + a.lo + b.lo}.normal()
}

func (a wide) over(b wide) wide {
	q := a.hi / b.hi
	r := a.plus(b.times(wide{-q, 0}))
	return wide{q, r.hi / b.hi}.normal()
}

// ln returns the natural logarithm of a positive x. Its high part is rounded
// correctly, like that of the C library that MySQL uses; math.Log often is not.
func ln(x float64) wide {
	if math.IsInf(x, 0) || math.IsNaN(x) {
		return wide{x, 0}
	}
	m, e := math.Frexp(x)
	if m < math.Sqrt2/2 {
		m, e = m*2, e-1
	}
	// ln m = 2 (z + z^3/3 + z^5/5 + ...) with z = (m-1)/(m+1)
	z := wide{m - 1, 0}.over(wide{m, 0}.plus(wide{1, 0}))
	square := z.times(z)
	sum := wide{}
	for n := 45.0; n > 0; n -= 2 {
		sum = sum.times(square).plus(wide{1, 0}.over(wide{n, 0}))
	}
	sum = sum.times(z).times(wide{2, 0})
	return wide{0.6931471805599453, 2.3190468138462996e-17}.times(wide{float64(e), 0}).plus(sum)
}
