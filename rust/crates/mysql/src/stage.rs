//! Parts of a plan while it is made.

use crate::emit::Layout;
use crate::expr::Expr;
use fundb_engine::steps::{Counts, Through};
use fundb_engine::{Node, Operand, Pipe, Program, Result, Work};

/// Makes a step that gives its rows this many registers and does this work on them.
type Make = Box<dyn FnOnce(usize, Pipe) -> Box<dyn Node>>;

/// Rows on their way through a plan that is being made. The step that makes them gets its number
/// of registers and its work once nothing more is added to them.
pub struct Stage {
    make: Make,
    work: Vec<Work>,
    pub layout: Layout,
}

/// A stage that is complete.
pub struct Finished {
    pub node: Box<dyn Node>,
    pub width: usize,
    pub layout: Layout,
}

impl Stage {
    pub fn new(layout: Layout, make: impl FnOnce(usize, Pipe) -> Box<dyn Node> + 'static) -> Stage {
        Stage {
            make: Box::new(make),
            work: vec![],
            layout,
        }
    }

    pub fn finish(self) -> Finished {
        let width = self.layout.width();
        Finished {
            node: (self.make)(width, Pipe(self.work)),
            width,
            layout: self.layout,
        }
    }

    /// Computes a value for all rows.
    pub fn compute(&mut self, e: &Expr) -> Result<Operand> {
        let made = self.layout.program(e)?;
        Ok(self.computed(made))
    }

    /// Computes a value for the rows for which `test` holds.
    pub fn compute_for(&mut self, test: Option<&Operand>, e: &Expr) -> Result<Operand> {
        match test {
            Some(test) if !e.is_quiet() => {
                let made = self.layout.program_for(test, e)?;
                Ok(self.computed(made))
            }
            _ => self.compute(e),
        }
    }

    /// Finds out for which rows a condition holds, see `Layout::test`.
    pub fn test(&mut self, e: &Expr) -> Result<Operand> {
        let made = self.layout.test(e)?;
        Ok(self.computed(made))
    }

    fn computed(&mut self, (p, o): (Program, Operand)) -> Operand {
        if !p.is_empty() {
            self.work.push(Work::Compute(p));
        }
        o
    }

    /// Keeps the rows for which a condition holds.
    pub fn filter(&mut self, e: &Expr) -> Result<()> {
        let free = self.layout.next();
        let (p, o) = self.layout.program(e)?;
        self.work.push(Work::Filter(p, o));
        self.layout.back(free);
        Ok(())
    }

    /// Adds a step that has a pipe and leaves the rows in their chunks.
    pub fn attach(&mut self, f: impl FnOnce(Box<dyn Node>, Pipe) -> Box<dyn Node> + 'static) {
        let work = Pipe(std::mem::take(&mut self.work));
        let nothing: Make = Box::new(|_, _| Box::new(fundb_engine::steps::Values::default()));
        let make = std::mem::replace(&mut self.make, nothing);
        self.make = Box::new(move |width, pipe| f(make(width, work), pipe));
    }

    /// Has the steps so far measured, as step `step` of the plan that is shown.
    pub fn measure(&mut self, step: u32) {
        self.attach(move |below, pipe| {
            let below = Box::new(fundb_engine::steps::Measured { below, step });
            match pipe.is_empty() {
                true => below,
                false => Box::new(Through {
                    below,
                    pipe,
                    counts: Counts::No,
                }),
            }
        });
    }

    /// The same for a step without a pipe.
    pub fn wrap(mut self, f: impl FnOnce(Box<dyn Node>) -> Box<dyn Node> + 'static) -> Stage {
        self.attach(|below, pipe| {
            let node = f(below);
            if pipe.is_empty() {
                return node;
            }
            Box::new(Through {
                below: node,
                pipe,
                counts: Counts::No,
            })
        });
        self
    }

    /// Has row numbers count rows from here on.
    pub fn count(&mut self, counts: Counts) {
        self.attach(move |below, pipe| {
            Box::new(Through {
                below,
                pipe,
                counts,
            })
        });
    }

    /// Adds work that somebody else has made with the layout.
    pub fn push(&mut self, work: Work) {
        self.work.push(work);
    }
}
