//! Projection methods of a few countries, and those with equal areas.

use std::f64::consts::PI;

use super::common::{HALF, Meridian, QUARTER, TINY, asin, meridian, outside, refine};
use super::transform::{Ellipsoid, Kernel, Place, Setup};

/// The azimuthal equal area projection.
#[derive(Default)]
struct LambertAzimuthal {
    ell: Ellipsoid,
    /// 1 or -1 if the origin is a pole
    polar: f64,
    /// authalic(1)
    pole: f64,
    r: f64,
    d: f64,
    /// of the authalic latitude of the origin
    sin: f64,
    cos: f64,
}

pub(super) fn lambert_azimuthal(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let mut l = LambertAzimuthal { ell: *e, pole: e.authalic(1.0), ..Default::default() };
	l.r = (l.pole / 2.0).sqrt();
	let (mut sin, mut cos) = phi.sin_cos();
	if HALF-phi.abs() < TINY {
		l.polar = 1.0.copysign(phi);
	} else {
		l.sin = e.authalic(sin) / l.pole;
		l.cos = (1.0 - l.sin*l.sin).sqrt();
		l.d = cos * e.radius(sin) / (l.r * l.cos);
	}
	return (Setup::new(l, v[1] * e.unit, v[2], v[3]), true);
}

/// Makes a projection with the formulas of a sphere that has the same area as the ellipsoid.
fn spherical(f: fn(&Ellipsoid, &[f64]) -> (Setup, bool), e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut s, ok) = f(&e.sphere(), v);
	s.stretch = (e.authalic(1.0) / 2.0).sqrt();
	(s, ok)
}

pub(super) fn lambert_azimuthal_sphere(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	spherical(lambert_azimuthal, e, v)
}

pub(super) fn cylindrical_equal_area_sphere(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	spherical(cylindrical_equal_area, e, v)
}

impl Kernel for LambertAzimuthal {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut q = self.ell.authalic(phi.sin());
	let (mut sinl, mut cosl) = lam.sin_cos();
	if self.polar != 0.0 {
		let mut rho = 0.0.max(self.pole-self.polar*q).sqrt();
		return (rho * sinl, -self.polar * rho * cosl, half+self.polar*phi > TINY);
	}
	let mut sin = q / self.pole;
	let mut cos = 0.0.max(1.0-sin*sin).sqrt();
	let mut b = 1.0 + self.sin*sin + self.cos*cos*cosl;
	if !(b > TINY) {
		return outside();
	}
	b = self.r * (2.0/b).sqrt();
	return (b * self.d * cos * sinl, b / self.d * (self.cos*sin - self.sin*cos*cosl), true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	if self.polar != 0.0 {
		let mut rho = x.hypot(y);
		let (mut phi, mut ok) = self.ell.fromAuthalic(self.polar * (self.pole - rho*rho));
		if rho == 0.0 {
			return (0.0, phi, ok);
		}
		return (x.atan2(-self.polar*y), phi, ok);
	}
	(x, y) = (x/self.d, y*self.d);
	let mut rho = x.hypot(y);
	if rho < 1e-15 {
		let (mut phi, mut ok) = self.ell.fromAuthalic(self.pole * self.sin);
		return (0.0, phi, ok);
	}
	if !(rho <= 2.0*self.r) {
		return outside();
	}
	let (mut sin, mut cos) = (2.0 * (rho/(2.0*self.r)).asin()).sin_cos();
	let (mut phi, mut ok) = self.ell.fromAuthalic(self.pole * (cos*self.sin + y*sin*self.cos/rho));
	return ((x*sin).atan2(rho*self.cos*cos-y*self.sin*sin), phi, ok);
}

}

/// The equidistant cylindrical projection.
#[derive(Default)]
struct Cylindrical {
    mer: Meridian,
    k: f64,
}

pub(super) fn equidistant_cylindrical(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut sin, mut cos) = (v[0] * e.unit).sin_cos();
	return (Setup::new(Cylindrical { mer: meridian(&e), k: cos * e.radius(sin) }, v[1] * e.unit, v[2], v[3]), cos > TINY);
}

pub(super) fn equidistant_cylindrical_sphere(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	equidistant_cylindrical(&e.sphere(), v)
}

impl Kernel for Cylindrical {
fn forward(&self, lam: f64, phi: f64) -> Place {
	return (self.k * lam, self.mer.distance(phi), true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	return (x / self.k, self.mer.latitude(y), true);
}

}

/// The equal area cylindrical projection.
#[derive(Default)]
struct CylindricalArea {
    ell: Ellipsoid,
    k: f64,
}

pub(super) fn cylindrical_equal_area(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut sin, mut cos) = (v[0] * e.unit).sin_cos();
	return (Setup::new(CylindricalArea { ell: *e, k: cos * e.radius(sin) }, v[1] * e.unit, v[2], v[3]), cos > TINY);
}

impl Kernel for CylindricalArea {
fn forward(&self, lam: f64, phi: f64) -> Place {
	return (self.k * lam, self.ell.authalic(phi.sin()) / (2.0 * self.k), true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let (mut phi, mut ok) = self.ell.fromAuthalic(2.0 * self.k * y);
	return (x / self.k, phi, ok);
}

}

/// The oblique conic conformal projection of the Czech Republic and Slovakia. The first
/// coordinate is the southing and the second one the westing.
#[derive(Default)]
struct KrovakCone {
    ell: Ellipsoid,
    /// isometric latitude on the sphere: alpha psi + c
    alpha: f64,
    c: f64,
    /// rho = k * tan(45° - s/2)^n
    n: f64,
    k: f64,
    /// of the co-latitude of the axis
    sin: f64,
    cos: f64,
    modified: Bool,
    metres: f64,
    x0: f64,
    y0: f64,
    coefficients: [f64; 10],
}

pub(super) fn krovak(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (k, ok) = krovak_cone(e, v);
	(Setup::new(k, v[1] * e.unit, v[6], v[5]), ok)
}

fn krovak_cone(e: &Ellipsoid, v: &[f64]) -> (KrovakCone, bool) {
	let (mut phi, mut colatitude, mut parallel, mut scale) = (v[0]*e.unit, v[2]*e.unit, v[3]*e.unit, v[4]);
	let (mut sin, mut cos) = phi.sin_cos();
	let mut k = KrovakCone { ell: *e, alpha: (1.0 + e.es*cos*cos*cos*cos/e.one).sqrt(), ..Default::default() };
	k.c = (sin/k.alpha).atanh() + k.alpha*e.small(phi).ln();
	k.n = parallel.sin();
	k.k = scale * e.one.sqrt() * e.radius(sin) * e.radius(sin) / parallel.tan() * ((parallel/2.0+QUARTER).tan()).powf(k.n);
	(k.sin, k.cos) = colatitude.sin_cos();
	if v.len() > 7 {
		k.modified = true;
		(k.metres, k.x0, k.y0) = (e.a, v[7]*e.linear, v[8]*e.linear);
		k.coefficients.copy_from_slice(&v[9..]);
	}
	return (k, scale > 0.0 && k.n > TINY && parallel < HALF-TINY);
}

impl Kernel for KrovakCone {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut psi = self.c - self.alpha*self.ell.small(phi).ln();
	let (mut sin, mut cos) = (psi.tanh(), 1.0/psi.cosh());
	let (mut sinl, mut cosl) = (-self.alpha * lam).sin_cos();
	let mut s = self.cos*sin + self.sin*cos*cosl;
	let mut d = (cos*sinl).atan2(self.cos*cos*cosl-self.sin*sin);
	let mut rho = self.k * (-self.n*s.atanh()).exp();
	// d counts from the pole of the cone away from the north pole.
	let (mut y, mut x) = (self.n * d).sin_cos();
	(x, y) = (rho*x, rho*y);
	if self.modified {
		let (mut dx, mut dy) = self.correction(x, y);
		(x, y) = (x-dx, y-dy);
	}
	return (x, y, 1.0-s.abs() > 1e-14);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	if self.modified {
		let (mut dx, mut dy) = self.correction(x, y);
		(x, y) = (x+dx, y+dy);
	}
	let mut rho = x.hypot(y);
	if rho == 0.0 {
		return outside();
	}
	let mut d = y.atan2(x) / self.n;
	let mut psi = (self.k/rho).ln() / self.n;
	let (mut sin, mut cos) = (psi.tanh(), 1.0/psi.cosh());
	let (mut sind, mut cosd) = d.sin_cos();
	let mut u = self.cos*sin - self.sin*cos*cosd;
	let mut lam = (cos*sind).atan2(self.sin*sin+self.cos*cos*cosd);
	return (-lam / self.alpha, self.ell.latitude(((self.c - u.atanh()) / self.alpha).exp()), true);
}

}

impl KrovakCone {
fn correction(&self, mut x: f64, mut y: f64) -> (f64, f64) {
	let mut c = &self.coefficients;
	(x, y) = (x*self.metres-self.x0, y*self.metres-self.y0);
	let (mut x2, mut y2) = (x*x, y*y);
	let (mut x4, mut y4) = (x2*x2, y2*y2);
	let mut dx = c[0] + c[2]*x - c[3]*y - 2.0*c[5]*x*y + c[4]*(x2-y2) + c[6]*x*(x2-3.0*y2) - c[7]*y*(3.0*x2-y2) + 4.0*c[8]*x*y*(x2-y2) + c[9]*(x4+y4-6.0*x2*y2);
	let mut dy = c[1] + c[2]*y + c[3]*x + 2.0*c[4]*x*y + c[5]*(x2-y2) + c[7]*x*(x2-3.0*y2) + c[6]*y*(3.0*x2-y2) - 4.0*c[9]*x*y*(x2-y2) + c[8]*(x4+y4-6.0*x2*y2);
	return (dx / self.metres, dy / self.metres);
}

}

/// Has the westing and the southing with the opposite sign.
#[derive(Default)]
struct KrovakNorth {
    inner: KrovakCone,
    /// false southing and westing
    x: f64,
    y: f64,
}

pub(super) fn krovak_north(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (inner, ok) = krovak_cone(e, v);
	let unit = e.linear / e.a;
	let k = KrovakNorth { inner, x: v[6] * unit, y: v[5] * unit };
	(Setup::new(k, v[1] * e.unit, 0.0, 0.0), ok)
}

impl Kernel for KrovakNorth {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut x, mut y, mut ok) = self.inner.forward(lam, phi);
	return (-y - self.y, -x - self.x, ok);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	return self.inner.inverse(-y-self.x, -x-self.y);
}

}

/// The American polyconic projection.
#[derive(Default)]
struct Polyconic {
    ell: Ellipsoid,
    mer: Meridian,
    m0: f64,
}

pub(super) fn polyconic(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut p = Polyconic { ell: *e, mer: meridian(&e), ..Default::default() };
	p.m0 = p.mer.distance(v[0] * e.unit);
	return (Setup::new(p, v[1] * e.unit, v[2], v[3]), true);
}

impl Kernel for Polyconic {
fn forward(&self, lam: f64, phi: f64) -> Place {
	if phi.abs() <= TINY {
		return (lam, -self.m0, true);
	}
	let (mut sin, mut cos) = phi.sin_cos();
	let mut m = 0.0;
	if cos > TINY {
		m = cos * self.ell.radius(sin) / sin;
	}
	let (mut s, mut c) = (lam * sin / 2.0).sin_cos();
	return (m * 2.0 * s * c, self.mer.distance(phi) - self.m0 + m*2.0*s*s, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	y += self.m0;
	if y.abs() <= TINY {
		return (x, 0.0, true);
	}
	let mut r = x*x + y*y;
	let mut phi = y;
	let mut es = self.ell.es;
	for _ in 0..30 {
		let (mut sin, mut cos) = phi.sin_cos();
		if cos.abs() < 1e-12 {
			return outside();
		}
		let mut w = (1.0 - es*sin*sin).sqrt();
		let mut c = sin * w / cos;
		let mut ml = self.mer.distance(phi);
		let mut mlb = ml*ml + r;
		w = self.ell.one / (w * w * w);
		let mut sc = sin * cos;
		let mut d = (ml + ml + c*mlb - 2.0*y*(c*ml+1.0)) / (es*sc*(mlb-2.0*y*ml)/c + 2.0*(y-ml)*(c*w-1.0/sc) - w - w);
		phi += d;
		if d.abs() <= 1e-14 {
			break;
		}
	}
	let (mut sin, mut cos) = phi.sin_cos();
	let mut v = x * sin / (cos * self.ell.radius(sin));
	if !(v.abs() <= 1.0) {
		return outside();
	}
	return (v.asin() / sin, phi, true);
}

}

/// The equal area pseudoconic projection.
#[derive(Default)]
struct Bonne {
    ell: Ellipsoid,
    mer: Meridian,
    am1: f64,
    m1: f64,
}

pub(super) fn bonne(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let (mut sin, mut cos) = phi.sin_cos();
	let mut b = Bonne { ell: *e, mer: meridian(&e), am1: cos * e.radius(sin) / sin, ..Default::default() };
	b.m1 = b.mer.distance(phi);
	return (Setup::new(b, v[1] * e.unit, v[2], v[3]), sin.abs() > TINY);
}

pub(super) fn bonne_south(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut s, mut ok) = bonne(e, v);
	(s.sx, s.sy) = (-1.0, -1.0);
	return (s, ok);
}

impl Kernel for Bonne {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut rho = self.am1 + self.m1 - self.mer.distance(phi);
	if rho.abs() <= TINY {
		return (0.0, self.am1, true);
	}
	let (mut sin, mut cos) = phi.sin_cos();
	(sin, cos) = (cos * lam * self.ell.radius(sin) / rho).sin_cos();
	return (rho * sin, self.am1 - rho*cos, true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	y = self.am1 - y;
	let mut rho = x.hypot(y).copysign(self.am1);
	let mut phi = self.mer.latitude(self.am1 + self.m1 - rho);
	if HALF-phi.abs() <= TINY {
		return (0.0, phi, phi.abs() <= half+TINY);
	}
	if self.am1 < 0.0 {
		(x, y) = (-x, -y);
	}
	let (mut sin, mut cos) = phi.sin_cos();
	return (rho * x.atan2(y) / (cos * self.ell.radius(sin)), phi, phi.abs() < HALF);
}

}

/// The simplified azimuthal equidistant projection of Guam.
#[derive(Default)]
struct Guam {
    ell: Ellipsoid,
    mer: Meridian,
    m0: f64,
}

pub(super) fn guam(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut g = Guam { ell: *e, mer: meridian(&e), ..Default::default() };
	g.m0 = g.mer.distance(v[0] * e.unit);
	return (Setup::new(g, v[1] * e.unit, v[2], v[3]), true);
}

impl Kernel for Guam {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut sin, mut cos) = phi.sin_cos();
	let mut nu = self.ell.radius(sin);
	return (lam * cos * nu, self.mer.distance(phi) - self.m0 + lam*lam*cos*sin*nu/2.0, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut phi = self.mer.latitude(self.m0 + y);
	let (mut sin, mut cos) = phi.sin_cos();
	return refine(self, x, y, x/(cos*self.ell.radius(sin)), phi);
}

}

/// The modified projection of Micronesia.
#[derive(Default)]
struct AzimuthalEquidistant {
    ell: Ellipsoid,
    sin: f64,
    cos: f64,
    nu: f64,
    g: f64,
    h: f64,
    /// e² nu sin
    k: f64,
}

pub(super) fn modified_azimuthal_equidistant(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut sin, mut cos) = (v[0] * e.unit).sin_cos();
	let mut h = e.e / e.one.sqrt();
	let mut nu = e.radius(sin);
	let mut a = AzimuthalEquidistant { ell: *e, sin: sin, cos: cos, nu: nu, g: h * sin, h: h * cos, k: e.es * nu * sin };
	return (Setup::new(a, v[1] * e.unit, v[2], v[3]), cos > TINY);
}

impl Kernel for AzimuthalEquidistant {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut sin, mut cos) = phi.sin_cos();
	let mut t = (self.ell.one*sin+self.k/self.ell.radius(sin)).atan2(cos);
	let (mut sint, mut cost) = t.sin_cos();
	let (mut sinl, mut cosl) = lam.sin_cos();
	let (mut sina, mut cosa) = (sinl*cost, self.cos*sint-self.sin*cost*cosl);
	let mut r = sina.hypot(cosa);
	if r < 1e-15 {
		return (0.0, 0.0, true);
	}
	(sina, cosa) = (sina/r, cosa/r);
	let mut s = asin(r);
	let mut h = self.h * cosa;
	let (mut h2, mut s2) = (h*h, s*s);
	let mut c = self.nu * s * (1.0 + s2*(-h2*(1.0-h2)/6.0+s*(self.g*h*(1.0-2.0*h2)/8.0+s*((h2*(4.0-7.0*h2)-3.0*self.g*self.g*(1.0-7.0*h2))/120.0-s*self.g*h/48.0))));
	return (c * sina, c * cosa, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	return refine(self, x, y, x/(self.nu*self.cos), asin(self.sin)+y);
}

}

/// The oblique Mercator projection of Madagascar.
#[derive(Default)]
struct Laborde {
    ell: Ellipsoid,
    phi0: f64,
    chi0: f64,
    r: f64,
    a: f64,
    c: f64,
    ca: f64,
    cb: f64,
}

pub(super) fn laborde(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let (mut sin, mut cos) = phi.sin_cos();
	let mut nu = e.radius(sin);
	let mut rho = e.one * nu * nu * nu;
	let mut l = Laborde { ell: *e, phi0: phi, r: v[3] * (nu*rho).sqrt(), ..Default::default() };
	l.chi0 = ((rho/nu).sqrt() * phi.tan()).atan();
	l.a = sin / l.chi0.sin();
	l.c = l.chi0.tan().asinh() + l.a*e.small(phi).ln();
	let (mut sin2, mut cos2) = (2.0 * v[2] * e.unit).sin_cos();
	(l.ca, l.cb) = ((1.0-cos2)/(12.0*l.r*l.r), sin2/(12.0*l.r*l.r));
	return (Setup::new(l, v[1] * e.unit, v[4], v[5]), v[3] > 0.0 && sin.abs() > TINY && cos > TINY);
}

impl Kernel for Laborde {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut chi = ((self.c - self.a*self.ell.small(phi).ln()).sinh()).atan();
	let (mut sin, mut cos) = chi.sin_cos();
	let (mut sin2, mut cos2, mut a2) = (sin*sin, cos*cos, self.a*self.a);
	let mut i4 = self.a * cos;
	let mut i2 = self.a * i4 * sin / 2.0;
	let mut i3 = i2 * a2 * (5.0*cos2 - sin2) / 12.0;
	let mut i6 = i4 * a2;
	let mut i5 = i6 * (cos2 - sin2) / 6.0;
	i6 *= a2 * (5.0*cos2*cos2 + sin2*(sin2-18.0*cos2)) / 120.0;
	let mut t = lam * lam;
	let mut x = self.r * lam * (i4 + t*(i5+t*i6));
	let mut y = self.r * (chi - self.chi0 + t*(i2+t*i3));
	let (mut v1, mut v2) = (3.0*x*y*y-x*x*x, y*y*y-3.0*x*x*y);
	return (x + self.ca*v1 + self.cb*v2, y + self.ca*v2 - self.cb*v1, HALF-phi.abs() > TINY);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	return refine(self, x, y, x/(self.a*self.chi0.cos()*self.r), self.phi0+y/self.r);
}

}

/// The map grid of New Zealand, a polynomial of complex numbers.
#[derive(Default)]
struct NewZealand {
    phi0: f64,
}


/// How many units of 100000 arc seconds a radian has.
const FIFTH: f64 = 2.062_648_062_470_963_6;

pub(super) fn new_zealand_map_grid(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(NewZealand { phi0: v[0] * e.unit }, v[1] * e.unit, v[2], v[3]), true);
}

const ZEALAND_PSI: [f64; 10] = [
	0.6399175073, -0.1358797613, 0.063294409, -0.02526853, 0.0117879, -0.0055161, 0.0026906, -0.001333, 0.00067, -0.00034,
];
const ZEALAND_PHI: [f64; 9] = [
	1.5627014243, 0.5185406398, -0.03333098, -0.1052906, -0.0368594, 0.007317, 0.01220, 0.00394, -0.0013,
];
const ZEALAND_B: [Complex; 6] = [
	(0.7557853228, 0.0),
	(0.249204646, 0.003371507),
	(-0.001541739, 0.041058560),
	(-0.10162907, 0.01727609),
	(-0.26623489, -0.36249218),
	(-0.6870983, -1.1651967),
];

type Complex = (f64, f64);

fn times(a: Complex, b: Complex) -> Complex {
	(a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn over(a: Complex, b: Complex) -> Complex {
	let d = b.0 * b.0 + b.1 * b.1;
	((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d)
}

/// The polynomial of the grid and its derivative.
fn zealand_grid(z: Complex) -> (Complex, Complex) {
	let (mut v, mut d) = ((0.0, 0.0), (0.0, 0.0));
	for (i, b) in ZEALAND_B.iter().enumerate().rev() {
		let k = (i + 1) as f64;
		(v, d) = (times(v, z), times(d, z));
		(v, d) = ((v.0 + b.0, v.1 + b.1), (d.0 + k * b.0, d.1 + k * b.1));
	}
	(times(v, z), d)
}

impl Kernel for NewZealand {
	fn forward(&self, lam: f64, phi: f64) -> Place {
		let d = (phi - self.phi0) * FIFTH;
		let psi = ZEALAND_PSI.iter().rev().fold(0.0, |psi, c| (psi + c) * d);
		let (v, _) = zealand_grid((psi, lam));
		(v.1, v.0, true)
	}

	fn inverse(&self, x: f64, y: f64) -> Place {
		let target = (y, x);
		let mut p = over(target, ZEALAND_B[0]);
		for _ in 0..30 {
			let (v, d) = zealand_grid(p);
			let step = over((target.0 - v.0, target.1 - v.1), d);
			p = (p.0 + step.0, p.1 + step.1);
			if step.0.abs() + step.1.abs() < 1e-14 {
				let phi = ZEALAND_PHI.iter().rev().fold(0.0, |phi, c| (phi + c) * p.0);
				return (p.1, self.phi0 + phi / FIFTH, true);
			}
		}
		outside()
	}
}

/// The grid of the mines in Tunisia, which is linear in grads.
#[derive(Default)]
struct Tunisia {
    phi0: f64,
    km: f64,
}

const GRAD: f64 = PI / 200.0;

pub(super) fn tunisia_mining_grid(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(Tunisia { phi0: v[0] * e.unit, km: 1000.0 / e.a }, v[1] * e.unit, v[2], v[3]), true);
}

impl Kernel for Tunisia {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut k = 0.010015;
	if phi < self.phi0 {
		k = 0.01002;
	}
	return (lam / GRAD / 0.012185 * self.km, (phi - self.phi0) / GRAD / k * self.km, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut k = 0.010015;
	if y < 0.0 {
		k = 0.01002;
	}
	return (x / self.km * 0.012185 * GRAD, self.phi0 + y/self.km*k*GRAD, true);
}

}

/// The projection for the towns of Colombia, on a plane at their height.
#[derive(Default)]
struct Colombia {
    ell: Ellipsoid,
    phi0: f64,
    h: f64,
    rho0: f64,
    a: f64,
    b: f64,
    c: f64,
    d: f64,
}

pub(super) fn colombia_urban(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let mut sin = phi.sin();
	let mut nu = e.radius(sin);
	let mut c = Colombia { ell: *e, phi0: phi, h: v[4] * e.linear / e.a, rho0: e.one * nu * nu * nu, ..Default::default() };
	c.a = 1.0 + c.h/nu;
	c.b = phi.tan() / (2.0 * c.rho0 * nu);
	c.c = 1.0 + c.h;
	c.d = c.rho0 * (1.0 + c.h/e.one);
	return (Setup::new(c, v[1] * e.unit, v[2], v[3]), phi.abs() < HALF-TINY);
}

impl Kernel for Colombia {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut sin, mut cos) = phi.sin_cos();
	let mut l = lam * self.ell.radius(sin) * cos;
	let mut nu = self.ell.radius(((phi + self.phi0) / 2.0).sin());
	let mut g = 1.0 + self.h/(self.ell.one*nu*nu*nu);
	return (self.a * l, g * self.rho0 * (phi - self.phi0 + self.b*l*l), true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut phi = self.phi0 + y/self.d - self.b*(x/self.c)*(x/self.c);
	let (mut sin, mut cos) = phi.sin_cos();
	return refine(self, x, y, x/(self.c*self.ell.radius(sin)*cos), phi);
}

}

/// The Equal Earth projection, an equal area pseudocylindrical one.
#[derive(Default)]
struct EqualEarth {
    ell: Ellipsoid,
    pole: f64,
    r: f64,
}

const EARTH_1: f64 = 1.340264;
const EARTH_2: f64 = -0.081106;
const EARTH_3: f64 = 0.000893;
const EARTH_4: f64 = 0.003796;
const EARTH_M: f64 = 0.866_025_403_784_438_6;

pub(super) fn equal_earth(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut k = EqualEarth { ell: *e, pole: e.authalic(1.0), ..Default::default() };
	k.r = (k.pole / 2.0).sqrt();
	return (Setup::new(k, v[0] * e.unit, v[1], v[2]), true);
}

impl Kernel for EqualEarth {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut t = asin(EARTH_M * self.ell.authalic(phi.sin()) / self.pole);
	let mut t2 = t * t;
	let mut t6 = t2 * t2 * t2;
	let mut x = lam * t.cos() / (EARTH_M * (EARTH_1 + 3.0*EARTH_2*t2 + t6*(7.0*EARTH_3+9.0*EARTH_4*t2)));
	return (self.r * x, self.r * t * (EARTH_1 + EARTH_2*t2 + t6*(EARTH_3+EARTH_4*t2)), true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	(x, y) = (x/self.r, y/self.r);
	if !(y.abs() <= 1.3173627591575) {
		return outside();
	}
	let mut t = y;
	for _ in 0..20 {
		let mut t2 = t * t;
		let mut t6 = t2 * t2 * t2;
		let mut d = EARTH_1 + 3.0*EARTH_2*t2 + t6*(7.0*EARTH_3+9.0*EARTH_4*t2);
		let mut step = (t*(EARTH_1+EARTH_2*t2+t6*(EARTH_3+EARTH_4*t2)) - y) / d;
		t -= step;
		if step.abs() < 1e-15 {
			break;
		}
	}
	let mut t2 = t * t;
	let mut t6 = t2 * t2 * t2;
	let mut lam = EARTH_M * x * (EARTH_1 + 3.0*EARTH_2*t2 + t6*(7.0*EARTH_3+9.0*EARTH_4*t2)) / t.cos();
	let (mut phi, mut ok) = self.ell.fromAuthalic(self.pole * t.sin() / EARTH_M);
	return (lam, phi, ok && lam.abs() <= PI+1e-9);
}

}
