//! Definitions while statements make or change them.

use super::stored::{self, Of};
use crate::bind::bare;
use crate::convert::NOTE;
use crate::error::{error, unsupported};
use crate::query::{Source, SourceColumn, What};
use crate::scope::{Binder, Scope};
use crate::statement::binder;
use crate::types::Type;
use crate::variables::Vars;
use fundb_engine::{Error, Result};
use fundb_parser::{
    ColumnName, ColumnPosition, ColumnPositionType, Constraint, ConstraintType, Expr as Ast,
    IndexOption, IndexPartSpecification, IndexType, IndexVisibility, P, UNSPECIFIED_LENGTH,
};
use fundb_store::catalog::{
    Check, Column, ColumnType, Index, IndexState, Table as Definition, TextIndex,
};
use fundb_store::{Catalog, Kind};
use std::sync::Arc;

/// The generated primary key of a table declared without one.
const HIDDEN_KEY: &str = "(row id)";
/// The one of `sql_generate_invisible_primary_key`.
const GENERATED_KEY: &str = "my_row_id";
/// What the names of columns begin with that hold the values of an expression in an index.
const COMPUTED: &str = "!hidden!";

/// MySQL's limit for the size of an index entry.
const MAX_KEY_BYTES: u64 = 3072;

/// A definition in which everything refers to columns by their ids instead of their positions, so
/// that columns can move.
pub struct Design {
    pub name: String,
    pub def: Definition,
}

/// A key as it is written in a statement.
#[derive(Clone, Copy)]
pub struct Key<'s> {
    pub name: &'s str,
    pub kind: KeyKind,
    pub parts: &'s [IndexPartSpecification],
    pub option: Option<&'s IndexOption>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    Primary,
    Unique,
    Plain,
    FullText,
}

impl<'s> Key<'s> {
    /// The key that the definition of a column asks for.
    pub fn of_column(kind: KeyKind, part: &'s IndexPartSpecification) -> Key<'s> {
        Key {
            name: "",
            kind,
            parts: std::slice::from_ref(part),
            option: None,
        }
    }

    /// The key of a constraint that is one. `name` is that of the constraint.
    pub fn of(k: &'s Constraint, name: &'s str) -> Result<Key<'s>> {
        use ConstraintType as C;
        let kind = match k.tp {
            C::PrimaryKey => KeyKind::Primary,
            C::Key | C::Index => KeyKind::Plain,
            C::Uniq | C::UniqKey | C::UniqIndex => KeyKind::Unique,
            C::Fulltext => KeyKind::FullText,
            _ => return Err(unsupported("this kind of index")),
        };
        if k.is_empty_index {
            return Err(error(1280, "Incorrect index name ''"));
        }
        Ok(Key {
            name,
            kind,
            parts: &k.keys,
            option: k.option.as_deref(),
        })
    }
}

/// Whether a statement says where a column goes.
pub fn is_place(p: Option<&ColumnPosition>) -> bool {
    p.is_some_and(|p| p.tp != ColumnPositionType::None)
}

/// The generated invisible primary key stays as it is.
pub fn not_generated_key(c: &Column) -> Result<()> {
    if c.name != GENERATED_KEY || !c.invisible || !c.auto_increment {
        return Ok(());
    }
    let text = format!(
        "Altering generated invisible primary key column '{GENERATED_KEY}' is not allowed."
    );
    Err(error(4110, text))
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// Calls `f` for everything that refers to a column.
fn places(def: &mut Definition, f: &mut dyn FnMut(&mut usize)) {
    def.primary_key.iter_mut().for_each(&mut *f);
    for ix in def.indexes.iter_mut().chain(&mut def.fulltext) {
        for list in [&mut ix.columns, &mut ix.holds, &mut ix.include] {
            list.iter_mut().for_each(&mut *f);
        }
    }
    for k in &mut def.foreign_keys {
        k.columns.iter_mut().for_each(&mut *f);
    }
    if let Some(p) = &mut def.period {
        f(&mut p.start);
        f(&mut p.end);
    }
}

fn no_key_column(name: &str) -> Error {
    let text = format!("Key column '{name}' doesn't exist in table");
    error(1072, text)
}

/// Fails if a table has no key for `sql_require_primary_key`.
pub fn key_required(vars: &Vars, d: &Design) -> Result<()> {
    let first = d.def.primary_key.first().and_then(|id| d.column(*id).ok());
    let has = first.is_some_and(|c| !c.hidden) || d.def.index("PRIMARY").is_some();
    if has || !vars.is_on("sql_require_primary_key") {
        return Ok(());
    }
    let text = "Unable to create or change a table without a primary key, when the system variable \
        'sql_require_primary_key' is set. Add a primary key to the table or unset this variable to \
        avoid this message. Note that tables without a primary key can cause performance problems \
        in row-based replication, so please consult your DBA before changing this setting.";
    Err(error(3750, text))
}

pub fn several_primary() -> Error {
    error(1068, "Multiple primary key defined")
}

fn wrong_prefix() -> Error {
    let text = "Incorrect prefix key; the used key part isn't a string, the used length is longer \
        than the key part, or the storage engine doesn't support unique prefix keys";
    error(1089, text)
}

pub fn duplicate_column(name: &str) -> Error {
    error(1060, format!("Duplicate column name '{name}'"))
}

impl Design {
    pub fn new(name: &str) -> Design {
        Design {
            name: name.into(),
            def: Definition {
                next_column_id: 1,
                ..Definition::default()
            },
        }
    }

    pub fn of(name: &str, def: &Definition) -> Design {
        let mut def = def.clone();
        let ids: Vec<usize> = def.columns.iter().map(|c| c.id as usize).collect();
        places(&mut def, &mut |c| *c = ids[*c]);
        let next = ids.iter().max().map_or(1, |n| *n as u32 + 1);
        def.next_column_id = def.next_column_id.max(next);
        Design {
            name: name.into(),
            def,
        }
    }

    pub fn column(&self, id: usize) -> Result<&Column> {
        let c = self.def.columns.iter().find(|c| c.id as usize == id);
        c.ok_or(Error::Plan("no such column"))
    }

    pub fn find(&self, name: &str) -> Option<&Column> {
        self.def
            .columns
            .iter()
            .find(|c| !c.hidden && same(&c.name, name))
    }

    /// Adds a column, at the end unless the statement has another place for it. Returns its id.
    pub fn add(&mut self, mut c: Column, place: Option<&ColumnPosition>) -> Result<usize> {
        if self.find(&c.name).is_some() {
            return Err(duplicate_column(&c.name));
        }
        c.id = self.def.next_column_id;
        self.def.next_column_id += 1;
        let id = c.id as usize;
        self.place(c, place)?;
        Ok(id)
    }

    pub fn place(&mut self, c: Column, place: Option<&ColumnPosition>) -> Result<()> {
        let columns = &mut self.def.columns;
        let at = match place.map(|p| (p.tp, &p.relative_column)) {
            Some((ColumnPositionType::First, _)) => 0,
            Some((ColumnPositionType::After, Some(n))) => {
                let n = n.name.o().as_str();
                let at = columns.iter().position(|c| !c.hidden && same(&c.name, &n));
                let none = || error(1054, format!("Unknown column '{n}' in '{}'", self.name));
                at.ok_or_else(none)? + 1
            }
            _ => columns.len(),
        };
        columns.insert(at, c);
        Ok(())
    }

    /// The columns of a key, and how many characters it has of each. That is empty if it has all.
    fn key_columns(&mut self, vars: &Vars, k: &Key) -> Result<(Vec<usize>, Vec<usize>)> {
        let (mut columns, mut prefixes) = (vec![], vec![]);
        for p in k.parts {
            let c = match (&p.column, &p.expr) {
                (_, Some(e)) => {
                    let id = self.functional(vars, e, k.name)?;
                    self.column(id)?
                }
                (Some(n), None) => {
                    let name = n.name.o().as_str();
                    if p.length == 0 {
                        return Err(error(1391, format!("Key part '{name}' length cannot be 0")));
                    }
                    let c = self.find(&name).filter(|c| !c.implicit);
                    c.ok_or_else(|| no_key_column(&name))?
                }
                _ => return Err(unsupported("this key")),
            };
            let id = c.id as usize;
            if columns.contains(&id) {
                return Err(duplicate_column(&c.name));
            }
            let (length, most) = (p.length.max(0) as usize, c.length as usize);
            let text = c.kind == ColumnType::Text;
            if length > 0 && (!c.kind.is_text() || !text && length > most) {
                return Err(wrong_prefix());
            }
            columns.push(id);
            prefixes.push(if text || length < most { length } else { 0 });
        }
        if prefixes.iter().all(|n| *n == 0) {
            prefixes.clear();
        }
        self.check_key(&columns, &prefixes)?;
        Ok((columns, prefixes))
    }

    /// Checks that a key can have such columns.
    fn check_key(&self, columns: &[usize], prefixes: &[usize]) -> Result<()> {
        let mut size = 0;
        for (i, &id) in columns.iter().enumerate() {
            let c = self.column(id)?;
            let name = &c.name;
            let wide = if c.binary { 1 } else { 4 };
            let prefix = prefixes.get(i).copied().unwrap_or(0) as u64;
            size += match c.kind {
                _ if prefix > 0 => prefix * wide,
                ColumnType::Vector => {
                    let text =
                        format!("Non-scalar (e.g., vector) column '{name}' cannot be used as key.");
                    return Err(error(6134, text));
                }
                ColumnType::Json => {
                    let text = format!(
                        "JSON column '{name}' supports indexing only via generated columns on a \
                         specified JSON path."
                    );
                    return Err(error(3152, text));
                }
                ColumnType::Text | ColumnType::Geometry => {
                    let text = format!(
                        "BLOB/TEXT column '{name}' used in key specification without a key length"
                    );
                    return Err(error(1170, text));
                }
                k if k.is_text() && c.length == 0 && c.hidden => {
                    let text = format!(
                        "The used storage engine cannot index the expression '{}'.",
                        c.generated
                    );
                    return Err(error(3761, text));
                }
                k if k.is_text() && c.length == 0 => {
                    let text = format!("The used storage engine can't index column '{name}'");
                    return Err(error(1167, text));
                }
                k if k.is_text() => c.length as u64 * wide,
                _ => 8,
            };
        }
        if size > MAX_KEY_BYTES {
            let text =
                format!("Specified key was too long; max key length is {MAX_KEY_BYTES} bytes");
            return Err(error(1071, text));
        }
        Ok(())
    }

    /// The hidden column that has the values of an expression for an index.
    fn functional(&mut self, vars: &Vars, e: &Ast, index: &str) -> Result<usize> {
        if matches!(bare(e), Ast::ColumnName(_)) {
            let text = "Functional index on a column is not supported. Consider using a regular \
                index instead.";
            return Err(error(3762, text));
        }
        let index = if index.is_empty() {
            "functional_index"
        } else {
            index
        };
        stored::check(Of::Index, index, e)?;
        let text = stored::text_of(e, &self.def.columns)?;
        if let Some(c) = self
            .def
            .columns
            .iter()
            .find(|c| c.hidden && c.generated == text)
        {
            return Ok(c.id as usize);
        }
        if matches!(bare(e), Ast::FuncCast(x) if x.tp.as_ref().is_some_and(|t| t.is_array())) {
            return Err(unsupported("indexes on the elements of a JSON array"));
        }
        let mut b = self.binder(vars);
        b.clause("functional index");
        let t = b.expr(e)?.t;
        if t.kind == Kind::Json {
            let text = "Cannot create a functional index on a function that returns a JSON or \
                GEOMETRY value.";
            return Err(error(3753, text));
        }
        let mut c = column_for(&format!("{COMPUTED}{}", self.def.next_column_id), &t);
        if c.kind == ColumnType::Text || c.kind.is_text() && c.length > 512 {
            let text = "Cannot create a functional index on an expression that returns a BLOB or \
                TEXT. Please consider using CAST.";
            return Err(error(3757, text));
        }
        (c.hidden, c.not_null, c.generated) = (true, false, text);
        self.add(c, None)
    }

    /// A binder for expressions that read a row of the table.
    fn binder<'v>(&self, vars: &'v Vars) -> Binder<'v> {
        let mut b = binder(vars, None, &Arc::new(Catalog::default()));
        b.scopes.push(Scope::default());
        b.scope().block.sources.push(row_of(&self.name, &self.def));
        b
    }

    pub fn has_primary(&self) -> bool {
        !self.def.primary_key.is_empty() || self.def.index("PRIMARY").is_some()
    }

    pub fn forget_primary(&mut self) {
        self.def.primary_key.clear();
        self.def.key_comment.clear();
        self.def.key_desc.clear();
        self.def.key_btree = false;
    }

    /// Removes what `hide_key` has added.
    pub fn unhide_key(&mut self) {
        self.def.columns.retain(|c| c.name != HIDDEN_KEY);
        self.forget_primary();
    }

    /// The column that `generate_key` has added.
    pub fn generated_key(&self) -> Option<&Column> {
        self.find(GENERATED_KEY)
    }

    /// Puts another column in the place of one that is gone, or removes it from all keys.
    pub fn replace(&mut self, old: usize, new: Option<usize>) {
        if let Some(new) = new {
            places(&mut self.def, &mut |c| {
                if *c == old {
                    *c = new;
                }
            });
            return;
        }
        let of_key = |list: &mut Vec<usize>, others: [&mut Vec<usize>; 2], desc: &mut Vec<bool>| {
            let Some(at) = list.iter().position(|c| *c == old) else {
                return;
            };
            list.remove(at);
            for more in others {
                if at < more.len() {
                    more.remove(at);
                }
            }
            if at < desc.len() {
                desc.remove(at);
            }
        };
        let def = &mut self.def;
        of_key(&mut def.primary_key, [&mut vec![], &mut vec![]], &mut def.key_desc);
        for ix in def.indexes.iter_mut().chain(&mut def.fulltext) {
            of_key(&mut ix.columns, [&mut ix.prefixes, &mut vec![]], &mut ix.desc);
            ix.include.retain(|c| *c != old);
            ix.holds.retain(|c| *c != old);
        }
        def.indexes.retain(|ix| !ix.columns.is_empty());
        def.fulltext.retain(|ix| !ix.columns.is_empty());
        if def.primary_key.is_empty() {
            self.forget_primary();
        }
    }

    fn set_primary(&mut self, vars: &Vars, k: &Key) -> Result<()> {
        if self.has_primary() {
            return Err(several_primary());
        }
        if k.parts.iter().any(|p| p.expr.is_some()) {
            return Err(error(3756, "The primary key cannot be a functional index"));
        }
        let (columns, prefixes) = self.key_columns(vars, k)?;
        for c in &mut self.def.columns {
            c.not_null |= columns.contains(&(c.id as usize));
        }
        let mut ix = Index {
            name: "PRIMARY".into(),
            unique: true,
            columns,
            prefixes,
            state: IndexState::Public,
            ..Index::default()
        };
        self.set_options(vars, k, &mut ix)?;
        if ix.invisible {
            return Err(error(3522, "A primary key index cannot be invisible"));
        }
        if ix.prefixes.is_empty() {
            self.def.primary_key = ix.columns;
            (self.def.key_comment, self.def.key_btree) = (ix.comment, ix.btree);
            self.def.key_desc = ix.desc;
        } else {
            // Prefixes do not tell rows apart for the store, so a hidden key does.
            self.def.indexes.insert(0, ix);
        }
        Ok(())
    }

    /// Gives a table without a primary key one that nobody sees, by which rows are found.
    pub fn hide_key(&mut self) -> Result<()> {
        let id = self.add(
            Column {
                name: HIDDEN_KEY.into(),
                kind: ColumnType::BigInt,
                unsigned: true,
                not_null: true,
                auto_increment: true,
                hidden: true,
                ..Column::default()
            },
            None,
        )?;
        self.def.primary_key = vec![id];
        Ok(())
    }

    /// Adds the primary key of `sql_generate_invisible_primary_key`.
    pub fn generate_key(&mut self) -> Result<()> {
        let failed = |why: &str| {
            let text = format!("Failed to generate invisible primary key. {why} already exists.");
            (4108, text)
        };
        if self.find(GENERATED_KEY).is_some() {
            let (code, text) = failed(&format!("Column '{GENERATED_KEY}'"));
            return Err(error(code, text));
        }
        if self.def.columns.iter().any(|c| c.auto_increment) {
            return Err(error(4109, failed("Auto-increment column").1));
        }
        let first = ColumnPosition {
            tp: ColumnPositionType::First,
            relative_column: None,
        };
        let c = Column {
            name: GENERATED_KEY.into(),
            kind: ColumnType::BigInt,
            unsigned: true,
            not_null: true,
            auto_increment: true,
            invisible: true,
            ..Column::default()
        };
        self.def.primary_key = vec![self.add(c, Some(&first))?];
        Ok(())
    }

    /// Reads the options of a key.
    fn set_options(&self, vars: &Vars, k: &Key, ix: &mut Index) -> Result<()> {
        if k.parts.iter().any(|p| p.desc) {
            ix.desc = k.parts.iter().map(|p| p.desc).collect();
        }
        ix.bare = !vars.is_on("fundb_index_texts");
        let Some(o) = k.option else { return Ok(()) };
        ix.comment = o.comment.as_str().into_owned();
        if ix.comment.chars().count() > 1024 {
            let text = format!("Comment for index '{}' is too long (max = 1024)", ix.name);
            return Err(error(1688, text));
        }
        ix.invisible = o.visibility == IndexVisibility::Invisible;
        ix.btree = o.tp == IndexType::Btree;
        Ok(())
    }

    /// Adds a key, with a name if it has none. Returns the name.
    pub fn add_key(&mut self, vars: &mut Vars, k: &Key) -> Result<String> {
        if k.kind == KeyKind::Primary {
            return self.set_primary(vars, k).map(|()| "PRIMARY".into());
        }
        let (columns, prefixes) = match k.kind {
            KeyKind::FullText => (self.text_columns(k)?, vec![]),
            _ => self.key_columns(vars, k)?,
        };
        let taken = |n: &str| same(n, "PRIMARY") || self.def.index(n).is_some();
        let mut name = k.name.to_string();
        if name.is_empty() {
            let base = match k.parts.iter().any(|p| p.expr.is_some()) {
                true => "functional_index",
                false => &self.column(columns[0])?.name,
            };
            let others = (2..).map(|n| format!("{base}_{n}"));
            let mut all = std::iter::once(base.to_string()).chain(others);
            name = all.find(|n| !taken(n)).unwrap_or_default();
        }
        if same(&name, "PRIMARY") {
            return Err(error(1280, format!("Incorrect index name '{name}'")));
        }
        if taken(&name) {
            return Err(error(1061, format!("Duplicate key name '{name}'")));
        }
        let mut ix = Index {
            name: name.clone(),
            unique: k.kind == KeyKind::Unique,
            columns,
            prefixes,
            state: IndexState::Public,
            ..Index::default()
        };
        self.set_options(vars, k, &mut ix)?;
        if k.kind == KeyKind::FullText {
            let parser = match k.option {
                Some(o) if !o.parser_name.is_empty() => o.parser_name.o().as_str().into_owned(),
                _ => String::new(),
            };
            let ngram = parser.eq_ignore_ascii_case("ngram");
            if !parser.is_empty() && !ngram {
                return Err(error(1128, format!("Function '{parser}' is not defined")));
            }
            ix.text = Some(TextIndex {
                ngram,
                all_words: false,
            });
            self.def.fulltext.push(ix);
            return Ok(name);
        }
        if k.option.is_some_and(|o| o.tp == IndexType::Hash) {
            let text = "This storage engine does not support the HASH index algorithm, storage \
                engine default was used instead.";
            vars.note(3502 | NOTE, text);
        }
        let like = |o: &Index| {
            (&o.columns, &o.prefixes, &o.desc, o.unique)
                == (&ix.columns, &ix.prefixes, &ix.desc, ix.unique)
        };
        if self.def.indexes.iter().any(like) {
            let text = format!(
                "Duplicate index '{name}' defined on the table '{}'. This is deprecated and will \
                 be disallowed in a future release.",
                self.name
            );
            vars.note(1831, text);
        }
        self.def.indexes.push(ix);
        Ok(name)
    }

    fn text_columns(&self, k: &Key) -> Result<Vec<usize>> {
        let mut out: Vec<&Column> = vec![];
        for p in k.parts {
            let Some(n) = &p.column else {
                return Err(unsupported("FULLTEXT indexes on expressions"));
            };
            let name = n.name.o().as_str();
            let c = self.find(&name).ok_or_else(|| no_key_column(&name))?;
            let other = out.first().is_some_and(|o| o.collation != c.collation);
            if !c.kind.is_text() || c.binary || other {
                let text = format!("Column '{name}' cannot be part of FULLTEXT index");
                return Err(error(1283, text));
            }
            out.push(c);
        }
        Ok(out.iter().map(|c| c.id as usize).collect())
    }

    pub fn has_check(&self, name: &str) -> bool {
        self.def
            .checks
            .iter()
            .any(|k| !k.period && same(&k.name, name))
    }

    /// Adds a CHECK constraint, of a column if that is given.
    pub fn add_check(
        &mut self,
        name: &str,
        e: &Ast,
        enforced: bool,
        column: Option<&str>,
    ) -> Result<()> {
        let mut name = name.to_string();
        if name.is_empty() {
            let mut all = (1..).map(|n| format!("{}_chk_{n}", self.name));
            name = all.find(|n| !self.has_check(n)).unwrap_or_default();
        }
        if self.has_check(&name) {
            return Err(duplicate_check(&name));
        }
        stored::check(Of::Check, &name, e)?;
        for c in stored::columns_in(e) {
            if column.is_some_and(|own| !same(own, &c)) {
                let text = format!("Column check constraint '{name}' references other column.");
                return Err(error(3813, text));
            }
            if column.is_none() && self.find(&c).is_none() {
                let text =
                    format!("Check constraint '{name}' refers to non-existing column '{c}'.");
                return Err(error(3820, text));
            }
        }
        stored::check_condition(&name, e)?;
        let expr = stored::text_of(e, &self.def.columns)?;
        self.def.checks.push(Check {
            name,
            expr,
            not_enforced: !enforced,
            ..Check::default()
        });
        Ok(())
    }

    /// The error of dropping or renaming a column that something else is computed from.
    pub fn needed_by(&self, id: usize, name: &str) -> Result<()> {
        for x in &self.def.columns {
            if x.id as usize == id {
                continue;
            }
            if stored::uses(&x.default_expr, name) {
                let text = format!(
                    "Column '{name}' of table '{}' has a default value expression dependency and \
                     cannot be dropped or renamed.",
                    self.name
                );
                return Err(error(3774, text));
            }
            if !stored::uses(&x.generated, name) {
                continue;
            }
            if !x.hidden {
                let text = format!("Column '{name}' has a generated column dependency.");
                return Err(error(3108, text));
            }
            if self
                .def
                .indexes
                .iter()
                .any(|ix| ix.columns.contains(&(x.id as usize)))
            {
                let text = format!(
                    "Column '{name}' has a functional index dependency and cannot be dropped or \
                     renamed."
                );
                return Err(error(3837, text));
            }
        }
        Ok(())
    }

    /// Checks which columns the expressions of the definition read.
    fn check_references(&self) -> Result<()> {
        for (i, c) in self.def.columns.iter().enumerate() {
            let generated = !c.generated.is_empty();
            let text = if generated {
                &c.generated
            } else {
                &c.default_expr
            };
            if text.is_empty() {
                continue;
            }
            let name = &c.name;
            for n in stored::columns_of(text) {
                let at = self
                    .def
                    .columns
                    .iter()
                    .position(|o| !o.hidden && same(&o.name, &n));
                let Some(at) = at else { continue };
                let o = &self.def.columns[at];
                let later = at >= i;
                let index = self
                    .def
                    .indexes
                    .iter()
                    .find(|x| x.columns.contains(&(c.id as usize)));
                let (code, text) = match (o.auto_increment, index) {
                    (true, Some(ix)) if c.hidden => (
                        3754,
                        format!(
                            "Functional index '{}' cannot refer to an auto-increment column.",
                            ix.name
                        ),
                    ),
                    (true, _) if c.hidden => continue,
                    (true, _) if generated => (
                        3109,
                        format!("Generated column '{name}' cannot refer to auto-increment column."),
                    ),
                    (true, _) => (
                        3768,
                        format!(
                            "Default value expression of column '{name}' cannot refer to an \
                         auto-increment column."
                        ),
                    ),
                    _ if generated && !c.hidden && !o.generated.is_empty() && later => (
                        3107,
                        "Generated column can refer only to generated columns defined prior to it."
                            .into(),
                    ),
                    _ if !generated
                        && later
                        && !(o.generated.is_empty() && o.default_expr.is_empty()) =>
                    {
                        (
                            3767,
                            format!(
                                "Default value expression of column '{name}' cannot refer to a column \
                             defined after it if that column is a generated column or has an \
                             expression as default value."
                            ),
                        )
                    }
                    _ => continue,
                };
                return Err(error(code, text));
            }
        }
        for k in &self.def.checks {
            let reads = stored::columns_of(&k.expr);
            if reads
                .iter()
                .filter_map(|n| self.find(n))
                .any(|c| c.auto_increment)
            {
                let text = format!(
                    "Check constraint '{}' cannot refer to an auto-increment column.",
                    k.name
                );
                return Err(error(3818, text));
            }
        }
        Ok(())
    }

    /// There can be one AUTO_INCREMENT column, and it has to be the first of a key.
    fn check_auto(&self) -> Result<()> {
        let mut autos = self
            .def
            .columns
            .iter()
            .filter(|c| c.auto_increment && !c.hidden);
        let Some(c) = autos.next() else {
            return Ok(());
        };
        if matches!(c.kind, ColumnType::Vector | ColumnType::Geometry) {
            let text = format!("Incorrect column specifier for column '{}'", c.name);
            return Err(error(1063, text));
        }
        let id = c.id as usize;
        let keyed = self.def.primary_key.first() == Some(&id)
            || self.def.indexes.iter().any(|ix| ix.columns[0] == id);
        let number = c.kind.is_integer() || c.kind.is_float();
        if autos.next().is_some() || !number || c.default.is_some() || !keyed {
            let text = "Incorrect table definition; there can be only one auto column and it must \
                be defined as a key";
            return Err(error(1075, text));
        }
        if c.kind.is_float() {
            return Err(unsupported("AUTO_INCREMENT for a FLOAT or DOUBLE column"));
        }
        Ok(())
    }

    /// The complete definition.
    pub fn finish(mut self, vars: &Vars) -> Result<Definition> {
        let used = |c: &Column, d: &Definition| {
            let id = c.id as usize;
            !c.name.starts_with(COMPUTED) || d.indexes.iter().any(|ix| ix.columns.contains(&id))
        };
        let columns = std::mem::take(&mut self.def.columns);
        let columns = columns
            .into_iter()
            .filter(|c| !c.hidden || used(c, &self.def));
        self.def.columns = columns.collect();
        if self.def.columns.iter().all(|c| c.hidden || c.invisible) {
            return Err(error(
                4028,
                "A table must have at least one visible column.",
            ));
        }
        self.check_key(&self.def.primary_key, &[])?;
        for ix in &self.def.indexes {
            self.check_key(&ix.columns, &ix.prefixes)?;
        }
        super::check_names(&self.def)?;
        self.check_auto()?;
        self.check_references()?;
        let mut all = self.def.clone();
        for k in &mut all.checks {
            k.not_enforced = false;
        }
        self.binder(vars).rules(&self.name, &all)?;
        let mut def = self.def;
        let ids: Vec<usize> = def.columns.iter().map(|c| c.id as usize).collect();
        let at = |id: usize| ids.iter().position(|i| *i == id);
        let mut lost = false;
        places(&mut def, &mut |c| match at(*c) {
            Some(i) => *c = i,
            None => lost = true,
        });
        if lost {
            return Err(Error::Plan("a key of a column that is gone"));
        }
        def.sort_indexes();
        Ok(def)
    }
}

pub fn duplicate_check(name: &str) -> Error {
    let text = format!("Duplicate check constraint name '{name}'.");
    error(3822, text)
}

/// A row of a table, for its own expressions.
pub fn row_of(name: &str, def: &Definition) -> Source {
    let column = |c: &Column| SourceColumn {
        hidden: c.hidden,
        ..SourceColumn::new(c.name.clone(), Type::of_column(c))
    };
    let columns = def.columns.iter().map(column).collect();
    Source::new(name, "", What::Row(Arc::new(def.clone())), columns)
}

/// The column that holds the values of an expression, as CREATE TABLE ... SELECT makes it.
pub fn column_for(name: &str, t: &Type) -> Column {
    let mut c = Column {
        name: name.into(),
        not_null: t.not_null,
        ..Column::default()
    };
    match t.kind {
        Kind::Int | Kind::Uint => {
            c.unsigned = t.kind == Kind::Uint;
            c.kind = match t.width {
                _ if t.truth => ColumnType::Int,
                Some(w) => w,
                None if t.length > 0 && t.length < 10 => ColumnType::Int,
                None => ColumnType::BigInt,
            };
            if c.kind == ColumnType::Bit {
                c.length = t.length;
            }
        }
        Kind::Decimal => {
            (c.kind, c.scale) = (ColumnType::Decimal, t.scale);
            c.length = t.length.max(t.scale as u32 + 1).min(65);
        }
        Kind::Float => {
            c.kind = if t.short {
                ColumnType::Float
            } else {
                ColumnType::Double
            };
            if t.scale > 0 && t.scale <= 30 {
                let length = if t.length > 0 {
                    t.length
                } else {
                    17 + t.scale as u32
                };
                (c.length, c.scale) = (length, t.scale);
            }
        }
        Kind::Datetime => {
            (c.kind, c.scale) = (ColumnType::Datetime, t.scale);
            if t.width == Some(ColumnType::Timestamp) {
                c.kind = ColumnType::Timestamp;
            }
        }
        Kind::Date => c.kind = ColumnType::Date,
        Kind::Time => (c.kind, c.scale) = (ColumnType::Time, t.scale),
        Kind::Json => c.kind = ColumnType::Json,
        Kind::Null => (c.kind, c.binary) = (ColumnType::Varchar, true),
        _ => {
            (c.kind, c.length) = (ColumnType::Varchar, t.length);
            c.binary = t.kind == Kind::Bytes;
            c.collation = t.collation.into();
            if c.binary {
                c.collation = Default::default();
            }
            if c.length > 16383 {
                let wide = if c.binary { 1 } else { 4 };
                let bytes = t.length as u64 * wide;
                let sizes = &crate::describe::TEXT_SIZES[1..];
                let fits = sizes.iter().find(|s| bytes <= s.1 as u64);
                (c.kind, c.length) = (ColumnType::Text, fits.map_or(u32::MAX, |s| s.1));
            }
        }
    }
    c
}

/// The key part that is a whole column.
pub fn whole(name: &P<ColumnName>) -> IndexPartSpecification {
    IndexPartSpecification {
        column: Some(name.clone()),
        length: UNSPECIFIED_LENGTH,
        desc: false,
        expr: None,
    }
}
