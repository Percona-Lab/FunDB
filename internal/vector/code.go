package vector

import (
	"encoding/binary"
	"math"
	"math/bits"
	"math/rand/v2"
	"unsafe"
)

func bytesOf(s string) *byte { return unsafe.StringData(s) }

// The compression is RaBitQ (arxiv.org/abs/2405.12497). All vectors are turned by the
// same random rotation first. A code has the sign of each number of the vector's
// difference to the centre of its cluster, and two numbers that correct the estimate. The
// error of an estimate falls with the number of bits, and its bound is known.

// smallest is how many bits a code has at least. Vectors of fewer dimensions are turned in
// a space of that many, which makes estimates more precise.
const smallest = 256

// Rotation turns vectors.
type Rotation struct {
	dims  int
	size  int // of the results, a multiple of 64
	part  int // the largest power of 2 up to size
	signs [rounds][]float32
	scale float32
}

const rounds = 4

// NewRotation returns the same rotation for the same number of dimensions.
func NewRotation(dims int) *Rotation {
	r := &Rotation{dims: dims, size: (max(dims, smallest) + 63) / 64 * 64}
	r.part = 1 << (bits.Len(uint(r.size)) - 1)
	r.scale = float32(1 / math.Sqrt(float64(r.part)))
	random := rand.New(rand.NewPCG(uint64(dims), 0x46756e4442))
	for i := range r.signs {
		r.signs[i] = make([]float32, r.size)
		for j := range r.signs[i] {
			r.signs[i][j] = float32(1 - 2*int(random.Uint32()&1))
		}
	}
	return r
}

// Size returns the length of turned vectors.
func (r *Rotation) Size() int { return r.size }

// Turn returns v, rotated. That keeps distances. Each round changes signs and applies a
// Hadamard transform to as many numbers as that needs, at one end or the other.
func (r *Rotation) Turn(v []float32) []float32 {
	out := make([]float32, r.size)
	copy(out, v)
	for i, signs := range r.signs {
		for j := range out {
			out[j] *= signs[j]
		}
		part := out[:r.part]
		if i%2 == 1 {
			part = out[r.size-r.part:]
		}
		hadamard(part)
		for j := range part {
			part[j] *= r.scale
		}
	}
	return out
}

func hadamard(v []float32) {
	n := len(v)
	for h := 1; h < n; h *= 2 {
		for i := 0; i < n; i += 2 * h {
			a, b := v[i:i+h], v[i+h:i+2*h]
			b = b[:len(a)]
			for j, x := range a {
				y := b[j]
				a[j], b[j] = x+y, x-y
			}
		}
	}
}

// Normalize gives v the length 1, unless it is zero.
func Normalize(v []float32) {
	s := 0.0
	for _, x := range v {
		s += float64(x) * float64(x)
	}
	if s > 0 {
		f := float32(1 / math.Sqrt(s))
		for i := range v {
			v[i] *= f
		}
	}
}

// header is the size of what a code has before its bits.
const header = 8

// CodeSize returns the length of codes.
func (r *Rotation) CodeSize() int { return header + r.size/8 }

// Encode returns the code of a turned vector in a cluster, whose centre is nil if it is zero.
func Encode(v, centre []float32) []byte {
	out := make([]byte, header+len(v)/8)
	sum, square := 0.0, 0.0
	for i := 0; i < len(v); i += 64 {
		word := uint64(0)
		for j := range 64 {
			d := v[i+j]
			if centre != nil {
				d -= centre[i+j]
			}
			if d > 0 {
				word |= 1 << j
			}
			sum += math.Abs(float64(d))
			square += float64(d) * float64(d)
		}
		binary.LittleEndian.PutUint64(out[header+i/8:], word)
	}
	// distance to the centre, and what turns the sum over the signs into a product
	r, f := math.Sqrt(square), 0.0
	if sum > 0 {
		f = 2 * square / sum
	}
	binary.LittleEndian.PutUint32(out, math.Float32bits(float32(r)))
	binary.LittleEndian.PutUint32(out[4:], math.Float32bits(float32(f)))
	return out
}

// Radius returns the distance of a vector to the centre of its cluster.
func Radius(code []byte) float32 { return math.Float32frombits(binary.LittleEndian.Uint32(code)) }

// Query estimates distances of the vectors in a cluster to another vector.
type Query struct {
	square     float64 // of the distance to the centre
	low, step  float64
	sum        float64
	planes     [4][]uint64 // bits of the numbers, rounded to 0 to 15
	confidence float64
}

// bounds is how many standard deviations or so the bounds of an estimate are away. It is
// the value from the paper, with which hardly any distance is out of bounds.
const bounds = 1.9

// Prepare is for a turned vector and the centre of a cluster, nil if that is zero. It uses
// the memory of q again.
func (q *Query) Prepare(v, centre []float32) {
	words := len(v) / 64
	for i := range q.planes {
		if len(q.planes[i]) != words {
			q.planes[i] = make([]uint64, words)
		}
	}
	low, high := math.Inf(1), math.Inf(-1)
	q.square, q.sum = 0, 0
	at := func(i int) float64 {
		if centre == nil {
			return float64(v[i])
		}
		return float64(v[i] - centre[i])
	}
	for i := range v {
		d := at(i)
		low, high = min(low, d), max(high, d)
		q.square += d * d
		q.sum += d
	}
	q.low, q.step = low, (high-low)/15
	q.confidence = 2 * bounds * math.Sqrt(q.square/float64(len(v)-1))
	scale := 0.0
	if q.step > 0 {
		scale = 1 / q.step
	}
	for w := range words {
		var p [4]uint64
		for j := range 64 {
			n := uint64((at(w*64+j)-low)*scale + 0.5)
			p[0] |= (n & 1) << j
			p[1] |= (n >> 1 & 1) << j
			p[2] |= (n >> 2 & 1) << j
			p[3] |= (n >> 3 & 1) << j
		}
		for i := range p {
			q.planes[i][w] = p[i]
		}
	}
}

// Centre returns the square of the distance to the centre.
func (q *Query) Centre() float64 { return q.square }

// Estimate returns the square of the distance to the vector with that code, and by how much
// it can be too large.
func (q *Query) Estimate(code []byte) (square, margin float64) {
	r := float64(math.Float32frombits(binary.LittleEndian.Uint32(code)))
	f := float64(math.Float32frombits(binary.LittleEndian.Uint32(code[4:])))
	word := code[header:]
	p0 := q.planes[0]
	p1, p2, p3 := q.planes[1][:len(p0)], q.planes[2][:len(p0)], q.planes[3][:len(p0)]
	ones, n := 0, 0
	for i, a := range p0 {
		w := binary.LittleEndian.Uint64(word[8*i:])
		ones += bits.OnesCount64(w)
		n += bits.OnesCount64(w&a) + bits.OnesCount64(w&p1[i])<<1 + bits.OnesCount64(w&p2[i])<<2 + bits.OnesCount64(w&p3[i])<<3
	}
	product := 2*(q.step*float64(n)+q.low*float64(ones)) - q.sum
	square = r*r + q.square - f*product
	// The cosine between the difference and its code tells how good that is: f is
	// 2r / (cosine * sqrt(bits)).
	if f > 0 {
		size := float64(64 * len(p0))
		c := 2 * r / (f * math.Sqrt(size))
		margin = q.confidence * r * math.Sqrt(max(0, 1-c*c)) / c
	}
	return square, margin
}
