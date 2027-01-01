//! SELECT and UNION.

use crate::bind::{bare, restored};
use crate::error::{error, unsupported};
use crate::expr::{Expr, Node};
use crate::query::{Block, Output, Part};
use crate::scope::{Binder, FIELDS, GROUP, HAVING, ORDER, Scope, WHERE, With, derived};
use crate::value::trim;
use fundb_engine::Result;
use fundb_parser::{
    self as parser, ByItem, CiStr, Expr as Ast, Limit, NodeMut, ResultSet, SelectField,
    SelectLockType, SelectStmt, SelectStmtKind, SetOprNode, SetOprStmt, SetOprType, Stmt, Str,
    WithClause, deep,
};
use fundb_store::{Kind, RowLock};
use std::sync::Arc;

impl Binder<'_> {
    /// Binds a query of any kind. More than one part is a UNION.
    pub fn query(&mut self, q: &ResultSet) -> Result<Vec<Part>> {
        deep(|| match q {
            ResultSet::Select(s) => self.select(s).map(one),
            ResultSet::SetOpr(s) => self.union(s),
            ResultSet::Subquery(s) => self.query(&s.query),
            _ => Err(unsupported("this kind of query")),
        })
    }

    /// The query that a statement is, or nothing if it is something else.
    pub fn statement(&mut self, s: &Stmt) -> Result<Option<Block>> {
        let parts = deep(|| match s {
            Stmt::Select(s) => self.select(s).map(one),
            Stmt::SetOpr(s) => self.union(s),
            _ => Ok(vec![]),
        })?;
        match parts.is_empty() {
            true => Ok(None),
            false => self.whole(parts).map(Some),
        }
    }

    /// Makes one query of a UNION, so that it can be sorted, for example.
    pub fn whole(&mut self, mut parts: Vec<Part>) -> Result<Block> {
        if parts.len() == 1
            && let Some(p) = parts.pop()
        {
            return Ok(p.block);
        }
        let outer = parts.iter().flat_map(|p| p.block.outer.iter());
        let outer = outer.map(|o| crate::query::Outer {
            e: o.e.clone(),
            param: o.param,
        });
        let outer = outer.collect();
        let deep = parts.iter().any(|p| p.block.deep);
        let names: Vec<Arc<str>> = parts[0].block.out.iter().map(|o| o.name.clone()).collect();
        // The names need not be different here.
        let numbered: Vec<String> = (0..names.len()).map(|i| i.to_string()).collect();
        let numbered: Vec<_> = numbered.iter().map(|n| n.as_str().into()).collect();
        let mut source = derived("", parts, &numbered)?;
        for (c, n) in source.columns.iter_mut().zip(&names) {
            c.name = n.clone();
        }
        let mut s = Scope::default();
        s.block.outer = outer;
        s.block.deep = deep;
        let columns = source.columns.len() as u32;
        s.block.sources.push(source);
        for c in 0..columns {
            let e = s.take(0, c);
            s.block.out.push(Output {
                name: names[c as usize].clone(),
                e,
                loose: vec![],
                aggregates: false,
                windowed: false,
                text: String::new(),
            });
        }
        Ok(s.block)
    }

    fn with(&mut self, w: &WithClause) -> Result<usize> {
        let before = self.with.len();
        if w.is_recursive && w.ct_es.iter().any(|c| c.is_recursive) {
            return Err(unsupported("WITH RECURSIVE"));
        }
        for c in &w.ct_es {
            self.with.push(With {
                name: c.name.l().as_str().into(),
                query: Arc::new(c.clone()),
                sees: self.with.len(),
            });
        }
        Ok(before)
    }

    fn union(&mut self, x: &SetOprStmt) -> Result<Vec<Part>> {
        let before = match &x.with {
            Some(w) => self.with(w)?,
            None => self.with.len(),
        };
        let parts = self.union_parts(x);
        self.with.truncate(before);
        let parts = parts?;
        if x.order_by.is_none() && x.limit.is_none() {
            return Ok(parts);
        }
        let block = self.whole(parts)?;
        self.scopes.push(Scope {
            block,
            clause: ORDER,
            global: true,
            ..Scope::default()
        });
        let done = self.order_and_limit(
            x.order_by.as_ref().map_or(&[], |o| &o.items),
            x.limit.as_deref(),
        );
        let s = self.scopes.pop().unwrap_or_default();
        done?;
        Ok(one(s.block))
    }

    fn union_parts(&mut self, x: &SetOprStmt) -> Result<Vec<Part>> {
        let list = &x.select_list;
        if list.with.is_some() || list.order_by.is_some() || list.limit.is_some() {
            return Err(unsupported("this form of UNION"));
        }
        let mut parts: Vec<Part> = vec![];
        for (i, s) in list.selects.iter().enumerate() {
            let (block, how) = match s {
                SetOprNode::Select(s) => (self.select(s)?, s.after_set_operator),
                SetOprNode::SetOpr(s) => {
                    let inner = self.union(s)?;
                    (self.whole(inner)?, None)
                }
                SetOprNode::SetOprSelectList(l) => {
                    let mut inner = (**l).clone();
                    inner.after_set_operator = None;
                    let inner = SetOprStmt {
                        is_in_braces: true,
                        select_list: parser::P::new(inner),
                        order_by: None,
                        limit: None,
                        with: None,
                        text: x.text.clone(),
                    };
                    let parts = self.union(&inner)?;
                    (self.whole(parts)?, l.after_set_operator)
                }
                _ => return Err(unsupported("this form of UNION")),
            };
            let distinct = match how {
                _ if i == 0 => false,
                Some(SetOprType::UnionAll) => false,
                Some(SetOprType::Union) | None => true,
                _ => return Err(unsupported("EXCEPT and INTERSECT")),
            };
            if let Some(first) = parts.first()
                && first.block.out.len() != block.out.len()
            {
                return Err(error(
                    1222,
                    "The used SELECT statements have a different number of columns",
                ));
            }
            parts.push(Part { block, distinct });
        }
        // All parts have to return the same types.
        for c in 0..parts[0].block.out.len() {
            let mut t = parts[0].block.out[c].e.t;
            for p in &parts[1..] {
                t = t.merge(p.block.out[c].e.t);
            }
            t.truth = false;
            for p in &mut parts {
                let mut e = std::mem::replace(&mut p.block.out[c].e, Expr::null());
                if e.t.is_year() {
                    e.t.width = None; // as text it has no zeros here
                }
                let mut e = self.build.given(e, t);
                if t.kind == Kind::Decimal {
                    e = crate::compare::scaled(&self.build, e, t.scale);
                }
                e.t = t;
                p.block.out[c].e = e;
            }
        }
        Ok(parts)
    }

    fn select(&mut self, x: &SelectStmt) -> Result<Block> {
        let before = match &x.with {
            Some(w) => self.with(w)?,
            None => self.with.len(),
        };
        let inner = Scope {
            clause: FIELDS,
            ..Scope::default()
        };
        self.scopes.push(inner);
        let done = if x.kind == SelectStmtKind::Values {
            self.values(x)
        } else {
            self.select_parts(x)
        };
        let s = self.scopes.pop().unwrap_or_default();
        self.with.truncate(before);
        done?;
        Ok(s.block)
    }

    /// VALUES ROW(...), ...
    fn values(&mut self, x: &SelectStmt) -> Result<()> {
        let mut rows: Vec<Part> = vec![];
        for (i, r) in x.lists.iter().enumerate() {
            let mut block = Block::default();
            for (c, e) in r.values.iter().enumerate() {
                let e = self.expr(e)?;
                block.out.push(Output {
                    e,
                    name: format!("column_{c}").into(),
                    loose: vec![],
                    aggregates: false,
                    windowed: false,
                    text: String::new(),
                });
            }
            if let Some(first) = rows.first()
                && first.block.out.len() != block.out.len()
            {
                return Err(error(
                    1136,
                    format!("Column count doesn't match value count at row {}", i + 1),
                ));
            }
            rows.push(Part {
                block,
                distinct: false,
            });
        }
        if rows.len() > 1 {
            return Err(unsupported("VALUES with several rows at this place"));
        }
        self.scope().block = self.whole(rows)?;
        self.order_and_limit(
            x.order_by.as_ref().map_or(&[], |o| &o.items),
            x.limit.as_deref(),
        )
    }

    fn select_parts(&mut self, x: &SelectStmt) -> Result<()> {
        if x.select_into_opt.is_some() {
            return Err(unsupported("SELECT ... INTO"));
        }
        crate::window::check(&x.window_specs)?;
        self.scope().named.specs = x.window_specs[..].into();
        let first = self.scopes.len() == 1;
        if let Some(l) = &x.lock_info {
            use SelectLockType as L;
            let (lock, guard) = match l.lock_type {
                L::None => (None, false),
                L::ForUpdate => (Some(RowLock::Wait), true),
                L::ForUpdateNoWait => (Some(RowLock::NoWait), true),
                L::ForUpdateSkipLocked => (Some(RowLock::Skip), true),
                L::ForShare => (Some(RowLock::Share), false),
                L::ForShareNoWait => (Some(RowLock::ShareNoWait), false),
                L::ForShareSkipLocked => (Some(RowLock::ShareSkip), false),
                L::ForUpdateWaitN => return Err(unsupported("this locking clause")),
            };
            let b = &mut self.scope().block;
            b.locking = lock.is_some();
            b.guard = guard;
            b.lock = lock.filter(|_| first).unwrap_or_default();
        }
        let options = x.select_stmt_opts.as_deref();
        if options.is_some_and(|o| o.calc_found_rows) {
            return Err(unsupported("SQL_CALC_FOUND_ROWS"));
        }
        self.scope().block.straight = options.is_some_and(|o| o.straight_join);
        self.scope().block.distinct = x.distinct;
        if let Some(Some(join)) = x.from.as_ref().map(|f| &f.table_refs) {
            self.from(join)?;
        }
        if let Some(w) = &x.where_ {
            self.clause(WHERE);
            let list = self.conjuncts(w)?;
            self.scope().block.conditions.extend(list);
        }
        self.scope().aggregates = true;
        self.clause(FIELDS);
        let order: &[ByItem] = x.order_by.as_ref().map_or(&[], |o| &o.items);
        let group: &[ByItem] = x.group_by.as_ref().map_or(&[], |g| &g.items);
        // The texts of fields matter only for clauses that can repeat them.
        let plain = |i: &ByItem| matches!(bare(&i.expr), Ast::ColumnName(_) | Ast::Position(_));
        let texts = !order.iter().chain(group).all(plain);
        for f in &x.fields.fields {
            self.field(f, texts)?;
        }
        self.scope().aliases = true;
        if x.group_by.as_ref().is_some_and(|g| g.rollup) {
            return Err(unsupported("WITH ROLLUP"));
        }
        let mut group_texts = vec![];
        if x.group_by.is_some() {
            self.clause(GROUP);
            self.scope().aggregates = false;
            for g in group {
                let e = self.by_item(&g.expr)?;
                group_texts.push(self.canonical(&g.expr));
                self.scope().block.group.push(e);
            }
            self.scope().aggregates = true;
        }
        self.scope().loose.clear();
        self.scope().alias_first = true;
        if let Some(h) = &x.having {
            self.clause(HAVING);
            let list = self.conjuncts(&h.expr)?;
            self.scope().block.having = list;
        }
        let having = std::mem::take(&mut self.scope().loose);
        let implied = self.scope().block.group.is_empty()
            && x.group_by.is_none()
            && self.scope().block.aggregates.is_empty();
        self.clause(ORDER);
        let mut by_order = vec![];
        for o in order {
            self.scope().loose.clear();
            let e = self.by_item(&o.expr)?;
            let text = self.canonical(&o.expr);
            let known = !text.is_empty() && group_texts.contains(&text);
            self.scope().block.order.push((e, o.desc));
            by_order.push(if known {
                vec![]
            } else {
                std::mem::take(&mut self.scope().loose)
            });
        }
        let b = &mut self.scope().block;
        b.grouped = x.group_by.is_some() || !b.aggregates.is_empty();
        let one_row = b.grouped && x.group_by.is_none();
        if self.build.modes.full_group_by {
            if one_row && implied {
                return Err(error(
                    3029,
                    "Expression #1 of ORDER BY contains aggregate function and applies to the result of a non-aggregated query",
                ));
            }
            let inner = self.scopes.len() > 1 && x.limit.is_none();
            self.check_groups(x.group_by.is_some(), having, by_order, inner)?;
        }
        if one_row {
            let b = &mut self.scope().block;
            b.order.clear();
            b.distinct = false;
        }
        self.limits(x.limit.as_deref())
    }

    /// ORDER BY and LIMIT of something that has no other clauses.
    fn order_and_limit(&mut self, order: &[ByItem], limit: Option<&Limit>) -> Result<()> {
        for o in order {
            let e = self.by_item(&o.expr)?;
            self.scope().block.order.push((e, o.desc));
        }
        self.limits(limit)
    }

    pub fn limits(&mut self, l: Option<&Limit>) -> Result<()> {
        let Some(l) = l else { return Ok(()) };
        self.clause("limit clause");
        let count = self.stored(&l.count)?;
        let offset = l.offset.as_ref().map(|o| self.stored(o)).transpose()?;
        for e in [Some(&count), offset.as_ref()].into_iter().flatten() {
            if let Node::Param(n) = e.node {
                self.limits.push(n);
                if e.t.kind == Kind::Null {
                    continue; // its type is not known yet
                }
            }
            let whole = e.t.is_integer()
                && e.value()
                    .is_none_or(|v| v.kind == Kind::Uint || v.as_int() >= 0);
            if !whole {
                return Err(error(1210, "Incorrect arguments to LIMIT"));
            }
        }
        let b = &mut self.scope().block;
        (b.limit, b.offset) = (Some(count), offset);
        Ok(())
    }

    fn field(&mut self, f: &SelectField, texts: bool) -> Result<()> {
        let Some(e) = &f.expr else {
            let Some(w) = &f.wild_card else {
                return Err(unsupported("this field"));
            };
            for (s, c) in self.star(w)? {
                let scope = self.scope();
                let e = scope.take(s, c);
                let source = &scope.block.sources[s as usize];
                let column = &source.columns[c as usize];
                let alias = if source.joined {
                    &column.alias
                } else {
                    &source.alias
                };
                let name = format!("{alias}.{}", column.name);
                let out = Output {
                    name: column.name.clone(),
                    e,
                    loose: vec![crate::query::Loose {
                        source: s,
                        column: c,
                        name: name.into(),
                        nested: false,
                    }],
                    aggregates: false,
                    windowed: false,
                    text: String::new(),
                };
                scope.block.out.push(out);
            }
            return Ok(());
        };
        self.scope().loose.clear();
        let b = &self.scope().block;
        let (before, windowed) = (b.aggregates.len(), b.windowed.len());
        let bound = self.expr(e)?;
        let text = if texts {
            self.canonical(e)
        } else {
            String::new()
        };
        let s = self.scope();
        // The columns of `information_schema` keep their own names, however one writes them.
        let own = match (bare(e), &s.loose[..]) {
            (Ast::ColumnName(_), [l]) if f.as_name.is_empty() && !l.nested => {
                let source = &s.block.sources[l.source as usize];
                let listed = &*source.schema == crate::listing::SCHEMA;
                listed.then(|| source.columns[l.column as usize].name.clone())
            }
            _ => None,
        };
        let out = Output {
            e: bound,
            name: own.unwrap_or_else(|| field_name(f).into()),
            loose: std::mem::take(&mut s.loose),
            aggregates: s.block.aggregates.len() > before,
            windowed: s.block.windowed.len() > windowed,
            text,
        };
        s.block.out.push(out);
        Ok(())
    }

    /// An item of GROUP BY or ORDER BY, where a number stands for a field.
    fn by_item(&mut self, e: &Ast) -> Result<Expr> {
        let item = bare(e);
        if let Ast::Position(p) = item {
            let mut n = p.n;
            if let Some(Ast::ParamMarker(m)) = &p.p {
                let e = self.expr(&Ast::ParamMarker(m.clone()))?;
                let Some(v) = e.known().filter(|v| v.kind == Kind::Int) else {
                    return Err(unsupported("parameters at this place"));
                };
                n = v.as_int();
            }
            let out = &self.scope().block.out;
            let o = usize::try_from(n - 1).ok().and_then(|i| out.get(i));
            let Some(o) = o else {
                let clause = self.scope().clause;
                return Err(crate::error::unknown_column(&n.to_string(), clause));
            };
            let (e, loose) = (o.e.clone(), o.loose.clone());
            self.scope().loose.extend(loose);
            return Ok(e);
        }
        if !matches!(item, Ast::ColumnName(_)) {
            let text = self.canonical(item);
            let out = &self.scope().block.out;
            if !text.is_empty()
                && let Some(o) = out.iter().find(|o| o.text == text)
            {
                let (e, loose) = (o.e.clone(), o.loose.clone());
                self.scope().loose.extend(loose);
                return Ok(e);
            }
        }
        self.expr(item)
    }

    /// The text of an expression with the places of columns for their names, so that it does not
    /// matter how they are written. It is empty for what cannot be compared.
    fn canonical(&self, e: &Ast) -> String {
        let expr = bare(e).clone();
        let mut whole = parser::ParenthesesExpr { expr, pos: 0 };
        let mut same = true;
        self.place_columns(NodeMut::ParenthesesExpr(&mut whole), &mut same);
        if same {
            restored(&whole.expr)
        } else {
            String::new()
        }
    }

    fn place_columns(&self, n: NodeMut, same: &mut bool) {
        match n {
            NodeMut::ParamMarkerExpr(_) | NodeMut::SelectStmt(_) | NodeMut::SetOprStmt(_) => {
                *same = false;
            }
            NodeMut::ColumnName(c) => {
                if let Some((s, at)) = self.place_of(c) {
                    c.schema = CiStr::default();
                    c.table = CiStr::new(Str::new_from(format!("source {s}")));
                    c.name = CiStr::new(Str::new_from(at.to_string()));
                }
            }
            n => n.children(&mut |n| deep(|| self.place_columns(n, same))),
        }
    }
}

fn one(block: Block) -> Vec<Part> {
    vec![Part {
        block,
        distinct: false,
    }]
}

/// What MySQL calls a field.
pub fn field_name(f: &SelectField) -> String {
    if !f.as_name.is_empty() {
        return f.as_name.o().as_str().trim_start_matches(' ').into();
    }
    let Some(e) = &f.expr else {
        return String::new();
    };
    if let Ast::ColumnName(c) = bare(e) {
        return c.name.name.o().as_str().into_owned();
    }
    let text = f.text.original();
    let text = String::from_utf8_lossy(trim(text)).into_owned();
    let mut text = &text[..];
    let mut e = e;
    // Literals keep their names in parentheses and after +.
    loop {
        match e {
            Ast::Parentheses(p)
                if text.starts_with('(')
                    && text.ends_with(')')
                    && matches!(p.expr, Ast::Value(_) | Ast::Parentheses(_)) =>
            {
                (e, text) = (&p.expr, text[1..text.len() - 1].trim());
            }
            Ast::UnaryOperation(u) if u.op == parser::Op::Plus && text.starts_with('+') => {
                (e, text) = (&u.v, text[1..].trim());
            }
            _ => break,
        }
    }
    if let Ast::Value(v) = e {
        match v.value() {
            parser::Value::Null => return "NULL".into(),
            parser::Value::Str(s) => {
                // 'a' 'b' is called a.
                let first = usize::try_from(v.projection_offset()).unwrap_or(usize::MAX);
                let s = s.as_bytes();
                return String::from_utf8_lossy(&s[..first.min(s.len())]).into_owned();
            }
            _ => {}
        }
    }
    text.into()
}
