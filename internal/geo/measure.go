package geo

import (
	"math"
	"slices"
)

func quickBoxes(list []Box) {
	slices.SortFunc(list, func(a, b Box) int {
		if a.MinX < b.MinX {
			return -1
		} else if a.MinX > b.MinX {
			return 1
		}
		return 0
	})
}

// planeRing returns the area of a ring, positive if it is counterclockwise.
func planeRing(ring []Point) float64 {
	sum := 0.0
	for i := 1; i < len(ring); i++ {
		p, q := ring[i-1], ring[i]
		sum += (p.X + q.X) * (p.Y - q.Y)
	}
	return -sum / 2
}

func (s *Space) signedArea(ring []Point) float64 {
	if s.Geographic {
		return s.ringArea(ring)
	}
	return planeRing(ring)
}

// Area returns the area of a polygon or multipolygon.
func (s *Space) Area(g *Geometry) float64 {
	sum := 0.0
	g.Leaves(func(l Geometry) {
		if l.Type != Polygon {
			return
		}
		for i, r := range l.Rings {
			if a := math.Abs(s.signedArea(r)); i == 0 {
				sum += a
			} else {
				sum -= a
			}
		}
	})
	return sum
}

// Length returns the length of lines.
func (s *Space) Length(g *Geometry) float64 {
	sum := 0.0
	g.Leaves(func(l Geometry) {
		if l.Type == LineString {
			sum += s.lineLength(l.Points)
		}
	})
	return sum
}

func (s *Space) lineLength(list []Point) float64 {
	sum := 0.0
	for i := 1; i < len(list); i++ {
		sum += s.Distance(list[i-1], list[i])
	}
	return sum
}

// Centroid returns the centre of the members of g with the highest dimension.
func Centroid(g *Geometry) (Point, bool) {
	d := g.Dimension()
	if d < 0 {
		return Point{}, false
	}
	var origin Point
	found := false
	var sum Point
	weight := 0.0
	// Everything is relative to the first point, which keeps the precision of small
	// shapes far away from the origin.
	add := func(p Point, w float64) {
		sum.X += p.X * w
		sum.Y += p.Y * w
		weight += w
	}
	rel := func(p Point) Point { return Point{p.X - origin.X, p.Y - origin.Y} }
	line := func(list []Point) {
		for i := 1; i < len(list); i++ {
			p, q := rel(list[i-1]), rel(list[i])
			add(Point{(p.X + q.X) / 2, (p.Y + q.Y) / 2}, length(p.X-q.X, p.Y-q.Y))
		}
	}
	g.Leaves(func(l Geometry) {
		if l.Dimension() != d {
			return
		}
		if !found {
			found = true
			if d == 2 {
				origin = l.Rings[0][0]
			} else {
				origin = l.Points[0]
			}
		}
		switch d {
		case 0:
			add(rel(l.Points[0]), 1)
		case 1:
			line(l.Points)
		case 2:
			for n, r := range l.Rings {
				sign := 1.0
				if planeRing(r) < 0 == (n == 0) {
					sign = -1
				}
				for i := 1; i < len(r); i++ {
					p, q := rel(r[i-1]), rel(r[i])
					a := sign * (p.X*q.Y - q.X*p.Y)
					add(Point{(p.X + q.X) / 3, (p.Y + q.Y) / 3}, a)
				}
			}
		}
	})
	if weight == 0 { // no length or area: lines, then points
		sum, weight = Point{}, 0
		n := 0
		g.Leaves(func(l Geometry) {
			if l.Dimension() != d {
				return
			}
			if d == 2 {
				line(l.Rings[0])
			}
			n++
		})
		if weight == 0 {
			return origin, true
		}
	}
	return Point{origin.X + sum.X/weight, origin.Y + sum.Y/weight}, true
}

// cross returns twice the area of the triangle a, b, c, positive if it is
// counterclockwise, and 0 if the rounding errors could be as large as that.
func cross(a, b, c Point) float64 {
	dx, dy, px, py := b.X-a.X, b.Y-a.Y, c.X-a.X, c.Y-a.Y
	v := dx*py - dy*px
	if math.Abs(v) <= 0x1p-52*max(math.Abs(dx), math.Abs(dy), math.Abs(px), math.Abs(py), 1) {
		return 0
	}
	return v
}

// Hull returns the convex hull of g.
func Hull(g *Geometry) Geometry {
	list := make([]Point, 0, g.NumPoints())
	g.Each(func(p *Point) { list = append(list, *p) })
	slices.SortFunc(list, func(a, b Point) int {
		switch {
		case a.X < b.X || a.X == b.X && a.Y < b.Y:
			return -1
		case a == b:
			return 0
		}
		return 1
	})
	list = slices.Compact(list)
	if len(list) == 1 {
		return NewPoint(list[0])
	}
	var hull []Point
	chain := func(start int, p Point) {
		for len(hull) >= start+2 && cross(hull[len(hull)-2], hull[len(hull)-1], p) <= 0 {
			hull = hull[:len(hull)-1]
		}
		hull = append(hull, p)
	}
	for _, p := range list {
		chain(0, p)
	}
	start := len(hull) - 1
	for i := len(list) - 2; i >= 0; i-- {
		chain(start, list[i])
	}
	if len(hull) <= 3 {
		return Geometry{Type: LineString, Points: []Point{list[0], list[len(list)-1]}}
	}
	return Geometry{Type: Polygon, Rings: [][]Point{hull}}
}

// BoxGeometry returns a box as a polygon, or as a line or point if it has no area.
func BoxGeometry(b Box) Geometry {
	lo, hi := Point{b.MinX, b.MinY}, Point{b.MaxX, b.MaxY}
	switch {
	case lo == hi:
		return NewPoint(lo)
	case lo.X == hi.X || lo.Y == hi.Y:
		return Geometry{Type: LineString, Points: []Point{lo, hi}}
	}
	return Geometry{Type: Polygon, Rings: [][]Point{{lo, {hi.X, lo.Y}, hi, {lo.X, hi.Y}, lo}}}
}

// segmentDistance returns the distance of p from the segment a-b.
func segmentDistance(p, a, b Point) float64 {
	dx, dy := b.X-a.X, b.Y-a.Y
	px, py := p.X-a.X, p.Y-a.Y
	c1 := px*dx + py*dy
	if c1 <= 0 {
		return length(px, py)
	}
	c2 := dx*dx + dy*dy
	if c2 <= c1 {
		return length(p.X-b.X, p.Y-b.Y)
	}
	t := c1 / c2
	return length(p.X-(a.X+t*dx), p.Y-(a.Y+t*dy))
}

// squareDistance returns the square of the distance of p from the segment a-b.
func squareDistance(p, a, b Point) float64 {
	dx, dy := b.X-a.X, b.Y-a.Y
	px, py := p.X-a.X, p.Y-a.Y
	c1, c2 := px*dx+py*dy, dx*dx+dy*dy
	if c1 >= c2 {
		px, py = p.X-b.X, p.Y-b.Y
	} else if c1 > 0 {
		t := c1 / c2
		px, py = p.X-(a.X+t*dx), p.Y-(a.Y+t*dy)
	}
	return px*px + py*py
}

// Simplify leaves out points that are not farther than limit from the simpler line, by
// the algorithm of Douglas and Peucker. ok is false if nothing is left.
// With still, rings keep their direction and first point, as in MariaDB.
func Simplify(g *Geometry, limit float64, still bool) (Geometry, bool) {
	out := Geometry{Type: g.Type}
	switch g.Type {
	case PointType, MultiPoint:
		return *g, true
	case LineString:
		out.Points = simplifyLine(g.Points, limit)
		if len(out.Points) == 2 && out.Points[0] == out.Points[1] {
			return out, false
		}
	case MultiLineString:
		for _, r := range g.Rings {
			if l := simplifyLine(r, limit); len(l) > 2 || l[0] != l[1] {
				out.Rings = append(out.Rings, l)
			}
		}
		return out, len(out.Rings) > 0
	case Polygon:
		for i, r := range g.Rings {
			var ring []Point
			if still {
				ring = simplifyLine(r, limit)
			} else {
				ring = simplifyRing(r, limit, i == 0)
			}
			if len(ring) < 4 || planeRing(ring) == 0 {
				if i == 0 {
					return out, false
				}
				continue
			}
			out.Rings = append(out.Rings, ring)
		}
	default:
		for i := range g.Parts {
			if p, ok := Simplify(&g.Parts[i], limit, still); ok {
				out.Parts = append(out.Parts, p)
			}
		}
		return out, len(out.Parts) > 0
	}
	return out, true
}

func simplifyLine(list []Point, limit float64) []Point {
	keep := make([]bool, len(list))
	keep[0], keep[len(list)-1] = true, true
	type span struct{ from, to int }
	stack := []span{{0, len(list) - 1}}
	for len(stack) > 0 {
		s := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		far, at := limit*limit, -1
		for i := s.from + 1; i < s.to; i++ {
			if d := squareDistance(list[i], list[s.from], list[s.to]); d > far {
				far, at = d, i
			}
		}
		if at >= 0 {
			keep[at] = true
			stack = append(stack, span{s.from, at}, span{at, s.to})
		}
	}
	var out []Point
	for i, k := range keep {
		if k {
			out = append(out, list[i])
		}
	}
	return out
}

// simplifyRing starts at the point that is the farthest away from the first one, as this
// is part of the result in most cases, and tries others if nothing is left, as
// Boost.Geometry does.
func simplifyRing(ring []Point, limit float64, outer bool) []Point {
	r := slices.Clone(ring)
	if planeRing(r) < 0 == outer {
		slices.Reverse(r)
	}
	n := len(r) - 1
	want := sign(planeRing(r))
	around := 0.0
	for i := range n {
		around += length(r[i+1].X-r[i].X, r[i+1].Y-r[i].Y)
	}
	at := 0
	tried := map[int]bool{}
	for i := range 4 {
		switch size := len(r); i { // other sides of the ring
		case 1, 3:
			at = (at + size/4) % size
		case 2:
			at = (at + size/8) % size
		}
		far, from := -1.0, r[at]
		for i, p := range r {
			dx, dy := p.X-from.X, p.Y-from.Y
			if d := dx*dx + dy*dy; d > far {
				far, at = d, i
			}
		}
		if tried[at] {
			continue
		}
		tried[at] = true
		start := at % n
		out := simplifyLine(append(append(slices.Clone(r[start:n]), r[:start]...), r[start]), limit)
		if sign(planeRing(out)) == want {
			return out
		}
		if around < 3*limit {
			break
		}
	}
	return nil
}

// Hausdorff returns the largest distance of a point of a to the nearest point of b. Lists
// of lines are compared line by line.
func (s *Space) Hausdorff(a, b *Geometry) float64 {
	far := 0.0
	if a.Type == MultiPoint && b.Type == PointType || a.Type == MultiLineString && b.Type == LineString {
		a, b = b, a
	}
	if a.Type == MultiPoint || b.Type == MultiPoint {
		return s.hausdorff(a.Points, b.Points)
	}
	a.Leaves(func(x Geometry) {
		b.Leaves(func(y Geometry) { far = max(far, s.hausdorff(x.Points, y.Points)) })
	})
	return far
}

func (s *Space) hausdorff(a, b []Point) float64 {
	far := 0.0
	for _, p := range a {
		best := math.Inf(1)
		for _, q := range b {
			if best = min(best, s.Distance(p, q)); best <= far {
				break
			}
		}
		far = max(far, best)
	}
	return far
}

// Frechet returns the discrete Fréchet distance of two lines.
func (s *Space) Frechet(a, b []Point) float64 {
	row := make([]float64, len(b))
	for i, p := range a {
		diagonal := 0.0
		for j, q := range b {
			d := s.Distance(p, q)
			up := row[j]
			switch {
			case i == 0 && j == 0:
				row[j] = d
			case i == 0:
				row[j] = max(row[j-1], d)
			case j == 0:
				row[j] = max(up, d)
			default:
				row[j] = max(min(up, row[j-1], diagonal), d)
			}
			diagonal = up
		}
	}
	return row[len(row)-1]
}

// Along returns the points of a line at the distances from its start that next gives,
// until it returns a negative number.
func (s *Space) Along(line []Point, next func() float64) (out []Point) {
	done := 0.0
	want := next()
	for i := 1; i < len(line) && want >= 0; i++ {
		a, b := line[i-1], line[i]
		length := s.Distance(a, b)
		for want >= 0 && (want <= done+length || i == len(line)-1) {
			out = append(out, s.between(a, b, want-done, length))
			want = next()
		}
		done += length
	}
	return out
}

func (s *Space) between(a, b Point, d, length float64) Point {
	switch {
	case d <= 0 || length == 0:
		return a
	case d >= length:
		return b
	case !s.Geographic:
		t := d / length
		return Point{a.X + (b.X-a.X)*t, a.Y + (b.Y-a.Y)*t}
	}
	exact, azi, _ := s.inverse(a, b)
	p, _ := s.direct(a, azi, exact*(d/length))
	return p
}

// length is the length of the vector (x, y), calculated as in MySQL and MariaDB; math.Hypot can differ in the last digit.
func length(x, y float64) float64 {
	if s := x*x + y*y; s > 1e-280 && s < 1e300 {
		return math.Sqrt(s)
	}
	return math.Hypot(x, y)
}
