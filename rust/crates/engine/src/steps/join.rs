//! What joins have in common: how rows of the left side become rows with both sides.

use super::copy_row;
use crate::chunk::{Chunk, Held};
use crate::error::Result;
use crate::pipe::Pipe;
use crate::run::Run;

/// What becomes of a row of the left side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinKind {
    /// It comes with each row of the right side that fits.
    Inner,
    /// The same, or with NULLs if there is none.
    Left,
    /// It comes once, with the first that fits or with NULLs.
    First,
    /// It comes once if there is one that fits.
    Semi,
    /// It comes if there is none that fits.
    Anti,
}

/// A row that a join makes before its condition is looked at.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pair {
    pub left: u32,
    /// Which row of the right side, as the join counts them. `NOBODY` stands for the end of the
    /// rows for this left one, with NULLs.
    pub right: u32,
}

pub(super) const NOBODY: u32 = u32::MAX;

/// Decides which pairs stay, from chunk to chunk.
#[derive(Default)]
pub(super) struct Matches {
    /// The present row of the left side has found one.
    found: bool,
}

impl JoinKind {
    /// Whether the end of the rows for a left one matters.
    pub(super) fn needs_end(self) -> bool {
        self != JoinKind::Inner
    }
}

impl Matches {
    /// Takes those pairs out of the selection that the kind of the join does not want. The
    /// condition of the join has shortened the selection before.
    pub(super) fn choose(&mut self, kind: JoinKind, pairs: &[Pair], chunk: &mut Chunk) {
        if kind == JoinKind::Inner {
            return;
        }
        let mut passed = std::mem::take(&mut chunk.selection).into_iter().peekable();
        let end = match &chunk.failed {
            Some(_) => passed.clone().last().map_or(0, |i| i + 1),
            None => pairs.len() as u32,
        };
        let mut out = vec![];
        for (i, p) in (0..end).zip(pairs) {
            let passes = passed.next_if_eq(&i).is_some();
            if p.right != NOBODY {
                if passes {
                    let first = matches!(kind, JoinKind::Semi | JoinKind::First) && !self.found;
                    if first || kind == JoinKind::Left {
                        out.push(i);
                    }
                    self.found = true;
                }
                continue;
            }
            if !self.found && kind != JoinKind::Semi {
                out.push(i);
            }
            self.found = false;
        }
        chunk.selection = out;
    }
}

/// The condition of a join. The row with NULLs does not have to fulfil it.
pub(super) fn joined(
    run: &mut Run<'_>,
    (kind, on): (JoinKind, &Pipe),
    matches: &mut Matches,
    pairs: &[Pair],
    chunk: &mut Chunk,
) -> Result<()> {
    if !on.is_empty() {
        chunk
            .selection
            .retain(|&i| pairs[i as usize].right != NOBODY);
        on.run(&mut run.cx, chunk)?;
    }
    matches.choose(kind, pairs, chunk);
    Ok(())
}

/// Puts the registers of the left side into the rows. If the chunk holds the left side it is the
/// first one of its chunks, otherwise `left` has it and is copied.
pub(super) fn copy_left<'a>(
    held: &'a Held,
    left: Option<&Chunk>,
    (width, pairs): (usize, &[Pair]),
    values: &mut [fundb_store::Value<'a>],
) -> Result<()> {
    match left {
        None => {
            let Some(left) = held.chunks.first() else {
                return Ok(());
            };
            let n = left.width();
            for (row, p) in values.chunks_mut(width.max(1)).zip(pairs) {
                row[..n].copy_from_slice(left.row(p.left));
            }
        }
        Some(left) => {
            let n = left.width();
            for (row, p) in values.chunks_mut(width.max(1)).zip(pairs) {
                copy_row(&held.arena, left.row(p.left), &mut row[..n])?;
            }
        }
    }
    Ok(())
}
