//! Reads rows of a table.

use super::ROWS;
use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::pipe::Pipe;
use crate::run::{Next, Node, Run, Step};
use fundb_store::keys::Bound;
use fundb_store::{self as store, Access, Arena, Point, ReadOptions, RowBatch, Value};
use smallvec::{SmallVec, smallvec};
use std::collections::VecDeque;
use std::sync::Arc;

/// Where to read: a row, or a range of rows or of entries of an index.
pub struct Place<'v> {
    /// Of the table.
    pub part: usize,
    /// The values of the first columns of the key. Their types have to be those of the columns.
    pub equal: SmallVec<[Value<'v>; 4]>,
    /// The limits of the next column.
    pub low: Option<Bound<'v>>,
    pub high: Option<Bound<'v>>,
    /// `equal` is the whole primary key, and the access is one of rows.
    pub point: bool,
}

/// Finds out where to read. The front end implements it, as it knows how values are converted to
/// those of a column.
pub trait Seek: Send + Sync {
    /// Appends the places to read, in order and without overlaps. `row` has the registers of the
    /// row for which a join looks others up, and is empty otherwise. Values of parameters are
    /// copied into the arena.
    fn seek<'v>(
        &'v self,
        cx: &mut Context<'_>,
        arena: &'v Arena,
        row: &[Value<'v>],
        out: &mut Vec<Place<'v>>,
    ) -> Result<()>;
}

/// How rows of a table are read. This is also a part of joins.
pub struct Scan {
    pub access: Arc<Access>,
    /// Nothing for all rows.
    pub seek: Option<Box<dyn Seek>>,
    pub options: ReadOptions,
    /// The register of the first column that the access reads.
    pub base: u32,
    pub width: usize,
    pub pipe: Pipe,
}

/// What is read.
pub(super) enum Reading<'p> {
    /// Rows by their keys, in this order.
    Points(VecDeque<Point>),
    Ranges(Box<store::Scan<'p>>),
    None,
}

/// The most rows by key that are asked for at once.
const POINTS: usize = 256;

impl Scan {
    /// Starts reading for a row of a join, or for none.
    pub(super) async fn read<'p>(
        &'p self,
        run: &mut Run<'_>,
        row: &[Value<'_>],
    ) -> Result<Reading<'p>> {
        let arena = run.pool.arena();
        let mut places = Vec::with_capacity(1);
        let mut ranges: SmallVec<[_; 1]> = smallvec![];
        let sought = match &self.seek {
            Some(s) => s.seek(&mut run.cx, &arena, row, &mut places),
            None => {
                let parts = 0..self.access.table.parts.len();
                ranges.extend(parts.map(|p| (p, self.access.all(p))));
                Ok(())
            }
        };
        run.cx.pass(u32::MAX);
        match sought {
            Err(e) => Err(e),
            Ok(()) if places.iter().all(|p| p.point) && ranges.is_empty() => {
                let mut points = VecDeque::with_capacity(places.len());
                let mut failed = None;
                for p in &places {
                    let txn = run.txn()?;
                    match txn
                        .point(&self.access, p.part, &p.equal, &self.options)
                        .await
                    {
                        Ok(p) => points.push_back(p),
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                match failed {
                    Some(e) => Err(e.into()),
                    None => Ok(Reading::Points(points)),
                }
            }
            Ok(()) => {
                ranges.extend(places.iter().map(|p| {
                    let (low, high) = (p.low.as_ref(), p.high.as_ref());
                    (p.part, self.access.range(p.part, &p.equal, low, high))
                }));
                let txn = run.txn()?;
                let scan = txn.scan(&self.access, ranges, &self.options).await;
                scan.map(|s| Reading::Ranges(Box::new(s)))
                    .map_err(Error::from)
            }
        }
    }
}

impl Reading<'_> {
    /// Asks for rows to which an index leads, see `store::Scan::ahead`.
    pub(super) async fn ahead(&mut self, run: &mut Run<'_>, wait: bool) -> Result<Option<usize>> {
        match self {
            Reading::Ranges(scan) => Ok(scan.ahead(run.txn()?, wait).await?),
            _ => Ok(Some(0)),
        }
    }

    /// The next rows that came together.
    pub(super) async fn next(
        &mut self,
        run: &mut Run<'_>,
        access: &Access,
    ) -> Result<Option<RowBatch>> {
        let txn = run.txn()?;
        match self {
            Reading::None => Ok(None),
            Reading::Ranges(scan) => Ok(scan.next_batch(txn).await?),
            Reading::Points(points) => {
                while let Some(p) = points.pop_front() {
                    let batch = p.row(txn, access).await?;
                    if !batch.is_empty() {
                        return Ok(Some(batch));
                    }
                }
                Ok(None)
            }
        }
    }
}

impl Node for Scan {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            reading: None,
        }))
    }

    fn name(&self) -> &'static str {
        "scan"
    }
}

struct State<'p> {
    node: &'p Scan,
    reading: Option<Reading<'p>>,
}

impl State<'_> {
    async fn chunk(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let n = self.node;
        if self.reading.is_none() {
            self.reading = Some(n.read(run, &[]).await?);
        }
        let Some(reading) = &mut self.reading else {
            return Ok(None);
        };
        let Some(first) = reading.next(run, &n.access).await? else {
            self.reading = Some(Reading::None);
            return Ok(None);
        };
        let mut batches = smallvec![(n.access.clone(), first)];
        if let Reading::Points(_) = reading {
            while batches.len() < POINTS.min(ROWS)
                && let Some(b) = reading.next(run, &n.access).await?
            {
                batches.push((n.access.clone(), b));
            }
        }
        if matches!(reading, Reading::Points(p) if p.is_empty()) {
            self.reading = Some(Reading::None);
        }
        let rows = batches.iter().map(|(_, b): &(_, RowBatch)| b.len()).sum();
        let held = run.pool.held(batches);
        let size = (rows, n.width);
        let mut chunk = Chunk::new(run.pool, &run.account, held, size, |held, values| {
            let mut rows = values.chunks_mut(n.width.max(1));
            let base = n.base as usize;
            for (access, batch) in &held.batches {
                for (i, row) in (0..batch.len()).zip(&mut rows) {
                    let to = &mut row[base..base + access.columns()];
                    batch.read(access, i, &held.arena, to)?;
                }
            }
            Ok(())
        })?;
        n.pipe.run(&mut run.cx, &mut chunk)?;
        Ok(Some(chunk))
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        if matches!(self.reading, Some(Reading::None)) {
            return Box::pin(async { Ok(None) });
        }
        Box::pin(async move {
            run.turn().await?;
            self.chunk(run).await
        })
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        if let (Some(Reading::Ranges(scan)), Ok(txn)) = (self.reading.take(), run.txn()) {
            scan.stop(txn, used as usize);
        }
    }
}
