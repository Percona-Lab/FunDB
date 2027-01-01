//! ONLY_FULL_GROUP_BY: which columns have the same value in all rows of a group.

use crate::error::{error, unknown_column};
use crate::expr::{Compare, Expr, Node, OUTER, SOURCES};
use crate::query::{Block, Loose, Source, What};
use crate::scope::Binder;
use fundb_engine::{Cmp, Result};
use fundb_store::catalog::IndexState;
use std::collections::HashSet;

type Columns = HashSet<(u32, u32)>;

fn place(e: &Expr) -> Option<(u32, u32)> {
    e.column().map(|c| (c.source, c.column))
}

impl Binder<'_> {
    /// Refuses columns outside of aggregates that can differ within a group, and ORDER BY of
    /// something that DISTINCT has taken away. `group` has the texts of the items of GROUP BY, if
    /// there is one. `inner` queries have no order.
    pub fn check_groups(
        &mut self,
        group: Option<&[String]>,
        having: Vec<Loose>,
        by_order: Vec<Vec<Loose>>,
        inner: bool,
    ) -> Result<()> {
        let has_group = group.is_some();
        let b = &self.scope().block;
        let one_row = b.grouped && !has_group;
        if b.distinct && !one_row && !inner {
            for (i, loose) in by_order.iter().enumerate() {
                for l in loose {
                    if !l.listed
                        && !b
                            .out
                            .iter()
                            .any(|o| place(&o.e) == Some((l.source, l.column)))
                    {
                        return Err(error(
                            3065,
                            format!(
                                "Expression #{} of ORDER BY clause is not in SELECT list, references column '{}' which is not in SELECT list; this is incompatible with DISTINCT",
                                i + 1,
                                b.full_name(l)
                            ),
                        ));
                    }
                }
            }
        }
        if !b.grouped {
            return Ok(());
        }
        let mut loose: Vec<(Loose, String)> = vec![];
        let grouped = |l: &&Loose| match (&l.item, group) {
            (Some(i), Some(g)) => !i.is_empty() && g.iter().any(|t| t[..] == **i),
            _ => false,
        };
        let add = |list: &[Loose], clause: String, loose: &mut Vec<(Loose, String)>| {
            let list = list.iter().filter(|l| !grouped(l));
            loose.extend(list.map(|l| (l.clone(), clause.clone())));
        };
        for (i, o) in b.out.iter().enumerate() {
            add(&o.loose, format!("#{} of SELECT list", i + 1), &mut loose);
        }
        add(&having, "having clause".into(), &mut loose);
        if !inner && (has_group || b.aggregates.is_empty()) {
            for (i, list) in by_order.iter().enumerate() {
                add(list, format!("#{} of ORDER BY clause", i + 1), &mut loose);
            }
        }
        b.check_grouping(has_group, &loose)
    }
}

impl Block {
    fn full_name(&self, l: &Loose) -> String {
        let s = &self.sources[l.source as usize];
        let c = &s.columns[l.column as usize];
        let (alias, schema) = if s.joined {
            (&c.alias, &c.schema)
        } else {
            (&s.alias, &s.schema)
        };
        let name = format!("{alias}.{}", c.name);
        if schema.is_empty() {
            name
        } else {
            format!("{schema}.{name}")
        }
    }

    fn check_grouping(&self, has_group: bool, loose: &[(Loose, String)]) -> Result<()> {
        let mut fixed: Columns = self.group.iter().filter_map(place).collect();
        let varies = |fixed: &Columns, l: &Loose| !fixed.contains(&(l.source, l.column));
        if !loose.iter().any(|(l, _)| varies(&fixed, l)) {
            return Ok(());
        }
        // An item of GROUP BY that is more than a column fixes the fields that are the same.
        let same = |l: &(Loose, String)| {
            let number =
                l.1.strip_prefix('#')
                    .and_then(|s| s.strip_suffix(" of SELECT list"));
            let field = number.and_then(|n| n.parse::<usize>().ok());
            field.is_some_and(|n| {
                let e = &self.out[n - 1].e;
                self.group.iter().any(|g| is_same(g, e))
            })
        };
        self.extend(&mut fixed);
        let Some((l, clause)) = loose.iter().find(|l| varies(&fixed, &l.0) && !same(l)) else {
            return Ok(());
        };
        let mut clause = &clause[..];
        if clause == "having clause" {
            if !l.nested {
                return Err(unknown_column(&l.name, clause));
            }
            clause = "#1 of HAVING clause";
        }
        let name = self.full_name(l);
        if !has_group {
            return Err(error(
                1140,
                format!(
                    "In aggregated query without GROUP BY, expression {clause} contains nonaggregated column '{name}'; this is incompatible with sql_mode=only_full_group_by"
                ),
            ));
        }
        Err(error(
            1055,
            format!(
                "Expression {clause} is not in GROUP BY clause and contains nonaggregated column '{name}' which is not functionally dependent on columns in GROUP BY clause; this is incompatible with sql_mode=only_full_group_by"
            ),
        ))
    }

    /// Adds the columns that depend on those in `fixed`.
    fn extend(&self, fixed: &mut Columns) {
        let mut equal: Vec<(Option<u32>, &Compare)> = vec![];
        for c in &self.conditions {
            if let Node::Compare(c) = &c.node
                && c.op == Cmp::Eq
            {
                equal.push((None, c));
            }
        }
        for (i, s) in self.sources.iter().enumerate() {
            for c in &s.on {
                if let Node::Compare(c) = &c.node
                    && c.op == Cmp::Eq
                {
                    equal.push((Some(i as u32), c)); // ON tells nothing about the other side
                }
            }
        }
        let mut present = None;
        loop {
            let before = fixed.len();
            for (only, c) in &equal {
                for (a, b) in [(0, 1), (1, 0)] {
                    let (Some(p), other) = (place(&c.sides[a]), &c.sides[b]) else {
                        continue;
                    };
                    let known = other.deps & !(OUTER | SOURCES) == 0
                        && (other.deps & SOURCES == 0
                            || place(other).is_some_and(|p| fixed.contains(&p)));
                    if known && only.is_none_or(|o| o == p.0) {
                        fixed.insert(p);
                    }
                }
            }
            for (i, s) in self.sources.iter().enumerate() {
                let i = i as u32;
                let own: HashSet<u32> = fixed.iter().filter(|p| p.0 == i).map(|p| p.1).collect();
                if own.len() == s.columns.len() {
                    continue;
                }
                let not_null = |c: u32, present: &mut Option<Columns>| {
                    s.columns[c as usize].t.not_null
                        || present
                            .get_or_insert_with(|| self.present())
                            .contains(&(i, c))
                };
                // Rows without a match have only NULLs. A column that is never NULL otherwise
                // tells them apart.
                if s.left && !own.iter().any(|&c| not_null(c, &mut present)) {
                    continue;
                }
                if s.determines(&own, &mut |c| not_null(c, &mut present)) {
                    fixed.extend((0..s.columns.len() as u32).map(|c| (i, c)));
                }
            }
            if fixed.len() == before {
                return;
            }
        }
    }

    /// Columns that are not NULL in any row that the conditions let through.
    fn present(&self) -> Columns {
        let mut found = Columns::new();
        for c in &self.conditions {
            rejected(c, &mut found);
        }
        for (i, s) in self.sources.iter().enumerate() {
            let mut own = Columns::new();
            s.on.iter().for_each(|c| rejected(c, &mut own));
            found.extend(own.into_iter().filter(|p| p.0 == i as u32));
        }
        found
    }
}

/// Finds columns that cannot be NULL if a condition holds.
pub fn rejected(c: &Expr, found: &mut Columns) {
    found.extend(present_if(c, true));
}

/// The columns that are not NULL if a condition is true, or if it is false.
fn present_if(c: &Expr, truth: bool) -> Columns {
    let some = |list: &[Expr], all: bool| {
        let mut each = list.iter().map(|c| present_if(c, truth));
        let first = each.next().unwrap_or_default();
        each.fold(first, |a, b| match all {
            true => a.union(&b).copied().collect(),
            false => a.intersection(&b).copied().collect(),
        })
    };
    match &c.node {
        Node::Compare(c) if !c.null_safe => c.sides.iter().filter_map(place).collect(),
        Node::IsNull(e, not) if *not == truth => place(e).into_iter().collect(),
        Node::Like(l) => place(&l.of).into_iter().collect(),
        Node::And(l) => some(l, truth),
        Node::Or(l) => some(l, !truth),
        Node::Not(c) => present_if(c, !truth),
        _ => Columns::new(),
    }
}

pub fn is_same(a: &Expr, b: &Expr) -> bool {
    format!("{:?}", a.node) == format!("{:?}", b.node)
}

impl Source {
    /// Whether rows with the same values in `own` are the same.
    pub fn determines(&self, own: &HashSet<u32>, not_null: &mut dyn FnMut(u32) -> bool) -> bool {
        match &self.what {
            What::Table(t) => {
                let has = |c: &usize| own.contains(&(*c as u32));
                if t.hidden_key().is_none() && t.def.primary_key.iter().all(has) {
                    return true;
                }
                t.def.indexes.iter().any(|ix| {
                    ix.unique
                        && ix.state == IndexState::Public
                        && ix.columns.iter().all(|c| has(c) && not_null(*c as u32))
                })
            }
            What::Derived(parts) => {
                let [p] = &parts[..] else {
                    return false;
                };
                let b = &p.block;
                if b.grouped && b.group.is_empty() {
                    return true;
                }
                if b.grouped {
                    let shown = |g: &Expr| {
                        let is = |(i, o): (usize, &crate::query::Output)| {
                            is_same(&o.e, g) && own.contains(&(i as u32))
                        };
                        b.out.iter().enumerate().any(is)
                    };
                    return b.group.iter().all(shown);
                }
                let mut fixed = Columns::new();
                for (i, o) in b.out.iter().enumerate() {
                    if own.contains(&(i as u32)) {
                        fixed.extend(place(&o.e));
                    }
                }
                b.extend(&mut fixed);
                b.out.iter().all(|o| {
                    o.loose
                        .iter()
                        .all(|l| fixed.contains(&(l.source, l.column)))
                        && (place(&o.e).is_none_or(|p| fixed.contains(&p)))
                })
            }
            What::Row(_)
            | What::Recursive(_)
            | What::Recent(_)
            | What::Rows(_)
            | What::Function(..) => false,
        }
    }
}
