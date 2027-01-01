//! What a reference system says about how to measure.

use crate::geometry::Point;
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};
use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::{Arc, LazyLock};

/// A plane, or an ellipsoid whose points have a longitude and a latitude.
pub struct Space {
    pub(crate) earth: Option<Earth>,
}

pub struct Earth {
    /// The semi-major axis in metres.
    a: f64,
    /// The flattening.
    f: f64,
    /// Radians of the unit of angles.
    pub(crate) unit: f64,
    /// 90 degrees in the unit.
    pub(crate) quarter: f64,
    exact: Geodesic,
    /// The square of the authalic radius.
    pub(crate) authalic: f64,
    /// The second eccentricity, and the square of the first one.
    second: f64,
    square: f64,
    /// Of the area formula.
    coefficients: [f64; 3],
}

static PLANE: LazyLock<Arc<Space>> = LazyLock::new(|| Arc::new(Space { earth: None }));

const DEGREE: f64 = PI / 180.0;

/// A length with the direction at both ends, in degrees or radians from the north.
#[derive(Clone, Copy, Default)]
pub(crate) struct Path {
    pub length: f64,
    pub from: f64,
    pub to: f64,
}

impl Space {
    /// The plane of projected systems and of those without a definition.
    pub fn plane() -> Arc<Space> {
        PLANE.clone()
    }

    /// An ellipsoid with the semi-major axis `a` in metres and the flattening `f`, whose angles are
    /// in units of `unit` radians.
    pub fn earth(a: f64, f: f64, unit: f64) -> Space {
        let mut quarter = FRAC_PI_2 / unit;
        if (quarter - 90.0).abs() < 1e-9 {
            quarter = 90.0;
        }
        let square = f * (2.0 - f);
        let e = square.sqrt();
        let authalic = match e > 0.0 {
            true => a * a / 2.0 * (1.0 + (1.0 - square) * e.atanh() / e),
            false => a * a,
        };
        let n = f / (2.0 - f);
        Space {
            earth: Some(Earth {
                a,
                f,
                unit,
                quarter,
                exact: Geodesic::new(a, f),
                authalic,
                second: (square / (1.0 - square)).sqrt(),
                square,
                coefficients: [(10.0 - 4.0 * n) / 15.0, -1.0 / 5.0, 1.0 / 45.0],
            }),
        }
    }

    pub fn is_geographic(&self) -> bool {
        self.earth.is_some()
    }

    /// The mean radius, and None for a plane.
    pub fn radius(&self) -> Option<f64> {
        self.earth.as_ref().map(Earth::radius)
    }

    /// All longitudes in the unit, 0 for a plane.
    pub(crate) fn full(&self) -> f64 {
        self.earth.as_ref().map_or(0.0, |e| 4.0 * e.quarter)
    }

    /// The distance between two points.
    pub fn distance(&self, a: Point, b: Point) -> f64 {
        match &self.earth {
            None => length(a.x - b.x, a.y - b.y),
            Some(e) => e.distance(a, b),
        }
    }

    /// The point at a part of the way from `a` to `b`.
    pub(crate) fn between(&self, a: Point, b: Point, part: f64) -> Point {
        match &self.earth {
            None => Point::new(a.x + (b.x - a.x) * part, a.y + (b.y - a.y) * part),
            Some(e) => {
                let way = e.inverse(a, b);
                e.direct(a, way.from, way.length * part).0
            }
        }
    }

    /// The area of a ring with a sign that tells its direction: positive if it is
    /// counterclockwise.
    pub(crate) fn signed_area(&self, ring: &[Point]) -> f64 {
        match &self.earth {
            None => ring_area(ring),
            Some(e) => -e.ring_area(ring),
        }
    }
}

/// The area of a ring on a plane, positive if it is counterclockwise.
pub(crate) fn ring_area(ring: &[Point]) -> f64 {
    let part = |w: &[Point]| (w[0].x + w[1].x) * (w[0].y - w[1].y);
    -ring.windows(2).map(part).sum::<f64>() / 2.0
}

/// The length of a vector.
pub(crate) fn length(x: f64, y: f64) -> f64 {
    match x * x + y * y {
        s if s > 1e-280 && s < 1e300 => s.sqrt(),
        _ => x.hypot(y),
    }
}

const EPSILON: f64 = f64::EPSILON;

/// Whether two numbers are the same but for rounding.
pub(crate) fn near(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= EPSILON * a.abs().max(b.abs()).max(1.0)
}

pub(crate) fn same(a: Point, b: Point) -> bool {
    near(a.x, b.x) && near(a.y, b.y)
}

/// Twice the area of the triangle a, b, c, positive if it is counterclockwise, and 0 if the
/// rounding errors could be as large as that.
pub(crate) fn cross(a: Point, b: Point, c: Point) -> f64 {
    let (dx, dy, px, py) = (b.x - a.x, b.y - a.y, c.x - a.x, c.y - a.y);
    let v = dx * py - dy * px;
    let most = dx.abs().max(dy.abs()).max(px.abs()).max(py.abs()).max(1.0);
    if v.abs() <= EPSILON * most { 0.0 } else { v }
}

/// An angle in radians between -PI and PI.
fn normal_radians(x: f64) -> f64 {
    match () {
        _ if x > PI => x - 2.0 * PI,
        _ if x < -PI => x + 2.0 * PI,
        _ => x,
    }
}

fn crosses_meridian(lon1: f64, lon2: f64) -> bool {
    if normal_radians(lon2 - lon1).abs() == PI {
        return true;
    }
    let turn = |x: f64| x - (x / (2.0 * PI)).floor() * 2.0 * PI;
    let (a, b) = (turn(lon1), turn(lon2));
    a.max(b) > PI && a.min(b) < PI && (a - b).abs() > PI
}

fn limit_azimuth(azimuth: f64, a: f64, da: f64) -> f64 {
    match () {
        _ if a >= 0.0 && da >= 0.0 => azimuth.max(0.0),
        _ if a >= 0.0 => azimuth.min(PI),
        _ if da <= 0.0 => azimuth.min(0.0),
        _ => azimuth.max(-PI),
    }
}

impl Earth {
    pub fn radius(&self) -> f64 {
        self.a * (3.0 - self.f) / 3.0
    }

    pub fn flattening(&self) -> f64 {
        self.f
    }

    pub fn axis(&self) -> f64 {
        self.a
    }

    fn degrees(&self, x: f64) -> f64 {
        if self.quarter == 90.0 {
            x
        } else {
            x * self.unit / DEGREE
        }
    }

    fn of_degrees(&self, x: f64) -> f64 {
        if self.quarter == 90.0 {
            x
        } else {
            x * DEGREE / self.unit
        }
    }

    /// The difference `b - a` of two longitudes the short way, more than -180 and up to 180 degrees.
    pub fn turn(&self, a: f64, b: f64) -> f64 {
        let (d, half) = (b - a, 2.0 * self.quarter);
        match () {
            _ if d > half => d - 2.0 * half,
            _ if d <= -half => d + 2.0 * half,
            _ => d,
        }
    }

    /// A longitude as it is between -180 and 180 degrees.
    pub fn normal(&self, mut lon: f64) -> f64 {
        let half = 2.0 * self.quarter;
        while lon > half {
            lon -= 2.0 * half;
        }
        while lon <= -half {
            lon += 2.0 * half;
        }
        lon
    }

    /// Whether `p` is a place on the globe.
    pub fn has(&self, p: Point) -> bool {
        let q = self.quarter;
        p.x > -2.0 * q && p.x <= 2.0 * q && p.y >= -q && p.y <= q
    }

    pub fn distance(&self, a: Point, b: Point) -> f64 {
        let u = self.unit;
        self.andoyer::<false>(a.x * u, a.y * u, b.x * u, b.y * u)
            .length
    }

    // The formulas of Andoyer and Lambert for geodesics and the one for areas follow
    // Boost.Geometry, see NOTICE, so that results are the same as in databases that use it.

    /// The geodesic between two points in radians, with its directions if `AZIMUTHS`.
    fn andoyer<const AZIMUTHS: bool>(&self, lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> Path {
        if near(lon1, lon2) && near(lat1, lat2) {
            return Path::default();
        }
        let f = self.f;
        let (sin_dlon, cos_dlon) = (lon2 - lon1).sin_cos();
        let (sin1, cos1) = lat1.sin_cos();
        let (sin2, cos2) = lat2.sin_cos();
        let cos_d = (sin1 * sin2 + cos1 * cos2 * cos_dlon).clamp(-1.0, 1.0);
        let d = cos_d.acos();
        let sin_d = d.sin();
        let (k, l) = (
            (sin1 - sin2) * (sin1 - sin2),
            (sin1 + sin2) * (sin1 + sin2),
        );
        let (mut h, mut g) = (0.0, 0.0);
        if !near(1.0 - cos_d, 0.0) {
            h = (d + 3.0 * sin_d) / (1.0 - cos_d);
        }
        if !near(1.0 + cos_d, 0.0) {
            g = (d - 3.0 * sin_d) / (1.0 + cos_d);
        }
        let length = self.a * (d - f / 4.0 * (h * k + g * l));
        let path = |from, to| Path { length, from, to };
        if !AZIMUTHS {
            return path(0.0, 0.0);
        }
        if near(sin_d, 0.0) {
            return match () {
                _ if cos_d >= 0.0 => path(0.0, 0.0),
                _ if !near(sin1, 1.0) => path(0.0, PI),
                _ => path(PI, 0.0),
            };
        }
        let (mut a, mut u) = (0.0, 0.0);
        if !near(cos2, 0.0) {
            a = sin_dlon.atan2(cos1 * (sin2 / cos2) - sin1 * cos_dlon);
            u = f / 2.0 * cos1 * cos1 * (2.0 * a).sin();
        } else if sin2 < 0.0 {
            a = PI;
        }
        let (mut b, mut v) = (0.0, 0.0);
        if !near(cos1, 0.0) {
            b = sin_dlon.atan2(cos2 * (sin1 / cos1) - sin2 * cos_dlon);
            v = f / 2.0 * cos2 * cos2 * (2.0 * b).sin();
        } else if sin1 < 0.0 {
            b = PI;
        }
        let t = d / sin_d;
        let da = v * t - u;
        let db = -u * t + v;
        let to = if b >= 0.0 { PI } else { -PI } - b - db;
        path(limit_azimuth(a - da, a, da), limit_azimuth(to, b, db))
    }

    /// The area of a ring, positive if it is clockwise.
    fn ring_area(&self, ring: &[Point]) -> f64 {
        let (mut excess, mut correction, mut crossings) = (0.0, 0.0, 0);
        for w in ring.windows(2) {
            let (p, q) = (w[0], w[1]);
            if near(p.x, q.x) {
                continue;
            }
            let u = self.unit;
            crossings += crosses_meridian(p.x * u, q.x * u) as i32;
            if near(p.y, 0.0) && near(q.y, 0.0) {
                continue;
            }
            let (e, c) = self.segment_area(p.x * u, p.y * u, q.x * u, q.y * u);
            excess += e;
            correction += c;
        }
        let sphere = self.authalic * excess;
        let ellipsoid = self.square * self.a * self.a * correction;
        let sum = match (ellipsoid / sphere).abs() > 0.01 {
            true => sphere,
            false => sphere + ellipsoid,
        };
        if crossings % 2 == 0 {
            return sum;
        }
        let r = 2.0 * PI * self.authalic * (1 + crossings / 2) as f64 - sum.abs();
        if sum > 0.0 { -r } else { r }
    }

    /// The area below a geodesic: on the sphere, as an angle, and what the ellipsoid adds.
    pub fn segment_area(&self, lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> (f64, f64) {
        let way = self.andoyer::<true>(lon1, lat1, lon2, lat2);
        let side = |lat: f64, azimuth: f64| {
            let tan = lat.tan() * (1.0 - self.f);
            let cos = tan.atan().cos();
            let along = azimuth.cos() * cos;
            (along / (tan * cos).hypot(along), cos)
        };
        let ((cos_sig1, cos_bet1), (cos_sig2, _)) = (side(lat1, way.from), side(lat2, way.to));
        let lon12 = normal_radians(lon2 - lon1);
        let is_pole = |lat: f64| lat.abs() == FRAC_PI_2;
        let short = way.length < self.radius() / 638.0;
        let excess = match () {
            _ if lon12.abs() == PI => PI,
            _ if lon12 != 0.0 && !is_pole(lat1) && !is_pole(lat2) && short => {
                let (t1, t2) = ((lat1 / 2.0).tan(), (lat2 / 2.0).tan());
                2.0 * ((t1 + t2) / (1.0 + t1 * t2) * (lon12 / 2.0).tan()).atan()
            }
            _ => way.to - way.from,
        };
        let sin_alp0 = way.from.sin() * cos_bet1;
        let cos_alp0 = (1.0 - sin_alp0 * sin_alp0).sqrt();
        let k = self.second * cos_alp0;
        let root = (1.0 + k * k).sqrt();
        let eps = (root - 1.0) / (root + 1.0);
        let c = self.coefficients;
        let (c0, c1) = (c[1] * eps + c[0], c[2] * eps);
        // The sum of c0 cos x + c1 cos 3x at both ends.
        let series = |x: f64| x * (c0 + c1 * (4.0 * x * x - 3.0));
        let correction = cos_alp0 * sin_alp0 * (series(cos_sig2) - series(cos_sig1));
        (excess, correction)
    }

    /// The geodesic between two points by the exact formulas of Karney, with directions in degrees.
    pub fn inverse(&self, a: Point, b: Point) -> Path {
        let (length, from, to) = self.exact.inverse(
            self.degrees(a.y),
            self.degrees(a.x),
            self.degrees(b.y),
            self.degrees(b.x),
        );
        Path { length, from, to }
    }

    /// The point at a distance from `a` in a direction, and the direction there.
    pub fn direct(&self, a: Point, azimuth: f64, distance: f64) -> (Point, f64) {
        let (lat, lon, to) =
            self.exact
                .direct(self.degrees(a.y), self.degrees(a.x), azimuth, distance);
        let lon = if lon == -180.0 { 180.0 } else { lon };
        (Point::new(self.of_degrees(lon), self.of_degrees(lat)), to)
    }
}
