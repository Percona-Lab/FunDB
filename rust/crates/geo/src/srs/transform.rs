//! Transformations between systems.

use std::f64::consts::{FRAC_PI_2, PI};

use super::wkt::{self, invalid};
use super::{Direction, Error, System, methods};

/// The unit of the EPSG dataset, which is not exactly pi/180.
pub(super) const DEGREE: f64 = 0.017453292519943278;

/// The shape of the earth. Projections work with a semi-major axis of 1.
#[derive(Clone, Copy, Default)]
pub(super) struct Ellipsoid {
    pub a: f64,
    /// Eccentricity.
    pub e: f64,
    /// Its square.
    pub es: f64,
    /// 1 - es.
    pub one: f64,
    /// Third flattening.
    pub n: f64,
    /// Radians in an angular unit.
    pub unit: f64,
    /// Metres in a linear unit.
    pub linear: f64,
}

impl Ellipsoid {
    /// A sphere with the same semi-major axis and units.
    pub(super) fn sphere(&self) -> Ellipsoid {
        Ellipsoid {
            e: 0.0,
            es: 0.0,
            one: 1.0,
            n: 0.0,
            ..*self
        }
    }
}

/// Two coordinates, and whether they are good.
pub(super) type Place = (f64, f64, bool);

/// A projection method with its parameters worked out. Angles are in radians, `lam` counts from the
/// longitude of origin, and x and y are easting and northing without the false ones, for a
/// semi-major axis of 1.
pub(super) trait Kernel: Send + Sync {
    fn forward(&self, lam: f64, phi: f64) -> Place;
    fn inverse(&self, x: f64, y: f64) -> Place;
}

/// What a projection method makes of its parameters.
pub(super) struct Setup {
    kernel: Box<dyn Kernel>,
    /// Longitude of origin in radians.
    lam: f64,
    /// False easting and northing in linear units, for the first and second coordinate.
    x: f64,
    y: f64,
    /// 1, or -1 if a coordinate counts to the west or the south.
    pub sx: f64,
    pub sy: f64,
    /// Factor for the semi-major axis.
    pub stretch: f64,
}

impl Setup {
    pub(super) fn new(kernel: impl Kernel + 'static, lam: f64, x: f64, y: f64) -> Setup {
        Setup {
            kernel: Box::new(kernel),
            lam,
            x,
            y,
            sx: 1.0,
            sy: 1.0,
            stretch: 1.0,
        }
    }
}

/// Converts between the longitude and latitude in radians and the coordinates of a system.
pub(super) struct Projection {
    setup: Setup,
    /// Linear units in a unit of the kernel.
    scale: f64,
}

impl Projection {
    pub(super) fn forward(&self, lam: f64, phi: f64) -> Place {
        let s = &self.setup;
        let (x, y, ok) = s.kernel.forward(wrap(lam - s.lam), phi);
        let (x, y) = (s.sx * self.scale * x, s.sy * self.scale * y);
        (s.x + x, s.y + y, ok)
    }

    pub(super) fn inverse(&self, x: f64, y: f64) -> Place {
        let s = &self.setup;
        let (x, y) = ((x - s.x) / self.scale * s.sx, (y - s.y) / self.scale * s.sy);
        let (lam, phi, ok) = s.kernel.inverse(x, y);
        (lam + s.lam, phi, ok)
    }
}

/// The same angle in [-pi, pi].
pub(super) fn wrap(lam: f64) -> f64 {
    if lam.abs() <= PI {
        return lam;
    }
    lam - 2.0 * PI * (lam / (2.0 * PI)).round()
}

/// What a transformation needs of a system.
struct Frame<'a> {
    /// Nothing for geographic systems.
    projection: Option<&'a Projection>,
    /// The unit of a geographic system, negative if the axis points west or south.
    sx: f64,
    sy: f64,
    /// Radians.
    meridian: f64,
    a: f64,
    es: f64,
    b: f64,
    /// 180 degrees in the unit.
    half: f64,
    /// Rotations in radians, the scale as a factor.
    shift: [f64; 7],
    /// The shift has rotations.
    turned: bool,
}

impl System {
    fn ellipsoid(&self) -> Ellipsoid {
        let f = match self.inverse_flattening {
            0.0 => 0.0,
            i => 1.0 / i,
        };
        let es = f * (2.0 - f);
        Ellipsoid {
            a: self.a,
            e: es.sqrt(),
            es,
            one: 1.0 - es,
            n: f / (2.0 - f),
            unit: self.angular_unit,
            linear: self.linear_unit,
        }
    }

    /// The projection of a projected system, if its method and parameters have a meaning.
    pub(super) fn project(&self) -> Option<&Projection> {
        if let Some(p) = self.projection.get() {
            return Some(p);
        }
        let m = methods::method(self.method).filter(|_| self.linear_unit != 0.0)?;
        let e = self.ellipsoid();
        let (setup, ok) = (m.make)(&e, &self.parameters);
        let scale = e.a / self.linear_unit * setup.stretch;
        ok.then(|| self.projection.get_or_init(|| Projection { setup, scale }))
    }

    fn frame(&self) -> Frame<'_> {
        let e = self.ellipsoid();
        let half = PI / self.angular_unit;
        let whole = half.round();
        let side = |d| if self.axes.contains(&d) { -self.angular_unit } else { self.angular_unit };
        let mut shift = self.to_wgs84.unwrap_or_default();
        for r in &mut shift[3..6] {
            *r *= PI / 180.0 / 3600.0;
        }
        shift[6] = 1.0 + shift[6] * 1e-6;
        Frame {
            projection: self.project().filter(|_| !self.geographic),
            sx: side(Direction::West),
            sy: side(Direction::South),
            meridian: self.prime_meridian * self.angular_unit,
            a: e.a,
            es: e.es,
            b: e.a * e.one.sqrt(),
            half: if (half - whole).abs() < 1e-9 { whole } else { half },
            shift,
            turned: shift[3..6].iter().any(|&r| r != 0.0),
        }
    }
}

/// Converts points from one system to another.
pub struct Transform<'a> {
    /// Nothing if the systems are the same.
    frames: Option<(Frame<'a>, Frame<'a>)>,
    /// The datums differ.
    datum: bool,
}

impl<'a> Transform<'a> {
    /// Prepares a transformation. A system can be transformed if it has a TOWGS84 clause or is
    /// based on EPSG 4326, and if its method is known.
    pub fn new(from: &'a System, to: &'a System) -> Result<Transform<'a>, Error> {
        if from.id == to.id {
            return Ok(Transform {
                frames: None,
                datum: false,
            });
        }
        let not = |number, way, s: &System| {
            let without = match number {
                wkt::SOURCE_WITHOUT_WGS84 | wkt::TARGET_WITHOUT_WGS84 => {
                    " The spatial reference system has no TOWGS84 clause."
                }
                _ => "",
            };
            invalid(number, format!("Transformation {way} SRID {} is not supported.{without}", s.id))
        };
        let unknown = |s: &System| !s.geographic && s.project().is_none();
        let unplaced = |s: &System| s.to_wgs84.is_none() && !s.wgs84;
        if from.a == 0.0 {
            return not(wkt::SOURCE_NOT_SUPPORTED, "from", from);
        } else if to.a == 0.0 {
            return not(wkt::TARGET_NOT_SUPPORTED, "to", to);
        } else if unplaced(from) {
            return not(wkt::SOURCE_WITHOUT_WGS84, "from", from);
        } else if unplaced(to) {
            return not(wkt::TARGET_WITHOUT_WGS84, "to", to);
        } else if unknown(from) {
            return not(wkt::SOURCE_NOT_SUPPORTED, "from", from);
        } else if unknown(to) {
            return not(wkt::TARGET_NOT_SUPPORTED, "to", to);
        }
        let (f, t) = (from.frame(), to.frame());
        // GRS 80 and WGS 84 count as the same ellipsoid, as in MySQL and PROJ 4. The difference is
        // 0.1 mm.
        let datum = f.a != t.a || (f.es - t.es).abs() > 5e-11 || f.shift != t.shift;
        Ok(Transform {
            frames: Some((f, t)),
            datum,
        })
    }

    /// Transforms a point. Nothing comes back if it is not on the earth or the projection has no
    /// result there.
    pub fn point(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let Some((from, to)) = &self.frames else {
            return Some((x, y));
        };
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        let (lam, phi, ok) = match from.projection {
            Some(p) => p.inverse(x, y),
            None => (x * from.sx, y * from.sy, true),
        };
        if !(ok && phi.abs() <= FRAC_PI_2 + 1e-9 && lam.abs() < 1e6) {
            return None;
        }
        let (mut lam, mut phi) = (lam + from.meridian, phi.clamp(-FRAC_PI_2, FRAC_PI_2));
        if self.datum {
            (lam, phi) = shift(from, to, lam, phi);
        }
        lam -= to.meridian;
        let (x, y, ok) = match to.projection {
            Some(p) => p.forward(lam, phi),
            None => {
                // Rounding must not lead out of the range of coordinates. West of 180 degrees is
                // the same as east.
                let (x, half) = (wrap(lam) / to.sx, to.half);
                let x = if x <= -half || x > half { half } else { x };
                (x, (phi / to.sy).clamp(-half / 2.0, half / 2.0), true)
            }
        };
        (ok && x.is_finite() && y.is_finite()).then_some((x, y))
    }
}

/// Changes the datum through geocentric coordinates, with 7 parameters each to and from WGS 84.
fn shift(f: &Frame, g: &Frame, lam: f64, phi: f64) -> (f64, f64) {
    let (sin, cos) = phi.sin_cos();
    let nu = f.a / (1.0 - f.es * sin * sin).sqrt();
    let (sinl, cosl) = lam.sin_cos();
    let (mut x, mut y, mut z) = (nu * cos * cosl, nu * cos * sinl, nu * (1.0 - f.es) * sin);
    let s = &f.shift;
    if f.turned {
        (x, y, z) = (
            x - s[5] * y + s[4] * z,
            s[5] * x + y - s[3] * z,
            -s[4] * x + s[3] * y + z,
        );
    }
    (x, y, z) = (s[6] * x + s[0], s[6] * y + s[1], s[6] * z + s[2]);
    let s = &g.shift;
    (x, y, z) = ((x - s[0]) / s[6], (y - s[1]) / s[6], (z - s[2]) / s[6]);
    if g.turned {
        (x, y, z) = (
            x + s[5] * y - s[4] * z,
            -s[5] * x + y + s[3] * z,
            s[4] * x - s[3] * y + z,
        );
    }
    // The latitude by iteration on the reduced latitude; near the surface one more round is exact.
    let p = x.hypot(y);
    if p == 0.0 {
        return (0.0, FRAC_PI_2.copysign(z));
    }
    let r = g.b / g.a;
    let second = g.es / (1.0 - g.es) * g.b;
    let (mut u, mut phi) = (z / (p * r), 0.0);
    for _ in 0..2 {
        let c = 1.0 / (1.0 + u * u).sqrt();
        let w = u * c;
        phi = ((z + second * w * w * w) / (p - g.es * g.a * c * c * c)).atan();
        u = r * phi.tan();
    }
    (y.atan2(x), phi)
}
