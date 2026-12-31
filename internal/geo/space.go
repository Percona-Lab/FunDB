package geo

import (
	"math"

	"github.com/tidwall/geodesic"
)

// Space is what a reference system says about how to measure.
type Space struct {
	Geographic bool
	A, F       float64 // semi-major axis in metres and flattening
	Unit       float64 // radians of the unit of angles

	exact    *geodesic.Ellipsoid
	authalic float64    // square of the authalic radius
	ep, e2   float64    // second eccentricity, square of the first one
	coeffs   [3]float64 // of the area formula
	quarter  float64    // 90 degrees in the unit
}

// Plane is the space of projected systems and of SRID 0.
var Plane = &Space{}

// NewSpace returns the space of a geographic system on an ellipsoid with semi-major axis
// a in metres and flattening f, whose angles are in units of unit radians.
func NewSpace(a, f, unit float64) *Space {
	s := &Space{Geographic: true, A: a, F: f, Unit: unit, exact: geodesic.NewEllipsoid(a, f)}
	s.quarter = math.Pi / 2 / unit
	if math.Abs(s.quarter-90) < 1e-9 {
		s.quarter = 90
	}
	s.e2 = f * (2 - f)
	s.ep = math.Sqrt(s.e2 / (1 - s.e2))
	s.authalic = a * a
	if e := math.Sqrt(s.e2); e > 0 {
		s.authalic = a * a / 2 * (1 + (1-s.e2)*math.Atanh(e)/e)
	}
	n := f / (2 - f)
	s.coeffs = [3]float64{(10 - 4*n) / 15, -1.0 / 5, 1.0 / 45}
	return s
}

// Radius is the mean radius.
func (s *Space) Radius() float64 { return s.A * (3 - s.F) / 3 }

const degree = math.Pi / 180

// degrees converts a value of the system to degrees.
func (s *Space) degrees(x float64) float64 {
	if s.quarter == 90 {
		return x
	}
	return x * s.Unit / degree
}

func (s *Space) fromDegrees(x float64) float64 {
	if s.quarter == 90 {
		return x
	}
	return x * degree / s.Unit
}

// turn returns the difference b - a of two longitudes the short way, in (-180, 180]
// degrees or what this is in the unit.
func (s *Space) turn(a, b float64) float64 {
	d := b - a
	if half := 2 * s.quarter; d > half {
		d -= 2 * half
	} else if d <= -half {
		d += 2 * half
	}
	return d
}

func (s *Space) normal(lon float64) float64 {
	half := 2 * s.quarter
	for lon > half {
		lon -= 2 * half
	}
	for lon <= -half {
		lon += 2 * half
	}
	return lon
}

// near compares two numbers as Boost.Geometry does it, which MySQL uses.
func near(a, b float64) bool {
	if a == b {
		return true
	}
	return math.Abs(a-b) <= 0x1p-52*max(math.Abs(a), math.Abs(b), 1)
}

// The formulas of Andoyer and Lambert for geodesics and the one for areas follow
// Boost.Geometry, so that results are the same as MySQL's.
//
// Copyright (c) 2015-2023 Oracle and/or its affiliates and others.
// Distributed under the Boost Software License, Version 1.0
// (http://www.boost.org/LICENSE_1_0.txt).

// andoyer returns the length of the geodesic between two points in radians and its
// azimuths at both.
func (s *Space) andoyer(lon1, lat1, lon2, lat2 float64, azimuths bool) (distance, azi1, azi2 float64) {
	if near(lon1, lon2) && near(lat1, lat2) {
		return 0, 0, 0
	}
	f := s.F
	dlon := lon2 - lon1
	sinDlon, cosDlon := math.Sincos(dlon)
	sin1, cos1 := math.Sincos(lat1)
	sin2, cos2 := math.Sincos(lat2)
	cosD := min(max(sin1*sin2+cos1*cos2*cosDlon, -1), 1)
	d := math.Acos(cosD)
	sinD := math.Sin(d)

	k, l := (sin1-sin2)*(sin1-sin2), (sin1+sin2)*(sin1+sin2)
	h, g := 0.0, 0.0
	if !near(1-cosD, 0) {
		h = (d + 3*sinD) / (1 - cosD)
	}
	if !near(1+cosD, 0) {
		g = (d - 3*sinD) / (1 + cosD)
	}
	distance = s.A * (d - f/4*(h*k+g*l))
	if !azimuths {
		return distance, 0, 0
	}
	if near(sinD, 0) {
		switch {
		case cosD >= 0:
			return distance, 0, 0
		case !near(sin1, 1):
			return distance, 0, math.Pi
		}
		return distance, math.Pi, 0
	}
	a, u := 0.0, 0.0
	if near(cos2, 0) {
		if sin2 < 0 {
			a = math.Pi
		}
	} else {
		a = math.Atan2(sinDlon, cos1*(sin2/cos2)-sin1*cosDlon)
		u = f / 2 * cos1 * cos1 * math.Sin(2*a)
	}
	b, v := 0.0, 0.0
	if near(cos1, 0) {
		if sin1 < 0 {
			b = math.Pi
		}
	} else {
		b = math.Atan2(sinDlon, cos2*(sin1/cos1)-sin2*cosDlon)
		v = f / 2 * cos2 * cos2 * math.Sin(2*b)
	}
	t := d / sinD
	da := v*t - u
	azi1 = limitAzimuth(a-da, a, da)
	db := -u*t + v
	if b >= 0 {
		azi2 = math.Pi - b - db
	} else {
		azi2 = -math.Pi - b - db
	}
	return distance, azi1, limitAzimuth(azi2, b, db)
}

func limitAzimuth(azi, a, da float64) float64 {
	switch {
	case a >= 0 && da >= 0:
		return max(azi, 0)
	case a >= 0:
		return min(azi, math.Pi)
	case da <= 0:
		return min(azi, 0)
	}
	return max(azi, -math.Pi)
}

// Distance returns the distance between two points.
func (s *Space) Distance(a, b Point) float64 {
	if !s.Geographic {
		return math.Hypot(a.X-b.X, a.Y-b.Y)
	}
	d, _, _ := s.andoyer(a.X*s.Unit, a.Y*s.Unit, b.X*s.Unit, b.Y*s.Unit, false)
	return d
}

// ringArea returns the signed area of a ring, positive if it is counterclockwise.
func (s *Space) ringArea(ring []Point) float64 {
	excess, correction := 0.0, 0.0
	crossings := 0
	for i := 1; i < len(ring); i++ {
		p, q := ring[i-1], ring[i]
		if near(p.X, q.X) {
			continue
		}
		lon1, lat1, lon2, lat2 := p.X*s.Unit, p.Y*s.Unit, q.X*s.Unit, q.Y*s.Unit
		if crossesMeridian(lon1, lon2) {
			crossings++
		}
		if near(p.Y, 0) && near(q.Y, 0) {
			continue
		}
		e, c := s.segmentArea(lon1, lat1, lon2, lat2)
		excess += e
		correction += c
	}
	sphere, ellipsoid := s.authalic*excess, s.e2*s.A*s.A*correction
	sum := sphere + ellipsoid
	if math.Abs(ellipsoid/sphere) > 0.01 {
		sum = sphere
	}
	if crossings%2 == 1 {
		r := 2*math.Pi*s.authalic*float64(1+crossings/2) - math.Abs(sum)
		if sum > 0 {
			r = -r
		}
		return r
	}
	return sum
}

func normalRadians(x float64) float64 {
	if x > math.Pi {
		return x - 2*math.Pi
	}
	if x < -math.Pi {
		return x + 2*math.Pi
	}
	return x
}

func crossesMeridian(lon1, lon2 float64) bool {
	if d := normalRadians(lon2 - lon1); d == math.Pi || d == -math.Pi {
		return true
	}
	a, b := lon1-math.Floor(lon1/(2*math.Pi))*2*math.Pi, lon2-math.Floor(lon2/(2*math.Pi))*2*math.Pi
	return max(a, b) > math.Pi && min(a, b) < math.Pi && max(a, b)-min(a, b) > math.Pi
}

func (s *Space) segmentArea(lon1, lat1, lon2, lat2 float64) (excess, correction float64) {
	distance, alp1, alp2 := s.andoyer(lon1, lat1, lon2, lat2, true)
	tan1, tan2 := math.Tan(lat1)*(1-s.F), math.Tan(lat2)*(1-s.F)
	cosBet1, cosBet2 := math.Cos(math.Atan(tan1)), math.Cos(math.Atan(tan2))
	sinBet1, sinBet2 := tan1*cosBet1, tan2*cosBet2
	sinAlp0 := math.Sin(alp1) * cosBet1
	lon12 := normalRadians(lon2 - lon1)
	const half = math.Pi / 2
	switch {
	case lon12 == math.Pi || lon12 == -math.Pi:
		excess = math.Pi
	case lon12 != 0 && math.Abs(lat1) != half && math.Abs(lat2) != half && distance < s.Radius()/638:
		t1, t2 := math.Tan(lat1/2), math.Tan(lat2/2)
		excess = 2 * math.Atan((t1+t2)/(1+t1*t2)*math.Tan(lon12/2))
	default:
		excess = alp2 - alp1
	}
	cosAlp0 := math.Sqrt(1 - sinAlp0*sinAlp0)
	cosSig1, cosSig2 := math.Cos(alp1)*cosBet1, math.Cos(alp2)*cosBet2
	cosSig1 /= math.Hypot(sinBet1, cosSig1)
	cosSig2 /= math.Hypot(sinBet2, cosSig2)
	k2 := s.ep * cosAlp0 * s.ep * cosAlp0
	root := math.Sqrt(1 + k2)
	eps := (root - 1) / (root + 1)
	c0, c1 := s.coeffs[1]*eps+s.coeffs[0], s.coeffs[2]*eps
	// The sum of c0 cos x + c1 cos 3x at both ends.
	series := func(x float64) float64 { return x * (c0 + c1*(4*x*x-3)) }
	return excess, cosAlp0 * sinAlp0 * (series(cosSig2) - series(cosSig1))
}

// inverse returns the length of the geodesic in metres and the azimuths in degrees, by
// the exact formulas of Karney. Points are in the unit of the system.
func (s *Space) inverse(a, b Point) (distance, azi1, azi2 float64) {
	s.exact.Inverse(s.degrees(a.Y), s.degrees(a.X), s.degrees(b.Y), s.degrees(b.X), &distance, &azi1, &azi2)
	return
}

// direct returns the point at a distance from a in the direction azi, and the direction
// there.
func (s *Space) direct(a Point, azi, distance float64) (p Point, azi2 float64) {
	var lat, lon float64
	s.exact.Direct(s.degrees(a.Y), s.degrees(a.X), azi, distance, &lat, &lon, &azi2)
	if lon == -180 {
		lon = 180
	}
	return Point{s.fromDegrees(lon), s.fromDegrees(lat)}, azi2
}
