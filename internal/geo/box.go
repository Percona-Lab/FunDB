package geo

import "math"

// Box is a bounding box. In geographic systems MaxX can be beyond 180 degrees if the box
// crosses the antimeridian; MinX is always within the usual range. An empty geometry has
// none.
type Box struct{ MinX, MinY, MaxX, MaxY float64 }

var noBox = Box{math.Inf(1), math.Inf(1), math.Inf(-1), math.Inf(-1)}

func (b *Box) add(p Point) {
	b.MinX, b.MaxX = min(b.MinX, p.X), max(b.MaxX, p.X)
	b.MinY, b.MaxY = min(b.MinY, p.Y), max(b.MaxY, p.Y)
}

func (b *Box) join(c Box) {
	b.MinX, b.MaxX = min(b.MinX, c.MinX), max(b.MaxX, c.MaxX)
	b.MinY, b.MaxY = min(b.MinY, c.MinY), max(b.MaxY, c.MaxY)
}

// planeBox returns the box of the coordinates of g.
func (g *Geometry) planeBox() Box {
	b := noBox
	g.Each(func(p *Point) { b.add(*p) })
	return b
}

// StoredBox returns the box of a stored geometry, ok is false if it is empty, no geometry or not
// on the globe.
// On a plane and for a point, that takes no more than looking at the coordinates.
func (s *Space) StoredBox(v string) (b Box, ok bool) {
	if p, ok := PointOf(v); ok {
		return Box{p.X, p.Y, p.X, p.Y}, s.has(p)
	}
	if s.Geographic {
		_, g, err := Parse(v)
		if err != nil {
			return b, false
		}
		inside := true
		g.Each(func(p *Point) { inside = inside && s.has(*p) })
		if !inside {
			return b, false
		}
		return s.BoxOf(&g)
	}
	if TypeOf(v) == Any {
		return b, false
	}
	r := wkb{s: v[4:]}
	b = noBox
	if !r.box(&b, 0) || r.s != "" || b.MinX > b.MaxX {
		return b, false
	}
	return b, true
}

// has reports whether p is a place on the globe, as all points are on a plane.
func (s *Space) has(p Point) bool {
	return !s.Geographic || p.X > -2*s.quarter && p.X <= 2*s.quarter && p.Y >= -s.quarter && p.Y <= s.quarter
}

func (r *wkb) box(b *Box, depth int) bool {
	t, ok := r.header()
	if !ok || depth > maxDepth {
		return false
	}
	line := func() bool {
		n, ok := r.count(16)
		for ; ok && n > 0; n-- {
			var p Point
			if p, ok = r.point(); ok {
				b.add(p)
			}
		}
		return ok
	}
	switch t {
	case PointType:
		p, ok := r.point()
		b.add(p)
		return ok
	case LineString:
		return line()
	}
	n, ok := r.count(4)
	for ; ok && n > 0; n-- {
		if t == Polygon {
			ok = line()
		} else {
			big := r.big
			ok = r.box(b, depth+1)
			r.big = big
		}
	}
	return ok
}

// BoxOf returns the box of g, ok is false if g is empty. In geographic systems it is that
// of the geodesics between the points, and the shorter way around the earth.
func (s *Space) BoxOf(g *Geometry) (b Box, ok bool) {
	if !s.Geographic {
		b = g.planeBox()
		return b, b.MinX <= b.MaxX
	}
	var spans []Box
	g.Leaves(func(l Geometry) {
		switch l.Type {
		case PointType:
			p := l.Points[0]
			spans = append(spans, Box{p.X, p.Y, p.X, p.Y})
		case LineString:
			spans = append(spans, s.pathBox(l.Points))
		case Polygon:
			spans = append(spans, s.polygonBox(l.Rings[0]))
		}
	})
	if len(spans) == 0 {
		return b, false
	}
	return s.joinBoxes(spans), true
}

// joinBoxes returns the box around all of list that spans the fewest longitudes.
func (s *Space) joinBoxes(list []Box) Box {
	full := 4 * s.quarter
	b := list[0]
	for _, c := range list[1:] {
		b.MinY, b.MaxY = min(b.MinY, c.MinY), max(b.MaxY, c.MaxY)
	}
	if len(list) == 1 {
		return b
	}
	sortBoxes(list)
	// The largest gap between them is what the result leaves out.
	reach := list[0].MaxX
	start, gap := 0, math.Inf(-1)
	for i := 1; i < len(list); i++ {
		if d := list[i].MinX - reach; d > gap {
			gap, start = d, i
		}
		reach = max(reach, list[i].MaxX)
	}
	if d := list[0].MinX + full - reach; d >= gap {
		gap, start = d, 0
	}
	if gap <= 0 {
		b.MinX, b.MaxX = -full/2, full/2
		return b
	}
	b.MinX, b.MaxX = list[start].MinX, math.Inf(-1)
	for i, c := range list {
		if i < start {
			c.MaxX += full
		}
		b.MaxX = max(b.MaxX, c.MaxX)
	}
	return b
}

func sortBoxes(list []Box) {
	for i := 1; i < len(list); i++ { // most are short or sorted
		if list[i].MinX < list[i-1].MinX {
			quickBoxes(list)
			return
		}
	}
}

// pathBox returns the box of a line of geodesics.
func (s *Space) pathBox(list []Point) Box {
	b := noBox
	x, widest := list[0].X, 0.0
	b.add(list[0])
	for i := 1; i < len(list); i++ {
		d := s.turn(list[i-1].X, list[i].X)
		x += d
		widest = max(widest, d, -d)
		b.add(Point{x, list[i].Y})
	}
	most := s.mostBulge(widest)
	lo, hi := b.MinY+most, b.MaxY-most
	for i := 1; i < len(list); i++ {
		p, q := list[i-1], list[i]
		if p.Y <= hi && q.Y <= hi && p.Y >= lo && q.Y >= lo { // too far from the edges of the box
			continue
		}
		d := s.turn(p.X, q.X)
		if lo, hi, ok := s.bulge(p, q, d); ok {
			b.MinY, b.MaxY = min(b.MinY, lo), max(b.MaxY, hi)
		}
	}
	return s.inRange(b)
}

// inRange moves a box so that its west side is in the usual range.
func (s *Space) inRange(b Box) Box {
	full := 4 * s.quarter
	if b.MaxX-b.MinX >= full {
		b.MinX, b.MaxX = -full/2, full/2
		return b
	}
	for b.MinX <= -full/2 && b.MinX+full <= full/2 {
		b.MinX += full
		b.MaxX += full
	}
	for b.MinX > full/2 {
		b.MinX -= full
		b.MaxX -= full
	}
	if b.MinX < -full/2 {
		b.MinX += full
		b.MaxX += full
	}
	return b
}

// mostBulge returns more than a geodesic over d degrees of longitude goes beyond the
// latitudes of its ends. On a sphere, one between two points of latitude b reaches the
// latitude with the tangent tan(b)/cos(d/2), which is most of all beyond b at 45 degrees.
func (s *Space) mostBulge(d float64) float64 {
	c := math.Cos(d * s.Unit / 2)
	if c < 0.1 {
		return 2 * s.quarter
	}
	return -math.Log(c) / 2 / s.Unit * 1.05
}

// bulge returns the range of latitudes of a geodesic if it goes beyond those of its ends.
// d is the difference of the longitudes.
func (s *Space) bulge(p, q Point, d float64) (lo, hi float64, ok bool) {
	if d == 0 || p.Y == 0 && q.Y == 0 || p.Y == s.quarter || p.Y == -s.quarter || q.Y == s.quarter || q.Y == -s.quarter {
		return 0, 0, false
	}
	if math.Abs(d) == 2*s.quarter { // over a pole
		if p.Y+q.Y >= 0 {
			return min(p.Y, q.Y), s.quarter, true
		}
		return -s.quarter, max(p.Y, q.Y), true
	}
	_, azi1, azi2 := s.inverse(p, q)
	// The northernmost point is between them if the direction changes from north to south.
	c1, c2 := math.Cos(azi1*degree), math.Cos(azi2*degree)
	if c1 > 0 == (c2 > 0) || c1 == 0 || c2 == 0 {
		return 0, 0, false
	}
	// Clairaut: the cosine of the reduced latitude times the sine of the azimuth stays.
	bet := math.Atan((1 - s.F) * math.Tan(p.Y*s.Unit))
	top := math.Acos(min(math.Abs(math.Sin(azi1*degree))*math.Cos(bet), 1))
	lat := math.Atan(math.Tan(top)/(1-s.F)) / s.Unit
	if c1 > 0 {
		return min(p.Y, q.Y), lat, true
	}
	return -lat, max(p.Y, q.Y), true
}

// polygonBox returns the box of the inside of a ring.
func (s *Space) polygonBox(ring []Point) Box {
	b := s.pathBox(ring)
	if in := s.polesIn(ring); in.north || in.south {
		b.MinX, b.MaxX = -2*s.quarter, 2*s.quarter
		if in.north {
			b.MaxY = s.quarter
		}
		if in.south {
			b.MinY = -s.quarter
		}
	}
	return b
}

// polesIn tells which poles are inside a ring. Inside is where the smaller area is.
func (s *Space) polesIn(ring []Point) poles {
	turns := 0.0
	for i := 1; i < len(ring); i++ {
		turns += s.turn(ring[i-1].X, ring[i].X)
	}
	b := noBox
	for _, p := range ring {
		b.add(p)
	}
	if math.Abs(turns) < 2*s.quarter { // the ring does not go around the earth
		if b.MaxX-b.MinX < s.quarter { // and is small
			return poles{}
		}
		large := s.capArea(ring) > 2*math.Pi*s.authalic
		return poles{large, large}
	}
	// The area between the ring and the south pole decides.
	below := s.capArea(ring)
	return poles{below > 2*math.Pi*s.authalic, below <= 2*math.Pi*s.authalic}
}

// capArea returns the area between a ring that goes around the earth and the south pole,
// or that of a ring that does not.
func (s *Space) capArea(ring []Point) float64 {
	excess, turns := 0.0, 0.0
	for i := 1; i < len(ring); i++ {
		p, q := ring[i-1], ring[i]
		d := s.turn(p.X, q.X)
		if d == 0 {
			continue
		}
		turns += d
		e, _ := s.segmentArea(0, p.Y*s.Unit, d*s.Unit, q.Y*s.Unit)
		excess += e
	}
	if math.Abs(turns) < 2*s.quarter {
		return math.Abs(excess) * s.authalic
	}
	if turns < 0 {
		excess = -excess
	}
	return (2*math.Pi + excess) * s.authalic
}

// The relations of boxes.

func (s *Space) shifts() []float64 {
	if s.Geographic {
		return []float64{0, 4 * s.quarter, -4 * s.quarter}
	}
	return []float64{0}
}

// Overlap reports whether two boxes have a point in common.
func (s *Space) Overlap(a, b Box) bool {
	if a.MinY > b.MaxY || b.MinY > a.MaxY {
		return false
	}
	if a.MinX <= b.MaxX && b.MinX <= a.MaxX {
		return true
	}
	if !s.Geographic {
		return false
	}
	full := 4 * s.quarter
	return a.MinX <= b.MaxX+full && b.MinX+full <= a.MaxX || a.MinX <= b.MaxX-full && b.MinX-full <= a.MaxX
}

// Covers reports whether all of b is in a.
func (s *Space) Covers(a, b Box) bool {
	if a.MinY > b.MinY || b.MaxY > a.MaxY {
		return false
	}
	if a.MinX <= b.MinX && b.MaxX <= a.MaxX {
		return true
	}
	if !s.Geographic {
		return false
	}
	full := 4 * s.quarter
	return a.MaxX-a.MinX >= full || a.MinX <= b.MinX+full && b.MaxX+full <= a.MaxX || a.MinX <= b.MinX-full && b.MaxX-full <= a.MaxX
}

func (b Box) dimension() int {
	d := 0
	if b.MaxX > b.MinX {
		d++
	}
	if b.MaxY > b.MinY {
		d++
	}
	return d
}

// inner reports whether the inner parts of two boxes have a point in common, where the
// inner part of a side without length is all of it.
func (s *Space) inner(a, b Box) bool {
	side := func(amin, amax, bmin, bmax float64) bool {
		switch {
		case amin == amax && bmin == bmax:
			return amin == bmin
		case amin == amax:
			return bmin < amin && amin < bmax
		case bmin == bmax:
			return amin < bmin && bmin < amax
		}
		return amin < bmax && bmin < amax
	}
	if !side(a.MinY, a.MaxY, b.MinY, b.MaxY) {
		return false
	}
	for _, d := range s.shifts() {
		if side(a.MinX, a.MaxX, b.MinX+d, b.MaxX+d) {
			return true
		}
	}
	return false
}

// RelateBoxes tells how the bounding boxes of two geometries relate.
func (s *Space) RelateBoxes(r Relation, a, b Box) bool {
	switch r {
	case Intersects:
		return s.Overlap(a, b)
	case Disjoint:
		return !s.Overlap(a, b)
	case Covers:
		return s.Covers(a, b)
	case CoveredBy:
		return s.Covers(b, a)
	case Contains:
		return s.Covers(a, b) && s.inner(a, b)
	case Within:
		return s.Covers(b, a) && s.inner(a, b)
	case Equals:
		return s.Covers(a, b) && s.Covers(b, a)
	case Touches:
		return s.Overlap(a, b) && !s.inner(a, b)
	case Overlaps:
		return s.inner(a, b) && !s.Covers(a, b) && !s.Covers(b, a)
	}
	return false
}
