//! Carries out the statements that define something.

use super::design::duplicate_check;
use super::*;
use crate::answer::Answer;
use crate::front::lock;
use crate::session::{Prepared, Session, not_supported};
use crate::statement::binder;
use crate::stats::tables;
use fundb_parser::{
    AlterTableStmt, AlterTableType, CiStr, ColumnName, CreateIndexStmt, DropIndexStmt, DropTableStmt, IndexKeyType, InsertStmt,
    Join, OnDuplicateKeyHandlingType, P, ResultSet, Stmt, Str, TableName, TableRefsClause,
    TableSource,
};
use fundb_store::ddl::Requester;
use fundb_store::{Counter, Database, catalog};
use std::sync::PoisonError;
use std::time::Duration;

impl Session {
    /// The database for changes of definitions. They wait for a table as long as the session
    /// wants, and KILL undoes them.
    fn changer(&self) -> Database {
        self.server.db.for_session(Requester {
            patience: Duration::from_secs(self.vars.number("lock_wait_timeout")),
            stop: self.stop.clone(),
        })
    }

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
                | Stmt::AlterTable(_)
                | Stmt::DropTable(_)
                | Stmt::TruncateTable(_)
                | Stmt::RenameTable(_)
                | Stmt::CreateIndex(_)
                | Stmt::DropIndex(_)
        );
        if !known {
            return Err(not_supported(s));
        }
        self.may_write()?;
        self.commit().await?;
        let db = self.changer();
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
                let n = match db.drop_schema(&name).await {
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
            Stmt::AlterTable(x) => {
                self.alter_table(x).await?;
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
                let done = db.truncate_table((&schema, &name)).await;
                done.map_err(|e| explain(e, &schema, &name))?;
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
        let db = self.changer();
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
        let collation = s.def.collation.0;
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
                    columns_of(&mut binder(vars, self.schema.as_ref(), &c), q)?
                }
                None => vec![],
            };
            super::table(&mut self.vars, x, collation, extra)?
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
        match db
            .create_table((&schema, &name), &t.def, t.first, false)
            .await
        {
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
        let columns = columns_of(&mut binder(&self.vars, self.schema.as_ref(), &c), query)?;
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
        if x.is_view || x.temporary_keyword != Default::default() {
            return Err(unsupported("DROP of views and temporary tables"));
        }
        let mut names = vec![];
        for t in &x.tables {
            names.push((self.schema_of(t)?, t.name.o().as_str().into_owned()));
        }
        let all: Vec<_> = names.iter().map(|(s, n)| (&**s, &**n)).collect();
        let db = self.changer();
        let list = |missing: &[usize]| {
            let of = |i: &usize| format!("{}.{}", names[*i].0, names[*i].1);
            missing.iter().map(of).collect::<Vec<_>>().join(",")
        };
        match db.drop_tables(&all, x.if_exists).await {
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
                    .filter(|&i| c.table(&names[i].0, &names[i].1).is_none())
                    .collect();
                Err(error(1051, format!("Unknown table '{}'", list(&missing))))
            }
            Err(e) => Err(explain(e, &names[0].0, &names[0].1)),
        }
    }

    async fn alter_table(&mut self, x: &AlterTableStmt) -> Result<()> {
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let (mut specs, mut options, mut force) = (vec![], vec![], false);
        let mut rename = None;
        for s in &x.specs {
            use AlterTableType as T;
            match s.tp {
                T::RenameTable => {
                    let to = s.new_table.as_ref().ok_or(Error::Plan("no new name"))?;
                    let to = (self.schema_of(to)?, to.name.o().as_str().into_owned());
                    check_name(&to.0, Some(&to.1))?;
                    rename = (to.0 != schema || to.1 != name).then_some(to);
                }
                T::Option => options.extend(s.options.iter().cloned()),
                T::Force => force = true,
                T::Lock
                | T::Algorithm
                | T::EnableKeys
                | T::DisableKeys
                | T::OrderByColumns
                | T::WithValidation
                | T::WithoutValidation => {}
                T::AddColumns
                | T::AddConstraint
                | T::DropColumn
                | T::DropPrimaryKey
                | T::DropIndex
                | T::DropForeignKey
                | T::ModifyColumn
                | T::ChangeColumn
                | T::RenameColumn
                | T::AlterColumn
                | T::RenameIndex
                | T::AlterCheck
                | T::DropCheck
                | T::IndexInvisible => specs.push(s),
                _ => return Err(unsupported("this form of ALTER TABLE")),
            }
        }
        let request = alter::Request {
            options: Options::read(&mut self.vars, &name, &options, &x.text)?,
            specs,
            force,
            ..self.request(&x.text)
        };
        self.change_table((&schema, &name), &request, rename).await
    }

    /// One that changes nothing.
    fn request<'s>(&self, text: &'s Text) -> alter::Request<'s> {
        alter::Request {
            specs: vec![],
            options: Options::default(),
            text,
            force: false,
            add: None,
            drop: None,
            now: self.vars.now(),
        }
    }

    async fn change_table(
        &mut self,
        (schema, name): (&str, &str),
        request: &alter::Request<'_>,
        rename: Option<(String, String)>,
    ) -> Result<()> {
        let db = self.changer();
        let (notes, vars) = (self.vars.notes.len(), &mut self.vars);
        let mut conversion = None;
        let done = db.change_table((schema, name), |_, old| {
            vars.notes.truncate(notes); // those of an attempt that did not count
            let made = alter::alteration(vars, (db.keyspace(), old), request);
            let (mut a, c) = made.map_err(ours)?;
            a.rename = rename.clone();
            conversion = c;
            Ok(a)
        });
        done.await.map_err(|e| match (e, &rename) {
            (e @ Failure::TableExists, Some(to)) => explain(e, &to.0, &to.1),
            (e, _) => explain(e, schema, name),
        })?;
        if let Some(c) = conversion {
            let mut all = c.warnings.lock().unwrap_or_else(PoisonError::into_inner);
            self.vars.notes.append(&mut all);
        }
        if request.options.first > 1 {
            let (schema, name) = rename.unwrap_or((schema.into(), name.into()));
            let c = db.catalog().await?;
            if let Some(t) = c.table(&schema, &name) {
                let last = request.options.first - 1;
                db.note_number(t, Counter::Auto, last).await?;
            }
        }
        Ok(())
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
        let request = alter::Request {
            add: Some(key),
            ..self.request(&x.text)
        };
        match self.change_table((&schema, &name), &request, None).await {
            Err(Error::Raised(e)) if e.code == 1061 && x.if_not_exists => Ok(()),
            done => done,
        }
    }

    async fn drop_index(&mut self, x: &DropIndexStmt) -> Result<()> {
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let request = alter::Request {
            drop: Some(&x.index_name.as_str()),
            ..self.request(&x.text)
        };
        match self.change_table((&schema, &name), &request, None).await {
            Err(Error::Raised(e)) if e.code == 1091 && x.if_exists => Ok(()),
            done => done,
        }
    }
}
