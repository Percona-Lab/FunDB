//! Foreign keys in definitions.

use super::design::{Design, Key, KeyKind, whole};
use super::rewrite::INDEX_ONLY;
use super::stored;
use super::too_long_name;
use crate::error::error;
use crate::links::{referred, unique_key};
use crate::variables::Vars;
use fundb_engine::{Error, Result};
use fundb_parser::{
    ColumnDef, ColumnOption, Constraint, IndexPartSpecification, ReferOptionType, ReferenceDef,
};
use fundb_store::Catalog;
use fundb_store::catalog::{Column, ColumnType, Compat, ForeignKey, Table as Definition};
use fundb_store::foreign::Child;
use fundb_store::table::Table;

/// A foreign key as it is written in a statement.
pub struct Foreign<'s> {
    /// The name of the constraint, or that of its index behind `INDEX_ONLY`, or nothing.
    name: &'s str,
    parts: Vec<IndexPartSpecification>,
    refer: &'s ReferenceDef,
}

impl<'s> Foreign<'s> {
    pub fn of(k: &'s Constraint, name: &'s str) -> Option<Foreign<'s>> {
        let refer = k.refer.as_deref()?;
        let parts = k.keys.clone();
        Some(Foreign { name, parts, refer })
    }

    /// REFERENCES of a column.
    pub fn of_column(c: &ColumnDef, o: &'s ColumnOption) -> Option<Foreign<'s>> {
        Some(Foreign {
            name: "",
            parts: vec![whole(&c.name)],
            refer: o.refer.as_deref()?,
        })
    }
}

fn action(o: ReferOptionType) -> &'static str {
    match o {
        ReferOptionType::NoOption => "",
        ReferOptionType::Restrict => "RESTRICT",
        ReferOptionType::Cascade => "CASCADE",
        ReferOptionType::SetNull => "SET NULL",
        ReferOptionType::NoAction => "NO ACTION",
        ReferOptionType::SetDefault => "SET DEFAULT",
    }
}

fn mismatch(name: &str) -> Error {
    let name = if name.is_empty() {
        "foreign key without name"
    } else {
        name
    };
    let text = format!(
        "Incorrect foreign key definition for '{name}': Key reference and table reference don't \
         match"
    );
    error(1239, text)
}

pub fn duplicate_foreign(name: &str) -> Error {
    error(
        1826,
        format!("Duplicate foreign key constraint name '{name}'"),
    )
}

/// The names that MySQL or MariaDB make up for foreign keys begin with this.
fn made_up(table: &str, compat: Compat) -> String {
    match compat.is_maria() {
        true => String::new(),
        false => format!("{table}_ibfk_"),
    }
}

impl Design {
    /// Adds foreign keys, and indexes for those that find none.
    pub fn add_foreign(
        &mut self,
        vars: &mut Vars,
        (catalog, schema): (&Catalog, &str),
        all: &[Foreign],
    ) -> Result<()> {
        let prefix = made_up(&self.name, vars.modes.compat);
        let number = |k: &ForeignKey| k.name.strip_prefix(&prefix)?.parse::<u64>().ok();
        let mut last = self.def.foreign_keys.iter().filter_map(number).max();
        let mut indexes: Vec<(&Foreign, &str, Vec<usize>)> = vec![];
        for f in all {
            let index = f.name.strip_prefix(INDEX_ONLY);
            let given = if index.is_some() { "" } else { f.name };
            let key = Key {
                name: "",
                kind: KeyKind::Plain,
                parts: &f.parts,
                option: None,
            };
            let (columns, _) = self.key_columns(vars, &key)?;
            let name = match given {
                "" => {
                    last = Some(last.unwrap_or(0) + 1);
                    format!("{prefix}{}", last.unwrap_or(1))
                }
                n => n.to_string(),
            };
            let same = |k: &ForeignKey| k.name.eq_ignore_ascii_case(&name);
            if self.def.foreign_keys.iter().any(same) {
                return Err(duplicate_foreign(&name));
            }
            if name.chars().count() > 64 {
                return Err(too_long_name(&name));
            }
            let to = &f.refer.table;
            let (in_schema, table) = (to.schema.o().as_str(), to.name.o().as_str());
            let in_schema = if in_schema.is_empty() {
                schema
            } else {
                &in_schema
            };
            let parts = f.refer.index_part_specifications.iter();
            let mut parent: Vec<String> = parts
                .filter_map(|p| p.column.as_ref())
                .map(|c| c.name.o().as_str().into_owned())
                .collect();
            let own = (in_schema, &*table) == (schema, &*self.name);
            let known = match own {
                true => None,
                false => catalog.table(in_schema, &table).map(|t| &*t.def),
            };
            // Of the table itself the key has ids.
            let keyed = |t: &Definition| {
                let id = |c: &usize| match own {
                    true => self.column(*c).ok().cloned(),
                    false => t.columns.get(*c).cloned(),
                };
                let all = t.primary_key.iter().filter_map(id);
                let all = all.filter(|c| !c.hidden).map(|c| c.name);
                all.collect::<Vec<_>>()
            };
            let to = if own { Some(&self.def) } else { known };
            if let Some(t) = to {
                if parent.is_empty() {
                    parent = keyed(t);
                }
                for n in &mut parent {
                    if let Some(c) = t.column(n) {
                        n.clone_from(&t.columns[c].name);
                    }
                }
            } else if parent.is_empty() {
                return Err(no_parent(&table));
            }
            if parent.len() != columns.len() {
                return Err(mismatch(given));
            }
            let key = ForeignKey {
                name,
                columns: columns.clone(),
                schema: in_schema.to_string(),
                table: table.into_owned(),
                parent,
                on_delete: action(f.refer.on_delete.refer_opt).into(),
                on_update: action(f.refer.on_update.refer_opt).into(),
            };
            self.def.foreign_keys.push(key);
            let longer =
                |x: &(_, _, Vec<usize>)| x.2.starts_with(&columns) && x.2.len() > columns.len();
            if self.def.leading(&columns).is_none() && !indexes.iter().any(longer) {
                indexes.retain(|x| !columns.starts_with(&x.2));
                indexes.push((f, index.unwrap_or(given), columns));
            }
        }
        // A name that only the index has gives way to that of another one.
        let declared: Vec<String> = self.def.indexes.iter().map(|x| x.name.clone()).collect();
        for (f, name, _) in indexes {
            let taken = declared.iter().any(|n| n.eq_ignore_ascii_case(name));
            let key = Key {
                name: if taken && f.name != name { "" } else { name },
                kind: KeyKind::Plain,
                parts: &f.parts,
                option: None,
            };
            self.add_key(vars, &key)?;
        }
        Ok(())
    }
}

fn no_parent(table: &str) -> Error {
    error(
        1824,
        format!("Failed to open the referenced table '{table}'"),
    )
}

/// How definitions with foreign keys are checked.
#[derive(Clone, Copy)]
pub struct Checks {
    compat: Compat,
    /// A foreign key may only refer to a unique key.
    strict: bool,
    /// The tables that are referred to have to exist.
    exist: bool,
}

impl Checks {
    pub fn of(vars: &Vars) -> Checks {
        let compat = vars.modes.compat;
        let name = "restrict_fk_on_non_standard_key";
        Checks {
            compat,
            strict: compat == Compat::MySql97 && vars.is_on(name),
            exist: vars.foreign_keys,
        }
    }

    /// Checks the foreign keys of a table that is to get a definition, and those that refer to
    /// it. Returns warnings.
    pub fn check(
        self,
        c: &Catalog,
        name: (&str, &str),
        def: &Definition,
    ) -> Result<Vec<(u32, String)>> {
        let mut out = vec![];
        let done = self.check_own(c, name, def, &mut out);
        let done = done.and_then(|()| self.check_children(c, name, def));
        done.map_err(|e| self.worded(e, name))?;
        Ok(out)
    }

    /// MariaDB says only that something is wrong.
    fn worded(self, e: Error, (schema, name): (&str, &str)) -> Error {
        let same = [1215, 1822, 1824, 1826, 3104, 3733, 3734, 3780, 6125];
        match &e {
            Error::Raised(r) if self.compat.is_maria() && same.contains(&r.code) => {
                let text = format!(
                    "Can't create table `{schema}`.`{name}` (errno: 150 \"Foreign key constraint \
                     is incorrectly formed\")"
                );
                error(1005, text)
            }
            _ => e,
        }
    }

    fn check_own(
        self,
        c: &Catalog,
        name: (&str, &str),
        def: &Definition,
        out: &mut Vec<(u32, String)>,
    ) -> Result<()> {
        if def.foreign_keys.is_empty() {
            return Ok(());
        }
        let others = c.schemas.get(name.0);
        let others = others.iter().flat_map(|s| s.tables.values());
        let others = others.filter(|t| *t.name != *name.1);
        let taken: Vec<&str> = others
            .flat_map(|t| &t.def.foreign_keys)
            .map(|k| &k.name[..])
            .collect();
        for k in &def.foreign_keys {
            // Names that MariaDB makes up are only different within a table.
            let made_up = self.compat.is_maria() && k.name.parse::<u64>().is_ok();
            if !made_up && taken.iter().any(|n| n.eq_ignore_ascii_case(&k.name)) {
                return Err(duplicate_foreign(&k.name));
            }
            check_columns(k, def)?;
            let found = c.table(&k.schema, &k.table);
            let parent = match (&*k.schema, &*k.table) == name {
                true => def,
                false => match found.filter(|t| t.def.view.is_none()) {
                    Some(t) => &t.def,
                    None if self.exist => return Err(no_parent(&k.table)),
                    None => continue,
                },
            };
            if !self.check_pair(k, def, parent)? && self.compat == Compat::MySql97 {
                let text = format!(
                    "Foreign key '{}' refers to non-unique key or partial key. This is deprecated \
                     and will be removed in a future release.",
                    k.name
                );
                out.push((6124, text));
            }
        }
        Ok(())
    }

    /// The foreign keys of other tables that refer to a name have to fit to what gets it.
    fn check_children(self, c: &Catalog, name: (&str, &str), def: &Definition) -> Result<()> {
        for child in c.children(name.0, name.1) {
            let same = *child.table.schema == *name.0 && *child.table.name == *name.1;
            if same || def.view.is_some() {
                continue;
            }
            let done = self.check_pair(child.key(), &child.table.def, def);
            done.map_err(|e| if self.exist { cannot_add() } else { e })?;
        }
        Ok(())
    }

    /// Checks a foreign key against the table to which it refers. Returns whether it refers to a
    /// unique key.
    fn check_pair(self, k: &ForeignKey, own: &Definition, parent: &Definition) -> Result<bool> {
        let name = &k.name;
        for (n, &c) in k.parent.iter().zip(&k.columns) {
            let p = parent.column(n).filter(|&p| !parent.columns[p].hidden);
            let Some(p) = p else {
                let text = format!(
                    "Failed to add the foreign key constraint. Missing column '{n}' for \
                     constraint '{name}' in the referenced table '{}'",
                    k.table
                );
                return Err(error(3734, text));
            };
            let p = &parent.columns[p];
            not_virtual(k, p)?;
            if !fits(&own.columns[c], p) {
                let text = format!(
                    "Referencing column '{}' and referenced column '{n}' in foreign key \
                     constraint '{name}' are incompatible.",
                    own.columns[c].name
                );
                return Err(error(3780, text));
            }
        }
        let columns = referred(k, parent).ok_or_else(cannot_add)?;
        let unique = unique_key(parent, &columns).is_some();
        let (code, kind) = match parent.leading(&columns) {
            _ if self.strict && !unique => (6125, "unique key"),
            None => (1822, "index"),
            Some(_) => return Ok(unique),
        };
        let text = format!(
            "Failed to add the foreign key constraint. Missing {kind} for constraint '{name}' in \
             the referenced table '{}'",
            k.table
        );
        Err(error(code, text))
    }
}

fn cannot_add() -> Error {
    error(1215, "Cannot add foreign key constraint")
}

fn not_virtual(k: &ForeignKey, c: &Column) -> Result<()> {
    if c.generated.is_empty() || c.stored {
        return Ok(());
    }
    let text = format!(
        "Foreign key '{}' uses virtual column '{}' which is not supported.",
        k.name, c.name
    );
    Err(error(3733, text))
}

/// Checks that the actions of a foreign key can change its columns.
fn check_columns(k: &ForeignKey, def: &Definition) -> Result<()> {
    let (set, cascade) = ("SET NULL", "CASCADE");
    let clauses = [
        (k.on_delete == set, "ON DELETE SET NULL"),
        (k.on_update == set, "ON UPDATE SET NULL"),
        (k.on_update == cascade, "ON UPDATE CASCADE"),
    ];
    let clause = clauses.iter().find(|c| c.0).map(|c| c.1);
    for &c in &k.columns {
        let c = &def.columns[c];
        let name = &c.name;
        not_virtual(k, c)?;
        if let (Some(clause), false) = (clause, c.generated.is_empty()) {
            let text =
                format!("Cannot define foreign key with {clause} clause on a generated column.");
            return Err(error(3104, text));
        }
        if c.not_null && (k.on_delete == set || k.on_update == set) {
            let text = format!(
                "Column '{name}' cannot be NOT NULL: needed in a foreign key constraint '{}' SET \
                 NULL",
                k.name
            );
            return Err(error(1830, text));
        }
        let reads = def.columns.iter().filter(|g| g.stored);
        let mut reads = reads.filter(|g| stored::uses(&g.generated, name));
        if (clause.is_some() || k.on_delete == cascade) && reads.next().is_some() {
            return Err(cannot_add());
        }
        let check = def.checks.iter().find(|q| stored::uses(&q.expr, name));
        if let (Some(q), Some(_)) = (check, clause) {
            let text = format!(
                "Column '{name}' cannot be used in a check constraint '{}': needed in a foreign \
                 key constraint '{}' referential action.",
                q.name, k.name
            );
            return Err(error(3823, text));
        }
    }
    Ok(())
}

/// Whether a column can refer to another one: equal values are stored alike.
fn fits(a: &Column, b: &Column) -> bool {
    let text = |c: &Column| matches!(c.kind, ColumnType::Char | ColumnType::Varchar);
    if text(a) && text(b) {
        return a.binary == b.binary && (a.binary || a.collation == b.collation);
    }
    a.kind == b.kind
        && a.unsigned == b.unsigned
        && (a.kind != ColumnType::Decimal || a.scale == b.scale)
}

type Name<'n> = (&'n str, &'n str);

/// The foreign keys of tables other than some that refer to one of these.
fn children_of<'c>(
    c: &'c Catalog,
    names: &'c [Name],
) -> impl Iterator<Item = (Name<'c>, &'c Child)> {
    let all = names.iter().map(|n| (*n, c.children(n.0, n.1)));
    let all = all.flat_map(|(n, list)| list.iter().map(move |k| (n, k)));
    all.filter(|(_, k)| !names.contains(&(&k.table.schema, &k.table.name)))
}

/// Fails if other tables refer to those that are to go.
pub fn may_drop(c: &Catalog, names: &[Name]) -> Result<()> {
    let Some((name, k)) = children_of(c, names).next() else {
        return Ok(());
    };
    let text = format!(
        "Cannot drop table '{}' referenced by a foreign key constraint '{}' on table '{}'.",
        name.1,
        k.key().name,
        k.table.name
    );
    Err(error(3730, text))
}

/// Fails if other tables refer to one that is to lose its rows.
pub fn may_empty(c: &Catalog, name: Name) -> Result<()> {
    let names = [name];
    let Some((_, k)) = children_of(c, &names).next() else {
        return Ok(());
    };
    let text = format!(
        "Cannot truncate a table referenced in a foreign key constraint (`{}`.`{}`, CONSTRAINT \
         `{}`)",
        k.table.schema,
        k.table.name,
        k.key().name
    );
    Err(error(1701, text))
}

/// Fails if a foreign key needs an index.
pub fn may_drop_index(c: &Catalog, t: &Table, index: &str) -> Result<()> {
    let mut left = (*t.def).clone();
    left.indexes
        .retain(|ix| !ix.name.eq_ignore_ascii_case(index));
    let own = t.def.foreign_keys.iter().map(|k| k.columns.clone());
    let others = c.children(&t.schema, &t.name).iter();
    let others = others.filter_map(|k| referred(k.key(), &t.def));
    let mut all = own.chain(others);
    if all.any(|k| t.def.leading(&k).is_some() && left.leading(&k).is_none()) {
        let text = format!("Cannot drop index '{index}': needed in a foreign key constraint");
        return Err(error(1553, text));
    }
    Ok(())
}
