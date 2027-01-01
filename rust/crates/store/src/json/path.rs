//! Paths such as `$.a[2]`.

use super::*;
use hashbrown::HashSet;

/// A place in an array: from 0 on, or from the last element backwards.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub n: u32,
    pub last: bool,
}

impl Cell {
    /// Its number in an array of this size. Nothing if it would be before the first one.
    pub fn of(self, size: usize) -> Option<usize> {
        match self.last {
            true => size.checked_sub(1 + self.n as usize),
            false => Some(self.n as usize),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Leg {
    Member(Box<[u8]>),
    /// `.*`
    Members,
    Cell(Cell),
    /// `[*]`
    Cells,
    /// `[1 to last]`
    Range(Cell, Cell),
    /// `**`: here and at all places below.
    Anywhere,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Path {
    pub legs: Vec<Leg>,
}

/// A step from the whole document to a part of it.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    Key(&'a [u8]),
    Index(usize),
}

/// Appends a place as a path.
pub fn write_path(steps: &[Step], out: &mut Vec<u8>) {
    out.push(b'$');
    write_steps(steps, out);
}

fn write_key(k: &[u8], out: &mut Vec<u8>) {
    out.push(b'.');
    if is_name(k) {
        out.extend_from_slice(k);
    } else {
        write_quoted(k, out);
    }
}

pub fn write_steps(steps: &[Step], out: &mut Vec<u8>) {
    for s in steps {
        match s {
            Step::Key(k) => write_key(k, out),
            Step::Index(i) => {
                out.push(b'[');
                crate::datetime::write_digits(out, *i as u64, 1);
                out.push(b']');
            }
        }
    }
}

/// Whether a key needs no quotes in a path.
fn is_name(k: &[u8]) -> bool {
    let letter = |c: u8| c.is_ascii_alphabetic() || matches!(c, b'_' | b'$' | 128..);
    k.first().is_some_and(|&c| letter(c)) && k.iter().all(|&c| letter(c) || c.is_ascii_digit())
}

struct Reader<'s> {
    s: &'s [u8],
    at: usize,
}

impl Reader<'_> {
    fn space(&mut self) -> usize {
        let from = self.at;
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
        self.at - from
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    /// The place behind the present character, for an error.
    fn behind(&self) -> usize {
        (self.at + 1).min(self.s.len())
    }

    fn member(&mut self) -> Result<Leg, usize> {
        self.at += 1;
        self.space();
        match self.peek() {
            None => Err(self.at),
            Some(b'*') => {
                self.at += 1;
                Ok(Leg::Members)
            }
            Some(b'"') => {
                let mut key = vec![];
                match parse::quoted(self.s, self.at, &mut key) {
                    Ok(next) => self.at = next,
                    Err(_) => {
                        self.at += 1;
                        while self.peek().is_some_and(|c| c != b'"') {
                            self.at += 1 + (self.peek() == Some(b'\\')) as usize;
                        }
                        return Err(self.behind());
                    }
                }
                Ok(Leg::Member(key.into()))
            }
            Some(_) => {
                let from = self.at;
                let end = |c: &u8| matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'.' | b'[' | b'*');
                let rest = &self.s[from..];
                let key = &rest[..rest.iter().position(end).unwrap_or(rest.len())];
                self.at += key.len();
                is_name(key).then(|| Leg::Member(key.into())).ok_or(self.at)
            }
        }
    }

    fn index(&mut self) -> Result<Cell, usize> {
        self.space();
        let last = self.s[self.at..].starts_with(b"last");
        if last {
            self.at += 4;
            let behind = self.at;
            self.space();
            if self.peek() != Some(b'-') {
                self.at = behind;
                return Ok(Cell { n: 0, last });
            }
            self.at += 1;
            self.space();
        }
        let from = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits = std::str::from_utf8(&self.s[from..self.at]).unwrap_or_default();
        match digits.parse() {
            Ok(n) => Ok(Cell { n, last }),
            Err(_) => Err(from),
        }
    }

    fn cell(&mut self) -> Result<Leg, usize> {
        self.at += 1;
        self.space();
        let leg = if self.peek() == Some(b'*') {
            self.at += 1;
            Leg::Cells
        } else {
            let from = self.index()?;
            if self.space() > 0 && self.s[self.at..].trim_ascii_end().starts_with(b"to ") {
                self.at += 3;
                let to = self.index()?;
                let backwards = match from.last {
                    true => from.n < to.n,
                    false => from.n > to.n,
                };
                if from.last == to.last && backwards {
                    return Err(self.at);
                }
                Leg::Range(from, to)
            } else {
                Leg::Cell(from)
            }
        };
        self.space();
        if self.peek() != Some(b']') {
            return Err(self.behind());
        }
        self.at += 1;
        Ok(leg)
    }
}

impl Path {
    /// Reads a path. An error is the place in the text that is wrong.
    pub fn parse(s: &[u8]) -> Result<Path, usize> {
        let mut r = Reader { s, at: 0 };
        r.space();
        if r.peek() != Some(b'$') {
            return Err(r.behind());
        }
        r.at += 1;
        let mut legs = vec![];
        loop {
            r.space();
            legs.push(match r.peek() {
                None => break,
                Some(b'.') => r.member()?,
                Some(b'[') => r.cell()?,
                Some(b'*') => {
                    r.at += 1;
                    if r.peek() != Some(b'*') {
                        return Err(r.behind());
                    }
                    r.at += 1;
                    if r.peek() == Some(b'*') {
                        return Err(r.at);
                    }
                    Leg::Anywhere
                }
                Some(_) => return Err(r.at),
            });
        }
        if legs.last() == Some(&Leg::Anywhere) {
            return Err(s.len());
        }
        Ok(Path { legs })
    }

    /// Whether it can lead to several places.
    pub fn is_wild(&self) -> bool {
        let one = |l: &Leg| matches!(l, Leg::Member(_) | Leg::Cell(_));
        !self.legs.iter().all(one)
    }

    /// Appends a path that is not wild.
    pub fn write(&self, out: &mut Vec<u8>) {
        out.push(b'$');
        for l in &self.legs {
            match l {
                Leg::Member(k) => write_key(k, out),
                Leg::Cell(c) => {
                    out.push(b'[');
                    if c.last {
                        out.extend_from_slice(b"last");
                    }
                    if c.last && c.n > 0 {
                        out.push(b'-');
                    }
                    if !c.last || c.n > 0 {
                        crate::datetime::write_digits(out, c.n as u64, 1);
                    }
                    out.push(b']');
                }
                _ => {}
            }
        }
    }

    /// The value at a path that leads to one place.
    pub fn one<'d>(&self, d: Doc<'d>) -> Option<Doc<'d>> {
        at(d, &self.legs)
    }

    /// Calls `f` with each value that it leads to and its place, until it returns false. `wrap`:
    /// a value that is no array counts as the only element of one.
    pub fn each<'d>(&self, d: Doc<'d>, wrap: bool, f: &mut dyn FnMut(Doc<'d>, &[Step]) -> bool) {
        if !self.is_wild() && wrap {
            if let Some(d) = self.one(d) {
                f(d, &[]);
            }
            return;
        }
        let mut seen = HashSet::new();
        let again = self.legs.contains(&Leg::Anywhere);
        // `**` can lead to a value in several ways.
        let mut new = |d: Doc<'d>, steps: &[Step]| {
            again && !seen.insert(d.0.as_ptr() as usize) || f(d, steps)
        };
        walk(d, &self.legs, wrap, &mut vec![], &mut new);
    }
}

/// The value that `legs` without wildcards lead to. A value that is no array counts as the only
/// element of one.
pub fn at<'d>(mut d: Doc<'d>, legs: &[Leg]) -> Option<Doc<'d>> {
    for l in legs {
        match l {
            Leg::Member(key) => d = d.object()?.member(key)?,
            Leg::Cell(c) => match d.array() {
                Some(l) => d = c.of(l.len()).filter(|&i| i < l.len()).map(|i| l.get(i))?,
                None if c.n == 0 => {}
                None => return None,
            },
            _ => return None,
        }
    }
    Some(d)
}

/// The same where only an array has elements.
pub fn exactly_at<'d>(d: Doc<'d>, legs: &[Leg]) -> Option<Doc<'d>> {
    legs.iter().try_fold(d, |d, l| match l {
        Leg::Cell(_) if !d.is_array() => None,
        _ => at(d, std::slice::from_ref(l)),
    })
}

pub(super) fn walk<'d>(
    d: Doc<'d>,
    legs: &[Leg],
    wrap: bool,
    steps: &mut Vec<Step<'d>>,
    f: &mut dyn FnMut(Doc<'d>, &[Step]) -> bool,
) -> bool {
    let Some((leg, rest)) = legs.split_first() else {
        return f(d, steps);
    };
    let anywhere = *leg == Leg::Anywhere;
    let below = if anywhere { legs } else { rest };
    if anywhere && !walk(d, rest, wrap, steps, f) {
        return false;
    }
    let mut go = |d, step| {
        steps.push(step);
        let more = walk(d, below, wrap, steps, f);
        steps.pop();
        more
    };
    match (leg, d.item()) {
        (Leg::Member(key), Item::Object(l)) => match l.find(key) {
            Ok(i) => go(l.get(i), Step::Key(l.key(i))),
            Err(_) => true,
        },
        (Leg::Members | Leg::Anywhere, Item::Object(l)) => {
            l.members().all(|(k, d)| go(d, Step::Key(k)))
        }
        (Leg::Member(_) | Leg::Members, _) => true,
        (_, Item::Array(l)) => {
            let (from, to) = match leg {
                Leg::Cell(c) => (c.of(l.len()).unwrap_or(l.len()), c.of(l.len())),
                Leg::Range(a, b) => (a.of(l.len()).unwrap_or(0), b.of(l.len())),
                _ => (0, Some(l.len())),
            };
            let end = to.map_or(0, |n| n.saturating_add(1)).min(l.len());
            (from..end).all(|i| go(l.get(i), Step::Index(i)))
        }
        (Leg::Cell(c), _) if wrap && c.n == 0 => walk(d, rest, wrap, steps, f),
        (Leg::Range(a, b), _) if wrap && (a.n == 0 || a.last) && (b.n == 0 || !b.last) => {
            walk(d, rest, wrap, steps, f)
        }
        _ => true,
    }
}
