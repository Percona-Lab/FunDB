//! Distances between shapes.

use crate::Error;
use crate::bounds::Relation;
use crate::geometry::{Geometry, Point};
use crate::measure::square_distance;
use crate::relate::relate;
use crate::shape::{Edges, Place, Shape};
use crate::space::Earth;
use std::f64::consts::PI;

/// The distance between two shapes that are not empty.
pub fn between(a: &Shape, b: &Shape) -> Result<f64, Error> {
    if let (Geometry::Point(p), Geometry::Point(q)) = (&a.geometry, &b.geometry) {
        return Ok(a.space.distance(*p, *q));
    }
    let (dots, others) = (a.dimension < 1, b.dimension < 1);
    if !dots && !others && relate(Relation::Intersects, a, b, &|_| true)? {
        return Ok(0.0);
    }
    let mut best = f64::INFINITY;
    let mut from = |x: &Shape, y: &Shape| {
        x.geometry.points(|p| {
            if best > 0.0 {
                best = best.min(y.reach(p, best));
            }
        });
    };
    if dots || !others {
        from(a, b);
    }
    if !dots {
        from(b, a);
    }
    Ok(best)
}

impl Shape {
    /// The distance of `p` to the shape. If it is not less than `limit`, it may be any number that
    /// is not less either.
    fn reach(&self, p: Point, limit: f64) -> f64 {
        let (space, parts, mut best) = (&*self.space, self.parts(), limit);
        for d in &parts.dots {
            best = best.min(space.distance(p, *d));
        }
        let inside = |a: &crate::shape::Area| a.locate(space, p) != Place::Outside;
        if parts.areas.iter().any(inside) {
            return 0.0;
        }
        let rings = parts.areas.iter().flat_map(|a| &a.rings);
        for e in parts.lines.iter().chain(rings.map(|(r, _)| r)) {
            best = match &space.earth {
                Some(earth) => earth.reach(p, e, best),
                None if e.bounds.away(p) >= best => best,
                None => {
                    let square = |e: &crate::shape::Edge| square_distance(p, e.a, e.b);
                    let least = e.list.iter().map(square).fold(f64::INFINITY, f64::min);
                    best.min(least.sqrt())
                }
            };
        }
        best
    }
}

type Vector = [f64; 3];

fn product(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The place on a sphere with the radius 1.
pub(crate) fn on_sphere(lon: f64, lat: f64) -> Vector {
    let ((sin_lat, cos_lat), (sin_lon, cos_lon)) = (lat.sin_cos(), lon.sin_cos());
    [cos_lat * cos_lon, cos_lat * sin_lon, sin_lat]
}

/// The angle between `v` and the great circle from `a` to `b`.
fn arc_distance(v: Vector, a: Vector, b: Vector) -> f64 {
    let angle = |a, b| {
        let c = product(a, b);
        dot(c, c).sqrt().atan2(dot(a, b))
    };
    let n = product(a, b);
    let length = dot(n, n).sqrt();
    // Is the nearest point of the great circle between a and b?
    if length >= 1e-15 && dot(product(n, a), v) > 0.0 && dot(product(b, n), v) > 0.0 {
        return (dot(n, v) / length).clamp(-1.0, 1.0).asin().abs();
    }
    angle(v, a).min(angle(v, b))
}

impl Earth {
    /// The distance of `p` to the nearest edge. Only those that can be the nearest by an estimate
    /// on the sphere are looked at exactly.
    fn reach(&self, p: Point, e: &Edges, limit: f64) -> f64 {
        const OFF: f64 = 0.01; // the sphere is at most as wrong as this
        let unit = |p: Point| on_sphere(p.x * self.unit, p.y * self.unit);
        let (v, radius) = (unit(p), self.radius());
        let mut least = limit / (1.0 - OFF);
        let mut b = unit(e.list[0].a);
        let guess = |e: &crate::shape::Edge| {
            let a = b;
            b = unit(e.b);
            let guess = radius * arc_distance(v, a, b);
            least = least.min(guess);
            guess
        };
        let guesses: Vec<f64> = e.list.iter().map(guess).collect();
        let mut best = limit;
        for (e, g) in e.list.iter().zip(guesses) {
            let low = g * (1.0 - OFF);
            if low <= least * (1.0 + OFF) && low < best {
                best = best.min(self.edge_distance(p, e.a, e.b));
            }
        }
        best
    }

    /// The distance of `p` to the geodesic from `a` to `b`.
    fn edge_distance(&self, p: Point, a: Point, b: Point) -> f64 {
        let far = |q: Point| self.distance(p, q);
        let ends = far(a).min(far(b));
        let edge = self.inverse(a, b);
        if edge.length == 0.0 {
            return ends;
        }
        // Newton's way to the point where the line to p is at a right angle.
        let r = self.radius();
        let step = |length: f64, angle: f64| {
            let d = length / r;
            r * (d.sin() * angle.to_radians().cos()).atan2(d.cos())
        };
        let way = self.inverse(a, p);
        let mut at = step(way.length, way.from - edge.from);
        let mut q = a;
        for _ in 0..20 {
            at = at.clamp(0.0, edge.length);
            let here;
            (q, here) = self.direct(a, edge.from, at);
            let way = self.inverse(q, p);
            if way.length == 0.0 {
                return 0.0;
            }
            let next = (at + step(way.length, way.from - here)).clamp(0.0, edge.length);
            if (next - at).abs() < 1e-6 {
                break;
            }
            at = next;
        }
        ends.min(far(q))
    }
}

/// The distance of two points in degrees on a sphere.
pub fn sphere_distance(a: Point, b: Point, radius: f64) -> f64 {
    const DEGREE: f64 = PI / 180.0;
    let (lat1, lat2) = (a.y * DEGREE, b.y * DEGREE);
    let x = ((lat2 - lat1) / 2.0).sin();
    let y = ((b.x - a.x) * DEGREE / 2.0).sin();
    let h = x * x + lat1.cos() * lat2.cos() * y * y;
    radius * 2.0 * h.min(1.0).sqrt().asin()
}
