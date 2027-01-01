//! Expressions.
//!
//! An expression is a list of operations. Each one reads registers of a row and fills another
//! one, for all selected rows of a chunk before the next one begins. Operands that are only
//! needed for some rows are lists of their own, see `Op::And`, `Op::Or`, `Op::Case`,
//! `Op::Present` and `Op::Test`.

use crate::chunk::Table;
use crate::context::{Context, Function, Ready};
use crate::error::{Error, Result};
use crate::kernels::{Kernel, Pairs};
use fundb_collate::{Collation, Like};
use fundb_store::{Arena, Kind, OwnedValue, Value};
use smallvec::SmallVec;
use std::collections::HashSet;
use std::sync::Arc;

/// A register of a row.
pub type Reg = u32;

/// Where an operation takes a value from.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    Reg(Reg),
    /// See `Context::params`.
    Param(u32),
    Const(OwnedValue),
}

impl Operand {
    pub fn null() -> Operand {
        Operand::Const(OwnedValue::default())
    }

    /// The value in a row, which the caller then has to copy if it is to last.
    #[inline]
    pub fn value<'v>(&'v self, params: &'v [OwnedValue], row: &[Value<'v>]) -> Value<'v> {
        match self {
            Operand::Reg(r) => row[*r as usize],
            Operand::Param(p) => params[*p as usize].get(),
            Operand::Const(v) => v.get(),
        }
    }

    /// Makes constants and parameters ready for the rows of a chunk.
    fn get<'a>(&self, cx: &Context<'_>, arena: &'a Arena) -> Result<Got<'a>> {
        Ok(match self {
            Operand::Reg(r) => Got::Reg(*r as usize),
            Operand::Param(p) => Got::One(
                cx.params
                    .get(*p as usize)
                    .ok_or(Error::Plan("no such parameter"))?
                    .get()
                    .copied_to(arena)?,
            ),
            Operand::Const(v) => Got::One(v.get().copied_to(arena)?),
        })
    }
}

/// An operand that is ready.
pub enum Got<'a> {
    Reg(usize),
    One(Value<'a>),
}

impl<'a> Got<'a> {
    #[inline]
    pub fn of<'v>(&'v self, row: &'v [Value<'a>]) -> &'v Value<'a> {
        match self {
            Got::Reg(r) => &row[*r],
            Got::One(v) => v,
        }
    }
}

/// Whether a condition holds. The front end has made an integer of it.
#[inline]
pub fn holds(v: &Value) -> bool {
    v.n != 0 && v.kind != Kind::Null
}

/// One alternative of `Op::Case`.
#[derive(Clone, Debug)]
pub struct Arm {
    /// Computes the condition for the rows that no arm before has taken.
    pub when: Program,
    pub test: Operand,
    /// Takes the rows for which `test` is not NULL, rather than those where it holds.
    pub present: bool,
    pub then: Program,
    pub value: Operand,
}

/// Constants to compare with.
#[derive(Clone, Debug, Default)]
pub struct Among {
    /// Keys of the values as `key::append` makes them.
    pub keys: HashSet<Box<[u8]>, foldhash::fast::RandomState>,
    pub has_null: bool,
}

/// An operation, which fills the register `to`.
#[derive(Clone, Debug)]
pub enum Op {
    Move {
        from: Operand,
        to: Reg,
    },
    Call {
        f: Function,
        /// NULL if one argument is NULL, without calling `f`.
        strict: bool,
        args: Box<[Operand]>,
        /// What texts that it returns are: text with a collation, or bytes.
        text: Option<(Kind, Collation)>,
        to: Reg,
    },
    /// `Call` for a function that has prepared something.
    Ready {
        f: Arc<dyn Ready>,
        strict: bool,
        args: Box<[Operand]>,
        text: Option<(Kind, Collation)>,
        to: Reg,
    },
    /// A function with two arguments, whose usual case is that of a kernel.
    Pair {
        kernel: Kernel,
        f: Function,
        /// NULL if one argument is NULL, without calling `f`.
        strict: bool,
        args: [Operand; 2],
        to: Reg,
    },
    /// 1 or 0.
    IsNull {
        of: Operand,
        not: bool,
        to: Reg,
    },
    /// Of a condition.
    Not {
        of: Operand,
        to: Reg,
    },
    /// `rest` is computed only for rows where `left` is not already false.
    And {
        left: Operand,
        rest: Box<Program>,
        right: Operand,
        to: Reg,
    },
    Or {
        left: Operand,
        rest: Box<Program>,
        right: Operand,
        to: Reg,
    },
    /// NULL if one of `of` is, and otherwise what `rest` puts into `to`.
    Present {
        of: Box<[Operand]>,
        rest: Box<Program>,
        to: Reg,
    },
    /// 1 for the rows for which a condition holds, and 0 for the others and for those for which
    /// it cannot be computed, without errors and warnings.
    Test {
        of: Box<(Program, Operand)>,
        to: Reg,
    },
    /// IF, CASE, COALESCE and their like.
    Case {
        arms: Box<[Arm]>,
        other: Box<(Program, Operand)>,
        to: Reg,
    },
    /// `of IN (constants)`. Both sides have the same type.
    Among {
        of: Operand,
        set: Box<Among>,
        to: Reg,
    },
    /// `pattern` is a constant or a parameter. `f` is for operands that are not text.
    Like {
        of: Operand,
        pattern: Operand,
        escape: char,
        collation: Collation,
        to: Reg,
    },
}

/// Operations one after the other.
#[derive(Clone, Debug, Default)]
pub struct Program(pub Vec<Op>);

impl Program {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Computes a single value, for which there are no rows, in `width` registers.
    pub fn once(&self, cx: &mut Context<'_>, value: &Operand, width: usize) -> Result<OwnedValue> {
        if self.is_empty()
            && let Operand::Const(v) = value
        {
            return Ok(v.clone());
        }
        let arena = Arena::new(usize::MAX);
        let mut values = vec![Value::NULL; width];
        let mut t = Table {
            values: &mut values,
            width,
            end: u32::MAX,
            failed: None,
        };
        self.run(cx, &arena, &mut t, &[0])?;
        cx.pass(0);
        match t.failed {
            Some(e) => Err(e),
            None => Ok(value.value(&cx.params, &values).to_owned()),
        }
    }

    /// Computes the registers of a single row, which is the one with this number, from 1, for
    /// functions that ask.
    pub fn row<'a>(
        &self,
        cx: &mut Context<'_>,
        arena: &'a Arena,
        values: &mut [Value<'a>],
        number: u64,
    ) -> Result<()> {
        cx.before = number - 1;
        let width = values.len();
        let mut t = Table {
            values,
            width,
            end: u32::MAX,
            failed: None,
        };
        self.run(cx, arena, &mut t, &[0])?;
        cx.pass(0);
        t.failed.map_or(Ok(()), Err)
    }

    /// Computes the registers for the selected rows.
    pub fn run<'a>(
        &self,
        cx: &mut Context<'_>,
        arena: &'a Arena,
        t: &mut Table<'_, 'a>,
        selection: &[u32],
    ) -> Result<()> {
        if selection.is_empty() {
            return Ok(());
        }
        for op in &self.0 {
            op.run(cx, arena, t, selection)?;
        }
        Ok(())
    }
}

/// Calls `f` for the selected rows that count, with their registers.
#[inline]
fn each<'a>(
    t: &mut Table<'_, 'a>,
    selection: &[u32],
    to: Reg,
    mut f: impl FnMut(&[Value<'a>]) -> Value<'a>,
) {
    for &i in selection {
        if i >= t.end {
            break;
        }
        let row = t.row(i);
        row[to as usize] = f(row);
    }
}

impl Op {
    fn run<'a>(
        &self,
        cx: &mut Context<'_>,
        arena: &'a Arena,
        t: &mut Table<'_, 'a>,
        selection: &[u32],
    ) -> Result<()> {
        match self {
            Op::Move { from, to } => {
                let from = from.get(cx, arena)?;
                each(t, selection, *to, |row| *from.of(row));
            }
            Op::Call {
                f,
                strict,
                args,
                text,
                to,
            } => {
                let how = (*strict, text, *to);
                call(f, how, args, cx, arena, t, selection)?;
            }
            Op::Ready {
                f,
                strict,
                args,
                text,
                to,
            } => {
                let how = (*strict, text, *to);
                let f = |cx: &mut Context<'_>, arena, args: &[Value<'a>]| f.call(cx, arena, args);
                call(f, how, args, cx, arena, t, selection)?;
            }
            Op::Pair {
                kernel,
                f,
                strict,
                args: [l, r],
                to,
            } => {
                let (l, r) = (l.get(cx, arena)?, r.get(cx, arena)?);
                let p = Pairs {
                    selection,
                    strict: *strict,
                    to: *to,
                };
                kernel.run(cx, t, &p, (&l, &r), |cx, args| f(cx, arena, &args));
            }
            Op::IsNull { of, not, to } => {
                let of = of.get(cx, arena)?;
                each(t, selection, *to, |row| {
                    Value::int((of.of(row).is_null() != *not) as i64)
                });
            }
            Op::Not { of, to } => {
                let of = of.get(cx, arena)?;
                each(t, selection, *to, |row| match of.of(row) {
                    v if v.is_null() => Value::NULL,
                    v => Value::int((v.n == 0) as i64),
                });
            }
            Op::And {
                left,
                rest,
                right,
                to,
            } => logic((left, rest, right, *to), false, cx, arena, t, selection)?,
            Op::Or {
                left,
                rest,
                right,
                to,
            } => logic((left, rest, right, *to), true, cx, arena, t, selection)?,
            Op::Present { of, rest, to } => present(of, rest, *to, cx, arena, t, selection)?,
            Op::Test { of, to } => {
                let (end, failed) = (t.end, t.failed.take());
                cx.quietly(|cx| of.0.run(cx, arena, t, selection))?;
                let sure = std::mem::replace(&mut t.end, end);
                t.failed = failed;
                let of = of.1.get(cx, arena)?;
                for &i in selection.iter().take_while(|&&i| i < end) {
                    let row = t.row(i);
                    row[*to as usize] = Value::int((i < sure && holds(of.of(row))) as i64);
                }
            }
            Op::Case { arms, other, to } => case(arms, other, *to, cx, arena, t, selection)?,
            Op::Among { of, set, to } => {
                let of = of.get(cx, arena)?;
                let mut key = vec![];
                each(t, selection, *to, |row| {
                    let v = of.of(row);
                    if v.is_null() {
                        return Value::NULL;
                    }
                    key.clear();
                    crate::key::append(&mut key, v);
                    if set.keys.contains(&key[..]) {
                        Value::int(1)
                    } else if set.has_null {
                        Value::NULL
                    } else {
                        Value::int(0)
                    }
                });
            }
            Op::Like {
                of,
                pattern,
                escape,
                collation,
                to,
            } => {
                let (of, pattern) = (of.get(cx, arena)?, pattern.get(cx, arena)?);
                let Got::One(pattern) = pattern else {
                    return Err(Error::Plan("the pattern is not a constant"));
                };
                if pattern.is_null() {
                    each(t, selection, *to, |_| Value::NULL);
                    return Ok(());
                }
                let like = Like::new(pattern.text(arena), *escape, *collation);
                each(t, selection, *to, |row| match of.of(row) {
                    v if v.is_null() => Value::NULL,
                    v => Value::int(like.matches(v.text(arena)) as i64),
                });
            }
        }
        Ok(())
    }
}

/// Calls `f` for each row. `text` is what texts that it returns are, as in `Op::Call`.
fn call<'a>(
    f: impl Fn(&mut Context<'_>, &'a Arena, &[Value<'a>]) -> Result<Value<'a>>,
    (strict, text, to): (bool, &Option<(Kind, Collation)>, Reg),
    args: &[Operand],
    cx: &mut Context<'_>,
    arena: &'a Arena,
    t: &mut Table<'_, 'a>,
    selection: &[u32],
) -> Result<()> {
    let args: SmallVec<[Got; 4]> = args
        .iter()
        .map(|a| a.get(cx, arena))
        .collect::<Result<_>>()?;
    let mut values: SmallVec<[Value; 4]> = SmallVec::from_elem(Value::NULL, args.len());
    for &i in selection {
        if i >= t.end {
            break;
        }
        let row = t.row(i);
        for (v, a) in values.iter_mut().zip(&args) {
            *v = *a.of(row);
        }
        if strict && values.iter().any(Value::is_null) {
            row[to as usize] = Value::NULL;
            continue;
        }
        cx.row = i;
        match f(cx, arena, &values) {
            Ok(mut v) => {
                if let (Some((kind, c)), true) = (text, v.is_text()) {
                    v = Value::text_of(*kind, v.s);
                    if *kind == Kind::String {
                        v = v.collated(*c);
                    }
                }
                row[to as usize] = v;
            }
            Err(e) => t.fail(i, e),
        }
    }
    Ok(())
}

/// AND, or with `or` OR: `or` is the value of the left side that decides alone.
fn logic<'a>(
    (left, rest, right, to): (&Operand, &Program, &Operand, Reg),
    or: bool,
    cx: &mut Context<'_>,
    arena: &'a Arena,
    t: &mut Table<'_, 'a>,
    selection: &[u32],
) -> Result<()> {
    let left = left.get(cx, arena)?;
    let mut open = cx.list();
    for &i in selection {
        if i >= t.end {
            break;
        }
        let row = t.row(i);
        let l = *left.of(row);
        if !l.is_null() && (l.n != 0) == or {
            row[to as usize] = Value::int(or as i64);
        } else {
            open.push(i);
        }
    }
    rest.run(cx, arena, t, &open)?;
    let right = right.get(cx, arena)?;
    each(t, &open, to, |row| {
        let (l, r) = (left.of(row), right.of(row));
        if !r.is_null() && (r.n != 0) == or {
            Value::int(or as i64)
        } else if l.is_null() || r.is_null() {
            Value::NULL
        } else {
            Value::int(!or as i64)
        }
    });
    cx.give_list(open);
    Ok(())
}

fn present<'a>(
    of: &[Operand],
    rest: &Program,
    to: Reg,
    cx: &mut Context<'_>,
    arena: &'a Arena,
    t: &mut Table<'_, 'a>,
    selection: &[u32],
) -> Result<()> {
    let of: SmallVec<[Got; 2]> = of.iter().map(|o| o.get(cx, arena)).collect::<Result<_>>()?;
    let mut is_missing = |i: u32| {
        if i >= t.end {
            return false;
        }
        let row = t.row(i);
        let missing = of.iter().any(|o| o.of(row).is_null());
        if missing {
            row[to as usize] = Value::NULL;
        }
        missing
    };
    let Some(first) = selection.iter().position(|&i| is_missing(i)) else {
        return rest.run(cx, arena, t, selection);
    };
    let mut open = cx.list();
    open.extend_from_slice(&selection[..first]);
    open.extend(selection[first + 1..].iter().filter(|i| !is_missing(**i)));
    rest.run(cx, arena, t, &open)?;
    cx.give_list(open);
    Ok(())
}

fn case<'a>(
    arms: &[Arm],
    (last, other): &(Program, Operand),
    to: Reg,
    cx: &mut Context<'_>,
    arena: &'a Arena,
    t: &mut Table<'_, 'a>,
    selection: &[u32],
) -> Result<()> {
    let (mut open, mut taken) = (cx.list(), cx.list());
    open.extend_from_slice(selection);
    for arm in arms {
        if open.is_empty() {
            break;
        }
        arm.when.run(cx, arena, t, &open)?;
        let test = arm.test.get(cx, arena)?;
        taken.clear();
        open.retain(|&i| {
            if i >= t.end {
                return false;
            }
            let v = test.of(t.row(i));
            let takes = if arm.present { !v.is_null() } else { holds(v) };
            if takes {
                taken.push(i);
            }
            !takes
        });
        arm.then.run(cx, arena, t, &taken)?;
        let value = arm.value.get(cx, arena)?;
        each(t, &taken, to, |row| *value.of(row));
    }
    last.run(cx, arena, t, &open)?;
    let value = other.get(cx, arena)?;
    each(t, &open, to, |row| *value.of(row));
    cx.give_list(open);
    cx.give_list(taken);
    Ok(())
}
