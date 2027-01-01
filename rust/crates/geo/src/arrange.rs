//! Draws lines and the borders of areas of two sides on one plane, cuts them where they meet, and
//! finds out what is left and right of each piece.
//!
//! Areas are counted: a border says how many areas more are on its left than on its right. So parts
//! of collections may overlap, and a place is in the area of a side if its count is above 0.

use crate::Error;
use crate::geometry::{Line, Point};
use crate::measure::by_place;
use crate::strips::Strips;
use std::cmp::Ordering;

/// Asked from time to time whether so many bytes may be used. `false` ends the calculation.
pub type Budget<'a> = &'a dyn Fn(usize) -> bool;

/// How many borders and lines of each side a piece is.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Load {
    /// Areas on the left minus those on the right, as seen from `a` to `b`.
    pub turn: [i32; 2],
    pub lines: [u32; 2],
}

/// A part of a line between two points, of which `a` comes first by x, then by y.
#[derive(Clone, Copy)]
struct Segment {
    a: Point,
    b: Point,
    load: Load,
    /// It has an end that was computed, so it may meet others again.
    new: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Piece {
    pub a: u32,
    pub b: u32,
    pub load: Load,
    /// The number of areas of each side on the right.
    right: [i32; 2],
}

impl Piece {
    pub fn right(&self, side: usize) -> bool {
        self.right[side] > 0
    }

    pub fn left(&self, side: usize) -> bool {
        self.right[side] + self.load.turn[side] > 0
    }

    pub fn counts(&self) -> [[i32; 2]; 2] {
        let left = [0, 1].map(|s| self.right[s] + self.load.turn[s]);
        [left, self.right]
    }

    pub fn is_border(&self, side: usize) -> bool {
        self.left(side) != self.right(side)
    }
}

/// Lines and areas before they are arranged.
#[derive(Default)]
pub(crate) struct Drawing {
    segments: Vec<Segment>,
}

/// The pieces between places where something meets.
pub(crate) struct Arrangement {
    /// In their order.
    pub points: Vec<Point>,
    pub pieces: Vec<Piece>,
    /// Where the pieces of each point are in `around`, and the end.
    starts: Vec<u32>,
    /// Pieces counterclockwise around their point, from straight down on. An even number is twice
    /// that of a piece which begins there, an odd one is for a piece that ends there.
    around: Vec<u32>,
    strips: Strips,
}

fn orientation(a: Point, b: Point, c: Point) -> f64 {
    let at = |p: Point| robust::Coord { x: p.x, y: p.y };
    robust::orient2d(at(a), at(b), at(c))
}

impl Drawing {
    fn add(&mut self, w: &[Point], turn: i32, line: u32, side: usize) {
        // Zero has one sign only.
        let [p, q] = [w[0], w[1]].map(|p| Point::new(p.x + 0.0, p.y + 0.0));
        let (a, b, turn) = match by_place(&p, &q) {
            Ordering::Equal => return,
            Ordering::Less => (p, q, turn),
            Ordering::Greater => (q, p, -turn),
        };
        let mut load = Load::default();
        (load.turn[side], load.lines[side]) = (turn, line);
        let new = true;
        self.segments.push(Segment { a, b, load, new });
    }

    pub fn line(&mut self, list: &[Point], side: usize) {
        list.windows(2).for_each(|w| self.add(w, 0, 1, side));
    }

    /// A ring whose area is on its left.
    pub fn ring(&mut self, list: &[Point], side: usize) {
        list.windows(2).for_each(|w| self.add(w, 1, 0, side));
    }

    /// A polygon whose rings go in any direction.
    pub fn polygon(&mut self, rings: &[Line], side: usize) {
        for (i, r) in rings.iter().enumerate() {
            let turn = if (crate::space::ring_area(r) > 0.0) == (i == 0) {
                1
            } else {
                -1
            };
            r.windows(2).for_each(|w| self.add(w, turn, 0, side));
        }
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    /// Rounding can make pieces cross each other again. Then everything is moved to a grid, which
    /// is a little wider each time.
    pub fn arrange(self, budget: Budget) -> Result<Arrangement, Error> {
        let most = |p: &Point| p.x.abs().max(p.y.abs());
        let size = self.segments.iter().map(|s| most(&s.a).max(most(&s.b)));
        let size = size.fold(0.0, f64::max);
        let mut grid = 0.0;
        for i in 0..7 {
            let mut list = self.segments.clone();
            if i > 0 {
                let digits = (size.max(f64::MIN_POSITIVE) * 1e-13 * 10f64.powi(i)).log2().ceil();
                grid = digits.exp2();
                list = on_grid(list, grid);
            }
            if !cut(&mut list, grid, budget)? {
                continue;
            }
            if let Some(a) = Arrangement::new(list) {
                return Ok(a);
            }
        }
        Err(Error::Data)
    }
}

fn to_grid(p: Point, grid: f64) -> Point {
    match grid > 0.0 {
        true => Point::new((p.x / grid).round() * grid + 0.0, (p.y / grid).round() * grid + 0.0),
        false => p,
    }
}

fn on_grid(list: Vec<Segment>, grid: f64) -> Vec<Segment> {
    let mut out = Vec::with_capacity(list.len());
    for s in list {
        put(&mut out, to_grid(s.a, grid), to_grid(s.b, grid), s.load, true);
    }
    out
}

/// Adds a piece of a segment, which may have another direction than the whole.
fn put(out: &mut Vec<Segment>, a: Point, b: Point, mut load: Load, new: bool) {
    match by_place(&a, &b) {
        Ordering::Equal => {}
        Ordering::Less => out.push(Segment { a, b, load, new }),
        Ordering::Greater => {
            load.turn = load.turn.map(|t| -t);
            out.push(Segment { a: b, b: a, load, new });
        }
    }
}

/// How often pieces are cut again because of rounding.
const ROUNDS: usize = 24;

/// Cuts all segments where they meet, and puts those together that are the same. `false` if that
/// has no end.
fn cut(list: &mut Vec<Segment>, grid: f64, budget: Budget) -> Result<bool, Error> {
    for _ in 0..ROUNDS {
        merge(list);
        let mut hits = meetings(list, grid, budget)?;
        if hits.is_empty() {
            return Ok(true);
        }
        hits.sort_unstable_by(|x, y| x.0.cmp(&y.0).then(by_place(&x.1, &y.1)));
        hits.dedup();
        let mut out = Vec::with_capacity(list.len() + hits.len());
        let mut hits = hits.into_iter().peekable();
        for (i, s) in list.iter().enumerate() {
            let (mut from, mut new) = (s.a, false);
            // Points of a segment from left to right, or up, are in its direction.
            while let Some((_, p)) = hits.next_if(|h| h.0 == i as u32) {
                put(&mut out, from, p, s.load, true);
                (from, new) = (p, true);
            }
            put(&mut out, from, s.b, s.load, new);
        }
        *list = out;
    }
    Ok(false)
}

/// Sorts the segments and adds those with the same ends together.
fn merge(list: &mut Vec<Segment>) {
    list.sort_unstable_by(|s, t| by_place(&s.a, &t.a).then(by_place(&s.b, &t.b)));
    list.dedup_by(|s, t| {
        let same = s.a == t.a && s.b == t.b;
        if same {
            for i in 0..2 {
                t.load.turn[i] += s.load.turn[i];
                t.load.lines[i] += s.load.lines[i];
            }
            t.new |= s.new;
        }
        same
    });
}

/// The points where segments are to be cut. They are sorted by the x of their left ends.
fn meetings(list: &[Segment], grid: f64, budget: Budget) -> Result<Vec<(u32, Point)>, Error> {
    let mut hits: Vec<(u32, Point)> = vec![];
    // Those that reach to the present x, with the largest x and the range of y.
    let mut open: Vec<(f64, f64, f64, u32)> = vec![];
    let (mut steps, mut asked) = (0usize, 0);
    for (i, s) in list.iter().enumerate() {
        let (low, high) = (s.a.y.min(s.b.y), s.a.y.max(s.b.y));
        steps += open.len();
        if steps > 1 << 22 || hits.len() > 2 * asked + 10_000 {
            let bytes = list.len() * 300 + hits.len() * 400;
            if !budget(bytes) {
                return Err(Error::Refused);
            }
            (steps, asked) = (0, hits.len().max(asked));
        }
        open.retain(|&(reach, lo, hi, k)| {
            if reach < s.a.x {
                return false;
            }
            if lo <= high && hi >= low {
                let t = &list[k as usize];
                if s.new || t.new {
                    meeting((k, t), (i as u32, s), grid, &mut hits);
                }
            }
            true
        });
        open.push((s.b.x, low, high, i as u32));
    }
    Ok(hits)
}

/// Where two segments meet, if that is not at an end of both.
fn meeting(s: (u32, &Segment), t: (u32, &Segment), grid: f64, hits: &mut Vec<(u32, Point)>) {
    let ((i, s), (k, t)) = (s, t);
    let (a, b) = (orientation(s.a, s.b, t.a), orientation(s.a, s.b, t.b));
    if a > 0.0 && b > 0.0 || a < 0.0 && b < 0.0 {
        return;
    }
    let (c, d) = (orientation(t.a, t.b, s.a), orientation(t.a, t.b, s.b));
    if c > 0.0 && d > 0.0 || c < 0.0 && d < 0.0 {
        return;
    }
    let inner = |s: &Segment, p: Point| {
        let on = |v: f64, a: f64, b: f64| a.min(b) <= v && v <= a.max(b);
        p != s.a && p != s.b && on(p.x, s.a.x, s.b.x) && on(p.y, s.a.y, s.b.y)
    };
    if a == 0.0 || b == 0.0 || c == 0.0 || d == 0.0 {
        for (side, p, n, other) in [
            (a, t.a, i, s),
            (b, t.b, i, s),
            (c, s.a, k, t),
            (d, s.b, k, t),
        ] {
            if side == 0.0 && inner(other, p) {
                hits.push((n, p));
            }
        }
        return;
    }
    // The point is computed from the end that is nearer.
    let (at, from, to) = match a.abs() <= b.abs() {
        true => (a / (a - b), t.a, t.b),
        false => (b / (b - a), t.b, t.a),
    };
    let mut p = Point::new(
        from.x + (to.x - from.x) * at,
        from.y + (to.y - from.y) * at,
    );
    // It is within both.
    let low = |f: fn(Point) -> f64| f(s.a).min(f(s.b)).max(f(t.a).min(f(t.b)));
    let high = |f: fn(Point) -> f64| f(s.a).max(f(s.b)).min(f(t.a).max(f(t.b)));
    p.x = p.x.max(low(|p| p.x)).min(high(|p| p.x)) + 0.0;
    p.y = p.y.max(low(|p| p.y)).min(high(|p| p.y)) + 0.0;
    p = to_grid(p, grid);
    for (n, s) in [(i, s), (k, t)] {
        if p != s.a && p != s.b {
            hits.push((n, p));
        }
    }
}

impl Arrangement {
    /// None if pieces still cross each other.
    fn new(mut list: Vec<Segment>) -> Option<Arrangement> {
        list.retain(|s| s.load != Load::default());
        let mut points: Vec<Point> = list.iter().flat_map(|s| [s.a, s.b]).collect();
        points.sort_unstable_by(by_place);
        points.dedup();
        let number = |p: &Point| points.binary_search_by(|q| by_place(q, p)).unwrap_or(0) as u32;
        let pieces: Vec<Piece> = list
            .iter()
            .map(|s| Piece {
                a: number(&s.a),
                b: number(&s.b),
                load: s.load,
                right: [0; 2],
            })
            .collect();
        let mut starts = vec![0u32; points.len() + 2];
        for p in &pieces {
            starts[p.a as usize + 2] += 1;
            starts[p.b as usize + 2] += 1;
        }
        for i in 2..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut around = vec![0u32; 2 * pieces.len()];
        for (i, p) in pieces.iter().enumerate() {
            for (end, half) in [(p.a, 2 * i), (p.b, 2 * i + 1)] {
                let at = &mut starts[end as usize + 1];
                around[*at as usize] = half as u32;
                *at += 1;
            }
        }
        starts.pop();
        let mut out = Arrangement {
            strips: Strips::default(),
            points,
            pieces,
            starts,
            around,
        };
        for n in 0..out.points.len() {
            let (from, to) = (out.starts[n] as usize, out.starts[n + 1] as usize);
            let mut list = std::mem::take(&mut out.around);
            let center = out.points[n];
            list[from..to].sort_unstable_by(|x, y| {
                let side = orientation(center, out.end(*x), out.end(*y));
                (x & 1).cmp(&(y & 1)).then(0f64.total_cmp(&(side + 0.0)))
            });
            out.around = list;
        }
        out.count().then_some(out)
    }

    /// The point at the other end of a piece of `around`.
    pub fn far(&self, half: u32) -> u32 {
        let p = &self.pieces[half as usize / 2];
        if half & 1 == 0 { p.b } else { p.a }
    }

    fn end(&self, half: u32) -> Point {
        self.points[self.far(half) as usize]
    }

    pub fn around(&self, point: u32) -> &[u32] {
        let n = point as usize;
        &self.around[self.starts[n] as usize..self.starts[n + 1] as usize]
    }

    /// The counts on the left and on the right of a piece that leaves a point.
    fn sides(&self, half: u32) -> ([i32; 2], [i32; 2]) {
        let [left, right] = self.pieces[half as usize / 2].counts();
        if half & 1 == 0 { (left, right) } else { (right, left) }
    }

    /// Finds the areas beside all pieces. `false` if they contradict each other.
    fn count(&mut self) -> bool {
        let mut done = vec![false; self.pieces.len()];
        let mut seen = vec![false; self.points.len()];
        let mut open = vec![];
        for n in 0..self.points.len() {
            if seen[n] {
                continue;
            }
            // The first point of what hangs together. Below it is something else, or nothing.
            let mut start = Some(match n {
                0 => [0; 2],
                _ => self.below(self.points[n]),
            });
            seen[n] = true;
            open.push(n as u32);
            while let Some(n) = open.pop() {
                let list = self.starts[n as usize] as usize..self.starts[n as usize + 1] as usize;
                // Begin behind a piece that is known.
                let known = |i: &usize| done[self.around[*i] as usize / 2];
                let first = match start {
                    Some(_) => list.start,
                    None => match list.clone().find(known) {
                        Some(i) => i,
                        None => return false,
                    },
                };
                let mut now = match start.take() {
                    Some(c) => c,
                    None => self.sides(self.around[first]).1,
                };
                for i in (first..list.end).chain(list.start..first) {
                    let half = self.around[i];
                    let (p, known) = (half as usize / 2, done[half as usize / 2]);
                    if !known {
                        let piece = &mut self.pieces[p];
                        let turn = piece.load.turn;
                        piece.right = match half & 1 {
                            0 => now,
                            _ => [now[0] - turn[0], now[1] - turn[1]],
                        };
                        done[p] = true;
                        let far = self.far(half);
                        if !std::mem::replace(&mut seen[far as usize], true) {
                            open.push(far);
                        }
                    }
                    let (left, right) = self.sides(half);
                    if right != now {
                        return false;
                    }
                    now = left;
                }
                if now != self.sides(self.around[first]).1 {
                    return false;
                }
            }
        }
        true
    }

    /// The areas that a place is in which is just below `p` and at no end of a piece.
    fn below(&mut self, p: Point) -> [i32; 2] {
        self.index();
        self.areas_at(p).0
    }

    /// Prepares `areas_at`.
    pub fn index(&mut self) {
        if self.strips.is_empty() && !self.pieces.is_empty() {
            let x = |n: u32| self.points[n as usize].x;
            let (lo, hi) = (self.points[0].x, self.points[self.points.len() - 1].x);
            let range = |i: usize| (x(self.pieces[i].a), x(self.pieces[i].b));
            self.strips = Strips::new(self.pieces.len(), lo, hi, range);
        }
    }

    /// The areas at a place, and the piece just below it.
    pub fn areas_at(&self, p: Point) -> ([i32; 2], Option<usize>) {
        let (mut sum, mut next) = ([0; 2], None::<usize>);
        let ends = |i: usize| {
            let p = &self.pieces[i];
            (self.points[p.a as usize], self.points[p.b as usize])
        };
        for i in self.strips.at(p.x) {
            let (a, b) = ends(i);
            if a.x <= p.x && p.x < b.x && orientation(a, b, p) > 0.0 {
                let turn = self.pieces[i].load.turn;
                sum = [sum[0] + turn[0], sum[1] + turn[1]];
                // Pieces do not cross, so the one that has an end of the other below it is higher.
                let higher = next.is_none_or(|k| {
                    let (c, d) = ends(k);
                    match a.x >= c.x {
                        true if a != c => orientation(c, d, a) > 0.0,
                        true => orientation(c, d, b) > 0.0,
                        false => orientation(a, b, c) < 0.0,
                    }
                });
                if higher {
                    next = Some(i);
                }
            }
        }
        (sum, next)
    }

    /// The number of a point that is one of the arrangement.
    pub fn find(&self, p: Point) -> Option<u32> {
        let p = Point::new(p.x + 0.0, p.y + 0.0);
        let at = self.points.binary_search_by(|q| by_place(q, &p));
        at.ok().map(|n| n as u32)
    }
}
