//! Going back to an earlier point of a transaction.

use crate::failure::Result;
use crate::txn::{Mark, Txn};
use fundb_fdb as fdb;

/// How many old values are read at the same time.
pub(crate) const AHEAD: usize = 1000;

impl Txn {
    /// Returns the present point of a transaction with several statements.
    pub fn mark(&self) -> Mark {
        Mark {
            chunks: self.log.len(),
            written: self.written,
            weight: self.weight,
        }
    }

    /// Undoes what the transaction has written since then, by writing again what was there. Reads
    /// that are under way stay valid. Locks stay too.
    pub async fn rollback_to(&mut self, m: Mark) -> Result<()> {
        if self.log.len() <= m.chunks {
            return Ok(());
        }
        let version = self.read_version().await?;
        let mut stored: Vec<Vec<u8>> = vec![];
        // What was written before is known. The rest is as FoundationDB has it.
        for i in m.chunks..self.log.len() {
            for c in &self.changes[i] {
                let key = self.log.chunk(i).key_of(c.write);
                if let Some(s) = &mut self.split {
                    s.note_behind(&c.table, c.part, key);
                }
            }
        }
        let tr = &self.tr;
        self.log.undo(m.chunks, |key, before| match before {
            Some(Some(v)) => tr.set(key, v),
            Some(None) => tr.clear(key),
            None => stored.push(key.to_vec()),
        });
        let old = self.aside(version)?;
        if self.over {
            old.set_over(self.tr.over());
        }
        let view = old.snapshot().once();
        for some in stored.chunks(AHEAD) {
            let reads: Vec<fdb::Reply<_>> = some.iter().map(|k| view.get(k)).collect();
            for (key, read) in some.iter().zip(reads) {
                match read.await? {
                    Some(v) => self.tr.set(key, &v),
                    None => self.tr.clear(key),
                }
            }
        }
        if self.over {
            self.restored.append(&mut stored);
        }
        old.cancel();
        for c in self.changes.split_off(m.chunks).iter().flatten() {
            self.tally(c, -1);
        }
        (self.written, self.weight) = (m.written, m.weight);
        self.dirty = !self.log.is_empty();
        self.note_memory()
    }
}
