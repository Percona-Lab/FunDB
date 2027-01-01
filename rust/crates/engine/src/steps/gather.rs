//! Rows of a section that several tasks run.

use super::Scan;
use super::team::{Event, Job, Outlet, Team, Work};
use crate::chunk::Chunk;
use crate::error::Result;
use crate::run::{Next, Node, Prepared, Run, Step};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Returns the rows of a section, which several tasks run if that takes less time.
pub struct Gather {
    section: Arc<Section>,
    /// The rows come as if one task had run it.
    ordered: bool,
}

struct Section(Box<dyn Node>);

impl Gather {
    pub fn new(section: Box<dyn Node>, ordered: bool) -> Gather {
        Gather {
            section: Arc::new(Section(section)),
            ordered,
        }
    }
}

impl Node for Gather {
    fn start<'p>(&'p self, _: &mut Run<'_>) -> Result<Box<dyn Step + 'p>> {
        Ok(Box::new(State {
            node: self,
            rows: Rows::Before,
        }))
    }

    fn name(&self) -> &'static str {
        "gather"
    }

    fn below(&self) -> Vec<&dyn Node> {
        vec![&*self.section.0]
    }

    fn spread(&self) -> Option<&Scan> {
        self.section.0.spread()
    }

    fn prepare<'s>(&'s self, run: &'s mut Run<'_>) -> Prepared<'s> {
        self.section.0.prepare(run)
    }
}

impl Job for Section {
    type Part = Chunk;

    fn section(&self) -> &dyn Node {
        &*self.0
    }

    fn work<'a>(&'a self, run: &'a mut Run<'_>, out: &'a Outlet<Chunk>) -> Work<'a> {
        Box::pin(async move {
            let mut step = self.0.start(run)?;
            while let Some(c) = step.next(run).await? {
                let piece = run.portion.as_ref().map_or(0, |p| p.now());
                match c.selection.is_empty() && c.failed.is_none() {
                    true => c.recycle(run.pool),
                    false => out.send(piece, c).await?,
                }
            }
            Ok(())
        })
    }
}

enum Rows<'p> {
    Before,
    /// One task does it.
    Alone(Box<dyn Step + 'p>),
    Team(Team<Section>, Order),
}

/// Puts the chunks of pieces in order.
#[derive(Default)]
struct Order {
    /// The piece whose turn it is.
    now: usize,
    /// The chunks of each piece, and whether that is all.
    pieces: BTreeMap<usize, (VecDeque<Chunk>, bool)>,
}

impl Order {
    /// The next chunk, if it has come. `moved` tells whether the turn has passed on.
    fn next(&mut self, moved: &mut bool) -> Option<Chunk> {
        loop {
            let (chunks, done) = self.pieces.get_mut(&self.now)?;
            if let Some(c) = chunks.pop_front() {
                return Some(c);
            }
            if !*done {
                return None;
            }
            self.pieces.remove(&self.now);
            self.now += 1;
            *moved = true;
        }
    }
}

struct State<'p> {
    node: &'p Gather,
    rows: Rows<'p>,
}

impl State<'_> {
    async fn chunk(&mut self, run: &mut Run<'_>) -> Result<Option<Chunk>> {
        let (n, mut moved) = (self.node, false);
        if let Rows::Before = self.rows {
            self.rows = match Box::pin(Team::divided(run, &n.section, n.ordered)).await? {
                Some(t) => Rows::Team(t, Order::default()),
                None => Rows::Alone(n.section.0.start(run)?),
            };
        }
        let (team, order) = match &mut self.rows {
            Rows::Before => return Ok(None),
            Rows::Alone(s) => return s.next(run).await,
            Rows::Team(t, o) => (t, o),
        };
        loop {
            if let Some(c) = order.next(&mut moved) {
                team.taken(1, order.now);
                return Ok(Some(c));
            }
            if std::mem::take(&mut moved) {
                team.taken(0, order.now);
            }
            match team.next(run).await? {
                None => return Ok(None),
                Some(Event::Part(_, c)) if !n.ordered => {
                    team.taken(1, usize::MAX);
                    return Ok(Some(c));
                }
                Some(Event::Done(_)) if !n.ordered => {}
                Some(Event::Part(piece, c)) => {
                    order.pieces.entry(piece).or_default().0.push_back(c);
                }
                Some(Event::Done(piece)) => order.pieces.entry(piece).or_default().1 = true,
            }
        }
    }
}

impl Step for State<'_> {
    fn next<'s>(&'s mut self, run: &'s mut Run<'_>) -> Next<'s> {
        Box::pin(self.chunk(run))
    }

    fn stop(&mut self, run: &mut Run<'_>, used: u32) {
        if let Rows::Alone(s) = &mut self.rows {
            s.stop(run, used);
        }
    }
}
