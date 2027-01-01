//! Geometries with what makes it fast to compare them with others.

use crate::bounds::{Bounds, Poles};
use crate::geometry::{Geometry, Line, Part, Point};
use crate::space::{Earth, Space, cross, near, same};
use crate::strips::Strips;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// A geometry for questions about it and others.
pub struct Shape {
    pub space: Arc<Space>,
    pub geometry: Geometry,
    /// None if it is empty.
    pub bounds: Option<Bounds>,
    /// Of the largest part, -1 if it is empty.
    pub dimension: i32,
    parts: OnceLock<Parts>,
}

/// Where a point is relative to a shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Outside,
    Border,
    Inside,
}

#[derive(Default)]
pub(crate) struct Parts {
    pub areas: Vec<Area>,
    pub lines: Vec<Edges>,
    /// How many lines end at a point.
    ends: HashMap<(u64, u64), u32>,
    pub dots: Vec<Point>,
}

/// A polygon.
pub(crate) struct Area {
    bounds: Bounds,
    pub rings: Vec<(Edges, Poles)>,
}

/// The segments of a line or ring. In geographic systems the x of their ends are those of the way
/// that the segment takes, which can be beyond 180 degrees.
pub(crate) struct Edges {
    pub list: Vec<Edge>,
    pub bounds: Bounds,
    strips: Strips,
}

pub(crate) struct Edge {
    pub a: Point,
    pub b: Point,
    /// The bits of the direction of the geodesic at `a` in degrees, 0 if it is not known yet.
    azimuth: AtomicU64,
}

/// The distance in metres below which a point is on a geodesic: about the precision of the
/// coordinates.
const ON_LINE: f64 = 2e-8;

impl Edge {
    pub fn new(a: Point, b: Point) -> Edge {
        Edge {
            a,
            b,
            azimuth: AtomicU64::new(0),
        }
    }
}

fn is_between(x: f64, a: f64, b: f64) -> bool {
    a <= x && x <= b || b <= x && x <= a
}

/// 1, -1 or 0.
fn sign(x: f64) -> i32 {
    (x > 0.0) as i32 - (x < 0.0) as i32
}

impl Edges {
    fn new(space: &Space, list: &[Point], bounds: Bounds) -> Edges {
        let edge = |w: &[Point]| {
            let (mut a, mut b) = (w[0], w[1]);
            if let Some(earth) = &space.earth {
                let (d, full) = (earth.turn(a.x, b.x), space.full());
                let mut west = a.x + d.min(0.0);
                while west < bounds.min.x - 1e-12 {
                    west += full;
                    a.x += full;
                }
                while west >= bounds.min.x + full {
                    west -= full;
                    a.x -= full;
                }
                b.x = a.x + d;
            }
            Edge::new(a, b)
        };
        let list: Vec<Edge> = list.windows(2).map(edge).collect();
        let range = |i: usize| {
            let e: &Edge = &list[i];
            (e.a.x.min(e.b.x), e.a.x.max(e.b.x))
        };
        Edges {
            strips: Strips::new(list.len(), bounds.min.x, bounds.max.x, range),
            list,
            bounds,
        }
    }

    /// A longitude as it is within the edges.
    fn moved(&self, space: &Space, x: f64) -> f64 {
        let (lo, full) = (self.bounds.min.x, space.full());
        match () {
            _ if x < lo => x + full,
            _ if space.is_geographic() && x >= lo + full => x - full,
            _ => x,
        }
    }

    /// The segments that have the x of `p`, with `p` as they have it.
    fn at<'s>(&'s self, space: &Space, p: Point) -> impl Iterator<Item = (&'s Edge, Point)> {
        let full = space.full();
        self.strips.at(p.x).filter_map(move |i| {
            let (e, mut p) = (&self.list[i], p);
            if !is_between(p.x, e.a.x, e.b.x) {
                p.x += full;
            }
            is_between(p.x, e.a.x, e.b.x).then_some((e, p))
        })
    }

    /// Where `p` is in relation to a ring.
    fn locate(&self, space: &Space, mut p: Point, poles: Poles) -> Place {
        p.x = self.moved(space, p.x);
        let b = &self.bounds;
        if !(b.min.x..=b.max.x).contains(&p.x) || !(b.min.y..=b.max.y).contains(&p.y) {
            return Place::Outside;
        }
        let mut odd = poles.north;
        if let Some(earth) = &space.earth
            && p.y.abs() == earth.quarter
        {
            // All longitudes are the same place.
            if self.list.iter().any(|e| e.a.y == p.y) {
                return Place::Border;
            }
            odd = if p.y > 0.0 { poles.north } else { poles.south };
        } else {
            for (e, p) in self.at(space, p) {
                if same(p, e.a) || same(p, e.b) {
                    return Place::Border;
                }
                if e.a.x == e.b.x {
                    if is_between(p.y, e.a.y, e.b.y) {
                        return Place::Border;
                    }
                    continue;
                }
                match space.side(e, p) {
                    0 => return Place::Border,
                    // Each end counts for one of the neighbours.
                    1 if p.x < e.a.x.max(e.b.x) => odd = !odd,
                    _ => {}
                }
            }
        }
        if odd { Place::Inside } else { Place::Outside }
    }

    /// Whether `p` is on one of the edges.
    fn has(&self, space: &Space, mut p: Point) -> bool {
        if p.y < self.bounds.min.y || p.y > self.bounds.max.y {
            return false;
        }
        p.x = self.moved(space, p.x);
        let on = |(e, p): (&Edge, Point)| same(p, e.a) || same(p, e.b) || space.on(e, p);
        self.at(space, p).any(on)
    }
}

impl Space {
    /// Where the segment is as seen from `p`, whose x is within that of the segment: 1 north of it,
    /// -1 south of it, 0 on it.
    fn side(&self, e: &Edge, p: Point) -> i32 {
        match &self.earth {
            Some(earth) => earth.side(e, p),
            None if e.b.x > e.a.x => -sign(cross(e.a, e.b, p)),
            None => sign(cross(e.a, e.b, p)),
        }
    }

    /// Whether `p`, whose x is within that of the segment, is on it.
    pub(crate) fn on(&self, e: &Edge, p: Point) -> bool {
        let inside = is_between(p.y, e.a.y, e.b.y);
        if near(e.a.x, e.b.x) {
            return inside && near(e.a.x, p.x);
        }
        (inside || self.is_geographic()) && self.side(e, p) == 0
    }
}

impl Earth {
    fn side(&self, e: &Edge, p: Point) -> i32 {
        let (a, b) = (e.a, e.b);
        let d = b.x - a.x;
        if d.abs() >= 2.0 * self.quarter {
            return if a.y + b.y >= 0.0 { 1 } else { -1 }; // over a pole
        }
        if a.y == 0.0 && b.y == 0.0 {
            return -sign(p.y);
        }
        // The great circle on the auxiliary sphere is close enough for most points, but not for
        // latitudes beyond these radians.
        const STEEP: f64 = 1.4;
        let u = self.unit;
        let steep = |p: Point| (p.y * u).abs() >= STEEP;
        if !steep(a) && !steep(b) && !steep(p) && (d * u).abs() < 2.5 {
            let (t1, t2) = ((a.y * u).tan(), (b.y * u).tan());
            let length = (d * u).abs();
            let parts = t1 * ((b.x - p.x) * u).sin() + t2 * ((p.x - a.x) * u).sin();
            let t = parts / (d * u).sin();
            let slope = (t2 - t1).abs() + t.abs() * length;
            let diff = t - (p.y * u).tan();
            if diff.abs() > 1e-12 + 6.0 * self.flattening() * slope * (1.0 + length) {
                return sign(diff);
            }
        }
        let x = self.off_track(e, p);
        match () {
            _ if x.abs() <= ON_LINE => 0,
            _ if (x > 0.0) == (d > 0.0) => 1,
            _ => -1,
        }
    }

    /// How far `p` is to the right of a geodesic.
    fn off_track(&self, e: &Edge, p: Point) -> f64 {
        let mut azimuth = f64::from_bits(e.azimuth.load(Relaxed));
        if azimuth == 0.0 {
            azimuth = self.inverse(e.a, e.b).from;
            if azimuth == 0.0 {
                azimuth = 360.0;
            }
            e.azimuth.store(azimuth.to_bits(), Relaxed);
        }
        let way = self.inverse(e.a, p);
        let angle = (way.from - azimuth).to_radians();
        self.axis() * ((way.length / self.axis()).sin() * angle.sin()).asin()
    }
}

impl Area {
    fn new(space: &Space, rings: &[Line]) -> Area {
        let rings: Vec<_> = rings
            .iter()
            .map(|r| match &space.earth {
                Some(e) => (Edges::new(space, r, e.polygon_bounds(r)), e.poles_in(r)),
                None => (Edges::new(space, r, Bounds::of_line(r)), Poles::default()),
            })
            .collect();
        Area {
            bounds: rings[0].0.bounds,
            rings,
        }
    }

    pub fn locate(&self, space: &Space, p: Point) -> Place {
        for (i, (ring, poles)) in self.rings.iter().enumerate() {
            match ring.locate(space, p, *poles) {
                Place::Border => return Place::Border,
                Place::Outside if i == 0 => return Place::Outside,
                Place::Inside if i > 0 => return Place::Outside,
                _ => {}
            }
        }
        Place::Inside
    }
}

impl Shape {
    pub fn new(space: &Arc<Space>, geometry: Geometry) -> Shape {
        Shape {
            bounds: space.bounds(&geometry),
            dimension: geometry.dimension(),
            space: space.clone(),
            geometry,
            parts: OnceLock::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bounds.is_none()
    }

    /// Whether the boxes have a point in common.
    pub(crate) fn is_near(&self, b: &Bounds) -> bool {
        let meets = |a: &Bounds| self.space.overlap(a, b);
        self.bounds.as_ref().is_some_and(meets)
    }

    pub(crate) fn parts(&self) -> &Parts {
        self.parts.get_or_init(|| {
            let (space, mut parts) = (&*self.space, Parts::default());
            self.geometry.parts(|p| match p {
                Part::Point(p) => parts.dots.push(p),
                Part::Line(l) => {
                    let edges = Edges::new(space, l, space.line_bounds(l));
                    parts.lines.push(edges);
                    for p in [l[0], l[l.len() - 1]] {
                        *parts.ends.entry(p.key()).or_default() += 1;
                    }
                }
                Part::Polygon(r) => parts.areas.push(Area::new(space, r)),
            });
            parts
        })
    }

    /// Where `p` is in relation to the shape. A point of a collection that is on one of its lines or
    /// polygons does not count.
    pub(crate) fn locate(&self, p: Point) -> Place {
        match self.locate_large(p) {
            Place::Outside if self.parts().dots.iter().any(|d| same(*d, p)) => Place::Inside,
            place => place,
        }
    }

    /// Whether there are points that are not on lines or polygons of the shape.
    pub(crate) fn has_dots(&self) -> bool {
        let alone = |p: &Point| self.locate_large(*p) == Place::Outside;
        self.parts().dots.iter().any(alone)
    }

    /// The same without the points of the shape.
    fn locate_large(&self, p: Point) -> Place {
        let at = Bounds::of(p);
        if !self.is_near(&at) {
            return Place::Outside;
        }
        let (space, parts) = (&*self.space, self.parts());
        let mut found = Place::Outside;
        for a in &parts.areas {
            if parts.areas.len() > 1 && !space.overlap(&a.bounds, &at) {
                continue;
            }
            match a.locate(space, p) {
                Place::Inside => return Place::Inside,
                Place::Border => found = Place::Border,
                Place::Outside => {}
            }
        }
        for l in &parts.lines {
            if !l.has(space, p) {
                continue;
            }
            if parts.ends.get(&p.key()).is_none_or(|n| n % 2 == 0) {
                return Place::Inside;
            }
            found = Place::Border;
        }
        found
    }
}
