//! Carries out the statements that define something.

use super::design::duplicate_check;
use super::foreign::{Checks, may_drop, may_drop_index, may_empty};
use super::*;
use crate::answer::Answer;
use crate::front::lock;
use crate::session::{Prepared, Session, not_supported};
use crate::statement::binder;
use crate::stats::tables;
use fundb_parser::{
    CiStr, ColumnName, CreateIndexStmt, DropIndexStmt, DropTableStmt, IndexKeyType, InsertStmt,
    Join, OnDuplicateKeyHandlingType, P, ResultSet, Stmt, Str, TableName, TableRefsClause,
    TableSource,
};
use fundb_store::catalog;

impl Session {
    /// The database that a table is in.
    pub(crate) fn schema_of(&self, t: &TableName) -> Result<String> {
        if !t.schema.is_empty() {
            return Ok(t.schema.o().as_str().into_owned());
        }
        let current = self.schema.as_deref().map(str::to_string);
        current.ok_or_else(|| error(1046, "No database selected"))
    }

    /// Changes definitions. Returns the number of affected rows, unless that was answered already.
    pub(crate) async fn define(
        &mut self,
        s: &Stmt,
        answer: &mut Answer<'_, '_>,
    ) -> Result<Option<u64>> {
        let known = matches!(
            s,
            Stmt::CreateDatabase(_)
                | Stmt::DropDatabase(_)
                | Stmt::CreateTable(_)
                | Stmt::DropTable(_)
                | Stmt::TruncateTable(_)
                | Stmt::RenameTable(_)
                | Stmt::CreateIndex(_)
                | Stmt::DropIndex(_)
                | Stmt::CreateView(_)
        );
        if !known {
            return Err(not_supported(s));
        }
        self.may_write()?;
        self.learn_rights().await?;
        self.may_define(s)?;
        self.check_locks(s)?;
        let db = self.definer();
        self.vars.may_change(&*db.catalog().await?)?;
        self.commit().await?;
        let n = match s {
            Stmt::CreateDatabase(x) => {
                let name = x.name.o().as_str();
                check_name(&name, None)?;
                let c = database_collation(&mut self.vars, &x.options)?;
                let def = catalog::Schema {
                    collation: c.into(),
                };
                match db.create_schema(&name, &def).await {
                    Err(Failure::SchemaExists) if x.if_not_exists => {
                        let text = format!("Can't create database '{name}'; database exists");
                        self.vars.note(1007 | NOTE, text);
                    }
                    done => done.map_err(|e| explain(e, &name, &name))?,
                }
                1
            }
            Stmt::DropDatabase(x) => {
                let name = x.name.o().as_str();
                let checks = self.vars.foreign_keys;
                let may = |c: &Catalog| {
                    let tables = c.schemas.get(&*name).into_iter();
                    let tables = tables.flat_map(|s| s.tables.keys());
                    let all: Vec<_> = tables.map(|t| (&*name, &**t)).collect();
                    if checks {
                        may_drop(c, &all)?;
                    }
                    Ok(())
                };
                let n = match db.drop_schema_if(&name, may).await {
                    Err(Failure::NoSchema) => {
                        let text = format!("Can't drop database '{name}'; database doesn't exist");
                        if !x.if_exists {
                            return Err(error(1008, text));
                        }
                        self.vars.note(1008 | NOTE, text);
                        return Ok(Some(0));
                    }
                    done => done.map_err(|e| explain(e, &name, &name))?,
                };
                if self.schema.as_deref() == Some(&*name) {
                    self.schema = None;
                    lock(&self.vars.shared).schema = None;
                    self.slot.uses(None);
                }
                n as u64
            }
            Stmt::CreateTable(x) => match self.create_table(x, answer).await? {
                true => return Ok(None),
                false => 0,
            },
            Stmt::CreateView(x) => {
                self.create_view(x).await?;
                0
            }
            Stmt::DropTable(x) if x.is_view => {
                self.drop_views(x).await?;
                0
            }
            Stmt::DropTable(x) => {
                self.drop_tables(x).await?;
                0
            }
            Stmt::TruncateTable(x) => {
                let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
                let known = db.cached_catalog();
                if tables::forget(&self.server.stats, known.as_deref(), &schema, &name)? {
                    return Ok(Some(0));
                }
                let (of, checks) = ((&*schema, &*name), self.vars.foreign_keys);
                let may = |c: &Catalog| match checks {
                    true => Ok(may_empty(c, of)?),
                    false => Ok(()),
                };
                let done = db.truncate_table_if(of, may).await;
                done.map_err(|e| match e {
                    Failure::NotATable => no_such_table(&schema, &name),
                    e => explain(e, &schema, &name),
                })?;
                0
            }
            Stmt::RenameTable(x) => {
                let mut names = vec![];
                for t in &x.table_to_tables {
                    let (old, new) = (&t.old_table, &t.new_table);
                    let of = |t: &TableName| {
                        Ok::<_, Error>((self.schema_of(t)?, t.name.o().as_str().into_owned()))
                    };
                    let (old, new) = (of(old)?, of(new)?);
                    check_name(&new.0, Some(&new.1))?;
                    names.push((old, new));
                }
                let all: Vec<_> = (names.iter())
                    .map(|(a, b)| ((&*a.0, &*a.1), (&*b.0, &*b.1)))
                    .collect();
                let first = &names[0];
                let done = db.rename_tables(&all).await;
                done.map_err(|e| match e {
                    Failure::TableExists => explain(e, &first.1.0, &first.1.1),
                    e => explain(e, &first.0.0, &first.0.1),
                })?;
                0
            }
            Stmt::CreateIndex(x) => {
                self.create_index(x).await?;
                0
            }
            Stmt::DropIndex(x) => {
                self.drop_index(x).await?;
                0
            }
            s => return Err(not_supported(s)),
        };
        self.has_defined(s)?;
        Ok(Some(n))
    }

    /// Creates a table. Returns true if the statement has been answered.
    async fn create_table(
        &mut self,
        x: &CreateTableStmt,
        answer: &mut Answer<'_, '_>,
    ) -> Result<bool> {
        if x.temporary_keyword != Default::default() {
            return Err(unsupported("temporary tables"));
        }
        let Some(table) = &x.table else {
            return Err(unsupported("this form of CREATE TABLE"));
        };
        let (schema, name) = (self.schema_of(table)?, table.name.o().as_str());
        check_name(&schema, Some(&name))?;
        let db = self.definer();
        let c = db.catalog().await?;
        let s = c
            .schemas
            .get(&*schema)
            .ok_or_else(|| unknown_schema(&schema))?;
        let exists = format!("Table '{name}' already exists");
        if s.tables.contains_key(&*name) {
            if x.if_not_exists {
                self.vars.note(1050 | NOTE, exists);
                return Ok(false);
            }
            return Err(error(1050, exists));
        }
        let t = if let Some(of) = &x.refer_table {
            let (from, other) = (self.schema_of(of)?, of.name.o().as_str());
            let t = c.table(&from, &other);
            let t = t.ok_or_else(|| no_such_table(&from, &other))?;
            if t.def.view.is_some() {
                return Err(explain(Failure::NotATable, &from, &other));
            }
            Created {
                def: table_like(&self.vars, &name, &t.def)?,
                first: 0,
            }
        } else {
            let extra = match &x.select {
                Some(q) => {
                    let vars = &self.vars;
                    columns_of(&mut binder(vars, self.schema.as_ref(), &c), q, false)?
                }
                None => vec![],
            };
            super::table(&mut self.vars, x, (&c, &schema), extra)?
        };
        if !t.def.checks.is_empty() {
            let known = |n: &str| {
                let all = s.tables.values().flat_map(|t| &t.def.checks);
                all.into_iter().any(|k| k.name.eq_ignore_ascii_case(n))
            };
            if let Some(k) = t.def.checks.iter().find(|k| known(&k.name)) {
                return Err(duplicate_check(&k.name));
            }
        }
        let checks = Checks::of(&self.vars);
        let of = (&*schema, &*name);
        for (code, text) in checks.check(&c, of, &t.def)? {
            self.vars.note(code, text);
        }
        let may = |c: &Catalog| Ok(checks.check(c, of, &t.def).map(|_| ())?);
        match db.create_table_if(of, &t.def, t.first, false, may).await {
            Err(Failure::TableExists) if x.if_not_exists => {
                self.vars.note(1050 | NOTE, exists);
                return Ok(false);
            }
            done => done.map_err(|e| explain(e, &schema, &name))?,
        }
        let Some(query) = &x.select else {
            return Ok(false);
        };
        let done = self.fill(x, query, answer).await;
        if done.is_err() {
            let _ = db.drop_tables(&[(&schema, &name)], true).await;
        }
        done.map(|()| true)
    }

    /// Puts the result of a query in the table that was made for it.
    async fn fill(
        &mut self,
        x: &CreateTableStmt,
        query: &ResultSet,
        answer: &mut Answer<'_, '_>,
    ) -> Result<()> {
        let Some(table) = &x.table else {
            return Ok(());
        };
        let c = self.server.db.catalog().await?;
        let columns = columns_of(
            &mut binder(&self.vars, self.schema.as_ref(), &c),
            query,
            false,
        )?;
        let source = ResultSet::TableSource(P::new(TableSource {
            source: ResultSet::TableName(table.clone()),
            as_name: Default::default(),
            lateral: false,
            column_names: vec![],
        }));
        let join = Join {
            left: Some(source),
            ..Join::default()
        };
        let name = |c: &catalog::Column| ColumnName {
            name: CiStr::new(Str::new_from(c.name.as_str())),
            ..ColumnName::default()
        };
        let insert = InsertStmt {
            is_replace: x.on_duplicate == OnDuplicateKeyHandlingType::Replace,
            ignore_err: x.on_duplicate == OnDuplicateKeyHandlingType::Ignore,
            table: Some(P::new(TableRefsClause {
                table_refs: Some(P::new(join)),
            })),
            columns: columns.iter().map(name).collect(),
            select: Some(query.clone()),
            ..InsertStmt::default()
        };
        let p = self
            .server
            .statements
            .prepared(Stmt::Insert(P::new(insert)));
        self.execute_here(&Prepared::new(p), &mut vec![], answer)
            .await?;
        self.commit().await
    }

    async fn drop_tables(&mut self, x: &DropTableStmt) -> Result<()> {
        if x.temporary_keyword != Default::default() {
            return Err(unsupported("DROP of temporary tables"));
        }
        let mut names = vec![];
        for t in &x.tables {
            names.push((self.schema_of(t)?, t.name.o().as_str().into_owned()));
        }
        let all: Vec<_> = names.iter().map(|(s, n)| (&**s, &**n)).collect();
        let db = self.definer();
        let list = |missing: &[usize]| {
            let of = |i: &usize| format!("{}.{}", names[*i].0, names[*i].1);
            missing.iter().map(of).collect::<Vec<_>>().join(",")
        };
        let checks = self.vars.foreign_keys;
        let may = |c: &Catalog| match checks {
            true => Ok(may_drop(c, &all)?),
            false => Ok(()),
        };
        match db.drop_tables_if(&all, x.if_exists, may).await {
            Ok(missing) => {
                for i in missing {
                    let text = format!("Unknown table '{}'", list(&[i]));
                    self.vars.note(1051 | NOTE, text);
                }
                Ok(())
            }
            Err(Failure::NoTable) => {
                let c = db.catalog().await?;
                let missing: Vec<usize> = (0..names.len())
                    .filter(|&i| {
                        let t = c.table(&names[i].0, &names[i].1);
                        t.is_none_or(|t| t.def.view.is_some())
                    })
                    .collect();
                Err(error(1051, format!("Unknown table '{}'", list(&missing))))
            }
            Err(e) => Err(explain(e, &names[0].0, &names[0].1)),
        }
    }

    async fn create_index(&mut self, x: &CreateIndexStmt) -> Result<()> {
        let kind = match x.key_type {
            IndexKeyType::None => KeyKind::Plain,
            IndexKeyType::Unique => KeyKind::Unique,
            _ => return Err(unsupported("this kind of index")),
        };
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let index = x.index_name.as_str();
        let key = Key {
            name: &index,
            kind,
            parts: &x.index_part_specifications,
            option: x.index_option.as_deref(),
        };
        if key.parts.iter().any(|p| p.expr.is_some()) {
            return Err(unsupported("indexes on expressions of a table that exists"));
        }
        let db = self.definer();
        let (mut own, vars) = (None, &mut self.vars);
        let mut made = |t: &catalog::Table| {
            let mut d = Design::of(&name, t);
            let index = d.add_key(vars, &key)?;
            let def = d.finish(vars)?;
            let ix = def.index(&index).cloned();
            ix.ok_or(Error::Plan("no index"))
        };
        let done = db
            .create_index((&schema, &name), |t| {
                made(t).map_err(|e| {
                    own = Some(e);
                    Failure::NoIndex
                })
            })
            .await;
        match (done, own) {
            (Err(Failure::NoIndex), Some(e)) => Err(e),
            (Err(Failure::IndexExists), _) if x.if_not_exists => Ok(()),
            (Err(Failure::IndexExists), _) => Err(explain(Failure::IndexExists, &schema, &index)),
            (Err(Failure::Duplicate(d)), _) => Err(error(1062, crate::error::duplicate_row(&d))),
            (done, _) => done.map_err(|e| explain(e, &schema, &name)),
        }
    }

    async fn drop_index(&mut self, x: &DropIndexStmt) -> Result<()> {
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let index = x.index_name.as_str();
        let c = self.server.db.catalog().await?;
        if let Some(t) = c.table(&schema, &name) {
            may_drop_index(&c, t, &index)?;
        }
        match self.definer().drop_index((&schema, &name), &index).await {
            Err(Failure::NoIndex) if x.if_exists => Ok(()),
            Err(Failure::NoIndex) => Err(explain(Failure::NoIndex, &schema, &index)),
            done => done.map_err(|e| explain(e, &schema, &name)),
        }
    }
}
