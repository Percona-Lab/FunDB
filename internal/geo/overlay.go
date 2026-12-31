package geo

import (
	"bytes"
	"fmt"
	"math"
	"sort"

	"github.com/peterstace/simplefeatures/geom"
)

// Operation is a set operation on two geometries.
type Operation uint8

const (
	Union Operation = iota
	Intersection
	Difference
	SymmetricDifference
)

var operations = [...]func(a, b geom.Geometry) (geom.Geometry, error){geom.Union, geom.Intersection, geom.Difference, geom.SymmetricDifference}

// Combine returns the result of a set operation.
func Combine(op Operation, a, b *Shape, budget Budget) (Geometry, error) {
	nothing := Geometry{Type: Collection}
	switch {
	case a.Empty && b.Empty:
		return nothing, nil
	case a.Empty && op == Difference, op == Intersection && (a.Empty || b.Empty || !a.Overlap(a.Box, b.Box)):
		return nothing, nil
	}
	m, err := newMap(a, b)
	if err != nil {
		return nothing, err
	}
	x, y := m.shape(a, b), m.shape(b, a)
	if err := budget.allow(x, y); err != nil {
		return nothing, err
	}
	r, err := operations[op](x, y)
	if err != nil { // polygons that cross themselves
		if x, err = repaired(x); err == nil {
			if y, err = repaired(y); err == nil {
				r, err = operations[op](x, y)
			}
		}
	}
	if err != nil {
		return nothing, fmt.Errorf("%w: %w", ErrData, err)
	}
	areas, lines, dots := m.back(r)
	if len(lines) > 0 && (hasLines(&a.G) || hasLines(&b.G)) && (op != Intersection || a.Dim+b.Dim < 4) {
		lines = m.cut(op, a, b)
	}
	if !m.Geographic {
		t := newTidier(a, b)
		t.all(areas)
		t.all(lines)
	}
	return Join(append(append(areas, lines...), dots...)), nil
}

// tidier removes points in the middle of straight lines that the shapes did not have, and
// which are there only because something else touched the line.
type tidier struct {
	known map[Point]bool
	tiny  float64 // which is nothing in comparison with the coordinates
}

func newTidier(shapes ...*Shape) *tidier {
	t := &tidier{known: map[Point]bool{}}
	for _, sh := range shapes {
		sh.G.Each(func(p *Point) {
			t.known[*p] = true
			t.tiny = max(t.tiny, math.Abs(p.X)*1e-15, math.Abs(p.Y)*1e-15)
		})
	}
	return t
}

func (t *tidier) all(list []Geometry) {
	for i := range list {
		if g := &list[i]; g.Type == LineString {
			g.Points = t.line(g.Points)
		} else {
			for i, r := range g.Rings {
				g.Rings[i] = t.line(r)
			}
		}
	}
}

func (t *tidier) line(list []Point) []Point {
	for i := range list {
		if p := &list[i]; !t.known[*p] {
			if math.Abs(p.X) < t.tiny {
				p.X = 0
			}
			if math.Abs(p.Y) < t.tiny {
				p.Y = 0
			}
		}
	}
	n := len(list)
	ring := n > 1 && list[0] == list[n-1]
	if ring && !t.known[list[0]] { // begin at a point that stays
		for i, p := range list {
			if t.known[p] {
				list = append(append(append([]Point(nil), list[i:]...), list[1:i]...), p)
				break
			}
		}
	}
	out := list[:0:0]
	for i, p := range list {
		if i > 0 && i < n-1 && !t.known[p] {
			a, b := out[len(out)-1], list[i+1]
			u, v := Point{p.X - a.X, p.Y - a.Y}, Point{b.X - p.X, b.Y - p.Y}
			if cross, dot := u.X*v.Y-u.Y*v.X, u.X*v.X+u.Y*v.Y; dot > 0 && math.Abs(cross) < 1e-12*dot {
				continue
			}
		}
		out = append(out, p)
	}
	if ring && len(out) < 4 {
		return list
	}
	return out
}

func hasLines(g *Geometry) bool {
	for i := range g.Parts {
		if hasLines(&g.Parts[i]) {
			return true
		}
	}
	return g.Type == LineString || g.Type == MultiLineString
}

// repaired returns g with polygons that are valid.
func repaired(g geom.Geometry) (geom.Geometry, error) {
	switch g.Type() {
	case geom.TypePolygon, geom.TypeMultiPolygon:
		return geom.Buffer(g, 0)
	case geom.TypeGeometryCollection:
		var out []geom.Geometry
		for _, p := range g.Dump() {
			p, err := repaired(p)
			if err != nil {
				return p, err
			}
			out = append(out, p)
		}
		return geom.NewGeometryCollection(out).AsGeometry(), nil
	}
	return g, nil
}

// back takes a result from the plane.
func (m *mapping) back(r geom.Geometry) (areas, lines, dots []Geometry) {
	for _, p := range r.Dump() {
		switch p.Type() {
		case geom.TypePoint:
			if xy, ok := p.MustAsPoint().XY(); ok {
				dots = append(dots, NewPoint(m.origin(Point(xy))))
			}
		case geom.TypeLineString:
			if l := m.line(p.MustAsLineString()); len(l) >= 2 {
				lines = append(lines, Geometry{Type: LineString, Points: l})
			}
		case geom.TypePolygon:
			g := Geometry{Type: Polygon}
			for i, r := range p.MustAsPolygon().DumpRings() {
				ring := m.line(r)
				if len(ring) < 4 {
					if i == 0 {
						break
					}
					continue
				}
				if m.clockwise(ring) == (i == 0) {
					reverse(ring)
				}
				g.Rings = append(g.Rings, ring)
			}
			if len(g.Rings) > 0 {
				areas = append(areas, g)
			}
		}
	}
	return areas, lines, dots
}

func (m *mapping) clockwise(ring []Point) bool {
	if !m.Geographic {
		return planeRing(ring) < 0
	}
	on := make([]Point, len(ring))
	for i, p := range ring {
		on[i] = m.to(p)
	}
	return planeRing(on) < 0
}

func reverse(list []Point) {
	for i, j := 0, len(list)-1; i < j; i, j = i+1, j-1 {
		list[i], list[j] = list[j], list[i]
	}
}

func (m *mapping) origin(q Point) Point {
	if p, ok := m.real[q]; ok {
		return p
	}
	return m.from(q)
}

func (m *mapping) line(l geom.LineString) []Point {
	seq := l.Coordinates()
	var list []Point
	for i := range seq.Length() {
		list = append(list, Point(seq.GetXY(i)))
	}
	return m.originals(list)
}

// originals returns the points of a line of the plane without those that were added.
func (m *mapping) originals(list []Point) []Point {
	n := len(list)
	ring := n > 1 && list[0] == list[n-1]
	if ring && m.extra[list[0]] { // begin at a point that stays
		for i, p := range list {
			if !m.extra[p] {
				list = append(append(append([]Point(nil), list[i:]...), list[1:i]...), p)
				break
			}
		}
	}
	out := list[:0]
	for i, q := range list {
		if m.extra[q] && i > 0 && i < n-1 {
			continue
		}
		out = append(out, m.origin(q))
	}
	return out
}

// Valid reports whether g is valid by the rules of the OGC.
func Valid(sh *Shape) (bool, error) {
	if sh.Empty {
		return true, nil
	}
	bad := false
	sh.G.Leaves(func(l Geometry) {
		if l.Type == LineString {
			bad = bad || allSame(l.Points)
		}
	})
	if bad {
		return false, nil
	}
	if sh.Dim < 2 {
		return true, nil
	}
	m, err := newMap(sh, sh)
	if err != nil {
		return false, err
	}
	valid := true
	check := func(g *Geometry) {
		if g.Type == Polygon || g.Type == MultiPolygon {
			valid = valid && m.geometry(g, nil).Validate() == nil
		}
	}
	var walk func(g *Geometry)
	walk = func(g *Geometry) {
		if g.Type == Collection {
			for i := range g.Parts {
				walk(&g.Parts[i])
			}
			return
		}
		check(g)
	}
	walk(&sh.G)
	return valid, nil
}

func allSame(list []Point) bool {
	for _, p := range list[1:] {
		if !same(p, list[0]) {
			return false
		}
	}
	return true
}

// Simple reports whether g has no points where it touches or crosses itself.
func Simple(sh *Shape) (bool, error) {
	if sh.Empty {
		return true, nil
	}
	dots, lines := Geometry{Type: MultiPoint}, Geometry{Type: MultiLineString}
	var areas []*Shape
	bad := false
	sh.G.Leaves(func(l Geometry) {
		switch l.Type {
		case PointType:
			dots.Points = append(dots.Points, l.Points[0])
		case LineString:
			lines.Rings = append(lines.Rings, l.Points)
			bad = bad || allSame(l.Points)
		default:
			if sh.G.Type == Collection {
				areas = append(areas, sh.NewShape(l))
			}
		}
	})
	if bad {
		return false, nil
	}
	seen := map[Point]bool{}
	for _, p := range dots.Points {
		if seen[p] {
			return false, nil
		}
		seen[p] = true
	}
	// Members of a collection have no inner points in common.
	apart := func(a, b *Shape) (bool, error) {
		ok, err := Relate(Intersects, a, b, nil)
		if !ok || err != nil {
			return !ok, err
		}
		return Relate(Touches, a, b, nil)
	}
	for i, a := range areas {
		for _, p := range dots.Points {
			if a.locate(p) == inside {
				return false, nil
			}
		}
		others := areas[:i:i]
		for _, l := range lines.Rings {
			others = append(others, sh.NewShape(Geometry{Type: LineString, Points: l}))
		}
		for _, o := range others {
			if ok, err := apart(a, o); !ok {
				return false, err
			}
		}
	}
	if len(lines.Rings) == 0 {
		return true, nil
	}
	l := sh.NewShape(lines)
	for _, p := range dots.Points {
		if l.locate(p) == inside {
			return false, nil
		}
	}
	m, err := newMap(l, l)
	if err != nil {
		return false, err
	}
	simple, _ := m.shape(l, l).IsSimple()
	return simple, nil
}

// Caps, joins and points are how a buffer looks at the ends of lines, at their corners,
// and around points.
type Style struct {
	Mitre  float64 // limit for corners, 0 for round ones
	Join   int     // points of a full circle at corners
	Flat   bool    // ends
	End    int     // points of a full circle at ends
	Square bool    // around points
	Circle int     // points of a circle around a point
}

// DefaultStyle is MySQL's.
var DefaultStyle = Style{Join: 32, End: 32, Circle: 32}

// Buffer returns the area that is not farther than d from g.
func Buffer(g *Geometry, d float64, style Style, budget Budget) (Geometry, error) {
	if d == 0 {
		return *g, nil
	}
	var dots, others []Geometry
	g.Leaves(func(l Geometry) {
		if l.Type == PointType {
			dots = append(dots, l)
		} else {
			others = append(others, l)
		}
	})
	sh := Plane.NewShape(*g)
	m, _ := newMap(sh, sh)
	if err := budget.ask(len(dots)*max(style.Circle, 5), perPoint); err != nil {
		return *g, err
	}
	var parts []geom.Geometry
	nearby := func(i, j int) bool {
		p, q := dots[i].Points[0], dots[j].Points[0]
		a, b := Plane.CellOf(Box{p.X, p.Y, p.X, p.Y}), Plane.CellOf(Box{q.X, q.Y, q.X, q.Y})
		return bytes.Compare(a.Append(nil), b.Append(nil)) < 0
	}
	if len(dots) > smallShape {
		sort.Slice(dots, nearby)
	}
	for _, p := range dots {
		c := Circle(p.Points[0], d, style)
		if g.Type == PointType {
			return c, nil
		}
		parts = append(parts, m.geometry(&c, nil))
	}
	options := func(flat bool) []geom.BufferOption {
		list := []geom.BufferOption{geom.BufferQuadSegments(max(style.Join/4, 1))}
		if style.Mitre > 0 {
			list = append(list, geom.BufferJoinStyleMitre(style.Mitre))
		}
		if flat {
			list = append(list, geom.BufferEndCapFlat())
		}
		return list
	}
	around := func(l *Geometry, flat bool, near float64) (geom.Geometry, error) {
		points := 0
		l.Each(func(*Point) { points++ })
		if err := budget.ask(points, 3000+120*float64(style.Join)+crowdBytes*near*near); err != nil {
			return geom.Geometry{}, err
		}
		b, err := geom.Buffer(m.geometry(l, nil), math.Abs(d), options(flat)...)
		if err != nil {
			return b, ErrData
		}
		return b, nil
	}
	// line returns the buffer of a long line or ring.
	line := func(list []Point) (geom.Geometry, error) {
		var out []geom.Geometry
		add := func(l []Point, flat bool) error {
			b, err := around(&Geometry{Type: LineString, Points: l}, flat, 0)
			out = append(out, b)
			return err
		}
		n := len(list)
		round := !style.Flat && list[0] != list[n-1]
		if round {
			if err := add(list[:2], false); err != nil {
				return geom.Geometry{}, err
			}
		}
		for _, l := range pieces(list) {
			if err := add(l, true); err != nil {
				return geom.Geometry{}, err
			}
		}
		if round {
			if err := add(list[n-2:], false); err != nil {
				return geom.Geometry{}, err
			}
		}
		return budget.unite(out)
	}
	for _, l := range others {
		var b geom.Geometry
		var err error
		near, inPieces := 0.0, false
		for _, r := range append(l.Rings, l.Points) {
			if len(r) > longLine {
				near = max(near, crowded(r, 2*math.Abs(d)))
				inPieces = near > crowd || float64(len(r))*crowdBytes*near*near > crowdMost
			}
		}
		switch {
		case inPieces && l.Type == LineString:
			b, err = line(withoutRepeats(l.Points))
		case inPieces:
			var rings []geom.Geometry
			for _, r := range l.Rings {
				ring, err := line(withoutRepeats(r))
				if err != nil {
					return *g, err
				}
				rings = append(rings, ring)
			}
			area := m.geometry(&l, nil)
			if d > 0 {
				b, err = budget.unite(append(rings, area))
				break
			}
			if b, err = budget.unite(rings); err != nil {
				break
			}
			if err = budget.allow(area, b); err == nil {
				if b, err = geom.Difference(area, b); err != nil {
					err = ErrData
				}
			}
		case d < 0 && l.Type == LineString:
			continue
		case d < 0:
			if b, err = geom.Buffer(m.geometry(&l, nil), d, options(style.Flat)...); err != nil {
				err = ErrData
			}
		default:
			b, err = around(&l, style.Flat, near)
		}
		if err != nil {
			return *g, err
		}
		parts = append(parts, b)
	}
	if len(parts) == 0 {
		return Geometry{Type: Collection}, nil
	}
	r := parts[0]
	if len(parts) > 1 {
		var err error
		if len(parts) > smallShape {
			r, err = budget.unite(parts)
		} else if err = budget.allow(parts...); err == nil {
			if r, err = geom.UnionMany(parts); err != nil {
				err = ErrData
			}
		}
		if err != nil {
			return *g, err
		}
	}
	areas, _, _ := m.back(r)
	return Join(areas), nil
}

// Circle returns the polygon for a circle, or the square around it.
func Circle(p Point, d float64, style Style) Geometry {
	var ring []Point
	if style.Square {
		ring = []Point{{p.X - d, p.Y - d}, {p.X + d, p.Y - d}, {p.X + d, p.Y + d}, {p.X - d, p.Y + d}, {p.X - d, p.Y - d}}
		return Geometry{Type: Polygon, Rings: [][]Point{ring}}
	}
	n := max(style.Circle, 3)
	ring = make([]Point, n+1)
	step, a := 2*math.Pi/float64(n), 0.0
	for i := range n {
		sin, cos := math.Sincos(a)
		ring[n-i] = Point{p.X + d*cos, p.Y + d*sin}
		a -= step
	}
	ring[0] = ring[n]
	return Geometry{Type: Polygon, Rings: [][]Point{ring}}
}

// Around returns the circle of 32 points with the radius d metres on the ellipsoid.
func (s *Space) Around(p Point, d float64) Geometry {
	const n = 32
	ring := make([]Point, n+1)
	for i := range n {
		ring[i], _ = s.direct(p, 180-360/n*float64(i), d)
	}
	ring[n] = ring[0]
	return Geometry{Type: Polygon, Rings: [][]Point{ring}}
}
