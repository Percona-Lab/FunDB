//! The OGC text form.

use crate::geometry::{DEPTH, Geometry, Line, Point, is_ring};
use std::io::Write;

struct Reader<'a> {
    s: &'a [u8],
}

const SPACE: &[u8] = b" \t\n\x0b\x0c\r";

impl Reader<'_> {
    fn space(&mut self) {
        while let Some((c, rest)) = self.s.split_first()
            && SPACE.contains(c)
        {
            self.s = rest;
        }
    }

    fn word(&mut self) -> String {
        self.space();
        let n = self.s.iter().take_while(|c| c.is_ascii_alphabetic());
        let (word, rest) = self.s.split_at(n.count());
        self.s = rest;
        String::from_utf8_lossy(word).to_ascii_uppercase()
    }

    fn accept(&mut self, c: u8) -> bool {
        self.space();
        let found = self.s.first() == Some(&c);
        self.s = &self.s[found as usize..];
        found
    }

    fn expect(&mut self, c: u8) -> Option<()> {
        self.accept(c).then_some(())
    }

    fn number(&mut self) -> Option<f64> {
        self.space();
        let part = |c: &&u8| c.is_ascii_digit() || b"+-.eE".contains(c);
        let (digits, rest) = self.s.split_at(self.s.iter().take_while(part).count());
        self.s = rest;
        let x: f64 = std::str::from_utf8(digits).ok()?.parse().ok()?;
        x.is_finite().then_some(x)
    }

    fn point(&mut self) -> Option<Point> {
        let x = self.number()?;
        self.s.first().filter(|c| SPACE.contains(c))?;
        Some(Point::new(x, self.number()?))
    }

    /// What `f` reads for each member of a list in brackets.
    fn list<T>(&mut self, mut f: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        self.expect(b'(')?;
        let mut list = vec![];
        loop {
            list.push(f(self)?);
            if !self.accept(b',') {
                break;
            }
        }
        self.expect(b')')?;
        Some(list)
    }

    fn line(&mut self) -> Option<Line> {
        self.list(Self::point).filter(|l| l.len() >= 2)
    }

    fn rings(&mut self) -> Option<Vec<Line>> {
        self.list(|r| r.list(Self::point).filter(|l| is_ring(l)))
    }

    /// The members of a MULTIPOINT are all in brackets of their own or none is.
    fn points(&mut self) -> Option<Vec<Point>> {
        let mut ahead = Reader { s: self.s };
        ahead.expect(b'(')?;
        let inner = ahead.accept(b'(');
        self.list(|r| {
            if inner {
                r.expect(b'(')?;
            }
            let p = r.point()?;
            if inner {
                r.expect(b')')?;
            }
            Some(p)
        })
    }

    fn collection(&mut self, depth: usize) -> Option<Vec<Geometry>> {
        let mut ahead = Reader { s: self.s };
        let empty = ahead.word() == "EMPTY" || ahead.accept(b'(') && ahead.accept(b')');
        if empty {
            self.s = ahead.s;
            return Some(vec![]);
        }
        self.list(|r| r.geometry(depth + 1))
    }

    fn geometry(&mut self, depth: usize) -> Option<Geometry> {
        if depth > DEPTH {
            return None;
        }
        Some(match self.word().as_str() {
            "POINT" => {
                self.expect(b'(')?;
                let p = self.point()?;
                self.expect(b')')?;
                Geometry::Point(p)
            }
            "LINESTRING" => Geometry::Line(self.line()?),
            "POLYGON" => Geometry::Polygon(self.rings()?),
            "MULTIPOINT" => Geometry::Points(self.points()?),
            "MULTILINESTRING" => Geometry::Lines(self.list(Self::line)?),
            "MULTIPOLYGON" => Geometry::Polygons(self.list(Self::rings)?),
            "GEOMETRYCOLLECTION" => Geometry::Collection(self.collection(depth)?),
            _ => return None,
        })
    }
}

/// Writes a coordinate. Exponents have neither a plus sign nor zeros at their start.
pub fn put_number(b: &mut Vec<u8>, x: f64) {
    let a = x.abs();
    let start = b.len();
    let far = a != 0.0 && !(1e-15..1e15).contains(&a);
    if !far {
        let _ = write!(b, "{x}"); // writing into a Vec does not fail
    }
    // Nor are long fractions written in full.
    if far || a > 0.0 && a < 1e-7 && b.len() - start > 25 {
        b.truncate(start);
        let _ = write!(b, "{x:e}");
    }
}

fn put_list<T>(b: &mut Vec<u8>, list: &[T], mut f: impl FnMut(&mut Vec<u8>, &T)) {
    b.push(b'(');
    for (i, x) in list.iter().enumerate() {
        if i > 0 {
            b.push(b',');
        }
        f(b, x);
    }
    b.push(b')');
}

fn put_point(b: &mut Vec<u8>, p: &Point) {
    put_number(b, p.x);
    b.push(b' ');
    put_number(b, p.y);
}

fn put_line(b: &mut Vec<u8>, l: &Line) {
    put_list(b, l, put_point);
}

fn put_rings(b: &mut Vec<u8>, r: &Vec<Line>) {
    put_list(b, r, put_line);
}

impl Geometry {
    /// Reads the text form.
    pub fn from_wkt(s: &[u8]) -> Option<Geometry> {
        let mut r = Reader { s };
        let g = r.geometry(0)?;
        r.space();
        r.s.is_empty().then_some(g)
    }

    /// Appends the text form.
    pub fn put_wkt(&self, b: &mut Vec<u8>) {
        match self {
            Geometry::Point(p) => {
                b.extend(b"POINT(");
                put_point(b, p);
                b.push(b')');
            }
            Geometry::Line(l) => {
                b.extend(b"LINESTRING");
                put_line(b, l);
            }
            Geometry::Polygon(r) => {
                b.extend(b"POLYGON");
                put_rings(b, r);
            }
            Geometry::Points(l) => {
                b.extend(b"MULTIPOINT");
                put_list(b, l, |b, p| put_list(b, std::slice::from_ref(p), put_point));
            }
            Geometry::Lines(l) => {
                b.extend(b"MULTILINESTRING");
                put_rings(b, l);
            }
            Geometry::Polygons(l) => {
                b.extend(b"MULTIPOLYGON");
                put_list(b, l, put_rings);
            }
            Geometry::Collection(l) if l.is_empty() => b.extend(b"GEOMETRYCOLLECTION EMPTY"),
            Geometry::Collection(l) => {
                b.extend(b"GEOMETRYCOLLECTION");
                put_list(b, l, |b, g| g.put_wkt(b));
            }
        }
    }

    /// The text form.
    pub fn wkt(&self) -> String {
        let mut b = vec![];
        self.put_wkt(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    }
}
