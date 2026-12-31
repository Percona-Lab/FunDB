package geo

import (
	"cmp"
	"slices"

	"github.com/peterstace/simplefeatures/geom"
)

// Reverse turns the order of the points of all lines and rings around.
func (g *Geometry) Reverse() {
	if g.Type == LineString {
		reverse(g.Points)
	}
	for _, r := range g.Rings {
		reverse(r)
	}
	for i := range g.Parts {
		g.Parts[i].Reverse()
	}
}

// Counterclockwise tells the direction of a ring.
func (s *Space) Counterclockwise(ring []Point) bool {
	return s.signedArea(ring) != 0 && s.signedArea(ring) < 0 == s.Geographic
}

// Orient makes the outer rings of g counterclockwise and the inner ones clockwise.
func (s *Space) Orient(g *Geometry) {
	if g.Type == Polygon {
		for i, r := range g.Rings {
			if s.Counterclockwise(r) != (i == 0) {
				reverse(r)
			}
		}
	}
	for i := range g.Parts {
		s.Orient(&g.Parts[i])
	}
}

// Clockwise gives rings the order that they have in results of MariaDB: the outer ones are
// clockwise, and begin at the lowest point that is the farthest to the left.
func Clockwise(g *Geometry) {
	Plane.Orient(g)
	g.each(func(r []Point) {
		reverse(r)
		at := 0
		for i, p := range r {
			if p.Y < r[at].Y || p.Y == r[at].Y && p.X < r[at].X {
				at = i
			}
		}
		n := len(r) - 1
		turned := append(append(slices.Clone(r[at:n]), r[:at]...), r[at])
		copy(r, turned)
	})
}

// each calls f for the rings of polygons.
func (g *Geometry) each(f func([]Point)) {
	if g.Type == Polygon {
		for _, r := range g.Rings {
			f(r)
		}
	}
	for i := range g.Parts {
		g.Parts[i].each(f)
	}
}

// Boundary returns the ends of lines and the rings of polygons, as MariaDB does it.
func Boundary(g *Geometry) Geometry {
	var dots []Point
	var lines [][]Point
	g.Leaves(func(x Geometry) {
		switch x.Type {
		case LineString:
			dots = append(dots, x.Points[0], x.Points[len(x.Points)-1])
		case Polygon:
			lines = append(lines, x.Rings...)
		}
	})
	slices.SortStableFunc(dots, func(a, b Point) int { return cmp.Or(cmp.Compare(a.X, b.X), cmp.Compare(a.Y, b.Y)) })
	var parts []Geometry
	if len(dots) > 0 {
		parts = append(parts, Geometry{Type: MultiPoint, Points: dots})
	}
	switch len(lines) {
	case 0:
	case 1:
		parts = append(parts, Geometry{Type: LineString, Points: lines[0]})
	default:
		parts = append(parts, Geometry{Type: MultiLineString, Rings: lines})
	}
	if len(parts) == 1 {
		return parts[0]
	}
	return Geometry{Type: Collection, Parts: parts}
}

// OnSurface returns a point inside the polygons of a shape. ok is false if it has none.
func OnSurface(sh *Shape) (p Point, ok bool) {
	if sh.Dim < 2 {
		return p, false
	}
	m, err := newMap(sh, sh)
	if err != nil {
		return p, false
	}
	xy, ok := m.shape(sh, sh).PointOnSurface().XY()
	if !ok {
		return p, false
	}
	return m.origin(Point{xy.X, xy.Y}), true
}

// Matches tells whether the relation of a and b in the model DE-9IM matches a pattern.
func Matches(a, b *Shape, pattern string, budget Budget) (bool, error) {
	m, err := newMap(a, b)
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
	yes, err := geom.RelateMatches(matrix, pattern)
	if err != nil {
		return false, ErrData
	}
	return yes, nil
}
