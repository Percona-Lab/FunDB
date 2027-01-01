//! Expressions become programs of the engine.

use crate::compare::{function_of, kernel_of};
use crate::expr::{Arm, Compare, Expr, Node, Turns, give, is_as, same};
use crate::functions::to_session;
use crate::query::RESULT;
use crate::types::Type;
use fundb_engine::{self as engine, Among, Cmp, Error, Kernel, Op, Operand, Program, Reg, Result};
use fundb_parser::deep;
use fundb_store::{Kind, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Something that a chunk has: what an expression can take from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Leaf {
    /// A column of a source.
    Column(u32, u32),
    Aggregate(u32),
    Windowed(u32),
    Subquery(u32),
}

/// Where the values of a chunk are.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub at: HashMap<Leaf, Operand>,
    /// The result of a query, for expressions about it.
    pub result: Vec<Operand>,
    held: HashMap<u32, Operand>,
    /// For which rows those subqueries have run that did not run for all, as text.
    guards: HashMap<u32, Arc<str>>,
    /// The first free register.
    next: Reg,
    /// How many registers there are.
    width: Reg,
}

/// The shortest list of constants for which it pays to look them up.
const LIST: usize = 4;

impl Layout {
    /// One whose first registers are in use.
    pub fn after(width: usize) -> Layout {
        Layout {
            next: width as Reg,
            width: width as Reg,
            ..Layout::default()
        }
    }

    /// Gives columns of a source the next registers.
    pub fn with(mut self, source: u32, columns: &BTreeSet<u32>) -> Layout {
        for &c in columns {
            let r = Operand::Reg(self.register());
            self.at.insert(Leaf::Column(source, c), r);
        }
        self
    }

    /// Notes where the result of a subquery is, and for which rows it has one.
    pub fn answer(&mut self, n: u32, at: Operand, guard: Option<&Expr>) {
        self.at.insert(Leaf::Subquery(n), at);
        match guard {
            Some(g) => self.guards.insert(n, format!("{g:?}").into()),
            None => self.guards.remove(&n),
        };
    }

    /// Whether the result of a subquery is there for all rows for which `guard` holds.
    pub fn answers(&self, n: u32, guard: Option<&Expr>) -> bool {
        self.at.contains_key(&Leaf::Subquery(n))
            && self
                .guards
                .get(&n)
                .is_none_or(|has| guard.is_some_and(|g| **has == *format!("{g:?}")))
    }

    /// Has the guards of another layout whose results were moved here.
    pub fn guarded_as(mut self, other: &Layout) -> Layout {
        self.guards = other.guards.clone();
        self
    }

    pub fn width(&self) -> usize {
        self.width as usize
    }

    pub fn register(&mut self) -> Reg {
        self.registers(1)
    }

    /// Takes some registers that follow each other, and returns the first one.
    pub fn registers(&mut self, n: usize) -> Reg {
        let first = self.next;
        self.next += n as Reg;
        self.width = self.width.max(self.next);
        first
    }

    /// Frees all registers from `next` on.
    pub fn back(&mut self, next: Reg) {
        self.next = next;
        self.held.clear();
    }

    /// Has the free registers begin where those of another one do too.
    pub fn beside(&mut self, other: &Layout) {
        self.next = self.next.max(other.next);
        self.width = self.width.max(other.width);
    }

    pub fn next(&self) -> Reg {
        self.next
    }

    /// The program that computes a value, and where the value is then.
    pub fn program(&mut self, e: &Expr) -> Result<(Program, Operand)> {
        let mut ops = vec![];
        let o = self.emit(e, &mut ops)?;
        Ok((Program(ops), o))
    }

    /// 1 for the rows for which `e` holds, and 0 for all others.
    pub fn test(&mut self, e: &Expr) -> Result<(Program, Operand)> {
        let of = Box::new(self.program(e)?);
        let to = self.register();
        Ok((Program(vec![Op::Test { of, to }]), Operand::Reg(to)))
    }

    /// Computes a value only for the rows for which `test` holds, and NULL for the others.
    pub fn program_for(&mut self, test: &Operand, e: &Expr) -> Result<(Program, Operand)> {
        let (then, value) = self.program(e)?;
        let arm = engine::Arm {
            when: Program::default(),
            test: test.clone(),
            present: false,
            then,
            value,
        };
        let to = self.register();
        let op = Op::Case {
            arms: [arm].into(),
            other: Box::new((Program::default(), Operand::null())),
            to,
        };
        Ok((Program(vec![op]), Operand::Reg(to)))
    }

    pub fn emit(&mut self, e: &Expr, ops: &mut Vec<Op>) -> Result<Operand> {
        deep(|| self.make(e, ops))
    }

    fn leaf(&self, l: Leaf) -> Result<Operand> {
        self.at
            .get(&l)
            .cloned()
            .ok_or(Error::Plan("a value is not there"))
    }

    fn make(&mut self, e: &Expr, ops: &mut Vec<Op>) -> Result<Operand> {
        let op = match &e.node {
            Node::Const(v) => return Ok(Operand::Const(v.clone())),
            Node::Param(n) => return Ok(Operand::Param(*n)),
            Node::Column(c) if c.source == RESULT => {
                let o = self.result.get(c.column as usize);
                return o.cloned().ok_or(Error::Plan("a result is not there"));
            }
            Node::Column(c) => {
                let of = self.leaf(Leaf::Column(c.source, c.column))?;
                if !c.local {
                    return Ok(of);
                }
                call(to_session, true, vec![of], &e.t, self.register())
            }
            Node::Aggregate(n) => return self.leaf(Leaf::Aggregate(*n)),
            Node::Windowed(n) => return self.leaf(Leaf::Windowed(*n)),
            Node::Subquery(n) => return self.leaf(Leaf::Subquery(*n)),
            Node::Held(n) => {
                let o = self.held.get(n).cloned();
                return o.ok_or(Error::Plan("a value is not held"));
            }
            Node::Let(l) => {
                let o = self.emit(&l.value, ops)?;
                self.held.insert(l.number, o);
                return self.emit(&l.body, ops);
            }
            Node::Call(c) => {
                let finish = |args: Vec<Operand>, to| {
                    if let Some(f) = &c.ready {
                        return Op::Ready {
                            f: f.clone(),
                            strict: c.strict,
                            args: args.into(),
                            text: e.t.is_text().then_some((e.t.kind, e.t.collation)),
                            to,
                        };
                    }
                    match <[Operand; 2]>::try_from(args) {
                        Ok(args) if c.kernel != Kernel::None => Op::Pair {
                            kernel: c.kernel,
                            f: c.f,
                            strict: c.strict,
                            args,
                            to,
                        },
                        args => call(c.f, c.strict, args.map_or_else(|a| a, Vec::from), &e.t, to),
                    }
                };
                let how = (c.strict, c.turns);
                return self.arguments(&c.args, how, ops, Box::new(finish));
            }
            Node::Compare(c) => {
                let kernel = if c.null_safe {
                    Kernel::None
                } else {
                    kernel_of(c.op, &c.sides[0].t, &c.sides[1].t)
                };
                let finish = move |args: Vec<Operand>, to| {
                    let mut args = args.into_iter();
                    let mut next = || args.next().unwrap_or_else(Operand::null);
                    Op::Pair {
                        kernel,
                        f: function_of(c.op, c.null_safe),
                        strict: !c.null_safe,
                        args: [next(), next()],
                        to,
                    }
                };
                let how = (!c.null_safe, Turns::InOrder);
                return self.arguments(&c.sides, how, ops, Box::new(finish));
            }
            Node::And(l) => return self.list(l, false, ops),
            Node::Or(l) => return self.either(l, ops),
            Node::Not(x) => {
                let of = self.emit(x, ops)?;
                let to = self.register();
                Op::Not { of, to }
            }
            Node::IsNull(x, not) => {
                let of = self.emit(x, ops)?;
                let to = self.register();
                Op::IsNull { of, not: *not, to }
            }
            Node::Case(arms, other) => {
                let to = self.register();
                let arms: Result<Vec<_>> = arms.iter().map(|a| self.arm(a, &e.t)).collect();
                let other = Box::new(self.program(other)?);
                Op::Case {
                    arms: arms?.into(),
                    other,
                    to,
                }
            }
            Node::Like(l) if matches!(l.pattern.node, Node::Const(_) | Node::Param(_)) => {
                let (of, pattern) = (self.emit(&l.of, ops)?, self.emit(&l.pattern, ops)?);
                Op::Like {
                    of,
                    pattern,
                    escape: l.escape,
                    collation: l.collation,
                    to: self.register(),
                }
            }
            Node::Like(l) => {
                let sides = [l.of.clone(), l.pattern.clone()];
                let more = [l.escape as i64, l.collation as i64];
                let finish = |mut args: Vec<Operand>, to| {
                    args.extend(more.map(|n| Operand::Const(Value::int(n).to_owned())));
                    call(crate::compare::like, true, args, &e.t, to)
                };
                let how = (true, Turns::InOrder);
                return self.arguments(&sides, how, ops, Box::new(finish));
            }
        };
        let to = match &op {
            Op::Call { to, .. }
            | Op::Pair { to, .. }
            | Op::Not { to, .. }
            | Op::IsNull { to, .. }
            | Op::Case { to, .. }
            | Op::Like { to, .. } => *to,
            _ => return Err(Error::Plan("an operation without result")),
        };
        ops.push(op);
        Ok(Operand::Reg(to))
    }

    /// Computes arguments and then what `finish` makes of them. If NULL is `strict`, arguments
    /// that could fail or warn are computed only for rows where those before them are not NULL.
    fn arguments(
        &mut self,
        args: &[Expr],
        (strict, turns): (bool, Turns),
        ops: &mut Vec<Op>,
        finish: Finish<'_>,
    ) -> Result<Operand> {
        // Each list but the first one is for the rows where the operands before it are there.
        let mut lists = vec![];
        let (mut now, mut nullable) = (std::mem::take(ops), vec![]);
        let mut have = vec![Operand::null(); args.len()];
        let stops = strict && turns != Turns::All;
        for i in turns.of(args.len()) {
            let e = &args[i];
            let quiet = matches!(e.node, Node::Subquery(_)) || e.is_quiet();
            if stops && !nullable.is_empty() && !quiet {
                lists.push((std::mem::take(&mut now), std::mem::take(&mut nullable)));
            }
            let o = self.emit(e, &mut now)?;
            if !e.t.not_null {
                nullable.push(o.clone());
            }
            have[i] = o;
        }
        let to = self.register();
        now.push(finish(have, to));
        for (mut before, of) in lists.into_iter().rev() {
            before.push(Op::Present {
                of: of.into(),
                rest: Box::new(Program(now)),
                to,
            });
            now = before;
        }
        *ops = now;
        Ok(Operand::Reg(to))
    }

    fn arm(&mut self, a: &Arm, t: &Type) -> Result<engine::Arm> {
        let (when, test) = self.program(&a.when)?;
        let (then, value) = match &a.then {
            Some(e) => self.program(e)?,
            None => {
                let mut ops = vec![];
                let value = self.converted(&a.when.t, t, test.clone(), &mut ops);
                (Program(ops), value)
            }
        };
        Ok(engine::Arm {
            when,
            test,
            present: a.then.is_none(),
            then,
            value,
        })
    }

    /// What `Build::given` does, for a value that is there.
    fn converted(&mut self, from: &Type, t: &Type, v: Operand, ops: &mut Vec<Op>) -> Operand {
        if is_as(from, t) {
            return v;
        }
        let to = self.register();
        let info = Operand::Const(Value::int(t.packed()).to_owned());
        ops.push(call(give, false, vec![v, info], t, to));
        Operand::Reg(to)
    }

    /// AND or OR of some conditions, as a tree whose depth is small.
    fn list(&mut self, l: &[Expr], or: bool, ops: &mut Vec<Op>) -> Result<Operand> {
        let (first, second) = match l {
            [] => return Ok(Operand::Const(Value::int(!or as i64).to_owned())),
            [one] => return self.emit(one, ops),
            _ => l.split_at(l.len() / 2),
        };
        let left = self.list(first, or, ops)?;
        let mut rest = vec![];
        let right = self.list(second, or, &mut rest)?;
        let (rest, to) = (Box::new(Program(rest)), self.register());
        ops.push(if or {
            Op::Or {
                left,
                rest,
                right,
                to,
            }
        } else {
            Op::And {
                left,
                rest,
                right,
                to,
            }
        });
        Ok(Operand::Reg(to))
    }

    /// OR. A value that is compared with many constants is looked up among them.
    fn either(&mut self, l: &[Expr], ops: &mut Vec<Op>) -> Result<Operand> {
        let (listed, others): (Vec<&Expr>, Vec<&Expr>) =
            l.iter().partition(|e| constant_of(&l[0], e).is_some());
        if listed.len() < LIST {
            return self.list(l, true, ops);
        }
        let Node::Compare(c) = &l[0].node else {
            return self.list(l, true, ops);
        };
        let of = self.emit(&c.sides[0], ops)?;
        let mut set = Among::default();
        for e in listed {
            let Some(v) = constant_of(&l[0], e) else {
                continue;
            };
            let mut key = vec![];
            engine::key::append(&mut key, &v);
            set.keys.insert(key.into());
        }
        let to = self.register();
        let set = Box::new(set);
        let found = Operand::Reg(to);
        ops.push(Op::Among { of, set, to });
        if others.is_empty() {
            return Ok(found);
        }
        let others: Vec<Expr> = others.into_iter().cloned().collect();
        let mut rest = vec![];
        let right = self.list(&others, true, &mut rest)?;
        let to = self.register();
        ops.push(Op::Or {
            left: found,
            rest: Box::new(Program(rest)),
            right,
            to,
        });
        Ok(Operand::Reg(to))
    }
}

/// Makes the operation that fills a register from its arguments.
type Finish<'f> = Box<dyn FnOnce(Vec<Operand>, Reg) -> Op + 'f>;

fn call(f: engine::Function, strict: bool, args: Vec<Operand>, t: &Type, to: Reg) -> Op {
    let text = t.is_text().then_some((t.kind, t.collation));
    // The collation of a text is all that this would change.
    if f as usize == same as engine::Function as usize
        && !t.is_text()
        && let [from] = &args[..]
    {
        return Op::Call {
            f,
            strict: true,
            args: [from.clone()].into(),
            text: None,
            to,
        };
    }
    Op::Call {
        f,
        strict,
        args: args.into(),
        text,
        to,
    }
}

/// If `e` compares the same value as `first` with a constant of the same type, the constant.
fn constant_of<'e>(first: &Expr, e: &'e Expr) -> Option<Value<'e>> {
    fn equal(e: &Expr) -> Option<&Compare> {
        match &e.node {
            Node::Compare(c) if c.op == Cmp::Eq && !c.null_safe => Some(c),
            _ => None,
        }
    }
    let (a, b) = (equal(first)?, equal(e)?);
    let is_same = match (&a.sides[0].node, &b.sides[0].node) {
        (Node::Column(a), Node::Column(b)) => (a.source, a.column) == (b.source, b.column),
        (Node::Held(a), Node::Held(b)) => a == b,
        _ => false,
    };
    let (of, v) = (&a.sides[0].t, b.sides[1].value()?);
    let fits = match of.kind {
        Kind::Int | Kind::Uint => v.is_integer(),
        Kind::String => v.kind == Kind::String && v.collation() == of.collation,
        Kind::Bytes => v.kind == Kind::Bytes && v.scale == 0,
        _ => false,
    };
    (is_same && fits && !v.is_null()).then_some(v)
}
