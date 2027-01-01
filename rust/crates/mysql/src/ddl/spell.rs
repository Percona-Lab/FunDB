//! Queries as MySQL writes them in the definitions of views: every column with its table, `*`
//! written out, a name for every field, and joins in parentheses.
//!
//! The database of a table is followed by a space, as in `` `d` .`t` ``. That tells it from the
//! names of tables, for those who show the text without it.

use super::print::Printer;
use crate::bind::{bare, restored};
use crate::describe::quote_name;
use crate::error::unsupported;
use crate::origins::{Named, Origins, Place, begin_of, number_of};
use fundb_engine::Result;
use fundb_parser::{
    AggregateFuncExpr, BoundType, ByItem, CompareSubqueryExpr, Expr as Ast, FrameBound, FrameType,
    IndexHintScope, IndexHintType, Join, JoinType, Limit, NodeRef, Op, ResultSet, SelectField,
    SelectStmt, SelectStmtKind, SetOprNode, SetOprStmt, SetOprType, SubqueryExpr, TableName,
    TableSource, TimeUnitExpr, Value, WindowFuncExpr, WindowSpec, WithClause, deep,
};
use std::sync::Arc;

/// What a query around the present place has, for the names in it.
#[derive(Default)]
pub struct Around {
    /// The names and the texts of the fields of each query, from the outermost.
    fields: Vec<Vec<(Arc<str>, String)>>,
    /// The queries of WITH that can be read.
    with: Vec<String>,
    /// Names of fields are replaced by what they stand for.
    expand: bool,
    /// The number of the next join of the present query.
    join: (usize, u32),
}

/// What is shown of the fields of a query.
#[derive(Clone, Copy, PartialEq)]
pub enum List {
    /// Each with its name.
    Named,
    Plain,
    /// 1 in their place.
    One,
}

/// `table`.`column`, with the database if there is one.
fn placed(p: &Place) -> String {
    let column = quote_name(&p.column);
    match (&*p.schema, &*p.table) {
        (_, "") => column,
        ("", t) => format!("{}.{column}", quote_name(t)),
        (s, t) => format!("{} .{}.{column}", quote_name(s), quote_name(t)),
    }
}

/// Whether there is an aggregate in an expression that belongs to its query.
fn aggregates(n: NodeRef) -> bool {
    match n {
        NodeRef::AggregateFuncExpr(_) => true,
        NodeRef::SubqueryExpr(_) => false,
        n => {
            let mut found = false;
            n.children(&mut |c| found = found || deep(|| aggregates(c)));
            found
        }
    }
}

/// Whether the rows of a query are brought together.
pub fn is_grouped(x: &SelectStmt) -> bool {
    let fields = x.fields.fields.iter().filter_map(|f| f.expr.as_ref());
    let order = x.order_by.iter().flat_map(|o| &o.items).map(|i| &i.expr);
    x.group_by.is_some()
        || x.having.is_some() && fields.clone().any(|e| aggregates(e.into()))
        || fields.chain(order).any(|e| aggregates(e.into()))
}

/// A query that is one SELECT without parentheses of its own.
fn in_parentheses(x: &SelectStmt) -> bool {
    x.order_by.is_some() || x.limit.is_some() || x.with.is_some()
}

impl<'n> Printer<'n> {
    fn origins(&self) -> Result<&'n Origins> {
        self.view
            .ok_or_else(|| unsupported("a query in this definition"))
    }

    /// The column at `pos` of the text, or the field that it stands for.
    pub fn column_of_view(&mut self, v: &Origins, pos: u32, name: &str) -> Result<()> {
        match v.names.get(&pos) {
            Some(Named::Column(p)) => self.put(&placed(p)),
            Some(Named::Field) => self.field_named(name)?,
            None => return Err(unsupported(format!("the name {name} at this place"))),
        }
        Ok(())
    }

    fn field_named(&mut self, name: &str) -> Result<()> {
        let mut all = self.around.fields.iter().rev().flatten();
        let Some((name, text)) = all.find(|f| f.0.eq_ignore_ascii_case(name)) else {
            return Err(unsupported(format!("the name {name} at this place")));
        };
        let quoted = quote_name(name);
        let own = text
            .strip_suffix(&*quoted)
            .is_some_and(|t| t.ends_with('.'));
        let shown = match self.around.expand || own && !text.starts_with('(') {
            true => text.clone(),
            false => quoted,
        };
        self.put(&shown);
        Ok(())
    }

    /// A whole query. `list` tells what is shown of its fields.
    pub fn query(&mut self, q: &ResultSet, list: List) -> Result<()> {
        deep(|| match q {
            ResultSet::Select(x) => self.select(x, list),
            ResultSet::SetOpr(x) => self.union(x, list),
            ResultSet::Subquery(x) => self.query(&x.query, list),
            _ => Err(unsupported("this kind of query")),
        })
    }

    fn with(&mut self, w: Option<&WithClause>) -> Result<usize> {
        let before = self.around.with.len();
        let Some(w) = w else { return Ok(before) };
        self.put(match w.is_recursive {
            true => "with recursive ",
            false => "with ",
        });
        for (i, c) in w.ct_es.iter().enumerate() {
            let name = c.name.l().as_str().into_owned();
            if w.is_recursive {
                self.around.with.push(name.clone());
            }
            self.put(if i > 0 { ", " } else { "" });
            self.put(&quote_name(&c.name.o().as_str()));
            self.names(c.col_name_list.iter().map(|n| n.o().as_str()))?;
            self.put(" as (");
            if let Some(q) = &c.query {
                self.query(&q.query, List::Named)?;
            }
            self.put(")");
            if !w.is_recursive {
                self.around.with.push(name);
            }
        }
        self.put(" ");
        Ok(before)
    }

    /// (`a`,`b`) behind the name of a query, if it has such a list.
    fn names<S: AsRef<str>>(&mut self, names: impl Iterator<Item = S>) -> Result<()> {
        let names: Vec<_> = names.map(|n| quote_name(n.as_ref())).collect();
        if !names.is_empty() {
            self.put(&format!(" ({})", names.join(",")));
        }
        Ok(())
    }

    fn union(&mut self, x: &SetOprStmt, list: List) -> Result<()> {
        let before = self.with(x.with.as_deref())?;
        let all = &x.select_list;
        if all.with.is_some() || all.order_by.is_some() || all.limit.is_some() {
            return Err(unsupported("this form of UNION"));
        }
        let text = self.parts(&all.selects, list)?;
        self.put(&text);
        let first = self.first_fields(&all.selects);
        self.around.fields.push(first);
        let done = self.order(x.order_by.as_ref().map_or(&[], |o| &o.items), false);
        self.around.fields.pop();
        done?;
        self.limit(x.limit.as_deref())?;
        self.around.with.truncate(before);
        Ok(())
    }

    /// The names of the fields of a UNION.
    fn first_fields(&self, parts: &[SetOprNode]) -> Vec<(Arc<str>, String)> {
        match parts.first() {
            Some(SetOprNode::Select(x)) => {
                let all = x
                    .fields
                    .fields
                    .iter()
                    .filter_map(|f| self.fields_of(f).ok());
                let names = all.flatten().map(|(n, _)| (n.clone(), quote_name(n)));
                names.collect()
            }
            Some(SetOprNode::SetOprSelectList(l)) => self.first_fields(&l.selects),
            _ => vec![],
        }
    }

    /// The parts of a UNION, in parentheses where they are not combined from left to right.
    fn parts(&mut self, parts: &[SetOprNode], list: List) -> Result<String> {
        use SetOprType as S;
        let mut all: Vec<(S, String)> = vec![];
        let mut runs: Vec<(S, String, bool)> = vec![];
        for (i, p) in parts.iter().enumerate() {
            let was = std::mem::take(&mut self.out);
            let after = match p {
                SetOprNode::Select(s) => &s.after_set_operator,
                SetOprNode::SetOprSelectList(l) => &l.after_set_operator,
                _ => &None,
            };
            let mut p = p;
            while let SetOprNode::SetOprSelectList(l) = p
                && let [one] = &l.selects[..]
            {
                p = one; // in parentheses that it does not need
            }
            let done = match p {
                SetOprNode::Select(s) => {
                    let inner = in_parentheses(s);
                    self.put(if inner { "(" } else { "" });
                    let done = self.select(s, list);
                    self.put(if inner { ")" } else { "" });
                    done
                }
                SetOprNode::SetOprSelectList(l) => {
                    let done = self.parts(&l.selects, list);
                    done.map(|t| self.put(&format!("({t})")))
                }
                _ => Err(unsupported("this form of UNION")),
            };
            let text = std::mem::replace(&mut self.out, was);
            done?;
            let how = after.filter(|_| i > 0).unwrap_or(S::Union);
            all.push((how, text));
        }
        // INTERSECT comes before the others.
        for (how, text) in all {
            match runs.last_mut() {
                Some(run) if matches!(how, S::Intersect | S::IntersectAll) => {
                    run.1 += &format!(" {} {text}", word(&how));
                    run.2 = true;
                }
                _ => runs.push((how, text, false)),
            }
        }
        let alone = runs.len() == 1;
        let mut out: Option<(Vec<String>, Option<S>)> = None;
        for (how, text, several) in runs {
            let text = if several && !alone {
                format!("({text})")
            } else {
                text
            };
            let Some((texts, kind)) = &mut out else {
                out = Some((vec![text], None));
                continue;
            };
            let same = match kind {
                None => true,
                Some(S::UnionAll) => matches!(how, S::UnionAll | S::Union),
                Some(k) => *k == how,
            };
            if !same {
                let sign = format!(" {} ", kind.as_ref().map_or("", word));
                *texts = vec![format!("({})", texts.join(&sign))];
            }
            texts.push(text);
            *kind = Some(how);
        }
        let (texts, kind) = out.unwrap_or_default();
        Ok(texts.join(&format!(" {} ", kind.as_ref().map_or("", word))))
    }

    fn fields_of(&self, f: &SelectField) -> Result<std::slice::Iter<'n, crate::origins::Field>> {
        let all = self.origins()?.fields.get(&begin_of(f));
        all.map(|f| f.iter())
            .ok_or_else(|| unsupported("a query that nothing reads in a view"))
    }

    fn select(&mut self, x: &SelectStmt, list: List) -> Result<()> {
        if x.kind == SelectStmtKind::Values {
            return self.rows(x);
        }
        let with = self.with(x.with.as_deref())?;
        let was = (self.around.expand, self.around.join);
        (self.around.expand, self.around.join) = (false, (number_of(x), 0));
        self.around.fields.push(vec![]);
        let done = self.clauses(x, list);
        self.around.fields.pop();
        (self.around.expand, self.around.join) = was;
        self.around.with.truncate(with);
        done
    }

    /// VALUES ROW(...), ...
    fn rows(&mut self, x: &SelectStmt) -> Result<()> {
        self.put("values ");
        for (i, r) in x.lists.iter().enumerate() {
            self.put(if i > 0 { ",row(" } else { "row(" });
            self.list(&r.values, ",")?;
            self.put(")");
        }
        self.order(x.order_by.as_ref().map_or(&[], |o| &o.items), false)?;
        self.limit(x.limit.as_deref())
    }

    fn clauses(&mut self, x: &SelectStmt, list: List) -> Result<()> {
        self.put("select ");
        let options = x.select_stmt_opts.as_deref();
        for (is, word) in [
            (x.distinct, "distinct "),
            (options.is_some_and(|o| o.straight_join), "straight_join "),
            (
                options.is_some_and(|o| o.sql_small_result),
                "sql_small_result ",
            ),
            (options.is_some_and(|o| o.sql_big_result), "sql_big_result "),
            (
                options.is_some_and(|o| o.sql_buffer_result),
                "sql_buffer_result ",
            ),
        ] {
            self.put(if is { word } else { "" });
        }
        let begin = self.out.len();
        let mut first = true;
        for f in &x.fields.fields {
            for (name, place) in self.fields_of(f)? {
                self.put(if first { "" } else { "," });
                first = false;
                let from = self.out.len();
                match (place, &f.expr) {
                    (Some(p), _) => self.put(&placed(p)),
                    (None, Some(e)) => self.expr(e)?,
                    _ => return Err(unsupported("this field in a view")),
                }
                let text = self.out[from..].to_string();
                if let Some(fields) = self.around.fields.last_mut() {
                    fields.push((name.clone(), text));
                }
                if list == List::Named {
                    self.put(&format!(" AS {}", quote_name(name)));
                }
            }
        }
        if list == List::One {
            self.out.truncate(begin);
            self.put("1");
        }
        match x.from.as_ref().and_then(|f| f.table_refs.as_ref()) {
            Some(j) => {
                self.put(" from ");
                self.join(j)?;
            }
            None if x.where_.is_some() => self.put(" from DUAL "),
            None => {}
        }
        if let Some(w) = &x.where_ {
            self.put(" where ");
            self.wanted = true;
            self.truth(w, false)?;
        }
        if let Some(g) = &x.group_by {
            self.put(" group by ");
            self.items(&g.items)?;
            self.put(if g.rollup { " with rollup" } else { "" });
        }
        if let Some(h) = &x.having {
            self.put(" having ");
            self.wanted = true;
            self.truth(&h.expr, false)?;
        }
        self.windows(x)?;
        let grouped = is_grouped(x) || x.distinct;
        self.order(x.order_by.as_ref().map_or(&[], |o| &o.items), !grouped)?;
        self.limit(x.limit.as_deref())
    }

    /// The windows that functions name, or other windows that they name.
    fn windows(&mut self, x: &SelectStmt) -> Result<()> {
        fn named(n: NodeRef, out: &mut Vec<String>) {
            if let NodeRef::WindowSpec(w) = n {
                out.extend([&w.name, &w.ref_].map(|n| n.l().as_str().into_owned()));
            }
            if !matches!(n, NodeRef::SubqueryExpr(_)) {
                n.children(&mut |c| deep(|| named(c, out)));
            }
        }
        let mut used = vec![];
        let order = x.order_by.iter().flat_map(|o| &o.items).map(|i| &i.expr);
        for e in x
            .fields
            .fields
            .iter()
            .filter_map(|f| f.expr.as_ref())
            .chain(order)
        {
            named(e.into(), &mut used);
        }
        let mut shown = vec![];
        let is = |w: &WindowSpec, used: &[String]| used.iter().any(|u| *u == *w.name.l().as_str());
        for _ in 0..=x.window_specs.len() {
            shown = x.window_specs.iter().filter(|w| is(w, &used)).collect();
            used.extend(shown.iter().map(|w| w.ref_.l().as_str().into_owned()));
        }
        for (i, w) in shown.into_iter().enumerate() {
            self.put(if i > 0 { ", " } else { " window " });
            self.put(&format!("{} AS ", quote_name(&w.name.o().as_str())));
            self.window(w)?;
        }
        Ok(())
    }

    /// The specification of a window in parentheses.
    fn window(&mut self, w: &WindowSpec) -> Result<()> {
        self.put("(");
        let mut between = "";
        if !w.ref_.is_empty() {
            self.put(&quote_name(&w.ref_.o().as_str()));
            between = " ";
        }
        for (word, items) in [
            ("PARTITION BY ", w.partition_by.as_ref().map(|p| &p.items)),
            ("ORDER BY ", w.order_by.as_ref().map(|o| &o.items)),
        ] {
            let Some(items) = items else { continue };
            self.put(between);
            self.put(word);
            self.items(items)?;
            between = " ";
        }
        if let Some(f) = &w.frame {
            self.put(between);
            self.put(match f.type_ {
                FrameType::Rows => "ROWS BETWEEN ",
                FrameType::Ranges => "RANGE BETWEEN ",
                FrameType::Groups => return Err(unsupported("GROUPS in a window")),
            });
            self.bound(&f.extent.start)?;
            self.put(" AND ");
            self.bound(&f.extent.end)?;
        } else {
            self.put(between);
        }
        self.put(") ");
        Ok(())
    }

    fn bound(&mut self, b: &FrameBound) -> Result<()> {
        let side = match b.type_ {
            BoundType::CurrentRow => {
                self.put("CURRENT ROW");
                return Ok(());
            }
            BoundType::Preceding => " PRECEDING",
            BoundType::Following => " FOLLOWING",
        };
        match &b.expr {
            _ if b.un_bounded => self.put("UNBOUNDED"),
            Some(e) if b.unit != Default::default() => {
                self.put("INTERVAL ");
                self.expr(e)?;
                let unit = TimeUnitExpr {
                    unit: b.unit,
                    ..TimeUnitExpr::default()
                };
                let unit = restored(&Ast::TimeUnit(fundb_parser::P::new(unit)));
                self.put(&format!(" {} ", unit.to_lowercase()));
            }
            Some(e) => self.expr(e)?,
            None => return Err(unsupported("this window")),
        }
        self.put(side);
        Ok(())
    }

    pub fn window_function(&mut self, x: &WindowFuncExpr) -> Result<()> {
        let name = x.name.as_str().to_lowercase();
        self.aggregate_call(&name, x.distinct, &x.args)?;
        self.put(") OVER ");
        if x.spec.only_alias {
            self.put(&quote_name(&x.spec.name.o().as_str()));
            return Ok(());
        }
        self.window(&x.spec)
    }

    /// name(arguments without the closing parenthesis
    fn aggregate_call(&mut self, name: &str, distinct: bool, args: &[Ast]) -> Result<()> {
        let name = match name {
            "stddev" | "stddev_pop" => "std",
            "var_pop" => "variance",
            n => n,
        };
        self.put(&format!("{name}("));
        self.put(if distinct { "distinct " } else { "" });
        match args {
            [one] if name == "count" && is_star(one) => self.put("0"),
            args => self.list(args, ",")?,
        }
        Ok(())
    }

    pub fn aggregate(&mut self, x: &AggregateFuncExpr) -> Result<()> {
        let name = x.f.as_str().to_lowercase();
        if name != "group_concat" {
            self.aggregate_call(&name, x.distinct, &x.args)?;
            self.put(")");
            return Ok(());
        }
        // The last argument is the separator.
        let (last, args) = x
            .args
            .split_last()
            .map_or((None, &[][..]), |(l, a)| (Some(l), a));
        self.aggregate_call(&name, x.distinct, args)?;
        for (i, o) in x.order.iter().flat_map(|o| &o.items).enumerate() {
            self.put(if i > 0 { "," } else { " order by " });
            self.expr(&o.expr)?;
            self.put(if o.desc { " DESC" } else { " ASC" });
        }
        self.put(" separator ");
        if let Some(s) = last {
            self.expr(s)?;
        }
        self.put(")");
        Ok(())
    }

    /// The items of GROUP BY and the like. A number stands for a field.
    fn items(&mut self, items: &[ByItem]) -> Result<()> {
        for (i, o) in items.iter().enumerate() {
            self.put(if i > 0 { "," } else { "" });
            match bare(&o.expr) {
                Ast::Position(p) => {
                    let fields = self.around.fields.last();
                    let at = usize::try_from(p.n - 1).ok();
                    let text = at.and_then(|n| fields?.get(n)).map(|f| f.1.clone());
                    self.put(&text.ok_or_else(|| unsupported("this number in a view"))?);
                }
                e => self.expr(e)?,
            }
            self.put(if o.desc { " desc" } else { "" });
        }
        Ok(())
    }

    fn order(&mut self, items: &[ByItem], expand: bool) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        self.put(" order by ");
        self.around.expand = expand;
        let done = self.items(items);
        self.around.expand = false;
        done
    }

    fn limit(&mut self, l: Option<&Limit>) -> Result<()> {
        let Some(l) = l else { return Ok(()) };
        self.put(" limit ");
        if let Some(o) = &l.offset {
            self.expr(o)?;
            self.put(",");
        }
        self.expr(&l.count)
    }

    fn join(&mut self, j: &Join) -> Result<()> {
        let Some(left) = &j.left else {
            return Err(unsupported("this join"));
        };
        let Some(right) = &j.right else {
            return self.source(left);
        };
        let from = self.out.len();
        self.source(left)?;
        let l = self.out.split_off(from);
        self.source(right)?;
        let r = self.out.split_off(from);
        let turned = j.tp == JoinType::RightJoin;
        let (l, r) = if turned { (r, l) } else { (l, r) };
        let word = match j.tp {
            JoinType::LeftJoin | JoinType::RightJoin => "left join",
            JoinType::FullJoin => return Err(unsupported("FULL OUTER JOIN")),
            _ if j.straight_join => "straight_join",
            _ => "join",
        };
        self.put(&format!("({l} {word} {r}"));
        if j.natural_join || !j.using.is_empty() {
            let pairs = self.origins()?.joins.get(&self.around.join);
            let pairs = pairs.ok_or_else(|| unsupported("this join in a view"))?;
            self.around.join.1 += 1;
            let same = |[a, b]: &[Place; 2]| {
                let (a, b) = if turned { (b, a) } else { (a, b) };
                format!("({} = {})", placed(a), placed(b))
            };
            let all: Vec<String> = pairs.iter().map(same).collect();
            match &all[..] {
                [] => {}
                [one] => self.put(&format!(" on({one})")),
                all => self.put(&format!(" on(({}))", all.join(" and "))),
            }
        }
        if let Some(on) = &j.on {
            self.put(" on(");
            self.wanted = true;
            self.truth(&on.expr, false)?;
            self.put(")");
        }
        self.put(")");
        Ok(())
    }

    fn source(&mut self, r: &ResultSet) -> Result<()> {
        match r {
            ResultSet::Join(j) => deep(|| self.join(j)),
            ResultSet::TableSource(s) => match &s.source {
                ResultSet::Join(j) => deep(|| self.join(j)),
                ResultSet::TableName(t) => self.table(t, s),
                q => {
                    self.put(if s.lateral { "lateral (" } else { "(" });
                    self.query(q, List::Named)?;
                    self.put(&format!(") {}", quote_name(&s.as_name.o().as_str())));
                    self.names(s.column_names.iter().map(|n| n.o().as_str()))
                }
            },
            _ => Err(unsupported("this kind of table")),
        }
    }

    fn table(&mut self, t: &TableName, s: &TableSource) -> Result<()> {
        let name = quote_name(&t.name.o().as_str());
        let own = self.around.with.iter().any(|w| *w == *t.name.l().as_str());
        let given = t.schema.o().as_str();
        let schema = if given.is_empty() {
            self.schema
        } else {
            &given
        };
        match own && given.is_empty() {
            true => self.put(&name),
            false => self.put(&format!("{} .{name}", quote_name(schema))),
        }
        if !t.partition_names.is_empty() {
            let names = t
                .partition_names
                .iter()
                .map(|n| quote_name(&n.o().as_str()));
            let names: Vec<_> = names.collect();
            self.put(&format!(" PARTITION ({})", names.join(",")));
        }
        if !s.as_name.is_empty() && s.as_name.o().as_str() != t.name.o().as_str() {
            self.put(&format!(" {}", quote_name(&s.as_name.o().as_str())));
        }
        for h in &t.index_hints {
            self.put(match h.hint_type {
                IndexHintType::Use => " USE INDEX",
                IndexHintType::Ignore => " IGNORE INDEX",
                IndexHintType::Force => " FORCE INDEX",
                _ => return Err(unsupported("this hint in a view")),
            });
            self.put(match h.hint_scope {
                IndexHintScope::Join => " FOR JOIN",
                IndexHintScope::OrderBy => " FOR ORDER BY",
                IndexHintScope::GroupBy => " FOR GROUP BY",
                _ => "",
            });
            let name = |n: &str| match n.eq_ignore_ascii_case("PRIMARY") {
                true => "PRIMARY".to_string(),
                false => quote_name(n),
            };
            let names: Vec<_> = h
                .index_names
                .iter()
                .map(|n| name(&n.o().as_str()))
                .collect();
            self.put(&format!(" ({})", names.join(",")));
        }
        Ok(())
    }

    pub fn subquery(&mut self, x: &SubqueryExpr) -> Result<()> {
        self.put("(");
        self.query(&x.query, List::Plain)?;
        self.put(")");
        Ok(())
    }

    /// EXISTS (...), whose fields do not matter.
    pub fn exists(&mut self, e: &Ast) -> Result<()> {
        let Ast::Subquery(q) = bare(e) else {
            return Err(unsupported("this EXISTS"));
        };
        let list = match &q.query {
            ResultSet::Select(x) if !(x.distinct || is_grouped(x) || x.having.is_some()) => {
                List::One
            }
            _ => List::Plain,
        };
        self.put("exists(");
        self.query(&q.query, list)?;
        self.put(")");
        Ok(())
    }

    /// A comparison with ALL or ANY. `not` tells its negation.
    pub fn compared(&mut self, x: &CompareSubqueryExpr, not: bool, wanted: bool) -> Result<()> {
        let (op, all) = match (not, super::print::negated(x.op)) {
            (true, Some(op)) => (op, !x.all),
            (true, None) => return Err(unsupported("this comparison in a view")),
            _ => (x.op, x.all),
        };
        if matches!((op, all), (Op::EQ, false) | (Op::NE, true)) {
            return self.is_in(&x.l, &x.r, all, wanted);
        }
        self.expr(&x.l)?;
        let word = if all { "all" } else { "any" };
        self.put(&format!(" {} {word} ", super::print::sign(op)));
        self.expr(&x.r)
    }
}

fn word(s: &SetOprType) -> &'static str {
    match s {
        SetOprType::Union => "union",
        SetOprType::UnionAll => "union all",
        SetOprType::Except => "except",
        SetOprType::ExceptAll => "except all",
        SetOprType::Intersect => "intersect",
        SetOprType::IntersectAll => "intersect all",
    }
}

/// Whether the argument of COUNT is that of COUNT(*), or 1, which the parser does not tell apart.
fn is_star(e: &Ast) -> bool {
    matches!(bare(e), Ast::Value(v) if matches!(v.value(), Value::Int(1)))
}
