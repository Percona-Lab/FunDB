//! Geometries, and their binary form.
//!
//! The stored form is a reference system (4 bytes) and the OGC WKB, all little-endian. In geographic
//! systems x is the longitude and y the latitude, whatever the axis order of the system says.

use std::ops::ControlFlow;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// The bits of the coordinates, as a key. Zero has one sign only.
    pub(crate) fn key(self) -> (u64, u64) {
        ((self.x + 0.0).to_bits(), (self.y + 0.0).to_bits())
    }

    fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// The points of a line or of a ring, whose first point is also the last one.
pub type Line = Vec<Point>;

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Point(Point),
    Line(Line),
    /// The outer ring and the holes.
    Polygon(Vec<Line>),
    Points(Vec<Point>),
    Lines(Vec<Line>),
    Polygons(Vec<Vec<Line>>),
    Collection(Vec<Geometry>),
}

/// The types of geometries with their numbers in WKB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Kind {
    Point = 1,
    Line,
    Polygon,
    Points,
    Lines,
    Polygons,
    Collection,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Point,
        Kind::Line,
        Kind::Polygon,
        Kind::Points,
        Kind::Lines,
        Kind::Polygons,
        Kind::Collection,
    ];

    fn of(n: u32) -> Option<Kind> {
        Kind::ALL.get((n as usize).wrapping_sub(1)).copied()
    }
}

/// A point, line or polygon that a geometry is made of.
#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    Point(Point),
    Line(&'a [Point]),
    Polygon(&'a [Line]),
}

/// How deep collections can be in collections.
pub(crate) const DEPTH: usize = 200;
/// The length of a stored point.
const POINT: usize = 25;

/// The reference system of a stored geometry.
pub fn srid(v: &[u8]) -> u32 {
    v.first_chunk().map_or(0, |b| u32::from_le_bytes(*b))
}

/// The type of a stored geometry, if it is one.
pub fn kind_of(v: &[u8]) -> Option<Kind> {
    let n = v.get(5..9)?.try_into().ok()?;
    Kind::of(u32::from_le_bytes(n)).filter(|_| v[4] == 1)
}

/// The coordinates of a stored point.
pub fn point_of(v: &[u8]) -> Option<Point> {
    if v.len() != POINT || kind_of(v) != Some(Kind::Point) {
        return None;
    }
    let (x, y) = v[9..].split_at(8);
    let float = |b: &[u8]| b.try_into().map(f64::from_le_bytes).ok();
    Some(Point::new(float(x)?, float(y)?)).filter(|p| p.is_finite())
}

/// The stored form of a point.
pub fn stored_point(srid: u32, p: Point) -> [u8; POINT] {
    let mut b = [0; POINT];
    b[..4].copy_from_slice(&srid.to_le_bytes());
    (b[4], b[5]) = (1, Kind::Point as u8);
    b[9..17].copy_from_slice(&p.x.to_le_bytes());
    b[17..].copy_from_slice(&p.y.to_le_bytes());
    b
}

/// Reads WKB.
pub(crate) struct Reader<'a> {
    pub s: &'a [u8],
    big: bool,
    /// Only the little-endian order is allowed, as in what is stored.
    little: bool,
}

impl<'a> Reader<'a> {
    pub fn stored(v: &'a [u8]) -> Option<Reader<'a>> {
        Some(Reader {
            s: v.get(4..)?,
            big: false,
            little: true,
        })
    }

    fn uint(&mut self) -> Option<u32> {
        let (b, rest) = self.s.split_first_chunk()?;
        self.s = rest;
        Some(match self.big {
            true => u32::from_be_bytes(*b),
            false => u32::from_le_bytes(*b),
        })
    }

    fn float(&mut self) -> Option<f64> {
        let (b, rest) = self.s.split_first_chunk()?;
        self.s = rest;
        Some(match self.big {
            true => f64::from_be_bytes(*b),
            false => f64::from_le_bytes(*b),
        })
    }

    pub fn point(&mut self) -> Option<Point> {
        let p = Point::new(self.float()?, self.float()?);
        p.is_finite().then_some(p)
    }

    /// A number of things of which each needs at least `size` bytes.
    pub fn count(&mut self, size: usize) -> Option<usize> {
        let n = self.uint()? as usize;
        (n.saturating_mul(size) <= self.s.len()).then_some(n)
    }

    fn points(&mut self) -> Option<Line> {
        let n = self.count(16)?;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            list.push(self.point()?);
        }
        Some(list)
    }

    fn line(&mut self) -> Option<Line> {
        self.points().filter(|l| l.len() >= 2)
    }

    fn rings(&mut self) -> Option<Vec<Line>> {
        let n = self.count(4).filter(|&n| n > 0)?;
        (0..n)
            .map(|_| self.points().filter(|r| is_ring(r)))
            .collect()
    }

    pub fn header(&mut self) -> Option<Kind> {
        let (&order, rest) = self.s.split_first()?;
        if order > 1 || self.little && order == 0 {
            return None;
        }
        (self.s, self.big) = (rest, order == 0);
        Kind::of(self.uint()?)
    }

    /// The members of a geometry, which all are of type `kind`.
    fn members<T>(
        &mut self,
        kind: Kind,
        read: impl Fn(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let n = self.count(9).filter(|&n| n > 0)?;
        let big = self.big;
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            if self.header()? != kind {
                return None;
            }
            list.push(read(self)?);
            self.big = big;
        }
        Some(list)
    }

    fn geometry(&mut self, depth: usize) -> Option<Geometry> {
        Some(match self.header()? {
            Kind::Point => Geometry::Point(self.point()?),
            Kind::Line => Geometry::Line(self.line()?),
            Kind::Polygon => Geometry::Polygon(self.rings()?),
            Kind::Points => Geometry::Points(self.members(Kind::Point, Self::point)?),
            Kind::Lines => Geometry::Lines(self.members(Kind::Line, Self::line)?),
            Kind::Polygons => Geometry::Polygons(self.members(Kind::Polygon, Self::rings)?),
            Kind::Collection => {
                let n = self.count(9).filter(|_| depth < DEPTH)?;
                let big = self.big;
                let mut list = Vec::with_capacity(n);
                for _ in 0..n {
                    list.push(self.geometry(depth + 1)?);
                    self.big = big;
                }
                Geometry::Collection(list)
            }
        })
    }

    fn whole(mut self) -> Option<Geometry> {
        self.geometry(0).filter(|_| self.s.is_empty())
    }
}

pub(crate) fn is_ring(list: &[Point]) -> bool {
    list.len() >= 4 && list.first() == list.last()
}

fn put_points(b: &mut Vec<u8>, list: &[Point]) {
    b.extend((list.len() as u32).to_le_bytes());
    list.iter().for_each(|p| put_point(b, *p));
}

pub(crate) fn put_point(b: &mut Vec<u8>, p: Point) {
    b.extend(p.x.to_le_bytes());
    b.extend(p.y.to_le_bytes());
}

fn put_header(b: &mut Vec<u8>, kind: Kind) {
    b.extend([1, kind as u8, 0, 0, 0]);
}

fn put_rings(b: &mut Vec<u8>, rings: &[Line]) {
    b.extend((rings.len() as u32).to_le_bytes());
    rings.iter().for_each(|r| put_points(b, r));
}

impl Geometry {
    /// Reads the stored form.
    pub fn read(v: &[u8]) -> Option<Geometry> {
        Reader::stored(v)?.whole()
    }

    /// Reads the OGC binary form, in both byte orders.
    pub fn from_wkb(s: &[u8]) -> Option<Geometry> {
        let (big, little) = (false, false);
        Reader { s, big, little }.whole()
    }

    /// The stored form.
    pub fn stored(&self, srid: u32) -> Vec<u8> {
        let mut b = Vec::with_capacity(4 + self.size());
        b.extend(srid.to_le_bytes());
        self.put_wkb(&mut b);
        b
    }

    /// How many bytes the WKB takes.
    pub fn size(&self) -> usize {
        let line = |l: &Line| 9 + 16 * l.len();
        let rings = |r: &Vec<Line>| 9 + r.iter().map(|l| line(l) - 5).sum::<usize>();
        match self {
            Geometry::Point(_) => 21,
            Geometry::Line(l) => line(l),
            Geometry::Polygon(r) => rings(r),
            Geometry::Points(l) => 9 + 21 * l.len(),
            Geometry::Lines(l) => 9 + l.iter().map(line).sum::<usize>(),
            Geometry::Polygons(l) => 9 + l.iter().map(rings).sum::<usize>(),
            Geometry::Collection(l) => 9 + l.iter().map(Geometry::size).sum::<usize>(),
        }
    }

    /// Appends the OGC binary form in little-endian order.
    pub fn put_wkb(&self, b: &mut Vec<u8>) {
        put_header(b, self.kind());
        if let Some(n) = self.len() {
            b.extend((n as u32).to_le_bytes());
        }
        match self {
            Geometry::Point(p) => put_point(b, *p),
            Geometry::Line(l) => put_points(b, l),
            Geometry::Polygon(r) => put_rings(b, r),
            Geometry::Points(l) => {
                for p in l {
                    put_header(b, Kind::Point);
                    put_point(b, *p);
                }
            }
            Geometry::Lines(l) => {
                for l in l {
                    put_header(b, Kind::Line);
                    put_points(b, l);
                }
            }
            Geometry::Polygons(l) => {
                for r in l {
                    put_header(b, Kind::Polygon);
                    put_rings(b, r);
                }
            }
            Geometry::Collection(l) => l.iter().for_each(|g| g.put_wkb(b)),
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Geometry::Point(_) => Kind::Point,
            Geometry::Line(_) => Kind::Line,
            Geometry::Polygon(_) => Kind::Polygon,
            Geometry::Points(_) => Kind::Points,
            Geometry::Lines(_) => Kind::Lines,
            Geometry::Polygons(_) => Kind::Polygons,
            Geometry::Collection(_) => Kind::Collection,
        }
    }

    /// The number of members of a multi geometry or a collection.
    #[allow(clippy::len_without_is_empty)] // `is_empty` is about points
    pub fn len(&self) -> Option<usize> {
        match self {
            Geometry::Points(l) => Some(l.len()),
            Geometry::Lines(l) => Some(l.len()),
            Geometry::Polygons(l) => Some(l.len()),
            Geometry::Collection(l) => Some(l.len()),
            _ => None,
        }
    }

    /// Member `i` of a multi geometry or a collection.
    pub fn member(&self, i: usize) -> Option<Geometry> {
        Some(match self {
            Geometry::Points(l) => Geometry::Point(*l.get(i)?),
            Geometry::Lines(l) => Geometry::Line(l.get(i)?.clone()),
            Geometry::Polygons(l) => Geometry::Polygon(l.get(i)?.clone()),
            Geometry::Collection(l) => l.get(i)?.clone(),
            _ => return None,
        })
    }

    /// Calls `f` for the points, lines and polygons until it breaks.
    pub fn try_parts<B>(
        &self,
        f: &mut dyn FnMut(Part<'_>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match self {
            Geometry::Point(p) => f(Part::Point(*p)),
            Geometry::Line(l) => f(Part::Line(l)),
            Geometry::Polygon(r) => f(Part::Polygon(r)),
            Geometry::Points(l) => l.iter().try_for_each(|p| f(Part::Point(*p))),
            Geometry::Lines(l) => l.iter().try_for_each(|l| f(Part::Line(l))),
            Geometry::Polygons(l) => l.iter().try_for_each(|r| f(Part::Polygon(r))),
            Geometry::Collection(l) => l.iter().try_for_each(|g| g.try_parts(f)),
        }
    }

    /// Calls `f` for the points, lines and polygons that this is made of.
    pub fn parts(&self, mut f: impl FnMut(Part<'_>)) {
        let _ = self.try_parts::<()>(&mut |p| {
            f(p);
            ControlFlow::Continue(())
        });
    }

    /// Calls `f` for all points.
    pub fn points(&self, mut f: impl FnMut(Point)) {
        self.parts(|p| match p {
            Part::Point(p) => f(p),
            Part::Line(l) => l.iter().for_each(|p| f(*p)),
            Part::Polygon(r) => r.iter().flatten().for_each(|p| f(*p)),
        });
    }

    /// Calls `f` for all points, to change them.
    pub fn change(&mut self, f: &mut dyn FnMut(&mut Point)) {
        match self {
            Geometry::Point(p) => f(p),
            Geometry::Line(l) | Geometry::Points(l) => l.iter_mut().for_each(f),
            Geometry::Polygon(l) | Geometry::Lines(l) => l.iter_mut().flatten().for_each(f),
            Geometry::Polygons(l) => l.iter_mut().flatten().flatten().for_each(f),
            Geometry::Collection(l) => l.iter_mut().for_each(|g| g.change(f)),
        }
    }

    /// Calls `f` for the rings of polygons, to change them. The outer ones are number 0.
    pub fn change_rings(&mut self, f: &mut dyn FnMut(usize, &mut Line)) {
        let mut all = |l: &mut Vec<Line>| l.iter_mut().enumerate().for_each(|(i, r)| f(i, r));
        match self {
            Geometry::Polygon(r) => all(r),
            Geometry::Polygons(l) => l.iter_mut().for_each(all),
            Geometry::Collection(l) => l.iter_mut().for_each(|g| g.change_rings(f)),
            _ => {}
        }
    }

    /// Exchanges x and y.
    pub fn swap(&mut self) {
        self.change(&mut |p| (p.x, p.y) = (p.y, p.x));
    }

    /// Turns the order of the points of all lines and rings around.
    pub fn reverse(&mut self) {
        match self {
            Geometry::Point(_) | Geometry::Points(_) => {}
            Geometry::Line(l) => l.reverse(),
            Geometry::Polygon(l) | Geometry::Lines(l) => l.iter_mut().for_each(|l| l.reverse()),
            Geometry::Polygons(l) => l.iter_mut().flatten().for_each(|l| l.reverse()),
            Geometry::Collection(l) => l.iter_mut().for_each(Geometry::reverse),
        }
    }

    /// Whether there is no point.
    pub fn is_empty(&self) -> bool {
        self.try_parts(&mut |_| ControlFlow::Break(())).is_continue()
    }

    pub fn number_of_points(&self) -> usize {
        let mut n = 0;
        self.parts(|p| {
            n += match p {
                Part::Point(_) => 1,
                Part::Line(l) => l.len(),
                Part::Polygon(r) => r.iter().map(Vec::len).sum(),
            }
        });
        n
    }

    /// 0 for points, 1 for lines and 2 for areas, the largest in a collection, and -1 if there is
    /// nothing.
    pub fn dimension(&self) -> i32 {
        let mut d = -1;
        self.parts(|p| d = d.max(p.dimension()));
        d
    }

    /// Whether there are only points, or nothing.
    pub fn is_points(&self) -> bool {
        self.dimension() <= 0
    }

    /// One geometry as it is, several of a type as the multi geometry, others as a collection.
    pub fn joined(mut list: Vec<Geometry>) -> Geometry {
        let first = list.first().map(Geometry::kind);
        let same = list.iter().all(|g| Some(g.kind()) == first);
        match first {
            Some(_) if list.len() == 1 => list.remove(0),
            Some(k) if same && k <= Kind::Polygon => Geometry::multi(list),
            _ => Geometry::Collection(list),
        }
    }

    /// The multi geometry of points, lines or polygons, which all are of the same type.
    pub fn multi(list: Vec<Geometry>) -> Geometry {
        let (mut points, mut lines, mut polygons) = (vec![], vec![], vec![]);
        for g in list {
            match g {
                Geometry::Point(p) => points.push(p),
                Geometry::Line(l) => lines.push(l),
                Geometry::Polygon(r) => polygons.push(r),
                _ => {}
            }
        }
        match () {
            _ if !polygons.is_empty() => Geometry::Polygons(polygons),
            _ if !lines.is_empty() => Geometry::Lines(lines),
            _ => Geometry::Points(points),
        }
    }
}

impl Part<'_> {
    pub fn dimension(&self) -> i32 {
        match self {
            Part::Point(_) => 0,
            Part::Line(_) => 1,
            Part::Polygon(_) => 2,
        }
    }

    pub fn to_geometry(self) -> Geometry {
        match self {
            Part::Point(p) => Geometry::Point(p),
            Part::Line(l) => Geometry::Line(l.to_vec()),
            Part::Polygon(r) => Geometry::Polygon(r.to_vec()),
        }
    }

    /// One of its points.
    pub fn first(&self) -> Point {
        match self {
            Part::Point(p) => *p,
            Part::Line(l) => l[0],
            Part::Polygon(r) => r[0][0],
        }
    }
}
