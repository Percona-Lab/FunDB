//! Ranges of keys that a transaction relies on.

use crate::failure::Result;
use fundb_fdb as fdb;

#[derive(Clone, Copy, Debug)]
struct Span {
    from: u32,
    /// Where the begin of the range ends and its end begins.
    middle: u32,
    /// It is `middle` for a single key.
    to: u32,
    /// FoundationDB has noted it when it was read.
    noted: bool,
    /// Nothing was read of it yet.
    empty: bool,
}

/// A list of ranges and keys, in one piece of memory.
#[derive(Default, Debug)]
pub(crate) struct Spans {
    bytes: Vec<u8>,
    list: Vec<Span>,
}

impl Spans {
    /// Adds a key. `noted` tells that FoundationDB knows about it.
    pub fn add_key(&mut self, key: &[u8], noted: bool) {
        let from = self.bytes.len() as u32;
        self.bytes.extend_from_slice(key);
        let to = self.bytes.len() as u32;
        self.list.push(Span {
            from,
            middle: to,
            to,
            noted,
            empty: false,
        });
    }

    /// Adds a range of which nothing was read yet and returns its number.
    pub fn add_range(&mut self) -> usize {
        self.list.push(Span {
            from: 0,
            middle: 0,
            to: 0,
            noted: false,
            empty: true,
        });
        self.list.len() - 1
    }

    /// Tells what was read of a range so far.
    pub fn set_range(&mut self, i: usize, begin: &[u8], end: &[u8]) {
        let Some(s) = self.list.get_mut(i) else {
            return; // the statement has begun again
        };
        let size = begin.len() + end.len();
        if s.empty || ((s.to - s.from) as usize) < size {
            s.from = self.bytes.len() as u32;
            self.bytes.resize(self.bytes.len() + size + 16, 0);
        }
        let from = s.from as usize;
        self.bytes[from..from + begin.len()].copy_from_slice(begin);
        self.bytes[from + begin.len()..from + size].copy_from_slice(end);
        s.middle = s.from + begin.len() as u32;
        s.to = s.from + size as u32;
        s.empty = false;
    }

    /// Takes back that anything was read of a range.
    pub fn unset_range(&mut self, i: usize) {
        if let Some(s) = self.list.get_mut(i) {
            s.empty = true;
        }
    }

    /// The begin and the end of the ranges. The end of a single key is empty.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8], bool)> {
        self.list.iter().filter(|s| !s.empty).map(|s| {
            (
                &self.bytes[s.from as usize..s.middle as usize],
                &self.bytes[s.middle as usize..s.to as usize],
                s.noted,
            )
        })
    }

    pub fn is_empty(&self) -> bool {
        self.list.iter().all(|s| s.empty)
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.list.clear();
    }

    /// Takes the ranges of another list over, which is empty then.
    pub fn append(&mut self, other: &mut Spans) {
        if self.list.is_empty() {
            std::mem::swap(self, other);
            return;
        }
        let base = self.bytes.len() as u32;
        self.bytes.extend_from_slice(&other.bytes);
        self.list
            .extend(other.list.iter().filter(|s| !s.empty).map(|s| Span {
                from: s.from + base,
                middle: s.middle + base,
                to: s.to + base,
                ..*s
            }));
        other.clear();
    }

    pub fn memory(&self) -> usize {
        self.bytes.capacity() + self.list.capacity() * size_of::<Span>()
    }

    /// Has the commit of `t` fail if somebody changes them. `all` tells that FoundationDB has not
    /// noted any for this transaction.
    pub fn conflict(&self, t: &fdb::Transaction, all: bool) -> Result<()> {
        for (begin, end, noted) in self.iter() {
            if noted && !all {
                continue;
            }
            if end.is_empty() {
                t.add_read_conflict_key(begin)?;
            } else {
                t.add_read_conflict_range(begin, end)?;
            }
        }
        Ok(())
    }
}
