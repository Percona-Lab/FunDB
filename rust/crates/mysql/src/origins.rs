//! What the names in a query were found to be. The definition of a view has it, so that the query
//! of the view means the same later and elsewhere.

use crate::bind::bare;
use crate::query::Output;
use crate::scope::Binder;
use fundb_engine::Result;
use fundb_parser::{ColumnNameExpr, Expr as Ast, SelectField, SelectStmt};
use std::collections::HashMap;
use std::sync::Arc;

/// A column by the names of its table.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Nothing for the columns of a UNION.
    pub table: Arc<str>,
    /// The database, or nothing if the table is a query.
    pub schema: Arc<str>,
    pub column: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Named {
    Column(Place),
    /// The name of a field of the select list.
    Field,
}

/// A field of the result, and its column if `*` stands for it.
pub type Field = (Arc<str>, Option<Place>);

#[derive(Default)]
pub struct Origins {
    /// By where the name is in the text.
    pub names: HashMap<u32, Named>,
    /// By what `begin_of` returns.
    pub fields: HashMap<usize, Vec<Field>>,
    /// The columns that NATURAL and USING compare, by the query and the number of the join in it.
    pub joins: HashMap<(usize, u32), Vec<[Place; 2]>>,
    /// There are several queries of the kind TABLE t, which cannot be told apart.
    pub mixed: bool,
    /// The join that comes next.
    next: (usize, u32),
    /// The column that the last name was.
    found: Option<Place>,
}

/// Where a field begins in the text, 0 for the one that TABLE stands for.
pub fn begin_of(f: &SelectField) -> usize {
    f.offset as usize
}

/// A number for a query: where its list begins.
pub fn number_of(x: &SelectStmt) -> usize {
    x.fields.fields.first().map_or(0, begin_of)
}

impl Binder<'_> {
    fn place(&self, scope: usize, (s, c): (u32, u32)) -> Place {
        let source = &self.scopes[scope].block.sources[s as usize];
        let column = &source.columns[c as usize];
        let (table, schema) = match source.joined {
            true => (&column.alias, &column.schema),
            false => (&source.alias, &source.schema),
        };
        Place {
            table: table.clone(),
            schema: schema.clone(),
            column: column.name.clone(),
        }
    }

    /// Notes the column that the present name is.
    pub fn found(&mut self, scope: usize, at: (u32, u32)) {
        if self.origins.is_some() {
            let place = self.place(scope, at);
            if let Some(o) = &mut self.origins {
                o.found = Some(place);
            }
        }
    }

    /// Notes what the name at a place of the text is. `column` has looked it up.
    pub fn note_name(&mut self, pos: u32) {
        if let Some(o) = &mut self.origins {
            let named = o.found.take().map_or(Named::Field, Named::Column);
            o.names.insert(pos, named);
        }
    }

    /// Notes the names of the fields from number `first` on, which `f` stands for.
    pub fn note_fields(&mut self, f: &SelectField, first: usize) {
        if self.origins.is_none() {
            return;
        }
        let top = self.scopes.len() - 1;
        let star = |o: &Output| {
            let c = o.e.column().filter(|_| f.expr.is_none())?;
            Some(self.place(top, (c.source, c.column)))
        };
        let out = &self.scopes[top].block.out[first..];
        let fields = out.iter().map(|o| (o.name.clone(), star(o))).collect();
        if let Some(o) = &mut self.origins {
            let at = begin_of(f);
            let before = o.fields.insert(at, fields);
            o.mixed |= at == 0 && before.is_some_and(|b| b != o.fields[&at]);
        }
    }

    /// The joins that are looked up from now on are those of `x`. Returns what was before.
    pub fn joins_of(&mut self, number: (usize, u32)) -> (usize, u32) {
        match &mut self.origins {
            Some(o) => std::mem::replace(&mut o.next, number),
            None => number,
        }
    }

    /// Notes the columns that the next join compares.
    pub fn note_join(&mut self, pairs: &[[(u32, u32); 2]]) {
        if self.origins.is_none() {
            return;
        }
        let top = self.scopes.len() - 1;
        let pairs = pairs.iter().map(|p| p.map(|at| self.place(top, at)));
        let pairs = pairs.collect();
        if let Some(o) = &mut self.origins {
            o.joins.insert(o.next, pairs);
            o.next.1 += 1;
        }
    }

    /// Looks up the names in an expression that stands for a field with the same text.
    pub fn note_same(&mut self, e: &Ast) -> Result<()> {
        if self.origins.is_some() {
            let loose = self.scope().loose.len();
            self.expr(e)?;
            self.scope().loose.truncate(loose);
        }
        Ok(())
    }

    pub fn column_named(&mut self, x: &ColumnNameExpr) -> Result<crate::expr::Expr> {
        let e = self.column(&x.name)?;
        self.note_name(x.pos);
        Ok(e)
    }
}

/// Whether a field has a name that its query made up.
pub fn is_unnamed(f: &SelectField) -> bool {
    f.as_name.is_empty() && !matches!(f.expr.as_ref().map(bare), None | Some(Ast::ColumnName(_)))
}
