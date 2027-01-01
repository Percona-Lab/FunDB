//! An allocator that counts what threads allocate, except for those that want to be left out.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed};

pub struct Counting;

pub static ALL: AtomicU64 = AtomicU64::new(0);
pub static ALL_BYTES: AtomicU64 = AtomicU64::new(0);
/// The bytes that are in use, by all threads.
pub static LIVE: AtomicI64 = AtomicI64::new(0);

/// How many allocations there were of each size, in steps of 16 bytes.
pub static SIZES: [AtomicU64; 8192] = [const { AtomicU64::new(0) }; 8192];

thread_local! {
    pub static SKIP: Cell<bool> = const { Cell::new(false) };
}

fn note(size: usize) {
    if !SKIP.get() {
        ALL.fetch_add(1, Relaxed);
        ALL_BYTES.fetch_add(size as u64, Relaxed);
        SIZES[(size / 16).min(SIZES.len() - 1)].fetch_add(1, Relaxed);
    }
}

// SAFETY: it passes everything on.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size());
        LIVE.fetch_add(l.size() as i64, Relaxed);
        // SAFETY: as the caller says.
        unsafe { System.alloc(l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        note(size);
        LIVE.fetch_add(size as i64 - l.size() as i64, Relaxed);
        // SAFETY: as the caller says.
        unsafe { System.realloc(p, l, size) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as i64, Relaxed);
        // SAFETY: as the caller says.
        unsafe { System.dealloc(p, l) }
    }
}
