package srs

import "math"

// lambertAzimuthal is the azimuthal equal area projection.
type lambertAzimuthal struct {
	ell      ellipsoid
	polar    float64 // 1 or -1 if the origin is a pole
	pole     float64 // authalic(1)
	r, d     float64
	sin, cos float64 // of the authalic latitude of the origin
}

func newLambertAzimuthal(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	l := &lambertAzimuthal{ell: e, pole: e.authalic(1)}
	l.r = math.Sqrt(l.pole / 2)
	sin, cos := math.Sincos(phi)
	if half-math.Abs(phi) < tiny {
		l.polar = math.Copysign(1, phi)
	} else {
		l.sin = e.authalic(sin) / l.pole
		l.cos = math.Sqrt(1 - l.sin*l.sin)
		l.d = cos * e.radius(sin) / (l.r * l.cos)
	}
	return setup{kernel: l, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

// spherical runs the formulas of a sphere with the same area as the ellipsoid.
func spherical(make func(ellipsoid, []float64) (setup, bool)) func(ellipsoid, []float64) (setup, bool) {
	return func(e ellipsoid, v []float64) (setup, bool) {
		radius := math.Sqrt(e.authalic(1) / 2)
		e.e, e.es, e.one, e.n = 0, 0, 1, 0
		s, ok := make(e, v)
		s.stretch = radius
		return s, ok
	}
}

func (l *lambertAzimuthal) forward(lam, phi float64) (float64, float64, bool) {
	q := l.ell.authalic(math.Sin(phi))
	sinl, cosl := math.Sincos(lam)
	if l.polar != 0 {
		rho := math.Sqrt(max(0, l.pole-l.polar*q))
		return rho * sinl, -l.polar * rho * cosl, half+l.polar*phi > tiny
	}
	sin := q / l.pole
	cos := math.Sqrt(max(0, 1-sin*sin))
	b := 1 + l.sin*sin + l.cos*cos*cosl
	if !(b > tiny) {
		return outside()
	}
	b = l.r * math.Sqrt(2/b)
	return b * l.d * cos * sinl, b / l.d * (l.cos*sin - l.sin*cos*cosl), true
}

func (l *lambertAzimuthal) inverse(x, y float64) (float64, float64, bool) {
	if l.polar != 0 {
		rho := math.Hypot(x, y)
		phi, ok := l.ell.fromAuthalic(l.polar * (l.pole - rho*rho))
		if rho == 0 {
			return 0, phi, ok
		}
		return math.Atan2(x, -l.polar*y), phi, ok
	}
	x, y = x/l.d, y*l.d
	rho := math.Hypot(x, y)
	if rho < 1e-15 {
		phi, ok := l.ell.fromAuthalic(l.pole * l.sin)
		return 0, phi, ok
	}
	if !(rho <= 2*l.r) {
		return outside()
	}
	sin, cos := math.Sincos(2 * math.Asin(rho/(2*l.r)))
	phi, ok := l.ell.fromAuthalic(l.pole * (cos*l.sin + y*sin*l.cos/rho))
	return math.Atan2(x*sin, rho*l.cos*cos-y*l.sin*sin), phi, ok
}

// cylindrical is the equidistant cylindrical projection.
type cylindrical struct {
	mer meridian
	k   float64
}

func newEquidistantCylindrical(e ellipsoid, v []float64) (setup, bool) {
	sin, cos := math.Sincos(v[0] * e.unit)
	return setup{kernel: &cylindrical{newMeridian(&e), cos * e.radius(sin)}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, cos > tiny
}

func newEquidistantCylindricalSphere(e ellipsoid, v []float64) (setup, bool) {
	e.e, e.es, e.one, e.n = 0, 0, 1, 0
	return newEquidistantCylindrical(e, v)
}

func (c *cylindrical) forward(lam, phi float64) (float64, float64, bool) {
	return c.k * lam, c.mer.distance(phi), true
}

func (c *cylindrical) inverse(x, y float64) (float64, float64, bool) {
	return x / c.k, c.mer.latitude(y), true
}

// cylindricalArea is the equal area cylindrical projection.
type cylindricalArea struct {
	ell ellipsoid
	k   float64
}

func newCylindricalEqualArea(e ellipsoid, v []float64) (setup, bool) {
	sin, cos := math.Sincos(v[0] * e.unit)
	return setup{kernel: &cylindricalArea{e, cos * e.radius(sin)}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, cos > tiny
}

func (c *cylindricalArea) forward(lam, phi float64) (float64, float64, bool) {
	return c.k * lam, c.ell.authalic(math.Sin(phi)) / (2 * c.k), true
}

func (c *cylindricalArea) inverse(x, y float64) (float64, float64, bool) {
	phi, ok := c.ell.fromAuthalic(2 * c.k * y)
	return x / c.k, phi, ok
}

// krovakCone is the oblique conic conformal projection of the Czech Republic and Slovakia. The first
// coordinate is the southing and the second one the westing.
type krovakCone struct {
	ell            ellipsoid
	alpha, c       float64 // isometric latitude on the sphere: alpha psi + c
	n, k           float64 // rho = k * tan(45° - s/2)^n
	sin, cos       float64 // of the co-latitude of the axis
	modified       bool
	metres, x0, y0 float64
	coefficients   [10]float64
}

func newKrovak(e ellipsoid, v []float64) (setup, bool) {
	phi, colatitude, parallel, scale := v[0]*e.unit, v[2]*e.unit, v[3]*e.unit, v[4]
	sin, cos := math.Sincos(phi)
	k := &krovakCone{ell: e, alpha: math.Sqrt(1 + e.es*cos*cos*cos*cos/e.one)}
	k.c = math.Atanh(sin/k.alpha) + k.alpha*math.Log(e.small(phi))
	k.n = math.Sin(parallel)
	k.k = scale * math.Sqrt(e.one) * e.radius(sin) * e.radius(sin) / math.Tan(parallel) * math.Pow(math.Tan(parallel/2+quarter), k.n)
	k.sin, k.cos = math.Sincos(colatitude)
	if len(v) > 7 {
		k.modified = true
		k.metres, k.x0, k.y0 = e.a, v[7]*e.linear, v[8]*e.linear
		copy(k.coefficients[:], v[9:])
	}
	return setup{kernel: k, lam: v[1] * e.unit, x: v[6], y: v[5], sx: 1, sy: 1}, scale > 0 && k.n > tiny && parallel < half-tiny
}

func (k *krovakCone) forward(lam, phi float64) (float64, float64, bool) {
	psi := k.c - k.alpha*math.Log(k.ell.small(phi))
	sin, cos := math.Tanh(psi), 1/math.Cosh(psi)
	sinl, cosl := math.Sincos(-k.alpha * lam)
	s := k.cos*sin + k.sin*cos*cosl
	d := math.Atan2(cos*sinl, k.cos*cos*cosl-k.sin*sin)
	rho := k.k * math.Exp(-k.n*math.Atanh(s))
	// d counts from the pole of the cone away from the north pole.
	y, x := math.Sincos(k.n * d)
	x, y = rho*x, rho*y
	if k.modified {
		dx, dy := k.correction(x, y)
		x, y = x-dx, y-dy
	}
	return x, y, 1-math.Abs(s) > 1e-14
}

func (k *krovakCone) inverse(x, y float64) (float64, float64, bool) {
	if k.modified {
		dx, dy := k.correction(x, y)
		x, y = x+dx, y+dy
	}
	rho := math.Hypot(x, y)
	if rho == 0 {
		return outside()
	}
	d := math.Atan2(y, x) / k.n
	psi := math.Log(k.k/rho) / k.n
	sin, cos := math.Tanh(psi), 1/math.Cosh(psi)
	sind, cosd := math.Sincos(d)
	u := k.cos*sin - k.sin*cos*cosd
	lam := math.Atan2(cos*sind, k.sin*sin+k.cos*cos*cosd)
	return -lam / k.alpha, k.ell.latitude(math.Exp((k.c - math.Atanh(u)) / k.alpha)), true
}

func (k *krovakCone) correction(x, y float64) (float64, float64) {
	c := &k.coefficients
	x, y = x*k.metres-k.x0, y*k.metres-k.y0
	x2, y2 := x*x, y*y
	x4, y4 := x2*x2, y2*y2
	dx := c[0] + c[2]*x - c[3]*y - 2*c[5]*x*y + c[4]*(x2-y2) + c[6]*x*(x2-3*y2) - c[7]*y*(3*x2-y2) + 4*c[8]*x*y*(x2-y2) + c[9]*(x4+y4-6*x2*y2)
	dy := c[1] + c[2]*y + c[3]*x + 2*c[4]*x*y + c[5]*(x2-y2) + c[7]*x*(x2-3*y2) + c[6]*y*(3*x2-y2) - 4*c[9]*x*y*(x2-y2) + c[8]*(x4+y4-6*x2*y2)
	return dx / k.metres, dy / k.metres
}

// krovakNorth has the westing and the southing with the opposite sign.
type krovakNorth struct {
	krovakCone
	x, y float64 // false southing and westing
}

func newKrovakNorth(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newKrovak(e, v)
	unit := e.linear / e.a
	return setup{kernel: &krovakNorth{*s.kernel.(*krovakCone), s.x * unit, s.y * unit}, lam: s.lam, sx: 1, sy: 1}, ok
}

func (k *krovakNorth) forward(lam, phi float64) (float64, float64, bool) {
	x, y, ok := k.krovakCone.forward(lam, phi)
	return -y - k.y, -x - k.x, ok
}

func (k *krovakNorth) inverse(x, y float64) (float64, float64, bool) {
	return k.krovakCone.inverse(-y-k.x, -x-k.y)
}

// polyconic is the American polyconic projection.
type polyconic struct {
	ell ellipsoid
	mer meridian
	m0  float64
}

func newPolyconic(e ellipsoid, v []float64) (setup, bool) {
	p := &polyconic{ell: e, mer: newMeridian(&e)}
	p.m0 = p.mer.distance(v[0] * e.unit)
	return setup{kernel: p, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func (p *polyconic) forward(lam, phi float64) (float64, float64, bool) {
	if math.Abs(phi) <= tiny {
		return lam, -p.m0, true
	}
	sin, cos := math.Sincos(phi)
	m := 0.0
	if cos > tiny {
		m = cos * p.ell.radius(sin) / sin
	}
	s, c := math.Sincos(lam * sin / 2)
	return m * 2 * s * c, p.mer.distance(phi) - p.m0 + m*2*s*s, true
}

func (p *polyconic) inverse(x, y float64) (float64, float64, bool) {
	y += p.m0
	if math.Abs(y) <= tiny {
		return x, 0, true
	}
	r := x*x + y*y
	phi := y
	es := p.ell.es
	for range 30 {
		sin, cos := math.Sincos(phi)
		if math.Abs(cos) < 1e-12 {
			return outside()
		}
		w := math.Sqrt(1 - es*sin*sin)
		c := sin * w / cos
		ml := p.mer.distance(phi)
		mlb := ml*ml + r
		w = p.ell.one / (w * w * w)
		sc := sin * cos
		d := (ml + ml + c*mlb - 2*y*(c*ml+1)) / (es*sc*(mlb-2*y*ml)/c + 2*(y-ml)*(c*w-1/sc) - w - w)
		phi += d
		if math.Abs(d) <= 1e-14 {
			break
		}
	}
	sin, cos := math.Sincos(phi)
	v := x * sin / (cos * p.ell.radius(sin))
	if !(math.Abs(v) <= 1) {
		return outside()
	}
	return math.Asin(v) / sin, phi, true
}

// bonne is the equal area pseudoconic projection.
type bonne struct {
	ell     ellipsoid
	mer     meridian
	am1, m1 float64
}

func newBonne(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin, cos := math.Sincos(phi)
	b := &bonne{ell: e, mer: newMeridian(&e), am1: cos * e.radius(sin) / sin}
	b.m1 = b.mer.distance(phi)
	return setup{kernel: b, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, math.Abs(sin) > tiny
}

func newBonneSouth(e ellipsoid, v []float64) (setup, bool) {
	s, ok := newBonne(e, v)
	s.sx, s.sy = -1, -1
	return s, ok
}

func (b *bonne) forward(lam, phi float64) (float64, float64, bool) {
	rho := b.am1 + b.m1 - b.mer.distance(phi)
	if math.Abs(rho) <= tiny {
		return 0, b.am1, true
	}
	sin, cos := math.Sincos(phi)
	sin, cos = math.Sincos(cos * lam * b.ell.radius(sin) / rho)
	return rho * sin, b.am1 - rho*cos, true
}

func (b *bonne) inverse(x, y float64) (float64, float64, bool) {
	y = b.am1 - y
	rho := math.Copysign(math.Hypot(x, y), b.am1)
	phi := b.mer.latitude(b.am1 + b.m1 - rho)
	if half-math.Abs(phi) <= tiny {
		return 0, phi, math.Abs(phi) <= half+tiny
	}
	if b.am1 < 0 {
		x, y = -x, -y
	}
	sin, cos := math.Sincos(phi)
	return rho * math.Atan2(x, y) / (cos * b.ell.radius(sin)), phi, math.Abs(phi) < half
}

// guam is the simplified azimuthal equidistant projection of Guam.
type guam struct {
	ell ellipsoid
	mer meridian
	m0  float64
}

func newGuam(e ellipsoid, v []float64) (setup, bool) {
	g := &guam{ell: e, mer: newMeridian(&e)}
	g.m0 = g.mer.distance(v[0] * e.unit)
	return setup{kernel: g, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func (g *guam) forward(lam, phi float64) (float64, float64, bool) {
	sin, cos := math.Sincos(phi)
	nu := g.ell.radius(sin)
	return lam * cos * nu, g.mer.distance(phi) - g.m0 + lam*lam*cos*sin*nu/2, true
}

func (g *guam) inverse(x, y float64) (float64, float64, bool) {
	phi := g.mer.latitude(g.m0 + y)
	sin, cos := math.Sincos(phi)
	return refine(g, x, y, x/(cos*g.ell.radius(sin)), phi)
}

// azimuthalEquidistant is the modified projection of Micronesia.
type azimuthalEquidistant struct {
	ell      ellipsoid
	sin, cos float64
	nu, g, h float64
	k        float64 // e² nu sin
}

func newModifiedAzimuthalEquidistant(e ellipsoid, v []float64) (setup, bool) {
	sin, cos := math.Sincos(v[0] * e.unit)
	h := e.e / math.Sqrt(e.one)
	nu := e.radius(sin)
	a := &azimuthalEquidistant{ell: e, sin: sin, cos: cos, nu: nu, g: h * sin, h: h * cos, k: e.es * nu * sin}
	return setup{kernel: a, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, cos > tiny
}

func (a *azimuthalEquidistant) forward(lam, phi float64) (float64, float64, bool) {
	sin, cos := math.Sincos(phi)
	t := math.Atan2(a.ell.one*sin+a.k/a.ell.radius(sin), cos)
	sint, cost := math.Sincos(t)
	sinl, cosl := math.Sincos(lam)
	sina, cosa := sinl*cost, a.cos*sint-a.sin*cost*cosl
	r := math.Hypot(sina, cosa)
	if r < 1e-15 {
		return 0, 0, true
	}
	sina, cosa = sina/r, cosa/r
	s := asin(r)
	h := a.h * cosa
	h2, s2 := h*h, s*s
	c := a.nu * s * (1 + s2*(-h2*(1-h2)/6+s*(a.g*h*(1-2*h2)/8+s*((h2*(4-7*h2)-3*a.g*a.g*(1-7*h2))/120-s*a.g*h/48))))
	return c * sina, c * cosa, true
}

func (a *azimuthalEquidistant) inverse(x, y float64) (float64, float64, bool) {
	return refine(a, x, y, x/(a.nu*a.cos), asin(a.sin)+y)
}

// laborde is the oblique Mercator projection of Madagascar.
type laborde struct {
	ell        ellipsoid
	phi0, chi0 float64
	r, a, c    float64
	ca, cb     float64
}

func newLaborde(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin, cos := math.Sincos(phi)
	nu := e.radius(sin)
	rho := e.one * nu * nu * nu
	l := &laborde{ell: e, phi0: phi, r: v[3] * math.Sqrt(nu*rho)}
	l.chi0 = math.Atan(math.Sqrt(rho/nu) * math.Tan(phi))
	l.a = sin / math.Sin(l.chi0)
	l.c = math.Asinh(math.Tan(l.chi0)) + l.a*math.Log(e.small(phi))
	sin2, cos2 := math.Sincos(2 * v[2] * e.unit)
	l.ca, l.cb = (1-cos2)/(12*l.r*l.r), sin2/(12*l.r*l.r)
	return setup{kernel: l, lam: v[1] * e.unit, x: v[4], y: v[5], sx: 1, sy: 1}, v[3] > 0 && math.Abs(sin) > tiny && cos > tiny
}

func (l *laborde) forward(lam, phi float64) (float64, float64, bool) {
	chi := math.Atan(math.Sinh(l.c - l.a*math.Log(l.ell.small(phi))))
	sin, cos := math.Sincos(chi)
	sin2, cos2, a2 := sin*sin, cos*cos, l.a*l.a
	i4 := l.a * cos
	i2 := l.a * i4 * sin / 2
	i3 := i2 * a2 * (5*cos2 - sin2) / 12
	i6 := i4 * a2
	i5 := i6 * (cos2 - sin2) / 6
	i6 *= a2 * (5*cos2*cos2 + sin2*(sin2-18*cos2)) / 120
	t := lam * lam
	x := l.r * lam * (i4 + t*(i5+t*i6))
	y := l.r * (chi - l.chi0 + t*(i2+t*i3))
	v1, v2 := 3*x*y*y-x*x*x, y*y*y-3*x*x*y
	return x + l.ca*v1 + l.cb*v2, y + l.ca*v2 - l.cb*v1, half-math.Abs(phi) > tiny
}

func (l *laborde) inverse(x, y float64) (float64, float64, bool) {
	return refine(l, x, y, x/(l.a*math.Cos(l.chi0)*l.r), l.phi0+y/l.r)
}

// newZealand is the map grid of New Zealand, a polynomial of complex numbers.
type newZealand struct{ phi0 float64 }

var (
	newZealandPsi = [...]float64{0.6399175073, -0.1358797613, 0.063294409, -0.02526853, 0.0117879, -0.0055161, 0.0026906, -0.001333, 0.00067, -0.00034}
	newZealandPhi = [...]float64{1.5627014243, 0.5185406398, -0.03333098, -0.1052906, -0.0368594, 0.007317, 0.01220, 0.00394, -0.0013}
	newZealandB   = [...]complex128{0.7557853228, 0.249204646 + 0.003371507i, -0.001541739 + 0.041058560i, -0.10162907 + 0.01727609i,
		-0.26623489 - 0.36249218i, -0.6870983 - 1.1651967i}
)

// fifth is how many units of 100000 arc seconds a radian has.
const fifth = 2.062648062470963551564733573

func newNewZealandMapGrid(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: &newZealand{v[0] * e.unit}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func (z *newZealand) forward(lam, phi float64) (float64, float64, bool) {
	d, psi := (phi-z.phi0)*fifth, 0.0
	for i := len(newZealandPsi) - 1; i >= 0; i-- {
		psi = (psi + newZealandPsi[i]) * d
	}
	v, _ := newZealandGrid(complex(psi, lam))
	return imag(v), real(v), true
}

// newZealandGrid returns the polynomial and its derivative.
func newZealandGrid(z complex128) (v, d complex128) {
	for i := len(newZealandB) - 1; i >= 0; i-- {
		v = v*z + newZealandB[i]
		d = d*z + complex(float64(i+1), 0)*newZealandB[i]
	}
	return v * z, d
}

func (z *newZealand) inverse(x, y float64) (float64, float64, bool) {
	target := complex(y, x)
	p := target / newZealandB[0]
	for range 30 {
		v, d := newZealandGrid(p)
		step := (target - v) / d
		p += step
		if math.Abs(real(step))+math.Abs(imag(step)) < 1e-14 {
			phi := 0.0
			for i := len(newZealandPhi) - 1; i >= 0; i-- {
				phi = (phi + newZealandPhi[i]) * real(p)
			}
			return imag(p), z.phi0 + phi/fifth, true
		}
	}
	return outside()
}

// tunisia is the grid of the mines in Tunisia, which is linear in grads.
type tunisia struct{ phi0, km float64 }

const grad = math.Pi / 200

func newTunisiaMiningGrid(e ellipsoid, v []float64) (setup, bool) {
	return setup{kernel: &tunisia{v[0] * e.unit, 1000 / e.a}, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, true
}

func (t *tunisia) forward(lam, phi float64) (float64, float64, bool) {
	k := 0.010015
	if phi < t.phi0 {
		k = 0.01002
	}
	return lam / grad / 0.012185 * t.km, (phi - t.phi0) / grad / k * t.km, true
}

func (t *tunisia) inverse(x, y float64) (float64, float64, bool) {
	k := 0.010015
	if y < 0 {
		k = 0.01002
	}
	return x / t.km * 0.012185 * grad, t.phi0 + y/t.km*k*grad, true
}

// colombia is the projection for the towns of Colombia, on a plane at their height.
type colombia struct {
	ell                       ellipsoid
	phi0, h, rho0, a, b, c, d float64
}

func newColombiaUrban(e ellipsoid, v []float64) (setup, bool) {
	phi := v[0] * e.unit
	sin := math.Sin(phi)
	nu := e.radius(sin)
	c := &colombia{ell: e, phi0: phi, h: v[4] * e.linear / e.a, rho0: e.one * nu * nu * nu}
	c.a = 1 + c.h/nu
	c.b = math.Tan(phi) / (2 * c.rho0 * nu)
	c.c = 1 + c.h
	c.d = c.rho0 * (1 + c.h/e.one)
	return setup{kernel: c, lam: v[1] * e.unit, x: v[2], y: v[3], sx: 1, sy: 1}, math.Abs(phi) < half-tiny
}

func (c *colombia) forward(lam, phi float64) (float64, float64, bool) {
	sin, cos := math.Sincos(phi)
	l := lam * c.ell.radius(sin) * cos
	nu := c.ell.radius(math.Sin((phi + c.phi0) / 2))
	g := 1 + c.h/(c.ell.one*nu*nu*nu)
	return c.a * l, g * c.rho0 * (phi - c.phi0 + c.b*l*l), true
}

func (c *colombia) inverse(x, y float64) (float64, float64, bool) {
	phi := c.phi0 + y/c.d - c.b*(x/c.c)*(x/c.c)
	sin, cos := math.Sincos(phi)
	return refine(c, x, y, x/(c.c*c.ell.radius(sin)*cos), phi)
}

// equalEarth is the Equal Earth projection, an equal area pseudocylindrical one.
type equalEarth struct {
	ell  ellipsoid
	pole float64
	r    float64
}

const (
	equalEarth1 = 1.340264
	equalEarth2 = -0.081106
	equalEarth3 = 0.000893
	equalEarth4 = 0.003796
	equalEarthM = 0.86602540378443864676
)

func newEqualEarth(e ellipsoid, v []float64) (setup, bool) {
	k := &equalEarth{ell: e, pole: e.authalic(1)}
	k.r = math.Sqrt(k.pole / 2)
	return setup{kernel: k, lam: v[0] * e.unit, x: v[1], y: v[2], sx: 1, sy: 1}, true
}

func (e *equalEarth) forward(lam, phi float64) (float64, float64, bool) {
	t := asin(equalEarthM * e.ell.authalic(math.Sin(phi)) / e.pole)
	t2 := t * t
	t6 := t2 * t2 * t2
	x := lam * math.Cos(t) / (equalEarthM * (equalEarth1 + 3*equalEarth2*t2 + t6*(7*equalEarth3+9*equalEarth4*t2)))
	return e.r * x, e.r * t * (equalEarth1 + equalEarth2*t2 + t6*(equalEarth3+equalEarth4*t2)), true
}

func (e *equalEarth) inverse(x, y float64) (float64, float64, bool) {
	x, y = x/e.r, y/e.r
	if !(math.Abs(y) <= 1.3173627591575) {
		return outside()
	}
	t := y
	for range 20 {
		t2 := t * t
		t6 := t2 * t2 * t2
		d := equalEarth1 + 3*equalEarth2*t2 + t6*(7*equalEarth3+9*equalEarth4*t2)
		step := (t*(equalEarth1+equalEarth2*t2+t6*(equalEarth3+equalEarth4*t2)) - y) / d
		t -= step
		if math.Abs(step) < 1e-15 {
			break
		}
	}
	t2 := t * t
	t6 := t2 * t2 * t2
	lam := equalEarthM * x * (equalEarth1 + 3*equalEarth2*t2 + t6*(7*equalEarth3+9*equalEarth4*t2)) / math.Cos(t)
	phi, ok := e.ell.fromAuthalic(e.pole * math.Sin(t) / equalEarthM)
	return lam, phi, ok && math.Abs(lam) <= math.Pi+1e-9
}
