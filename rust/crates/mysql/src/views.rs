//! Views in queries: a view is a source with the query of its definition.

use crate::error::{error, unsupported};
use crate::accounts::rights::Rights;
use crate::query::{Block, Secret, Source, What};
use crate::scope::{Binder, Scope, derived};
use crate::statement::walk;
use fundb_collate::Collation;
use fundb_engine::{Error, Result};
use fundb_parser::{NodeRef, Parser, ResultSet, Stmt, deep};
use fundb_store::RowLock;
use fundb_store::catalog::View;
use fundb_store::schemas::Catalog;
use fundb_store::table::Table;
use std::sync::Arc;

/// How many views may be within each other. Those that exist do not read themselves, but a view that
/// one reads can have been made again since.
const MOST_NESTED: usize = 64;

/// The query of a view, or nothing if it cannot be read. It is kept with the definition.
pub fn parsed(t: &Table, v: &View) -> Option<Arc<ResultSet>> {
    let parse = || {
        let query = match Parser::new().parse_one(v.query.as_bytes()).ok()? {
            Stmt::Select(x) => ResultSet::Select(x),
            Stmt::SetOpr(x) => ResultSet::SetOpr(x),
            _ => return None,
        };
        Some(Arc::new(query))
    };
    let kept = t.parsed.get_or_init(|| Arc::new(parse()));
    kept.downcast_ref::<Option<Arc<ResultSet>>>()?.clone()
}

/// The tables and views that a view reads, also by means of others. It is empty for a table.
pub(crate) fn read_by(c: &Catalog, t: &Arc<Table>) -> Vec<Arc<Table>> {
    let mut all = vec![t.clone()];
    let mut i = 0;
    while let Some(t) = all.get(i).cloned() {
        i += 1;
        let Some(v) = &t.def.view else { continue };
        let Some(query) = parsed(&t, v) else { continue };
        walk((&*query).into(), &mut |n| {
            let NodeRef::TableName(x) = n else { return };
            let schema = match x.schema.is_empty() {
                true => v.schema.as_str().into(),
                false => x.schema.o().as_str(),
            };
            // Names of common table expressions are of no harm here.
            if let Some(t) = c.table(&schema, &x.name.o().as_str())
                && !all.iter().any(|o| Arc::ptr_eq(o, t))
            {
                all.push(t.clone());
            }
        });
    }
    all.split_off(1)
}

/// Errors that say that the query of a view does not fit what is there now.
fn is_outdated(e: &Error) -> bool {
    let code = crate::error::sent(e).code;
    matches!(
        code,
        1046 | 1049 | 1052 | 1054 | 1109 | 1142 | 1143 | 1146 | 1176 | 1305 | 1356 | 1630
    )
}

pub fn invalid(t: &Table) -> Error {
    let text = format!(
        "View '{}.{}' references invalid table(s) or column(s) or function(s) or definer/invoker of \
         view lack rights to use them",
        t.schema, t.name
    );
    error(1356, text)
}

/// Locks the rows that a view reads as those of the query that reads the view.
fn lock(b: &mut Block, lock: RowLock, guard: bool) {
    (b.locking, b.lock, b.guard) = (true, lock, guard);
    for s in b.sources.iter_mut().filter(|s| s.view.is_some()) {
        if let What::Derived(parts) = &mut s.what {
            parts
                .iter_mut()
                .for_each(|p| deep(|| self::lock(&mut p.block, lock, guard)));
        }
    }
}

/// Whose rights count.
#[derive(Clone, Default)]
enum Acting {
    /// Those of whoever runs the statement.
    #[default]
    Reader,
    Definer(Arc<Rights>),
    /// Nobody's: everything is allowed, to find out only whether a view fits what is there.
    Any,
}

/// What is known inside of a view.
#[derive(Default)]
pub struct Inside {
    acting: Acting,
    /// How many views are around the present place.
    pub nested: usize,
    /// The query of the view comes next, with this many scopes around it. It is no UNION.
    next: Option<usize>,
    /// The fields that the view may not read. That is an error only for statements that use them.
    pub barred: Vec<usize>,
}

impl Inside {
    /// Whether a query that begins is that of the view. Those in it are not.
    pub fn begins(&mut self, scopes: usize) -> bool {
        self.next.take() == Some(scopes)
    }

    pub fn bar(&mut self, field: usize) {
        if self.barred.last() != Some(&field) {
            self.barred.push(field);
        }
    }
}

impl Binder<'_> {
    /// What can be done at the present place, unless everything.
    pub fn rights(&self) -> Option<&Arc<Rights>> {
        match &self.inside.acting {
            Acting::Reader => self.variables.rights(),
            Acting::Definer(r) => Some(r),
            Acting::Any => None,
        }
    }

    /// Whose rights count for what a view reads.
    fn acting_in(&mut self, v: &View) -> Result<Acting> {
        let now = self.inside.acting.clone();
        if matches!(now, Acting::Any) || v.security.eq_ignore_ascii_case("invoker") {
            return Ok(now);
        }
        self.definers = true;
        let rights = self.variables.definer(&v.definer, &self.catalog.accounts)?;
        Ok(rights.map_or(Acting::Any, Acting::Definer))
    }

    /// An error for a view whose query does not fit what is there now.
    pub fn check_view(&mut self, t: &Arc<Table>) -> Result<()> {
        let Some(v) = &t.def.view else { return Ok(()) };
        self.scopes.push(Scope::default());
        let before = std::mem::replace(&mut self.inside.acting, Acting::Any);
        let done = self.view(t, v, "");
        self.inside.acting = before;
        self.scopes.pop();
        done.map(|_| ())
    }

    /// A view as a source.
    pub fn view(&mut self, t: &Arc<Table>, v: &View, alias: &str) -> Result<Source> {
        if self.inside.nested == MOST_NESTED {
            return Err(unsupported("this many views within each other"));
        }
        let query = parsed(t, v).ok_or_else(|| invalid(t))?;
        let inside = Inside {
            acting: self.acting_in(v)?,
            nested: self.inside.nested + 1,
            next: matches!(&*query, ResultSet::Select(_)).then_some(self.scopes.len()),
            barred: vec![],
        };
        let around = std::mem::replace(&mut self.inside, inside);
        // It sees its own database, and nothing of what is around it.
        let schema = self.schema.replace(v.schema.as_str().into());
        let text = self.build.text;
        self.build.text = Collation::named(&v.collation).unwrap_or(text);
        let with = std::mem::take(&mut self.with);
        let closed = self
            .scopes
            .iter_mut()
            .map(|s| std::mem::replace(&mut s.closed, true));
        let closed: Vec<bool> = closed.collect();
        let (notes, lost) = (self.notes.len(), self.lost.take());
        let origins = self.origins.take(); // they are about the text of the query outside
        let names: Vec<_> = v.columns.iter().map(|c| c.as_str().into()).collect();
        let done = deep(|| self.query(&query))
            .map(|p| self.even(p))
            .and_then(|p| derived(alias, p, &names));
        let inside = std::mem::replace(&mut self.inside, around);
        self.notes.truncate(notes);
        (self.schema, self.build.text, self.with, self.lost) = (schema, text, with, lost);
        self.origins = origins;
        for (s, c) in self.scopes.iter_mut().zip(closed) {
            s.closed = c;
        }
        let mut source = done.map_err(|e| if is_outdated(&e) { invalid(t) } else { e })?;
        source.schema = t.schema.as_str().into();
        source.view = Some(t.clone());
        for i in inside.barred {
            source.columns[i].secret = Some(Secret::Inside(t.clone()));
        }
        let around = &self.scope().block;
        let (locking, how, guard) = (around.locking, around.lock, around.guard);
        if let (true, What::Derived(parts)) = (locking, &mut source.what) {
            parts
                .iter_mut()
                .for_each(|p| lock(&mut p.block, how, guard));
        }
        Ok(source)
    }
}
