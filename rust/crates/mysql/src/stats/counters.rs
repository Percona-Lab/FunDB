//! The status variables that count something.
//!
//! Names of MySQL mean the same as there. Those with Fundb are FunDB's own: statements that failed
//! with a conflict (error 1213) or while they waited for a lock (1205), and those that ran again
//! by themselves after a conflict.

use fundb_parser::Stmt;

macro_rules! counters {
    ($($name:ident,)*) => {
        #[expect(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Counter {
            $($name),*
        }

        impl Counter {
            /// The names, in alphabetical order.
            pub const NAMES: &'static [&'static str] = &[$(stringify!($name)),*];
        }

        pub const COUNTERS: usize = Counter::NAMES.len();
    };
}

counters! {
    Com_alter_db,
    Com_alter_event,
    Com_alter_function,
    Com_alter_procedure,
    Com_alter_table,
    Com_alter_user,
    Com_analyze,
    Com_begin,
    Com_call_procedure,
    Com_change_db,
    Com_check,
    Com_commit,
    Com_create_db,
    Com_create_event,
    Com_create_function,
    Com_create_index,
    Com_create_procedure,
    Com_create_role,
    Com_create_table,
    Com_create_trigger,
    Com_create_user,
    Com_create_view,
    Com_dealloc_sql,
    Com_delete,
    Com_delete_multi,
    Com_do,
    Com_drop_db,
    Com_drop_event,
    Com_drop_function,
    Com_drop_index,
    Com_drop_procedure,
    Com_drop_role,
    Com_drop_table,
    Com_drop_trigger,
    Com_drop_user,
    Com_drop_view,
    Com_execute_sql,
    Com_explain_other,
    Com_flush,
    Com_get_diagnostics,
    Com_grant,
    Com_insert,
    Com_insert_select,
    Com_kill,
    Com_load,
    Com_lock_tables,
    Com_optimize,
    Com_prepare_sql,
    Com_release_savepoint,
    Com_rename_table,
    Com_repair,
    Com_replace,
    Com_replace_select,
    Com_resignal,
    Com_revoke,
    Com_rollback,
    Com_rollback_to_savepoint,
    Com_savepoint,
    Com_select,
    Com_set_option,
    Com_signal,
    Com_stmt_execute,
    Com_stmt_prepare,
    Com_truncate,
    Com_unlock_tables,
    Com_update,
    Com_update_multi,
    Com_xa_commit,
    Com_xa_end,
    Com_xa_prepare,
    Com_xa_recover,
    Com_xa_rollback,
    Com_xa_start,
    Connections,
    Fundb_conflicts,
    Fundb_event_errors,
    Fundb_events,
    Fundb_fast_loads,
    Fundb_lock_timeouts,
    Fundb_retries,
    Queries,
    Questions,
    Slow_queries,
}

/// What counts statements of this kind.
pub fn command_of(s: &Stmt) -> Option<Counter> {
    use Counter::*;
    Some(match s {
        Stmt::Select(_) | Stmt::SetOpr(_) => Com_select,
        Stmt::Insert(x) => match (x.is_replace, x.select.is_some()) {
            (false, false) => Com_insert,
            (false, true) => Com_insert_select,
            (true, false) => Com_replace,
            (true, true) => Com_replace_select,
        },
        Stmt::Update(x) if x.multiple_table => Com_update_multi,
        Stmt::Update(_) => Com_update,
        Stmt::Delete(x) if x.is_multi_table => Com_delete_multi,
        Stmt::Delete(_) => Com_delete,
        Stmt::LoadData(_) => Com_load,
        Stmt::Begin(_) => Com_begin,
        Stmt::Commit(_) => Com_commit,
        Stmt::Rollback(x) if !x.savepoint_name.is_empty() => Com_rollback_to_savepoint,
        Stmt::Rollback(_) => Com_rollback,
        Stmt::Savepoint(_) => Com_savepoint,
        Stmt::ReleaseSavepoint(_) => Com_release_savepoint,
        Stmt::Call(_) => Com_call_procedure,
        Stmt::Set(_) => Com_set_option,
        Stmt::Use(_) => Com_change_db,
        Stmt::Prepare(_) => Com_prepare_sql,
        Stmt::Execute(_) => Com_execute_sql,
        Stmt::Deallocate(_) => Com_dealloc_sql,
        Stmt::Explain(_) | Stmt::ExplainFor(_) => Com_explain_other,
        Stmt::Do(_) => Com_do,
        Stmt::Kill(_) => Com_kill,
        Stmt::Flush(_) => Com_flush,
        Stmt::LockTables(_) => Com_lock_tables,
        Stmt::UnlockTables(_) => Com_unlock_tables,
        Stmt::AnalyzeTable(_) => Com_analyze,
        Stmt::OptimizeTable(_) => Com_optimize,
        Stmt::RepairTable(_) => Com_repair,
        Stmt::CreateTable(_) => Com_create_table,
        Stmt::AlterTable(_) => Com_alter_table,
        Stmt::DropTable(x) if x.is_view => Com_drop_view,
        Stmt::DropTable(_) => Com_drop_table,
        Stmt::RenameTable(_) => Com_rename_table,
        Stmt::TruncateTable(_) => Com_truncate,
        Stmt::CreateIndex(_) => Com_create_index,
        Stmt::DropIndex(_) => Com_drop_index,
        Stmt::CreateDatabase(_) => Com_create_db,
        Stmt::AlterDatabase(_) => Com_alter_db,
        Stmt::DropDatabase(_) => Com_drop_db,
        Stmt::CreateView(_) => Com_create_view,
        Stmt::CreateUser(x) if x.is_create_role => Com_create_role,
        Stmt::CreateUser(_) => Com_create_user,
        Stmt::AlterUser(_) => Com_alter_user,
        Stmt::DropUser(x) if x.is_drop_role => Com_drop_role,
        Stmt::DropUser(_) => Com_drop_user,
        Stmt::Grant(_) | Stmt::GrantRole(_) => Com_grant,
        Stmt::Revoke(_) | Stmt::RevokeRole(_) => Com_revoke,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_in_order() {
        assert!(Counter::NAMES.is_sorted());
        assert_eq!(Counter::NAMES[Counter::Questions as usize], "Questions");
    }
}
