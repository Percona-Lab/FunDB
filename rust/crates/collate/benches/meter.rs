//! Measures time and memory of an operation. The Go benchmarks in `rust/reference` have the
//! same names and data.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

struct Counting;

static COUNT: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: everything is left to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        COUNT.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size() as u64, Relaxed);
        unsafe { System.alloc(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        COUNT.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
        unsafe { System.realloc(p, l, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Prints the time of the fastest of 15 rounds for each of the `per` operations of `f`, and the
/// allocations. Arguments of the program choose names that contain one of them.
pub fn bench<T>(name: &str, per: usize, mut f: impl FnMut() -> T) {
    let mut chosen = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .peekable();
    if chosen.peek().is_some() && !chosen.any(|a| name.contains(&a)) {
        return;
    }
    let mut n = 1;
    loop {
        let t = Instant::now();
        (0..n).for_each(|_| drop(black_box(f())));
        if t.elapsed() > Duration::from_millis(30) {
            break;
        }
        n *= 2;
    }
    let (mut best, count, bytes) = (Duration::MAX, COUNT.load(Relaxed), BYTES.load(Relaxed));
    for _ in 0..15 {
        let t = Instant::now();
        (0..n).for_each(|_| drop(black_box(f())));
        best = best.min(t.elapsed());
    }
    let ops = (n * per) as f64;
    let of = |now: &AtomicU64, before: u64| (now.load(Relaxed) - before) as f64 / (15.0 * ops);
    println!(
        "{name:<28} {:>10.1} ns {:>8.2} allocs {:>9.1} bytes",
        best.as_nanos() as f64 / ops,
        of(&COUNT, count),
        of(&BYTES, bytes)
    );
}

/// Numbers that are the same in the Go benchmarks.
pub struct Numbers(pub u64);

impl Numbers {
    pub fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }

    /// Text as sysbench has it: groups of 11 digits with `-` between them.
    pub fn digits(&mut self, n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| {
                if i % 12 == 11 {
                    b'-'
                } else {
                    b'0' + self.next(10) as u8
                }
            })
            .collect()
    }

    /// `n` texts with characters of the alphabet.
    pub fn texts(&mut self, n: usize, alphabet: &str, length: usize) -> Vec<Vec<u8>> {
        let all: Vec<char> = alphabet.chars().collect();
        (0..n)
            .map(|_| {
                (0..length)
                    .map(|_| all[self.next(all.len() as u64) as usize])
                    .collect::<String>()
                    .into_bytes()
            })
            .collect()
    }
}
