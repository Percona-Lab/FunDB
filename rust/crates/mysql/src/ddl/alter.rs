//! ALTER TABLE: the new definition, and how the rows get valid for it.
//!
//! As in MySQL, a statement is not a list of steps. What it says about columns and keys that exist
//! names them as they were before, and what it adds sees all else that it changes.

use super::column::{Also, column, set_default};
use super::design::{self, Design, Key, KeyKind};
use super::rewrite::{INVISIBLE, VISIBLE, drops_constraint};
use super::stored;
use super::{NewCheck, Options, add_checks};
use crate::bind::bare;
use crate::convert::usual;
use crate::emit::Layout;
use crate::error::{error, unsupported};
use crate::front::Front;
use crate::rules::{Given, Row};
use crate::statement::binder;
use crate::variables::Vars;
use crate::write::{ADJUST, NUMBERED, about, storing};
use fundb_engine::{Context, Error, Op, Operand, Program, Raised, Reg, Result, Work};
use fundb_parser::{
    AlterTableSpec, AlterTableType as T, ColumnDef, ColumnName, ConstraintType, Expr as Ast,
    IndexPartSpecification, IndexVisibility, P, Text,
};
use fundb_store::alter::{Alteration, Convert};
use fundb_store::catalog::{Column, ColumnType, Table as Definition};
use fundb_store::keys::Keyspace;
use fundb_store::table::Table;
use fundb_store::{Arena, Catalog, Failure, OwnedValue, Value, datetime};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

/// How many layouts a table has before its rows are written anew. There are numbers for 255.
const MOST_LAYOUTS: usize = 250;

/// What a statement wants.
pub struct Request<'s> {
    pub specs: Vec<&'s AlterTableSpec>,
    pub options: Options,
    pub text: &'s Text,
    /// The rows are written anew in any case.
    pub force: bool,
    /// What CREATE INDEX and DROP INDEX want.
    pub add: Option<Key<'s>>,
    pub drop: Option<&'s str>,
    /// When the statement began.
    pub now: i64,
}

struct Alter<'s, 'v> {
    d: Design,
    old: &'v Definition,
    vars: &'v mut Vars,
    /// Columns that are gone: their ids and names.
    dropped: Vec<(usize, String)>,
    /// Columns that have another name: their ids and the old names.
    renamed: Vec<(usize, String)>,
    /// Columns that are defined anew.
    changed: Vec<usize>,
    /// The keys of columns, whose text has to live as long as this.
    own: Vec<(KeyKind, IndexPartSpecification)>,
    checks: Vec<NewCheck<'s>>,
    drops_key: bool,
}

fn missing(name: &str) -> Error {
    let text = format!("Can't DROP '{name}'; check that column/key exists");
    error(1091, text)
}

fn name_of(n: &Option<P<ColumnName>>) -> String {
    let n = n.as_ref().map(|n| n.name.o().as_str().into_owned());
    n.unwrap_or_default()
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// What the store is to do with a table.
pub fn alteration(
    vars: &mut Vars,
    (ks, old): (&Keyspace, &Arc<Table>),
    r: &Request,
) -> Result<(Alteration, Option<Arc<Conversion>>)> {
    if old.def.view.is_some() {
        return Err(Failure::NotATable.into());
    }
    let mut a = Alter {
        d: Design::of(&old.name, &old.def),
        old: &old.def,
        vars,
        dropped: vec![],
        renamed: vec![],
        changed: vec![],
        own: vec![],
        checks: vec![],
        drops_key: false,
    };
    a.options(&r.options);
    for s in &r.specs {
        a.drop(s, r.text)?;
    }
    if let Some(name) = r.drop
        && !a.drop_index(name)?
    {
        return Err(missing(name));
    }
    for s in &r.specs {
        a.change(s)?;
    }
    a.check_dependents()?;
    for s in &r.specs {
        a.add(s)?;
    }
    a.follow()?;
    a.keys(&r.specs, r.add)?;
    let Alter { d, vars, .. } = a;
    let def = d.finish(vars)?;
    adapted(vars, (ks, old), def, r)
}

impl<'s> Alter<'s, '_> {
    fn options(&mut self, o: &Options) {
        o.apply(&mut self.d.def);
        if !o.convert {
            return;
        }
        for c in &mut self.d.def.columns {
            if c.kind.is_text() && !c.binary || c.kind.is_list() {
                (c.collation, c.collated) = (self.d.def.collation, false);
            }
        }
    }

    /// The id of a column that the table has had, if nothing was said about it before.
    fn known(&self, name: &str) -> Option<usize> {
        let all = self.old.columns.iter();
        let c = all.filter(|c| !c.hidden && !c.implicit && same(&c.name, name));
        let mut ids = c.map(|c| c.id as usize);
        ids.find(|id| {
            !self.dropped.iter().any(|d| d.0 == *id) && !self.changed.contains(id)
        })
    }

    fn unknown(&self, name: &str) -> Error {
        let text = format!("Unknown column '{name}' in '{}'", self.d.name);
        error(1054, text)
    }

    fn column(&mut self, id: usize) -> Result<&mut Column> {
        let c = self.d.def.columns.iter_mut().find(|c| c.id as usize == id);
        c.ok_or(Error::Plan("no such column"))
    }

    fn drop(&mut self, s: &AlterTableSpec, text: &Text) -> Result<()> {
        match s.tp {
            T::DropColumn => {
                let name = name_of(&s.old_column_name);
                let Some(id) = self.known(&name) else {
                    return self.lacks(s, &name);
                };
                let name = self.column(id)?.name.clone();
                self.dropped.push((id, name));
                self.d.def.columns.retain(|c| c.id as usize != id);
            }
            T::DropPrimaryKey => self.drop_primary()?,
            T::DropIndex => {
                let name = s.name.as_str();
                if !self.drop_index(&name)? {
                    return self.lacks(s, &name);
                }
            }
            T::DropForeignKey => return Err(unsupported("foreign keys")),
            T::DropCheck => {
                let Some(k) = &s.constraint else {
                    return Err(unsupported("this form of ALTER TABLE"));
                };
                let name = k.name.as_str();
                if drops_constraint(&text.text(), &name) {
                    return self.drop_constraint(&name);
                }
                if !self.d.has_check(&name) {
                    return Err(no_check(&name));
                }
                self.d.def.checks.retain(|k| k.period || !same(&k.name, &name));
            }
            _ => {}
        }
        Ok(())
    }

    /// What is to be dropped does not exist.
    fn lacks(&mut self, s: &AlterTableSpec, name: &str) -> Result<()> {
        if !s.if_exists {
            return Err(missing(name));
        }
        let text = format!("Can't DROP COLUMN `{name}`; check that it exists");
        self.vars.note(1091 | super::NOTE, text);
        Ok(())
    }

    fn drop_primary(&mut self) -> Result<()> {
        let hidden = self.primary_is_hidden();
        let def = &mut self.d.def;
        if let Some(i) = def.indexes.iter().position(|ix| ix.name == "PRIMARY") {
            def.indexes.remove(i);
        } else if hidden || def.primary_key.is_empty() {
            return Err(missing("PRIMARY"));
        } else {
            self.d.forget_primary();
        }
        self.drops_key = true;
        Ok(())
    }

    fn primary_is_hidden(&self) -> bool {
        let first = self.d.def.primary_key.first();
        let c = first.and_then(|id| self.d.column(*id).ok());
        c.is_some_and(|c| c.hidden)
    }

    fn drop_index(&mut self, name: &str) -> Result<bool> {
        if same(name, "PRIMARY") {
            return self.drop_primary().map(|()| true);
        }
        let def = &mut self.d.def;
        let n = def.indexes.len() + def.fulltext.len();
        def.indexes.retain(|ix| !same(&ix.name, name));
        def.fulltext.retain(|ix| !same(&ix.name, name));
        Ok(def.indexes.len() + def.fulltext.len() < n)
    }

    /// DROP CONSTRAINT, for a key or a check.
    fn drop_constraint(&mut self, name: &str) -> Result<()> {
        let primary = same(name, "PRIMARY") && self.d.has_primary() && !self.primary_is_hidden();
        let mut all = self.d.def.indexes.iter();
        let unique = all.any(|ix| ix.unique && same(&ix.name, name));
        let check = self.d.has_check(name);
        match (primary || unique, check) {
            (false, false) => {
                let text = format!("Constraint '{name}' does not exist.");
                Err(error(3940, text))
            }
            (true, true) => {
                let text = format!(
                    "Table has multiple constraints with the name '{name}'. Please use constraint \
                     specific 'DROP' clause."
                );
                Err(error(3939, text))
            }
            (true, false) => self.drop_index(name).map(|_| ()),
            (false, true) => {
                self.d.def.checks.retain(|k| !same(&k.name, name));
                Ok(())
            }
        }
    }

    fn change(&mut self, s: &'s AlterTableSpec) -> Result<()> {
        match s.tp {
            T::ModifyColumn | T::ChangeColumn => {
                let Some(new) = s.new_columns.first() else {
                    return Err(unsupported("this form of ALTER TABLE"));
                };
                let name = match s.tp {
                    T::ModifyColumn => new.name.name.o().as_str().into_owned(),
                    _ => name_of(&s.old_column_name),
                };
                let Some(id) = self.known(&name) else {
                    if s.if_exists {
                        let text = format!("Unknown column '{name}' in '{}'", self.d.name);
                        self.vars.note(1054 | super::NOTE, text);
                        return Ok(());
                    }
                    return Err(self.unknown(&name));
                };
                self.redefine(id, new)?;
            }
            T::RenameColumn => {
                let name = name_of(&s.old_column_name);
                let id = self.known(&name).ok_or_else(|| self.unknown(&name))?;
                self.rename(id, name_of(&s.new_column_name))?;
            }
            T::AlterColumn => {
                let Some(new) = s.new_columns.first() else {
                    return Err(unsupported("this form of ALTER TABLE"));
                };
                let name = new.name.name.o().as_str();
                let id = self.known(&name).ok_or_else(|| self.unknown(&name))?;
                let i = self.d.def.columns.iter().position(|c| c.id as usize == id);
                let c = &mut self.d.def.columns[i.unwrap_or(0)];
                match new.options.first().and_then(|o| o.expr.as_ref()) {
                    None => {
                        (c.default, c.default_now) = (None, false);
                        c.default_expr.clear();
                        c.no_default = true;
                    }
                    Some(e) => match mark(e) {
                        Some(VISIBLE) => c.invisible = false,
                        Some(INVISIBLE) => c.invisible = true,
                        _ => {
                            let inside = matches!(e, Ast::Parentheses(_));
                            set_default(self.vars, c, e, inside)?;
                            c.no_default = false;
                        }
                    },
                }
            }
            T::RenameIndex => {
                let (from, to) = (s.from_key.o().as_str(), &*s.to_key.o().as_str());
                let id = self.old.index(&from).map(|ix| ix.id);
                let ix = self.index(&from, id)?;
                ix.name = to.into();
                let all = self.d.def.indexes.iter();
                if all.filter(|ix| same(&ix.name, to)).count() > 1 {
                    return Err(error(1061, format!("Duplicate key name '{to}'")));
                }
            }
            T::IndexInvisible => {
                let name = s.index_name.o().as_str();
                let id = self.old.index(&name).map(|ix| ix.id);
                if same(&name, "PRIMARY") && self.d.has_primary() && !self.primary_is_hidden() {
                    if s.visibility == IndexVisibility::Invisible {
                        return Err(error(3522, "A primary key index cannot be invisible"));
                    }
                    return Ok(());
                }
                self.index(&name, id)?.invisible = s.visibility == IndexVisibility::Invisible;
            }
            T::AlterCheck => {
                let Some(k) = &s.constraint else {
                    return Err(unsupported("this form of ALTER TABLE"));
                };
                let mut all = self.d.def.checks.iter_mut();
                let found = all.find(|c| !c.period && same(&c.name, &k.name.as_str()));
                found.ok_or_else(|| no_check(&k.name.as_str()))?.not_enforced = !k.enforced;
            }
            _ => {}
        }
        Ok(())
    }

    /// An index by its name before the statement.
    fn index(&mut self, name: &str, id: Option<i64>) -> Result<&mut fundb_store::catalog::Index> {
        let def = &mut self.d.def;
        let text = def.fulltext.iter_mut().filter(|ix| same(&ix.name, name));
        let mut found = (def.indexes.iter_mut().filter(|ix| Some(ix.id) == id)).chain(text);
        found.next().ok_or_else(|| {
            let table = &self.d.name;
            let text = format!("Key '{name}' doesn't exist in table '{table}'");
            error(1176, text)
        })
    }

    fn rename(&mut self, id: usize, to: String) -> Result<()> {
        let c = self.column(id)?;
        design::not_generated_key(c)?;
        let was = std::mem::replace(&mut c.name, to);
        if !same(&was, &self.column(id)?.name) {
            self.renamed.push((id, was));
        }
        self.changed.push(id);
        Ok(())
    }

    /// MODIFY and CHANGE: a column with another definition and the same values.
    fn redefine(&mut self, id: usize, new: &'s ColumnDef) -> Result<()> {
        let old = self.column(id)?.clone();
        design::not_generated_key(&old)?;
        let (mut c, also) = column(self.vars, new, &self.d)?;
        let (was, is) = (!old.generated.is_empty(), !c.generated.is_empty());
        if was != is && (was && !old.stored || is && !c.stored) || was && is && old.stored != c.stored
        {
            let text = "'Changing the STORED status' is not supported for generated columns.";
            return Err(error(3106, text));
        }
        (c.id, c.initial) = (old.id, old.initial);
        c.not_null |= self.d.def.primary_key.contains(&id);
        let name = std::mem::replace(&mut c.name, old.name);
        *self.column(id)? = c;
        self.belongs(new, also)?;
        self.rename(id, name)
    }

    /// Notes the keys and the checks that the definition of a column has.
    fn belongs(&mut self, c: &ColumnDef, also: Also<'s>) -> Result<()> {
        if !also.references.is_empty() {
            return Err(unsupported("foreign keys"));
        }
        for (is, kind) in [
            (also.primary, KeyKind::Primary),
            (also.unique, KeyKind::Unique),
        ] {
            if is {
                self.own.push((kind, design::whole(&c.name)));
            }
        }
        let name = c.name.name.o().as_str().into_owned();
        for o in also.checks {
            self.checks.extend(NewCheck::of_column(o, &name));
        }
        Ok(())
    }

    /// Nothing may be computed from columns that are gone or have another name.
    fn check_dependents(&mut self) -> Result<()> {
        for (id, name) in self.dropped.iter().chain(&self.renamed) {
            self.d.needed_by(*id, name)?;
        }
        // A check of a single column goes with it.
        let gone = |n: &str| self.dropped.iter().any(|d| same(&d.1, n));
        self.d.def.checks.retain(|k| {
            let reads = stored::columns_of(&k.expr);
            !(reads.len() == 1 && gone(&reads[0]))
        });
        for (_, name) in self.dropped.iter().chain(&self.renamed) {
            for k in &self.d.def.checks {
                if stored::uses(&k.expr, name) {
                    let text = format!(
                        "Check constraint '{}' uses column '{name}', hence column cannot be \
                         dropped or renamed.",
                        k.name
                    );
                    return Err(error(3959, text));
                }
            }
        }
        Ok(())
    }

    fn add(&mut self, s: &'s AlterTableSpec) -> Result<()> {
        let position = s.position.as_deref();
        match s.tp {
            T::AddColumns => {
                for new in &s.new_columns {
                    let name = new.name.name.o().as_str();
                    if s.if_not_exists && self.d.find(&name).is_some() {
                        let text = format!("Duplicate column name '{name}'");
                        self.vars.note(1060 | super::NOTE, text);
                        continue;
                    }
                    let (c, also) = column(self.vars, new, &self.d)?;
                    self.d.add(c, position)?;
                    self.belongs(new, also)?;
                }
            }
            T::ModifyColumn | T::ChangeColumn if design::is_place(position) => {
                let name = s.new_columns[0].name.name.o().as_str();
                let columns = &mut self.d.def.columns;
                if let Some(i) = columns.iter().position(|c| !c.hidden && same(&c.name, &name)) {
                    let c = columns.remove(i);
                    self.d.place(c, position)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Lets the keys follow: a new column takes the place of a dropped one with its name, and the
    /// others go.
    fn follow(&mut self) -> Result<()> {
        let all = self.d.def.columns.iter().filter(|c| !c.hidden);
        let mut names: Vec<String> = all.map(|c| c.name.to_lowercase()).collect();
        names.sort();
        if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
            let c = self.d.def.columns.iter().rev().find(|c| same(&c.name, &w[0]));
            return Err(design::duplicate_column(c.map_or(&w[0], |c| &c.name)));
        }
        for (id, name) in std::mem::take(&mut self.dropped) {
            let now = self.d.find(&name).map(|c| c.id as usize);
            self.d.replace(id, now);
            self.dropped.push((id, name));
        }
        Ok(())
    }

    fn keys(&mut self, specs: &[&'s AlterTableSpec], more: Option<Key>) -> Result<()> {
        let listed = specs.iter().flat_map(|s| {
            let one = s.constraint.as_deref().filter(|_| s.tp == T::AddConstraint);
            one.into_iter().chain(&s.new_constraints)
        });
        let listed: Vec<_> = listed.map(|k| (k, k.name.as_str())).collect();
        let own = std::mem::take(&mut self.own);
        let mut keys: Vec<Key> = own.iter().map(|(kind, part)| Key::of_column(*kind, part)).collect();
        for (k, name) in &listed {
            match k.tp {
                ConstraintType::Check => {
                    self.checks.extend(NewCheck::of_table(k));
                }
                ConstraintType::ForeignKey => return Err(unsupported("foreign keys")),
                _ => keys.push(Key::of(k, name)?),
            }
        }
        keys.extend(more);
        add_checks(&mut self.d, std::mem::take(&mut self.checks))?;
        let (primary, others): (Vec<Key>, Vec<Key>) =
            keys.into_iter().partition(|k| k.kind == KeyKind::Primary);
        if !primary.is_empty() && self.primary_is_hidden() {
            self.d.unhide_key();
        }
        for k in &primary {
            self.d.add_key(self.vars, k)?;
        }
        let generated = self.drops_key && self.d.generated_key().is_some();
        if generated && self.old.columns.iter().any(|c| c.invisible && c.auto_increment) {
            let text = "Please drop primary key column to be able to drop generated invisible \
                primary key.";
            return Err(error(4111, text));
        }
        let bare = !self.d.has_primary();
        if bare && self.vars.is_on("sql_generate_invisible_primary_key") {
            let text = "This version of MySQL doesn't yet support 'existing primary key drop \
                without adding a new primary key. In @@sql_generate_invisible_primary_key=ON mode \
                table should have a primary key. Please add a new primary key to be able to drop \
                existing primary key.'";
            return Err(error(1235, text));
        }
        if self.d.def.primary_key.is_empty() {
            self.d.hide_key()?;
        }
        if (bare || self.primary_is_hidden()) && !specs.is_empty() {
            design::key_required(self.vars, &self.d)?;
        }
        for k in &others {
            self.d.add_key(self.vars, k)?;
        }
        Ok(())
    }
}

/// The mark for the visibility of a column that the statement has in place of a default.
fn mark(e: &Ast) -> Option<&'static str> {
    let Ast::Value(v) = bare(e) else { return None };
    let fundb_parser::Value::Str(s) = v.value() else {
        return None;
    };
    [VISIBLE, INVISIBLE]
        .into_iter()
        .find(|m| m.as_bytes() == s.as_bytes())
}

fn no_check(name: &str) -> Error {
    let text = format!("Check constraint '{name}' is not found in the table.");
    error(3821, text)
}

/// Whether all values stored for a column are valid under another definition of it, and sort and
/// look the same.
fn fits(a: &Column, b: &Column) -> bool {
    if b.not_null && !a.not_null || a.binary != b.binary {
        return false;
    }
    let text = a.kind.is_text() || a.kind.is_list();
    if text && !a.binary && a.collation != b.collation {
        return false;
    }
    let same_kind = a.kind == b.kind;
    if a.kind.is_list() {
        return same_kind && b.members.starts_with(&a.members);
    }
    if a.kind.is_integer() && b.kind.is_integer() {
        return a.unsigned == b.unsigned && a.largest() <= b.largest();
    }
    match b.kind {
        ColumnType::Geometry => {
            let shape = a.shape == b.shape || b.shape == 0;
            same_kind && shape && (b.srid.is_none() || a.srid == b.srid)
        }
        ColumnType::Vector => {
            same_kind && (a.length == b.length || a.length < b.length && !b.exact)
        }
        ColumnType::Year | ColumnType::Bit => same_kind && a.length <= b.length,
        // CHAR has no spaces at the end, and BINARY a fixed size.
        ColumnType::Char if !same_kind || b.binary => same_kind && a.length == b.length,
        k if k.is_text() && a.kind.is_text() => {
            let bytes = |c: &Column, wide: u64| {
                let wide = if c.kind == ColumnType::Text || c.binary { 1 } else { wide };
                c.length as u64 * wide
            };
            match a.kind == ColumnType::Text || k == ColumnType::Text {
                true => bytes(a, 4) <= bytes(b, 1),
                false => a.length <= b.length,
            }
        }
        _ if a.kind.is_float() => same_kind && (a.length, a.scale) == (b.length, b.scale) && a.unsigned == b.unsigned,
        _ => {
            same_kind && a.unsigned == b.unsigned && a.scale == b.scale && a.length <= b.length
        }
    }
}

/// Decides what has to be done for the rows.
fn adapted(
    vars: &mut Vars,
    (ks, old): (&Keyspace, &Arc<Table>),
    mut def: Definition,
    r: &Request,
) -> Result<(Alteration, Option<Arc<Conversion>>)> {
    let was = &old.def;
    let ids = |t: &Definition, list: &[usize]| -> Vec<u32> {
        list.iter().map(|c| t.columns[*c].id).collect()
    };
    let of_old: Vec<Option<usize>> = (def.columns.iter())
        .map(|c| was.columns.iter().position(|o| o.id == c.id))
        .collect();
    let mut anew = r.force
        || was.layouts.len() > MOST_LAYOUTS
        || ids(&def, &def.primary_key) != ids(was, &was.primary_key);
    for (c, from) in def.columns.iter().zip(&of_old) {
        anew |= match from {
            None => {
                !c.generated.is_empty() || !c.default_expr.is_empty() || c.auto_increment
            }
            Some(o) => {
                let o = &was.columns[*o];
                !fits(o, c) || o.generated != c.generated || c.auto_increment && !o.auto_increment
            }
        };
    }
    for k in def.checks.iter().filter(|k| !k.not_enforced) {
        let same = |o: &fundb_store::catalog::Check| !o.not_enforced && o.expr == k.expr;
        anew |= !was.checks.iter().any(same);
    }
    let (mut initial, mut fails) = (BTreeMap::new(), None);
    for (i, c) in def.columns.iter_mut().enumerate() {
        if of_old[i].is_some() {
            if anew {
                c.initial = None;
            }
            continue;
        }
        let none = c.default.is_none() && !c.default_now && c.default_expr.is_empty();
        let strict = vars.modes.strict && vars.modes.no_zero_date;
        if c.kind.is_time() && c.not_null && none && c.generated.is_empty() && strict {
            let (kind, zero) = match c.kind {
                ColumnType::Date => ("date", "0000-00-00"),
                _ => ("datetime", "0000-00-00 00:00:00"),
            };
            let text = format!("Incorrect {kind} value: '{zero}' for column '{}' at row 1", c.name);
            (anew, fails) = (true, Some(error(1292, text)));
        }
        if let Some(v) = first_value(vars, c, r.now)? {
            initial.insert(i, v);
        }
    }
    if !anew {
        for (i, v) in initial {
            def.columns[i].initial = Some(v);
        }
        for i in 0..def.indexes.len() {
            let ix = &def.indexes[i];
            let Some(o) = was.indexes.iter().find(|o| o.id == ix.id) else {
                continue;
            };
            let key = |t: &Definition, x: &fundb_store::catalog::Index| {
                let columns = (ids(t, &x.columns), ids(t, &x.include));
                (columns, x.prefixes.clone(), x.desc.clone(), x.unique)
            };
            if key(&def, ix) != key(was, o) {
                def.indexes[i].id = 0; // it is built anew
            }
        }
        return Ok((Alteration::new(def), None));
    }
    for ix in &mut def.indexes {
        ix.id = 0; // what their entries hold is decided anew
    }
    let table = Table::new(Arc::new(def.clone()), ks, &old.schema, &old.name);
    let table = Arc::new(table.map_err(Failure::from)?);
    let c = Conversion::new(vars, (old, &table), &of_old, (&initial, fails), r.now)?;
    let c = Arc::new(c);
    let convert: Arc<dyn Convert> = c.clone();
    let a = Alteration {
        convert: Some(convert),
        ..Alteration::new(def)
    };
    Ok((a, Some(c)))
}

/// What the rows that there are get for a new column, unless that depends on them.
fn first_value(vars: &Vars, c: &Column, now: i64) -> Result<Option<OwnedValue>> {
    if c.hidden || c.auto_increment || !c.default_expr.is_empty() || !c.generated.is_empty() {
        return Ok(None);
    }
    if c.default_now {
        let none = Arc::new(Catalog::default());
        let e = crate::functions::at_start(&binder(vars, None, &none).build, c.scale);
        let mut l = Layout::after(0);
        let (program, value) = l.program(&e)?;
        let front = vars.front(now, true);
        let v = program.once(&mut Context::new(&front, vec![]), &value, l.width())?;
        return match c.kind {
            ColumnType::Date => Ok(Some(datetime::to_date(&v.get()).to_owned())),
            _ => Ok(Some(v)),
        };
    }
    match &c.default {
        Some(v) => Ok(Some(v.clone())),
        None if c.not_null => usual(c).map(Some),
        None => Ok(None),
    }
}

/// Makes the rows of a new definition.
pub struct Conversion {
    front: Front,
    /// Reads the old row from the first registers.
    program: Program,
    checks: Vec<Program>,
    /// Where the new row is.
    first: usize,
    width: usize,
    /// Why no row can be converted.
    fails: Option<Error>,
    done: AtomicU64,
    /// The first warnings.
    pub warnings: Mutex<Vec<Raised>>,
}

impl Conversion {
    fn new(
        vars: &Vars,
        (old, table): (&Table, &Arc<Table>),
        from: &[Option<usize>],
        (initial, fails): (&BTreeMap<usize, OwnedValue>, Option<Error>),
        now: i64,
    ) -> Result<Conversion> {
        let def = &table.def;
        let mut b = binder(vars, None, &Arc::new(Catalog::default()));
        let rules = b.rules(&table.name, def)?;
        let adjust = !vars.modes.strict;
        let mut l = Layout::after(old.def.columns.len());
        let first = l.registers(def.columns.len());
        let mut ops = vec![];
        for (i, c) in def.columns.iter().enumerate() {
            let to = first + i as Reg;
            if let Some(v) = initial.get(&i) {
                let from = Operand::Const(v.clone());
                ops.push(Op::Move { from, to });
            }
            let Some(at) = from[i].filter(|_| c.generated.is_empty()) else {
                continue;
            };
            let (o, from) = (&old.def.columns[at], Operand::Reg(at as Reg));
            let numbered = c.auto_increment && !o.auto_increment;
            if fits(o, c) && !numbered {
                ops.push(Op::Move { from, to });
                continue;
            }
            let flags = if numbered { NUMBERED } else { 0 } | if adjust { ADJUST } else { 0 };
            ops.push(storing(from, about(0, i, flags), to)?);
        }
        let row = Row {
            table,
            number: 0,
            first,
            adjust,
            ignore: false,
        };
        rules.fill(&b.build, &mut l, &mut ops, &row, |c| match from[c] {
            Some(_) => Given::Yes,
            None => Given::No,
        })?;
        let checks = rules.check(&b.build, &mut l, &row, None, &BTreeMap::new())?;
        let checks = checks.into_iter().filter_map(|w| match w {
            Work::Compute(p) => Some(p),
            _ => None,
        });
        let mut front = vars.front(now, true);
        front.tables = vec![table.clone()];
        Ok(Conversion {
            front,
            program: Program(ops),
            checks: checks.collect(),
            first: first as usize,
            width: l.width(),
            fails,
            done: AtomicU64::new(0),
            warnings: Mutex::default(),
        })
    }

    fn row<'a>(&self, old: &[Value<'a>], arena: &'a Arena, new: &mut [Value<'a>]) -> Result<()> {
        if let Some(e) = &self.fails {
            return Err(e.clone());
        }
        let number = self.done.fetch_add(1, Relaxed) + 1;
        let mut cx = Context::new(&self.front, vec![]);
        let mut row = Vec::with_capacity(self.width);
        row.extend_from_slice(old);
        row.resize(self.width, Value::NULL);
        self.program.row(&mut cx, arena, &mut row, number)?;
        for c in &self.checks {
            c.row(&mut cx, arena, &mut row, number)?;
        }
        new.copy_from_slice(&row[self.first..self.first + new.len()]);
        if !cx.warnings.is_empty() {
            let mut all = self.warnings.lock().unwrap_or_else(PoisonError::into_inner);
            let room = cx.most_warnings - all.len().min(cx.most_warnings);
            all.extend(cx.warnings.drain(..).take(room));
        }
        Ok(())
    }
}

impl Convert for Conversion {
    fn convert<'a>(
        &'a self,
        old: &[Value<'a>],
        arena: &'a Arena,
        new: &mut [Value<'a>],
    ) -> fundb_store::failure::Result<bool> {
        self.row(old, arena, new).map(|()| true).map_err(super::ours)
    }
}
