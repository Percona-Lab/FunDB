//! Makes documents.

use super::*;

/// Writes a document from left to right: the elements of an array or object between `open` and
/// `close`, the key of a member before its value.
#[derive(Default)]
pub struct Builder {
    out: Vec<u8>,
    keys: Vec<u8>,
    /// The values that are complete and not yet in an array or object.
    done: Vec<Part>,
    /// The key of the next value.
    key: (u32, u32),
    /// The ends of an array or object while it is closed.
    moved: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Part {
    key: (u32, u32),
    value: (u32, u32),
}

/// Where an array or object began.
pub struct Mark {
    done: usize,
    keys: usize,
    from: usize,
    key: (u32, u32),
}

fn range(of: (u32, u32)) -> std::ops::Range<usize> {
    of.0 as usize..of.1 as usize
}

impl Builder {
    pub fn clear(&mut self) {
        self.out.clear();
        self.keys.clear();
        self.done.clear();
    }

    /// The bytes that it has taken.
    pub fn size(&self) -> usize {
        self.out.capacity()
            + self.keys.capacity()
            + self.moved.capacity()
            + self.done.capacity() * size_of::<Part>()
    }

    /// The document.
    pub fn doc(&self) -> Doc<'_> {
        Doc(&self.out)
    }

    /// Ends the key that `write` appends.
    pub fn key_from(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        let from = self.keys.len() as u32;
        write(&mut self.keys);
        self.key = (from, self.keys.len() as u32);
    }

    pub fn key(&mut self, key: &[u8]) {
        self.key_from(|k| k.extend_from_slice(key));
    }

    /// A value of which `write` appends the bytes behind its type.
    pub(super) fn tagged(&mut self, tag: u8, write: impl FnOnce(&mut Vec<u8>)) {
        let from = self.out.len() as u32;
        self.out.push(tag);
        write(&mut self.out);
        self.done.push(Part {
            key: self.key,
            value: (from, self.out.len() as u32),
        });
    }

    pub fn null(&mut self) {
        self.tagged(NULL, |_| ());
    }

    pub fn bool(&mut self, b: bool) {
        self.tagged(if b { TRUE } else { FALSE }, |_| ());
    }

    pub fn int(&mut self, n: i64) {
        let unused = (n ^ n << 1).leading_zeros(); // the sign stays
        let size = if n == 0 { 0 } else { 8 - unused as usize / 8 };
        self.tagged(INT, |out| out.extend_from_slice(&n.to_le_bytes()[..size]));
    }

    pub fn uint(&mut self, n: u64) {
        let size = 8 - n.leading_zeros() as usize / 8;
        self.tagged(UINT, |out| out.extend_from_slice(&n.to_le_bytes()[..size]));
    }

    pub fn double(&mut self, f: f64) {
        self.tagged(DOUBLE, |out| out.extend_from_slice(&f.to_le_bytes()));
    }

    pub fn text(&mut self, s: &[u8]) {
        self.tagged(TEXT, |out| out.extend_from_slice(s));
    }

    pub(super) fn text_from(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        self.tagged(TEXT, write);
    }

    pub fn opaque(&mut self, typ: u8, s: &[u8]) {
        self.tagged(OPAQUE, |out| {
            out.push(typ);
            out.extend_from_slice(s);
        });
    }

    /// A time; `stamp`: of a TIMESTAMP.
    pub fn time(&mut self, v: &Value, stamp: bool) {
        let tag = match v.kind {
            Kind::Date => DATE,
            Kind::Time => TIME,
            _ if stamp => TIMESTAMP,
            _ => DATETIME,
        };
        self.tagged(tag, |out| out.extend_from_slice(&v.n.to_le_bytes()));
    }

    /// An SQL value with its type, and a text as a text. `binary` is the number of the type for
    /// bytes.
    pub fn value(&mut self, v: &Value, binary: u8, stamp: bool) {
        match v.kind {
            Kind::Null => self.null(),
            Kind::Int => self.int(v.as_int()),
            Kind::Uint => self.uint(v.n),
            Kind::Float => self.double(f64::from_bits(v.n)),
            Kind::Decimal => self.tagged(DECIMAL, |out| v.write_text(out)),
            Kind::Date | Kind::Datetime | Kind::Time => self.time(v, stamp),
            Kind::Bytes => self.opaque(binary, v.s),
            Kind::Json => self.add(Doc(v.s)),
            _ => self.text_from(|out| v.write_text(out)),
        }
    }

    /// Another document.
    pub fn add(&mut self, d: Doc) {
        match d.0 {
            [] => self.null(),
            [tag, rest @ ..] => self.tagged(*tag, |out| out.extend_from_slice(rest)),
        }
    }

    /// Begins an array or object.
    pub fn open(&mut self) -> Mark {
        Mark {
            done: self.done.len(),
            keys: self.keys.len(),
            from: self.out.len(),
            key: self.key,
        }
    }

    /// How many elements there are since `open`.
    pub fn count(&self, m: &Mark) -> usize {
        self.done.len() - m.done
    }

    /// Makes an array or object of everything since `open`. Of several members with the same key
    /// the last one counts. Returns false if it is nested too deeply.
    #[must_use]
    pub fn close(&mut self, m: Mark, object: bool) -> bool {
        let mut in_order = true;
        if object {
            let keys = &self.keys;
            let list = &mut self.done[m.done..];
            let order = |a: &Part, b: &Part| compare_keys(&keys[range(a.key)], &keys[range(b.key)]);
            in_order = list.is_sorted_by(|a, b| order(a, b).is_lt());
            if !in_order {
                list.sort_by(order);
                let mut kept = m.done;
                for i in m.done + 1..self.done.len() {
                    kept += order(&self.done[kept], &self.done[i]).is_ne() as usize;
                    self.done[kept] = self.done[i];
                }
                self.done.truncate(kept + 1);
            }
        }
        let list = &self.done[m.done..];
        let count = list.len();
        let size = |r: (u32, u32)| (r.1 - r.0) as usize;
        let values: usize = list.iter().map(|p| size(p.value)).sum();
        let keys: usize = match object {
            true => list.iter().map(|p| size(p.key)).sum(),
            false => 0,
        };
        let code = match values.max(keys).max(count) {
            0..=0xff => 0,
            0x100..=0xffff => 1,
            _ => 2,
        };
        let wide = 1 << code;
        let inner = list.iter().map(|p| Doc(&self.out[range(p.value)]).depth());
        let depth = inner.max().unwrap_or(0) + 1;
        // What comes before the values.
        let head = &mut self.moved;
        head.clear();
        head.push(code + if object { OBJECT } else { ARRAY });
        head.push(depth);
        let mut put = |n: usize| head.extend_from_slice(&n.to_le_bytes()[..wide]);
        put(count);
        let mut end = 0;
        for p in list.iter().filter(|_| object) {
            end += size(p.key);
            put(end);
        }
        end = 0;
        for p in list {
            end += size(p.value);
            put(end);
        }
        for p in list.iter().filter(|_| object) {
            head.extend_from_slice(&self.keys[range(p.key)]);
        }
        if in_order {
            let shift = head.len();
            self.out.resize(self.out.len() + shift, 0);
            self.out
                .copy_within(m.from..m.from + values, m.from + shift);
            self.out[m.from..m.from + shift].copy_from_slice(head);
        } else {
            for p in list {
                head.extend_from_slice(&self.out[range(p.value)]);
            }
            self.out.truncate(m.from);
            self.out.extend_from_slice(head);
        }
        self.done.truncate(m.done);
        self.keys.truncate(m.keys);
        self.key = m.key;
        self.done.push(Part {
            key: m.key,
            value: (m.from as u32, self.out.len() as u32),
        });
        depth <= MAX_DEPTH
    }

    /// Writes `d` with something else at the place that `legs` lead to, which has to be there and
    /// to have no wildcards: what `write` adds there, which can also be nothing.
    #[must_use]
    pub fn replace<'d>(
        &mut self,
        d: Doc<'d>,
        legs: &[Leg],
        write: &mut dyn FnMut(&mut Builder, Doc<'d>) -> bool,
    ) -> bool {
        let Some((leg, rest)) = legs.split_first() else {
            return write(self, d);
        };
        let place = match (leg, d.item()) {
            (Leg::Member(key), Item::Object(l)) => l.find(key).ok().map(|i| (l, i, true)),
            (Leg::Cell(c), Item::Array(l)) => Some((l, c.of(l.len()).unwrap_or(0), false)),
            (Leg::Cell(_), _) => return self.replace(d, rest, write),
            _ => None,
        };
        let Some((list, at, object)) = place else {
            self.add(d);
            return true;
        };
        let m = self.open();
        for i in 0..list.len() {
            if object {
                self.key(list.key(i));
            }
            if i != at {
                self.add(list.get(i));
            } else if !self.replace(list.get(i), rest, write) {
                return false;
            }
        }
        self.close(m, object)
    }
}
