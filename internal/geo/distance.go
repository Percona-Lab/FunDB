package geo

import (
	"math"
)

// Between returns the distance between two shapes that are not empty.
func Between(a, b *Shape) (float64, error) {
	if a.G.Type == PointType && b.G.Type == PointType {
		return a.Distance(a.G.Points[0], b.G.Points[0]), nil
	}
	if !onlyPoints(&a.G) && !onlyPoints(&b.G) {
		if a.Overlap(a.Box, b.Box) {
			if ok, err := Relate(Intersects, a, b, nil); ok || err != nil {
				return 0, err
			}
		}
	}
	a.init()
	b.init()
	best := math.Inf(1)
	from := func(x, y *Shape) {
		x.G.Each(func(p *Point) {
			if best > 0 {
				best = min(best, y.reach(*p, best))
			}
		})
	}
	if onlyPoints(&b.G) && !onlyPoints(&a.G) {
		from(b, a)
	} else {
		from(a, b)
		if !onlyPoints(&a.G) {
			from(b, a)
		}
	}
	return best, nil
}

// reach returns the distance of p to the shape. If it is not less than limit, it may
// return any number that is not less either.
func (sh *Shape) reach(p Point, limit float64) float64 {
	s := sh.Space
	best := limit
	for _, d := range sh.dots {
		best = min(best, s.Distance(p, d))
	}
	for _, a := range sh.areas {
		if a.locate(p) != outside {
			return 0
		}
	}
	each := func(e *edges) {
		if !s.Geographic {
			if e.box.away(p) >= best {
				return
			}
			for i := range e.list {
				best = min(best, segmentDistance(p, e.list[i].a, e.list[i].b))
			}
			return
		}
		best = min(best, s.geodesicReach(p, e, best))
	}
	for _, l := range sh.lines {
		each(l)
	}
	for _, a := range sh.areas {
		for _, r := range a.rings {
			each(r)
		}
	}
	return best
}

// away returns how far p is from the box.
func (b Box) away(p Point) float64 {
	return math.Hypot(max(b.MinX-p.X, p.X-b.MaxX, 0), max(b.MinY-p.Y, p.Y-b.MaxY, 0))
}

// geodesicReach returns the distance of p to the nearest edge, looking exactly only at
// those that can be the nearest by an estimate on the sphere.
func (s *Space) geodesicReach(p Point, e *edges, limit float64) float64 {
	const off = 0.01 // the sphere is at most as wrong as this
	unit := func(p Point) [3]float64 {
		sinLat, cosLat := math.Sincos(p.Y * s.Unit)
		sinLon, cosLon := math.Sincos(p.X * s.Unit)
		return [3]float64{cosLat * cosLon, cosLat * sinLon, sinLat}
	}
	v := unit(p)
	radius := s.Radius()
	guess := make([]float64, len(e.list))
	least := limit / (1 - off)
	b := unit(e.list[0].a)
	for i := range e.list {
		a := b
		b = unit(e.list[i].b)
		guess[i] = radius * arcDistance(v, a, b)
		least = min(least, guess[i])
	}
	best := limit
	for i, g := range guess {
		if g*(1-off) <= least*(1+off) && g*(1-off) < best {
			best = min(best, s.edgeDistance(p, e.list[i].a, e.list[i].b))
		}
	}
	return best
}

// arcDistance returns the angle between v and the great circle from a to b.
func arcDistance(v, a, b [3]float64) float64 {
	n := product(a, b)
	length := math.Sqrt(dot(n, n))
	ends := min(angle(v, a), angle(v, b))
	if length < 1e-15 {
		return ends
	}
	// Is the nearest point of the great circle between a and b?
	if dot(product(n, a), v) > 0 && dot(product(b, n), v) > 0 {
		return math.Abs(math.Asin(min(max(dot(n, v)/length, -1), 1)))
	}
	return ends
}

func product(a, b [3]float64) [3]float64 {
	return [3]float64{a[1]*b[2] - a[2]*b[1], a[2]*b[0] - a[0]*b[2], a[0]*b[1] - a[1]*b[0]}
}

func dot(a, b [3]float64) float64 { return a[0]*b[0] + a[1]*b[1] + a[2]*b[2] }

func angle(a, b [3]float64) float64 {
	c := product(a, b)
	return math.Atan2(math.Sqrt(dot(c, c)), dot(a, b))
}

// edgeDistance returns the distance of p to the geodesic from a to b.
func (s *Space) edgeDistance(p, a, b Point) float64 {
	ends := min(s.Distance(p, a), s.Distance(p, b))
	length, azi, _ := s.inverse(a, b)
	if length == 0 {
		return ends
	}
	// Newton's way to the point where the line to p is at a right angle.
	dist, to, _ := s.inverse(a, p)
	r := s.Radius()
	at := r * math.Atan2(math.Sin(dist/r)*math.Cos((to-azi)*degree), math.Cos(dist/r))
	q := a
	for range 20 {
		if at <= 0 || at >= length {
			at = min(max(at, 0), length)
		}
		var here float64
		q, here = s.direct(a, azi, at)
		d, to, _ := s.inverse(q, p)
		if d == 0 {
			return 0
		}
		step := r * math.Atan2(math.Sin(d/r)*math.Cos((to-here)*degree), math.Cos(d/r))
		next := min(max(at+step, 0), length)
		if math.Abs(next-at) < 1e-6 {
			break
		}
		at = next
	}
	return min(ends, s.Distance(p, q))
}

// SphereRadius is the radius that ST_Distance_Sphere uses if the system has none.
const SphereRadius = 6370986

// OnSphere returns the distance of two points in degrees on a sphere.
func OnSphere(a, b Point, radius float64) float64 {
	lat1, lat2 := a.Y*degree, b.Y*degree
	x := math.Sin((lat2 - lat1) / 2)
	y := math.Sin((b.X - a.X) * degree / 2)
	h := x*x + math.Cos(lat1)*math.Cos(lat2)*y*y
	return radius * 2 * math.Asin(math.Sqrt(min(h, 1)))
}

// Spread returns a box that has all points within d metres of b in it, on a sphere or an
// ellipsoid with at least the radius.
func (s *Space) Spread(b Box, d, radius float64) Box {
	quarter := 90.0
	unit := degree
	if s.Geographic {
		quarter, unit = s.quarter, s.Unit
	}
	angle := d / radius * 1.01 / unit
	b.MinY, b.MaxY = b.MinY-angle, b.MaxY+angle
	if b.MinY <= -quarter || b.MaxY >= quarter {
		return Box{-2 * quarter, max(b.MinY, -quarter), 2 * quarter, min(b.MaxY, quarter)}
	}
	lat := max(math.Abs(b.MinY), math.Abs(b.MaxY)) * unit
	x := math.Sin(min(angle*unit, math.Pi/2)) / math.Cos(lat)
	if x >= 1 {
		b.MinX, b.MaxX = -2*quarter, 2*quarter
		return b
	}
	x = math.Asin(x) * 1.01 / unit
	b.MinX, b.MaxX = b.MinX-x, b.MaxX+x
	if b.MaxX-b.MinX >= 4*quarter {
		b.MinX, b.MaxX = -2*quarter, 2*quarter
	} else if s.Geographic {
		b = s.inRange(b)
	}
	return b
}
