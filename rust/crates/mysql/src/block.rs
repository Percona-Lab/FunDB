//! SELECT and UNION.

use crate::bind::{bare, restored};
use crate::error::{error, unsupported};
use crate::expr::{Expr, Node};
use crate::origins::number_of;
use crate::query::{Block, Combined, Loose, Output, Part, Source};
use crate::scope::{Binder, FIELDS, GROUP, HAVING, ORDER, Scope, WHERE, derived};
use crate::types::Type;
use crate::value::trim;
use fundb_engine::{Raised, Result};
use fundb_parser::{
    self as parser, ByItem, CiStr, Expr as Ast, Limit, NodeMut, ResultSet, SelectField,
    SelectLockType, SelectStmt, SelectStmtKind, SetOprNode, SetOprStmt, SetOprType, Stmt, Str,
    deep,
};
use crate::ddl::view::is_mergeable;
use fundb_store::accounts::privilege;
use fundb_store::{Arena, Kind, RowLock, Value};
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
        self.may_count = true;
        let parts = deep(|| match s {
            Stmt::Select(s) => self.select(s).map(one),
            Stmt::SetOpr(s) => self.union(s),
            _ => Ok(vec![]),
        })?;
        match parts.is_empty() {
            true => Ok(None),
            false => {
                let mut block = self.whole(parts)?;
                block.counted = self.counted;
                Ok(Some(block))
            }
        }
    }

    /// Warns about something that MySQL is going to remove.
    pub fn deprecated(&mut self, what: &str, instead: &str) {
        let text = format!(
            "{what} is deprecated and will be removed in a future release. Consider using {instead} instead."
        );
        self.warn(1287, text);
    }

    /// Notes that something should be written in another way.
    pub fn old_word(&mut self, what: &str, instead: &str) {
        self.warn(
            1287,
            format!("'{what}' is deprecated and will be removed in a future release. Please use {instead} instead"),
        );
    }

    pub fn warn(&mut self, code: u32, text: impl Into<Box<str>>) {
        let text = text.into();
        self.notes.push(Raised { code, text });
    }

    /// Makes one query of a UNION, so that it can be sorted, for example.
    pub fn whole(&mut self, mut parts: Vec<Part>) -> Result<Block> {
        if parts.len() == 1
            && let Some(p) = parts.pop()
        {
            return Ok(p.block);
        }
        self.around(parts)
    }

    /// A query for the rows of others.
    fn around(&mut self, parts: Vec<Part>) -> Result<Block> {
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
        let mut block = Block::of(source);
        (block.outer, block.deep) = (outer, deep);
        Ok(block)
    }

    fn union(&mut self, x: &SetOprStmt) -> Result<Vec<Part>> {
        if let Some(s) = one_select(x) {
            return self.select(&s).map(one);
        }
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
        let block = self.around(parts)?;
        self.sorted(
            block,
            x.order_by.as_ref().map_or(&[], |o| &o.items),
            x.limit.as_deref(),
        )
        .map(one)
    }

    /// Sorts and limits a query that has neither yet.
    pub fn sorted(
        &mut self,
        block: Block,
        order: &[ByItem],
        limit: Option<&Limit>,
    ) -> Result<Block> {
        self.scopes.push(Scope {
            block,
            clause: ORDER,
            global: true,
            ..Scope::default()
        });
        let done = self.order_and_limit(order, limit);
        let s = self.scopes.pop().unwrap_or_default();
        done.map(|()| s.block)
    }

    fn union_parts(&mut self, x: &SetOprStmt) -> Result<Vec<Part>> {
        let list = &x.select_list;
        if list.with.is_some() || list.order_by.is_some() || list.limit.is_some() {
            return Err(unsupported("this form of UNION"));
        }
        let mut parts: Vec<Part> = vec![];
        for (i, s) in list.selects.iter().enumerate() {
            if let SetOprNode::Select(s) = s
                && i + 1 < list.selects.len()
                && !s.is_in_braces
                && (s.order_by.is_some() || s.limit.is_some())
            {
                return Err(wrong_order(&self.build));
            }
            let p = self.union_part(s, parts.first())?;
            parts.push(p);
        }
        // INTERSECT comes before the others.
        let mut runs: Vec<Vec<Part>> = vec![];
        for p in parts {
            match runs.last_mut() {
                Some(run) if p.how == Combined::Intersect => run.push(p),
                _ => runs.push(vec![p]),
            }
        }
        if runs.len() > 1 {
            for run in runs.iter_mut().filter(|r| r.len() > 1) {
                let (distinct, how) = (run[0].distinct, run[0].how);
                (run[0].distinct, run[0].how) = (false, Combined::Union); // nothing is before it
                self.even_types(run);
                let block = self.whole(std::mem::take(run))?;
                run.push(Part {
                    block,
                    distinct,
                    how,
                });
            }
        }
        let mut parts = runs.into_iter().flatten().collect::<Vec<_>>();
        self.even_types(&mut parts);
        Ok(parts)
    }

    /// A part of a UNION. `first` is the first part, if there is one before this.
    pub fn union_part(&mut self, s: &SetOprNode, first: Option<&Part>) -> Result<Part> {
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
                    text: Default::default(),
                };
                let parts = self.union(&inner)?;
                (self.whole(parts)?, l.after_set_operator)
            }
            _ => return Err(unsupported("this form of UNION")),
        };
        let Some(first) = first else {
            return Ok(block.into());
        };
        let (how, distinct) = match how {
            Some(SetOprType::UnionAll) => (Combined::Union, false),
            Some(SetOprType::Union) | None => (Combined::Union, true),
            Some(SetOprType::Except) => (Combined::Except, true),
            Some(SetOprType::ExceptAll) => (Combined::Except, false),
            Some(SetOprType::Intersect) => (Combined::Intersect, true),
            Some(SetOprType::IntersectAll) => (Combined::Intersect, false),
        };
        if first.block.out.len() != block.out.len() {
            return Err(error(
                1222,
                "The used SELECT statements have a different number of columns",
            ));
        }
        Ok(Part {
            block,
            distinct,
            how,
        })
    }

    /// Has all parts of a UNION return the same types.
    pub fn even_types(&self, parts: &mut [Part]) {
        for c in 0..parts[0].block.out.len() {
            let mut t = parts[0].block.out[c].e.t;
            for p in &parts[1..] {
                t = t.merge(p.block.out[c].e.t);
            }
            t.truth = false;
            let fields = || parts.iter().map(|p| &p.block.out[c].e);
            t.varying = fields().any(|e| e.t.varying || e.column().is_none());
            let text = matches!(t.kind, Kind::String | Kind::Bytes);
            let room = |t: &Type| if t.short { 12 } else { t.chars() };
            let room = fields().map(|e| room(&e.t)).max().unwrap_or(0);
            for p in &mut *parts {
                let mut e = std::mem::replace(&mut p.block.out[c].e, Expr::null());
                if e.t.is_year() {
                    e.t.width = None; // as text it has no zeros here
                }
                if text && e.t.short && e.t.scale == 0 && room <= TEXT {
                    let text = Type {
                        collation: t.collation,
                        ..Type::of(Kind::String)
                    };
                    let most = Expr::info(room as i64);
                    e = self.build.strict(text, double_text, vec![e, most]);
                }
                let mut e = self.build.given(e, t);
                if t.kind == Kind::Decimal {
                    e = crate::compare::scaled(&self.build, e, t.scale);
                }
                e.t = t;
                p.block.out[c].e = e;
            }
        }
    }

    fn select(&mut self, x: &SelectStmt) -> Result<Block> {
        let of_view = self.inside.begins(self.scopes.len());
        let may_count = std::mem::take(&mut self.may_count);
        let before = match &x.with {
            Some(w) => self.with(w)?,
            None => self.with.len(),
        };
        let inner = Scope {
            clause: FIELDS,
            lax: of_view && x.order_by.is_none() && is_mergeable(x),
            ..Scope::default()
        };
        self.scopes.push(inner);
        // Whoever changes rows through a view needs not read its table.
        let more = if of_view { self.need } else { 0 };
        let need = std::mem::replace(&mut self.need, privilege::SELECT | more);
        let done = if x.kind == SelectStmtKind::Values {
            self.values(x)
        } else {
            self.select_parts(x, may_count)
        };
        self.need = need;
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
            if r.values.is_empty() {
                return Err(error(
                    3942,
                    "Each row of a VALUES clause must have at least one column, unless when used as source in an INSERT statement.",
                ));
            }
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
            rows.push(block.into());
        }
        if rows.len() > 1 {
            self.even_types(&mut rows);
        }
        self.scope().block = self.whole(rows)?;
        self.order_and_limit(
            x.order_by.as_ref().map_or(&[], |o| &o.items),
            x.limit.as_deref(),
        )
    }

    fn select_parts(&mut self, x: &SelectStmt, may_count: bool) -> Result<()> {
        self.intos += x.select_into_opt.is_some() as usize;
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
            if !may_count {
                return Err(error(
                    1234,
                    "Incorrect usage/placement of 'SQL_CALC_FOUND_ROWS'",
                ));
            }
            self.deprecated("SQL_CALC_FOUND_ROWS", "two separate queries");
            self.counted = true;
        }
        self.scope().block.straight = options.is_some_and(|o| o.straight_join);
        self.scope().block.distinct = x.distinct;
        if let Some(Some(join)) = x.from.as_ref().map(|f| &f.table_refs) {
            let before = self.joins_of((number_of(x), 0));
            self.from(join)?;
            self.joins_of(before);
            self.need = privilege::SELECT;
            let b = &self.scope().block;
            if b.locking && b.guard {
                let all = b.sources.iter().filter_map(|s| s.guard.as_ref());
                all.into_iter().try_for_each(|g| g.need_to_lock())?;
            }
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
        self.lost = None;
        for (i, f) in x.fields.fields.iter().enumerate() {
            let first = self.scope().block.out.len();
            if let Err(e) = self.field(f, texts) {
                return Err(self.ahead(&x.fields.fields[i..]).unwrap_or(e));
            }
            self.note_fields(f, first);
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
            // What a number stands for is checked as a field.
            let known = matches!(bare(&o.expr), Ast::Position(_))
                || !text.is_empty() && group_texts.contains(&text);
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
            self.check_groups(
                x.group_by.as_ref().map(|_| &group_texts[..]),
                having,
                by_order,
                inner,
            )?;
        }
        let order = std::mem::take(&mut self.scope().block.order);
        let order = order
            .into_iter()
            .map(|(e, desc)| (self.build.sorted(e), desc));
        self.scope().block.order = order.collect();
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
            let e = self.build.sorted(e);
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

    /// The error for a subquery that names a field of the list that comes later.
    fn ahead(&self, rest: &[SelectField]) -> Option<fundb_engine::Error> {
        let (name, depth) = self.lost.as_ref()?;
        let is = |f: &SelectField| f.as_name.l().as_str() == name.to_lowercase();
        let found = *depth >= self.scopes.len() && rest.iter().any(is);
        let text = format!("Reference '{name}' not supported (forward reference in item list)");
        found.then(|| error(1247, text))
    }

    fn field(&mut self, f: &SelectField, texts: bool) -> Result<()> {
        let Some(e) = &f.expr else {
            let Some(w) = &f.wild_card else {
                return Err(unsupported("this field"));
            };
            for (s, c) in self.star(w)? {
                let scope = &self.scopes[self.scopes.len() - 1];
                match &scope.block.sources[s as usize].columns[c as usize].secret {
                    Some(_) if scope.lax => self.inside.bar(scope.block.out.len()),
                    Some(s) => return Err(s.refused()),
                    None => {}
                }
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
                    loose: vec![Loose {
                        source: s,
                        column: c,
                        name: name.into(),
                        nested: false,
                        listed: false,
                        item: None,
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
            self.scope()
                .loose
                .extend(loose.into_iter().map(Loose::listed));
            return Ok(e);
        }
        if !matches!(item, Ast::ColumnName(_)) {
            let text = self.canonical(item);
            let out = &self.scope().block.out;
            if !text.is_empty()
                && let Some(o) = out.iter().find(|o| o.text == text)
            {
                let (e, loose) = (o.e.clone(), o.loose.clone());
                self.note_same(item)?;
                self.scope()
                    .loose
                    .extend(loose.into_iter().map(Loose::listed));
                return Ok(e);
            }
        }
        self.expr(item)
    }

    /// The text of an expression with the places of columns for their names, so that it does not
    /// matter how they are written. It is empty for what cannot be compared.
    pub fn canonical(&self, e: &Ast) -> String {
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

impl Block {
    /// A query for all columns of a source.
    pub fn of(source: Source) -> Block {
        let mut s = Scope::default();
        s.block.sources.push(source);
        for c in 0..s.block.sources[0].columns.len() as u32 {
            let e = s.take(0, c);
            s.block.out.push(Output {
                name: s.block.sources[0].columns[c as usize].name.clone(),
                e,
                loose: vec![],
                aggregates: false,
                windowed: false,
                text: String::new(),
            });
        }
        s.block
    }
}

/// ORDER BY and LIMIT behind a query in parentheses belong to it if it has no LIMIT.
fn one_select(x: &SetOprStmt) -> Option<SelectStmt> {
    let mut list = &x.select_list;
    let s = loop {
        match &list.selects[..] {
            _ if list.with.is_some() || list.order_by.is_some() || list.limit.is_some() => {
                return None;
            }
            [SetOprNode::Select(s)] => break s,
            [SetOprNode::SetOprSelectList(l)] => list = l,
            _ => return None,
        }
    };
    let plain = s.kind == SelectStmtKind::Select && s.limit.is_none() && s.with.is_none();
    plain.then(|| {
        let mut s = (**s).clone();
        s.order_by = x.order_by.clone().or(s.order_by);
        (s.limit, s.with) = (x.limit.clone(), x.with.clone());
        s
    })
}

/// Longer results of a UNION are TEXT in MySQL.
const TEXT: u32 = 512;

/// The text of a FLOAT in a UNION with texts: all digits that it has as a DOUBLE, if there is room.
fn double_text<'a>(
    _: &mut fundb_engine::Context,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    let (f, most) = (a[0].as_float(), a[1].as_int() as usize);
    let mut text = vec![];
    for digits in (0..17).rev() {
        let rounded = format!("{f:.digits$e}").parse().unwrap_or(f);
        text.clear();
        Value::float(rounded).write_text(&mut text);
        if text.len() <= most {
            break;
        }
    }
    Ok(Value::string(arena.copy(&text)?))
}

/// The error for ORDER BY or LIMIT before the next query of a UNION.
fn wrong_order(b: &crate::expr::Build) -> fundb_engine::Error {
    crate::error::syntax(b.modes.compat, Some(("union", 1)))
}

fn one(block: Block) -> Vec<Part> {
    vec![block.into()]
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
    let text = String::from_utf8_lossy(trim(crate::text::without_comment(text))).into_owned();
    let mut text = &text[..];
    let mut e = e;
    // Literals keep their names in parentheses and after +.
    let inside = |mut e: &Ast| {
        while let Ast::Parentheses(p) = e {
            e = &p.expr;
        }
        matches!(e, Ast::Value(_))
    };
    loop {
        match e {
            Ast::Parentheses(p)
                if text.starts_with('(') && text.ends_with(')') && inside(&p.expr) =>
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
