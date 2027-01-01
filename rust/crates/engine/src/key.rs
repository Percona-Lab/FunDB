//! Values as bytes that sort and compare like the values: for groups, joins and sorts.
//!
//! Two values of one type are equal if their bytes are, and the order of the bytes is that of the
//! values, NULL first. Values of different types have to be converted before.

use crate::program::Operand;
use fundb_store::keys::put_value;
use fundb_store::{Kind, OwnedValue, Value};

/// Appends the key of a value.
#[inline]
pub fn append(key: &mut Vec<u8>, v: &Value) {
    if v.kind == Kind::Float {
        // There is no negative zero.
        let v = Value::number_of(Kind::Float, 0, (f64::from_bits(v.n) + 0.0).to_bits());
        return put_value(key, &v, 0);
    }
    put_value(key, v, 0);
}

/// Appends the key of a value, whose order is turned around if it is to descend.
pub fn append_ordered(key: &mut Vec<u8>, v: &Value, descends: bool) {
    let at = key.len();
    append(key, v);
    if descends {
        for b in &mut key[at..] {
            *b = !*b;
        }
    }
}

/// Appends the keys of some operands. It returns false if one of them is NULL.
#[inline]
pub fn append_all<'v>(
    key: &mut Vec<u8>,
    of: &'v [Operand],
    params: &'v [OwnedValue],
    row: &[Value<'v>],
) -> bool {
    let mut complete = true;
    for o in of {
        let v = o.value(params, row);
        complete &= !v.is_null();
        append(key, &v);
    }
    complete
}

pub fn hash(key: &[u8]) -> u64 {
    use std::hash::BuildHasher;
    foldhash::fast::FixedState::default().hash_one(key)
}

/// Keys one after the other, found by their numbers.
#[derive(Default)]
pub struct Keys {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Keys {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    #[inline]
    pub fn get(&self, i: u32) -> &[u8] {
        let i = i as usize;
        let from = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.bytes[from..self.ends[i]]
    }

    pub fn push(&mut self, key: &[u8]) {
        self.bytes.extend_from_slice(key);
        self.ends.push(self.bytes.len());
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.ends.clear();
    }

    pub fn size(&self) -> usize {
        self.bytes.capacity() + self.ends.capacity() * size_of::<usize>()
    }
}

/// Finds the numbers of keys.
#[derive(Default)]
pub struct Index {
    pub keys: Keys,
    table: hashbrown::HashTable<(u32, u32)>,
}

impl Index {
    /// The number of a key, and whether it is new. New ones count up from 0.
    #[inline]
    pub fn number(&mut self, key: &[u8]) -> (u32, bool) {
        let h = hash(key);
        let keys = &self.keys;
        let same = |(part, i): &(u32, u32)| *part == h as u32 && keys.get(*i) == key;
        match self.table.entry(h, same, |(_, i)| hash(keys.get(*i))) {
            hashbrown::hash_table::Entry::Occupied(e) => (e.get().1, false),
            hashbrown::hash_table::Entry::Vacant(e) => {
                let i = self.keys.len() as u32;
                e.insert((h as u32, i));
                self.keys.push(key);
                (i, true)
            }
        }
    }

    #[inline]
    pub fn find(&self, key: &[u8]) -> Option<u32> {
        let h = hash(key);
        let same = |(part, i): &(u32, u32)| *part == h as u32 && self.keys.get(*i) == key;
        self.table.find(h, same).map(|e| e.1)
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.table.clear();
    }

    pub fn size(&self) -> usize {
        self.keys.size() + self.table.capacity() * 9
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fundb_collate::Collation;
    use fundb_store::Value;

    fn key(v: &Value, down: bool) -> Vec<u8> {
        let mut k = vec![];
        append_ordered(&mut k, v, down);
        k
    }

    #[test]
    fn keys_are_in_order() {
        let text = |s: &'static str| Value::string(s.as_bytes()).collated(Collation::IgnoreCasePad);
        let lists: [Vec<Value>; 3] = [
            vec![
                Value::NULL,
                Value::int(i64::MIN),
                Value::int(-1),
                Value::int(0),
                Value::uint(1),
                Value::int(300),
                Value::uint(u64::MAX),
            ],
            vec![
                Value::NULL,
                Value::float(-1e300),
                Value::float(-0.5),
                Value::float(0.0),
                Value::float(1e-9),
                Value::float(f64::MAX),
            ],
            vec![
                Value::NULL,
                text(""),
                text("a"),
                text("a b"),
                text("ab"),
                text("B"),
                text("ba"),
            ],
        ];
        for list in lists {
            for (i, a) in list.iter().enumerate() {
                for (j, b) in list.iter().enumerate() {
                    assert_eq!(key(a, false).cmp(&key(b, false)), i.cmp(&j), "{a:?} {b:?}");
                    assert_eq!(key(a, true).cmp(&key(b, true)), j.cmp(&i), "{a:?} {b:?}");
                }
            }
        }
        assert_eq!(
            key(&Value::float(-0.0), false),
            key(&Value::float(0.0), false)
        );
        assert_eq!(key(&text("STRASSE "), false), key(&text("straße"), false));
    }

    #[test]
    fn numbers_keys() {
        let mut ix = Index::default();
        for round in 0..2 {
            for i in 0..1000u32 {
                assert_eq!(ix.number(&i.to_le_bytes()), (i, round == 0));
            }
        }
        assert_eq!(ix.find(&5u32.to_le_bytes()), Some(5));
        assert_eq!(ix.find(b"x"), None);
        assert!(ix.size() > 4000);
    }
}
