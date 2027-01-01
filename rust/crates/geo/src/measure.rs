//! Lengths, areas, centres and simpler forms.

use crate::geometry::{Geometry, Line, Part, Point};
use crate::space::{Space, cross, length, ring_area};

impl Space {
    /// The area of polygons.
    pub fn area(&self, g: &Geometry) -> f64 {
        let mut sum = 0.0;
        g.parts(|p| {
            if let Part::Polygon(r) = p {
                let size = |r: &Line| self.signed_area(r).abs();
                sum += size(&r[0]) - r[1..].iter().map(size).sum::<f64>();
            }
        });
        sum
    }

    /// The length of lines.
    pub fn length(&self, g: &Geometry) -> f64 {
        let mut sum = 0.0;
        g.parts(|p| {
            if let Part::Line(l) = p {
                sum += self.line_length(l);
            }
        });
        sum
    }

    /// The length of a line or ring.
    pub fn line_length(&self, list: &[Point]) -> f64 {
        list.windows(2).map(|w| self.distance(w[0], w[1])).sum()
    }

    pub fn is_counterclockwise(&self, ring: &[Point]) -> bool {
        self.signed_area(ring) > 0.0
    }

    /// Makes the outer rings counterclockwise and the inner ones clockwise.
    pub fn orient(&self, g: &mut Geometry) {
        g.change_rings(&mut |i, r| {
            if self.is_counterclockwise(r) != (i == 0) {
                r.reverse();
            }
        });
    }

    /// The largest distance of a point of `a` to the nearest point of `b`. Lists of lines are
    /// compared line by line.
    pub fn hausdorff(&self, a: &Geometry, b: &Geometry) -> f64 {
        use Geometry::*;
        let (a, b) = match (a, b) {
            (Points(_), Point(_)) | (Lines(_), Line(_)) => (b, a),
            _ => (a, b),
        };
        let list = |p: &Geometry| {
            let mut list = vec![];
            p.points(|p| list.push(p));
            list
        };
        if matches!(a, Points(_)) || matches!(b, Points(_)) {
            return self.farthest(&list(a), &list(b));
        }
        let mut far = 0f64;
        a.parts(|x| {
            let x = list(&x.to_geometry());
            b.parts(|y| far = far.max(self.farthest(&x, &list(&y.to_geometry()))));
        });
        far
    }

    fn farthest(&self, a: &[Point], b: &[Point]) -> f64 {
        let mut far = 0f64;
        for p in a {
            let mut best = f64::INFINITY;
            for q in b {
                best = best.min(self.distance(*p, *q));
                if best <= far {
                    break;
                }
            }
            far = far.max(best);
        }
        far
    }

    /// The discrete Fréchet distance of two lines.
    pub fn frechet(&self, a: &[Point], b: &[Point]) -> f64 {
        let mut row = vec![0f64; b.len()];
        for (i, p) in a.iter().enumerate() {
            let mut diagonal = 0.0;
            for (j, q) in b.iter().enumerate() {
                let up = row[j];
                let before = match (i, j) {
                    (0, 0) => 0.0,
                    (0, _) => row[j - 1],
                    (_, 0) => up,
                    _ => up.min(row[j - 1]).min(diagonal),
                };
                row[j] = before.max(self.distance(*p, *q));
                diagonal = up;
            }
        }
        row.last().copied().unwrap_or(0.0)
    }

    /// The points of a line at distances from its start, which rise.
    pub fn along(&self, line: &[Point], at: impl IntoIterator<Item = f64>) -> Vec<Point> {
        let (mut done, mut out) = (0.0, vec![]);
        let mut at = at.into_iter().peekable();
        for (i, w) in line.windows(2).enumerate() {
            let length = self.distance(w[0], w[1]);
            let last = i + 2 == line.len();
            while let Some(d) = at.next_if(|d| *d <= done + length || last) {
                let d = d - done;
                out.push(match () {
                    _ if d <= 0.0 || length == 0.0 => w[0],
                    _ if d >= length => w[1],
                    _ => self.between(w[0], w[1], d / length),
                });
            }
            done += length;
        }
        out
    }
}

/// The sum of points with weights, relative to the first point. This keeps the precision of small
/// shapes far away from the origin.
#[derive(Default)]
struct Centre {
    origin: Option<Point>,
    sum: Point,
    weight: f64,
}

impl Centre {
    fn relative(&self, p: Point) -> Point {
        let o = self.origin.unwrap_or_default();
        Point::new(p.x - o.x, p.y - o.y)
    }

    fn add(&mut self, x: f64, y: f64, weight: f64) {
        self.sum.x += x * weight;
        self.sum.y += y * weight;
        self.weight += weight;
    }

    fn line(&mut self, list: &[Point]) {
        for w in list.windows(2) {
            let (p, q) = (self.relative(w[0]), self.relative(w[1]));
            let weight = length(p.x - q.x, p.y - q.y);
            self.add((p.x + q.x) / 2.0, (p.y + q.y) / 2.0, weight);
        }
    }

    fn rings(&mut self, rings: &[Line]) {
        for (i, r) in rings.iter().enumerate() {
            let sign = if (ring_area(r) < 0.0) == (i == 0) { -1.0 } else { 1.0 };
            for w in r.windows(2) {
                let (p, q) = (self.relative(w[0]), self.relative(w[1]));
                let a = sign * (p.x * q.y - q.x * p.y);
                self.add((p.x + q.x) / 3.0, (p.y + q.y) / 3.0, a);
            }
        }
    }
}

/// The centre of the parts with the highest dimension on a plane.
pub fn centroid(g: &Geometry) -> Option<Point> {
    let d = g.dimension();
    let mut c = Centre::default();
    let mut all = |c: &mut Centre, f: fn(&mut Centre, Part)| {
        g.parts(|p| {
            if p.dimension() == d {
                f(c, p);
            }
        });
    };
    all(&mut c, |c, p| {
        c.origin.get_or_insert(p.first());
        match p {
            Part::Point(p) => {
                let p = c.relative(p);
                c.add(p.x, p.y, 1.0);
            }
            Part::Line(l) => c.line(l),
            Part::Polygon(r) => c.rings(r),
        }
    });
    let o = c.origin?;
    if c.weight == 0.0 {
        // Areas without one count as lines, and these as points.
        c = Centre {
            origin: c.origin,
            ..Centre::default()
        };
        all(&mut c, |c, p| {
            if let Part::Polygon(r) = p {
                c.line(&r[0]);
            }
        });
        if c.weight == 0.0 {
            return Some(o);
        }
    }
    Some(Point::new(
        o.x + c.sum.x / c.weight,
        o.y + c.sum.y / c.weight,
    ))
}

/// By x, then by y.
pub(crate) fn by_place(a: &Point, b: &Point) -> std::cmp::Ordering {
    a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
}

/// The convex hull on a plane, None for an empty geometry.
pub fn hull(g: &Geometry) -> Option<Geometry> {
    let mut list = vec![];
    // Zero has one sign only.
    g.points(|p| list.push(Point::new(p.x + 0.0, p.y + 0.0)));
    list.sort_unstable_by(by_place);
    list.dedup();
    let (first, last) = (*list.first()?, *list.last()?);
    if list.len() == 1 {
        return Some(Geometry::Point(first));
    }
    let mut hull: Line = vec![];
    let mut add = |hull: &mut Line, start: usize, p: Point| {
        while let [.., a, b] = hull[start..]
            && cross(a, b, p) <= 0.0
        {
            hull.pop();
        }
        hull.push(p);
    };
    list.iter().for_each(|p| add(&mut hull, 0, *p));
    let start = hull.len() - 1;
    for p in list.iter().rev().skip(1) {
        add(&mut hull, start, *p);
    }
    Some(match hull.len() {
        ..=3 => Geometry::Line(vec![first, last]),
        _ => Geometry::Polygon(vec![hull]),
    })
}

/// The square of the distance of `p` from the segment a-b.
pub(crate) fn square_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (px, py) = (p.x - a.x, p.y - a.y);
    let (c1, c2) = (px * dx + py * dy, dx * dx + dy * dy);
    let (x, y) = match () {
        _ if c1 >= c2 => (p.x - b.x, p.y - b.y),
        _ if c1 > 0.0 => {
            let t = c1 / c2;
            (p.x - (a.x + t * dx), p.y - (a.y + t * dy))
        }
        _ => (px, py),
    };
    x * x + y * y
}

/// Leaves out points that are not farther than `limit` from the simpler line, by the algorithm of
/// Douglas and Peucker. None if nothing is left. With `still`, rings keep their direction and first
/// point.
pub fn simplify(g: &Geometry, limit: f64, still: bool) -> Option<Geometry> {
    let rings = |rings: &Vec<Line>| {
        let mut out = Vec::with_capacity(rings.len());
        for (i, r) in rings.iter().enumerate() {
            let r = match still {
                true => simpler_line(r, limit),
                false => simpler_ring(r, limit, i == 0),
            };
            if r.len() >= 4 && ring_area(&r) != 0.0 {
                out.push(r);
            } else if i == 0 {
                return None;
            }
        }
        Some(out)
    };
    let line = |l: &Line| {
        let l = simpler_line(l, limit);
        (l.len() > 2 || l[0] != l[1]).then_some(l)
    };
    Some(match g {
        Geometry::Point(_) | Geometry::Points(_) => g.clone(),
        Geometry::Line(l) => Geometry::Line(line(l)?),
        Geometry::Polygon(r) => Geometry::Polygon(rings(r)?),
        Geometry::Lines(l) => Geometry::Lines(some(l.iter().filter_map(line))?),
        Geometry::Polygons(l) => Geometry::Polygons(some(l.iter().filter_map(rings))?),
        Geometry::Collection(l) => {
            Geometry::Collection(some(l.iter().filter_map(|g| simplify(g, limit, still)))?)
        }
    })
}

fn some<T>(list: impl Iterator<Item = T>) -> Option<Vec<T>> {
    Some(list.collect()).filter(|l: &Vec<T>| !l.is_empty())
}

fn simpler_line(list: &[Point], limit: f64) -> Line {
    let last = list.len() - 1;
    let mut keep = vec![false; list.len()];
    (keep[0], keep[last]) = (true, true);
    let mut open = vec![(0, last)];
    while let Some((from, to)) = open.pop() {
        let (mut far, mut at) = (limit * limit, None);
        for i in from + 1..to {
            let d = square_distance(list[i], list[from], list[to]);
            if d > far {
                (far, at) = (d, Some(i));
            }
        }
        if let Some(at) = at {
            keep[at] = true;
            open.extend([(from, at), (at, to)]);
        }
    }
    let kept = list.iter().zip(keep).filter(|(_, k)| *k);
    kept.map(|(p, _)| *p).collect()
}

/// Starts at the point that is the farthest away from the first one, as this is part of the result
/// in most cases, and tries others if nothing is left, as Boost.Geometry does.
fn simpler_ring(ring: &[Point], limit: f64, outer: bool) -> Line {
    let mut r = ring.to_vec();
    if (ring_area(&r) < 0.0) == outer {
        r.reverse();
    }
    let n = r.len() - 1;
    let direction = |r: &[Point]| ring_area(r).partial_cmp(&0.0);
    let want = direction(&r);
    let around = Space { earth: None }.line_length(&r);
    let (mut at, mut tried) = (0, vec![]);
    for i in 0..4 {
        // Other sides of the ring.
        let size = r.len();
        at = match i {
            1 | 3 => (at + size / 4) % size,
            2 => (at + size / 8) % size,
            _ => at,
        };
        let (mut far, from) = (-1.0, r[at]);
        for (i, p) in r.iter().enumerate() {
            let (dx, dy) = (p.x - from.x, p.y - from.y);
            if dx * dx + dy * dy > far {
                (far, at) = (dx * dx + dy * dy, i);
            }
        }
        if tried.contains(&at) {
            continue;
        }
        tried.push(at);
        let out = simpler_line(&turned(&r, at % n), limit);
        if direction(&out) == want {
            return out;
        }
        if around < 3.0 * limit {
            break;
        }
    }
    vec![]
}

/// A ring that begins at point `at`.
pub(crate) fn turned(r: &[Point], at: usize) -> Line {
    let n = r.len() - 1;
    let mut out = Vec::with_capacity(r.len());
    out.extend(&r[at..n]);
    out.extend(&r[..=at]);
    out
}

/// Gives rings the order that MariaDB has: the outer ones are clockwise, and begin at the lowest
/// point that is the farthest to the left.
pub fn clockwise(g: &mut Geometry) {
    g.change_rings(&mut |i, r| {
        if (ring_area(r) > 0.0) == (i == 0) {
            r.reverse();
        }
        let lower = |a: &Point, b: &Point| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x));
        let at = (0..r.len() - 1).min_by(|a, b| lower(&r[*a], &r[*b]));
        *r = turned(r, at.unwrap_or(0));
    });
}

/// The ends of lines and the rings of polygons.
pub fn boundary(g: &Geometry) -> Geometry {
    let (mut dots, mut lines) = (vec![], vec![]);
    g.parts(|p| match p {
        Part::Point(_) => {}
        Part::Line(l) => dots.extend([l[0], l[l.len() - 1]]),
        Part::Polygon(r) => lines.extend_from_slice(r),
    });
    dots.sort_by(by_place);
    let mut parts = vec![];
    if !dots.is_empty() {
        parts.push(Geometry::Points(dots));
    }
    match lines.len() {
        0 => {}
        1 => parts.push(Geometry::Line(lines.remove(0))),
        _ => parts.push(Geometry::Lines(lines)),
    }
    match parts.len() {
        1 => parts.remove(0),
        _ => Geometry::Collection(parts),
    }
}
