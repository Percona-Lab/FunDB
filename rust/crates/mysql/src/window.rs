//! Window functions: how they are bound and planned.

use crate::bind::bare;
use crate::compare::{key, keys};
use crate::emit::Leaf;
use crate::error::{error, unsupported};
use crate::expr::{AGGREGATE, Expr, Node, OUTER, Origin};
use crate::functions;
use crate::plan::{Planner, aggregate_of};
use crate::query::{AggregateKind, Block, Bound, Frame, Over, Window, Windowed};
use crate::scope::{Binder, FIELDS, ORDER};
use crate::stage::Stage;
use crate::types::Type;
use fundb_engine::steps::{self, SortKey};
use fundb_engine::{Error, Operand, Raised, Result};
use fundb_parser::{
    BoundType, ByItem, Expr as Ast, FrameBound, FrameType, TimeUnitType, WindowFuncExpr, WindowSpec,
};
use fundb_store::Kind;
use std::sync::Arc;

const UNNAMED: &str = "<unnamed window>";
const NUMBER: Type = Type::of(Kind::Uint).length(21).always();
const SHARE: Type = Type::of(Kind::Float).always();

/// What the window functions of a query can refer to.
#[derive(Clone, Default)]
pub struct Named {
    /// The windows of the WINDOW clause.
    pub specs: Arc<[WindowSpec]>,
    /// The window whose specification is being bound.
    inside: Option<Arc<str>>,
    /// The arguments of a window function are being bound.
    arguments: bool,
}

/// A window with all that it has from others.
struct Spec<'a> {
    name: String,
    partition: &'a [ByItem],
    order: &'a [ByItem],
    frame: Option<&'a fundb_parser::FrameClause>,
}

fn named<'a>(specs: &'a [WindowSpec], name: &str) -> Result<&'a WindowSpec> {
    let found = specs.iter().find(|s| *s.name.l().as_str() == *name);
    found.ok_or_else(|| error(3579, format!("Window name '{name}' is not defined.")))
}

/// `depth` is how many windows refer to this one, each through the next.
fn resolved<'a>(specs: &'a [WindowSpec], w: &'a WindowSpec, depth: usize) -> Result<Spec<'a>> {
    let name = match w.name.o().as_str() {
        n if n.is_empty() => UNNAMED.to_owned(),
        n => n.into_owned(),
    };
    if depth > specs.len() {
        let text = "There is a circularity in the window dependency graph.";
        return Err(error(3580, text));
    }
    let partition = w.partition_by.as_ref().map_or(&[][..], |p| &p.items);
    let order = w.order_by.as_ref().map_or(&[][..], |o| &o.items);
    let frame = w.frame.as_deref();
    if w.only_alias {
        return resolved(specs, named(specs, &w.name.l().as_str())?, depth + 1);
    }
    if w.ref_.is_empty() {
        return Ok(Spec {
            name,
            partition,
            order,
            frame,
        });
    }
    let of = resolved(specs, named(specs, &w.ref_.l().as_str())?, depth + 1)?;
    if !partition.is_empty() {
        let text = "A window which depends on another cannot define partitioning.";
        return Err(error(3581, text));
    }
    if of.frame.is_some() {
        let text = format!(
            "Window '{}' has a frame definition, so cannot be referenced by another window.",
            of.name
        );
        return Err(error(3582, text));
    }
    if !order.is_empty() && !of.order.is_empty() {
        let text = format!(
            "Window '{name}' cannot inherit '{}' since both contain an ORDER BY clause.",
            of.name
        );
        return Err(error(3583, text));
    }
    Ok(Spec {
        name,
        partition: of.partition,
        order: if order.is_empty() { of.order } else { order },
        frame,
    })
}

/// Checks the windows of a WINDOW clause.
pub fn check(specs: &[WindowSpec]) -> Result<()> {
    specs
        .iter()
        .try_for_each(|w| resolved(specs, w, 0).map(drop))
}

impl Binder<'_> {
    pub fn window_function(&mut self, x: &WindowFuncExpr) -> Result<Expr> {
        let name = x.name.as_str().to_ascii_lowercase();
        let s = self.scope();
        if let Some(w) = &s.named.inside {
            let text =
                format!("You cannot nest a window function in the specification of window '{w}'.");
            return Err(error(3595, text));
        }
        if !matches!(s.clause, FIELDS | ORDER) || s.inside || s.named.arguments || !s.aggregates {
            let text = format!("You cannot use the window function '{name}' in this context.'");
            return Err(error(3593, text));
        }
        if self.build.modes.is_maria()
            && let "json_arrayagg" | "json_objectagg" | "group_concat" = &name[..]
        {
            let name = name.to_ascii_uppercase();
            let text = format!(
                "This version of MariaDB doesn't yet support '{name}() aggregate as window function'"
            );
            return Err(error(1235, text));
        }
        for (is, what) in [
            (x.distinct, "<window function>(DISTINCT ..)"),
            (x.ignore_null, "IGNORE NULLS"),
            (x.from_last, "FROM LAST"),
        ] {
            if is {
                return Err(unsupported(what));
            }
        }
        let specs = self.scope().named.specs.clone();
        let spec = resolved(&specs, &x.spec, 0)?;
        let window = self.window(&spec)?;
        let frame = self.frame(&spec)?;
        self.scope().named.arguments = true;
        let args = self.all(&x.args);
        self.scope().named.arguments = false;
        let args = args?;
        let wrong = || error(1210, format!("Incorrect arguments to {name}"));
        let mut args = args.into_iter();
        let mut next = || args.next().ok_or_else(wrong);
        let (over, t, args) = match &name[..] {
            "row_number" => (Over::RowNumber, NUMBER, vec![]),
            "rank" => (Over::Rank, NUMBER, vec![]),
            "dense_rank" => (Over::DenseRank, NUMBER, vec![]),
            "cume_dist" => (Over::CumulativeShare, SHARE, vec![]),
            "percent_rank" => (Over::PercentRank, SHARE, vec![]),
            "ntile" => {
                let n = counting(next()?, 1).ok_or_else(wrong)?;
                (Over::Tile, NUMBER, vec![n])
            }
            "lag" | "lead" => {
                let of = next()?;
                let by = next().unwrap_or_else(|_| Expr::info(1));
                let by = counting(by, 0).ok_or_else(wrong)?;
                let other = next().unwrap_or_else(|_| Expr::null());
                let mut t = of.t.merge(other.t);
                (t.not_null, t.truth) = (false, false);
                let (of, other) = (self.build.given(of, t), self.build.given(other, t));
                let after = name == "lead";
                (Over::Shifted { after }, t, vec![of, by, other])
            }
            "first_value" | "last_value" | "nth_value" => {
                let of = next()?;
                let (mut t, mut args) = (of.t, vec![of]);
                (t.not_null, t.truth) = (false, false);
                let over = match &name[..] {
                    "first_value" => Over::First,
                    "last_value" => Over::Last,
                    _ => {
                        args.push(counting(next()?, 1).ok_or_else(wrong)?);
                        Over::Nth
                    }
                };
                (over, t, args)
            }
            _ => return self.aggregate_over(&name, args.collect(), (window, frame)),
        };
        Ok(self.add_windowed(
            Windowed {
                over,
                args,
                frame,
                window,
            },
            t,
        ))
    }

    fn add_windowed(&mut self, w: Windowed, t: Type) -> Expr {
        let list = &mut self.scope().block.windowed;
        list.push(w);
        Expr {
            t,
            node: Node::Windowed(list.len() as u32 - 1),
            deps: AGGREGATE,
            origin: Origin::Computed,
        }
    }

    /// An aggregate of a window. What `made_aggregate` makes of it can have several ones, or
    /// compute something from them.
    fn aggregate_over(
        &mut self,
        name: &str,
        args: Vec<Expr>,
        (window, frame): (u32, Frame),
    ) -> Result<Expr> {
        let others = std::mem::take(&mut self.scope().block.aggregates);
        let made = self.made_aggregate(name, args, false);
        let own = std::mem::replace(&mut self.scope().block.aggregates, others);
        let mut e = made?;
        let args: Vec<Vec<Expr>> = own.iter().map(|a| a.args.clone()).collect();
        let base = self.scope().block.windowed.len() as u32;
        for mut a in own {
            if let Some(n) = a.same_as.take() {
                a.args = args[n as usize].clone();
            }
            let args = std::mem::take(&mut a.args);
            self.scope().block.windowed.push(Windowed {
                over: Over::Aggregate(a),
                args,
                frame: frame.clone(),
                window,
            });
        }
        e.change(&mut |e| {
            if let Node::Aggregate(n) = e.node {
                (e.node, e.origin) = (Node::Windowed(base + n), Origin::Computed);
            }
        });
        Ok(e)
    }

    /// Binds something of the specification of a window.
    fn of_window<T>(&mut self, name: &str, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let s = self.scope();
        s.named.inside = Some(name.into());
        let aliases = std::mem::replace(&mut s.aliases, false);
        let done = f(self);
        let s = self.scope();
        (s.named.inside, s.aliases) = (None, aliases);
        done
    }

    /// The number of the window with this partition and order.
    fn window(&mut self, spec: &Spec) -> Result<u32> {
        let bind = |b: &mut Self, i: &ByItem| {
            if let Ast::Position(_) = bare(&i.expr) {
                let text = format!(
                    "Window '{}': ORDER BY or PARTITION BY uses legacy position indication which is not supported, use expression.",
                    spec.name
                );
                return Err(error(3592, text));
            }
            let before = b.scope().loose.len();
            let e = b.expr(&i.expr)?;
            if !matches!(bare(&i.expr), Ast::ColumnName(_)) {
                let text: Arc<str> = b.canonical(&i.expr).into();
                for l in &mut b.scope().loose[before..] {
                    l.item = Some(text.clone());
                }
            }
            if e.deps & OUTER != 0 {
                let text = format!(
                    "Outer reference {} in window's ORDER BY or PARTITION BY clause not allowed.",
                    crate::bind::restored(&i.expr).replace('`', "")
                );
                return Err(error(6432, text));
            }
            Ok((e, i.desc))
        };
        let (partition, order) = self.of_window(&spec.name, |b| {
            let partition: Result<Vec<_>> = spec.partition.iter().map(|i| bind(b, i)).collect();
            let order: Result<Vec<_>> = spec.order.iter().map(|i| bind(b, i)).collect();
            Ok((partition?, order?))
        })?;
        let partition = partition.into_iter().map(|(e, _)| e).collect();
        let window = Window { partition, order };
        let list = &mut self.scope().block.windows;
        let text = format!("{window:?}");
        let known = list.iter().position(|w| format!("{w:?}") == text);
        Ok(known.unwrap_or_else(|| {
            list.push(window);
            list.len() - 1
        }) as u32)
    }

    fn frame(&mut self, spec: &Spec) -> Result<Frame> {
        let Some(f) = spec.frame else {
            let last = match spec.order.is_empty() {
                true => Bound::Unbounded,
                false => Bound::Peers,
            };
            return Ok(Frame {
                first: Bound::Unbounded,
                last,
            });
        };
        let of = |text: &str| format!("Window '{}'{text}", spec.name);
        let wrong = || {
            let text = ": frame start or end is negative, NULL or of non-integral type";
            error(3586, of(text))
        };
        let (start, end) = (&f.extent.start, &f.extent.end);
        if start.un_bounded && start.type_ == BoundType::Following {
            return Err(error(
                3584,
                of(": frame start cannot be UNBOUNDED FOLLOWING."),
            ));
        }
        if end.un_bounded && end.type_ == BoundType::Preceding {
            return Err(error(
                3585,
                of(": frame end cannot be UNBOUNDED PRECEDING."),
            ));
        }
        if f.type_ == FrameType::Groups {
            return Err(unsupported("GROUPS"));
        }
        let place = |b: &FrameBound| match b.type_ {
            BoundType::Preceding => 0,
            BoundType::CurrentRow => 1,
            BoundType::Following => 2,
        };
        if place(start) > place(end) {
            return Err(wrong());
        }
        let mut bounds = vec![];
        for b in [start, end] {
            let after = b.type_ == BoundType::Following;
            let bound = match (&b.expr, f.type_) {
                _ if b.un_bounded => Bound::Unbounded,
                (None, FrameType::Rows) => Bound::Rows(Expr::info(0), false),
                (None, _) => Bound::Peers,
                (Some(n), FrameType::Rows) => {
                    let n = self.stored(n)?;
                    Bound::Rows(counting(n, 0).ok_or_else(wrong)?, after)
                }
                (Some(n), _) => {
                    let (value, limit) = self.limit(spec, b, n, after)?;
                    Bound::Value(value, limit)
                }
            };
            bounds.push(bound);
        }
        let last = bounds.pop().unwrap_or(Bound::Unbounded);
        let first = bounds.pop().unwrap_or(Bound::Unbounded);
        Ok(Frame { first, last })
    }

    /// The value that the order is by, and what it can be at most, or at least, for a row.
    fn limit(
        &mut self,
        spec: &Spec,
        bound: &FrameBound,
        by: &Ast,
        after: bool,
    ) -> Result<(Expr, Expr)> {
        let wrong = |code, text: &str| {
            let text = format!("Window '{}' with RANGE {text}", spec.name);
            Err(error(code, text))
        };
        const ONE: &str = "N PRECEDING/FOLLOWING frame requires exactly one deterministic ORDER BY expression, of numeric or temporal type";
        let [item] = spec.order else {
            return wrong(3587, ONE);
        };
        let (value, by) =
            self.of_window(&spec.name, |b| Ok((b.expr(&item.expr)?, b.stored(by)?)))?;
        let time = value.t.is_time() || value.t.kind == Kind::Time;
        if !time && !value.t.is_number() {
            return wrong(3587, ONE);
        }
        let interval = bound.unit != TimeUnitType::Invalid;
        if interval && !time {
            return wrong(
                3589,
                "frame has ORDER BY expression of numeric type, INTERVAL bound value not allowed.",
            );
        }
        if time && !interval {
            return wrong(
                3588,
                "frame has ORDER BY expression of datetime type. Only INTERVAL bound value allowed.",
            );
        }
        let adds = after != item.desc;
        let b = &mut self.build;
        if time {
            let limit = functions::add_interval(b, value.clone(), by, bound.unit, !adds)?;
            return Ok((value, limit));
        }
        // As DECIMAL it does not leave the range of its type.
        let wide = match value.t.is_integer() {
            true => crate::compare::scaled(b, value.clone(), 0),
            false => value.clone(),
        };
        let limit = functions::arithmetic(b, if adds { b'+' } else { b'-' }, wide, by);
        Ok(keys(b, &value, &limit).unwrap_or_else(|| {
            let float = Type::of(Kind::Float);
            (b.given(value, float), b.given(limit, float))
        }))
    }
}

/// An integer that is the same for all rows and not below `least`, or a parameter.
fn counting(e: Expr, least: i64) -> Option<Expr> {
    let right = match &e.node {
        Node::Const(v) => v.get().is_integer() && v.get().as_int() >= least,
        Node::Param(_) => true,
        _ => false,
    };
    right.then_some(e)
}

impl Block {
    /// Calls `f` for the expressions of the windows from number `from` on.
    pub fn in_windows<'e>(&'e self, from: usize, f: &mut dyn FnMut(&'e Expr)) {
        for w in &self.windows[from..] {
            w.partition.iter().for_each(&mut *f);
            w.order.iter().for_each(|o| f(&o.0));
        }
        let later = |w: &&Windowed| w.window as usize >= from;
        for w in self.windowed.iter().filter(later) {
            w.args.iter().for_each(&mut *f);
            for b in [&w.frame.first, &w.frame.last] {
                match b {
                    Bound::Value(value, limit) => {
                        f(value);
                        f(limit);
                    }
                    Bound::Rows(by, _) => f(by),
                    _ => {}
                }
            }
        }
    }
}

impl Window {
    /// How its rows have to be sorted.
    pub fn sorted_by(&self) -> Vec<(Expr, bool)> {
        let partition = self.partition.iter().map(|e| (e.clone(), false));
        partition.chain(self.order.iter().cloned()).collect()
    }
}

impl Planner<'_> {
    /// Computes the functions of all windows of a block. `after` is what comes later. The rows
    /// have the order of the first window already if `sorted`.
    pub fn windows(
        &mut self,
        mut stage: Stage,
        b: &Block,
        after: &[&Expr],
        sorted: bool,
    ) -> Result<Stage> {
        // A window whose order begins like that of the one before needs no order of its own.
        let mut have: Option<String> = None;
        let by: Vec<Vec<(Expr, bool)>> = b.windows.iter().map(Window::sorted_by).collect();
        let text = |by: &[(Expr, bool)]| {
            by.iter()
                .map(|(e, d)| format!("{:?} {d};", key(self.build, e).node))
                .collect::<String>()
        };
        let texts: Vec<String> = by.iter().map(|b| text(b)).collect();
        for (i, w) in b.windows.iter().enumerate() {
            let fits = have.as_ref().is_some_and(|h| h.starts_with(&texts[i]));
            if !fits && !(i == 0 && sorted) {
                let mut later = after.to_vec();
                b.in_windows(i, &mut |e| later.push(e));
                stage = self.ordered(stage, b, &by[i], &later)?;
                have = Some(texts[i].clone());
            }
            self.window(&mut stage, b, (i, w))?;
        }
        Ok(stage)
    }

    /// Sorts rows and keeps what `after` needs.
    fn ordered(
        &mut self,
        mut stage: Stage,
        b: &Block,
        by: &[(Expr, bool)],
        after: &[&Expr],
    ) -> Result<Stage> {
        let mut keys = vec![];
        for (e, descends) in by.iter().filter(|(e, _)| !e.is_fixed()) {
            self.ready(&mut stage, b, e)?;
            keys.push(SortKey {
                of: stage.compute(&key(self.build, e))?,
                descends: *descends,
            });
        }
        if keys.is_empty() {
            return Ok(stage);
        }
        self.resorted(stage, b, keys, after, vec![], None)
            .map(|(stage, _)| stage)
    }

    fn window(&mut self, stage: &mut Stage, b: &Block, (i, w): (usize, &Window)) -> Result<()> {
        let list = b.windowed.iter().enumerate();
        let own: Vec<_> = list.filter(|(_, f)| f.window as usize == i).collect();
        let mut keys = |of: &mut dyn Iterator<Item = &Expr>| -> Result<Vec<Operand>> {
            of.map(|e| {
                self.ready(stage, b, e)?;
                stage.compute(&key(self.build, e))
            })
            .collect()
        };
        let partition = keys(&mut w.partition.iter())?;
        let order = keys(&mut w.order.iter().map(|o| &o.0))?;
        let descends = w.order.first().is_some_and(|o| o.1);
        let mut functions = vec![];
        for (_, f) in &own {
            functions.push(self.function(stage, b, f, descends)?);
        }
        let first = stage.layout.registers(own.len());
        let functions: Vec<_> = functions.into_iter().zip(first..).collect();
        for ((n, _), (_, r)) in own.iter().zip(&functions) {
            let leaf = Leaf::Windowed(*n as u32);
            stage.layout.at.insert(leaf, Operand::Reg(*r));
        }
        stage.attach(move |below, pipe| {
            Box::new(steps::Window {
                below,
                partition,
                order,
                functions,
                pipe,
            })
        });
        Ok(())
    }

    fn function(
        &mut self,
        stage: &mut Stage,
        b: &Block,
        f: &Windowed,
        descends: bool,
    ) -> Result<steps::Over> {
        let extreme = matches!(&f.over, Over::Aggregate(a) if matches!(a.kind, AggregateKind::Min | AggregateKind::Max));
        let mut args = vec![];
        for e in &f.args {
            self.ready(stage, b, e)?;
            args.push(if extreme {
                stage.compute(&key(self.build, e))?
            } else {
                stage.compute(e)?
            });
        }
        let mut bound = |b: &Bound| {
            Ok::<_, Error>(match b {
                Bound::Unbounded => steps::Bound::Unbounded,
                Bound::Peers => steps::Bound::Peers,
                Bound::Rows(by, after) => steps::Bound::Rows {
                    by: self.rows(Some(by))?,
                    after: *after,
                },
                Bound::Value(value, limit) => steps::Bound::Value {
                    value: stage.compute(value)?,
                    limit: stage.compute(limit)?,
                    descends,
                },
            })
        };
        let frame = steps::Frame {
            first: bound(&f.frame.first)?,
            last: bound(&f.frame.last)?,
        };
        let wrong = |name| Raised {
            code: 1210,
            text: format!("Incorrect arguments to {name}").into(),
        };
        if let Over::Aggregate(a) = &f.over {
            return Ok(steps::Over::Aggregate(args, aggregate_of(a), frame));
        }
        let mut args = args.into_iter();
        let mut next = || args.next().unwrap_or_else(Operand::null);
        Ok(match f.over {
            Over::RowNumber => steps::Over::RowNumber,
            Over::Rank => steps::Over::Rank,
            Over::DenseRank => steps::Over::DenseRank,
            Over::CumulativeShare => steps::Over::CumulativeShare,
            Over::PercentRank => steps::Over::PercentRank,
            Over::Tile => steps::Over::Tile(next(), wrong("ntile")),
            Over::Shifted { after } => steps::Over::Shifted {
                of: next(),
                by: next(),
                other: next(),
                after,
            },
            Over::First => steps::Over::First(next(), frame),
            Over::Last => steps::Over::Last(next(), frame),
            Over::Nth => steps::Over::Nth(next(), next(), wrong("nth_value"), frame),
            Over::Aggregate(_) => return Err(Error::Plan("an aggregate of a window")),
        })
    }
}
