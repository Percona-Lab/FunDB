//! Documents of MariaDB, where JSON is text: functions keep the order of keys, keys that are there
//! twice, and numbers and texts as they were written.

use fundb_parser::deep;
use fundb_store::json::{Cell, Leg, Path, write_quoted};
use std::cmp::Ordering;
use std::collections::HashMap;

/// What is wrong with a document or a path, as the numbers of MariaDB's errors say. Those about
/// paths come 4 after those about documents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fault {
    pub code: u32,
    pub at: usize,
}

pub const BROKEN: u32 = 4035;
pub const DISALLOWED: u32 = 4036;
pub const ENDS: u32 = 4037;
pub const SYNTAX: u32 = 4038;
pub const ESCAPE: u32 = 4039;
pub const PATH_ENDS: u32 = 4041;
pub const PATH_SYNTAX: u32 = 4042;
pub const NO_WILDCARD: u32 = 4044;
pub const ONE_OR_ALL: u32 = 4046;
pub const NO_ROOT: u32 = 4051;

pub type Id = u32;
const NONE: Id = u32::MAX;

/// A part of a document.
#[derive(Clone, Copy, Debug)]
pub struct Node<'a> {
    /// The first character, and 0 for all numbers.
    pub kind: u8,
    /// All of its text. What changes do to its items is not in it.
    pub raw: &'a [u8],
    /// Its name in an object, without quotes.
    pub key: &'a [u8],
    /// Its items are a list.
    first: Id,
    last: Id,
    next: Id,
    pub count: u32,
}

/// A piece of text without what is in it.
impl<'a> Node<'a> {
    fn new(kind: u8, raw: &'a [u8]) -> Node<'a> {
        Node {
            kind,
            raw,
            key: b"",
            first: NONE,
            last: NONE,
            next: NONE,
            count: 0,
        }
    }

    pub fn is_scalar(&self) -> bool {
        !matches!(self.kind, b'{' | b'[')
    }

    /// A text without quotes and escapes, and other values as they are.
    pub fn text(&self, out: &mut Vec<u8>) {
        match self.kind {
            b'"' => unescape(&self.raw[1..self.raw.len() - 1], out),
            _ => out.extend_from_slice(self.raw),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self.kind {
            b'{' => "OBJECT",
            b'[' => "ARRAY",
            b'"' => "STRING",
            b't' | b'f' => "BOOLEAN",
            b'n' => "NULL",
            _ if self.raw.contains(&b'.') => "DOUBLE",
            _ => "INTEGER",
        }
    }

    fn number(&self) -> f64 {
        let text = std::str::from_utf8(self.raw).unwrap_or_default();
        text.parse().unwrap_or(0.0)
    }

    fn equals(&self, other: &Node) -> bool {
        let text = |n: &Node| {
            let mut out = vec![];
            n.text(&mut out);
            out
        };
        self.kind == other.kind
            && match self.kind {
                0 => self.raw == other.raw || self.number() == other.number(),
                b'"' => self.raw == other.raw || text(self) == text(other),
                _ => true,
            }
    }
}

/// Reads a text from left to right.
pub struct Reader<'a> {
    s: &'a [u8],
    at: usize,
}

type Read<T> = Result<T, Fault>;

impl<'a> Reader<'a> {
    pub fn new(s: &'a [u8]) -> Self {
        Reader { s, at: 0 }
    }

    fn fail<T>(&self, code: u32, at: usize) -> Read<T> {
        Err(Fault { code, at })
    }

    /// The next character that is no space, or 0 at the end.
    fn next(&mut self) -> u8 {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.s.get(self.at) {
            self.at += 1;
        }
        self.s.get(self.at).copied().unwrap_or(0)
    }

    /// The error for a character that cannot be where it is.
    fn wrong<T>(&self, c: u8) -> Read<T> {
        match c {
            _ if self.at >= self.s.len() => self.fail(ENDS, self.at),
            ..0x20 => self.fail(DISALLOWED, self.at + 1),
            0x80.. => self.fail(SYNTAX, self.at + character(&self.s[self.at..]).1),
            _ => self.fail(SYNTAX, self.at + 1),
        }
    }

    /// Checks that nothing follows.
    pub fn end(&mut self) -> Read<()> {
        match self.next() {
            0 if self.at == self.s.len() => Ok(()),
            c => self.wrong(c),
        }
    }

    /// The name of a member and the colon. `None` is the end of an object without any.
    fn key(&mut self, first: bool) -> Read<Option<&'a [u8]>> {
        match self.next() {
            b'}' if first => {
                self.at += 1;
                return Ok(None);
            }
            b'"' => {}
            c => return self.wrong(c),
        }
        let from = self.at + 1;
        self.text().map_err(|f| match f.code {
            DISALLOWED => Fault {
                code: SYNTAX,
                at: self.at,
            },
            _ => f,
        })?;
        let key = &self.s[from..self.at - 1];
        match self.next() {
            b':' => self.at += 1,
            c => {
                return self.wrong(c).map_err(|f| match f.code {
                    SYNTAX => Fault { at: self.at, ..f },
                    _ => f,
                });
            }
        }
        Ok(Some(key))
    }

    /// Whether there is one more item in what ends with `end`.
    fn more(&mut self, end: u8) -> Read<bool> {
        let c = self.next();
        if c != b',' && c != end {
            return self.wrong(c);
        }
        self.at += 1;
        Ok(c == b',')
    }

    /// Goes past a scalar.
    fn scalar(&mut self, c: u8) -> Read<Node<'a>> {
        let from = self.at;
        let mut kind = c;
        match c {
            b'"' => self.text()?,
            b'-' | b'0'..=b'9' => {
                kind = 0;
                self.number()?;
            }
            b't' => self.word(b"true")?,
            b'f' => self.word(b"false")?,
            b'n' => self.word(b"null")?,
            _ => return self.wrong(c),
        }
        Ok(Node::new(kind, &self.s[from..self.at]))
    }

    /// Goes past a value.
    pub fn skip(&mut self) -> Read<Node<'a>> {
        self.next();
        let from = self.at;
        // The brackets around the present place.
        let mut open: Vec<u8> = vec![];
        'values: loop {
            let c = self.next();
            match c {
                b'{' | b'[' => {
                    self.at += 1;
                    if c == b'{' {
                        if self.key(true)?.is_some() {
                            open.push(b'}');
                            continue;
                        }
                    } else if self.next() == b']' {
                        self.at += 1;
                    } else {
                        open.push(b']');
                        continue;
                    }
                }
                c => _ = self.scalar(c)?,
            }
            while let Some(&end) = open.last() {
                if self.more(end)? {
                    if end == b'}' {
                        self.key(false)?;
                    }
                    continue 'values;
                }
                open.pop();
            }
            let raw = &self.s[from..self.at];
            let kind = match raw[0] {
                b'-' | b'0'..=b'9' => 0,
                c => c,
            };
            return Ok(Node::new(kind, raw));
        }
    }

    fn word(&mut self, w: &[u8]) -> Read<()> {
        for &c in w {
            match self.s.get(self.at) {
                None => return self.fail(ENDS, self.at),
                Some(&x) if x != c => return self.fail(SYNTAX, self.at),
                _ => self.at += 1,
            }
        }
        Ok(())
    }

    /// Numbers can also be 1. and 1e+-5, but not 01.
    fn number(&mut self) -> Read<()> {
        #[derive(PartialEq, PartialOrd)]
        enum State {
            Begin,
            Minus,
            Zero,
            Whole,
            Fraction,
            Exponent,
            Digits,
        }
        use State::*;
        let mut state = Begin;
        loop {
            let c = self.s.get(self.at).copied().unwrap_or(0);
            let digit = c.is_ascii_digit();
            state = match state {
                Begin if c == b'-' => Minus,
                Begin | Minus if c == b'0' => Zero,
                Begin | Minus | Whole if digit => Whole,
                Fraction if digit => Fraction,
                Digits | Exponent if digit => Digits,
                Zero | Whole if c == b'.' => Fraction,
                Zero | Whole | Fraction if matches!(c, b'e' | b'E') => Exponent,
                Exponent if matches!(c, b'+' | b'-') => Exponent,
                _ if c >= 0x80 => return self.fail(BROKEN, self.at),
                Begin | Minus => return self.fail(SYNTAX, self.at + (c != 0) as usize),
                Exponent if !matches!(c, b',' | b']' | b'}') => return self.fail(SYNTAX, self.at),
                _ => return Ok(()),
            };
            self.at += 1;
        }
    }

    /// Goes to the end of a text.
    fn text(&mut self) -> Read<()> {
        self.at += 1;
        loop {
            match self.s.get(self.at) {
                None => return self.fail(ENDS, self.at),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b'\\') => match escaped(&self.s[self.at..]) {
                    Ok((_, size)) => self.at += size,
                    Err(f) => return self.fail(f.code, self.at + f.at),
                },
                Some(..0x20) => return self.fail(DISALLOWED, self.at + 1),
                _ => self.at += 1,
            }
        }
    }

    /// Calls `f` with what `legs` lead to in the value that comes, until it returns false, which
    /// ends the reading. There is no `**` in `legs`.
    pub fn find(&mut self, legs: &[Leg], f: &mut dyn FnMut(Node<'a>) -> bool) -> Read<bool> {
        let Some((leg, rest)) = legs.split_first() else {
            return Ok(f(self.skip()?));
        };
        match (self.next(), leg) {
            (b'{', Leg::Member(_) | Leg::Members) => {
                self.at += 1;
                let mut first = true;
                while let Some(key) = self.key(first)? {
                    first = false;
                    if !matches!(leg, Leg::Member(k) if **k != *key) {
                        if !deep(|| self.find(rest, f))? {
                            return Ok(false);
                        }
                    } else {
                        self.skip()?;
                    }
                    if !self.more(b'}')? {
                        break;
                    }
                }
                Ok(true)
            }
            (b'[', Leg::Cell(_) | Leg::Cells | Leg::Range(..)) => {
                let counted = |c: &Cell| c.last;
                let size = match leg {
                    Leg::Cell(c) if !counted(c) => usize::MAX,
                    Leg::Range(a, b) if !counted(a) && !counted(b) => usize::MAX,
                    Leg::Cells => usize::MAX,
                    _ => {
                        let mut ahead = Reader { ..*self };
                        ahead.items(&mut |r, _| r.skip().map(|_| true))?.1
                    }
                };
                let (from, to) = bounds(leg, size);
                let more = self.items(&mut |r, i| match (from..to).contains(&i) {
                    true => deep(|| r.find(rest, f)),
                    false => r.skip().map(|_| true),
                })?;
                Ok(more.0)
            }
            (c, Leg::Cell(FIRST)) if c != b'[' => deep(|| self.find(rest, f)),
            _ => self.skip().map(|_| true),
        }
    }

    /// Calls `f` at each item of an array until it returns false, and counts them.
    fn items(&mut self, f: &mut dyn FnMut(&mut Self, usize) -> Read<bool>) -> Read<(bool, usize)> {
        self.at += 1;
        let mut count = 0;
        if self.next() == b']' {
            self.at += 1;
            return Ok((true, 0));
        }
        loop {
            if !f(self, count)? {
                return Ok((false, count));
            }
            count += 1;
            if !self.more(b']')? {
                return Ok((true, count));
            }
        }
    }
}

/// Where a value is that is no array.
const FIRST: Cell = Cell { n: 0, last: false };

/// The places that a leg leads to in an array of this size.
fn bounds(leg: &Leg, size: usize) -> (usize, usize) {
    let of = |c: &Cell| c.of(size);
    match leg {
        Leg::Cell(c) => of(c).map_or((0, 0), |i| (i, i + 1)),
        Leg::Range(a, b) => (of(a).unwrap_or(0), of(b).map_or(0, |b| b.saturating_add(1))),
        _ => (0, usize::MAX),
    }
}

/// The first character of a text, and its size.
fn character(s: &[u8]) -> (char, usize) {
    let part = &s[..s.len().min(4)];
    let valid = match std::str::from_utf8(part) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&part[..e.valid_up_to()]).unwrap_or_default(),
    };
    valid
        .chars()
        .next()
        .map_or(('\u{fffd}', 1), |c| (c, c.len_utf8()))
}

/// The character that a backslash and what follows it stand for, and how long that is.
fn escaped(s: &[u8]) -> Result<(char, usize), Fault> {
    let fail = |code, at| Err(Fault { code, at });
    let hex = |from: usize| {
        let mut n = 0;
        for at in from..from + 4 {
            match s.get(at).map(|c| (*c as char).to_digit(16)) {
                Some(Some(d)) => n = n << 4 | d,
                Some(None) => return Err(Fault { code: SYNTAX, at }),
                None => return Err(Fault { code: ENDS, at }),
            }
        }
        Ok(n)
    };
    let Some(&c) = s.get(1) else {
        return fail(ENDS, s.len());
    };
    Ok(match c {
        b'u' => {
            let n = hex(2)?;
            match n {
                0xd800..0xdc00 if s.get(6..8) != Some(b"\\u") => return fail(SYNTAX, 6),
                0xd800..0xdc00 => {
                    let low = hex(8)?;
                    if !(0xdc00..0xe000).contains(&low) {
                        return fail(BROKEN, 12);
                    }
                    let n = 0x10000 + ((n - 0xd800) << 10) + (low - 0xdc00);
                    (char::from_u32(n).unwrap_or('\u{fffd}'), 12)
                }
                _ => match char::from_u32(n) {
                    Some(c) => (c, 6),
                    None => return fail(BROKEN, 6),
                },
            }
        }
        ..0x20 => return fail(ESCAPE, 1),
        0x80.. => {
            let (c, size) = character(&s[1..]);
            (c, 1 + size)
        }
        b'b' => ('\u{8}', 2),
        b'f' => ('\u{c}', 2),
        b'n' => ('\n', 2),
        b'r' => ('\r', 2),
        b't' => ('\t', 2),
        c => (c as char, 2),
    })
}

/// Appends what a text without its quotes stands for.
pub fn unescape(mut s: &[u8], out: &mut Vec<u8>) {
    while let Some(i) = s.iter().position(|&c| c == b'\\') {
        out.extend_from_slice(&s[..i]);
        let Ok((c, size)) = escaped(&s[i..]) else {
            return;
        };
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        s = &s[i + size..];
    }
    out.extend_from_slice(s);
}

fn unescaped(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    unescape(s, &mut out);
    out
}

/// How a document is written.
#[derive(Clone, Copy, PartialEq)]
pub enum Style {
    /// With a space after each colon and comma.
    Loose,
    Compact,
    /// On several lines, with so many spaces for each level.
    Lines(usize),
}

/// Documents whose parts can be changed and put into each other.
#[derive(Default)]
pub struct Tree<'a> {
    nodes: Vec<Node<'a>>,
}

impl<'a> Tree<'a> {
    pub fn parse(&mut self, s: &'a [u8]) -> Result<Id, Fault> {
        let mut r = Reader::new(s);
        let top = self.value(&mut r)?;
        r.end()?;
        Ok(top)
    }

    pub fn add(&mut self, n: Node<'a>) -> Id {
        self.nodes.push(n);
        self.nodes.len() as Id - 1
    }

    pub fn empty(&mut self, kind: u8) -> Id {
        self.add(Node::new(kind, b""))
    }

    /// A text without anything that needs an escape, in quotes.
    pub fn quoted(&mut self, raw: &'a [u8]) -> Id {
        self.add(Node::new(b'"', raw))
    }

    fn value(&mut self, r: &mut Reader<'a>) -> Result<Id, Fault> {
        let c = r.next();
        if !matches!(c, b'{' | b'[') {
            let n = r.scalar(c)?;
            return Ok(self.add(n));
        }
        let from = r.at;
        let top = self.empty(c);
        r.at += 1;
        if c == b'[' && r.next() == b']' {
            r.at += 1;
        } else {
            let mut first = true;
            loop {
                let mut key = &b""[..];
                if c == b'{' {
                    match r.key(first)? {
                        Some(k) => key = k,
                        None => break,
                    }
                }
                first = false;
                let v = deep(|| self.value(r))?;
                self.append(top, key, v);
                if !r.more(c + 2)? {
                    break;
                }
            }
        }
        self.nodes[top as usize].raw = &r.s[from..r.at];
        Ok(top)
    }

    pub fn get(&self, id: Id) -> Node<'a> {
        self.nodes[id as usize]
    }

    pub fn items(&self, id: Id) -> impl Iterator<Item = Id> + use<'_, 'a> {
        let list = |id: Id| (id != NONE).then_some(id);
        std::iter::successors(list(self.get(id).first), move |&i| list(self.get(i).next))
    }

    pub fn append(&mut self, to: Id, key: &'a [u8], v: Id) {
        let last = self.nodes[to as usize].last;
        let n = &mut self.nodes[v as usize];
        (n.key, n.next) = (key, NONE);
        match last {
            NONE => self.nodes[to as usize].first = v,
            l => self.nodes[l as usize].next = v,
        }
        let n = &mut self.nodes[to as usize];
        (n.last, n.count) = (v, n.count + 1);
    }

    /// The same value as a part of its own.
    fn copy(&mut self, id: Id) -> Id {
        self.add(self.get(id))
    }

    /// Puts the value of `by` in the place of `id`.
    pub fn replace(&mut self, id: Id, by: Id) {
        let Node { key, next, .. } = self.get(id);
        let by = self.get(by);
        self.nodes[id as usize] = Node { key, next, ..by };
    }

    /// Puts an array around a value that is none.
    pub fn wrap(&mut self, id: Id) {
        if self.get(id).kind != b'[' {
            let (old, list) = (self.copy(id), self.empty(b'['));
            self.append(list, b"", old);
            self.replace(id, list);
        }
    }

    /// Makes `v` the item `i` of an array.
    pub fn insert(&mut self, list: Id, i: usize, v: Id) {
        if i >= self.get(list).count as usize {
            return self.append(list, b"", v);
        }
        let before = i.checked_sub(1).and_then(|i| self.items(list).nth(i));
        let next = match before {
            Some(b) => std::mem::replace(&mut self.nodes[b as usize].next, v),
            None => std::mem::replace(&mut self.nodes[list as usize].first, v),
        };
        let n = &mut self.nodes[v as usize];
        (n.key, n.next) = (b"", next);
        self.nodes[list as usize].count += 1;
    }

    pub fn delete(&mut self, of: Id, item: Id) {
        let before = self.items(of).take_while(|&i| i != item).last();
        let next = self.get(item).next;
        match before {
            Some(b) => self.nodes[b as usize].next = next,
            None => self.nodes[of as usize].first = next,
        }
        let n = &mut self.nodes[of as usize];
        n.count -= 1;
        if n.last == item {
            n.last = before.unwrap_or(NONE);
        }
    }

    /// Calls `f` with all parts that `legs` lead to in the order of the text, until it returns
    /// false.
    pub fn find(&self, id: Id, legs: &[Leg], f: &mut dyn FnMut(Id) -> bool) -> bool {
        let Some((leg, rest)) = legs.split_first() else {
            return f(id);
        };
        let n = self.get(id);
        match (leg, n.kind) {
            (Leg::Member(_) | Leg::Members, b'{') => self.items(id).all(|i| {
                let other = matches!(leg, Leg::Member(k) if **k != *self.get(i).key);
                other || deep(|| self.find(i, rest, f))
            }),
            (Leg::Anywhere, _) => {
                let mut found = vec![];
                self.anywhere(id, rest, &mut found);
                found.sort_by_key(|i| self.get(*i).raw.as_ptr() as usize);
                found.dedup();
                found.into_iter().all(f)
            }
            (Leg::Member(_) | Leg::Members, _) => true,
            (_, b'[') => {
                let (from, to) = bounds(leg, n.count as usize);
                let most = to.saturating_sub(from);
                let mut items = self.items(id).skip(from).take(most);
                items.all(|i| deep(|| self.find(i, rest, f)))
            }
            (Leg::Cell(FIRST) | Leg::Range(FIRST, _), _) => deep(|| self.find(id, rest, f)),
            _ => true,
        }
    }

    fn anywhere(&self, id: Id, legs: &[Leg], found: &mut Vec<Id>) {
        self.find(id, legs, &mut |i| {
            found.push(i);
            true
        });
        self.items(id)
            .for_each(|i| deep(|| self.anywhere(i, legs, found)));
    }

    pub fn first(&self, id: Id, legs: &[Leg]) -> Option<Id> {
        let mut found = None;
        self.find(id, legs, &mut |i| {
            found = Some(i);
            false
        });
        found
    }

    /// The item of an array or the member of an object that the last leg leads to, in the value
    /// that those before it lead to.
    fn place(&self, id: Id, legs: &[Leg]) -> Option<(Id, Option<Id>)> {
        let (last, before) = legs.split_last()?;
        let parent = self.first(id, before)?;
        let n = self.get(parent);
        let item = match (last, n.kind) {
            (Leg::Member(k), b'{') => self.items(parent).find(|i| self.get(*i).key == &**k),
            (Leg::Cell(c), b'[') => {
                let i = c.of(n.count as usize);
                i.and_then(|i| self.items(parent).nth(i))
            }
            _ => None,
        };
        Some((parent, item))
    }

    /// Changes what is at a path if `old` is set, and adds what is missing if `new` is set.
    pub fn set(&mut self, id: Id, legs: &'a [Leg], v: Id, old: bool, new: bool) {
        let Some(last) = legs.last() else {
            if old {
                self.replace(id, v);
            }
            return;
        };
        let Some((parent, item)) = self.place(id, legs) else {
            return;
        };
        if let Some(i) = item {
            if old {
                self.replace(i, v);
            }
            return;
        }
        match (last, self.get(parent).kind) {
            (Leg::Member(k), b'{') if new => self.append(parent, k, v),
            (Leg::Cell(_), b'[') if new => self.append(parent, b"", v),
            (Leg::Member(_), _) | (_, b'[') => {}
            (Leg::Cell(FIRST), _) => {
                if old {
                    self.replace(parent, v);
                }
            }
            (Leg::Cell(Cell { last: true, .. }), _) if old => {
                if new {
                    self.replace(parent, v);
                }
            }
            _ if new => {
                self.wrap(parent);
                self.append(parent, b"", v);
            }
            _ => {}
        }
    }

    pub fn remove(&mut self, id: Id, legs: &[Leg]) {
        if let Some((parent, Some(item))) = self.place(id, legs) {
            self.delete(parent, item);
        }
    }

    pub fn write(&self, id: Id, style: Style, level: usize, out: &mut Vec<u8>) {
        let n = self.get(id);
        if n.is_scalar() {
            return out.extend_from_slice(n.raw);
        }
        let short = n.kind == b'[' && n.count == 1 && self.get(n.first).is_scalar();
        let line = |level: usize, out: &mut Vec<u8>| {
            if let Style::Lines(tab) = style
                && !short
            {
                out.push(b'\n');
                out.resize(out.len() + tab * level, b' ');
            }
        };
        out.push(n.kind);
        for (i, v) in self.items(id).enumerate() {
            if i > 0 {
                out.push(b',');
                if style == Style::Loose {
                    out.push(b' ');
                }
            }
            line(level + 1, out);
            let item = self.get(v);
            if n.kind == b'{' {
                out.push(b'"');
                out.extend_from_slice(item.key);
                out.extend_from_slice(if style == Style::Compact {
                    b"\":"
                } else {
                    b"\": "
                });
                if !item.is_scalar() {
                    line(level + 1, out);
                }
            }
            deep(|| self.write(v, style, level + 1, out));
        }
        if n.count > 0 || n.kind == b'{' {
            line(level, out);
        }
        out.push(n.kind + 2);
    }

    /// Writes documents that say the same in the same way: with their keys in order, and numbers
    /// with an exponent.
    pub fn normal(&self, id: Id, out: &mut Vec<u8>) {
        let n = self.get(id);
        match n.kind {
            b'{' => {
                // The kinds of values in their order, for keys that are there twice.
                let kind = |n: &Node| b"{[\"\0tfn".iter().position(|k| *k == n.kind);
                let mut all: Vec<(Node, Vec<u8>)> = vec![];
                for i in self.items(id) {
                    let mut text = vec![];
                    deep(|| self.normal(i, &mut text));
                    all.push((self.get(i), text));
                }
                all.sort_by(|(a, x), (b, y)| {
                    let first = a.key.cmp(b.key).then_with(|| kind(a).cmp(&kind(b)));
                    first.then(a.count.cmp(&b.count)).then_with(|| x.cmp(y))
                });
                out.push(b'{');
                for (i, (n, text)) in all.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_quoted(&unescaped(n.key), out);
                    out.push(b':');
                    out.extend_from_slice(text);
                }
                out.push(b'}');
            }
            b'[' => {
                out.push(b'[');
                for (i, v) in self.items(id).enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    deep(|| self.normal(v, out));
                }
                out.push(b']');
            }
            b'"' => write_quoted(&unescaped(&n.raw[1..n.raw.len() - 1]), out),
            0 => normal_number(n.raw, out),
            _ => out.extend_from_slice(n.raw),
        }
    }

    pub fn normalized(&self, id: Id) -> Vec<u8> {
        let mut out = vec![];
        self.normal(id, &mut out);
        out
    }

    /// The member with a name, which may be written with escapes.
    fn member(&self, of: Id, key: &[u8]) -> Option<Id> {
        let exact = self.items(of).find(|i| self.get(*i).key == key);
        exact.or_else(|| {
            let key = unescaped(key);
            self.items(of).find(|i| {
                let k = self.get(*i).key;
                k == key || k.contains(&b'\\') && unescaped(k) == key
            })
        })
    }

    /// Whether no object has a key twice.
    pub fn is_unique(&self, id: Id) -> bool {
        let object = self.get(id).kind == b'{';
        let mut seen = std::collections::HashSet::new();
        self.items(id).all(|i| {
            (!object || seen.insert(unescaped(self.get(i).key))) && deep(|| self.is_unique(i))
        })
    }

    /// JSON_MERGE_PRESERVE, into `a`.
    pub fn merge(&mut self, a: Id, b: Id) {
        if self.get(a).kind == b'{' && self.get(b).kind == b'{' {
            let (old, more) = (self.get(a), self.items(b).collect::<Vec<_>>());
            let had: Vec<Id> = self.items(a).collect();
            let mut by_key: HashMap<Vec<u8>, Option<Id>> = HashMap::new();
            for i in had.into_iter().take(old.count as usize) {
                let key = unescaped(self.get(i).key);
                by_key.entry(key).or_insert(Some(i));
            }
            for i in more {
                let key = self.get(i).key;
                match by_key.get_mut(&unescaped(key)) {
                    Some(to) => {
                        if let Some(to) = to.take() {
                            deep(|| self.merge(to, i)); // of several, the first
                        }
                    }
                    None => self.append(a, key, i),
                }
            }
            return;
        }
        self.wrap(a);
        match self.get(b).kind {
            b'[' => {
                for i in self.items(b).collect::<Vec<_>>() {
                    self.append(a, b"", i);
                }
            }
            _ => {
                let b = self.copy(b);
                self.append(a, b"", b);
            }
        }
    }

    /// JSON_MERGE_PATCH. `a` is changed or given up.
    pub fn patch(&mut self, a: Option<Id>, b: Id) -> Id {
        if self.get(b).kind != b'{' {
            return b;
        }
        let out = self.empty(b'{');
        let a = a.filter(|a| self.get(*a).kind == b'{');
        let news: Vec<Id> = self.items(b).collect();
        let olds: Vec<Id> = a.map_or(vec![], |a| self.items(a).collect());
        let mut of: HashMap<Vec<u8>, Id> = HashMap::new();
        for i in &news {
            of.entry(unescaped(self.get(*i).key)).or_insert(*i);
        }
        let mut had = std::collections::HashSet::new();
        for i in olds {
            let (raw, key) = (self.get(i).key, unescaped(self.get(i).key));
            let v = match of.get(&key) {
                None => i,
                Some(by) if self.get(*by).kind != b'n' => {
                    let by = self.copy(*by);
                    deep(|| self.patch(Some(i), by))
                }
                _ => {
                    had.insert(key);
                    continue;
                }
            };
            had.insert(key);
            self.append(out, raw, v);
        }
        for i in news {
            let n = self.get(i);
            if n.kind != b'n' && !had.contains(&unescaped(n.key)) {
                let v = deep(|| self.patch(None, i));
                self.append(out, n.key, v);
            }
        }
        out
    }

    /// JSON_CONTAINS
    pub fn holds(&self, a: Id, b: Id) -> bool {
        let (x, y) = (self.get(a), self.get(b));
        match (x.kind, y.kind) {
            (b'[', b'[') => self.items(b).all(|i| deep(|| self.holds(a, i))),
            (b'[', _) => self.items(a).any(|i| deep(|| self.holds(i, b))),
            (b'{', b'{') => self.items(b).all(|i| {
                let here = self.member(a, self.get(i).key);
                here.is_some_and(|a| deep(|| self.holds(a, i)))
            }),
            (b'{', _) => false,
            _ => x.equals(&y),
        }
    }

    pub fn is_same(&self, a: Id, b: Id) -> bool {
        let (x, y) = (self.get(a), self.get(b));
        match x.is_scalar() && y.is_scalar() {
            true => x.equals(&y),
            false => x.kind == y.kind && self.normalized(a) == self.normalized(b),
        }
    }

    /// JSON_OVERLAPS
    pub fn overlaps(&self, a: Id, b: Id) -> bool {
        match (self.get(a).kind, self.get(b).kind) {
            (b'[', b'[') => self
                .items(a)
                .any(|x| self.items(b).any(|y| self.is_same(x, y))),
            (b'[', _) => self.items(a).any(|x| self.is_same(x, b)),
            (_, b'[') => self.overlaps(b, a),
            (b'{', b'{') => self.items(a).any(|i| {
                let there = self.member(b, self.get(i).key);
                there.is_some_and(|b| self.is_same(i, b))
            }),
            _ => self.is_same(a, b),
        }
    }

    pub fn depth(&self, id: Id) -> usize {
        let below = self.items(id).map(|i| deep(|| self.depth(i)));
        1 + below.max().unwrap_or(0)
    }
}

/// Writes a number as 1.25E2.
fn normal_number(s: &[u8], out: &mut Vec<u8>) {
    let (negative, s) = match s.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, s),
    };
    let e = s.iter().position(|c| matches!(c, b'e' | b'E'));
    let (mantissa, exponent) = e.map_or((s, &b""[..]), |e| (&s[..e], &s[e + 1..]));
    let exponent = String::from_utf8_lossy(exponent);
    let mut exponent: i64 = exponent.trim_start_matches('+').parse().unwrap_or(0);
    let point = mantissa.iter().position(|c| *c == b'.');
    exponent += point.unwrap_or(mantissa.len()) as i64 - 1;
    let digits = mantissa.iter().copied().filter(|c| *c != b'.');
    let digits: Vec<u8> = digits.collect();
    let zeros = digits.iter().take_while(|c| **c == b'0').count();
    let end = digits.iter().rposition(|c| *c != b'0').map_or(0, |i| i + 1);
    if end == 0 {
        return out.extend_from_slice(b"0.0E0");
    }
    let digits = &digits[zeros..end];
    if negative {
        out.push(b'-');
    }
    out.extend_from_slice(&[digits[0], b'.']);
    out.extend_from_slice(if digits.len() > 1 { &digits[1..] } else { b"0" });
    out.extend_from_slice(format!("E{}", exponent - zeros as i64).as_bytes());
}

/// Reads a path as MariaDB does. Names stay as they are written.
pub fn parse_path(s: &[u8]) -> Result<Path, Fault> {
    let mut r = PathReader { s, at: 0 };
    r.mode()?;
    if r.at == s.len() {
        return r.ends();
    }
    if r.peek() != b'$' {
        return r.fail(0);
    }
    r.at += 1;
    let mut legs = vec![];
    while r.at < s.len() {
        if r.peek() == b'*' {
            if let Some(Leg::Members) = legs.last() {
                return r.fail(0);
            }
            r.at += 1;
            if r.peek() != b'*' {
                return r.fail(0);
            }
            r.at += 1;
            match r.peek() {
                b'*' => return r.fail(1),
                b'.' | b'[' => legs.push(Leg::Anywhere),
                _ => return r.fail(0),
            }
        }
        r.at += 1;
        legs.push(match s[r.at - 1] {
            b'.' => r.member()?,
            b'[' => r.cell()?,
            _ => {
                r.at -= 1;
                return r.fail(0);
            }
        });
    }
    Ok(Path { legs })
}

struct PathReader<'a> {
    s: &'a [u8],
    at: usize,
}

impl PathReader<'_> {
    fn fail<T>(&self, more: usize) -> Result<T, Fault> {
        Err(Fault {
            code: PATH_SYNTAX,
            at: self.at + more + 1,
        })
    }

    fn ends<T>(&self) -> Result<T, Fault> {
        Err(Fault {
            code: PATH_ENDS,
            at: self.s.len(),
        })
    }

    fn fail_or_end<T>(&self) -> Result<T, Fault> {
        match self.at == self.s.len() {
            true => self.ends(),
            false => self.fail(0),
        }
    }

    fn peek(&self) -> u8 {
        self.s.get(self.at).copied().unwrap_or(0)
    }

    fn space(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    /// Goes past a word if its first letter is there, and tells whether all of it is.
    fn word(&mut self, w: &[u8]) -> bool {
        w.iter().all(|c| {
            let is = self.peek() == *c;
            self.at += is as usize;
            is
        })
    }

    /// `lax` or `strict`, which make no difference.
    fn mode(&mut self) -> Result<(), Fault> {
        self.space();
        for mode in [&b"lax"[..], b"strict"] {
            let is = mode == b"lax" && self.peek() == b'l' || self.s[self.at..].starts_with(mode);
            if is {
                if !self.word(mode) || self.peek() != b' ' {
                    return self.fail_or_end();
                }
                self.space();
            }
        }
        Ok(())
    }

    fn member(&mut self) -> Result<Leg, Fault> {
        let from = self.at;
        match self.peek() {
            _ if self.at == self.s.len() => self.ends(),
            b'*' => {
                self.at += 1;
                Ok(Leg::Members)
            }
            b'"' => {
                self.at += 1;
                while self.peek() != b'"' {
                    if self.at >= self.s.len() {
                        return self.ends();
                    }
                    self.at += 1 + (self.peek() == b'\\') as usize;
                }
                self.at += 1;
                Ok(Leg::Member(self.s[from + 1..self.at - 1].into()))
            }
            b'.' | b'[' | b'\\' => self.fail(0),
            _ => {
                self.at += 1;
                while self.at < self.s.len() && !matches!(self.peek(), b'.' | b'[') {
                    if self.peek() == b'*' {
                        if self.s.get(self.at + 1) == Some(&b'*') {
                            break;
                        }
                        return self.fail(1);
                    }
                    self.at += 1;
                }
                if self.s[self.at - 1] == b'\\' && self.at == self.s.len() {
                    return self.ends();
                }
                Ok(Leg::Member(self.s[from..self.at].into()))
            }
        }
    }

    /// Digits. Nothing if there are none. Only the last 32 bits of the number count.
    fn digits(&mut self) -> Option<u32> {
        let from = self.at;
        while self.peek().is_ascii_digit() {
            self.at += 1;
        }
        let digits = &self.s[from..self.at];
        let add = |n: u32, c: &u8| n.wrapping_mul(10).wrapping_add((c - b'0').into());
        let n = digits.iter().fold(0, add);
        let n = if n > i32::MAX as u32 { u32::MAX } else { n }; // where nothing is
        (!digits.is_empty()).then_some(n)
    }

    /// The number of an element. Nothing if it is wrong.
    fn index(&mut self) -> Option<Cell> {
        let mut last = false;
        if self.peek() == b'l' {
            if !self.word(b"last") {
                return None;
            }
            last = true;
            if self.peek() != b'-' {
                return Some(Cell { n: 0, last });
            }
            self.at += 1;
        } else if self.peek() == b'-' {
            self.at += 1;
            let n = self.digits()?;
            return Some(Cell {
                n: n.saturating_sub(1),
                last: n > 0,
            });
        }
        if self.peek() == b'0' && self.s.get(self.at + 1).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
            return None;
        }
        self.digits().map(|n| Cell { n, last })
    }

    fn cell(&mut self) -> Result<Leg, Fault> {
        self.space();
        let mut leg = Leg::Cells;
        if self.peek() == b'*' {
            self.at += 1;
        } else {
            let from = self.index();
            if self.at == self.s.len() && self.s.ends_with(b"last") {
                return self.fail(0);
            }
            let Some(from) = from else {
                return self.fail_or_end();
            };
            leg = Leg::Cell(from);
            let before = self.at;
            self.space();
            if self.at > before && self.s[self.at..].starts_with(b"to") {
                self.at += 2;
                self.space();
                let to = match self.peek() {
                    b']' => Some(Cell { n: 0, last: false }),
                    _ => self.index(),
                };
                if self.at == self.s.len() && !self.s.ends_with(b"last") {
                    return self.ends();
                }
                match to.filter(|_| self.at < self.s.len()) {
                    Some(to) => leg = Leg::Range(from, to),
                    None => return self.fail(0),
                }
            }
        }
        self.space();
        if self.peek() != b']' {
            return self.fail_or_end();
        }
        self.at += 1;
        Ok(leg)
    }
}

/// Whether two keys are equal in the order of `collation`.
pub fn same_key(a: &[u8], b: &[u8], collation: fundb_collate::Collation) -> bool {
    fundb_collate::compare(a, b, collation) == Ordering::Equal
}
