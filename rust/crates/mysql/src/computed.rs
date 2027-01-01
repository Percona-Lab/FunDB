//! Expressions that an index has the values of: a condition or an order with one reads the column
//! that holds them, so that the index can be used.

use crate::bind::bare;
use crate::ddl::print::{Printer, constant};
use crate::describe::quote_name;
use crate::expr::Expr;
use crate::query::{Output, Source};
use crate::scope::{Binder, ON, ORDER, WHERE};
use fundb_engine::Result;
use fundb_parser::{ColumnName, Expr as Ast, deep};
use fundb_store::Kind;
use fundb_store::catalog::{Column, ColumnType, IndexState};
use std::cell::{Cell, RefCell};

/// The first column of each index that has the values of an expression.
fn candidates(s: &Source) -> impl Iterator<Item = (usize, &Column)> {
    let t = s.table().filter(|_| !s.left);
    let indexes = t.into_iter().flat_map(|t| &t.def.indexes);
    let used = indexes.filter(|ix| ix.state == IndexState::Public && !ix.invisible);
    let first = used.flat_map(move |ix| ix.columns.iter().map(move |&c| (c, t)));
    first
        .filter_map(|(c, t)| Some((c, &t?.def.columns[c])))
        .filter(|(_, c)| !c.generated.is_empty())
}

impl Binder<'_> {
    /// The column with the values of `e`, if there is one and it may stand here for it.
    pub fn stored_value(&mut self, e: &Ast) -> Result<Option<Expr>> {
        let s = &self.scopes[self.scopes.len() - 1];
        let b = &s.block;
        let sorts =
            s.clause == ORDER && !b.distinct && b.group.is_empty() && b.aggregates.is_empty();
        let computes = matches!(
            bare(e),
            Ast::BinaryOperation(_)
                | Ast::UnaryOperation(_)
                | Ast::FuncCall(_)
                | Ast::FuncCast(_)
                | Ast::Case(_)
                | Ast::IsNull(_)
                | Ast::PatternIn(_)
                | Ast::Between(_)
                | Ast::PatternLikeOrIlike(_)
                | Ast::SetCollation(_)
        );
        if !(sorts || matches!(s.clause, WHERE | ON)) || !computes {
            return Ok(None);
        }
        // Names and literals as they are in definitions.
        let (source, mixed) = (Cell::new(None), Cell::new(false));
        let literals = RefCell::new(vec![]);
        let name = |n: &ColumnName| {
            let written = n.name.o().as_str();
            let Some((at, c)) = self.place_of(n) else {
                mixed.set(true);
                return String::new();
            };
            // ORDER BY sees the names of the select list first.
            let here = |e: &Expr| e.column().is_some_and(|p| (p.source, p.column) == (at, c));
            let other = |o: &Output| o.name.eq_ignore_ascii_case(&written) && !here(&o.e);
            mixed.set(mixed.get() || sorts && b.out.iter().any(other));
            mixed.set(mixed.get() || source.replace(Some(at)).is_some_and(|s| s != at));
            quote_name(&b.sources[at as usize].columns[c as usize].name)
        };
        let marker = |offset: u32| {
            let n = self.markers.partition_point(|&m| m < offset);
            let v = self.params.get(n)?.literal.as_ref()?;
            literals.borrow_mut().push(n);
            constant(&v.get())
        };
        let mut p = Printer {
            name: &name,
            marker: &marker,
            out: String::new(),
        };
        let printed = p.expr(e).is_ok();
        let text = p.out;
        let Some(at) = source.get().filter(|_| printed && !mixed.get()) else {
            return Ok(None);
        };
        let of = &b.sources[at as usize];
        let found: Vec<(usize, bool, ColumnType)> = candidates(of)
            .filter(|(_, c)| c.generated == text)
            .map(|(i, c)| (i, c.hidden, c.kind))
            .collect();
        let literals = literals.into_inner();
        let Some(&(column, hidden, width)) = found.iter().find(|f| f.1).or(found.first()) else {
            return Ok(None);
        };
        if !hidden {
            // The column has the type of its declaration, which may hold other values.
            let used: Vec<Vec<bool>> = b.sources.iter().map(|s| s.used.clone()).collect();
            let was = std::mem::take(&mut self.indexed);
            let e = deep(|| self.expr(e));
            self.indexed = was;
            for (s, used) in self.scope().block.sources.iter_mut().zip(used) {
                s.used = used;
            }
            let (own, of) = (
                e?.t,
                self.scope().block.sources[at as usize].columns[column].t,
            );
            let same = (own.kind, own.scale, own.collation) == (of.kind, of.scale, of.collation);
            let fits = match own.kind {
                Kind::Int | Kind::Uint => own.width.unwrap_or(ColumnType::BigInt) == width,
                Kind::String | Kind::Bytes | Kind::Decimal => own.length <= of.length,
                _ => true,
            };
            if !same || !fits {
                return Ok(None);
            }
        }
        for n in literals {
            self.params[n].fixed = true;
        }
        Ok(Some(self.scope().take(at, column as u32)))
    }
}
