//! Statements that are no queries and do not change rows: transactions, settings, definitions,
//! and statements prepared with SQL.

use crate::answer::{Answer, Outcome};
use crate::bind::bare;
use crate::describe::text_of;
use crate::error::{error, unknown_schema, unsupported};
use crate::fields::of_type;
use crate::front::lock;
use crate::session::{Session, not_supported};
use crate::statement::Shape;
use crate::stats::tables;
use crate::types::Type;
use crate::variables::{Change, Form, RESET, RESET_IF_EXISTS, Scope, clock};
use crate::{convert, ddl};
use fundb_engine::{Error, Result};
use fundb_parser::{
    self as parser, AnalyzeTableStmt, CompletionType, CreateIndexStmt, CreateTableStmt,
    DropIndexStmt, DropTableStmt, ExecuteStmt, Expr as Ast, HistogramOperationType, IndexKeyType,
    PrepareStmt, SetStmt, Stmt, TableName, Text, VariableAssignment,
};
use fundb_store::catalog::{self, Moment, Setting};
use fundb_store::ddl::IDENTITY;
use fundb_store::{Failure, Kind, Level, OwnedValue, Value};
use fundb_wire::Columns;
use std::sync::Arc;

/// A variable and its new value.
enum Assignment {
    /// The character set, its collation, and whether it is SET NAMES.
    Names(String, Option<String>, bool),
    User(String, OwnedValue),
    System(Change),
    /// Of the next transaction.
    Next(String, OwnedValue),
    Reset(String, bool),
}

/// Whether a text begins with these words.
fn begins(text: &Text, words: &[&str]) -> bool {
    let text = text.text();
    let mut of = text.split_whitespace();
    words
        .iter()
        .all(|w| of.next().is_some_and(|t| t.eq_ignore_ascii_case(w)))
}

fn has(text: &Text, words: &str) -> bool {
    let upper = text.text().to_ascii_uppercase();
    let plain: Vec<&str> = upper.split_whitespace().collect();
    plain.join(" ").contains(words)
}

impl Session {
    /// Runs a statement that `Session::run` does not.
    pub(crate) async fn command(
        &mut self,
        s: &Stmt,
        answer: &mut Answer<'_, '_>,
        more: bool,
    ) -> Result<()> {
        let mut o = Outcome::default();
        let mut ends = false;
        match s {
            Stmt::Begin(x) => {
                self.commit().await?;
                let only = match has(&x.text, "READ WRITE") {
                    true => Some(false),
                    false if x.read_only || has(&x.text, "READ ONLY") => Some(true),
                    false => None,
                };
                if only.is_some() {
                    self.vars.next_read_only = only;
                }
                self.begin().await?;
                if has(&x.text, "WITH CONSISTENT SNAPSHOT")
                    && self.level == Level::RepeatableRead
                    && let Some(t) = &mut self.txn
                {
                    t.fix_snapshot().await?;
                }
            }
            Stmt::Commit(x) => {
                let (level, only) = (self.vars.next_level, self.vars.next_read_only);
                self.commit().await?;
                (self.vars.next_level, self.vars.next_read_only) = (level, only);
                ends = self.complete(x.completion_type).await?;
            }
            Stmt::Rollback(x) if !x.savepoint_name.is_empty() => {
                self.back_to(&x.savepoint_name.as_str(), false).await?;
            }
            Stmt::Rollback(x) => {
                self.rollback();
                ends = self.complete(x.completion_type).await?;
            }
            Stmt::Savepoint(x) => self.savepoint(&x.name.as_str()).await?,
            Stmt::ReleaseSavepoint(x) => self.back_to(&x.name.as_str(), true).await?,
            Stmt::Use(x) => self.use_database(&x.db_name.as_str()).await?,
            Stmt::Set(x) => self.set(x).await?,
            Stmt::Do(x) => {
                let shape = self.part(s);
                self.compute(&shape, &x.exprs).await?;
            }
            Stmt::Prepare(x) => self.prepare_named(x).await?,
            Stmt::Execute(x) => return self.execute_named(x, answer).await,
            Stmt::Deallocate(x) => {
                let name = x.name.as_str();
                if self.named.remove(&name.to_lowercase()).is_none() {
                    return Err(unknown_statement(&name, "DEALLOCATE PREPARE"));
                }
            }
            Stmt::Kill(x) => {
                let id = match &x.expr {
                    Some(e) => {
                        let shape = self.part(s);
                        let v = self.compute(&shape, std::slice::from_ref(e)).await?;
                        v.first().map_or(0, |v| v.get().n)
                    }
                    None => x.connection_id,
                };
                if !self.server.kill(id, x.query) {
                    return Err(error(1094, format!("Unknown thread id: {id}")));
                }
                if self.stop.is_stopped() {
                    return Err(Error::Stopped); // it was this session
                }
            }
            Stmt::AnalyzeTable(x) => return self.analyze(x, answer, more).await,
            _ => o.affected = self.define(s).await?,
        }
        o.warnings = self.warned();
        answer.set_status(self.status());
        answer.ok(o, more);
        if ends {
            self.end();
        }
        Ok(())
    }

    /// Does what COMMIT and ROLLBACK ask for besides, or `completion_type`. Returns whether the
    /// connection is to end.
    async fn complete(&mut self, c: CompletionType) -> Result<bool> {
        let c = match c {
            CompletionType::Default => self.vars.completion,
            c => c as u8,
        };
        if c == 1 {
            // The next transaction is like the last one.
            let like = (self.level, self.reads_only);
            self.begin().await?;
            (self.level, self.reads_only) = like;
        }
        Ok(c == 2)
    }

    /// What `Session::run` has to know of the expressions in a statement.
    fn part(&self, s: &Stmt) -> Shape {
        Shape::of(vec![s.clone()])
    }

    /// Takes new samples of tables.
    async fn analyze(
        &mut self,
        x: &AnalyzeTableStmt,
        answer: &mut Answer<'_, '_>,
        more: bool,
    ) -> Result<()> {
        if x.histogram_operation != HistogramOperationType::Nop || !x.partition_names.is_empty() {
            return Err(unsupported("this form of ANALYZE TABLE"));
        }
        self.commit().await?;
        let db = self.server.db.clone();
        let catalog = db.catalog().await?;
        let mut rows = Vec::new();
        for n in &x.table_names {
            let schema = match (n.schema.is_empty(), &self.schema) {
                (false, _) => n.schema.o().as_str().into_owned(),
                (true, Some(s)) => s.to_string(),
                (true, None) => return Err(error(1046, "No database selected")),
            };
            let full = format!("{schema}.{}", n.name.o().as_str());
            let mut say = |kind, text: &str| rows.push([full.clone(), kind, text.to_string()]);
            match catalog.table(&schema, &n.name.o().as_str()) {
                Some(t) => {
                    db.forget_statistics(t);
                    db.statistics(t).await;
                    say("status".to_string(), "OK");
                }
                None => {
                    say("Error".into(), &format!("Table '{full}' doesn't exist"));
                    say("status".into(), "Operation failed");
                }
            }
        }
        let text = |length, nullable| Type {
            length,
            not_null: !nullable,
            ..Type::of(Kind::String)
        };
        let types = [
            text(128, true),
            text(10, true),
            text(10, true),
            text(393_216, true),
        ];
        let names = ["Table", "Op", "Msg_type", "Msg_text"];
        let columns = Columns::new(names.iter().zip(&types).map(|(n, t)| of_type(n, t)));
        let mut sink = answer.rows(&columns);
        for [table, kind, text] in &rows {
            sink.push(&[table, "analyze", kind, text].map(|s| Value::string(s.as_bytes())))?;
        }
        let o = Outcome {
            warnings: self.warned(),
            ..Outcome::default()
        };
        sink.finish(o, more);
        Ok(())
    }

    async fn savepoint(&mut self, name: &str) -> Result<()> {
        if !self.open {
            if self.vars.autocommit {
                return Ok(());
            }
            self.begin().await?;
        }
        if let Some(t) = &self.txn {
            let mark = t.mark();
            self.savepoints
                .retain(|(n, _)| !n.eq_ignore_ascii_case(name));
            self.savepoints.push((name.into(), mark));
        }
        Ok(())
    }

    /// Goes back to a savepoint, or only removes it with those after it.
    async fn back_to(&mut self, name: &str, release: bool) -> Result<()> {
        let at = (self.savepoints.iter()).position(|(n, _)| n.eq_ignore_ascii_case(name));
        let (Some(at), true, Some(t)) = (at, self.open, &mut self.txn) else {
            return Err(error(1305, format!("SAVEPOINT {name} does not exist")));
        };
        if release {
            self.savepoints.truncate(at);
            return Ok(());
        }
        let mark = self.savepoints[at].1;
        self.savepoints.truncate(at + 1);
        Ok(t.rollback_to(mark).await?)
    }

    /// Makes a database the current one.
    pub async fn use_database(&mut self, name: &str) -> Result<()> {
        let there = |c: &fundb_store::Catalog| c.schemas.contains_key(name);
        let special = name.eq_ignore_ascii_case("information_schema");
        let known = self.server.db.cached_catalog();
        if !special && !known.is_some_and(|c| there(&c)) {
            let c = self.server.db.catalog().await?;
            if !there(&c) {
                return Err(unknown_schema(name));
            }
        }
        let c = self.server.db.cached_catalog();
        let def = c.as_ref().and_then(|c| c.schemas.get(name));
        self.vars.schema_collation = def.map(|s| s.def.collation.0.name());
        self.schema = Some(name.into());
        lock(&self.vars.shared).schema = self.schema.clone();
        self.slot.uses(self.schema.clone());
        Ok(())
    }

    async fn set(&mut self, x: &SetStmt) -> Result<()> {
        let once = begins(&x.text, &["SET", "TRANSACTION"]);
        let transaction =
            once || has(&x.text, "TRANSACTION ISOLATION LEVEL") || has(&x.text, "TRANSACTION READ");
        // All values are found out before the first variable changes.
        let mut all = vec![];
        for v in &x.variables {
            all.push(self.assignment(v, once, transaction).await?);
        }
        for a in all {
            self.assign(a).await?;
        }
        Ok(())
    }

    async fn assignment(
        &mut self,
        v: &VariableAssignment,
        once: bool,
        transaction: bool,
    ) -> Result<Assignment> {
        let name = v.name.as_str();
        let text = |x: &parser::ValueExpr| String::from_utf8_lossy(x.get_string()).into_owned();
        if name == "SetNAMES" || name == "SetCharset" {
            let charset = match &v.value {
                Ast::Value(x) => text(x),
                _ => "default".into(),
            };
            let collation = v.extend_value.as_ref().map(text);
            return Ok(Assignment::Names(charset, collation, name == "SetNAMES"));
        }
        let name = name.to_lowercase();
        if !v.is_system {
            return Ok(Assignment::User(name, self.evaluate(&v.value).await?));
        }
        let scope = match (v.is_global, v.is_instance) {
            (_, true) => Scope::Persist,
            (true, _) => Scope::Global,
            _ => Scope::Session,
        };
        let value = match bare(&v.value) {
            Ast::ColumnName(c) => {
                let word = c.name.name.o().as_str().into_owned();
                (!word.eq_ignore_ascii_case("DEFAULT"))
                    .then(|| Value::string(word.as_bytes()).to_owned())
            }
            Ast::Default(_) => None,
            // The parser writes READ ONLY as a text.
            Ast::Value(x) if transaction && name == "tx_read_only" => {
                Some(Value::int((x.get_string() == b"1") as i64).to_owned())
            }
            e => Some(self.evaluate(e).await?),
        };
        // The parser has the names of older servers for SET TRANSACTION.
        let name = match &name[..] {
            "tx_isolation" if transaction => "transaction_isolation".into(),
            "tx_read_only" if transaction => "transaction_read_only".into(),
            _ => name,
        };
        let one_shot = name == "tx_isolation_one_shot";
        if one_shot || once && name == "transaction_read_only" && scope == Scope::Session {
            if self.open {
                let text = "Transaction characteristics can't be changed while a transaction is \
                    in progress";
                return Err(error(1568, text));
            }
            return Ok(Assignment::Next(name, value.unwrap_or_default()));
        }
        if matches!(&name[..], RESET | RESET_IF_EXISTS) {
            let of = value.map(|v| text_of(&v.get())).unwrap_or_default();
            return Ok(Assignment::Reset(of, name == RESET_IF_EXISTS));
        }
        if self.open && name == "sql_log_bin" && scope == Scope::Session {
            let text = "Cannot modify @@session.sql_log_bin inside a transaction";
            return Err(error(1694, text));
        }
        let value = value.as_ref().map(OwnedValue::get);
        let change = self.vars.checked(&name, value.as_ref(), scope)?;
        Ok(Assignment::System(change))
    }

    async fn assign(&mut self, a: Assignment) -> Result<()> {
        match a {
            Assignment::Names(set, collation, all) => {
                self.vars.set_names(&set, collation.as_deref(), all)
            }
            Assignment::User(name, value) => {
                let mut shared = lock(&self.vars.shared);
                shared.user_variables.insert(name.into(), value);
                Ok(())
            }
            Assignment::Next(name, value) => self.vars.set_next(&name, &value.get()),
            Assignment::Reset(name, if_exists) => self.reset_setting(&name, if_exists).await,
            Assignment::System(change) => {
                let before = self.vars.autocommit;
                if let Some(all) = self.vars.change(change)? {
                    return self.store_settings(all).await;
                }
                if !before && self.vars.autocommit {
                    self.commit().await?;
                }
                Ok(())
            }
        }
    }

    /// SET GLOBAL, for the server itself.
    pub async fn set_global(&mut self, name: &str, v: &str) -> Result<()> {
        let value = Value::string(v.as_bytes());
        let change = self.vars.checked(name, Some(&value), Scope::Global)?;
        match self.vars.change(change)? {
            Some(all) => self.store_settings(all).await,
            None => Ok(()),
        }
    }

    /// Gives global variables new values, for all servers of the instance.
    async fn store_settings(&mut self, all: Vec<(&'static str, OwnedValue)>) -> Result<()> {
        let db = self.server.db.clone();
        let (user, host) = {
            let s = lock(&self.vars.shared);
            (s.user.clone(), s.host.clone())
        };
        let mut settings = vec![];
        for (name, value) in all {
            let v = value.get();
            match name {
                "fundb_long_transactions" => {
                    db.change_long(|l| {
                        l.on = v.n != 0;
                        l.large &= l.on;
                    })
                    .await?;
                }
                "fundb_long_transactions_max_history" => {
                    db.change_long(|l| l.max_history = v.n as i64).await?;
                }
                _ => {
                    let set = Setting {
                        value: Form::kept(&v),
                        time: Moment(clock()),
                        user: format!("{user}@{host}"),
                    };
                    settings.push((name, Some(set)));
                }
            }
        }
        if !settings.is_empty() {
            db.change_settings(&settings).await?;
        }
        self.server.refresh().await
    }

    /// RESET PERSIST of a variable, or of all if there is no name.
    async fn reset_setting(&mut self, name: &str, if_exists: bool) -> Result<()> {
        let db = self.server.db.clone();
        let c = db.catalog().await?;
        let name = name.to_lowercase();
        let all: Vec<_> = match &name[..] {
            "" => {
                let all = c.settings.keys().filter(|n| &***n != IDENTITY);
                all.map(|n| (&**n, None)).collect()
            }
            name => vec![(name, None)],
        };
        if !name.is_empty() && !c.settings.contains_key(&name[..]) {
            let text = format!("Variable {name} does not exist in persisted config file");
            if !if_exists {
                return Err(error(3615, text));
            }
            self.vars.note(3615, text);
            return Ok(());
        }
        db.change_settings(&all).await?;
        self.server.refresh().await
    }

    async fn evaluate(&mut self, e: &Ast) -> Result<OwnedValue> {
        let shape = Shape::of_expr(e);
        let list = self.compute(&shape, std::slice::from_ref(e)).await?;
        Ok(list.into_iter().next().unwrap_or_default())
    }

    async fn prepare_named(&mut self, x: &PrepareStmt) -> Result<()> {
        let text = match &x.sql_var {
            None => x.sql_text.as_bytes().to_vec(),
            Some(v) => {
                let shared = lock(&self.vars.shared);
                let value = shared.user_variables.get(&*v.name.as_str().to_lowercase());
                let mut out = vec![];
                match value {
                    Some(v) => v.get().write_text(&mut out),
                    None => out.extend_from_slice(b"NULL"),
                }
                out
            }
        };
        let name = x.name.as_str().to_lowercase();
        self.named.remove(&name);
        let p = Box::pin(self.prepare(&text)).await?;
        let first = p.shape.statements.first();
        if matches!(
            first,
            Some(Stmt::Prepare(_) | Stmt::Execute(_) | Stmt::Deallocate(_))
        ) {
            let text = "This command is not supported in the prepared statement protocol yet";
            return Err(error(1295, text));
        }
        self.named.insert(name, Arc::new(p));
        Ok(())
    }

    async fn execute_named(&mut self, x: &ExecuteStmt, answer: &mut Answer<'_, '_>) -> Result<()> {
        let name = x.name.as_str();
        let Some(p) = self.named.get(&name.to_lowercase()).cloned() else {
            return Err(unknown_statement(&name, "EXECUTE"));
        };
        let mut values = vec![];
        for v in &x.using_vars {
            values.push(self.evaluate(v).await?);
        }
        if values.len() != p.params() {
            return Err(error(1210, "Incorrect arguments to EXECUTE"));
        }
        self.execute_here(&p, &mut values, answer).await
    }

    /// The database that a table is in.
    fn schema_of(&self, t: &TableName) -> Result<String> {
        if !t.schema.is_empty() {
            return Ok(t.schema.o().as_str().into_owned());
        }
        let current = self.schema.as_deref().map(str::to_string);
        current.ok_or_else(|| error(1046, "No database selected"))
    }

    /// Changes definitions. Returns the number of affected rows.
    async fn define(&mut self, s: &Stmt) -> Result<u64> {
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
        );
        if !known {
            return Err(not_supported(s));
        }
        self.may_write()?;
        let db = self.server.db.clone();
        self.vars.may_change(&*db.catalog().await?)?;
        self.commit().await?;
        match s {
            Stmt::CreateDatabase(x) => {
                let name = x.name.o().as_str();
                ddl::check_name(&name, None)?;
                let c = ddl::database_collation(&mut self.vars, &x.options)?;
                let def = catalog::Schema {
                    collation: c.into(),
                };
                match db.create_schema(&name, &def).await {
                    Err(Failure::SchemaExists) if x.if_not_exists => {
                        let text = format!("Can't create database '{name}'; database exists");
                        self.vars.note(1007 | convert::NOTE, text);
                    }
                    done => done.map_err(|e| ddl::explain(e, &name, &name))?,
                }
                Ok(1)
            }
            Stmt::DropDatabase(x) => {
                let name = x.name.o().as_str();
                let n = match db.drop_schema(&name).await {
                    Err(Failure::NoSchema) => {
                        let text = format!("Can't drop database '{name}'; database doesn't exist");
                        if !x.if_exists {
                            return Err(error(1008, text));
                        }
                        self.vars.note(1008 | convert::NOTE, text);
                        return Ok(0);
                    }
                    done => done.map_err(|e| ddl::explain(e, &name, &name))?,
                };
                if self.schema.as_deref() == Some(&*name) {
                    self.schema = None;
                    lock(&self.vars.shared).schema = None;
                    self.vars.schema_collation = None;
                    self.slot.uses(None);
                }
                Ok(n as u64)
            }
            Stmt::CreateTable(x) => self.create_table(x).await.map(|()| 0),
            Stmt::DropTable(x) => self.drop_tables(x).await.map(|()| 0),
            Stmt::TruncateTable(x) => {
                let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
                if tables::forget(
                    &self.server.stats,
                    db.cached_catalog().as_deref(),
                    &schema,
                    &name,
                )? {
                    return Ok(0);
                }
                let done = db.truncate_table((&schema, &name)).await;
                done.map_err(|e| ddl::explain(e, &schema, &name))?;
                Ok(0)
            }
            Stmt::RenameTable(x) => {
                let mut names = vec![];
                for t in &x.table_to_tables {
                    let (old, new) = (&t.old_table, &t.new_table);
                    let of = |t: &TableName| {
                        Ok::<_, Error>((self.schema_of(t)?, t.name.o().as_str().into_owned()))
                    };
                    let (old, new) = (of(old)?, of(new)?);
                    ddl::check_name(&new.0, Some(&new.1))?;
                    names.push((old, new));
                }
                let all: Vec<_> = (names.iter())
                    .map(|(a, b)| ((&*a.0, &*a.1), (&*b.0, &*b.1)))
                    .collect();
                let first = &names[0];
                let done = db.rename_tables(&all).await;
                done.map_err(|e| match e {
                    Failure::TableExists => ddl::explain(e, &first.1.0, &first.1.1),
                    e => ddl::explain(e, &first.0.0, &first.0.1),
                })?;
                Ok(0)
            }
            Stmt::CreateIndex(x) => self.create_index(x).await.map(|()| 0),
            Stmt::DropIndex(x) => self.drop_index(x).await.map(|()| 0),
            s => Err(not_supported(s)),
        }
    }

    async fn create_table(&mut self, x: &CreateTableStmt) -> Result<()> {
        let Some(table) = &x.table else {
            return Err(unsupported("this form of CREATE TABLE"));
        };
        let (schema, name) = (self.schema_of(table)?, table.name.o().as_str());
        ddl::check_name(&schema, Some(&name))?;
        let db = self.server.db.clone();
        let c = db.catalog().await?;
        let s = c
            .schemas
            .get(&*schema)
            .ok_or_else(|| unknown_schema(&schema))?;
        let exists = format!("Table '{name}' already exists");
        if s.tables.contains_key(&*name) {
            if x.if_not_exists {
                self.vars.note(1050 | convert::NOTE, exists);
                return Ok(());
            }
            return Err(error(1050, exists));
        }
        let t = ddl::table(&mut self.vars, x, s.def.collation.0)?;
        match db
            .create_table((&schema, &name), &t.def, t.first, false)
            .await
        {
            Err(Failure::TableExists) if x.if_not_exists => {
                self.vars.note(1050 | convert::NOTE, exists);
                Ok(())
            }
            done => done.map_err(|e| ddl::explain(e, &schema, &name)),
        }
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
        let db = self.server.db.clone();
        let list = |missing: &[usize]| {
            let of = |i: &usize| format!("{}.{}", names[*i].0, names[*i].1);
            missing.iter().map(of).collect::<Vec<_>>().join(",")
        };
        match db.drop_tables(&all, x.if_exists).await {
            Ok(missing) => {
                for i in missing {
                    let text = format!("Unknown table '{}'", list(&[i]));
                    self.vars.note(1051 | convert::NOTE, text);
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
            Err(e) => Err(ddl::explain(e, &names[0].0, &names[0].1)),
        }
    }

    async fn create_index(&mut self, x: &CreateIndexStmt) -> Result<()> {
        let unique = match x.key_type {
            IndexKeyType::None => false,
            IndexKeyType::Unique => true,
            _ => return Err(unsupported("this kind of index")),
        };
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let index = x.index_name.as_str();
        let key = ddl::Key {
            name: index.clone().into_owned(),
            unique,
            parts: &x.index_part_specifications,
            option: x.index_option.as_deref(),
        };
        let (mut own, vars) = (None, &self.vars);
        let done = (self.server.db)
            .create_index((&schema, &name), |t| {
                ddl::index(vars, t, &key).map_err(|e| {
                    own = Some(e);
                    Failure::NoIndex
                })
            })
            .await;
        match (done, own) {
            (Err(Failure::NoIndex), Some(e)) => Err(e),
            (Err(Failure::IndexExists), _) if x.if_not_exists => Ok(()),
            (Err(Failure::IndexExists), _) => {
                Err(ddl::explain(Failure::IndexExists, &schema, &index))
            }
            (Err(Failure::Duplicate(d)), _) => Err(error(1062, crate::error::duplicate_row(&d))),
            (done, _) => done.map_err(|e| ddl::explain(e, &schema, &name)),
        }
    }

    async fn drop_index(&mut self, x: &DropIndexStmt) -> Result<()> {
        let (schema, name) = (self.schema_of(&x.table)?, x.table.name.o().as_str());
        let index = x.index_name.as_str();
        match self.server.db.drop_index((&schema, &name), &index).await {
            Err(Failure::NoIndex) if x.if_exists => Ok(()),
            Err(Failure::NoIndex) => Err(ddl::explain(Failure::NoIndex, &schema, &index)),
            done => done.map_err(|e| ddl::explain(e, &schema, &name)),
        }
    }
}

fn unknown_statement(name: &str, what: &str) -> Error {
    error(
        1243,
        format!("Unknown prepared statement handler ({name}) given to {what}"),
    )
}
