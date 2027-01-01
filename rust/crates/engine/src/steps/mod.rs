//! The steps of plans, one in each file.

mod aggregates;
mod append;
mod apply;
mod change;
mod count;
mod distinct;
mod expand;
mod gate;
mod gather;
mod group;
mod hash;
mod insert;
mod join;
mod limit;
mod lookup;
mod measured;
mod project;
mod recursive;
mod scan;
mod sets;
mod shared;
mod sort;
mod values;
mod window;

pub use aggregates::{Count, Extreme, Sum};
pub use append::Append;
pub use apply::{Apply, Member, Reduce};
pub use change::{Delete, Target, Update};
pub use count::RowCount;
pub use distinct::Distinct;
pub use expand::{Emit, Expand, Rows};
pub use gate::Gate;
pub use gather::Gather;
pub use group::{Aggregate, Group, Output, Totals};
pub use hash::HashJoin;
pub use insert::{Clash, Insert, OnDuplicate, Warn};
pub use join::JoinKind;
pub use limit::{Limit, Tally};
pub use lookup::LookupJoin;
pub use measured::{Measure, Measured, Shown};
pub use project::{Counts, Project, Through};
pub(crate) use recursive::Log;
pub use recursive::{Recent, Recursive};
pub use scan::{Place, Scan, Seek};
pub use sets::Sets;
pub use shared::Shared;
pub use sort::{Sort, SortKey};
pub use values::{Given, Values};
pub use window::{Bound, Frame, Over, Window};

use crate::chunk::Chunk;
use crate::error::Result;
use crate::program::Operand;
use crate::run::Run;
use fundb_store::Value;

/// The most rows that a step puts into a chunk that it makes itself. With the usual number of
/// registers such a chunk fits into the cache of a core.
pub(crate) const ROWS: usize = 1024;

/// Copies operands of the selected rows, or of some of them, into a chunk of their own.
pub(crate) fn copied(
    run: &mut Run<'_>,
    from: &Chunk,
    rows: &[u32],
    of: &[Operand],
) -> Result<Chunk> {
    let params = &run.cx.params;
    let held = run.pool.held(Default::default());
    let size = (rows.len(), of.len());
    Chunk::new(run.pool, &run.account, held, size, |held, values| {
        for (out, &i) in values.chunks_mut(of.len().max(1)).zip(rows) {
            let row = from.row(i);
            for (v, o) in out.iter_mut().zip(of) {
                *v = o.value(params, row).copied_to(&held.arena)?;
            }
        }
        Ok(())
    })
    .and_then(Chunk::counted)
}

/// Copies values with their texts.
pub(crate) fn copy_row<'a>(
    arena: &'a fundb_store::Arena,
    from: &[Value<'_>],
    to: &mut [Value<'a>],
) -> Result<()> {
    for (v, f) in to.iter_mut().zip(from) {
        *v = f.copied_to(arena)?;
    }
    Ok(())
}
