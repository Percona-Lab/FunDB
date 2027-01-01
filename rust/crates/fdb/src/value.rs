//! Results that borrow the memory of the C library.

use std::{fmt, ops::Deref, sync::Arc};

use crate::{
    error::{Result, check},
    ffi::{self, RawKey, RawKeyValue},
    meter::Charge,
    wait::RawFuture,
};

/// A key or value.
///
/// One that was read is in the memory of the C library, together with the packet in which it came. So
/// whoever needs it for long should copy it with `to_vec`.
pub struct Value {
    ptr: *const u8,
    len: usize,
    _owner: Owner,
}

/// What keeps the bytes of a value where they are.
enum Owner {
    Nobody,
    Library(#[allow(dead_code)] RawFuture, #[allow(dead_code)] Charge),
    Shared(#[allow(dead_code)] Arc<[u8]>),
    Own(#[allow(dead_code)] Vec<u8>),
}

// SAFETY: the bytes do not change, and their owner can be used and dropped by any thread.
unsafe impl Send for Value {}
// SAFETY: likewise.
unsafe impl Sync for Value {}

impl Value {
    /// Returns what is left without the first n bytes.
    pub(crate) fn skip(mut self, n: usize) -> Value {
        let n = n.min(self.len);
        // SAFETY: n is at most the length.
        self.ptr = unsafe { self.ptr.add(n) };
        self.len -= n;
        self
    }
}

impl Deref for Value {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: the owner keeps len bytes at ptr, which is not null.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl AsRef<[u8]> for Value {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Value {
        Value {
            ptr: v.as_ptr(),
            len: v.len(),
            _owner: Owner::Own(v),
        }
    }
}

impl From<Arc<[u8]>> for Value {
    fn from(v: Arc<[u8]>) -> Value {
        Value {
            ptr: v.as_ptr(),
            len: v.len(),
            _owner: Owner::Shared(v),
        }
    }
}

impl<T: AsRef<[u8]> + ?Sized> PartialEq<T> for Value {
    fn eq(&self, other: &T) -> bool {
        **self == *other.as_ref()
    }
}

impl Eq for Value {}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{}\"", self.escape_ascii())
    }
}

/// Returns n bytes at ptr, which may be null if there are none.
///
/// # Safety
///
/// The bytes stay there unchanged for `'a`.
unsafe fn bytes<'a>(ptr: *const u8, n: i32) -> &'a [u8] {
    if n <= 0 || ptr.is_null() {
        return &[];
    }
    // SAFETY: as the caller says.
    unsafe { std::slice::from_raw_parts(ptr, n as usize) }
}

/// A type of result.
pub(crate) trait Take: Sized {
    /// Takes it out of a finished request. The charge is for what was expected.
    fn take(f: RawFuture, charge: Charge) -> Result<Self>;

    /// How many bytes of data it has.
    fn size(&self) -> usize {
        0
    }
}

impl Take for () {
    fn take(f: RawFuture, _: Charge) -> Result<()> {
        // SAFETY: the result exists.
        check(unsafe { ffi::fdb_future_get_error(f.as_ptr()) })
    }
}

impl Take for i64 {
    fn take(f: RawFuture, _: Charge) -> Result<i64> {
        let mut n = 0;
        // SAFETY: the result exists.
        check(unsafe { ffi::fdb_future_get_int64(f.as_ptr(), &mut n) })?;
        Ok(n)
    }
}

impl Take for Option<Value> {
    fn take(f: RawFuture, mut charge: Charge) -> Result<Option<Value>> {
        let (mut present, mut ptr, mut n) = (0, std::ptr::null(), 0);
        // SAFETY: the result exists.
        check(unsafe { ffi::fdb_future_get_value(f.as_ptr(), &mut present, &mut ptr, &mut n) })?;
        if present == 0 {
            return Ok(None);
        }
        // SAFETY: the bytes are there until f is dropped, which the value owns.
        let b = unsafe { bytes(ptr, n) };
        charge.resize(b.len() as i64)?;
        let owner = if b.is_empty() {
            Owner::Nobody
        } else {
            Owner::Library(f, charge)
        };
        Ok(Some(Value {
            ptr: b.as_ptr(),
            len: b.len(),
            _owner: owner,
        }))
    }

    fn size(&self) -> usize {
        self.as_ref().map_or(0, |v| v.len)
    }
}

impl Take for Vec<Vec<u8>> {
    fn take(f: RawFuture, _: Charge) -> Result<Vec<Vec<u8>>> {
        let (mut first, mut n) = (std::ptr::null::<RawKey>(), 0);
        // SAFETY: the result exists.
        check(unsafe { ffi::fdb_future_get_key_array(f.as_ptr(), &mut first, &mut n) })?;
        // SAFETY: there are n keys, until f is dropped.
        Ok((0..n.max(0) as usize)
            .map(|i| unsafe {
                let k = first.add(i).read_unaligned();
                bytes(k.key, k.key_length).to_vec()
            })
            .collect())
    }

    fn size(&self) -> usize {
        self.iter().map(Vec::len).sum()
    }
}

/// A key and its value in a [`Batch`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct KeyValue<'a> {
    pub key: &'a [u8],
    pub value: &'a [u8],
}

impl fmt::Debug for KeyValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "\"{}\": \"{}\"",
            self.key.escape_ascii(),
            self.value.escape_ascii()
        )
    }
}

/// Keys and values of a range that came together.
pub struct Batch {
    rows: *const RawKeyValue,
    len: usize,
    more: bool,
    size: usize,
    _owner: Rows,
}

enum Rows {
    Nobody,
    Library(#[allow(dead_code)] RawFuture, #[allow(dead_code)] Charge),
    Own(
        #[allow(dead_code)] Vec<RawKeyValue>,
        #[allow(dead_code)] Vec<u8>,
        #[allow(dead_code)] Charge,
    ),
}

// SAFETY: as for Value.
unsafe impl Send for Batch {}
// SAFETY: likewise.
unsafe impl Sync for Batch {}

impl Default for Batch {
    fn default() -> Batch {
        Batch {
            rows: std::ptr::null(),
            len: 0,
            more: false,
            size: 0,
            _owner: Rows::Nobody,
        }
    }
}

impl Batch {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// How many bytes the keys and values have that came with this batch.
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn get(&self, i: usize) -> Option<KeyValue<'_>> {
        if i >= self.len {
            return None;
        }
        // SAFETY: there are len rows, and the owner keeps them and their bytes.
        unsafe {
            let r = self.rows.add(i).read_unaligned();
            Some(KeyValue {
                key: bytes(r.key, r.key_length),
                value: bytes(r.value, r.value_length),
            })
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = KeyValue<'_>> + ExactSizeIterator {
        // SAFETY: as in get.
        (0..self.len).map(|i| unsafe {
            let r = self.rows.add(i).read_unaligned();
            KeyValue {
                key: bytes(r.key, r.key_length),
                value: bytes(r.value, r.value_length),
            }
        })
    }

    /// Whether there are more keys after these.
    pub(crate) fn more(&self) -> bool {
        self.more
    }

    /// Returns what is left without the first n rows.
    pub(crate) fn skip(mut self, n: usize) -> Batch {
        let n = n.min(self.len);
        if n > 0 {
            // SAFETY: n is at most the number of rows.
            self.rows = unsafe { self.rows.add(n) };
            self.len -= n;
        }
        self
    }
}

impl fmt::Debug for Batch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Take for Batch {
    fn take(f: RawFuture, mut charge: Charge) -> Result<Batch> {
        let (mut rows, mut n, mut more) = (std::ptr::null(), 0, 0);
        // SAFETY: the result exists.
        check(unsafe {
            ffi::fdb_future_get_keyvalue_array(f.as_ptr(), &mut rows, &mut n, &mut more)
        })?;
        let mut b = Batch {
            rows,
            len: n.max(0) as usize,
            more: more != 0,
            size: 0,
            _owner: Rows::Nobody,
        };
        if b.len == 0 {
            return Ok(b);
        }
        b.size = b.iter().map(|r| r.key.len() + r.value.len()).sum();
        charge.resize((b.size + b.len * size_of::<RawKeyValue>()) as i64)?;
        b._owner = Rows::Library(f, charge);
        Ok(b)
    }

    fn size(&self) -> usize {
        self.size
    }
}

/// Makes a batch of rows that do not come from one answer.
#[derive(Default)]
pub(crate) struct Builder {
    rows: Vec<(u32, u32)>, // lengths of keys and values
    bytes: Vec<u8>,
}

impl Builder {
    /// Adds a row whose key consists of two parts.
    pub(crate) fn push(&mut self, prefix: &[u8], rest: &[u8], value: &[u8]) {
        // FoundationDB has none that are longer than 100,000 bytes.
        self.rows
            .push(((prefix.len() + rest.len()) as u32, value.len() as u32));
        self.bytes.extend_from_slice(prefix);
        self.bytes.extend_from_slice(rest);
        self.bytes.extend_from_slice(value);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn size(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn finish(&mut self, charge: impl FnOnce(i64) -> Result<Charge>) -> Result<Batch> {
        let (rows, bytes) = (
            std::mem::take(&mut self.rows),
            std::mem::take(&mut self.bytes),
        );
        let charge = charge((bytes.capacity() + rows.len() * size_of::<RawKeyValue>()) as i64)?;
        let mut left = &bytes[..];
        let rows: Vec<RawKeyValue> = rows
            .iter()
            .map(|&(k, v)| {
                let (key, rest) = left.split_at(k as usize);
                let (value, rest) = rest.split_at(v as usize);
                left = rest;
                RawKeyValue {
                    key: key.as_ptr(),
                    key_length: k as i32,
                    value: value.as_ptr(),
                    value_length: v as i32,
                }
            })
            .collect();
        // Moving the vectors into the batch does not move what they point to.
        Ok(Batch {
            rows: rows.as_ptr(),
            len: rows.len(),
            more: false,
            size: bytes.len(),
            _owner: Rows::Own(rows, bytes, charge),
        })
    }
}

/// All batches of a range.
#[derive(Debug, Default)]
pub struct Collected(pub(crate) Vec<Batch>);

impl Collected {
    pub fn len(&self) -> usize {
        self.0.iter().map(Batch::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Batch::is_empty)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = KeyValue<'_>> {
        self.0.iter().flat_map(Batch::iter)
    }

    pub fn batches(self) -> Vec<Batch> {
        self.0
    }
}

/// Returns what a history stores for a value, `None` if there was none.
pub fn old_value(v: Option<&[u8]>) -> Vec<u8> {
    match v {
        None => Vec::new(),
        Some(v) if v.first().is_none_or(|b| *b == 0) => [&[0], v].concat(),
        Some(v) => v.to_vec(),
    }
}

/// Is the reverse of [`old_value`].
pub fn from_old_value(v: &[u8]) -> Option<&[u8]> {
    match v.first() {
        None => None,
        Some(0) => Some(&v[1..]),
        Some(_) => Some(v),
    }
}

/// Is [`from_old_value`] for a value that was read.
pub(crate) fn present_value(v: Value) -> Option<Value> {
    match v.first() {
        None => None,
        Some(0) => Some(v.skip(1)),
        Some(_) => Some(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let long = vec![7; 1000];
        for v in [
            None,
            Some(&b""[..]),
            Some(b"\0"),
            Some(b"\0x"),
            Some(b"abc"),
            Some(&long),
        ] {
            let stored = old_value(v);
            assert_eq!(from_old_value(&stored), v);
            assert_eq!(present_value(stored.into()).as_deref(), v);
        }
        assert_eq!(Value::from(Arc::<[u8]>::from(&b"abc"[..])).skip(1), b"bc");
        assert_eq!(Value::from(b"abc".to_vec()).skip(5), b"");
    }

    #[test]
    fn built() {
        let mut b = Builder::default();
        b.push(b"ab", b"c", b"1");
        b.push(b"", b"", b"");
        b.push(b"x", b"", &[9; 500]);
        let size = b.size();
        let b = b.finish(|_| Ok(Charge::NONE)).unwrap();
        assert_eq!((b.len(), b.size()), (3, size));
        let moved = Box::new(b);
        assert_eq!(
            moved.get(0),
            Some(KeyValue {
                key: b"abc",
                value: b"1"
            })
        );
        assert_eq!(
            moved
                .iter()
                .rev()
                .map(|r| r.value.len())
                .collect::<Vec<_>>(),
            [500, 0, 1]
        );
        let rest = moved.skip(1);
        assert_eq!(
            (rest.len(), rest.get(1).unwrap().key, rest.get(2)),
            (2, &b"x"[..], None)
        );
        assert!(rest.skip(7).is_empty());
    }
}
