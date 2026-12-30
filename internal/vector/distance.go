// Package vector has the mathematics of vector search: distances, a compression of
// vectors to one bit for each dimension from which distances can be estimated, and the
// division of vectors into clusters.
package vector

import (
	"encoding/binary"
	"math"
)

// Dot returns the inner product of two vectors of the same length.
func Dot(a, b []float32) (s float32) {
	b = b[:len(a)]
	if n := len(a) &^ 7; fast && n > 0 {
		s = dot32(&a[0], &b[0], n)
		a, b = a[n:], b[n:]
	}
	for i, x := range a {
		s += x * b[i]
	}
	return s
}

// Square returns the square of the Euclidean distance.
func Square(a, b []float32) (s float32) {
	b = b[:len(a)]
	if n := len(a) &^ 7; fast && n > 0 {
		s = square32(&a[0], &b[0], n)
		a, b = a[n:], b[n:]
	}
	for i, x := range a {
		d := x - b[i]
		s += d * d
	}
	return s
}

// Sums are what exact distances between two vectors a and b are made of.
type Sums struct{ AB, AA, BB, Square float64 }

// SumsOf computes them in double precision for vectors as they are stored: 4 bytes for
// each number, the lowest first. Both have the same length.
func SumsOf(a, b string) (s Sums) {
	var out [4]float64
	n := len(a) / 4
	at := 0
	if at = n &^ 3; fast && at > 0 {
		sums64(bytesOf(a), bytesOf(b), at, &out)
	} else {
		at = 0
	}
	s = Sums{out[0], out[1], out[2], out[3]}
	for i := at; i < n; i++ {
		x, y := float64(element(a, i)), float64(element(b, i))
		s.AB += x * y
		s.AA += x * x
		s.BB += y * y
		s.Square += (x - y) * (x - y)
	}
	return s
}

// Cosine returns 1 minus the cosine of the angle, and false if a vector is zero.
func (s Sums) Cosine() (float64, bool) {
	if s.AA == 0 || s.BB == 0 {
		return 0, false
	}
	return 1 - max(-1, min(1, s.AB/math.Sqrt(s.AA*s.BB))), true
}

// Manhattan returns the sum of the differences.
func Manhattan(a, b string) (s float64) {
	for i := range len(a) / 4 {
		s += math.Abs(float64(element(a, i)) - float64(element(b, i)))
	}
	return s
}

func element(s string, i int) float32 {
	return math.Float32frombits(uint32(s[4*i]) | uint32(s[4*i+1])<<8 | uint32(s[4*i+2])<<16 | uint32(s[4*i+3])<<24)
}

// Decode returns the numbers of a stored vector.
func Decode(s string) []float32 {
	out := make([]float32, len(s)/4)
	for i := range out {
		out[i] = element(s, i)
	}
	return out
}

// Append appends v as it is stored.
func Append(b []byte, v []float32) []byte {
	for _, x := range v {
		b = binary.LittleEndian.AppendUint32(b, math.Float32bits(x))
	}
	return b
}
