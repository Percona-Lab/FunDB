package srs

import (
	"errors"
	"math"
)

// ErrOutside says that a point cannot be transformed, because it is not on the earth or the projection
// has no result there. ST_Transform returns NULL then.
var ErrOutside = errors.New("the point is outside of the projection")

// degree is the unit of the EPSG dataset, which is not exactly pi/180.
const degree = 0.017453292519943278

// ellipsoid is the shape of the earth. Projections work with a semi-major axis of 1.
type ellipsoid struct {
	a       float64
	e, es   float64 // eccentricity and its square
	one     float64 // 1-es
	n       float64 // third flattening
	unit    float64 // radians per angular unit
	degrees float64 // degrees per angular unit
	linear  float64 // metres per linear unit
}

func (s *System) ellipsoid() ellipsoid {
	f := 0.0
	if s.InvF != 0 {
		f = 1 / s.InvF
	}
	e := ellipsoid{a: s.A, es: f * (2 - f), n: f / (2 - f), unit: s.AngularUnit, degrees: s.AngularUnit / degree, linear: s.LinearUnit}
	e.one, e.e = 1-e.es, math.Sqrt(e.es)
	return e
}

// kernel is a projection method with its parameters worked out. Angles are in radians, lam counts from
// the longitude of origin, and x and y are easting and northing without the false ones, for a semi-major
// axis of 1.
type kernel interface {
	forward(lam, phi float64) (x, y float64, ok bool)
	inverse(x, y float64) (lam, phi float64, ok bool)
}

// setup is what a projection method makes of its parameters.
type setup struct {
	kernel  kernel
	lam     float64 // longitude of origin in radians
	x, y    float64 // false easting and northing in linear units, for the first and second coordinate
	sx, sy  float64 // 1, or -1 if a coordinate counts to the west or the south
	stretch float64 // factor for the semi-major axis, 0 is 1
}

// projection converts between the longitude and latitude in radians and the coordinates of a system.
type projection struct {
	setup
	scale float64 // linear units per unit of the kernel
	ok    bool
}

func (s *System) project() *projection {
	if p := s.projection.Load(); p != nil {
		return p
	}
	p := &projection{}
	if m := methods[s.Method]; m != nil && s.LinearUnit != 0 {
		e := s.ellipsoid()
		p.setup, p.ok = m.kernel(e, s.Params)
		p.scale = e.a / s.LinearUnit
		if p.stretch != 0 {
			p.scale *= p.stretch
		}
	}
	s.projection.Store(p)
	return p
}

// wrap returns the same angle in [-pi, pi].
func wrap(lam float64) float64 {
	if math.Abs(lam) <= math.Pi {
		return lam
	}
	return lam - 2*math.Pi*math.Round(lam/(2*math.Pi))
}

func (p *projection) forward(lam, phi float64) (float64, float64, bool) {
	x, y, ok := p.kernel.forward(wrap(lam-p.lam), phi)
	return p.x + p.sx*p.scale*x, p.y + p.sy*p.scale*y, ok
}

func (p *projection) inverse(x, y float64) (float64, float64, bool) {
	lam, phi, ok := p.kernel.inverse((x-p.x)/p.scale*p.sx, (y-p.y)/p.scale*p.sy)
	return lam + p.lam, phi, ok
}

// frame has what a transformation needs of a system.
type frame struct {
	projection *projection // nil: geographic
	sx, sy     float64     // unit of a geographic system, negative if the axis points west or south
	meridian   float64     // radians
	a, es, b   float64
	half       float64    // 180 degrees in the unit
	shift      [7]float64 // rotations in radians, the scale as a factor
	turned     bool       // the shift has rotations
}

func (s *System) frame() (f frame) {
	e := s.ellipsoid()
	f.a, f.es, f.b = e.a, e.es, e.a*math.Sqrt(e.one)
	f.meridian = s.PrimeMeridian * s.AngularUnit
	f.sx, f.sy = s.AngularUnit, s.AngularUnit
	f.half = math.Pi / s.AngularUnit
	if whole := math.Round(f.half); math.Abs(f.half-whole) < 1e-9 {
		f.half = whole
	}
	for _, d := range s.Axes {
		switch d {
		case West:
			f.sx = -f.sx
		case South:
			f.sy = -f.sy
		}
	}
	if !s.Geographic {
		f.projection = s.project()
	}
	f.shift = s.ToWGS84
	for i := 3; i < 6; i++ {
		f.shift[i] *= math.Pi / 180 / 3600
		f.turned = f.turned || f.shift[i] != 0
	}
	f.shift[6] = 1 + f.shift[6]*1e-6
	return f
}

// Transform converts points from one system to another. It can be used by several goroutines.
type Transform struct {
	from, to frame
	same     bool // the systems are the same
	datum    bool // the datums differ
}

// NewTransform prepares a transformation. The error is an *Error of MySQL. A system can be
// transformed if it has a TOWGS84 clause or is based on EPSG 4326, and if its method is known.
func NewTransform(from, to *System) (*Transform, error) {
	if from == to || from.ID == to.ID {
		return &Transform{same: true}, nil
	}
	if from.A == 0 {
		return nil, invalid(ErrSourceNotSupported, "Transformation from SRID %d is not supported.", from.ID)
	}
	if to.A == 0 {
		return nil, invalid(ErrTargetNotSupported, "Transformation to SRID %d is not supported.", to.ID)
	}
	if !from.HasToWGS84 && !from.wgs84 {
		return nil, invalid(ErrSourceMissingToWGS84, "Transformation from SRID %d is not supported. The spatial reference system has no TOWGS84 clause.", from.ID)
	}
	if !to.HasToWGS84 && !to.wgs84 {
		return nil, invalid(ErrTargetMissingToWGS84, "Transformation to SRID %d is not supported. The spatial reference system has no TOWGS84 clause.", to.ID)
	}
	if !from.Geographic && !from.project().ok {
		return nil, invalid(ErrSourceNotSupported, "Transformation from SRID %d is not supported.", from.ID)
	}
	if !to.Geographic && !to.project().ok {
		return nil, invalid(ErrTargetNotSupported, "Transformation to SRID %d is not supported.", to.ID)
	}
	t := &Transform{from: from.frame(), to: to.frame()}
	// GRS 80 and WGS 84 count as the same ellipsoid, as in MySQL and PROJ 4. The difference is 0.1 mm.
	t.datum = t.from.a != t.to.a || math.Abs(t.from.es-t.to.es) > 5e-11 || t.from.shift != t.to.shift
	return t, nil
}

// Point transforms a point. The error is ErrOutside.
func (t *Transform) Point(x, y float64) (float64, float64, error) {
	if t.same {
		return x, y, nil
	}
	if !(math.Abs(x) <= math.MaxFloat64 && math.Abs(y) <= math.MaxFloat64) {
		return 0, 0, ErrOutside
	}
	var lam, phi float64
	ok := true
	if p := t.from.projection; p != nil {
		lam, phi, ok = p.inverse(x, y)
	} else {
		lam, phi = x*t.from.sx, y*t.from.sy
	}
	// A comparison with a value that is no number fails.
	if !ok || !(math.Abs(phi) <= math.Pi/2+1e-9) || !(math.Abs(lam) < 1e6) {
		return 0, 0, ErrOutside
	}
	phi = max(-math.Pi/2, min(math.Pi/2, phi))
	lam += t.from.meridian
	if t.datum {
		lam, phi = t.shift(lam, phi)
	}
	lam -= t.to.meridian
	if p := t.to.projection; p != nil {
		x, y, ok = p.forward(lam, phi)
	} else {
		x, y = wrap(lam)/t.to.sx, phi/t.to.sy
		// Rounding must not lead out of the range of coordinates. West of 180 degrees is the same as east.
		if half := t.to.half; x <= -half || x > half {
			x = half
		}
		y = max(-t.to.half/2, min(t.to.half/2, y))
	}
	if !ok || !(math.Abs(x) <= math.MaxFloat64) || !(math.Abs(y) <= math.MaxFloat64) {
		return 0, 0, ErrOutside
	}
	return x, y, nil
}

// shift changes the datum through geocentric coordinates, with 7 parameters each to and from WGS 84.
func (t *Transform) shift(lam, phi float64) (float64, float64) {
	f, g := &t.from, &t.to
	sin, cos := math.Sincos(phi)
	nu := f.a / math.Sqrt(1-f.es*sin*sin)
	sinl, cosl := math.Sincos(lam)
	x, y, z := nu*cos*cosl, nu*cos*sinl, nu*(1-f.es)*sin
	s := &f.shift
	if f.turned {
		x, y, z = x-s[5]*y+s[4]*z, s[5]*x+y-s[3]*z, -s[4]*x+s[3]*y+z
	}
	x, y, z = s[6]*x+s[0], s[6]*y+s[1], s[6]*z+s[2]
	s = &g.shift
	x, y, z = (x-s[0])/s[6], (y-s[1])/s[6], (z-s[2])/s[6]
	if g.turned {
		x, y, z = x+s[5]*y-s[4]*z, -s[5]*x+y+s[3]*z, s[4]*x-s[3]*y+z
	}
	// The latitude by iteration on the reduced latitude; near the surface one more round is exact.
	p := math.Hypot(x, y)
	if p == 0 {
		return 0, math.Copysign(math.Pi/2, z)
	}
	r := g.b / g.a
	second := g.es / (1 - g.es) * g.b
	u := z / (p * r)
	for range 2 {
		c := 1 / math.Sqrt(1+u*u)
		w := u * c
		phi = math.Atan((z + second*w*w*w) / (p - g.es*g.a*c*c*c))
		u = r * math.Tan(phi)
	}
	return math.Atan2(y, x), phi
}
