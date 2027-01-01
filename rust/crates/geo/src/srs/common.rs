//! Projection methods that many countries use.
//!
//! The formulas are those of IOGP publication 373-7-2 (Geomatics Guidance Note 7, part 2) and of PROJ.
//! NOTICE names the methods that follow the code of PROJ.

use std::f64::consts::PI;

use super::transform::{Ellipsoid, Kernel, Place, Setup, wrap};

pub(super) const QUARTER: f64 = PI / 4.0;
pub(super) const HALF: f64 = PI / 2.0;
pub(super) const TINY: f64 = 1e-10;

/// The arc sine that takes rounding errors at the ends.
pub(super) fn asin(v: f64) -> f64 {
	return ((-1.0).max(1.0.min(v))).asin();
}

impl Ellipsoid {
/// Returns 1/sqrt(1-es sin²), the radius of curvature in the prime vertical.
fn radius(&self, sin: f64) -> f64 {
	return 1.0 / (1.0-self.es*sin*sin).sqrt();
}

/// Returns the tangent of the conformal latitude for the tangent of the latitude.
fn conformal(&self, tau: f64) -> f64 {
	let mut h = 1.0.hypot(tau);
	if tau.IsInf(0.0) {
		return tau;
	}
	let mut sigma = (self.e * (self.e*tau/h).atanh()).sinh();
	return 1.0.hypot(sigma)*tau - sigma*h;
}

/// The inverse of conformal, by Newton's method.
fn geodetic(&self, taup: f64) -> f64 {
	if self.es == 0.0 || taup.IsInf(0.0) {
		return taup;
	}
	let mut tau = taup / self.one;
	if taup.abs() > 70.0 {
		tau = taup * (self.e*self.self.atanh()).exp();
	}
	for _ in 0..6 {
		let mut t = self.conformal(tau);
		let mut d = (taup - t) * (1.0 + self.one*tau*tau) / (self.one * 1.0.hypot(tau) * 1.0.hypot(t));
		tau += d;
		if !(d.abs() >= 1e-15*1.0.max(tau.abs())) {
			break;
		}
	}
	return tau;
}

/// Returns exp(-psi) for the isometric latitude psi, which is 0 at the north pole.
fn small(&self, phi: f64) -> f64 {
	let mut t = self.conformal(phi.tan());
	if t > 0.0 {
		return 1.0 / (t + 1.0.hypot(t));
	}
	return 1.0.hypot(t) - t;
}

/// The inverse of small.
fn latitude(&self, ts: f64) -> f64 {
	return self.geodetic((1.0/ts - ts) / 2.0).atan();
}

/// Returns q, which is proportional to the area up to a latitude.
fn authalic(&self, sin: f64) -> f64 {
	if self.es == 0.0 {
		return 2.0 * sin;
	}
	return self.one * (sin/(1.0-self.es*sin*sin) + (self.e*sin).atanh()/self.e);
}

/// The inverse of authalic.
fn fromAuthalic(&self, q: f64) -> (f64, bool) {
	let mut pole = self.authalic(1.0);
	if q.abs() >= pole {
		return (HALF.copysign(q), q.abs() <= pole*(1.0+1e-9));
	}
	phi = asin(q / pole);
	if self.es == 0.0 {
		return (phi, true);
	}
	for _ in 0..20 {
		let (mut sin, mut cos) = phi.sin_cos();
		if cos < 1e-12 {
			break;
		}
		let mut w = 1.0 - self.es*sin*sin;
		let mut d = (q - self.authalic(sin)) * w * w / (2.0 * self.one * cos);
		phi += d;
		if d.abs() < 1e-14 {
			break;
		}
	}
	return ((-HALF).max(HALF.min(phi)), true);
}

}

/// Computes distances along the meridian with a series in the third flattening.
#[derive(Default)]
struct Meridian {
    radius: f64,
    to: [f64; 6],
    from: [f64; 6],
}

fn meridian(e: &Ellipsoid) -> Meridian {
	let mut n = e.n;
	let mut n2 = n * n;
	let (mut n3, mut n4) = (n2*n, n2*n2);
	let (mut n5, mut n6) = (n4*n, n4*n2);
	m.radius = (1.0 + n2/4.0 + n4/64.0 + n6/256.0) / (1.0 + n);
	m.to = [-3.0*n/2.0 + 9.0*n3/16.0 - 3.0*n5/32.0, 15.0*n2/16.0 - 15.0*n4/32.0 + 135.0*n6/2048.0, -35.0*n3/48.0 + 105.0*n5/256.0, 315.0*n4/512.0 - 189.0*n6/512.0, -693.0 * n5 / 1280.0, 1001.0 * n6 / 2048.0];
	m.from = [3.0*n/2.0 - 27.0*n3/32.0 + 269.0*n5/512.0, 21.0*n2/16.0 - 55.0*n4/32.0 + 6759.0*n6/4096.0, 151.0*n3/96.0 - 417.0*n5/128.0, 1097.0*n4/512.0 - 15543.0*n6/2560.0, 8011.0 * n5 / 2560.0, 293393.0 * n6 / 61440.0];
	return m;
}

/// Returns v plus the sum of c[k] sin(2(k+1)v).
fn series(c: &[f64; 6], v: f64) -> f64 {
	let (mut sin, mut cos) = (2.0 * v).sin_cos();
	let mut x = 2.0 * cos;
	let (mut b1, mut b2) = (0.0, 0.0);
	for k in (0..=5).rev() {
		(b1, b2) = (c[k]+x*b1-b2, b1);
	}
	return v + sin*b1;
}

impl Meridian {
fn distance(&self, phi: f64) -> f64 {
	return self.radius * series(&self.to, phi);
}

fn latitude(&self, s: f64) -> f64 {
	return series(&self.from, s/self.radius);
}

}

/// Improves a first guess of the inverse of a projection by Newton's method in both directions.
/// The place is not good without a guess that leads to the point.
pub(super) fn refine(k: &impl Kernel, x: f64, y: f64, mut lam: f64, mut phi: f64) -> Place {
    const STEP: f64 = 1e-6;
    for _ in 0..15 {
        let (x0, y0, ok) = k.forward(lam, phi);
        if !(ok && phi.abs() <= HALF + 0.1 && lam.abs() <= 2.0 * PI) {
            return outside();
        }
        let (dx, dy) = (x - x0, y - y0);
        if dx.abs() < 1e-14 && dy.abs() < 1e-14 {
            return (lam, phi, true);
        }
        let (x1, y1, _) = k.forward(lam + STEP, phi);
        let (x2, y2, _) = k.forward(lam - STEP, phi);
        let (x3, y3, _) = k.forward(lam, phi + STEP);
        let (x4, y4, _) = k.forward(lam, phi - STEP);
        let slope = |a: f64, b: f64| (a - b) / (2.0 * STEP);
        let (a, b, c, d) = (slope(x1, x2), slope(x3, x4), slope(y1, y2), slope(y3, y4));
        let det = a * d - b * c;
        if det == 0.0 {
            return outside();
        }
        let (dl, dp) = ((d * dx - b * dy) / det, (a * dy - c * dx) / det);
        (lam, phi) = (lam + dl, phi + dp);
        if dl.abs() < 1e-13 && dp.abs() < 1e-13 {
            return (lam, phi, true);
        }
    }
    let (x0, y0, ok) = k.forward(lam, phi);
    (lam, phi, ok && (x - x0).abs() < 1e-11 && (y - y0).abs() < 1e-11)
}

pub(super) fn outside() -> Place {
	return (0.0, 0.0, false);
}

/// Transverse Mercator, by series in the third flattening to the 6th order.
#[derive(Default)]
struct TransverseMercator {
    ell: Ellipsoid,
    k: f64,
    y0: f64,
    alpha: [f64; 6],
    beta: [f64; 6],
}

fn transverse(e: &Ellipsoid, phi0: f64, k0: f64) -> TransverseMercator {
	let mut n = e.n;
	let mut n2 = n * n;
	let (mut n3, mut n4) = (n2*n, n2*n2);
	let (mut n5, mut n6) = (n4*n, n4*n2);
	let mut t = TransverseMercator { ell: *e, k: k0 * meridian(&e).radius, ..Default::default() };
	t.alpha = [ n/2.0 - 2.0*n2/3.0 + 5.0*n3/16.0 + 41.0*n4/180.0 - 127.0*n5/288.0 + 7891.0*n6/37800.0, 13.0*n2/48.0 - 3.0*n3/5.0 + 557.0*n4/1440.0 + 281.0*n5/630.0 - 1983433.0*n6/1935360.0, 61.0*n3/240.0 - 103.0*n4/140.0 + 15061.0*n5/26880.0 + 167603.0*n6/181440.0, 49561.0*n4/161280.0 - 179.0*n5/168.0 + 6601661.0*n6/7257600.0, 34729.0*n5/80640.0 - 3418889.0*n6/1995840.0, 212378941.0 * n6 / 319334400.0];
	t.beta = [ n/2.0 - 2.0*n2/3.0 + 37.0*n3/96.0 - n4/360.0 - 81.0*n5/512.0 + 96199.0*n6/604800.0, n2/48.0 + n3/15.0 - 437.0*n4/1440.0 + 46.0*n5/105.0 - 1118711.0*n6/3870720.0, 17.0*n3/480.0 - 37.0*n4/840.0 - 209.0*n5/4480.0 + 5569.0*n6/90720.0, 4397.0*n4/161280.0 - 11.0*n5/504.0 - 830251.0*n6/7257600.0, 4583.0*n5/161280.0 - 108847.0*n6/3991680.0, 20648693.0 * n6 / 638668800.0];
	(_, t.y0, _) = t.forward(0.0, phi0);
	return t;
}

/// Returns the sums of c[k] sin(2(k+1)(xi+i eta)) as real and imaginary part.
fn waves(c: &[f64; 6], xi: f64, eta: f64) -> (f64, f64) {
	let (mut sin, mut cos) = (2.0 * xi).sin_cos();
	let (mut sinh, mut cosh) = ((2.0*eta).sinh(), (2.0*eta).cosh());
	// x = 2 cos(2 zeta)
	let (mut xr, mut xi2) = (2.0*cos*cosh, -2.0*sin*sinh);
	let (mut r1, mut i1, mut r2, mut i2) = (0.0, 0.0, 0.0, 0.0);
	for k in (0..=5).rev() {
		(r1, i1, r2, i2) = (c[k]+xr*r1-xi2*i1-r2, xr*i1+xi2*r1-i2, r1, i1);
	}
	let (mut sr, mut si) = (sin*cosh, cos*sinh);
	return (sr*r1 - si*i1, sr*i1 + si*r1);
}

/// The largest easting (before the series) that PROJ accepts, 150 degrees.
pub(super) const FARTHEST: f64 = 2.623395162778;

impl Kernel for TransverseMercator {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut tau = self.ell.conformal(phi.tan());
	let (mut sin, mut cos) = lam.sin_cos();
	let mut xi = tau.atan2(cos);
	let mut eta = (sin / tau.hypot(cos)).asinh();
	let (mut dx, mut de) = waves(&self.alpha, xi, eta);
	(xi, eta) = (xi+dx, eta+de);
	return (self.k * eta, self.k*xi - self.y0, eta.abs() <= FARTHEST);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let (mut eta, mut xi) = (x/self.k, (y+self.y0)/self.k);
	if !(eta.abs() <= FARTHEST) {
		return outside();
	}
	let (mut dx, mut de) = waves(&self.beta, xi, eta);
	(xi, eta) = (xi-dx, eta-de);
	let mut sinh = eta.sinh();
	let (mut sin, mut cos) = xi.sin_cos();
	let mut tau = self.ell.geodetic(sin / sinh.hypot(cos));
	return (sinh.atan2(cos), tau.atan(), true);
}

}

pub(super) fn transverse_mercator(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(transverse(e, v[0]*e.unit, v[2]), v[1] * e.unit, v[3], v[4]), v[2] > 0.0);
}

pub(super) fn transverse_mercator_south(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut s, mut ok) = transverse_mercator(e, v);
	(s.sx, s.sy) = (-1.0, -1.0);
	return (s, ok);
}

/// The transverse Mercator projection whose false easting has the number of the zone in front.
#[derive(Default)]
struct Zoned {
    inner: TransverseMercator,
    initial: f64,
    width: f64,
    /// false easting
    easting: f64,
    million: f64,
}

pub(super) fn zoned_transverse_mercator(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut unit = e.linear / e.a;
	let mut z = Zoned { inner: transverse(e, v[0]*e.unit, v[3]), initial: v[1] * e.unit, width: v[2] * e.unit, easting: v[4] * unit, million: 1e6 * unit };
	return (Setup::new(z, 0.0, 0.0, v[5]), v[3] > 0.0);
}

impl Kernel for Zoned {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut east = ((lam-self.initial+4.0*PI) % (2.0*PI));
	let mut zone = (east/self.width).floor() + 1.0;
	let (mut x, mut y, mut ok) = self.inner.forward(wrap(lam-self.origin(zone)), phi);
	return (x + self.easting + zone*self.million, y, ok);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut zone = (x / self.million).floor();
	if !(zone >= 1.0 && zone <= (2.0*PI/self.width-1e-9).ceil()) {
		return outside();
	}
	let (mut lam, mut phi, mut ok) = self.inner.inverse(x-self.easting-zone*self.million, y);
	return (wrap(lam + self.origin(zone)), phi, ok);
}

}

impl Zoned {
fn origin(&self, zone: f64) -> f64 {
	return self.initial + (zone-0.5)*self.width;
}

}

/// Mercator projections.
#[derive(Default)]
struct Mercator {
    ell: Ellipsoid,
    k: f64,
}

impl Kernel for Mercator {
fn forward(&self, lam: f64, phi: f64) -> Place {
	return (self.k * lam, self.k * self.ell.conformal(phi.tan()).asinh(), HALF-phi.abs() > TINY);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	return (x / self.k, self.ell.geodetic((y / self.k).sinh()).atan(), true);
}

}

pub(super) fn mercator_a(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(Mercator { ell: *e, k: v[2] }, v[1] * e.unit, v[3], v[4]), v[2] > 0.0);
}

pub(super) fn mercator_b(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut sin, mut cos) = (v[0] * e.unit).sin_cos();
	return (Setup::new(Mercator { ell: *e, k: cos * e.radius(sin) }, v[1] * e.unit, v[2], v[3]), cos > TINY);
}

pub(super) fn pseudo_mercator(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(Mercator { ell: Ellipsoid { ..Default::default() }, k: 1.0 }, v[1] * e.unit, v[2], v[3]), true);
}

/// The conformal conic projection.
#[derive(Default)]
struct LambertConic {
    ell: Ellipsoid,
    /// rho = f * small^n
    n: f64,
    f: f64,
    rho0: f64,
    /// turns the angle at the pole, for Belgium
    convert: f64,
}

impl Kernel for LambertConic {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut rho = 0.0;
	if HALF-phi.abs() > TINY {
		rho = self.f * self.ell.small(phi).powf(self.n);
	} else if phi*self.n <= 0.0 {
		return outside();
	}
	let (mut sin, mut cos) = (lam*self.n - self.convert).sin_cos();
	return (rho * sin, self.rho0 - rho*cos, true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	y = self.rho0 - y;
	let mut rho = x.hypot(y);
	if rho == 0.0 {
		return (0.0, HALF.copysign(self.n), true);
	}
	if self.n < 0.0 {
		(rho, x, y) = (-rho, -x, -y);
	}
	return ((x.atan2(y) + self.convert) / self.n, self.ell.latitude((rho/self.f).powf(1.0/self.n)), true);
}

}

pub(super) fn lambert_conic1(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let (mut sin, mut cos) = phi.sin_cos();
	let mut l = LambertConic { ell: *e, n: sin, ..Default::default() };
	l.f = v[2] * cos * e.radius(sin) / (sin * e.small(phi).powf(sin));
	let (_, mut y, _) = l.forward(0.0, phi);
	l.rho0 = -y;
	return (Setup::new(l, v[1] * e.unit, v[3], v[4]), v[2] > 0.0 && sin.abs() > TINY && cos > TINY);
}

pub(super) fn lambert_conic_west(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut s, mut ok) = lambert_conic1(e, v);
	s.sx = -1.0;
	return (s, ok);
}

pub(super) fn lambert_conic2(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	conic(e, v, 0.0)
}

/// Makes the projection with two standard parallels.
fn conic(e: &Ellipsoid, v: &[f64], convert: f64) -> (Setup, bool) {
	let (mut phi0, mut phi1, mut phi2) = (v[0]*e.unit, v[2]*e.unit, v[3]*e.unit);
	let (mut sin1, mut cos1) = phi1.sin_cos();
	let (mut sin2, mut cos2) = phi2.sin_cos();
	let mut l = LambertConic { ell: *e, n: sin1, ..Default::default() };
	let (mut m1, mut t1) = (cos1*e.radius(sin1), e.small(phi1));
	if (phi1-phi2).abs() >= TINY {
		l.n = (m1/(cos2*e.radius(sin2))).ln() / (t1/e.small(phi2)).ln();
	}
	l.f = m1 / (l.n * t1.powf(l.n));
	let (_, mut y, mut inside) = l.forward(0.0, phi0);
	l.rho0 = -y;
	l.convert = convert;
	let mut s = Setup::new(l, v[1] * e.unit, v[4], v[5]);
	if v.len() > 6 {
		s.stretch = v[6];
		inside = inside && v[6] > 0.0;
	}
	return (s, inside && (phi1+phi2).abs() > TINY && cos1 > TINY);
}

pub(super) fn lambert_conic_belgium(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	conic(e, v, 29.2985 * PI / 180.0 / 3600.0)
}

/// The conic projection of the Levant, with a truncated series.
#[derive(Default)]
struct NearConformal {
    mer: Meridian,
    n: f64,
    m0: f64,
    r0: f64,
    c: f64,
    k: f64,
}

pub(super) fn lambert_near_conformal(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let (mut sin, mut cos) = phi.sin_cos();
	let mut nu = e.radius(sin);
	let mut c = NearConformal { mer: meridian(&e), n: sin, k: v[2], r0: nu * cos / sin, c: 1.0 / (6.0 * nu * nu * nu * nu * e.one), ..Default::default() };
	c.m0 = c.mer.distance(phi);
	return (Setup::new(c, v[1] * e.unit, v[3], v[4]), v[2] > 0.0 && sin.abs() > TINY);
}

impl Kernel for NearConformal {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut s = self.mer.distance(phi) - self.m0;
	let mut r = self.r0 - s*(1.0+s*s*self.c);
	let (mut sin, mut cos) = (lam * self.n).sin_cos();
	return (self.k * r * sin, self.k * (self.r0 - r*cos), true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	(x, y) = (x/self.k, y/self.k);
	let mut theta = x.atan2(self.r0-y);
	if self.n < 0.0 {
		theta = (-x).atan2(y-self.r0);
	}
	let mut d = y - x*(theta/2.0).tan();
	let mut s = d;
	for _ in 0..20 {
		let mut e = (s*(1.0+s*s*self.c) - d) / (1.0 + 3.0*s*s*self.c);
		s -= e;
		if e.abs() < 1e-15 {
			return (theta / self.n, self.mer.latitude(s + self.m0), true);
		}
	}
	return outside();
}

}

/// The equal area conic projection.
#[derive(Default)]
struct Albers {
    ell: Ellipsoid,
    n: f64,
    c: f64,
    rho0: f64,
}

pub(super) fn albers(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let (mut phi1, mut phi2) = (v[2]*e.unit, v[3]*e.unit);
	let (mut sin1, mut cos1) = phi1.sin_cos();
	let (mut sin2, mut cos2) = phi2.sin_cos();
	let (mut m1, mut m2, mut q1) = (cos1*e.radius(sin1), cos2*e.radius(sin2), e.authalic(sin1));
	let mut a = Albers { ell: *e, n: sin1, ..Default::default() };
	if (phi1-phi2).abs() >= TINY {
		a.n = (m1*m1 - m2*m2) / (e.authalic(sin2) - q1);
	}
	a.c = m1*m1 + a.n*q1;
	let (_, mut y, mut ok) = a.forward(0.0, v[0]*e.unit);
	a.rho0 = -y;
	return (Setup::new(a, v[1] * e.unit, v[4], v[5]), ok && (phi1+phi2).abs() > TINY);
}

impl Kernel for Albers {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut r = self.c - self.n*self.ell.authalic(phi.sin());
	if !(r >= -1e-12) {
		return outside();
	}
	let mut rho = 0.0.max(r).sqrt() / self.n;
	let (mut sin, mut cos) = (lam * self.n).sin_cos();
	return (rho * sin, self.rho0 - rho*cos, true);
}

fn inverse(&self, mut x: f64, mut y: f64) -> Place {
	y = self.rho0 - y;
	let mut rho = x.hypot(y) * self.n;
	if self.n < 0.0 {
		(x, y) = (-x, -y);
	}
	let (mut phi, mut ok) = self.ell.fromAuthalic((self.c - rho*rho) / self.n);
	if x == 0.0 && y == 0.0 {
		return (0.0, phi, ok);
	}
	return (x.atan2(y) / self.n, phi, ok);
}

}

/// The Cassini-Soldner projection and its hyperbolic form.
#[derive(Default)]
struct Cassini {
    ell: Ellipsoid,
    mer: Meridian,
    m0: f64,
    phi0: f64,
    hyperbolic: Bool,
}

pub(super) fn cassini(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	cassini_soldner(e, v, false)
}

fn cassini_soldner(e: &Ellipsoid, v: &[f64], hyperbolic: bool) -> (Setup, bool) {
	let mut c = Cassini { ell: *e, mer: meridian(&e), phi0: v[0] * e.unit, hyperbolic, ..Default::default() };
	c.m0 = c.mer.distance(c.phi0);
	return (Setup::new(c, v[1] * e.unit, v[2], v[3]), true);
}

pub(super) fn hyperbolic_cassini(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	cassini_soldner(e, v, true)
}

impl Kernel for Cassini {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut sin, mut cos) = phi.sin_cos();
	if self.ell.es == 0.0 && !self.hyperbolic {
		let (mut sinl, mut cosl) = lam.sin_cos();
		return (asin(cos * sinl), sin.atan2(cos*cosl) - self.phi0, true);
	}
	let mut nu = self.ell.radius(sin);
	let mut tan = sin / cos;
	let (mut t, mut a) = (tan*tan, lam*cos);
	let mut e = self.ell.es * cos * cos / self.ell.one;
	let mut a2 = a * a;
	let mut x = nu * a * (1.0 - a2*t*(1.0/6.0+(8.0-t+8.0*e)*a2/120.0));
	let mut y = self.mer.distance(phi) - self.m0 + nu*tan*a2*(0.5+(5.0-t+6.0*e)*a2/24.0);
	if self.hyperbolic {
		y -= y * y * y / (6.0 * nu * nu * nu * nu * self.ell.one);
	}
	return (x, y, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	if self.ell.es == 0.0 && !self.hyperbolic {
		let (mut sin, mut cos) = (y + self.phi0).sin_cos();
		return (x.tan().atan2(cos), asin(sin * x.cos()), true);
	}
	let mut phi = self.mer.latitude(self.m0 + y);
	let (mut sin, mut cos) = phi.sin_cos();
	let mut nu = self.ell.radius(sin);
	let mut tan = sin / cos;
	let mut d = x / nu;
	return refine(self, x, y, d*(1.0-tan*tan*d*d/3.0)/cos, phi-tan*d*d/(2.0*nu*nu*self.ell.one));
}

}

/// The stereographic projection of a pole.
#[derive(Default)]
struct PolarStereographic {
    ell: Ellipsoid,
    /// rho = k * small
    k: f64,
    /// 1 for the north pole
    sign: f64,
    /// of the pole
    northing: f64,
}

impl Kernel for PolarStereographic {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let mut rho = 0.0;
	if HALF-self.sign*phi > 1e-15 {
		rho = self.k * self.ell.small(self.sign*phi);
	}
	let (mut sin, mut cos) = lam.sin_cos();
	return (rho * sin, self.northing - self.sign*rho*cos, half+self.sign*phi > TINY);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	y -= self.northing;
	let mut rho = x.hypot(y);
	if rho == 0.0 {
		return (0.0, self.sign * HALF, true);
	}
	return (x.atan2(-self.sign*y), self.sign * self.ell.latitude(rho/self.k), true);
}

}

/// Makes the projection with a scale at the pole.
fn polar(e: &Ellipsoid, sign: f64, k: f64) -> PolarStereographic {
	return PolarStereographic { ell: *e, sign: sign, k: 2.0 * k / ((1.0+e.e).powf(1.0+e.e)*(1.0-e.e).powf(1.0-e.e)).sqrt(), ..Default::default() };
}

pub(super) fn polar_stereographic_a(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return (Setup::new(polar(e, 1.0.copysign(v[0]), v[2]), v[1] * e.unit, v[3], v[4]), v[2] > 0.0);
}

pub(super) fn polar_stereographic_b(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	(Setup::new(polar_at(e, v[0]), v[1] * e.unit, v[2], v[3]), true)
}

/// Makes the projection with the standard parallel `latitude`.
fn polar_at(e: &Ellipsoid, latitude: f64) -> PolarStereographic {
	let mut phi = latitude * e.unit;
	let mut p = polar(e, 1.0.copysign(latitude), 1.0);
	if HALF-phi.abs() > TINY {
		let (mut sin, mut cos) = phi.abs().sin_cos();
		p.k = cos * e.radius(sin) / e.small(phi.abs());
	}
	return p;
}

pub(super) fn polar_stereographic_c(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut p = polar_at(e, v[0]);
	let (_, y, _) = p.forward(0.0, v[0] * e.unit);
	p.northing = -y;
	(Setup::new(p, v[1] * e.unit, v[2], v[3]), true)
}

/// Goes through the conformal sphere.
#[derive(Default)]
struct ObliqueStereographic {
    ell: Ellipsoid,
    /// isometric latitude on the sphere: n psi + c
    n: f64,
    c: f64,
    /// 2 k times the radius of the sphere
    r: f64,
    /// of the origin on the sphere
    sin: f64,
    cos: f64,
}

pub(super) fn oblique_stereographic(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	let mut phi = v[0] * e.unit;
	let (mut sin, mut cos) = phi.sin_cos();
	let mut o = ObliqueStereographic { ell: *e, n: (1.0 + e.es*cos*cos*cos*cos/e.one).sqrt(), ..Default::default() };
	let mut chi = asin(sin / o.n);
	o.c = chi.tan().asinh() + o.n*e.small(phi).ln();
	o.r = 2.0 * v[2] * e.one.sqrt() * e.radius(sin) * e.radius(sin);
	(o.sin, o.cos) = chi.sin_cos();
	return (Setup::new(o, v[1] * e.unit, v[3], v[4]), v[2] > 0.0 && cos > TINY);
}

impl Kernel for ObliqueStereographic {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut sin, mut cos) = (1.0.copysign(phi), 0.0);
	if HALF-phi.abs() > 1e-15 {
		let psi: f64 = self.c - self.n*self.ell.small(phi).ln();
		(sin, cos) = (psi.tanh(), 1.0/psi.cosh());
	}
	let (mut sinl, mut cosl) = (self.n * lam).sin_cos();
	let mut b = 1.0 + sin*self.sin + cos*self.cos*cosl;
	if !(b > 1e-12) {
		return outside();
	}
	return (self.r * cos * sinl / b, self.r * (sin*self.cos - cos*self.sin*cosl) / b, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut rho = x.hypot(y);
	if rho == 0.0 {
		return (0.0, self.latitude(self.sin), true);
	}
	let (mut sin, mut cos) = (2.0 * rho.atan2(self.r)).sin_cos();
	return ((x*sin).atan2(rho*self.cos*cos-y*self.sin*sin) / self.n, self.latitude(cos*self.sin + y*sin*self.cos/rho), true);
}

}

impl ObliqueStereographic {
fn latitude(&self, sin: f64) -> f64 {
	if sin.abs() >= 1.0 {
		return HALF.copysign(sin);
	}
	return self.ell.latitude(((self.c - sin.atanh()) / self.n).exp());
}

}

/// The oblique Mercator projection.
#[derive(Default)]
struct Hotine {
    ell: Ellipsoid,
    b: f64,
    e: f64,
    ab: f64,
    u0: f64,
    sing: f64,
    cosg: f64,
    sinr: f64,
    cosr: f64,
}

pub(super) fn hotine(e: &Ellipsoid, v: &[f64], centre: bool) -> (Setup, bool) {
	let (mut phi, mut azimuth, mut turn, mut k) = (v[0]*e.unit, v[2]*e.unit, v[3]*e.unit, v[4]);
	let (mut sin, mut cos) = phi.sin_cos();
	let mut h = Hotine { ell: *e, b: (1.0 + e.es*cos*cos*cos*cos/e.one).sqrt(), ..Default::default() };
	let mut con = 1.0 - e.es*sin*sin;
	h.ab = k * e.one.sqrt() / con;
	let mut d = h.b * e.one.sqrt() / (cos * con.sqrt());
	let mut f = 0.0.max(d*d-1.0).sqrt();
	f = d + f.copysign(phi);
	h.e = f * e.small(phi).powf(h.b);
	let mut gamma = asin(azimuth.sin() / d);
	(h.sing, h.cosg) = gamma.sin_cos();
	(h.sinr, h.cosr) = turn.sin_cos();
	if centre {
		h.u0 = ((h.ab*(0.0.max(d*d-1.0).sqrt()/azimuth.cos()).atan()).abs()).copysign(phi);
	}
	let mut turned = asin((f - 1.0/f) / 2.0 * gamma.tan());
	if azimuth.cos().abs() < 1e-9 {
		// Rounding errors grow to centimetres here, and the limit is known.
		turned = HALF.copysign(turned);
		if centre {
			h.u0 = (h.ab.abs()*HALF).copysign(phi);
		}
	}
	let mut lam = v[1]*e.unit - turned/h.b;
	return (Setup::new(h, lam, v[5], v[6]), k > 0.0 && cos > 1e-7);
}

pub(super) fn hotine_a(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return hotine(e, v, false);
}

pub(super) fn hotine_b(e: &Ellipsoid, v: &[f64]) -> (Setup, bool) {
	return hotine(e, v, true);
}

impl Kernel for Hotine {
fn forward(&self, lam: f64, phi: f64) -> Place {
	let (mut u, mut v) = (0.0, 0.0);
	if HALF-phi.abs() > TINY {
		let mut w = self.e / self.ell.small(phi).powf(self.b);
		let (mut s, mut t) = ((w-1.0/w)/2.0, (w+1.0/w)/2.0);
		let (mut sin, mut cos) = (self.b * lam).sin_cos();
		let mut p = (s*self.sing - sin*self.cosg) / t;
		if !(1.0-p.abs() > TINY) {
			return outside();
		}
		v = -self.ab * p.atanh();
		if cos.abs() < 1e-7 {
			u = self.ab * self.b * lam;
		} else {
			u = self.ab * (s*self.cosg+sin*self.sing).atan2(cos);
		}
	} else {
		let mut sign = 1.0.copysign(phi);
		v = self.ab * ((QUARTER-sign*self.sing.asin()/2.0).tan()).ln();
		u = self.ab * phi;
	}
	u -= self.u0;
	return (v*self.cosr + u*self.sinr, u*self.cosr - v*self.sinr, true);
}

fn inverse(&self, x: f64, y: f64) -> Place {
	let mut v = x*self.cosr - y*self.sinr;
	let mut u = y*self.cosr + x*self.sinr + self.u0;
	let mut q = (-v / self.ab).exp();
	let (mut s, mut t) = ((q-1.0/q)/2.0, (q+1.0/q)/2.0);
	let (mut sin, mut cos) = (u / self.ab).sin_cos();
	let mut p = (sin*self.cosg + s*self.sing) / t;
	if !(p.abs() <= 1.0+TINY) {
		return outside();
	}
	if 1.0-p.abs() < TINY {
		return (0.0, HALF.copysign(p), true);
	}
	let mut phi = self.ell.latitude((self.e/((1.0+p)/(1.0-p)).sqrt()).powf(1.0/self.b));
	return (-(s*self.cosg-sin*self.sing).atan2(cos) / self.b, phi, true);
}

}
