//! Parts of a plan while it is made.

use crate::emit::{Layout, Leaf};
use crate::expr::Expr;
use fundb_engine::steps::{Counts, Either, Left, Through};
use fundb_engine::{Error, Node, Op, Operand, Pipe, Program, Reg, Result, Work};
use std::cell::Cell;
use std::rc::Rc;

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

    /// Puts a value into a register that is free, as those after it are.
    pub fn move_to(&mut self, l: Leaf, to: Reg) -> Result<()> {
        let Some(from) = self.layout.at.insert(l, Operand::Reg(to)) else {
            return Err(Error::Plan("no value to move"));
        };
        self.layout.back(to);
        self.layout.register();
        self.work
            .push(Work::Compute(Program(vec![Op::Move { from, to }])));
        Ok(())
    }

    /// Begins a way to go on with these rows. `width` collects how many registers they need.
    pub fn branch(&self, width: &Rc<Cell<usize>>) -> Stage {
        let width = width.clone();
        Stage::new(self.layout.clone(), move |w, pipe| {
            width.set(width.get().max(w));
            if pipe.is_empty() {
                return Box::new(Left);
            }
            Box::new(Through {
                below: Box::new(Left),
                pipe,
                counts: Counts::No,
            })
        })
    }

    /// Goes on in one of two ways that began with `branch`: the second one if there are more than
    /// `most` rows. Both have put what the second one has into the same registers.
    pub fn either(
        self,
        (few, many): (Stage, Stage),
        most: usize,
        needed: Rc<Cell<usize>>,
    ) -> Stage {
        let mut layout = many.layout.clone();
        layout.beside(&few.layout);
        Stage::new(layout, move |width, pipe| {
            let node = |s: Stage| {
                let mut work = s.work;
                work.extend(pipe.0.iter().cloned());
                (s.make)(width, Pipe(work))
            };
            let (few, many) = (node(few), node(many));
            let width = needed.get();
            Box::new(Either {
                below: (self.make)(width, Pipe(self.work)),
                width,
                few,
                many,
                most,
            })
        })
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
