//! Compression of single values, with or without a dictionary.
//!
//! Each thread has one context for each method, and each dictionary what was made of it once.
//! Nothing else is kept, so that memory does not depend on how many values there are.

use crate::catalog::{self, Compression, Method};
use crate::{Arena, Error, lz4};
use flate2::{Compress, Decompress, FlushCompress, FlushDecompress, Status};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use zstd_safe::{CCtx, CDict, CParameter, DCtx, DDict, DParameter, FrameFormat};

const CORRUPT: Error = Error::Corrupt("compressed value");

/// Settings for values that are being compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packing {
    /// Longer values are compressed.
    pub threshold: usize,
    /// The level, 0 for not at all.
    pub zlib: u8,
    pub zstd: u8,
}

impl Default for Packing {
    fn default() -> Self {
        Packing {
            threshold: 96,
            zlib: 6,
            zstd: 3,
        }
    }
}

/// How many bytes of a dictionary zlib can use.
pub const LONGEST_DICTIONARY: usize = 32506;

/// The size of the largest values that zstd compresses with a dictionary. Text of a few KB
/// makes no difference to larger ones.
const LARGEST_WITH_DICTIONARY: usize = 8 * (LONGEST_DICTIONARY + 262);

/// A context of zstd that has more memory than this is not kept. The highest levels need tens
/// of MB for long values.
const KEPT: usize = 8 << 20;

/// A dictionary that is ready for use.
pub struct Dictionary {
    pub id: i64,
    data: Vec<u8>,
    lz4: OnceLock<lz4::Prepared>,
    /// For the level that was used last.
    compressing: Mutex<Option<(u8, Arc<CDict<'static>>)>>,
    decompressing: OnceLock<DDict<'static>>,
}

impl std::fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Dictionary({}, {} bytes)", self.id, self.data.len())
    }
}

impl Dictionary {
    pub fn new(def: &catalog::Dictionary) -> Dictionary {
        Dictionary {
            id: def.id,
            data: def.data.0.clone(),
            lz4: OnceLock::new(),
            compressing: Mutex::new(None),
            decompressing: OnceLock::new(),
        }
    }

    /// At most the last `n` bytes of it.
    fn end(&self, n: usize) -> &[u8] {
        &self.data[self.data.len().saturating_sub(n)..]
    }

    fn for_zstd(&self, level: u8) -> Option<Arc<CDict<'static>>> {
        let mut kept = self.compressing.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((of, c)) = &*kept
            && *of == level
        {
            return Some(c.clone());
        }
        let made = Arc::new(CDict::try_create(&self.data, level as i32)?);
        *kept = Some((level, made.clone()));
        Some(made)
    }

    /// Whether the data can serve as a dictionary for zstd, which has a format of its own for
    /// trained ones.
    pub fn usable(&self) -> bool {
        const TRAINED: &[u8] = &[0x37, 0xa4, 0x30, 0xec];
        let trained = self.data.starts_with(TRAINED);
        !trained
            || zstd_safe::get_dict_id_from_dict(&self.data).is_some()
                && DDict::try_create(&self.data).is_some()
                && self.for_zstd(3).is_some()
    }
}

/// The dictionaries of an instance.
#[derive(Debug, Default, Clone)]
pub struct Dictionaries(Vec<Arc<Dictionary>>);

impl Dictionaries {
    /// Makes them ready. Those that `before` has stay the same, as they never change.
    pub fn new<'a>(
        defs: impl IntoIterator<Item = &'a catalog::Dictionary>,
        before: &Dictionaries,
    ) -> Dictionaries {
        let same = |def: &catalog::Dictionary| {
            before
                .0
                .iter()
                .find(|x| x.id == def.id && x.data == def.data.0)
                .cloned()
        };
        Dictionaries(
            defs.into_iter()
                .map(|def| same(def).unwrap_or_else(|| Arc::new(Dictionary::new(def))))
                .collect(),
        )
    }

    /// Finds one by its id, or nothing for 0.
    pub fn get(&self, id: i64) -> Result<Option<&Dictionary>, Error> {
        if id == 0 {
            return Ok(None);
        }
        self.0
            .iter()
            .find(|x| x.id == id)
            .map(|x| Some(&**x))
            .ok_or(Error::Corrupt("compression dictionary"))
    }
}

/// What a thread needs for compressing.
#[derive(Default)]
struct Tools {
    deflate: Option<(u8, Compress)>,
    inflate: Option<Decompress>,
    places: Option<Box<lz4::Places>>,
    zstd: Option<CCtx<'static>>,
    unzstd: Option<DCtx<'static>>,
}

thread_local! {
    static TOOLS: RefCell<Tools> = RefCell::default();
}

/// Appends `s` to `out`, compressed, if it is long enough. Returns whether it has.
pub fn pack(
    how: &Compression,
    s: &[u8],
    p: &Packing,
    dictionaries: &Dictionaries,
    out: &mut Vec<u8>,
) -> Result<bool, Error> {
    if s.len() <= p.threshold || how.method == Method::Zlib && p.zlib == 0 {
        return Ok(false);
    }
    let with = dictionaries.get(how.dictionary)?;
    let from = out.len();
    let packed = TOOLS.with_borrow_mut(|t| match how.method {
        Method::Zlib => t.deflate(s, p.zlib.min(9), with, out),
        Method::Lz4 => t.lz4(s, with, out),
        Method::Zstd => t.zstd(s, p.zstd.clamp(1, 22), with, out),
    });
    let after = if packed {
        (out.len() - from).min(s.len())
    } else {
        s.len()
    };
    count(0, [1, s.len() as u64, after as u64]);
    Ok(packed)
}

/// Returns the value of `size` bytes that was compressed by a method.
pub fn unpack<'a>(
    method: u8,
    small: &[u8],
    size: usize,
    with: Option<&Dictionary>,
    arena: &'a Arena,
) -> Result<&'a [u8], Error> {
    let out = arena.zeroed(size)?;
    let done = TOOLS.with_borrow_mut(|t| match Method::from_number(method)? {
        Method::Zlib => t.inflate(small, with, out).then_some(size),
        Method::Lz4 => match with {
            Some(d) => {
                lz4_flex::block::decompress_into_with_dict(small, out, d.end(lz4::WINDOW)).ok()
            }
            None => lz4_flex::block::decompress_into(small, out).ok(),
        },
        Method::Zstd => t.unzstd(small, with, out),
    });
    if done != Some(size) {
        return Err(CORRUPT);
    }
    count(3, [1, size as u64, 0]);
    Ok(out)
}

impl Tools {
    fn deflate(
        &mut self,
        s: &[u8],
        level: u8,
        with: Option<&Dictionary>,
        out: &mut Vec<u8>,
    ) -> bool {
        if self.deflate.as_ref().is_none_or(|(of, _)| *of != level) {
            self.deflate = Some((
                level,
                Compress::new(flate2::Compression::new(level as u32), false),
            ));
        }
        let Some((_, c)) = &mut self.deflate else {
            return false;
        };
        c.reset();
        if let Some(d) = with
            && c.set_dictionary(d.end(LONGEST_DICTIONARY)).is_err()
        {
            return false;
        }
        // What does not get smaller is not worth it.
        out.reserve(s.len());
        let before = out.len();
        let end = c.compress_vec(s, out, FlushCompress::Finish);
        matches!(end, Ok(Status::StreamEnd)) && out.len() - before < s.len()
    }

    fn inflate(&mut self, small: &[u8], with: Option<&Dictionary>, out: &mut [u8]) -> bool {
        let d = self.inflate.get_or_insert_with(|| Decompress::new(false));
        d.reset(false);
        if let Some(x) = with
            && d.set_dictionary(x.end(LONGEST_DICTIONARY)).is_err()
        {
            return false;
        }
        d.decompress(small, out, FlushDecompress::Finish).is_ok()
            && d.total_out() == out.len() as u64
    }

    fn lz4(&mut self, s: &[u8], with: Option<&Dictionary>, out: &mut Vec<u8>) -> bool {
        let places = self.places.get_or_insert_with(lz4::no_places);
        match with {
            Some(d) => {
                let text = d.end(lz4::WINDOW);
                d.lz4
                    .get_or_init(|| lz4::Prepared::new(text))
                    .compress(text, s, places, out);
            }
            None => lz4::compress_alone(s, places, out),
        }
        true
    }

    fn zstd(&mut self, s: &[u8], level: u8, with: Option<&Dictionary>, out: &mut Vec<u8>) -> bool {
        let c = self.zstd.get_or_insert_with(CCtx::create);
        let prepared = with
            .filter(|_| s.len() <= LARGEST_WITH_DICTIONARY)
            .map(|d| d.for_zstd(level));
        // Each step fails only without memory; the value is then stored as it is.
        let mut compress = || {
            c.reset(zstd_safe::ResetDirective::SessionAndParameters)
                .ok()?;
            // The 4 bytes that say that it is of zstd, and the number of the dictionary, are left out.
            c.set_parameter(CParameter::Format(FrameFormat::Magicless))
                .ok()?;
            c.set_parameter(CParameter::DictIdFlag(false)).ok()?;
            c.set_parameter(CParameter::CompressionLevel(level as i32))
                .ok()?;
            let from = out.len();
            out.resize(from + zstd_safe::compress_bound(s.len()), 0);
            let n = match &prepared {
                Some(d) => {
                    c.ref_cdict(d.as_deref()?).ok()?;
                    let n = c.compress2(&mut out[from..], s);
                    c.disable_dictionary().ok()?;
                    n
                }
                None => c.compress2(&mut out[from..], s),
            };
            out.truncate(from + n.ok()?);
            Some(())
        };
        let done = compress().is_some();
        if c.sizeof() > KEPT {
            self.zstd = None;
        }
        done
    }

    fn unzstd(&mut self, small: &[u8], with: Option<&Dictionary>, out: &mut [u8]) -> Option<usize> {
        let d = self.unzstd.get_or_insert_with(DCtx::create);
        d.reset(zstd_safe::ResetDirective::SessionAndParameters)
            .ok()?;
        d.set_parameter(DParameter::Format(FrameFormat::Magicless))
            .ok()?;
        match with.filter(|_| out.len() <= LARGEST_WITH_DICTIONARY) {
            Some(x) => {
                let prepared = match x.decompressing.get() {
                    Some(p) => p,
                    None => {
                        let made = DDict::try_create(&x.data)?;
                        x.decompressing.get_or_init(|| made)
                    }
                };
                d.decompress_using_ddict(out, small, prepared).ok()
            }
            None => d.decompress(out, small).ok(),
        }
    }
}

/// Compresses a definition and appends it to `out`.
pub(crate) fn deflate_all(s: &[u8], out: Vec<u8>) -> Vec<u8> {
    use std::io::Write;
    let mut w = flate2::write::DeflateEncoder::new(out, flate2::Compression::default());
    // Writing to a vector does not fail.
    let _ = w.write_all(s);
    w.finish().unwrap_or_default()
}

/// The reverse, for at most `most` bytes.
pub(crate) fn inflate_all(s: &[u8], most: usize) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let mut out = vec![];
    let r = flate2::read::DeflateDecoder::new(s)
        .take(most as u64 + 1)
        .read_to_end(&mut out);
    if r.is_err() || out.len() > most {
        Err(Error::Corrupt("definition"))
    } else {
        Ok(out)
    }
}

/// What compressed columns did on this server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackingStats {
    /// Values, and bytes before and after.
    pub packed: u64,
    pub packed_from: u64,
    pub packed_to: u64,
    pub unpacked: u64,
    pub unpacked_to: u64,
}

/// Counters for some of the threads, which count at the same time.
#[repr(align(128))]
struct Counters([AtomicU64; 6]);

static COUNTERS: [Counters; 16] = [const { Counters([const { AtomicU64::new(0) }; 6]) }; 16];

fn count(first: usize, n: [u64; 3]) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static MINE: usize = NEXT.fetch_add(1, Ordering::Relaxed) % COUNTERS.len();
    }
    let c = &COUNTERS[MINE.with(|m| *m)].0;
    for (c, n) in c[first..].iter().zip(n) {
        c.fetch_add(n, Ordering::Relaxed);
    }
}

/// Returns the numbers since the start.
pub fn packing_counts() -> PackingStats {
    let sum = |i: usize| {
        COUNTERS
            .iter()
            .map(|c| c.0[i].load(Ordering::Relaxed))
            .sum()
    };
    PackingStats {
        packed: sum(0),
        packed_from: sum(1),
        packed_to: sum(2),
        unpacked: sum(3),
        unpacked_to: sum(4),
    }
}
