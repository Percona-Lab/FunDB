//! Which foreign keys matter for a statement that changes rows, for `fundb_engine::steps::Links`.

use crate::describe::{foreign_keys, foreign_text};
use crate::emit::Layout;
use crate::rules::{Row, Rules};
use crate::scope::Binder;
use crate::stage::Stage;
use fundb_engine::steps::{Action, Child, Given, Linked, Links, Parent};
use fundb_engine::{Error, Node, Program, Raised, Result, Work};
use fundb_store::Access;
use fundb_store::catalog::{ForeignKey, Index, Table as Definition};
use fundb_store::table::Table;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// What a statement does to the rows of a table.
pub struct Does {
    pub table: Arc<Table>,
    pub adds: bool,
    pub removes: bool,
    /// The columns that get values.
    pub changes: BTreeSet<usize>,
}

struct Reached {
    does: Does,
    rules: Rules,
}

fn action(text: &str) -> Action {
    match text {
        "CASCADE" => Action::Cascade,
        "SET NULL" => Action::SetNull,
        _ => Action::Refuse,
    }
}

/// The columns to which a foreign key refers, or nothing if one is missing.
pub fn referred(k: &ForeignKey, parent: &Definition) -> Option<Vec<usize>> {
    let names = k.parent.iter();
    names.map(|n| parent.column(n)).collect()
}

/// The name of a key that tells rows apart by these columns alone.
pub fn unique_key<'t>(t: &'t Definition, columns: &[usize]) -> Option<&'t str> {
    if t.primary_key == columns {
        return Some("PRIMARY");
    }
    let whole = |ix: &&Index| ix.unique && ix.prefixes.is_empty() && ix.columns == columns;
    t.indexes.iter().find(whole).map(|ix| &ix.name[..])
}

impl Binder<'_> {
    /// Finds what foreign keys demand of the rows of some tables, and of all others that change
    /// because of them. Functions find all these from number `first` on.
    pub fn link(&mut self, own: Vec<Does>, lenient: bool, first: usize) -> Result<()> {
        let c = self.catalog.clone();
        let children = |t: &Table| c.children(&t.schema, &t.name);
        let apart = |t: &Table| t.def.foreign_keys.is_empty() && children(t).is_empty();
        if own.iter().all(|d| apart(&d.table))
            || self.variables.system("foreign_key_checks", false)?.get().n == 0
        {
            return Ok(());
        }
        let mut all: Vec<Reached> = vec![];
        for d in own {
            self.reach(&mut all, d)?;
        }
        let targets = all.len();
        // A table can get more to do until there is nothing new.
        let mut i = 0;
        while i < all.len() {
            let t = all[i].does.table.clone();
            let mut back = i + 1;
            for c in children(&t) {
                let Some(next) = all[i].does.causes(c.key(), &c.table) else {
                    continue;
                };
                if next.removes || !next.changes.is_empty() {
                    back = back.min(self.reach(&mut all, next)?.unwrap_or(back));
                }
            }
            i = back;
        }
        let place = |t: &Arc<Table>| all.iter().position(|r| Arc::ptr_eq(&r.does.table, t));
        let mut arrived: Vec<bool> = (0..all.len()).map(|i| i < targets).collect();
        let (mut entangled, mut in_turn) = (false, false);
        let mut tables = vec![];
        for Reached { does, .. } in &all {
            let (t, mut linked) = (&does.table, vec![]);
            for child in children(t) {
                let (k, of) = (child.key(), &child.table);
                let Some(parent) = referred(k, &t.def) else {
                    continue;
                };
                let changes = parent.iter().any(|c| does.changes.contains(c));
                if !does.removes && !changes {
                    continue;
                }
                let table = place(of);
                let follows = does
                    .causes(k, of)
                    .is_some_and(|d| d.removes || !d.changes.is_empty());
                if let Some(at) = table {
                    entangled |= !follows || std::mem::replace(&mut arrived[at], true);
                }
                // One that is added can be replaced or changed by the next row.
                entangled |= does.adds;
                let on_update = action(&k.on_update);
                entangled |=
                    changes && on_update != Action::Refuse && unique_key(&t.def, &parent).is_none();
                let index = of.def.leading(&k.columns);
                let index = index.ok_or(Error::Plan("a foreign key without an index"))?;
                let refresh = match table {
                    Some(at) => self.refreshed(of, &all[at].rules, first + at, &k.columns)?,
                    None => None,
                };
                linked.push(Child {
                    parent,
                    table,
                    key: (foreign_keys(&of.def).iter())
                        .position(|o| std::ptr::eq(*o, k))
                        .unwrap_or_default(),
                    columns: k.columns.clone(),
                    keys: self.access(of, index, &k.columns[..1]),
                    rows: self.access(of, index, &every(of)),
                    on_delete: action(&k.on_delete),
                    on_update,
                    refused: self.refused(1451, of, k, (&of.schema, &of.name)),
                    refresh,
                });
                self.uses.push(of.clone());
            }
            let mut parents = vec![];
            for k in foreign_keys(&t.def) {
                let changes = k.columns.iter().any(|c| does.changes.contains(c));
                let mut parent = Parent {
                    columns: k.columns.clone(),
                    access: None,
                    whole: false,
                    own: None,
                    refused: self.refused(1452, t, k, (&k.schema, &k.table)),
                };
                if !does.adds && !changes {
                    parents.push(parent);
                    continue;
                }
                let to = c.table(&k.schema, &k.table);
                let to = to.filter(|t| t.def.view.is_none());
                let columns = to.and_then(|t| referred(k, &t.def));
                let index = to.zip(columns.as_ref());
                let index = index.and_then(|(t, c)| t.def.leading(c));
                if let (Some(to), Some(columns), Some(index)) = (to, columns, index) {
                    parent.whole = index.is_none() && columns.len() == to.def.primary_key.len();
                    parent.access = Some(self.access(to, index, &columns[..1]));
                    in_turn |= does.adds && place(to).is_some();
                    if Arc::ptr_eq(to, t) {
                        parent.own = Some(columns);
                        entangled = true;
                    }
                    self.uses.push(to.clone());
                } else {
                    // The table can appear at any time.
                    self.volatile = true;
                }
                parents.push(parent);
            }
            tables.push(Linked {
                table: t.clone(),
                rows: self.access(t, None, &every(t)),
                parents,
                children: linked,
            });
        }
        let idle = |t: &Linked| t.children.is_empty() && t.parents.is_empty();
        if tables.iter().all(idle) {
            return Ok(());
        }
        let text = "Foreign key cascade delete/update exceeds max depth of 15.";
        self.links = Some(Box::new(Links {
            tables,
            entangled,
            in_turn,
            lenient,
            too_deep: Raised {
                code: 3008,
                text: text.into(),
            },
        }));
        Ok(())
    }

    /// Adds what is done to a table. It returns the place of the table if that is new.
    fn reach(&mut self, all: &mut Vec<Reached>, d: Does) -> Result<Option<usize>> {
        let at = all
            .iter()
            .position(|r| Arc::ptr_eq(&r.does.table, &d.table));
        let n = match at {
            Some(n) => n,
            None => {
                let rules = self.rules(&d.table.name, &d.table.def)?;
                let does = Does::new(&d.table, [false; 2], []);
                all.push(Reached { does, rules });
                all.len() - 1
            }
        };
        let changes = all[n].rules.dependent(d.changes);
        let has = &mut all[n].does;
        let more =
            d.adds && !has.adds || d.removes && !has.removes || !changes.is_subset(&has.changes);
        has.adds |= d.adds;
        has.removes |= d.removes;
        has.changes.extend(changes);
        Ok((more || at.is_none()).then_some(n))
    }

    fn access(&self, t: &Arc<Table>, index: Option<usize>, wanted: &[usize]) -> Arc<Access> {
        let packing = &self.catalog.packing;
        Arc::new(match index {
            Some(ix) => Access::of_index(t, ix, wanted, packing),
            None => Access::of_rows(t, wanted, packing),
        })
    }

    /// The error of a foreign key of `t`. Whoever may do nothing with the `other` table is not
    /// told more.
    fn refused(&self, code: u32, t: &Table, k: &ForeignKey, other: (&str, &str)) -> Raised {
        let mut text = String::from(match code {
            1452 => "Cannot add or update a child row: a foreign key constraint fails",
            _ => "Cannot delete or update a parent row: a foreign key constraint fails",
        });
        let rights = self.variables.rights();
        if rights.is_none_or(|r| r.on_table(other.0, other.1) != 0) {
            let (schema, name) = (&t.schema, &t.name);
            let key = foreign_text(&t.def, k, schema, false);
            text += &format!(" (`{schema}`.`{name}`, {key})");
        }
        Raised {
            code,
            text: text.into(),
        }
    }

    /// Computes what depends on the columns of a foreign key that changes.
    fn refreshed(
        &self,
        t: &Arc<Table>,
        rules: &Rules,
        number: usize,
        columns: &[usize],
    ) -> Result<Option<(Box<dyn Node>, usize)>> {
        let every = (0..t.def.columns.len() as u32).collect();
        let layout = Layout::default().with(0, &every);
        let mut stage = Stage::new(layout, |_, pipe| Box::new(Given { pipe }));
        let row = Row {
            table: t,
            number,
            first: 0,
            adjust: !self.build.modes.strict,
            ignore: false,
        };
        let changed = columns.iter().copied().collect();
        let (mut ops, none) = (vec![], BTreeSet::new());
        let layout = &mut stage.layout;
        let stamps = &mut BTreeMap::new();
        rules.refresh(&self.build, layout, &mut ops, &row, changed, &none, stamps)?;
        if ops.is_empty() {
            return Ok(None);
        }
        stage.push(Work::Compute(Program(ops)));
        let done = stage.finish();
        Ok(Some((done.node, done.width)))
    }
}

fn every(t: &Table) -> Vec<usize> {
    (0..t.def.columns.len()).collect()
}

impl Does {
    /// What a statement does that adds or removes rows, or sets columns.
    pub fn new(
        table: &Arc<Table>,
        [adds, removes]: [bool; 2],
        columns: impl IntoIterator<Item = usize>,
    ) -> Does {
        let mut changes: BTreeSet<usize> = columns.into_iter().collect();
        if !changes.is_empty() {
            let all = table.def.columns.iter().enumerate();
            changes.extend(all.filter(|(_, c)| c.update_now).map(|(i, _)| i));
        }
        Does {
            table: table.clone(),
            adds,
            removes,
            changes,
        }
    }

    /// What a foreign key that refers to the table then does to its own one.
    fn causes(&self, k: &ForeignKey, table: &Arc<Table>) -> Option<Does> {
        let parent = referred(k, &self.table.def)?;
        let changed = parent.iter().any(|c| self.changes.contains(c));
        let (on_delete, on_update) = (action(&k.on_delete), action(&k.on_update));
        let set =
            self.removes && on_delete == Action::SetNull || changed && on_update != Action::Refuse;
        Some(Does {
            table: table.clone(),
            adds: false,
            removes: self.removes && on_delete == Action::Cascade,
            changes: match set {
                true => k.columns.iter().copied().collect(),
                false => BTreeSet::new(),
            },
        })
    }
}
