//! Memory that is given back all at once.

use crate::Error;
use bumpalo::Bump;
use std::cell::RefCell;

/// Holds what values of rows refer to if that is not in the rows themselves. Once `limit` bytes
/// are in use, whatever can be long is refused. Short values, such as decimals, still fit, so
/// that arithmetic cannot fail; whoever computes with many has to look at `is_full`.
pub struct Arena {
    bump: Bump,
    limit: usize,
}

impl Arena {
    pub fn new(limit: usize) -> Arena {
        Arena {
            bump: Bump::new(),
            limit,
        }
    }

    /// The bytes that it has taken from the system.
    pub fn size(&self) -> usize {
        self.bump.allocated_bytes()
    }

    pub fn is_full(&self) -> bool {
        self.size() > self.limit
    }

    /// Forgets the contents and keeps some memory for what comes next.
    pub fn reset(&mut self) {
        self.bump.reset();
    }

    pub(crate) fn short(&self, s: &[u8]) -> &[u8] {
        self.bump.alloc_slice_copy(s)
    }

    /// What `write` appends to a vector, which has to be short.
    pub(crate) fn written(&self, write: impl FnOnce(&mut Vec<u8>)) -> &[u8] {
        thread_local! {
            static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        }
        let mut buffer = BUFFER.take();
        buffer.clear();
        write(&mut buffer);
        let out = self.short(&buffer);
        BUFFER.set(buffer);
        out
    }

    /// Copies bytes.
    pub fn copy(&self, s: &[u8]) -> Result<&[u8], Error> {
        let out = self.zeroed(s.len())?;
        out.copy_from_slice(s);
        Ok(out)
    }

    /// Returns `n` bytes to fill in.
    #[allow(clippy::mut_from_ref)] // each call returns other bytes
    pub fn zeroed(&self, n: usize) -> Result<&mut [u8], Error> {
        if n > self.limit || self.is_full() {
            return Err(Error::Memory);
        }
        self.bump
            .try_alloc_slice_fill_copy(n, 0)
            .map_err(|_| Error::Memory)
    }
}
