//! For which rows an expression needs the subqueries in it.

use crate::expr::{Arm, Build, Deps, Expr, Let, Node, Origin, PER_ROW, SUBQUERY, Turns};
use crate::types::Type;
use fundb_engine::Result;
use fundb_parser::deep;
use fundb_store::Value;

/// What the way to a subquery passes.
enum Passed {
    /// A condition without which nobody reads the value.
    Test(Expr),
    /// A value that conditions after it can use.
    Held(u32, Expr),
}

/// Gets the number of a subquery, and the condition for reading its value if there is one.
type Found<'f> = dyn FnMut(u32, Option<&Expr>) -> Result<()> + 'f;

struct Way<'a, 'f> {
    build: &'a Build,
    passed: Vec<Passed>,
    found: &'a mut Found<'f>,
}

/// Calls `found` for the subqueries in `e` in the order in which their values are read, where
/// `e` itself is only read for rows for which `guard` holds.
pub fn subqueries(
    build: &Build,
    e: &Expr,
    guard: Option<&Expr>,
    found: &mut Found<'_>,
) -> Result<()> {
    if e.deps & SUBQUERY == 0 {
        return Ok(());
    }
    let passed = guard.map(|g| Passed::Test(g.clone())).into_iter().collect();
    let mut way = Way {
        build,
        passed,
        found,
    };
    way.visit(e)
}

/// 1 if `e` does not hold, also if it is NULL.
fn unless(b: &Build, e: Expr) -> Expr {
    let arm = Arm {
        when: e,
        then: Some(number(0)),
    };
    b.case(vec![arm], number(1), Type::TRUTH)
}

fn truth(deps: Deps, node: Node) -> Expr {
    Expr {
        t: Type::TRUTH.nullable(),
        deps,
        origin: Origin::Computed,
        node,
    }
}

fn not(e: Expr) -> Expr {
    truth(e.deps, Node::Not(Box::new(e)))
}

fn number(n: i64) -> Expr {
    Expr::constant(&Value::int(n))
}

impl Way<'_, '_> {
    fn visit(&mut self, e: &Expr) -> Result<()> {
        if e.deps & SUBQUERY == 0 {
            return Ok(());
        }
        deep(|| self.pass(e))
    }

    /// Adds a condition for what comes next. One that is different each time is left out, since
    /// it is computed again.
    fn test(&mut self, e: impl FnOnce(&Build) -> Expr) {
        let e = e(self.build);
        if e.deps & PER_ROW == 0 {
            self.passed.push(Passed::Test(e));
        }
    }

    fn pass(&mut self, e: &Expr) -> Result<()> {
        let from = self.passed.len();
        match &e.node {
            Node::Subquery(n) => {
                let guard = self.guard();
                (self.found)(*n, guard.as_ref())?;
            }
            Node::And(l) | Node::Or(l) => {
                let or = matches!(e.node, Node::Or(_));
                for (i, x) in l.iter().enumerate() {
                    if i > 0 && x.deps & SUBQUERY != 0 {
                        self.passed.truncate(from);
                        let before = l[..i].to_vec();
                        self.test(|b| {
                            let before = truth(
                                before.iter().fold(0, |d, e| d | e.deps),
                                match or {
                                    true => Node::Or(before),
                                    false => Node::And(before),
                                },
                            );
                            unless(b, if or { before } else { not(before) })
                        });
                    }
                    self.visit(x)?;
                }
            }
            Node::Case(arms, other) => {
                for a in arms {
                    self.visit(&a.when)?;
                    let when = &a.when;
                    if let Some(then) = &a.then {
                        if then.deps & SUBQUERY != 0 {
                            let to = self.passed.len();
                            self.test(|_| when.clone());
                            self.visit(then)?;
                            self.passed.truncate(to);
                        }
                        self.test(|b| unless(b, when.clone()));
                    } else {
                        self.test(|b| b.is_null(when.clone(), false));
                    }
                }
                self.visit(other)?;
            }
            Node::Call(c) => {
                let stops = c.strict && c.turns != Turns::All;
                self.arguments(&c.args, stops, c.turns)?;
            }
            Node::Compare(c) => self.arguments(&c.sides, !c.null_safe, Turns::InOrder)?,
            Node::Let(l) => {
                self.visit(&l.value)?;
                self.passed.push(Passed::Held(l.number, l.value.clone()));
                self.visit(&l.body)?;
            }
            _ => {
                let mut done = Ok(());
                e.children(&mut |x| {
                    if done.is_ok() {
                        done = self.visit(x);
                    }
                });
                done?;
            }
        }
        self.passed.truncate(from);
        Ok(())
    }

    fn arguments(&mut self, args: &[Expr], stops: bool, turns: Turns) -> Result<()> {
        let mut left = args.iter().filter(|a| a.deps & SUBQUERY != 0).count();
        for i in turns.of(args.len()) {
            let a = &args[i];
            self.visit(a)?;
            left -= (a.deps & SUBQUERY != 0) as usize;
            if left == 0 {
                break;
            }
            if stops && !a.t.not_null {
                self.test(|b| b.is_null(a.clone(), true));
            }
        }
        Ok(())
    }

    /// All conditions that were passed, as one.
    fn guard(&mut self) -> Option<Expr> {
        let mut all: Option<Expr> = None;
        for p in self.passed.iter().rev() {
            all = match (p, all) {
                (Passed::Test(e), None) => Some(e.clone()),
                (Passed::Test(e), Some(rest)) => {
                    let deps = e.deps | rest.deps;
                    Some(truth(deps, Node::And(vec![e.clone(), rest])))
                }
                (Passed::Held(..), None) => None,
                (Passed::Held(number, value), Some(body)) => Some(Expr {
                    t: body.t,
                    deps: value.deps | body.deps,
                    origin: body.origin,
                    node: Node::Let(Box::new(Let {
                        number: *number,
                        value: value.clone(),
                        body,
                    })),
                }),
            };
        }
        all
    }
}
