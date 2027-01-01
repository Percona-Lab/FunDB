//! What a statement or a transaction writes, before it is committed.

use foldhash::fast::FixedState;
use hashbrown::HashTable;
use std::hash::BuildHasher;
use std::ops::Range;

/// A write of a key.
#[derive(Clone, Copy, Debug)]
struct Write {
    key: u32,
    key_end: u32,
    value: u32,
    /// Below `value` if the key is removed.
    value_end: u32,
    /// The write of the same key before, in a log.
    before: At,
}

/// A key, and what was written to it or nothing if it was removed.
pub(crate) type Written<'a> = (&'a [u8], Option<&'a [u8]>);

/// Where a log has a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct At {
    chunk: u32,
    write: u32,
}

const NOWHERE: At = At {
    chunk: u32::MAX,
    write: 0,
};

/// Writes of different keys, in one piece of memory.
#[derive(Default, Debug)]
pub(crate) struct Chunk {
    bytes: Vec<u8>,
    writes: Vec<Write>,
}

fn range(from: u32, to: u32) -> Range<usize> {
    from as usize..to as usize
}

#[inline]
fn hash(key: &[u8]) -> u64 {
    FixedState::with_seed(0).hash_one(key)
}

impl Chunk {
    fn key(&self, w: &Write) -> &[u8] {
        &self.bytes[range(w.key, w.key_end)]
    }

    fn value(&self, w: &Write) -> Option<&[u8]> {
        (w.value <= w.value_end).then(|| &self.bytes[range(w.value, w.value_end)])
    }

    /// The writes: a key, and its value or nothing if it is removed.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&[u8], Option<&[u8]>)> {
        self.writes.iter().map(|w| (self.key(w), self.value(w)))
    }

    pub fn len(&self) -> usize {
        self.writes.len()
    }

    /// The key of a write.
    pub fn key_of(&self, i: u32) -> &[u8] {
        self.key(&self.writes[i as usize])
    }

    fn memory(&self) -> usize {
        self.bytes.capacity() + self.writes.capacity() * size_of::<Write>()
    }

    fn put(&mut self, b: &[u8]) -> (u32, u32) {
        let from = self.bytes.len() as u32;
        self.bytes.extend_from_slice(b);
        (from, self.bytes.len() as u32)
    }
}

/// From how many writes on they are looked up by their hash.
const FEW: usize = 8;

/// The writes of a statement, of which each key has the last one.
#[derive(Default)]
pub(crate) struct Overlay {
    pub chunk: Chunk,
    index: HashTable<u32>,
}

impl Overlay {
    fn find(&self, key: &[u8]) -> Option<usize> {
        let c = &self.chunk;
        if c.writes.len() <= FEW {
            return c.writes.iter().position(|w| c.key(w) == key);
        }
        self.index
            .find(hash(key), |&i| c.key_of(i) == key)
            .map(|&i| i as usize)
    }

    /// Returns what was written to a key. `Some(None)` tells that it was removed.
    pub fn get(&self, key: &[u8]) -> Option<Option<&[u8]>> {
        let w = &self.chunk.writes[self.find(key)?];
        Some(self.chunk.value(w))
    }

    /// Notes a write, or that the key is removed, and returns its number.
    pub fn put(&mut self, key: &[u8], value: Option<&[u8]>) -> u32 {
        let found = self.find(key);
        let c = &mut self.chunk;
        let at = found.unwrap_or(c.writes.len());
        if found.is_none() {
            let (key, key_end) = c.put(key);
            c.writes.push(Write {
                key,
                key_end,
                value: 1,
                value_end: 0,
                before: NOWHERE,
            });
        }
        let (from, to) = value.map_or((1, 0), |v| c.put(v));
        (c.writes[at].value, c.writes[at].value_end) = (from, to);
        if found.is_none() && c.writes.len() > FEW {
            let first = if self.index.is_empty() { 0 } else { at };
            for i in first..c.writes.len() {
                let h = hash(c.key_of(i as u32));
                self.index
                    .insert_unique(h, i as u32, |&i| hash(c.key_of(i)));
            }
        }
        at as u32
    }

    pub fn clear(&mut self) {
        self.chunk.bytes.clear();
        self.chunk.writes.clear();
        self.index.clear();
    }

    /// Gives the writes away.
    pub fn take(&mut self) -> Chunk {
        self.index.clear();
        std::mem::take(&mut self.chunk)
    }

    pub fn memory(&self) -> usize {
        self.chunk.memory() + self.index.capacity() * 5
    }
}

/// The writes of a transaction, statement by statement.
#[derive(Default)]
pub(crate) struct Log {
    chunks: Vec<Chunk>,
    /// The last write of each key, if `looked_up`.
    last: HashTable<At>,
    memory: usize,
}

impl Log {
    fn at(&self, at: At) -> (&Chunk, &Write) {
        let c = &self.chunks[at.chunk as usize];
        (c, &c.writes[at.write as usize])
    }

    fn hash_at(chunks: &[Chunk], at: At) -> u64 {
        hash(chunks[at.chunk as usize].key_of(at.write))
    }

    /// Adds writes. `looked_up` tells that `get` and `undo` will be used.
    pub fn push(&mut self, chunk: Chunk, looked_up: bool) {
        self.memory += chunk.memory();
        let n = self.chunks.len();
        self.chunks.push(chunk);
        if !looked_up {
            return;
        }
        for i in 0..self.chunks[n].writes.len() {
            let at = At {
                chunk: n as u32,
                write: i as u32,
            };
            let chunks = &self.chunks;
            let key = chunks[n].key_of(at.write);
            let entry = self.last.entry(
                hash(key),
                |&o| chunks[o.chunk as usize].key_of(o.write) == key,
                |&o| Self::hash_at(chunks, o),
            );
            let before = match entry {
                hashbrown::hash_table::Entry::Occupied(mut o) => std::mem::replace(o.get_mut(), at),
                hashbrown::hash_table::Entry::Vacant(v) => {
                    v.insert(at);
                    NOWHERE
                }
            };
            self.chunks[n].writes[i].before = before;
        }
    }

    /// How many statements have written something.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn memory(&self) -> usize {
        self.memory + self.last.capacity() * (size_of::<At>() + 1)
    }

    pub fn chunk(&self, i: usize) -> &Chunk {
        &self.chunks[i]
    }

    /// All writes in their order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], Option<&[u8]>)> {
        self.chunks.iter().flat_map(Chunk::iter)
    }

    /// The last write of each key, if they are looked up.
    pub fn latest(&self) -> impl Iterator<Item = Written<'_>> {
        let all = self.last.iter().map(|&at| self.at(at));
        all.map(|(c, w)| (c.key(w), c.value(w)))
    }

    /// Returns the last write of a key. `Some(None)` tells that it was removed.
    pub fn get(&self, key: &[u8]) -> Option<Option<&[u8]>> {
        let found = self.last.find(hash(key), |&o| {
            self.chunks[o.chunk as usize].key_of(o.write) == key
        })?;
        let (c, w) = self.at(*found);
        Some(c.value(w))
    }

    /// Forgets all but the first `n` chunks. It calls `each` for every key that was written
    /// since then, with the last write before that, if there is one.
    pub fn undo(&mut self, n: usize, mut each: impl FnMut(&[u8], Option<Option<&[u8]>>)) {
        for i in (n..self.chunks.len()).rev() {
            for w in 0..self.chunks[i].writes.len() {
                let before = self.chunks[i].writes[w].before;
                let at = At {
                    chunk: i as u32,
                    write: w as u32,
                };
                let h = Self::hash_at(&self.chunks, at);
                if let Ok(mut o) = self.last.find_entry(h, |&o| o == at) {
                    if before == NOWHERE {
                        o.remove();
                    } else {
                        *o.get_mut() = before;
                    }
                }
                if before == NOWHERE || (before.chunk as usize) < n {
                    let earlier = (before != NOWHERE).then(|| {
                        let (c, w) = self.at(before);
                        c.value(w)
                    });
                    each(self.chunks[i].key_of(w as u32), earlier);
                }
            }
        }
        self.chunks.truncate(n);
        self.memory = self.chunks.iter().map(Chunk::memory).sum();
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
        self.last.clear();
        self.memory = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Compares logs with maps, over many random writes.
    #[test]
    fn undo() {
        let mut seed = 1u64;
        let mut below = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..200 {
            let (mut log, mut states) = (Log::default(), vec![BTreeMap::new()]);
            for _ in 0..below(20) {
                let (mut o, mut now) = (Overlay::default(), states[states.len() - 1].clone());
                for _ in 0..below(40) {
                    let key = format!("k{}", below(30)).into_bytes();
                    let value = (below(3) > 0).then(|| vec![b'v'; below(20) as usize]);
                    o.put(&key, value.as_deref());
                    assert_eq!(o.get(&key), Some(value.as_deref()));
                    now.insert(key, value);
                }
                assert_eq!(o.get(b"none"), None);
                log.push(o.take(), true);
                states.push(now);
                if below(3) == 0 {
                    let n = below(states.len() as u64) as usize;
                    let mut last = states[states.len() - 1].clone();
                    states.truncate(n + 1);
                    log.undo(n, |k, before| {
                        match before {
                            Some(v) => last.insert(k.to_vec(), v.map(<[u8]>::to_vec)),
                            None => last.remove(k),
                        };
                    });
                    assert_eq!(&last, &states[n]);
                }
                for k in 0..30 {
                    let key = format!("k{k}").into_bytes();
                    let want = states[states.len() - 1].get(&key).map(|v| v.as_deref());
                    assert_eq!(log.get(&key), want);
                }
            }
        }
    }
}
