package srs

import "math"

// The formulas are those of IOGP publication 373-7-2 (Geomatics Guidance Note 7, part 2) and of PROJ.
// NOTICE names the methods that follow the code of PROJ.

const (
	quarter = math.Pi / 4
	half    = math.Pi / 2
	tiny    = 1e-10
)

// asin is the arc sine that takes rounding errors at the ends.
func asin(v float64) float64 { return math.Asin(max(-1, min(1, v))) }

// radius returns 1/sqrt(1-es sin²), the radius of curvature in the prime vertical.
func (e *ellipsoid) radius(sin float64) float64 { return 1 / math.Sqrt(1-e.es*sin*sin) }

// conformal returns the tangent of the conformal latitude for the tangent of the latitude.
func (e *ellipsoid) conformal(tau float64) float64 {
	h := math.Hypot(1, tau)
	if math.IsInf(tau, 0) {
		return tau
	}
	sigma := math.Sinh(e.e * math.Atanh(e.e*tau/h))
	return math.Hypot(1, sigma)*tau - sigma*h
}

// geodetic is the inverse of conformal, by Newton's method.
func (e *ellipsoid) geodetic(taup float64) float64 {
	if e.es == 0 || math.IsInf(taup, 0) {
		return taup
	}
	tau := taup / e.one
	if math.Abs(taup) > 70 {
		tau = taup * math.Exp(e.e*math.Atanh(e.e))
	}
	for range 6 {
		t := e.conformal(tau)
		d := (taup - t) * (1 + e.one*tau*tau) / (e.one * math.Hypot(1, tau) * math.Hypot(1, t))
		tau += d
		if !(math.Abs(d) >= 1e-15*max(1, math.Abs(tau))) {
			break
		}
	}
	return tau
}

// small returns exp(-psi) for the isometric latitude psi, which is 0 at the north pole.
func (e *ellipsoid) small(phi float64) float64 {
	t := e.conformal(math.Tan(phi))
	if t > 0 {
		return 1 / (t + math.Hypot(1, t))
	}
	return math.Hypot(1, t) - t
}

// latitude is the inverse of small.
func (e *ellipsoid) latitude(ts float64) float64 {
	return math.Atan(e.geodetic((1/ts - ts) / 2))
}

// meridian computes distances along the meridian with a series in the third flattening.
type meridian struct {
	radius   float64
	to, from [6]float64
}

func newMeridian(e *ellipsoid) (m meridian) {
	n := e.n
	n2 := n * n
	n3, n4 := n2*n, n2*n2
	n5, n6 := n4*n, n4*n2
	m.radius = (1 + n2/4 + n4/64 + n6/256) / (1 + n)
	m.to = [6]float64{-3*n/2 + 9*n3/16 - 3*n5/32, 15*n2/16 - 15*n4/32 + 135*n6/2048, -35*n3/48 + 105*n5/256,
		315*n4/512 - 189*n6/512, -693 * n5 / 1280, 1001 * n6 / 2048}
	m.from = [6]float64{3*n/2 - 27*n3/32 + 269*n5/512, 21*n2/16 - 55*n4/32 + 6759*n6/4096, 151*n3/96 - 417*n5/128,
		1097*n4/512 - 15543*n6/2560, 8011 * n5 / 2560, 293393 * n6 / 61440}
	return m
}

// series returns v plus the sum of c[k] sin(2(k+1)v).
func series(c *[6]float64, v float64) float64 {
	sin, cos := math.Sincos(2 * v)
	x := 2 * cos
	b1, b2 := 0.0, 0.0
	for k := 5; k >= 0; k-- {
		b1, b2 = c[k]+x*b1-b2, b1
	}
	return v + sin*b1
}

func (m *meridian) distance(phi float64) float64 { return m.radius * series(&m.to, phi) }
func (m *meridian) latitude(s float64) float64   { return series(&m.from, s/m.radius) }

// authalic returns q, which is proportional to the area up to a latitude.
func (e *ellipsoid) authalic(sin float64) float64 {
	if e.es == 0 {
		return 2 * sin
	}
	return e.one * (sin/(1-e.es*sin*sin) + math.Atanh(e.e*sin)/e.e)
}

// fromAuthalic is the inverse of authalic.
func (e *ellipsoid) fromAuthalic(q float64) (phi float64, ok bool) {
	pole := e.authalic(1)
	if math.Abs(q) >= pole {
		return math.Copysign(half, q), math.Abs(q) <= pole*(1+1e-9)
	}
	phi = asin(q / pole)
	if e.es == 0 {
		return phi, true
	}
	for range 20 {
		sin, cos := math.Sincos(phi)
		if cos < 1e-12 {
			break
		}
		w := 1 - e.es*sin*sin
		d := (q - e.authalic(sin)) * w * w / (2 * e.one * cos)
		phi += d
		if math.Abs(d) < 1e-14 {
			break
		}
	}
	return max(-half, min(half, phi)), true
}

// refine improves a first guess of the inverse of a projection by Newton's method in both directions.
// Without a guess that leads to the point it returns false.
func refine(k interface {
	forward(lam, phi float64) (x, y float64, ok bool)
}, x, y, lam, phi float64) (float64, float64, bool) {
	const step = 1e-6
	for range 15 {
		x0, y0, ok := k.forward(lam, phi)
		if !ok || !(math.Abs(phi) <= half+0.1) || !(math.Abs(lam) <= 2*math.Pi) {
			return 0, 0, false
		}
		dx, dy := x-x0, y-y0
		if math.Abs(dx) < 1e-14 && math.Abs(dy) < 1e-14 {
			return lam, phi, true
		}
		x1, y1, _ := k.forward(lam+step, phi)
		x2, y2, _ := k.forward(lam-step, phi)
		x3, y3, _ := k.forward(lam, phi+step)
		x4, y4, _ := k.forward(lam, phi-step)
		a, b, c, d := (x1-x2)/(2*step), (x3-x4)/(2*step), (y1-y2)/(2*step), (y3-y4)/(2*step)
		det := a*d - b*c
		if det == 0 {
			return 0, 0, false
		}
		dl, dp := (d*dx-b*dy)/det, (a*dy-c*dx)/det
		lam, phi = lam+dl, phi+dp
		if math.Abs(dl) < 1e-13 && math.Abs(dp) < 1e-13 {
			return lam, phi, true
		}
	}
	x0, y0, ok := k.forward(lam, phi)
	return lam, phi, ok && math.Abs(x-x0) < 1e-11 && math.Abs(y-y0) < 1e-11
}

func outside() (float64, float64, bool) { return 0, 0, false }

// Transverse Mercator, by series in the third flattening to the 6th order.
type transverseMercator struct {
	ell         ellipsoid
	k, y0       float64
	alpha, beta [6]float64
}

func newTransverse(e ellipsoid, phi0, k0 float64) *transverseMercator {
	n := e.n
	n2 := n * n
	n3, n4 := n2*n, n2*n2
	n5, n6 := n4*n, n4*n2
	t := &transverseMercator{ell: e, k: k0 * newMeridian(&e).radius}
	t.alpha = [6]float64{
		n/2 - 2*n2/3 + 5*n3/16 + 41*n4/180 - 127*n5/288 + 7891*n6/37800,
		13*n2/48 - 3*n3/5 + 557*n4/1440 + 281*n5/630 - 1983433*n6/1935360,
		61*n3/240 - 103*n4/140 + 15061*n5/26880 + 167603*n6/181440,
		49561*n4/161280 - 179*n5/168 + 6601661*n6/7257600,
		34729*n5/80640 - 3418889*n6/1995840,
		212378941 * n6 / 319334400,
	}
	t.beta = [6]float64{
		n/2 - 2*n2/3 + 37*n3/96 - n4/360 - 81*n5/512 + 96199*n6/604800,
		n2/48 + n3/15 - 437*n4/1440 + 46*n5/105 - 1118711*n6/3870720,
		17*n3/480 - 37*n4/840 - 209*n5/4480 + 5569*n6/90720,
		4397*n4/161280 - 11*n5/504 - 830251*n6/7257600,
		4583*n5/161280 - 108847*n6/3991680,
		20648693 * n6 / 638668800,
	}
	_, t.y0, _ = t.forward(0, phi0)
	return t
}

// waves returns the sums of c[k] sin(2(k+1)(xi+i eta)) as real and imaginary part.
func waves(c *[6]float64, xi, eta float64) (float64, float64) {
	sin, cos := math.Sincos(2 * xi)
	sinh, cosh := math.Sinh(2*eta), math.Cosh(2*eta)
	// x = 2 cos(2 zeta)
	xr, xi2 := 2*cos*cosh, -2*sin*sinh
	var r1, i1, r2, i2 float64
	for k := 5; k >= 0; k-- {
		r1, i1, r2, i2 = c[k]+xr*r1-xi2*i1-r2, xr*i1+xi2*r1-i2, r1, i1
	}
	sr, si := sin*cosh, cos*sinh
	return sr*r1 - si*i1, sr*i1 + si*r1
}

// farthest is the largest easting (before the series) that PROJ accepts, 150 degrees.
const farthest = 2.623395162778

func (t *transverseMercator) forward(lam, phi float64) (float64, float64, bool) {
	tau := t.ell.conformal(math.Tan(phi))
	sin, cos := math.Sincos(lam)
	xi := math.Atan2(tau, cos)
	eta := math.Asinh(sin / math.Hypot(tau, cos))
	dx, de := waves(&t.alpha, xi, eta)
	xi, eta = xi+dx, eta+de
	return t.k * eta, t.k*xi - t.y0, math.Abs(eta) <= farthest
}

func (t *transverseMercator) inverse(x, y float64) (float64, float64, bool) {
	eta, xi := x/t.k, (y+t.y0)/t.k
	if !(math.Abs(eta) <= farthest) {
		return outside()
	}
	dx, de := waves(&t.beta, xi, eta)
	xi, eta = xi-dx, eta-de
	sinh := math.Sinh(eta)
	sin, cos := math.Sincos(xi)
	tau := t.ell.geodetic(sin / math.Hypot(sinh, cos))
	return math.Atan2(sinh, cos), math.Atan(tau), true
}

func newTransverseMercator(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: newTransverse(e, v[0]*e.unit, v[2]), lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0
}

func newTransverseMercatorSouth(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newTransverseMercator(e, v)
	s.sx, s.sy = -1, -1
	return s, ok
}

// zoned is the transverse Mercator projection whose false easting has the number of the zone in front.
type zoned struct {
	transverseMercator
	initial, width float64
	easting        float64 // false easting
	million        float64
}

func newZonedTransverseMercator(e ellipsoid, v []float64) (setup, bool) {
	unit := e.linear / e.a
	z := &zoned{*newTransverse(e, v[0]*e.unit, v[3]), v[1] * e.unit, v[2] * e.unit, v[4] * unit, 1e6 * unit}
	return setup{kernel: z, y: v[5], sx: 1, sy: 1}, v[3] > 0
}

func (z *zoned) forward(lam, phi float64) (float64, float64, bool) {
	east := math.Mod(lam-z.initial+4*math.Pi, 2*math.Pi)
	zone := math.Floor(east/z.width) + 1
	x, y, ok := z.transverseMercator.forward(wrap(lam-z.origin(zone)), phi)
	return x + z.easting + zone*z.million, y, ok
}

func (z *zoned) origin(zone float64) float64 { return z.initial + (zone-0.5)*z.width }

func (z *zoned) inverse(x, y float64) (float64, float64, bool) {
	zone := math.Floor(x / z.million)
	if !(zone >= 1 && zone <= math.Ceil(2*math.Pi/z.width-1e-9)) {
		return outside()
	}
	lam, phi, ok := z.transverseMercator.inverse(x-z.easting-zone*z.million, y)
	return wrap(lam + z.origin(zone)), phi, ok
}

// Mercator projections.
type mercator struct {
	ell ellipsoid
	k   float64
}

func (m *mercator) forward(lam, phi float64) (float64, float64, bool) {
	return m.k * lam, m.k * math.Asinh(m.ell.conformal(math.Tan(phi))), half-math.Abs(phi) > tiny
}

func (m *mercator) inverse(x, y float64) (float64, float64, bool) {
	return x / m.k, math.Atan(m.ell.geodetic(math.Sinh(y / m.k))), true
}

func newMercatorA(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: &mercator{e, v[2]}, lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0
}

func newMercatorB(e ellipsoid, v []float64) (setup, bool) {
	sin, cos := math.Sincos(v[0] * e.unit)
	return setup{kernel: &mercator{e, cos * e.radius(sin)}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, cos > tiny
}

func newPseudoMercator(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: &mercator{ellipsoid{}, 1}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

// lambertConic is the conformal conic projection.
type lambertConic struct {
	ell     ellipsoid
	n, f    float64 // rho = f * small^n
	rho0    float64
	convert float64 // turns the angle at the pole, for Belgium
}

func (l *lambertConic) forward(lam, phi float64) (float64, float64, bool) {
	rho := 0.0
	if half-math.Abs(phi) > tiny {
		rho = l.f * math.Pow(l.ell.small(phi), l.n)
	} else if phi*l.n <= 0 {
		return outside()
	}
	sin, cos := math.Sincos(lam*l.n - l.convert)
	return rho * sin, l.rho0 - rho*cos, true
}

func (l *lambertConic) inverse(x, y float64) (float64, float64, bool) {
	y = l.rho0 - y
	rho := math.Hypot(x, y)
	if rho == 0 {
		return 0, math.Copysign(half, l.n), true
	}
	if l.n < 0 {
		rho, x, y = -rho, -x, -y
	}
	return (math.Atan2(x, y) + l.convert) / l.n, l.ell.latitude(math.Pow(rho/l.f, 1/l.n)), true
}

func newLambertConic1(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin, cos := math.Sincos(phi)
	l := &lambertConic{ell: e, n: sin}
	l.f = v[2] * cos * e.radius(sin) / (sin * math.Pow(e.small(phi), sin))
	_, y, _ := l.forward(0, phi)
	l.rho0 = -y
	return setup{kernel: l, lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0 && math.Abs(sin) > tiny && cos > tiny
}

func newLambertConicWest(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newLambertConic1(e, v)
	s.sx = -1
	return s, ok
}

func newLambertConic2(e ellipsoid, v []float64) (setup, bool) {
	phi0, phi1, phi2 := v[0]*e.unit, v[2]*e.unit, v[3]*e.unit
	sin1, cos1 := math.Sincos(phi1)
	sin2, cos2 := math.Sincos(phi2)
	l := &lambertConic{ell: e, n: sin1}
	m1, t1 := cos1*e.radius(sin1), e.small(phi1)
	if math.Abs(phi1-phi2) >= tiny {
		l.n = math.Log(m1/(cos2*e.radius(sin2))) / math.Log(t1/e.small(phi2))
	}
	l.f = m1 / (l.n * math.Pow(t1, l.n))
	_, y, inside := l.forward(0, phi0)
	l.rho0 = -y
	s := setup{kernel: l, lam: v[1] * e.unit, x: v[4], y: v[5], sx: 1, sy: 1}
	if len(v) > 6 {
		s.stretch = v[6]
		inside = inside && v[6] > 0
	}
	return s, inside && math.Abs(phi1+phi2) > tiny && cos1 > tiny
}

func newLambertConicBelgium(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newLambertConic2(e, v)
	s.kernel.(*lambertConic).convert = 29.2985 * math.Pi / 180 / 3600
	return s, ok
}

// nearConformal is the conic projection of the Levant, with a truncated series.
type nearConformal struct {
	mer             meridian
	n, m0, r0, c, k float64
}

func newLambertNearConformal(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin, cos := math.Sincos(phi)
	nu := e.radius(sin)
	c := &nearConformal{mer: newMeridian(&e), n: sin, k: v[2], r0: nu * cos / sin, c: 1 / (6 * nu * nu * nu * nu * e.one)}
	c.m0 = c.mer.distance(phi)
	return setup{kernel: c, lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0 && math.Abs(sin) > tiny
}

func (c *nearConformal) forward(lam, phi float64) (float64, float64, bool) {
	s := c.mer.distance(phi) - c.m0
	r := c.r0 - s*(1+s*s*c.c)
	sin, cos := math.Sincos(lam * c.n)
	return c.k * r * sin, c.k * (c.r0 - r*cos), true
}

func (c *nearConformal) inverse(x, y float64) (float64, float64, bool) {
	x, y = x/c.k, y/c.k
	theta := math.Atan2(x, c.r0-y)
	if c.n < 0 {
		theta = math.Atan2(-x, y-c.r0)
	}
	d := y - x*math.Tan(theta/2)
	s := d
	for range 20 {
		e := (s*(1+s*s*c.c) - d) / (1 + 3*s*s*c.c)
		s -= e
		if math.Abs(e) < 1e-15 {
			return theta / c.n, c.mer.latitude(s + c.m0), true
		}
	}
	return outside()
}

// albers is the equal area conic projection.
type albers struct {
	ell        ellipsoid
	n, c, rho0 float64
}

func newAlbers(e ellipsoid, v []float64) (setup, bool) {
	phi1, phi2 := v[2]*e.unit, v[3]*e.unit
	sin1, cos1 := math.Sincos(phi1)
	sin2, cos2 := math.Sincos(phi2)
	m1, m2, q1 := cos1*e.radius(sin1), cos2*e.radius(sin2), e.authalic(sin1)
	a := &albers{ell: e, n: sin1}
	if math.Abs(phi1-phi2) >= tiny {
		a.n = (m1*m1 - m2*m2) / (e.authalic(sin2) - q1)
	}
	a.c = m1*m1 + a.n*q1
	_, y, ok := a.forward(0, v[0]*e.unit)
	a.rho0 = -y
	return setup{kernel: a, lam: v[1] * e.unit, x: v[4], y: v[5], sx: 1, sy: 1}, ok && math.Abs(phi1+phi2) > tiny
}

func (a *albers) forward(lam, phi float64) (float64, float64, bool) {
	r := a.c - a.n*a.ell.authalic(math.Sin(phi))
	if !(r >= -1e-12) {
		return outside()
	}
	rho := math.Sqrt(max(0, r)) / a.n
	sin, cos := math.Sincos(lam * a.n)
	return rho * sin, a.rho0 - rho*cos, true
}

func (a *albers) inverse(x, y float64) (float64, float64, bool) {
	y = a.rho0 - y
	rho := math.Hypot(x, y) * a.n
	if a.n < 0 {
		x, y = -x, -y
	}
	phi, ok := a.ell.fromAuthalic((a.c - rho*rho) / a.n)
	if x == 0 && y == 0 {
		return 0, phi, ok
	}
	return math.Atan2(x, y) / a.n, phi, ok
}

// cassini is the Cassini-Soldner projection and its hyperbolic form.
type cassini struct {
	ell        ellipsoid
	mer        meridian
	m0, phi0   float64
	hyperbolic bool
}

func newCassini(e ellipsoid, v []float64) (setup, bool) {
	c := &cassini{ell: e, mer: newMeridian(&e), phi0: v[0] * e.unit}
	c.m0 = c.mer.distance(c.phi0)
	return setup{kernel: c, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func newHyperbolicCassini(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newCassini(e, v)
	s.kernel.(*cassini).hyperbolic = true
	return s, ok
}

func (c *cassini) forward(lam, phi float64) (float64, float64, bool) {
	sin, cos := math.Sincos(phi)
	if c.ell.es == 0 && !c.hyperbolic {
		sinl, cosl := math.Sincos(lam)
		return asin(cos * sinl), math.Atan2(sin, cos*cosl) - c.phi0, true
	}
	nu := c.ell.radius(sin)
	tan := sin / cos
	t, a := tan*tan, lam*cos
	e := c.ell.es * cos * cos / c.ell.one
	a2 := a * a
	x := nu * a * (1 - a2*t*(1./6+(8-t+8*e)*a2/120))
	y := c.mer.distance(phi) - c.m0 + nu*tan*a2*(0.5+(5-t+6*e)*a2/24)
	if c.hyperbolic {
		y -= y * y * y / (6 * nu * nu * nu * nu * c.ell.one)
	}
	return x, y, true
}

func (c *cassini) inverse(x, y float64) (float64, float64, bool) {
	if c.ell.es == 0 && !c.hyperbolic {
		sin, cos := math.Sincos(y + c.phi0)
		return math.Atan2(math.Tan(x), cos), asin(sin * math.Cos(x)), true
	}
	phi := c.mer.latitude(c.m0 + y)
	sin, cos := math.Sincos(phi)
	nu := c.ell.radius(sin)
	tan := sin / cos
	d := x / nu
	return refine(c, x, y, d*(1-tan*tan*d*d/3)/cos, phi-tan*d*d/(2*nu*nu*c.ell.one))
}

// polarStereographic is the stereographic projection of a pole.
type polarStereographic struct {
	ell      ellipsoid
	k        float64 // rho = k * small
	sign     float64 // 1 for the north pole
	northing float64 // of the pole
}

func (p *polarStereographic) forward(lam, phi float64) (float64, float64, bool) {
	rho := 0.0
	if half-p.sign*phi > 1e-15 {
		rho = p.k * p.ell.small(p.sign*phi)
	}
	sin, cos := math.Sincos(lam)
	return rho * sin, p.northing - p.sign*rho*cos, half+p.sign*phi > tiny
}

func (p *polarStereographic) inverse(x, y float64) (float64, float64, bool) {
	y -= p.northing
	rho := math.Hypot(x, y)
	if rho == 0 {
		return 0, p.sign * half, true
	}
	return math.Atan2(x, -p.sign*y), p.sign * p.ell.latitude(rho/p.k), true
}

// newPolar makes the projection with a scale at the pole.
func newPolar(e ellipsoid, sign, k float64) *polarStereographic {
	return &polarStereographic{ell: e, sign: sign, k: 2 * k / math.Sqrt(math.Pow(1+e.e, 1+e.e)*math.Pow(1-e.e, 1-e.e))}
}

func newPolarStereographicA(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: newPolar(e, math.Copysign(1, v[0]), v[2]), lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0
}

func newPolarStereographicB(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	p := newPolar(e, math.Copysign(1, v[0]), 1)
	if half-math.Abs(phi) > tiny {
		sin, cos := math.Sincos(math.Abs(phi))
		p.k = cos * e.radius(sin) / e.small(math.Abs(phi))
	}
	return setup{kernel: p, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func newPolarStereographicC(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newPolarStereographicB(e, v)
	p := s.kernel.(*polarStereographic)
	_, y, _ := p.forward(0, v[0]*e.unit)
	p.northing = -y
	return s, ok
}

// obliqueStereographic goes through the conformal sphere.
type obliqueStereographic struct {
	ell      ellipsoid
	n, c     float64 // isometric latitude on the sphere: n psi + c
	r        float64 // 2 k times the radius of the sphere
	sin, cos float64 // of the origin on the sphere
}

func newObliqueStereographic(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin, cos := math.Sincos(phi)
	o := &obliqueStereographic{ell: e, n: math.Sqrt(1 + e.es*cos*cos*cos*cos/e.one)}
	chi := asin(sin / o.n)
	o.c = math.Asinh(math.Tan(chi)) + o.n*math.Log(e.small(phi))
	o.r = 2 * v[2] * math.Sqrt(e.one) * e.radius(sin) * e.radius(sin)
	o.sin, o.cos = math.Sincos(chi)
	return setup{kernel: o, lam: v[1] * e.unit, x: v[3], y: v[4], sx: 1, sy: 1}, v[2] > 0 && cos > tiny
}

func (o *obliqueStereographic) forward(lam, phi float64) (float64, float64, bool) {
	sin, cos := math.Copysign(1, phi), 0.0
	if half-math.Abs(phi) > 1e-15 {
		psi := o.c - o.n*math.Log(o.ell.small(phi))
		sin, cos = math.Tanh(psi), 1/math.Cosh(psi)
	}
	sinl, cosl := math.Sincos(o.n * lam)
	b := 1 + sin*o.sin + cos*o.cos*cosl
	if !(b > 1e-12) {
		return outside()
	}
	return o.r * cos * sinl / b, o.r * (sin*o.cos - cos*o.sin*cosl) / b, true
}

func (o *obliqueStereographic) inverse(x, y float64) (float64, float64, bool) {
	rho := math.Hypot(x, y)
	if rho == 0 {
		return 0, o.latitude(o.sin), true
	}
	sin, cos := math.Sincos(2 * math.Atan2(rho, o.r))
	return math.Atan2(x*sin, rho*o.cos*cos-y*o.sin*sin) / o.n, o.latitude(cos*o.sin + y*sin*o.cos/rho), true
}

func (o *obliqueStereographic) latitude(sin float64) float64 {
	if math.Abs(sin) >= 1 {
		return math.Copysign(half, sin)
	}
	return o.ell.latitude(math.Exp((o.c - math.Atanh(sin)) / o.n))
}

// hotine is the oblique Mercator projection.
type hotine struct {
	ell                    ellipsoid
	b, e, ab, u0           float64
	sing, cosg, sinr, cosr float64
}

func newHotine(e ellipsoid, v []float64, centre bool) (setup, bool) {
	phi, azimuth, turn, k := v[0]*e.unit, v[2]*e.unit, v[3]*e.unit, v[4]
	sin, cos := math.Sincos(phi)
	h := &hotine{ell: e, b: math.Sqrt(1 + e.es*cos*cos*cos*cos/e.one)}
	con := 1 - e.es*sin*sin
	h.ab = k * math.Sqrt(e.one) / con
	d := h.b * math.Sqrt(e.one) / (cos * math.Sqrt(con))
	f := math.Sqrt(max(0, d*d-1))
	f = d + math.Copysign(f, phi)
	h.e = f * math.Pow(e.small(phi), h.b)
	gamma := asin(math.Sin(azimuth) / d)
	h.sing, h.cosg = math.Sincos(gamma)
	h.sinr, h.cosr = math.Sincos(turn)
	if centre {
		h.u0 = math.Copysign(math.Abs(h.ab*math.Atan(math.Sqrt(max(0, d*d-1))/math.Cos(azimuth))), phi)
	}
	turned := asin((f - 1/f) / 2 * math.Tan(gamma))
	if math.Abs(math.Cos(azimuth)) < 1e-9 {
		// Rounding errors grow to centimetres here, and the limit is known.
		turned = math.Copysign(half, turned)
		if centre {
			h.u0 = math.Copysign(math.Abs(h.ab)*half, phi)
		}
	}
	lam := v[1]*e.unit - turned/h.b
	return setup{kernel: h, lam: lam, x: v[5], y: v[6], sx: 1, sy: 1}, k > 0 && cos > 1e-7
}

func newHotineA(e ellipsoid, v []float64) (setup, bool) { return newHotine(e, v, false) }
func newHotineB(e ellipsoid, v []float64) (setup, bool) { return newHotine(e, v, true) }

func (h *hotine) forward(lam, phi float64) (float64, float64, bool) {
	var u, v float64
	if half-math.Abs(phi) > tiny {
		w := h.e / math.Pow(h.ell.small(phi), h.b)
		s, t := (w-1/w)/2, (w+1/w)/2
		sin, cos := math.Sincos(h.b * lam)
		p := (s*h.sing - sin*h.cosg) / t
		if !(1-math.Abs(p) > tiny) {
			return outside()
		}
		v = -h.ab * math.Atanh(p)
		if math.Abs(cos) < 1e-7 {
			u = h.ab * h.b * lam
		} else {
			u = h.ab * math.Atan2(s*h.cosg+sin*h.sing, cos)
		}
	} else {
		sign := math.Copysign(1, phi)
		v = h.ab * math.Log(math.Tan(quarter-sign*math.Asin(h.sing)/2))
		u = h.ab * phi
	}
	u -= h.u0
	return v*h.cosr + u*h.sinr, u*h.cosr - v*h.sinr, true
}

func (h *hotine) inverse(x, y float64) (float64, float64, bool) {
	v := x*h.cosr - y*h.sinr
	u := y*h.cosr + x*h.sinr + h.u0
	q := math.Exp(-v / h.ab)
	s, t := (q-1/q)/2, (q+1/q)/2
	sin, cos := math.Sincos(u / h.ab)
	p := (sin*h.cosg + s*h.sing) / t
	if !(math.Abs(p) <= 1+tiny) {
		return outside()
	}
	if 1-math.Abs(p) < tiny {
		return 0, math.Copysign(half, p), true
	}
	phi := h.ell.latitude(math.Pow(h.e/math.Sqrt((1+p)/(1-p)), 1/h.b))
	return -math.Atan2(s*h.cosg-sin*h.sing, cos) / h.b, phi, true
}
