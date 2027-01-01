//! Compression. Packets are put into frames, which need not begin and end where packets do.

use crate::input::{Fault, Input};
use flate2::{Compress, Decompress, FlushCompress, FlushDecompress, Status};
use std::cell::RefCell;
use std::io;
use zstd_safe::{CCtx, DCtx};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Zlib,
    Zstd { level: i32 },
}

/// The compression of one connection.
pub struct Compression {
    pub method: Method,
    /// Frames that have arrived.
    pub input: Input,
    /// The number of the next frame.
    pub seq: u8,
}

const HEADER: usize = 7;
/// Shorter contents are sent as they are, as MySQL does.
const SHORTEST: usize = 50;
/// The longest contents of a frame. Some clients expect a packet in no more than two frames.
const LONGEST: usize = 0xff_ffff;

/// The highest level of zstd that is used. A frame of 16 MB takes 11 MB of memory with it, and
/// 270 MB with the highest level that clients can ask for.
const HIGHEST_LEVEL: i32 = 9;
/// How large the memory of zstd may be that a thread keeps. Frames of 16 KB need less.
const KEPT: usize = 1 << 20;

/// What the libraries need to work. It is large, so that a thread has it, not a connection.
struct Tools {
    zlib: (Compress, Decompress),
    zstd: (CCtx<'static>, DCtx<'static>),
}

thread_local! {
    static TOOLS: RefCell<Option<Box<Tools>>> = const { RefCell::new(None) };
}

fn with_tools<T>(work: impl FnOnce(&mut Tools) -> T) -> T {
    TOOLS.with_borrow_mut(|tools| {
        work(tools.get_or_insert_with(|| {
            Box::new(Tools {
                zlib: (
                    Compress::new(flate2::Compression::default(), true),
                    Decompress::new(true),
                ),
                zstd: (CCtx::create(), DCtx::create()),
            })
        }))
    })
}

fn corrupt() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "corrupt compressed packet")
}

fn u24(b: &[u8]) -> usize {
    u32::from_le_bytes([b[0], b[1], b[2], 0]) as usize
}

impl Compression {
    pub fn new(method: Method) -> Compression {
        Compression {
            method,
            input: Input::default(),
            seq: 0,
        }
    }

    /// Appends the contents of the next frame to `plain`. Returns whether there was one.
    pub fn open(&mut self, plain: &mut Input) -> io::Result<Result<bool, Fault>> {
        let unread = self.input.unread();
        if unread.len() < HEADER {
            return Ok(Ok(false));
        }
        let (size, full) = (u24(unread), u24(&unread[4..]));
        if unread[3] != self.seq {
            return Ok(Err(Fault::OutOfOrder));
        }
        let Some(frame) = unread.get(HEADER..HEADER + size) else {
            return Ok(Ok(false));
        };
        if full == 0 {
            plain.extend(frame);
        } else {
            let to = plain.room(full);
            if !decompress(self.method, frame, to) {
                return Err(corrupt());
            }
            plain.filled(full);
        }
        self.input.consume(HEADER + size);
        self.seq = self.seq.wrapping_add(1);
        Ok(Ok(true))
    }

    /// Appends frames with `plain` to `out`.
    pub fn wrap(&mut self, plain: &[u8], out: &mut Vec<u8>) {
        for part in plain.chunks(LONGEST) {
            let at = out.len();
            out.resize(at + HEADER, 0);
            let compressed = part.len() >= SHORTEST && compress(self.method, part, out);
            if !compressed {
                out.truncate(at + HEADER);
                out.extend_from_slice(part);
            }
            let size = ((out.len() - at - HEADER) as u32).to_le_bytes();
            let full = if compressed { part.len() as u32 } else { 0 }.to_le_bytes();
            out[at..at + 3].copy_from_slice(&size[..3]);
            out[at + 3] = self.seq;
            out[at + 4..at + HEADER].copy_from_slice(&full[..3]);
            self.seq = self.seq.wrapping_add(1);
        }
    }
}

/// Fills `to`. Returns whether the contents have exactly that length.
fn decompress(method: Method, frame: &[u8], to: &mut [u8]) -> bool {
    let size = to.len();
    with_tools(|t| match method {
        Method::Zlib => {
            let zlib = &mut t.zlib.1;
            zlib.reset(true);
            let done = zlib.decompress(frame, to, FlushDecompress::Finish);
            matches!(done, Ok(Status::StreamEnd)) && zlib.total_out() == size as u64
        }
        Method::Zstd { .. } => t.zstd.1.decompress(to, frame) == Ok(size),
    })
}

/// Appends `part` compressed. Returns false if that does not make it shorter.
fn compress(method: Method, part: &[u8], out: &mut Vec<u8>) -> bool {
    let at = out.len();
    out.resize(at + part.len() - 1, 0);
    let n = with_tools(|t| match method {
        Method::Zlib => {
            let zlib = &mut t.zlib.0;
            zlib.reset();
            match zlib.compress(part, &mut out[at..], FlushCompress::Finish) {
                Ok(Status::StreamEnd) => Some(zlib.total_out() as usize),
                _ => None,
            }
        }
        Method::Zstd { level } => {
            let zstd = &mut t.zstd.0;
            let n = zstd.compress(&mut out[at..], part, level.min(HIGHEST_LEVEL));
            if zstd.sizeof() > KEPT {
                *zstd = CCtx::create();
            }
            n.ok()
        }
    });
    out.truncate(at + n.unwrap_or(0));
    n.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let texts: [Vec<u8>; 4] = [
            b"short".to_vec(),
            vec![b'a'; 17 << 20],
            (0..100_000u32)
                .flat_map(|i| (i.wrapping_mul(2654435761)).to_le_bytes())
                .collect(),
            b"select something ".repeat(40),
        ];
        for method in [
            Method::Zlib,
            Method::Zstd { level: 3 },
            Method::Zstd { level: 22 },
        ] {
            let (mut a, mut b) = (Compression::new(method), Compression::new(method));
            for text in &texts {
                let mut out = vec![];
                a.wrap(text, &mut out);
                let mut plain = Input::default();
                for part in out.chunks(70_001) {
                    b.input.extend(part);
                    while matches!(b.open(&mut plain), Ok(Ok(true))) {}
                }
                assert!(plain.unread() == text && b.input.is_empty());
            }
        }
    }

    #[test]
    fn corrupt_frames() {
        for method in [Method::Zlib, Method::Zstd { level: 3 }] {
            let mut out = vec![];
            Compression::new(method).wrap(&b"select something ".repeat(40), &mut out);
            for i in 4..out.len() {
                let mut c = Compression::new(method);
                let mut bad = out.clone();
                bad[i] ^= 0x55;
                c.input.extend(&bad);
                let _ = c.open(&mut Input::default()); // an error or other contents
            }
            out[3] = 1;
            let mut c = Compression::new(method);
            c.input.extend(&out);
            assert!(matches!(
                c.open(&mut Input::default()),
                Ok(Err(Fault::OutOfOrder))
            ));
        }
    }
}
