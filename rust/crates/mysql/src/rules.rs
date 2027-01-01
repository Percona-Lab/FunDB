//! What the definition of a table says about its rows: values that are computed from others, and
//! conditions that must hold. Statements that change rows do this work before the store gets them.

use crate::ddl::{row_of, stored};
use crate::emit::{Layout, Leaf};
use crate::error::error;
use crate::expr::{Arm, Build, Column, Expr, Node};
use crate::front::{Cx, Front};
use crate::listing::ERROR;
use crate::scope::{Binder, Scope};
use crate::types::Type;
use crate::value::truth;
use crate::write::{about, store};
use fundb_engine::{Op, Operand, Program, Reg, Result, Work};
use fundb_store::catalog::Table as Definition;
use fundb_store::table::Table;
use fundb_store::{Arena, Kind, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The scale of the NULL that stands for DEFAULT of a column whose value is computed.
pub const COMPUTED: u8 = 2;

pub fn computed() -> Expr {
    Expr::constant(&Value::number_of(Kind::Null, COMPUTED, 0))
}

pub fn is_computed(v: &Value) -> bool {
    v.is_null() && v.scale == COMPUTED
}

/// A column whose value is computed. The expression reads the row as source 0.
struct Rule {
    column: usize,
    e: Expr,
    reads: BTreeSet<usize>,
    generated: bool,
}

struct Check {
    name: Box<str>,
    /// To whose definition it belongs, in MariaDB.
    column: Box<str>,
    e: Expr,
    reads: BTreeSet<usize>,
}

/// The rules of a table. Each comes after those that it depends on.
#[derive(Default)]
pub struct Rules {
    computed: Vec<Rule>,
    checks: Vec<Check>,
}

/// A row that is being made.
pub struct Row<'r> {
    pub table: &'r Table,
    /// The number of the table for functions.
    pub number: usize,
    pub first: Reg,
    /// Values that do not fit are made to.
    pub adjust: bool,
    /// A row that violates a check is left out with a warning.
    pub ignore: bool,
}

fn reads(e: &Expr) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    e.walk(&mut |e| {
        if let Node::Column(c) = &e.node {
            out.insert(c.column as usize);
        }
    });
    out
}

impl Binder<'_> {
    /// Reads the expressions in the definition of a table.
    pub fn rules(&mut self, name: &str, def: &Definition) -> Result<Rules> {
        let mut out = Rules::default();
        let computes = |c: &fundb_store::catalog::Column| {
            !c.generated.is_empty() || !c.default_expr.is_empty()
        };
        if def.checks.is_empty() && !def.columns.iter().any(computes) {
            return Ok(out);
        }
        let mut scope = Scope {
            closed: true,
            ..Scope::default()
        };
        scope
            .block
            .sources
            .push(row_of(name, def).zoned(&def.columns, self.build.zoned));
        self.scopes.push(scope);
        let done = self.read_rules(def, &mut out);
        self.scopes.pop();
        done.map(|()| out)
    }

    fn read_rules(&mut self, def: &Definition, out: &mut Rules) -> Result<()> {
        let mut rules = vec![];
        for (column, c) in def.columns.iter().enumerate() {
            let generated = !c.generated.is_empty();
            let text = if generated {
                &c.generated
            } else {
                &c.default_expr
            };
            if text.is_empty() {
                continue;
            }
            self.clause(if generated {
                "generated column function"
            } else {
                "default value expression"
            });
            let e = self.expr(&stored::parsed(text)?)?;
            let e = self.build.for_column(e, c.kind);
            rules.push(Rule {
                column,
                reads: reads(&e),
                e,
                generated,
            });
        }
        let mut done = BTreeSet::new();
        while !rules.is_empty() {
            let waits: BTreeSet<usize> = rules.iter().map(|r| r.column).collect();
            let ready = rules
                .iter()
                .position(|r| r.reads.iter().all(|c| !waits.contains(c)));
            // There is always one, as definitions are checked. If not, the value is that of before.
            let r = rules.remove(ready.unwrap_or(0));
            done.insert(r.column);
            out.computed.push(r);
        }
        for c in def.checks.iter().filter(|c| !c.not_enforced) {
            self.clause("check constraint expression");
            let e = self.expr(&stored::parsed(&c.expr)?)?;
            let reads = reads(&e);
            out.checks.push(Check {
                name: c.name.as_str().into(),
                column: c.column.as_str().into(),
                e,
                reads,
            });
        }
        Ok(())
    }
}

/// How a column of a new row gets its value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Given {
    No,
    /// By the statement, which may ask for the default.
    Perhaps,
    Yes,
}

impl Rules {
    /// Makes the layout tell where the columns of a row are, and calls `f`.
    fn within<T>(
        layout: &mut Layout,
        row: &Row,
        other: &BTreeMap<usize, Reg>,
        f: impl FnOnce(&mut Layout) -> T,
    ) -> T {
        let at = |c: usize| other.get(&c).copied().unwrap_or(row.first + c as Reg);
        let columns = 0..row.table.def.columns.len();
        let here = columns.map(|c| (Leaf::Column(0, c as u32), Operand::Reg(at(c))));
        let was = std::mem::replace(&mut layout.at, here.collect());
        let out = f(layout);
        layout.at = was;
        out
    }

    /// Computes what a new row lacks.
    pub fn fill(
        &self,
        b: &Build,
        layout: &mut Layout,
        ops: &mut Vec<Op>,
        row: &Row,
        given: impl Fn(usize) -> Given,
    ) -> Result<()> {
        Self::within(layout, row, &BTreeMap::new(), |layout| {
            for r in &self.computed {
                let how = if r.generated {
                    Given::No
                } else {
                    given(r.column)
                };
                let to = row.first + r.column as Reg;
                match how {
                    Given::Yes => {}
                    Given::No => r.compute(b, layout, ops, row, to)?,
                    Given::Perhaps => {
                        let t = Type::of_column(&row.table.def.columns[r.column]).nullable();
                        let own = Expr {
                            t,
                            deps: 1,
                            origin: Default::default(),
                            node: Node::Column(Column {
                                source: 0,
                                column: r.column as u32,
                                name: "".into(),
                                local: false,
                            }),
                        };
                        let when = b.call(Type::TRUTH, asks, vec![own.clone()]);
                        let then = Some(b.call(t, store, vec![r.e.clone(), r.about(row)]));
                        let e = b.case(vec![Arm { when, then }], own, t);
                        let from = layout.emit(&e, ops)?;
                        ops.push(Op::Move { from, to });
                    }
                }
            }
            Ok(())
        })
    }

    /// Computes what depends on columns that a statement changes. `stamps` are columns that get
    /// another value if the row changes at all, and where that is; what depends on them is added.
    #[expect(clippy::too_many_arguments)]
    pub fn refresh(
        &self,
        b: &Build,
        layout: &mut Layout,
        ops: &mut Vec<Op>,
        row: &Row,
        mut changed: BTreeSet<usize>,
        defaults: &BTreeSet<usize>,
        stamps: &mut BTreeMap<usize, Reg>,
    ) -> Result<BTreeSet<usize>> {
        let touches = |r: &BTreeSet<usize>, by: &BTreeSet<usize>| !r.is_disjoint(by);
        for r in &self.computed {
            let asked = defaults.contains(&r.column);
            if !asked && !(r.generated && touches(&r.reads, &changed)) {
                continue;
            }
            let to = row.first + r.column as Reg;
            let none = BTreeMap::new();
            Self::within(layout, row, &none, |l| r.compute(b, l, ops, row, to))?;
            changed.insert(r.column);
        }
        if stamps.is_empty() {
            return Ok(changed);
        }
        for r in self.computed.iter().filter(|r| r.generated) {
            if r.reads.iter().any(|c| stamps.contains_key(c)) {
                let to = layout.register();
                Self::within(layout, row, stamps, |l| r.compute(b, l, ops, row, to))?;
                stamps.insert(r.column, to);
            }
        }
        changed.extend(stamps.keys());
        Ok(changed)
    }

    /// Checks the row, all of it or only what reads one of some columns.
    pub fn check(
        &self,
        b: &Build,
        layout: &mut Layout,
        row: &Row,
        changed: Option<&BTreeSet<usize>>,
        stamps: &BTreeMap<usize, Reg>,
    ) -> Result<Vec<Work>> {
        let mut out = vec![];
        for c in &self.checks {
            if changed.is_some_and(|by| c.reads.is_disjoint(by)) {
                continue;
            }
            let why = Expr::constant(&Value::string(b.violation(row.table, c).as_bytes()));
            let flag = Expr::info(row.ignore as i64);
            let schema = matches!(&c.e.node, Node::Call(c) if c.ready.as_ref()
                .is_some_and(|r| r.name() == "json_schema_valid"));
            let args = vec![c.e.clone(), why, flag, Expr::info(schema as i64)];
            let e = b.session(Type::TRUTH, violated, args, 0);
            let (program, o) = Self::within(layout, row, stamps, |l| l.program(&e))?;
            out.push(match row.ignore {
                true => Work::Filter(program, o),
                false => Work::Compute(Program(program.0)),
            });
        }
        Ok(out)
    }
}

impl Rule {
    fn about(&self, row: &Row) -> Expr {
        about(row.number, self.column, row.adjust as i64)
    }

    fn compute(
        &self,
        b: &Build,
        layout: &mut Layout,
        ops: &mut Vec<Op>,
        row: &Row,
        to: Reg,
    ) -> Result<()> {
        let t = Type::of_column(&row.table.def.columns[self.column]).nullable();
        let e = b.session(t, store, vec![self.e.clone(), self.about(row)], 0);
        let from = layout.emit(&e, ops)?;
        ops.push(Op::Move { from, to });
        Ok(())
    }
}

impl Build {
    fn violation(&self, t: &Table, c: &Check) -> String {
        if !self.modes.is_maria() {
            return format!("Check constraint '{}' is violated.", c.name);
        }
        let of = match &c.column[..] {
            "" => String::new(),
            _ => format!("{}.", t.name),
        };
        let (name, schema) = (&c.name, &t.schema);
        format!("CONSTRAINT `{of}{name}` failed for `{schema}`.`{}`", t.name)
    }
}

fn asks<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::int(is_computed(&a[0]) as i64))
}

/// Whether a row may be stored: an error or a warning if a condition does not hold.
fn violated<'a>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if a[0].is_null() || truth(&a[0]) {
        return Ok(Value::int(1));
    }
    let text = String::from_utf8_lossy(a[1].s).into_owned();
    let code = if text.starts_with("CONSTRAINT") {
        4025
    } else {
        3819
    };
    if a[3].n != 0 {
        let why = format!("{}.", cx.front::<Front>()?.shared().unfit);
        cx.warn(3934 | ERROR, why);
    }
    if a[2].n == 0 {
        return Err(error(code, text));
    }
    cx.warn(code, text);
    Ok(Value::int(0))
}
