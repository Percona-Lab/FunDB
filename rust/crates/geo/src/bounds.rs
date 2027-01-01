//! Bounding boxes.

use crate::geometry::{Geometry, Kind, Part, Point, Reader, kind_of, point_of};
use crate::space::{Earth, Path, Space};
use std::f64::consts::PI;

/// A bounding box. In geographic systems `max.x` can be beyond 180 degrees if the box crosses the
/// antimeridian; `min.x` is always within the usual range. An empty geometry has none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

/// A relation between two geometries or their boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Intersects,
    Disjoint,
    Contains,
    Within,
    Covers,
    CoveredBy,
    Equals,
    Touches,
    Crosses,
    Overlaps,
}

impl Relation {
    /// The relation of b to a that is the same as this one of a to b.
    pub fn swapped(self) -> Relation {
        match self {
            Relation::Contains => Relation::Within,
            Relation::Within => Relation::Contains,
            Relation::Covers => Relation::CoveredBy,
            Relation::CoveredBy => Relation::Covers,
            r => r,
        }
    }
}

/// Which poles are inside a ring.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Poles {
    pub north: bool,
    pub south: bool,
}

impl Bounds {
    pub(crate) const NONE: Bounds = Bounds {
        min: Point::new(f64::INFINITY, f64::INFINITY),
        max: Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
    };

    pub const fn of(p: Point) -> Bounds {
        Bounds { min: p, max: p }
    }

    pub const fn new(x: f64, y: f64, x2: f64, y2: f64) -> Bounds {
        Bounds {
            min: Point::new(x, y),
            max: Point::new(x2, y2),
        }
    }

    pub(crate) fn add(&mut self, p: Point) {
        self.min = Point::new(self.min.x.min(p.x), self.min.y.min(p.y));
        self.max = Point::new(self.max.x.max(p.x), self.max.y.max(p.y));
    }

    pub fn join(&mut self, b: Bounds) {
        self.add(b.min);
        self.add(b.max);
    }

    pub(crate) fn of_line(list: &[Point]) -> Bounds {
        let mut b = Bounds::NONE;
        list.iter().for_each(|p| b.add(*p));
        b
    }

    /// Allows for rounding errors.
    pub(crate) fn grown(self) -> Bounds {
        const E: f64 = 1.0 / (1u64 << 46) as f64;
        let most = |a: f64, b: f64| E * a.abs().max(b.abs()).max(1.0);
        let (dx, dy) = (
            most(self.min.x, self.max.x),
            most(self.min.y, self.max.y),
        );
        Bounds::new(
            self.min.x - dx,
            self.min.y - dy,
            self.max.x + dx,
            self.max.y + dy,
        )
    }

    /// How far `p` is from the box on a plane.
    pub(crate) fn away(&self, p: Point) -> f64 {
        let out = |lo: f64, x: f64, hi: f64| (lo - x).max(x - hi).max(0.0);
        let (x, y) = (
            out(self.min.x, p.x, self.max.x),
            out(self.min.y, p.y, self.max.y),
        );
        x.hypot(y)
    }

    /// The polygon, or a line or point if it has no area.
    pub fn to_geometry(&self) -> Geometry {
        let (lo, hi) = (self.min, self.max);
        match () {
            _ if lo == hi => Geometry::Point(lo),
            _ if lo.x == hi.x || lo.y == hi.y => Geometry::Line(vec![lo, hi]),
            _ => {
                let (right, left) = (Point::new(hi.x, lo.y), Point::new(lo.x, hi.y));
                Geometry::Polygon(vec![vec![lo, right, hi, left, lo]])
            }
        }
    }
}

impl Reader<'_> {
    /// Adds all points.
    fn bounds(&mut self, b: &mut Bounds, depth: usize) -> Option<()> {
        let line = |r: &mut Self, b: &mut Bounds| {
            for _ in 0..r.count(16)? {
                b.add(r.point()?);
            }
            Some(())
        };
        match self.header()? {
            Kind::Point => b.add(self.point()?),
            Kind::Line => line(self, b)?,
            Kind::Polygon => {
                for _ in 0..self.count(4)? {
                    line(self, b)?;
                }
            }
            _ if depth > crate::geometry::DEPTH => return None,
            _ => {
                for _ in 0..self.count(9)? {
                    self.bounds(b, depth + 1)?;
                }
            }
        }
        Some(())
    }
}

impl Space {
    /// The box of a stored geometry, None if it is empty, no geometry or not on the globe. On a
    /// plane and for a point, that takes no more than looking at the coordinates.
    pub fn stored_bounds(&self, v: &[u8]) -> Option<Bounds> {
        if let Some(p) = point_of(v) {
            return Some(Bounds::of(p)).filter(|_| self.has(p));
        }
        kind_of(v)?;
        if self.is_geographic() {
            let g = Geometry::read(v)?;
            let mut inside = true;
            g.points(|p| inside &= self.has(p));
            return self.bounds(&g).filter(|_| inside);
        }
        let mut b = Bounds::NONE;
        let mut r = Reader::stored(v)?;
        r.bounds(&mut b, 0)?;
        (r.s.is_empty() && b.min.x <= b.max.x).then_some(b)
    }

    /// Whether `p` is a place on the globe, as all points are on a plane.
    pub fn has(&self, p: Point) -> bool {
        self.earth.as_ref().is_none_or(|e| e.has(p))
    }

    /// The box of a geometry, None if it is empty. In geographic systems it is that of the
    /// geodesics between the points, and the shorter way around the earth.
    pub fn bounds(&self, g: &Geometry) -> Option<Bounds> {
        let Some(earth) = &self.earth else {
            let mut b = Bounds::NONE;
            g.points(|p| b.add(p));
            return (b.min.x <= b.max.x).then_some(b);
        };
        let mut spans = vec![];
        g.parts(|p| {
            spans.push(match p {
                Part::Point(p) => Bounds::of(p),
                Part::Line(l) => earth.path_bounds(l),
                Part::Polygon(r) => earth.polygon_bounds(&r[0]),
            });
        });
        (!spans.is_empty()).then(|| earth.around(&mut spans))
    }

    /// The box of a line, with the longitudes that it goes through.
    pub(crate) fn line_bounds(&self, list: &[Point]) -> Bounds {
        match &self.earth {
            Some(e) => e.path_bounds(list),
            None => Bounds::of_line(list),
        }
    }

    /// What is to be added to longitudes to find the same place.
    fn shifts(&self) -> &'static [f64] {
        if self.is_geographic() {
            &[0.0, 1.0, -1.0]
        } else {
            &[0.0]
        }
    }

    /// Whether two boxes have a point in common.
    pub fn overlap(&self, a: &Bounds, b: &Bounds) -> bool {
        if a.min.y > b.max.y || b.min.y > a.max.y {
            return false;
        }
        let meets = |d: &f64| {
            let d = d * self.full();
            a.min.x <= b.max.x + d && b.min.x + d <= a.max.x
        };
        self.shifts().iter().any(meets)
    }

    /// Whether all of `b` is in `a`.
    pub fn covers(&self, a: &Bounds, b: &Bounds) -> bool {
        if a.min.y > b.min.y || b.max.y > a.max.y {
            return false;
        }
        let around = |d: &f64| {
            let d = d * self.full();
            a.min.x <= b.min.x + d && b.max.x + d <= a.max.x
        };
        self.is_geographic() && a.max.x - a.min.x >= self.full()
            || self.shifts().iter().any(around)
    }

    /// Whether the inner parts of two boxes have a point in common, where the inner part of a side
    /// without length is all of it.
    fn inner(&self, a: &Bounds, b: &Bounds) -> bool {
        let side = |a: (f64, f64), b: (f64, f64)| match (a.0 == a.1, b.0 == b.1) {
            (true, true) => a.0 == b.0,
            (true, false) => b.0 < a.0 && a.0 < b.1,
            (false, true) => a.0 < b.0 && b.0 < a.1,
            _ => a.0 < b.1 && b.0 < a.1,
        };
        side((a.min.y, a.max.y), (b.min.y, b.max.y))
            && self.shifts().iter().any(|d| {
                let d = d * self.full();
                side((a.min.x, a.max.x), (b.min.x + d, b.max.x + d))
            })
    }

    /// Whether two boxes have a relation.
    pub fn relate_bounds(&self, r: Relation, a: &Bounds, b: &Bounds) -> bool {
        match r {
            Relation::Intersects => self.overlap(a, b),
            Relation::Disjoint => !self.overlap(a, b),
            Relation::Covers => self.covers(a, b),
            Relation::CoveredBy => self.covers(b, a),
            Relation::Contains => self.covers(a, b) && self.inner(a, b),
            Relation::Within => self.covers(b, a) && self.inner(a, b),
            Relation::Equals => self.covers(a, b) && self.covers(b, a),
            Relation::Touches => self.overlap(a, b) && !self.inner(a, b),
            Relation::Overlaps => self.inner(a, b) && !self.covers(a, b) && !self.covers(b, a),
            Relation::Crosses => false,
        }
    }

    /// A box that has all points within `d` metres of `b` in it, on a sphere or an ellipsoid with
    /// at least the radius.
    pub fn spread(&self, mut b: Bounds, d: f64, radius: f64) -> Bounds {
        let (quarter, unit) = match &self.earth {
            Some(e) => (e.quarter, e.unit),
            None => (90.0, PI / 180.0),
        };
        let angle = d / radius * 1.01 / unit;
        b.min.y -= angle;
        b.max.y += angle;
        let half = 2.0 * quarter;
        if b.min.y <= -quarter || b.max.y >= quarter {
            return Bounds::new(-half, b.min.y.max(-quarter), half, b.max.y.min(quarter));
        }
        let lat = b.min.y.abs().max(b.max.y.abs()) * unit;
        let x = (angle * unit).min(PI / 2.0).sin() / lat.cos();
        if x >= 1.0 {
            return Bounds::new(-half, b.min.y, half, b.max.y);
        }
        let x = x.asin() * 1.01 / unit;
        b.min.x -= x;
        b.max.x += x;
        match &self.earth {
            _ if b.max.x - b.min.x >= 2.0 * half => (b.min.x, b.max.x) = (-half, half),
            Some(e) => b = e.in_range(b),
            None => {}
        }
        b
    }
}

impl Earth {
    /// The box around all of `list` that spans the fewest longitudes. The list gets another order.
    pub fn around(&self, list: &mut [Bounds]) -> Bounds {
        let full = 4.0 * self.quarter;
        let mut b = list[0];
        if list.len() == 1 {
            return b;
        }
        for c in &list[1..] {
            (b.min.y, b.max.y) = (b.min.y.min(c.min.y), b.max.y.max(c.max.y));
        }
        list.sort_unstable_by(|a, b| a.min.x.total_cmp(&b.min.x));
        // The largest gap between them is what the result leaves out.
        let mut reach = list[0].max.x;
        let (mut start, mut gap) = (0, f64::NEG_INFINITY);
        for (i, c) in list.iter().enumerate().skip(1) {
            if c.min.x - reach > gap {
                (start, gap) = (i, c.min.x - reach);
            }
            reach = reach.max(c.max.x);
        }
        let last = list[0].min.x + full - reach;
        if last >= gap {
            (start, gap) = (0, last);
        }
        if gap <= 0.0 {
            (b.min.x, b.max.x) = (-full / 2.0, full / 2.0);
            return b;
        }
        (b.min.x, b.max.x) = (list[start].min.x, f64::NEG_INFINITY);
        for (i, c) in list.iter().enumerate() {
            let turn = if i < start { full } else { 0.0 };
            b.max.x = b.max.x.max(c.max.x + turn);
        }
        b
    }

    /// The box of a line of geodesics.
    fn path_bounds(&self, list: &[Point]) -> Bounds {
        let (mut x, mut widest) = (list[0].x, 0f64);
        let mut b = Bounds::of(list[0]);
        for w in list.windows(2) {
            let d = self.turn(w[0].x, w[1].x);
            x += d;
            widest = widest.max(d.abs());
            b.add(Point::new(x, w[1].y));
        }
        let most = self.most_bulge(widest);
        let inner = (b.min.y + most)..=(b.max.y - most);
        for w in list.windows(2) {
            if inner.contains(&w[0].y) && inner.contains(&w[1].y) {
                continue; // too far from the edges of the box
            }
            if let Some((lo, hi)) = self.bulge(w[0], w[1], self.turn(w[0].x, w[1].x)) {
                (b.min.y, b.max.y) = (b.min.y.min(lo), b.max.y.max(hi));
            }
        }
        self.in_range(b)
    }

    /// Moves a box so that its west side is in the usual range.
    fn in_range(&self, mut b: Bounds) -> Bounds {
        let full = 4.0 * self.quarter;
        if b.max.x - b.min.x >= full {
            (b.min.x, b.max.x) = (-full / 2.0, full / 2.0);
            return b;
        }
        let mut by = 0.0;
        while b.min.x + by <= -full / 2.0 && b.min.x + by + full <= full / 2.0 {
            by += full;
        }
        while b.min.x + by > full / 2.0 {
            by -= full;
        }
        if b.min.x + by < -full / 2.0 {
            by += full;
        }
        b.min.x += by;
        b.max.x += by;
        b
    }

    /// More than a geodesic over `d` degrees of longitude goes beyond the latitudes of its ends. On
    /// a sphere, one between two points of latitude b reaches the latitude with the tangent
    /// tan(b)/cos(d/2), which is most of all beyond b at 45 degrees.
    pub(crate) fn most_bulge(&self, d: f64) -> f64 {
        let c = (d * self.unit / 2.0).cos();
        if c < 0.1 {
            return 2.0 * self.quarter;
        }
        -c.ln() / 2.0 / self.unit * 1.05
    }

    /// The range of latitudes of a geodesic if it goes beyond those of its ends. `d` is the
    /// difference of the longitudes.
    pub(crate) fn bulge(&self, p: Point, q: Point, d: f64) -> Option<(f64, f64)> {
        let pole = |p: Point| p.y.abs() == self.quarter;
        if d == 0.0 || p.y == 0.0 && q.y == 0.0 || pole(p) || pole(q) {
            return None;
        }
        let (least, most) = (p.y.min(q.y), p.y.max(q.y));
        if d.abs() == 2.0 * self.quarter {
            return Some(match p.y + q.y >= 0.0 {
                true => (least, self.quarter),
                false => (-self.quarter, most),
            });
        }
        let Path { from, to, .. } = self.inverse(p, q);
        // The northernmost point is between them if the direction changes from north to south.
        let (from, to) = (from.to_radians(), to.to_radians());
        let (c1, c2) = (from.cos(), to.cos());
        if c1 > 0.0 && c2 > 0.0 || c1 < 0.0 && c2 < 0.0 || c1 == 0.0 || c2 == 0.0 {
            return None;
        }
        // Clairaut: the cosine of the reduced latitude times the sine of the azimuth stays.
        let flat = 1.0 - self.flattening();
        let bet = (flat * (p.y * self.unit).tan()).atan();
        let top = (from.sin().abs() * bet.cos()).min(1.0).acos();
        let lat = (top.tan() / flat).atan() / self.unit;
        Some(if c1 > 0.0 { (least, lat) } else { (-lat, most) })
    }

    /// The box of the inside of a ring.
    pub(crate) fn polygon_bounds(&self, ring: &[Point]) -> Bounds {
        let mut b = self.path_bounds(ring);
        let inside = self.poles_in(ring);
        if inside.north || inside.south {
            (b.min.x, b.max.x) = (-2.0 * self.quarter, 2.0 * self.quarter);
        }
        if inside.north {
            b.max.y = self.quarter;
        }
        if inside.south {
            b.min.y = -self.quarter;
        }
        b
    }

    /// Which poles are inside a ring. Inside is where the smaller area is.
    pub(crate) fn poles_in(&self, ring: &[Point]) -> Poles {
        let turns: f64 = ring.windows(2).map(|w| self.turn(w[0].x, w[1].x)).sum();
        let half = 2.0 * PI * self.authalic;
        if turns.abs() >= 2.0 * self.quarter {
            // It goes around the earth. The area between the ring and the south pole decides.
            let below = self.cap_area(ring);
            return Poles {
                north: below > half,
                south: below <= half,
            };
        }
        let b = Bounds::of_line(ring);
        let large = b.max.x - b.min.x >= self.quarter && self.cap_area(ring) > half;
        Poles {
            north: large,
            south: large,
        }
    }

    /// The area between a ring that goes around the earth and the south pole, or that of a ring that
    /// does not.
    fn cap_area(&self, ring: &[Point]) -> f64 {
        let (mut excess, mut turns) = (0.0, 0.0);
        for w in ring.windows(2) {
            let d = self.turn(w[0].x, w[1].x);
            if d == 0.0 {
                continue;
            }
            turns += d;
            let u = self.unit;
            excess += self.segment_area(0.0, w[0].y * u, d * u, w[1].y * u).0;
        }
        if turns.abs() < 2.0 * self.quarter {
            return excess.abs() * self.authalic;
        }
        if turns < 0.0 {
            excess = -excess;
        }
        (2.0 * PI + excess) * self.authalic
    }
}

/// Appends a box: 16 bytes for a point, else 32.
pub fn put_bounds(b: &mut Vec<u8>, bounds: &Bounds) {
    crate::geometry::put_point(b, bounds.min);
    if bounds.min != bounds.max {
        crate::geometry::put_point(b, bounds.max);
    }
}

/// Reads what `put_bounds` has written.
pub fn read_bounds(b: &[u8]) -> Option<Bounds> {
    let point = |b: &[u8]| {
        let (x, y) = b.split_first_chunk::<8>()?;
        Some(Point::new(
            f64::from_le_bytes(*x),
            f64::from_le_bytes(y.try_into().ok()?),
        ))
    };
    match b.len() {
        16 => Some(Bounds::of(point(b)?)),
        32 => Some(Bounds {
            min: point(&b[..16])?,
            max: point(&b[16..])?,
        }),
        _ => None,
    }
}

