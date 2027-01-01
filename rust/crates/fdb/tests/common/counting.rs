//! An allocator that counts.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed},
};

pub struct Counting;

pub static ON: AtomicBool = AtomicBool::new(true);
pub static LIVE: AtomicI64 = AtomicI64::new(0);
pub static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);
pub static ALL: AtomicI64 = AtomicI64::new(0);
pub static ALL_BYTES: AtomicI64 = AtomicI64::new(0);

// SAFETY: it passes everything on.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if ON.load(Relaxed) {
            LIVE.fetch_add(1, Relaxed);
            LIVE_BYTES.fetch_add(l.size() as i64, Relaxed);
            ALL.fetch_add(1, Relaxed);
            ALL_BYTES.fetch_add(l.size() as i64, Relaxed);
        }
        // SAFETY: as the caller says.
        unsafe { System.alloc(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if ON.load(Relaxed) {
            LIVE.fetch_sub(1, Relaxed);
            LIVE_BYTES.fetch_sub(l.size() as i64, Relaxed);
        }
        // SAFETY: as the caller says.
        unsafe { System.dealloc(p, l) }
    }
}

/// Returns the resident memory of the process in bytes.
pub fn resident() -> i64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap();
    s.split(' ').nth(1).unwrap().parse::<i64>().unwrap() * 4096
}
