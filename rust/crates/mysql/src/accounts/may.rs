//! The privileges that definitions and other commands need. Queries and changes of rows check
//! theirs when their names are looked up.

use crate::session::Session;
use fundb_engine::Result;
use fundb_parser::{
    AlterTableSpec, AlterTableStmt, AlterTableType, Constraint, FlushStmtType, Stmt, TableName,
    TemporaryKeyword,
};
use fundb_store::accounts::privilege as p;

/// Whether an ALTER turns a table into a partition.
fn converts(x: &AlterTableSpec) -> bool {
    x.tp == AlterTableType::AddPartitions && x.new_table.is_some()
}

/// What ALTER TABLE needs for the table itself.
fn for_alter(x: &AlterTableStmt) -> u64 {
    const MOVES: u64 = p::ALTER | p::DROP | p::INSERT | p::CREATE;
    let of = |s: &AlterTableSpec| match s.tp {
        AlterTableType::CheckPartitions => Some(p::SELECT),
        AlterTableType::OptimizePartition | AlterTableType::RepairPartition => {
            Some(p::SELECT | p::INSERT)
        }
        AlterTableType::TruncatePartition => Some(p::DROP),
        AlterTableType::DropPartition => Some(p::ALTER | p::DROP),
        AlterTableType::ExchangePartition => Some(MOVES),
        _ => converts(s).then_some(MOVES),
    };
    x.specs.iter().find_map(of).unwrap_or(p::ALTER)
}

impl Session {
    /// Goes by the privileges of now.
    pub(crate) async fn learn_rights(&mut self) -> Result<()> {
        if !self.vars.access.is_fixed() {
            let c = self.server.db.catalog().await?;
            self.vars.follow(&c);
        }
        Ok(())
    }

    fn needs(&self, t: &TableName, set: u64) -> Result<()> {
        let (schema, name) = (self.schema_of(t)?, t.name.o().as_str());
        self.vars.access.rights().need_table(set, &schema, &name)
    }

    fn refers<'c>(&self, all: impl IntoIterator<Item = &'c Constraint>) -> Result<()> {
        let mut all = all.into_iter().filter_map(|c| c.refer.as_ref());
        all.try_for_each(|r| self.needs(&r.table, p::REFERENCES))
    }

    /// Fails if the session may not change definitions like this.
    pub(crate) fn may_define(&self, s: &Stmt) -> Result<()> {
        let rights = self.vars.access.rights();
        if rights.all {
            return Ok(());
        }
        let here = |given: &str| match (given, &self.schema) {
            ("", Some(s)) => s.to_string(),
            _ => given.to_string(),
        };
        match s {
            Stmt::CreateDatabase(x) => rights.need_schema(p::CREATE, &x.name.o().as_str()),
            Stmt::DropDatabase(x) => rights.need_schema(p::DROP, &x.name.o().as_str()),
            Stmt::AlterDatabase(x) => rights.need_schema(p::ALTER, &here(&x.name.o().as_str())),
            Stmt::CreateSequence(x) => self.needs(&x.name, p::CREATE),
            Stmt::AlterSequence(x) => self.needs(&x.name, p::ALTER),
            Stmt::DropSequence(x) => x.sequences.iter().try_for_each(|t| self.needs(t, p::DROP)),
            Stmt::CreateTable(x) => {
                let Some(t) = &x.table else { return Ok(()) };
                if x.temporary_keyword != TemporaryKeyword::None {
                    rights.need_schema(p::CREATE_TEMPORARY, &self.schema_of(t)?)?;
                } else if x.select.is_some() {
                    self.needs(t, p::CREATE | p::INSERT)?;
                } else {
                    self.needs(t, p::CREATE)?;
                }
                if let Some(like) = &x.refer_table {
                    self.needs(like, p::SELECT)?;
                }
                let own = x.cols.iter().flat_map(|c| &c.options);
                for r in own.filter_map(|o| o.refer.as_ref()) {
                    self.needs(&r.table, p::REFERENCES)?;
                }
                self.refers(&x.constraints)
            }
            Stmt::DropTable(x) if x.temporary_keyword != TemporaryKeyword::None => Ok(()),
            Stmt::DropTable(x) => x.tables.iter().try_for_each(|t| self.needs(t, p::DROP)),
            Stmt::CreateView(x) => {
                let replaces = if x.or_replace { p::DROP } else { 0 };
                self.needs(&x.view_name, p::CREATE_VIEW | replaces)
            }
            Stmt::CreateIndex(x) => self.needs(&x.table, p::INDEX),
            Stmt::DropIndex(x) => self.needs(&x.table, p::INDEX),
            Stmt::TruncateTable(x) if crate::listing::is_measured(&self.schema_of(&x.table)?) => {
                rights.need_global("RELOAD", p::RELOAD, None)
            }
            Stmt::TruncateTable(x) => self.needs(&x.table, p::DROP),
            Stmt::AnalyzeTable(x) => {
                let set = p::SELECT | p::INSERT;
                x.table_names.iter().try_for_each(|t| self.needs(t, set))
            }
            Stmt::AlterTable(x) => {
                let set = for_alter(x);
                self.needs(&x.table, set)?;
                for s in &x.specs {
                    match (&s.new_table, s.tp) {
                        (Some(t), AlterTableType::RenameTable) => {
                            self.needs(&x.table, p::DROP)?;
                            self.needs(t, p::CREATE | p::INSERT)?;
                        }
                        (Some(t), _) => self.needs(t, set)?,
                        _ => {}
                    }
                    let one = s.constraint.as_deref();
                    self.refers(one.into_iter().chain(&s.new_constraints))?;
                }
                Ok(())
            }
            Stmt::RenameTable(x) => x.table_to_tables.iter().try_for_each(|r| {
                self.needs(&r.old_table, p::ALTER | p::DROP)?;
                self.needs(&r.new_table, p::CREATE | p::INSERT)
            }),
            Stmt::Flush(x) => {
                let (names, own) = match x.tp {
                    FlushStmtType::Privileges => ("RELOAD or FLUSH_PRIVILEGES", "FLUSH_PRIVILEGES"),
                    FlushStmtType::Status => ("RELOAD or FLUSH_STATUS", "FLUSH_STATUS"),
                    _ => ("RELOAD or FLUSH_TABLES", "FLUSH_TABLES"),
                };
                rights.need_global(names, p::RELOAD, Some(own))
            }
            _ => rights.need_global("SUPER", p::SUPER, None),
        }
    }
}
