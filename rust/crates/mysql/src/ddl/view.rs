//! Views: CREATE, ALTER and DROP VIEW, and what is shown of them.

use super::print::Printer;
use super::rewrite::{is_altered, is_checked, is_maybe, names_definer};
use super::spell::{List, is_grouped};
use super::*;
use crate::bind::bare;
use crate::describe::quote_name;
use crate::origins::{Origins, begin_of, is_unnamed};
use crate::scope::Variables;
use crate::session::Session;
use crate::statement::binder;
use crate::views::parsed;
use fundb_parser::{
    CreateViewStmt, DropTableStmt, Join, ResultSet, SelectField, SelectStmt, SelectStmtKind,
    SetOprNode, Stmt, ViewAlgorithm, ViewCheckOption, ViewSecurity, deep,
};
use fundb_store::Catalog;
use crate::accounts::{SYSTEM_USER, is_system, rights};
use fundb_store::accounts::{Accounts, privilege};
use fundb_store::catalog::{AccountName, View};
use fundb_store::table::Table;
use std::sync::Arc;

/// Names that MySQL gives to fields that have none which can be used.
const UNNAMED: &str = "Name_exp_";

fn query_of(s: &Stmt) -> Result<ResultSet> {
    match s {
        Stmt::Select(x) => Ok(ResultSet::Select(x.clone())),
        Stmt::SetOpr(x) => Ok(ResultSet::SetOpr(x.clone())),
        _ => Err(unsupported("this query in a view")),
    }
}

/// The SELECT whose fields name the columns of a query.
fn first_of(q: &ResultSet) -> Option<&SelectStmt> {
    fn of(parts: &[SetOprNode]) -> Option<&SelectStmt> {
        match parts.first()? {
            SetOprNode::Select(s) => Some(s),
            SetOprNode::SetOprSelectList(l) => of(&l.selects),
            _ => None,
        }
    }
    match q {
        ResultSet::Select(s) => Some(s),
        ResultSet::SetOpr(s) => of(&s.select_list.selects),
        _ => None,
    }
}

fn has_variables(n: NodeRef) -> bool {
    let mut found = matches!(n, NodeRef::VariableExpr(_) | NodeRef::ParamMarkerExpr(_));
    n.children(&mut |c| found = found || deep(|| has_variables(c)));
    found
}

/// Gives the fields of a view different names.
fn name_apart(q: &ResultSet, o: &mut Origins) -> Result<()> {
    let Some(x) = first_of(q).filter(|x| x.kind == SelectStmtKind::Select) else {
        return Ok(());
    };
    let fields = &x.fields.fields;
    let mut names: Vec<(Arc<str>, bool)> = vec![];
    for f in fields {
        let all = o.fields.get(&begin_of(f)).into_iter().flatten();
        names.extend(all.map(|(n, _)| (n.clone(), is_unnamed(f))));
    }
    for (i, (n, unnamed)) in names.iter_mut().enumerate() {
        let bad = n.trim_end().len() < n.len() || n.is_empty();
        if *unnamed && (bad || is_too_long(n)) {
            *n = format!("{UNNAMED}{}", i + 1).into();
        }
    }
    for i in 0..names.len() {
        let same = |n: &str| names[..i].iter().position(|p| p.0.eq_ignore_ascii_case(n));
        let Some(before) = same(&names[i].0) else {
            continue;
        };
        let at = match (names[i].1, names[before].1) {
            (true, _) => i,
            (_, true) => before,
            _ => {
                let text = format!("Duplicate column name '{}'", names[i].0);
                return Err(error(1060, text));
            }
        };
        let base = names[at].0.clone();
        let other = (0..).map(|n| match n {
            0 => format!("{UNNAMED}{base}"),
            n => format!("{UNNAMED}{n}_{base}"),
        });
        let taken = |n: &str| names.iter().any(|p| p.0.eq_ignore_ascii_case(n));
        let free = other.into_iter().find(|n| !taken(n));
        names[at].0 = free.unwrap_or_default().into();
    }
    let mut names = names.into_iter();
    for f in fields {
        let all = o.fields.get_mut(&begin_of(f)).into_iter().flatten();
        for (field, (name, _)) in all.zip(&mut names) {
            field.0 = name;
        }
    }
    Ok(())
}

/// Whether a view with this query shows rows of a table that can be changed.
pub fn is_updatable(q: &ResultSet, schema: &str, c: &Catalog) -> bool {
    let ResultSet::Select(x) = q else {
        return false;
    };
    let column = |f: &SelectField| {
        // `*` stands for columns too.
        f.expr
            .as_ref()
            .is_none_or(|e| matches!(bare(e), Ast::ColumnName(_)))
    };
    let from = x.from.as_ref().and_then(|f| f.table_refs.as_ref());
    is_mergeable(x)
        && x.fields.fields.iter().any(column)
        && from.is_some_and(|j| of_tables(j, schema, c))
}

/// Whether the rows of a query are those of its tables.
pub fn is_mergeable(x: &SelectStmt) -> bool {
    x.kind != SelectStmtKind::Values
        && x.from.is_some()
        && !x.distinct
        && x.having.is_none()
        && x.limit.is_none()
        && !is_grouped(x)
        && !has_windows(x)
}

fn has_windows(x: &SelectStmt) -> bool {
    fn any(n: NodeRef) -> bool {
        let mut found = matches!(n, NodeRef::WindowFuncExpr(_));
        if !matches!(n, NodeRef::SubqueryExpr(_)) {
            n.children(&mut |c| found = found || deep(|| any(c)));
        }
        found
    }
    let mut fields = x.fields.fields.iter().filter_map(|f| f.expr.as_ref());
    fields.any(|e| any(e.into()))
}

fn of_tables(j: &Join, schema: &str, c: &Catalog) -> bool {
    let of = |r: &ResultSet| match r {
        ResultSet::Join(j) => deep(|| of_tables(j, schema, c)),
        ResultSet::TableSource(s) => match &s.source {
            ResultSet::Join(j) => deep(|| of_tables(j, schema, c)),
            ResultSet::TableName(t) => {
                let given = t.schema.o().as_str();
                let schema = if given.is_empty() { schema } else { &given };
                let found = c.table(schema, &t.name.o().as_str());
                found.is_some_and(|t| match &t.def.view {
                    Some(v) => deep(|| can_change(t, v, c)),
                    None => true,
                })
            }
            ResultSet::Select(x) => {
                let from = x.from.as_ref().and_then(|f| f.table_refs.as_ref());
                is_mergeable(x) && from.is_some_and(|j| of_tables(j, schema, c))
            }
            _ => false,
        },
        _ => false,
    };
    [&j.left, &j.right].into_iter().flatten().all(of)
}

/// The same for a view that is stored.
pub fn can_change(t: &Table, v: &View, c: &Catalog) -> bool {
    parsed(t, v).is_some_and(|q| is_updatable(&q, &v.schema, c))
}

/// Whether a query reads a view, perhaps through others.
fn reads(n: NodeRef, schema: &str, view: &Table, c: &Catalog) -> bool {
    if let NodeRef::TableName(t) = n {
        let given = t.schema.o().as_str();
        let schema = if given.is_empty() { schema } else { &given };
        let Some(t) = c.table(schema, &t.name.o().as_str()) else {
            return false;
        };
        let inner = || {
            let v = t.def.view.as_ref()?;
            let q = parsed(t, v)?;
            Some(deep(|| reads((&*q).into(), &v.schema, view, c)))
        };
        return t.def.id == view.def.id || inner().unwrap_or(false);
    }
    let mut found = false;
    n.children(&mut |n| found = found || deep(|| reads(n, schema, view, c)));
    found
}

/// The query of a view for people. `hidden` is the database that is not shown.
pub fn shown(query: &str, hidden: Option<&str>) -> String {
    let hidden = hidden.map(quote_name);
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(at) = rest.find(['\'', '`']) {
        let (before, quoted) = rest.split_at(at);
        out.push_str(before);
        let q = quoted.as_bytes()[0];
        let mut end = 1;
        while let Some(&c) = quoted.as_bytes().get(end) {
            end += 1;
            match c {
                b'\\' if q == b'\'' => end += 1,
                c if c == q && quoted.as_bytes().get(end) == Some(&q) => end += 1,
                c if c == q => break,
                _ => {}
            }
        }
        let (name, after) = quoted.split_at(end.min(quoted.len()));
        rest = after;
        match after.strip_prefix(" .") {
            Some(after) if q == b'`' => {
                rest = after;
                if hidden.as_deref() != Some(name) {
                    out.push_str(name);
                    out.push('.');
                }
            }
            _ => out.push_str(name),
        }
    }
    out + rest
}

/// user@host in quotes.
fn account(definer: &str) -> String {
    let (user, host) = definer.rsplit_once('@').unwrap_or((definer, "%"));
    format!("{}@{}", quote_name(user), quote_name(host))
}

/// The statement that creates a view, for somebody who uses the database `current`.
pub fn create_view(schema: &str, name: &str, v: &View, current: Option<&str>) -> String {
    let own = current == Some(schema);
    let mut text = format!(
        "CREATE ALGORITHM={} DEFINER={} SQL SECURITY {} VIEW ",
        v.algorithm,
        account(&v.definer),
        v.security
    );
    if !own {
        text += &format!("{}.", quote_name(schema));
    }
    text += &quote_name(name);
    if v.listed {
        let names: Vec<_> = v.columns.iter().map(|c| quote_name(c)).collect();
        text += &format!(" ({})", names.join(","));
    }
    text += " AS ";
    text += &shown(&v.query, own.then_some(schema));
    if !v.check.is_empty() {
        text += &format!(" WITH {} CHECK OPTION", v.check);
    }
    text
}

fn not_a_view(schema: &str, name: &str) -> Error {
    error(1347, format!("'{schema}.{name}' is not VIEW"))
}

impl Session {
    pub(super) async fn create_view(&mut self, x: &CreateViewStmt) -> Result<()> {
        let (schema, name) = (
            self.schema_of(&x.view_name)?,
            x.view_name.name.o().as_str().into_owned(),
        );
        check_name(&schema, Some(&name))?;
        let query = query_of(&x.select)?;
        if first_of(&query).is_some_and(|q| q.select_into_opt.is_some()) {
            return Err(error(1350, "View's SELECT contains a 'INTO' clause"));
        }
        if has_variables((&query).into()) {
            let text = "View's SELECT contains a variable or parameter";
            return Err(error(1351, text));
        }
        let db = self.server.db.clone();
        let c = db.catalog().await?;
        if !c.schemas.contains_key(&*schema) {
            return Err(unknown_schema(&schema));
        }
        let altered = is_altered(x.text.original());
        let old = c.table(&schema, &name);
        if let Some(t) = old.filter(|t| t.def.view.is_some() && x.or_replace)
            && reads((&query).into(), self.schema.as_deref().unwrap_or(""), t, &c)
        {
            return Err(crate::error::no_such_table(&schema, &name)); // as if it were gone
        }
        let old = old.map(|t| &t.def);
        match old {
            Some(t) if t.view.is_none() && x.or_replace => return Err(not_a_view(&schema, &name)),
            Some(_) if is_maybe(x.text.original()) => {
                let text = format!("Table '{name}' already exists");
                self.vars.note(1050 | NOTE, text);
                return Ok(());
            }
            Some(_) if !x.or_replace => return Err(explain(Failure::TableExists, &schema, &name)),
            None if altered => return Err(no_such_table(&schema, &name)),
            _ => {}
        }
        // ALTER VIEW keeps what it does not name.
        let old = old.and_then(|t| t.view.as_ref()).filter(|_| altered);
        let definer = match (&x.definer, old) {
            (d, _) if !d.current_user => AccountName {
                user: d.username.as_str().into(),
                host: d.hostname.as_str().into(),
            },
            (_, Some(old)) if !names_definer(x.text.original()) => AccountName::parse(&old.definer),
            _ => self.vars.access.rights().name.clone(),
        };
        self.may_act_as(&definer, &c.accounts)?;
        let (def, lost) = self.view_of(x, &query, &c, old, definer)?;
        if !def.view.as_ref().is_none_or(|v| v.check.is_empty())
            && !is_updatable(&query, self.schema.as_deref().unwrap_or(""), &c)
        {
            let text = format!("CHECK OPTION on non-updatable view '{schema}.{name}'");
            return Err(error(1368, text));
        }
        let done = db.create_table((&schema, &name), &def, 0, x.or_replace);
        match done.await {
            Err(Failure::NotATable) => return Err(not_a_view(&schema, &name)),
            done => done.map_err(|e| explain(e, &schema, &name))?,
        }
        if lost {
            let text = "View merge algorithm can't be used here for now (assumed undefined \
                algorithm)";
            self.vars.note(1354, text);
        }
        Ok(())
    }

    /// Fails for whoever must not make something that runs with the rights of `definer`.
    fn may_act_as(&mut self, definer: &AccountName, all: &Accounts) -> Result<()> {
        let rights = self.vars.access.rights().clone();
        if *definer == rights.name {
            return Ok(());
        }
        let need = |names, dynamic| rights.need_global(names, privilege::SUPER, Some(dynamic));
        need("SUPER or SET_ANY_DEFINER", "SET_ANY_DEFINER")?;
        let (name, known) = rights::definer(all, &definer.to_string());
        if !known {
            let names = "SUPER or ALLOW_NONEXISTENT_DEFINER";
            need(names, "ALLOW_NONEXISTENT_DEFINER")?;
            let code = if self.vars.modes.is_maria() { 1446 } else { 1449 };
            self.vars.note(code | NOTE, rights::lacks_definer(&name));
        } else if name != rights.name && all.get(&name).is_some_and(|a| is_system(a)) {
            rights.need_global(SYSTEM_USER, 0, Some(SYSTEM_USER))?;
        }
        Ok(())
    }

    /// The definition of a view, and whether its algorithm cannot be used.
    fn view_of(
        &self,
        x: &CreateViewStmt,
        query: &ResultSet,
        c: &Arc<Catalog>,
        old: Option<&View>,
        definer: AccountName,
    ) -> Result<(Definition, bool)> {
        let mut b = binder(&self.vars, self.schema.as_ref(), c);
        b.origins = Some(Origins::default());
        let mut columns = columns_of(&mut b, query, true)?;
        let mut origins = b.origins.take().unwrap_or_default();
        if origins.mixed {
            return Err(unsupported("several queries with TABLE in a view"));
        }
        name_apart(query, &mut origins)?;
        let current = self.schema.as_deref().unwrap_or("");
        let mut p = Printer::new(&|_| String::new(), &|_| None);
        (p.view, p.schema) = (Some(&origins), current);
        p.query(query, List::Named)?;
        let text = p.out;
        let values = first_of(query).is_some_and(|x| x.kind == SelectStmtKind::Values);
        let names: Vec<String> = match x.cols.is_empty() {
            true if values => columns.iter().map(|c| c.name.clone()).collect(),
            true => {
                let fields = first_of(query).into_iter().flat_map(|x| &x.fields.fields);
                let all = fields.filter_map(|f| origins.fields.get(&begin_of(f)));
                all.flatten().map(|f| f.0.to_string()).collect()
            }
            false => x.cols.iter().map(|n| n.o().as_str().into_owned()).collect(),
        };
        if !x.cols.is_empty() && names.len() != columns.len() {
            return Err(crate::scope::other_names());
        }
        for (i, n) in names.iter().enumerate() {
            if n.is_empty() || n.ends_with(' ') {
                return Err(error(1166, format!("Incorrect column name '{n}'")));
            }
            if names[..i].iter().any(|o| o.eq_ignore_ascii_case(n)) {
                return Err(error(1060, format!("Duplicate column name '{n}'")));
            }
        }
        for (id, (c, n)) in (1..).zip(columns.iter_mut().zip(&names)) {
            (c.id, c.name) = (id, n.clone());
        }
        let mergeable = matches!(query, ResultSet::Select(x) if is_mergeable(x));
        let (given, lost) = match (x.algorithm, old) {
            (ViewAlgorithm::Undefined, Some(old)) => (&*old.algorithm, false),
            (ViewAlgorithm::Undefined, None) => ("UNDEFINED", false),
            (ViewAlgorithm::Temptable, _) => ("TEMPTABLE", false),
            (ViewAlgorithm::Merge, _) if mergeable => ("MERGE", false),
            (ViewAlgorithm::Merge, _) => ("UNDEFINED", true),
        };
        let security = match (x.security, old) {
            (ViewSecurity::Invoker, _) => "INVOKER",
            (_, Some(old)) => &old.security,
            _ => "DEFINER",
        };
        let check = match x.check_option {
            _ if !is_checked(x.text.original()) => "",
            ViewCheckOption::Local => "LOCAL",
            ViewCheckOption::Cascaded => "CASCADED",
        };
        let collation = self.vars.system("collation_connection", false)?;
        let view = View {
            query: text,
            schema: current.into(),
            listed: !x.cols.is_empty(),
            columns: names,
            algorithm: given.into(),
            security: security.into(),
            definer: definer.to_string(),
            collation: text_of(&collation.get()),
            check: check.into(),
        };
        let def = Definition {
            columns,
            view: Some(view),
            ..Definition::default()
        };
        check_names(&def)?;
        Ok((def, lost))
    }

    pub(super) async fn drop_views(&mut self, x: &DropTableStmt) -> Result<()> {
        let mut names: Vec<(String, String)> = vec![];
        for t in &x.tables {
            let name = (self.schema_of(t)?, t.name.o().as_str().into_owned());
            if names.contains(&name) {
                return Err(error(1066, format!("Not unique table/alias: '{}'", name.1)));
            }
            names.push(name);
        }
        let all: Vec<_> = names.iter().map(|(s, n)| (&**s, &**n)).collect();
        let others = self.server.db.drop_views(&all, x.if_exists).await?;
        let mut missing = vec![];
        for (i, is_table) in others {
            let (schema, name) = &names[i];
            match (is_table, x.if_exists) {
                (true, false) => return Err(not_a_view(schema, name)),
                (true, true) => {
                    let text = format!("'{schema}.{name}' is not VIEW");
                    self.vars.note(1347 | NOTE, text);
                }
                (false, true) => {
                    let text = format!("Unknown table '{schema}.{name}'");
                    self.vars.note(1051 | NOTE, text);
                }
                (false, false) => missing.push(format!("{schema}.{name}")),
            }
        }
        match missing.is_empty() {
            true => Ok(()),
            false => Err(error(
                1051,
                format!("Unknown table '{}'", missing.join(",")),
            )),
        }
    }
}
