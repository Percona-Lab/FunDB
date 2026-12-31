package geo

import "sort"

// This file is about the lines in the results of set operations. They stay as they are,
// also where they cross each other or themselves, except that they are cut where the
// other geometry says so.

// cutter tells which parts of lines are in some areas or on some lines.
type cutter struct {
	areas *Shape
	edges map[[2]Point]bool // of the lines and areas
	all   []*edges
}

// plane returns the lines and polygons of sh on the plane.
func (m *mapping) plane(sh, other *Shape) (lines [][]Point, areas []Geometry) {
	points := other.touching(sh.Box)
	sh.G.Leaves(func(l Geometry) {
		switch l.Type {
		case LineString:
			lines = append(lines, m.path(l.Points, points))
		case Polygon:
			g := Geometry{Type: Polygon}
			for _, r := range l.Rings {
				g.Rings = append(g.Rings, m.path(r, points))
			}
			areas = append(areas, g)
		}
	})
	return lines, areas
}

func newCutter(areas []Geometry, lines [][]Point) *cutter {
	c := &cutter{edges: map[[2]Point]bool{}}
	add := func(list []Point) {
		if len(list) < 2 {
			return
		}
		c.all = append(c.all, Plane.newEdges(list, Plane.lineBox(list)))
		for i := 1; i < len(list); i++ {
			c.edges[[2]Point{list[i-1], list[i]}] = true
			c.edges[[2]Point{list[i], list[i-1]}] = true
		}
	}
	for _, l := range lines {
		add(l)
	}
	for _, a := range areas {
		for _, r := range a.Rings {
			add(r)
		}
	}
	if len(areas) > 0 {
		c.areas = Plane.NewShape(Geometry{Type: MultiPolygon, Parts: areas})
	}
	return c
}

// crossings returns the points where the segment p-q crosses others, in its direction.
func (c *cutter) crossings(p, q Point) []Point {
	type hit struct {
		at float64
		p  Point
	}
	var hits []hit
	lo, hi := Point{min(p.X, q.X), min(p.Y, q.Y)}, Point{max(p.X, q.X), max(p.Y, q.Y)}
	for _, e := range c.all {
		if e.box.MinX > hi.X || e.box.MaxX < lo.X || e.box.MinY > hi.Y || e.box.MaxY < lo.Y {
			continue
		}
		for i := range e.list {
			a, b := e.list[i].a, e.list[i].b
			if min(a.X, b.X) > hi.X || max(a.X, b.X) < lo.X || min(a.Y, b.Y) > hi.Y || max(a.Y, b.Y) < lo.Y {
				continue
			}
			d1, d2 := cross(a, b, p), cross(a, b, q)
			d3, d4 := cross(p, q, a), cross(p, q, b)
			if d1 > 0 == (d2 > 0) || d1 == 0 || d2 == 0 || d3 > 0 && d4 > 0 || d3 < 0 && d4 < 0 {
				continue
			}
			t := d1 / (d1 - d2)
			hits = append(hits, hit{t, Point{p.X + (q.X-p.X)*t, p.Y + (q.Y-p.Y)*t}})
		}
	}
	sort.Slice(hits, func(i, j int) bool { return hits[i].at < hits[j].at })
	var out []Point
	last := p
	for _, h := range hits {
		if !same(h.p, last) && !same(h.p, q) {
			out = append(out, h.p)
			last = h.p
		}
	}
	return out
}

// has reports whether a segment that crosses nothing is in the areas or on the lines.
func (c *cutter) has(p, q Point) bool {
	if c.edges[[2]Point{p, q}] {
		return true
	}
	return c.areas != nil && c.areas.locate(Point{(p.X + q.X) / 2, (p.Y + q.Y) / 2}) == inside
}

// parts appends those parts of a line to out that c has, or those that it does not have.
func (c *cutter) parts(out [][]Point, line []Point, has bool) [][]Point {
	var part []Point
	end := func() {
		if len(part) > 1 {
			out = append(out, part)
		}
		part = nil
	}
	for i := 1; i < len(line); i++ {
		p := line[i-1]
		for _, q := range append(c.crossings(p, line[i]), line[i]) {
			if c.has(p, q) != has {
				end()
			} else {
				if part == nil {
					part = []Point{p}
				}
				part = append(part, q)
			}
			p = q
		}
	}
	end()
	return out
}

// cut returns the lines of the result of an operation.
func (m *mapping) cut(op Operation, a, b *Shape) []Geometry {
	la, aa := m.plane(a, b)
	lb, ab := m.plane(b, a)
	both := append(append([]Geometry(nil), aa...), ab...)
	var out [][]Point
	keep := func(lines [][]Point, areas []Geometry, others [][]Point, has bool) {
		c := newCutter(areas, others)
		for _, l := range lines {
			out = c.parts(out, l, has)
		}
	}
	switch op {
	case Union:
		keep(la, both, nil, false)
		keep(lb, both, la, false)
	case Intersection:
		keep(la, ab, lb, true)
		if len(aa) > 0 {
			first := newCutter(nil, la)
			c := newCutter(aa, nil)
			for _, l := range lb {
				for _, p := range c.parts(nil, l, true) {
					out = first.parts(out, p, false)
				}
			}
		}
	case Difference, SymmetricDifference:
		keep(la, both, lb, false)
		if op == SymmetricDifference {
			keep(lb, both, la, false)
		}
	}
	var list []Geometry
	for _, l := range out {
		if l = m.originals(l); len(l) > 1 {
			list = append(list, Geometry{Type: LineString, Points: l})
		}
	}
	return list
}
