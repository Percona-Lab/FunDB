package geo

import (
	"math"
	"sort"

	"github.com/peterstace/simplefeatures/geom"
)

// Budget is asked before calculations with many points. It gets about how many bytes they
// need, and an error ends them. It is also called from time to time while they run. nil
// allows everything.
type Budget func(bytes int64) error

// Refused is an error of a Budget.
type Refused struct{ Err error }

func (r *Refused) Error() string { return r.Err.Error() }

const (
	smallShape = 300 // points that need nothing worth to ask for
	// Bytes for each point and each crossing, as measured, garbage included.
	perPoint, perCrossing = 1000, 2100
	stepsToAsk            = 1 << 22
)

func (b Budget) ask(points int, each float64) error {
	if b == nil {
		return nil
	}
	if err := b(int64(float64(points) * each)); err != nil {
		return &Refused{err}
	}
	return nil
}

// allow asks for what a set operation on the shapes needs. What counts, besides their
// points, is how often their lines cross, because each crossing is a point of the result.
func (b Budget) allow(shapes ...geom.Geometry) error {
	return b.allowed(smallShape, perPoint, perCrossing, shapes...)
}

// relate asks for what it takes to compare two shapes.
func (b Budget) relate(x, y geom.Geometry) error {
	return b.allowed(10*smallShape, perPoint/3, perCrossing/3, x, y)
}

func (b Budget) allowed(small int, point, crossing float64, shapes ...geom.Geometry) error {
	if b == nil {
		return nil
	}
	type segment struct{ lo, hi, p, q Point }
	var list []segment
	add := func(l geom.LineString) {
		seq := l.Coordinates()
		for i := 1; i < seq.Length(); i++ {
			p, q := Point(seq.GetXY(i-1)), Point(seq.GetXY(i))
			list = append(list, segment{Point{min(p.X, q.X), min(p.Y, q.Y)}, Point{max(p.X, q.X), max(p.Y, q.Y)}, p, q})
		}
	}
	for _, g := range shapes {
		for _, part := range g.Dump() {
			switch part.Type() {
			case geom.TypeLineString:
				add(part.MustAsLineString())
			case geom.TypePolygon:
				for _, r := range part.MustAsPolygon().DumpRings() {
					add(r)
				}
			}
		}
	}
	if len(list) < small {
		return nil
	}
	sort.Slice(list, func(i, j int) bool { return list[i].lo.X < list[j].lo.X })
	n, asked, steps := 0, len(list), 0
	ask := func() error { return b.ask(1, float64(len(list))*point+float64(n)*crossing) }
	for i := range list {
		s := &list[i]
		for j := i + 1; j < len(list) && list[j].lo.X <= s.hi.X; j++ {
			if steps++; steps == stepsToAsk || n > 2*asked {
				if err := ask(); err != nil {
					return err
				}
				steps, asked = 0, max(n, asked)
			}
			o := &list[j]
			if o.lo.Y > s.hi.Y || o.hi.Y < s.lo.Y {
				continue
			}
			if cross(s.p, s.q, o.p) > 0 != (cross(s.p, s.q, o.q) > 0) && cross(o.p, o.q, s.p) > 0 != (cross(o.p, o.q, s.q) > 0) {
				n++
			}
		}
	}
	return ask()
}

// unite returns the union of shapes. Those next to each other in the list are best also
// near each other.
func (b Budget) unite(parts []geom.Geometry) (geom.Geometry, error) {
	for len(parts) > 1 {
		half := make([]geom.Geometry, 0, (len(parts)+1)/2)
		for i := 0; i < len(parts); i += 2 {
			if i+1 == len(parts) {
				half = append(half, parts[i])
				break
			}
			if err := b.allow(parts[i], parts[i+1]); err != nil {
				return geom.Geometry{}, err
			}
			u, err := geom.Union(parts[i], parts[i+1])
			if err != nil {
				return u, ErrData
			}
			half = append(half, u)
		}
		parts = half
	}
	return parts[0], nil
}

// A long line is cut into pieces for its buffer if many of its points are close to each
// other, as where somebody stood still while recording a track: one calculation for all
// of it needs time and memory by the square of how many these are.
const (
	longLine  = 200 // points
	pieceSize = 50
	crowd     = 50 // points near each other from which on pieces are faster, as measured
	lookAt    = 200
	// So many bytes for each point, times the square of crowded, and from how many on
	// pieces are better too.
	crowdBytes, crowdMost = 50, 64 << 20
)

// crowded returns about how many points of a line are nearer than d to one of them. Many
// at one place count more than a few everywhere.
func crowded(line []Point, d float64) float64 {
	step := max(len(line)/lookAt, 1)
	sum, looks := 0.0, 0.0
	for i := 0; i < len(line); i += step {
		near := 0.0
		for _, p := range line {
			if x, y := p.X-line[i].X, p.Y-line[i].Y; x*x+y*y < d*d {
				near++
			}
		}
		sum += near * near
		looks++
	}
	return math.Sqrt(sum / looks)
}

// pieces returns the parts of a long line, which overlap by a segment, so that each corner
// is inside of one. The ends of a ring overlap as well.
func pieces(line []Point) (out [][]Point) {
	n := len(line)
	for i := 0; i < n-2; i += pieceSize {
		out = append(out, line[i:min(i+pieceSize+2, n)])
	}
	if line[0] == line[n-1] {
		out = append(out, []Point{line[n-2], line[0], line[1]})
	}
	return out
}

// withoutRepeats returns a line without points that are the same as the one before.
func withoutRepeats(line []Point) []Point {
	out := line[:0:0]
	for i, p := range line {
		if i == 0 || p != line[i-1] {
			out = append(out, p)
		}
	}
	if len(out) == 1 {
		out = append(out, out[0])
	}
	return out
}
