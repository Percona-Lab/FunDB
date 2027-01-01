//! LOCK TABLES and UNLOCK TABLES. What they mean for other sessions is in the store.

use crate::ddl::explain;
use crate::error::error;
use crate::session::Session;
use crate::variables::Vars;
use crate::views::read_by;
use fundb_engine::Result;
use fundb_parser::{LockTablesStmt, Stmt, TableLockType, TableName, TemporaryKeyword};
use fundb_store::accounts::privilege as p;
use fundb_store::ddl::TableName as Name;
use fundb_store::table::Table;
use std::collections::HashSet;
use std::sync::Arc;

/// A table that the session has locked, under the name that statements have to use.
pub struct LockedTable {
    schema: String,
    name: String,
    alias: String,
    write: bool,
}

const ACTIVE: &str = "Can't execute the given command because you have active locked tables or an active transaction";

fn not_locked(name: &str) -> fundb_engine::Error {
    error(
        1100,
        format!("Table '{name}' was not locked with LOCK TABLES"),
    )
}

impl Vars {
    /// Whether the session may use a table under a name, which it has to have locked if it has
    /// locked any.
    pub fn may_read(&self, t: &Table, alias: &str) -> Result<()> {
        let is = |l: &LockedTable| l.schema == t.schema && l.name == t.name && l.alias == alias;
        if self.locked.is_empty() || self.locked.iter().any(is) {
            return Ok(());
        }
        Err(not_locked(alias))
    }

    fn lock_of(&self, schema: &str, name: &str) -> Option<bool> {
        let is = |l: &&LockedTable| l.schema == schema && l.name == name;
        let all = self.locked.iter().filter(is).map(|l| l.write);
        all.reduce(|a, b| a || b)
    }

    /// Whether the session may change a table.
    fn may_alter(&self, schema: &str, name: &str) -> Result<()> {
        match self.lock_of(schema, name) {
            _ if self.locked.is_empty() => Ok(()),
            Some(true) => Ok(()),
            Some(false) => Err(error(
                1099,
                format!("Table '{name}' was locked with a READ lock and can't be updated"),
            )),
            None => Err(not_locked(name)),
        }
    }

    /// The same for the rows of all tables that a statement changes.
    pub fn may_change_rows(&self, tables: &[Arc<Table>]) -> Result<()> {
        if self.locked.is_empty() {
            return Ok(());
        }
        let mut all = tables.iter();
        all.try_for_each(|t| self.may_alter(&t.schema, &t.name))
    }
}

impl Session {
    pub(crate) async fn lock_tables(&mut self, x: &LockTablesStmt) -> Result<()> {
        self.commit().await?;
        self.unlock_tables().await?;
        let mut list = vec![];
        let mut names = HashSet::new();
        for l in &x.table_locks {
            let schema = self.schema_of(&l.table)?;
            let name = l.table.name.o().as_str().into_owned();
            // The parser of this statement knows no other names.
            let alias = name.clone();
            if !names.insert(alias.clone()) {
                return Err(error(1066, format!("Not unique table/alias: '{alias}'")));
            }
            list.push(LockedTable {
                schema,
                name,
                alias,
                write: matches!(l.type_, TableLockType::Write | TableLockType::WriteLocal),
            });
        }
        let db = self.definer();
        self.learn_rights().await?;
        let (c, rights) = (db.catalog().await?, self.vars.access.rights());
        let mut read = vec![];
        for l in &list {
            rights.need_schema(p::LOCK_TABLES, &l.schema)?;
            rights.need_table(p::SELECT, &l.schema, &l.name)?;
            if let Some(t) = c.table(&l.schema, &l.name) {
                let locked = |t: Arc<Table>| LockedTable {
                    schema: t.schema.clone(),
                    name: t.name.clone(),
                    alias: t.name.clone(),
                    write: l.write,
                };
                read.extend(read_by(&c, t).into_iter().map(locked));
            }
        }
        // Those that views read are locked too, as if they were named.
        list.extend(read);
        let all = list.iter().map(|l| ((&*l.schema, &*l.name), l.write));
        let all: Vec<(Name, bool)> = all.collect();
        if let Err(e) = db.lock_tables(&all).await {
            let c = db.catalog().await?;
            let missing = list.iter().find(|l| c.table(&l.schema, &l.name).is_none());
            let of = missing.unwrap_or(&list[0]);
            return Err(explain(e, &of.schema, &of.name));
        }
        self.vars.locked = list;
        Ok(())
    }

    pub(crate) async fn unlock_tables(&mut self) -> Result<()> {
        if !self.vars.locked.is_empty() {
            self.vars.locked.clear();
            self.definer().unlock_tables().await?;
        }
        Ok(())
    }

    /// Gives up what outlives transactions, when the session ends.
    pub(crate) fn give_up_locks(&mut self) {
        let tables = !std::mem::take(&mut self.vars.locked).is_empty();
        let names = {
            let mut shared = crate::front::lock(&self.vars.shared);
            let names = shared.names.as_mut();
            names.is_some_and(|n| std::mem::take(&mut n.1))
        };
        let (db, runtime) = (self.definer(), tokio::runtime::Handle::try_current());
        // Without a runtime the server ends, and the locks end soon after it.
        if let (true, Ok(runtime)) = (tables || names, runtime) {
            runtime.spawn(async move {
                if tables {
                    let _ = db.unlock_tables().await;
                }
                if names {
                    let _ = db.unlock_names().await;
                }
            });
        }
    }

    fn named(&self, t: &TableName) -> Result<(String, String)> {
        Ok((self.schema_of(t)?, t.name.o().as_str().into_owned()))
    }

    /// Whether a statement may change definitions in spite of the locks of the session.
    pub(crate) fn check_locks(&self, s: &Stmt) -> Result<()> {
        if self.vars.locked.is_empty() {
            return Ok(());
        }
        let may = |t: &TableName| {
            let (schema, name) = self.named(t)?;
            self.vars.may_alter(&schema, &name)
        };
        match s {
            Stmt::CreateTable(x) => match &x.table {
                Some(t) if x.temporary_keyword == TemporaryKeyword::default() => {
                    let (schema, name) = self.named(t)?;
                    match self.vars.lock_of(&schema, &name) {
                        // It tells that there is such a table.
                        Some(_) => Ok(()),
                        None => Err(not_locked(&name)),
                    }
                }
                _ => Ok(()),
            },
            Stmt::DropTable(x) if !x.is_view => x.tables.iter().try_for_each(may),
            Stmt::TruncateTable(x) => may(&x.table),
            Stmt::RenameTable(x) => {
                let old = x.table_to_tables.iter().map(|t| &*t.old_table);
                let mut made = HashSet::new();
                for (t, all) in old.zip(&x.table_to_tables) {
                    if !made.contains(&self.named(t)?) {
                        may(t)?;
                    }
                    made.insert(self.named(&all.new_table)?);
                }
                Ok(())
            }
            Stmt::CreateIndex(x) => may(&x.table),
            Stmt::DropIndex(x) => may(&x.table),
            Stmt::AlterTable(x) => may(&x.table),
            _ => Err(error(1192, ACTIVE)),
        }
    }

    /// Has the locks follow what a statement has done with the tables.
    pub(crate) fn has_defined(&mut self, s: &Stmt) -> Result<()> {
        if self.vars.locked.is_empty() {
            return Ok(());
        }
        match s {
            Stmt::DropTable(x) => {
                for t in &x.tables {
                    let (schema, name) = self.named(t)?;
                    let locked = &mut self.vars.locked;
                    locked.retain(|l| l.schema != schema || l.name != name);
                }
            }
            Stmt::RenameTable(x) => {
                for t in &x.table_to_tables {
                    let (old, new) = (self.named(&t.old_table)?, self.named(&t.new_table)?);
                    for l in &mut self.vars.locked {
                        if (&l.schema, &l.name) == (&old.0, &old.1) {
                            l.alias = new.1.clone();
                            (l.schema, l.name) = new.clone();
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
