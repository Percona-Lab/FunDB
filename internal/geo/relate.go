package geo

import (
	"errors"
	"math"
	"slices"
	"sort"

	"github.com/peterstace/simplefeatures/geom"
)

// Relation is one of the relations of the OGC between two geometries.
type Relation uint8

const (
	Intersects Relation = iota
	Disjoint
	Contains
	Within
	Covers
	CoveredBy
	Equals
	Touches
	Crosses
	Overlaps
)

// ErrLarge says that shapes are too large for what they are asked for: they do not fit
// into one map without cuts.
var ErrLarge = errors.New("geometries that reach around the earth")

// swapped returns the relation of b to a that is the same as r of a to b.
func (r Relation) swapped() Relation {
	switch r {
	case Contains:
		return Within
	case Within:
		return Contains
	case Covers:
		return CoveredBy
	case CoveredBy:
		return Covers
	}
	return r
}

// Defined tells whether a relation has an answer for a and b; MySQL returns NULL if not.
func Defined(r Relation, a, b *Shape) bool {
	if r == Equals {
		return true
	}
	if a.Empty || b.Empty {
		return false
	}
	switch r {
	case Touches:
		// Points have no boundary that another shape could touch. MySQL gives no answer
		// either for a point and a collection that has points of its own.
		points := func(s *Shape) bool { return s.G.Type == PointType || s.G.Type == MultiPoint }
		return !(onlyPoints(&a.G) && onlyPoints(&b.G)) && !(points(a) && b.single()) && !(points(b) && a.single())
	case Crosses:
		return a.Dim < 2 && b.Dim > 0
	case Overlaps:
		return a.Dim == b.Dim
	}
	return true
}

// Relate tells whether a has the relation r to b.
func Relate(r Relation, a, b *Shape, budget Budget) (bool, error) {
	if a.Empty || b.Empty {
		return r == Equals && a.Empty && b.Empty || r == Disjoint, nil
	}
	s := a.Space
	if !s.Overlap(a.Box, b.Box) {
		return r == Disjoint, nil
	}
	switch {
	case r == Equals && (a.Dim != b.Dim || !s.sameBox(a.Box, b.Box)):
		return false, nil
	case r == Contains && (a.Dim < b.Dim || !s.Covers(grown(a.Box), b.Box)):
		return false, nil
	case r == Within && (a.Dim > b.Dim || !s.Covers(grown(b.Box), a.Box)):
		return false, nil
	}
	if onlyPoints(&a.G) {
		return pointsRelate(r, a, b), nil
	}
	if onlyPoints(&b.G) {
		return pointsRelate(r.swapped(), b, a), nil
	}
	return shapesRelate(r, a, b, budget)
}

func (s *Space) sameBox(a, b Box) bool {
	return s.Covers(grown(a), b) && s.Covers(grown(b), a)
}

// grown allows for rounding errors.
func grown(b Box) Box {
	const e = 0x1p-46
	dx, dy := e*max(math.Abs(b.MinX), math.Abs(b.MaxX), 1), e*max(math.Abs(b.MinY), math.Abs(b.MaxY), 1)
	return Box{b.MinX - dx, b.MinY - dy, b.MaxX + dx, b.MaxY + dy}
}

func onlyPoints(g *Geometry) bool {
	if g.Type == Collection {
		for i := range g.Parts {
			if !onlyPoints(&g.Parts[i]) {
				return false
			}
		}
		return true
	}
	return g.Type == PointType || g.Type == MultiPoint
}

// pointsRelate does it for points a.
func pointsRelate(r Relation, a, b *Shape) bool {
	in, on, out := false, false, false
	look := func(p Point) bool {
		at := b.locate(p)
		if at == border && r == Within && slices.ContainsFunc(b.dots, func(d Point) bool { return same(d, p) }) {
			at = inside // as in MySQL, though it is the border if it asks for ST_Touches
		}
		switch at {
		case inside:
			in = true
		case border:
			on = true
		default:
			out = true
		}
		return r != Intersects && r != Disjoint || !in && !on
	}
	if a.G.Type == PointType {
		look(a.G.Points[0])
	} else {
		a.init()
		for _, p := range a.dots {
			if !look(p) {
				break
			}
		}
	}
	switch r {
	case Intersects:
		return in || on
	case Disjoint:
		return !in && !on
	case Within:
		return in && !out
	case CoveredBy:
		return !out
	case Touches:
		return on && !in
	case Crosses:
		return in && out
	case Contains, Covers, Equals, Overlaps:
		if b.Dim > 0 {
			return false
		}
		in2, out2 := false, false
		b.init()
		for _, p := range b.dots {
			if a.locate(p) == inside {
				in2 = true
			} else {
				out2 = true
			}
		}
		switch r {
		case Equals:
			return in && !out && in2 && !out2
		case Overlaps:
			return in && out && out2
		}
		return in2 && !out2
	}
	return false
}

// matrixOf tells whether a DE-9IM matrix fulfils r for two dimensions.
func matrixOf(r Relation, m string, da, db int) bool {
	t := func(i int) bool { return m[i] != 'F' }
	touch := t(0) || t(1) || t(3) || t(4)
	switch r {
	case Intersects:
		return touch
	case Disjoint:
		return !touch
	case Contains:
		return t(0) && !t(6) && !t(7)
	case Within:
		return t(0) && !t(2) && !t(5)
	case Covers:
		return touch && !t(6) && !t(7)
	case CoveredBy:
		return touch && !t(2) && !t(5)
	case Equals:
		return t(0) && !t(2) && !t(5) && !t(6) && !t(7)
	case Touches:
		return !t(0) && touch
	case Crosses:
		switch {
		case da < db:
			return t(0) && t(2)
		case da > db:
			return t(0) && t(6)
		}
		return m[0] == '0'
	case Overlaps:
		if da == 1 {
			return m[0] == '1' && t(2) && t(6)
		}
		return t(0) && t(2) && t(6)
	}
	return false
}

func shapesRelate(r Relation, a, b *Shape, budget Budget) (bool, error) {
	// One point of a shape often says enough.
	switch r {
	case Intersects, Disjoint:
		if a.meets(b) || b.meets(a) {
			return r == Intersects, nil
		}
	case Within, CoveredBy:
		if a.leaves(b) {
			return false, nil
		}
	case Contains, Covers:
		if b.leaves(a) {
			return false, nil
		}
	}
	da, db := a.Dim, b.Dim
	m, err := newMap(a, b)
	left, right := -1, -1
	if err == ErrLarge {
		// Members that are far from the other shape make no difference, except that they
		// are outside of it.
		if a, left = a.near(b.Box); !a.Empty {
			b, right = b.near(a.Box)
		}
		if a.Empty || b.Empty {
			return r == Disjoint, nil
		}
		if m, err = newMap(a, b); err == ErrLarge && (r == Intersects || r == Disjoint) {
			yes, err := pairsMeet(a, b, budget)
			return yes == (r == Intersects), err
		}
	}
	if err != nil {
		return false, err
	}
	x, y := m.shape(a, b), m.shape(b, a)
	if err := budget.relate(x, y); err != nil {
		return false, err
	}
	matrix, err := geom.Relate(x, y)
	if err != nil {
		return false, ErrData
	}
	far := []byte(matrix)
	if left >= 0 {
		far[2] = byte('0' + left)
	}
	if right >= 0 {
		far[6] = byte('0' + right)
	}
	return matrixOf(r, string(far), da, db), nil
}

// near returns sh without the members that have nothing in common with a box, and the
// largest dimension of those, or -1.
func (sh *Shape) near(b Box) (*Shape, int) {
	gone := -1
	var trim func(g Geometry) Geometry
	keep := func(g Geometry) bool {
		x, ok := sh.BoxOf(&g)
		if ok && sh.Overlap(x, b) {
			return true
		}
		gone = max(gone, g.Dimension())
		return false
	}
	trim = func(g Geometry) Geometry {
		out := Geometry{Type: g.Type}
		switch g.Type {
		case MultiPoint:
			for i := range g.Points {
				if keep(Geometry{Type: PointType, Points: g.Points[i : i+1 : i+1]}) {
					out.Points = append(out.Points, g.Points[i])
				}
			}
		case MultiLineString:
			for _, r := range g.Rings {
				if keep(Geometry{Type: LineString, Points: r}) {
					out.Rings = append(out.Rings, r)
				}
			}
		case MultiPolygon, Collection:
			for _, p := range g.Parts {
				if keep(p) {
					out.Parts = append(out.Parts, trim(p))
				}
			}
		default:
			return g
		}
		return out
	}
	small := trim(sh.G)
	if gone < 0 {
		return sh, gone
	}
	return sh.NewShape(small), gone
}

// pairsMeet tells whether a member of a and one of b have a point in common.
func pairsMeet(a, b *Shape, budget Budget) (bool, error) {
	var left, right []*Shape
	a.G.Leaves(func(g Geometry) { left = append(left, a.NewShape(g)) })
	b.G.Leaves(func(g Geometry) { right = append(right, b.NewShape(g)) })
	if len(left)*len(right) == 1 {
		return false, ErrLarge
	}
	for _, x := range left {
		for _, y := range right {
			if ok, err := Relate(Intersects, x, y, budget); ok || err != nil {
				return ok, err
			}
		}
	}
	return false, nil
}

// firsts calls f for one point of each member until it returns true.
func (sh *Shape) firsts(f func(Point) bool) (found bool) {
	sh.G.Leaves(func(l Geometry) {
		if !found {
			if l.Type == Polygon {
				found = f(l.Rings[0][0])
			} else {
				found = f(l.Points[0])
			}
		}
	})
	return found
}

// meets reports whether one of a few points of sh is in b.
func (sh *Shape) meets(b *Shape) bool {
	return sh.firsts(func(p Point) bool { return b.locate(p) != outside })
}

// leaves reports whether one of a few points of sh is not in b.
func (sh *Shape) leaves(b *Shape) bool {
	return sh.firsts(func(p Point) bool { return b.locate(p) == outside })
}

// mapping draws two shapes on one plane, on which geodesics are nearly straight lines.
type mapping struct {
	*Space
	to    func(Point) Point
	from  func(Point) Point
	real  map[Point]Point // the points of the shapes by those on the plane
	extra map[Point]bool  // points that were added to edges
	step  float64         // longest part of an edge in metres
}

// newMap returns the mapping for two shapes. For plane systems it changes nothing.
func newMap(a, b *Shape) (*mapping, error) {
	m := &mapping{Space: a.Space}
	if !a.Geographic {
		m.to = func(p Point) Point { return p }
		m.from = m.to
		return m, nil
	}
	m.real, m.extra = map[Point]Point{}, map[Point]bool{}
	m.step = 20000
	s := a.Space
	// A gnomonic projection of the auxiliary sphere around the middle.
	unit := func(p Point) [3]float64 {
		lat := math.Atan((1 - s.F) * math.Tan(p.Y*s.Unit))
		if math.Abs(p.Y) == s.quarter {
			lat = p.Y * s.Unit
		}
		sinLon, cosLon := math.Sincos(p.X * s.Unit)
		sinLat, cosLat := math.Sincos(lat)
		return [3]float64{cosLat * cosLon, cosLat * sinLon, sinLat}
	}
	var sum [3]float64
	each := func(f func(Point)) {
		for _, sh := range []*Shape{a, b} {
			sh.G.Each(func(p *Point) { f(*p) })
		}
	}
	each(func(p Point) {
		v := unit(p)
		for i := range sum {
			sum[i] += v[i]
		}
	})
	length := math.Sqrt(sum[0]*sum[0] + sum[1]*sum[1] + sum[2]*sum[2])
	least := 0.0
	if length > 1e-9 {
		least = 1
		for i := range sum {
			sum[i] /= length
		}
		each(func(p Point) {
			v := unit(p)
			least = min(least, v[0]*sum[0]+v[1]*sum[1]+v[2]*sum[2])
		})
	}
	if least < 0.1 {
		return m, m.flat(a, b)
	}
	// Two directions that are at right angles to the middle.
	east := [3]float64{-sum[1], sum[0], 0}
	if h := math.Hypot(sum[0], sum[1]); h > 1e-9 {
		east[0] /= h
		east[1] /= h
	} else {
		east = [3]float64{1, 0, 0}
	}
	north := [3]float64{sum[1]*east[2] - sum[2]*east[1], sum[2]*east[0] - sum[0]*east[2], sum[0]*east[1] - sum[1]*east[0]}
	dot := func(a, b [3]float64) float64 { return a[0]*b[0] + a[1]*b[1] + a[2]*b[2] }
	m.to = func(p Point) Point {
		v := unit(p)
		c := dot(v, sum)
		return Point{s.A * dot(v, east) / c, s.A * dot(v, north) / c}
	}
	m.from = func(p Point) Point {
		x, y := p.X/s.A, p.Y/s.A
		var v [3]float64
		for i := range v {
			v[i] = sum[i] + x*east[i] + y*north[i]
		}
		lat := math.Atan2(v[2], math.Hypot(v[0], v[1]))
		lat = math.Atan(math.Tan(lat) / (1 - s.F))
		return Point{s.normal(math.Atan2(v[1], v[0]) / s.Unit), lat / s.Unit}
	}
	return m, nil
}

// flat uses longitude and latitude as the plane, which is possible if the shapes neither
// have a pole inside nor reach around the earth.
func (m *mapping) flat(a, b *Shape) error {
	s := m.Space
	box := s.joinBoxes([]Box{a.Box, b.Box})
	full := 4 * s.quarter
	if box.MaxX-box.MinX >= full || box.MinY == -s.quarter || box.MaxY == s.quarter {
		return ErrLarge
	}
	m.to = func(p Point) Point {
		if p.X < box.MinX-1e-9 {
			p.X += full
		}
		return p
	}
	m.from = func(p Point) Point {
		p.X = s.normal(p.X)
		return p
	}
	return nil
}

func (m *mapping) point(p Point) Point {
	if !m.Geographic {
		return p
	}
	q := m.to(p)
	if _, ok := m.real[q]; !ok {
		m.real[q] = p
	}
	delete(m.extra, q)
	return q
}

// path returns the points of a line on the plane: with those of the other shape that are
// on it, so that both shapes have the same edges there, and in geographic systems with
// more points where an edge is long.
func (m *mapping) path(list, touching []Point) []Point {
	out := make([]Point, 0, len(list))
	out = append(out, m.point(list[0]))
	add := func(p Point) {
		if q := m.point(p); q != out[len(out)-1] {
			out = append(out, q)
		}
	}
	for i := 1; i < len(list); i++ {
		a, b := list[i-1], list[i]
		if same(a, b) {
			continue
		}
		last := a
		for _, p := range m.onEdge(a, b, touching) {
			out = m.fill(out, last, p)
			add(p)
			last = p
		}
		out = m.fill(out, last, b)
		if i == len(list)-1 && b == list[0] {
			out = append(out, out[0])
		} else {
			add(b)
		}
	}
	if len(out) == 1 {
		out = append(out, out[0])
	}
	return out
}

// onEdge returns those of points that are on the segment a-b, in its direction.
func (m *mapping) onEdge(a, b Point, points []Point) []Point {
	if len(points) == 0 {
		return nil
	}
	s := m.Space
	e := edge{a: a, b: b}
	lo, hi := min(a.X, b.X), max(a.X, b.X)
	full := 0.0
	if s.Geographic {
		full = 4 * s.quarter
		e.b.X = a.X + s.turn(a.X, b.X)
		lo, hi = min(a.X, e.b.X), max(a.X, e.b.X)
	}
	pad := 0x1p-50 * max(math.Abs(lo), math.Abs(hi), 1)
	lo, hi = lo-pad, hi+pad
	type hit struct {
		p Point
		d float64
	}
	var hits []hit
	look := func(x float64) {
		// points are sorted by x
		from := sort.Search(len(points), func(i int) bool { return points[i].X+x >= lo })
		for _, p := range points[from:] {
			if p.X+x > hi {
				break
			}
			q := Point{p.X + x, p.Y}
			if same(q, a) || same(q, e.b) || !s.on(&e, q) {
				continue
			}
			hits = append(hits, hit{p, math.Hypot(q.X-a.X, q.Y-a.Y)})
		}
	}
	look(0)
	if full > 0 {
		if hi > full/2 {
			look(full)
		}
		if lo < -full/2 {
			look(-full)
		}
	}
	sort.Slice(hits, func(i, j int) bool { return hits[i].d < hits[j].d })
	out := make([]Point, len(hits))
	for i, h := range hits {
		out[i] = h.p
	}
	return out
}

// fill adds points between a and b.
func (m *mapping) fill(out []Point, a, b Point) []Point {
	if !m.Geographic {
		return out
	}
	back := a.X > b.X || a.X == b.X && a.Y > b.Y
	if back { // the same points in both directions
		a, b = b, a
	}
	length, azi, _ := m.inverse(a, b)
	n := int(min(length/m.step, 2000))
	if n == 0 {
		return out
	}
	from := len(out)
	for i := 1; i <= n; i++ {
		p, _ := m.direct(a, azi, length*float64(i)/float64(n+1))
		q := m.to(p)
		if _, ok := m.real[q]; !ok {
			m.real[q] = p
			m.extra[q] = true
		}
		out = append(out, q)
	}
	if back {
		for i, j := from, len(out)-1; i < j; i, j = i+1, j-1 {
			out[i], out[j] = out[j], out[i]
		}
	}
	return out
}

// touching returns the points of sh within a box, sorted by x.
func (sh *Shape) touching(b Box) []Point {
	b = grown(b)
	var out []Point
	sh.G.Each(func(p *Point) {
		if sh.Overlap(b, Box{p.X, p.Y, p.X, p.Y}) {
			out = append(out, *p)
		}
	})
	sort.Slice(out, func(i, j int) bool { return out[i].X < out[j].X || out[i].X == out[j].X && out[i].Y < out[j].Y })
	n := 0
	for i, p := range out {
		if i == 0 || p != out[n-1] {
			out[n] = p
			n++
		}
	}
	return out[:n]
}

// shape returns sh on the plane, with the points of other that are on its edges.
func (m *mapping) shape(sh, other *Shape) geom.Geometry {
	var points []Point
	if other != nil {
		points = other.touching(sh.Box)
	}
	return m.geometry(&sh.G, points)
}

func sequence(list []Point) geom.Sequence {
	f := make([]float64, 0, 2*len(list))
	for _, p := range list {
		f = append(f, p.X, p.Y)
	}
	return geom.NewSequence(f, geom.DimXY)
}

func (m *mapping) geometry(g *Geometry, points []Point) geom.Geometry {
	line := func(list []Point) geom.LineString { return geom.NewLineString(sequence(m.path(list, points))) }
	polygon := func(rings [][]Point) geom.Polygon {
		out := make([]geom.LineString, len(rings))
		for i, r := range rings {
			out[i] = line(r)
		}
		return geom.NewPolygon(out)
	}
	point := func(p Point) geom.Point {
		q := m.point(p)
		return geom.NewPointXY(q.X, q.Y)
	}
	switch g.Type {
	case PointType:
		return point(g.Points[0]).AsGeometry()
	case LineString:
		return line(g.Points).AsGeometry()
	case Polygon:
		return polygon(g.Rings).AsGeometry()
	case MultiPoint:
		out := make([]geom.Point, len(g.Points))
		for i, p := range g.Points {
			out[i] = point(p)
		}
		return geom.NewMultiPoint(out).AsGeometry()
	case MultiLineString:
		out := make([]geom.LineString, len(g.Rings))
		for i, r := range g.Rings {
			out[i] = line(r)
		}
		return geom.NewMultiLineString(out).AsGeometry()
	case MultiPolygon:
		out := make([]geom.Polygon, len(g.Parts))
		for i := range g.Parts {
			out[i] = polygon(g.Parts[i].Rings)
		}
		return geom.NewMultiPolygon(out).AsGeometry()
	}
	out := make([]geom.Geometry, len(g.Parts))
	for i := range g.Parts {
		out[i] = m.geometry(&g.Parts[i], points)
	}
	return geom.NewGeometryCollection(out).AsGeometry()
}
