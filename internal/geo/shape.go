package geo

import (
	"math"
	"slices"
	"sync"
	"sync/atomic"
)

// Shape is a geometry with what makes it fast to compare with others. It can be used by
// several goroutines at once.
type Shape struct {
	*Space
	G     Geometry
	Box   Box
	Empty bool
	Dim   int // of the largest member, -1 if it is empty

	once  sync.Once
	areas []*area
	lines []*edges
	ends  map[Point]int // how many lines end at a point
	dots  []Point
}

// NewShape returns the shape of g.
func (s *Space) NewShape(g Geometry) *Shape {
	sh := &Shape{Space: s, G: g, Dim: g.Dimension()}
	b, ok := s.BoxOf(&g)
	sh.Box, sh.Empty = b, !ok
	return sh
}

// place is where a point is relative to a shape.
type place uint8

const (
	outside place = iota
	border
	inside
)

// area is a polygon.
type area struct {
	box   Box
	rings []*edges
	poles []poles
}

// poles tells which poles are inside a ring.
type poles struct{ north, south bool }

// edges are the segments of a line or ring, sorted into strips by their x. In geographic
// systems the x of the ends are those of the way that the segment takes, which can be
// beyond 180 degrees.
type edges struct {
	*Space
	list   []edge
	lo     float64
	width  float64 // of a strip, 0 if there is one strip only
	starts []int32
	index  []int32
	box    Box
}

type edge struct {
	a, b Point
	azi  atomic.Uint64 // direction of the geodesic at a in degrees, 0 if not known yet
}

const fewEdges = 16

func (s *Space) newEdges(list []Point, box Box) *edges {
	e := &edges{Space: s, list: make([]edge, len(list)-1), lo: box.MinX, box: box}
	full := 4 * s.quarter
	for i := range e.list {
		a, b := list[i], list[i+1]
		if s.Geographic {
			d := s.turn(a.X, b.X)
			west := a.X + min(d, 0)
			for west < box.MinX-1e-12 {
				west += full
				a.X += full
			}
			for west >= box.MinX+full {
				west -= full
				a.X -= full
			}
			b.X = a.X + d
		}
		e.list[i].a, e.list[i].b = a, b
	}
	if len(e.list) <= fewEdges || box.MaxX <= box.MinX {
		return e
	}
	n := min(len(e.list), 1<<14)
	e.width = (box.MaxX - box.MinX) / float64(n)
	counts := make([]int32, n+1)
	each := func(f func(strip int, i int32)) {
		for i := range e.list {
			g := &e.list[i]
			from, to := e.strip(min(g.a.X, g.b.X)), e.strip(max(g.a.X, g.b.X))
			for k := from; k <= to; k++ {
				f(k, int32(i))
			}
		}
	}
	each(func(k int, _ int32) { counts[k+1]++ })
	for k := range n {
		counts[k+1] += counts[k]
	}
	e.index = make([]int32, counts[n])
	next := append([]int32(nil), counts...)
	each(func(k int, i int32) {
		e.index[next[k]] = i
		next[k]++
	})
	e.starts = counts
	return e
}

func (e *edges) strip(x float64) int {
	return min(max(int((x-e.lo)/e.width), 0), len(e.list)-1, 1<<14-1)
}

// at calls f for the segments that may have the given x, until f returns false.
func (e *edges) at(x float64, f func(*edge) bool) {
	if e.width == 0 {
		for i := range e.list {
			if !f(&e.list[i]) {
				return
			}
		}
		return
	}
	k := e.strip(x)
	for _, i := range e.index[e.starts[k]:e.starts[k+1]] {
		if !f(&e.list[i]) {
			return
		}
	}
}

// moved returns x as it is within the edges.
func (e *edges) moved(x float64) float64 {
	if e.Geographic {
		full := 4 * e.quarter
		if x < e.lo {
			x += full
		} else if x >= e.lo+full {
			x -= full
		}
	}
	return x
}

// side tells where the segment is as seen from p, whose x is within that of the segment:
// 1 north of it, -1 south of it, 0 on it.
func (s *Space) side(e *edge, p Point) int {
	a, b := e.a, e.b
	if !s.Geographic {
		c := cross(a, b, p)
		if c == 0 {
			return 0
		}
		if c > 0 == (b.X > a.X) {
			return -1
		}
		return 1
	}
	d := b.X - a.X
	if math.Abs(d) >= 2*s.quarter { // over a pole
		if a.Y+b.Y >= 0 {
			return 1
		}
		return -1
	}
	if a.Y == 0 && b.Y == 0 {
		return sign(-p.Y)
	}
	// The great circle on the auxiliary sphere is close enough for most points.
	const steep = 1.4 // radians of latitude from which on this is not used
	lat1, lat2, lat := a.Y*s.Unit, b.Y*s.Unit, p.Y*s.Unit
	if math.Abs(lat1) < steep && math.Abs(lat2) < steep && math.Abs(lat) < steep && math.Abs(d*s.Unit) < 2.5 {
		t1, t2 := math.Tan(lat1), math.Tan(lat2)
		length := math.Abs(d * s.Unit)
		t := (t1*math.Sin((b.X-p.X)*s.Unit) + t2*math.Sin((p.X-a.X)*s.Unit)) / math.Sin(d*s.Unit)
		slope := math.Abs(t2-t1) + math.Abs(t)*length
		if diff := t - math.Tan(lat); math.Abs(diff) > 1e-12+6*s.F*slope*(1+length) {
			return sign(diff)
		}
	}
	x := s.offTrack(e, p)
	if math.Abs(x) <= onLine {
		return 0
	}
	if x > 0 == (d > 0) {
		return 1
	}
	return -1
}

// onLine is the distance in metres below which a point is on a geodesic: about the
// precision of the coordinates.
const onLine = 2e-8

func sign(x float64) int {
	switch {
	case x > 0:
		return 1
	case x < 0:
		return -1
	}
	return 0
}

// offTrack returns how far p is to the right of a geodesic.
func (s *Space) offTrack(e *edge, p Point) float64 {
	azi := math.Float64frombits(e.azi.Load())
	if azi == 0 {
		if _, azi, _ = s.inverse(e.a, e.b); azi == 0 {
			azi = 360
		}
		e.azi.Store(math.Float64bits(azi))
	}
	dist, to, _ := s.inverse(e.a, p)
	return s.A * math.Asin(math.Sin(dist/s.A)*math.Sin((to-azi)*degree))
}

// on reports whether p, whose x is within that of the segment, is on it.
func (s *Space) on(e *edge, p Point) bool {
	if e.a.X == e.b.X || near(e.a.X, e.b.X) {
		return p.Y >= min(e.a.Y, e.b.Y) && p.Y <= max(e.a.Y, e.b.Y) && (e.a.X == p.X || near(e.a.X, p.X))
	}
	if !s.Geographic && (p.Y < min(e.a.Y, e.b.Y) || p.Y > max(e.a.Y, e.b.Y)) {
		return false
	}
	return s.side(e, p) == 0
}

func between(x, a, b float64) bool {
	return a <= x && x <= b || b <= x && x <= a
}

func same(a, b Point) bool {
	return a == b || near(a.X, b.X) && near(a.Y, b.Y)
}

// locate returns where p is in relation to a ring.
func (e *edges) locate(p Point, poles poles) place {
	p.X = e.moved(p.X)
	odd, on := poles.north, false
	if p.X > e.box.MaxX || p.X < e.box.MinX || p.Y > e.box.MaxY || p.Y < e.box.MinY {
		return outside
	}
	full := 4 * e.quarter
	test := func(s *edge) bool {
		q := p
		if e.Geographic && !between(q.X, s.a.X, s.b.X) {
			q.X += full
		}
		if !between(q.X, s.a.X, s.b.X) {
			return true
		}
		if same(q, s.a) || same(q, s.b) {
			on = true
			return false
		}
		if s.a.X == s.b.X {
			if between(q.Y, s.a.Y, s.b.Y) {
				on = true
			}
			return !on
		}
		switch e.side(s, q) {
		case 0:
			on = true
			return false
		case 1:
			if q.X < max(s.a.X, s.b.X) { // each end counts for one of the neighbours
				odd = !odd
			}
		}
		return true
	}
	if e.Geographic && (p.Y == e.quarter || p.Y == -e.quarter) {
		// All longitudes are the same place.
		for i := range e.list {
			if e.list[i].a.Y == p.Y {
				return border
			}
		}
		odd = p.Y > 0 && poles.north || p.Y < 0 && poles.south
	} else if e.at(p.X, test); on {
		return border
	}
	if odd {
		return inside
	}
	return outside
}

func (a *area) locate(p Point) place {
	for i, r := range a.rings {
		w := r.locate(p, a.poles[i])
		switch {
		case w == border:
			return border
		case i == 0 && w == outside:
			return outside
		case i > 0 && w == inside:
			return outside
		}
	}
	return inside
}

func (sh *Shape) init() {
	sh.once.Do(func() {
		s := sh.Space
		sh.G.Leaves(func(l Geometry) {
			switch l.Type {
			case PointType:
				sh.dots = append(sh.dots, l.Points[0])
			case LineString:
				b := s.lineBox(l.Points)
				sh.lines = append(sh.lines, s.newEdges(l.Points, b))
				if sh.ends == nil {
					sh.ends = map[Point]int{}
				}
				sh.ends[l.Points[0]]++
				sh.ends[l.Points[len(l.Points)-1]]++
			case Polygon:
				a := &area{}
				for i, r := range l.Rings {
					b := s.lineBox(r)
					var in poles
					if s.Geographic {
						in = s.polesIn(r)
						b = s.polygonBox(r)
					}
					if i == 0 {
						a.box = b
					}
					a.rings = append(a.rings, s.newEdges(r, b))
					a.poles = append(a.poles, in)
				}
				sh.areas = append(sh.areas, a)
			}
		})
	})
}

func (s *Space) lineBox(list []Point) Box {
	if s.Geographic {
		return s.pathBox(list)
	}
	b := noBox
	for _, p := range list {
		b.add(p)
	}
	return b
}

// locate returns where p is in relation to the shape. A point of a collection that is on one
// of its lines or polygons does not count.
func (sh *Shape) locate(p Point) place {
	if sh.Empty || !sh.Overlap(sh.Box, Box{p.X, p.Y, p.X, p.Y}) {
		return outside
	}
	sh.init()
	at := sh.locateLarge(p)
	if at == outside && slices.ContainsFunc(sh.dots, func(d Point) bool { return same(d, p) }) {
		return inside
	}
	return at
}

// single tells whether there are points that are not on lines or polygons of the shape.
func (sh *Shape) single() bool {
	sh.init()
	return slices.ContainsFunc(sh.dots, func(d Point) bool { return sh.locateLarge(d) == outside })
}

// locateLarge is locate without the points of the shape.
func (sh *Shape) locateLarge(p Point) place {
	at := Box{p.X, p.Y, p.X, p.Y}
	if sh.Empty || !sh.Overlap(sh.Box, at) {
		return outside
	}
	sh.init()
	found := outside
	for _, a := range sh.areas {
		if len(sh.areas) > 1 && !sh.Overlap(a.box, at) {
			continue
		}
		if w := a.locate(p); w == inside {
			return inside
		} else if w == border {
			found = border
		}
	}
	for _, l := range sh.lines {
		if !l.has(p) {
			continue
		}
		if sh.ends[p]%2 == 1 {
			if found == outside {
				found = border
			}
			continue
		}
		return inside
	}
	return found
}

// has reports whether p is on one of the edges.
func (e *edges) has(p Point) bool {
	if p.Y < e.box.MinY || p.Y > e.box.MaxY {
		return false
	}
	p.X = e.moved(p.X)
	found := false
	e.at(p.X, func(s *edge) bool {
		q := p
		if e.Geographic && !between(q.X, s.a.X, s.b.X) {
			q.X += 4 * e.quarter
		}
		found = between(q.X, s.a.X, s.b.X) && (same(q, s.a) || same(q, s.b) || e.on(s, q))
		return !found
	})
	return found
}
