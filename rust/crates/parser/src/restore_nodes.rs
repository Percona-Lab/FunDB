// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

#![allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_assignments,
    unused_parens,
    unused_braces,
    unreachable_code,
    unused_imports,
    clippy::pedantic
)]

use crate::base::*;
use crate::help::*;
use crate::hint::FromHint;
use crate::parse::nn;
use crate::restore::*;
use crate::types::*;
use crate::*;

impl ColumnDef {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        const NOT_ALLOWED: &[(ColumnOptionType, &str)] = &[
            (ColumnOptionType::AutoIncrement, "AUTO_INCREMENT"),
            (ColumnOptionType::OnUpdate, "ON UPDATE"),
            (ColumnOptionType::DefaultValue, "DEFAULT"),
        ];
        if self
            .options
            .iter()
            .any(|o| o.tp == ColumnOptionType::Generated)
            && let Some(x) = self
                .options
                .iter()
                .rev()
                .find_map(|o| NOT_ALLOWED.iter().find(|x| x.0 == o.tp))
        {
            return Err(errs::AST_ERR_WRONG_USAGE
                .with(&[Arg::S(x.1.as_bytes()), Arg::S(b"generated column")]));
        }
        Ok(())
    }
}

impl PartitionOptions {
    pub(crate) fn validate(&mut self) -> Result<(), Error> {
        let n = self.definitions.len() as u64;
        // When both the list and the number are given, they must match.
        if self.partition_method.num != 0 && n != 0 && self.partition_method.num != n {
            return Err(errs::AST_ERR_PARTITION_WRONG_NO_PART.plain());
        }
        if let [first, rest @ ..] = &self.definitions[..] {
            self.partition_method.num = n;
            let subs = first.sub.len();
            if rest.iter().any(|d| d.sub.len() != subs) {
                return Err(errs::AST_ERR_PARTITION_WRONG_NO_SUBPART.plain());
            }
            if let Some(s) = &mut self.sub {
                if s.num != 0 && subs != 0 && s.num != subs as u64 {
                    return Err(errs::AST_ERR_PARTITION_WRONG_NO_SUBPART.plain());
                }
                if subs != 0 {
                    s.num = subs as u64;
                }
            } else if subs != 0 {
                return Err(errs::AST_ERR_SUBPARTITION.plain());
            }
        }
        match self.partition_method.tp {
            PartitionType::Hash | PartitionType::Key if self.partition_method.num == 0 => {
                self.partition_method.num = 1
            }
            PartitionType::Range | PartitionType::List
                if self.partition_method.interval.is_none() && n == 0 =>
            {
                return Err(errs::AST_ERR_PARTITIONS_MUST_BE_DEFINED
                    .with(&[Arg::S(self.partition_method.tp.as_text().as_bytes())]));
            }
            PartitionType::SystemTime if n < 2 => {
                return Err(errs::AST_ERR_SYSTEM_VERSIONING_WRONG_PARTITIONS.plain());
            }
            _ => {}
        }
        let columns = self.partition_method.column_names.len() as i64;
        self.definitions
            .iter()
            .try_for_each(|d| d.clause.validate(self.partition_method.tp, columns))
    }
}

impl TimeUnitType {
    /// The unit in nanoseconds.
    pub(crate) fn duration(self) -> Result<i64, Error> {
        const SECOND: i64 = 1_000_000_000;
        let why = match self {
            Self::Microsecond => return Ok(1000),
            Self::Second => return Ok(SECOND),
            Self::Minute => return Ok(60 * SECOND),
            Self::Hour => return Ok(3600 * SECOND),
            Self::Day => return Ok(24 * 3600 * SECOND),
            Self::Week => return Ok(7 * 24 * 3600 * SECOND),
            Self::Month | Self::Quarter | Self::Year => {
                "%s is not a constant time interval and cannot be used here"
            }
            _ => "%s is a composite time unit and is not supported yet",
        };
        Err(Error::plain(format_go(
            why,
            &[Arg::S(self.as_text().as_bytes())],
        )))
    }
}

impl FullTextParserSpec {
    pub fn validate_params(&self) -> Str {
        {
            let tag = self.parser_type;
            if tag == FullTextParserType::Invalid {
                return Str::new();
            } else if tag == FullTextParserType::NgramV1 {
                if self.path_hierarchy.is_some() {
                    return Str::from_static(
                        "fulltext parser NGRAM does not support PATH_HIERARCHY parameters",
                    );
                }
            } else if tag == FullTextParserType::PathHierarchyV1 {
                if self.ngram.is_some() {
                    return Str::from_static(
                        "fulltext parser PATH_HIERARCHY does not support NGRAM parameters",
                    );
                }
            } else if tag == FullTextParserType::StandardV1
                || tag == FullTextParserType::MultilingualV1
                || tag == FullTextParserType::ExactV1
            {
                if self.ngram.is_some() || self.path_hierarchy.is_some() {
                    return concat(&[
                        bytes(
                            &(concat(&[
                                bytes("fulltext parser "),
                                bytes(&self.parser_type.sql_name()),
                            ])),
                        ),
                        bytes(" does not support parameters"),
                    ]);
                }
            }
        }
        return Str::new();
    }
}

impl FullTextParserType {
    pub fn sql_name(self) -> &'static str {
        {
            if self == FullTextParserType::StandardV1 {
                return "STANDARD";
            } else if self == FullTextParserType::MultilingualV1 {
                return "MULTILINGUAL";
            } else if self == FullTextParserType::NgramV1 {
                return "NGRAM";
            } else if self == FullTextParserType::ExactV1 {
                return "EXACT";
            } else if self == FullTextParserType::PathHierarchyV1 {
                return "PATH_HIERARCHY";
            } else {
                return "INVALID";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl AddQueryWatchStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("QUERY WATCH ADD");
        for (i, option) in self.query_watch_option_list.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl AdminStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut restore_tables = |ctx: &mut RestoreCtx| -> Result<(), Error> {
            for (i, v) in self.tables.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                v.restore(ctx)?;
            }
            Ok(())
        };
        let mut restore_job_ids = |ctx: &mut RestoreCtx| {
            for (i, &v) in self.job_ids.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_plain(&format_go("%d", &[Arg::I((v) as i64)]));
            }
        };
        ctx.write_key_word("ADMIN ");
        {
            let tag = self.tp;
            if tag == AdminStmtType::ShowDDL {
                ctx.write_key_word("SHOW DDL");
            } else if tag == AdminStmtType::ShowDDLJobs {
                ctx.write_key_word("SHOW DDL JOBS");
                if self.job_number != 0 {
                    ctx.write_plain(&format_go(" %d", &[Arg::I((self.job_number) as i64)]));
                }
                if self.where_.is_some() {
                    ctx.write_key_word(" WHERE ");
                    nn!(self.where_.as_ref()).restore(ctx)?;
                }
            } else if tag == AdminStmtType::ShowNextRowID {
                ctx.write_key_word("SHOW ");
                restore_tables(ctx)?;
                ctx.write_key_word(" NEXT_ROW_ID");
            } else if tag == AdminStmtType::CheckTable {
                ctx.write_key_word("CHECK TABLE ");
                restore_tables(ctx)?;
            } else if tag == AdminStmtType::CheckIndex {
                ctx.write_key_word("CHECK INDEX ");
                restore_tables(ctx)?;
                ctx.write_plain(&format_go(" %s", &[Arg::S(bytes(&self.index))]));
            } else if tag == AdminStmtType::RecoverIndex {
                ctx.write_key_word("RECOVER INDEX ");
                restore_tables(ctx)?;
                ctx.write_plain(&format_go(" %s", &[Arg::S(bytes(&self.index))]));
            } else if tag == AdminStmtType::CleanupIndex {
                ctx.write_key_word("CLEANUP INDEX ");
                restore_tables(ctx)?;
                ctx.write_plain(&format_go(" %s", &[Arg::S(bytes(&self.index))]));
            } else if tag == AdminStmtType::CheckIndexRange {
                ctx.write_key_word("CHECK INDEX ");
                restore_tables(ctx)?;
                ctx.write_plain(&format_go(" %s", &[Arg::S(bytes(&self.index))]));
                if !self.handle_ranges.is_empty() {
                    ctx.write_plain(" ");
                    for (i, v) in self.handle_ranges.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        ctx.write_plain(&format_go(
                            "(%d,%d)",
                            &[Arg::I((v.begin) as i64), Arg::I((v.end) as i64)],
                        ));
                    }
                }
            } else if tag == AdminStmtType::ChecksumTable {
                ctx.write_key_word("CHECKSUM TABLE ");
                restore_tables(ctx)?;
            } else if tag == AdminStmtType::CancelDDLJobs {
                ctx.write_key_word("CANCEL DDL JOBS ");
                restore_job_ids(ctx);
            } else if tag == AdminStmtType::PauseDDLJobs {
                ctx.write_key_word("PAUSE DDL JOBS ");
                restore_job_ids(ctx);
            } else if tag == AdminStmtType::ResumeDDLJobs {
                ctx.write_key_word("RESUME DDL JOBS ");
                restore_job_ids(ctx);
            } else if tag == AdminStmtType::ShowDDLJobQueries {
                ctx.write_key_word("SHOW DDL JOB QUERIES ");
                restore_job_ids(ctx);
            } else if tag == AdminStmtType::ShowDDLJobQueriesWithRange {
                ctx.write_key_word("SHOW DDL JOB QUERIES LIMIT ");
                ctx.write_plain(&format_go(
                    "%d, %d",
                    &[
                        Arg::U((self.limit_simple.offset) as u64),
                        Arg::U((self.limit_simple.count) as u64),
                    ],
                ));
            } else if tag == AdminStmtType::ShowSlow {
                ctx.write_key_word("SHOW SLOW ");
                nn!(self.show_slow.as_ref()).restore(ctx)?;
            } else if tag == AdminStmtType::ReloadExprPushdownBlacklist {
                ctx.write_key_word("RELOAD EXPR_PUSHDOWN_BLACKLIST");
            } else if tag == AdminStmtType::ReloadOptRuleBlacklist {
                ctx.write_key_word("RELOAD OPT_RULE_BLACKLIST");
            } else if tag == AdminStmtType::PluginEnable {
                ctx.write_key_word("PLUGINS ENABLE");
                for (i, v) in self.plugins.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    ctx.write_plain(v);
                }
            } else if tag == AdminStmtType::PluginDisable {
                ctx.write_key_word("PLUGINS DISABLE");
                for (i, v) in self.plugins.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    ctx.write_plain(v);
                }
            } else if tag == AdminStmtType::FlushBindings {
                ctx.write_key_word("FLUSH BINDINGS");
            } else if tag == AdminStmtType::CaptureBindings {
                ctx.write_key_word("CAPTURE BINDINGS");
            } else if tag == AdminStmtType::EvolveBindings {
                ctx.write_key_word("EVOLVE BINDINGS");
            } else if tag == AdminStmtType::ReloadBindings {
                ctx.write_key_word("RELOAD BINDINGS");
            } else if tag == AdminStmtType::ReloadClusterBindings {
                ctx.write_key_word("RELOAD CLUSTER BINDINGS");
            } else if tag == AdminStmtType::ReloadStatistics {
                ctx.write_key_word("RELOAD STATS_EXTENDED");
            } else if tag == AdminStmtType::FlushPlanCache {
                if self.statement_scope == StatementScope::Session {
                    ctx.write_key_word("FLUSH SESSION PLAN_CACHE");
                } else if self.statement_scope == StatementScope::Instance {
                    ctx.write_key_word("FLUSH INSTANCE PLAN_CACHE");
                } else if self.statement_scope == StatementScope::Global {
                    ctx.write_key_word("FLUSH GLOBAL PLAN_CACHE");
                }
            } else if tag == AdminStmtType::SetBDRRole {
                {
                    let tag = self.bdr_role;
                    if tag == BDRRole::Primary {
                        ctx.write_key_word("SET BDR ROLE PRIMARY");
                    } else if tag == BDRRole::Secondary {
                        ctx.write_key_word("SET BDR ROLE SECONDARY");
                    } else {
                        return Err(Error::plain("Unsupported BDR role"));
                    }
                }
            } else if tag == AdminStmtType::ShowBDRRole {
                ctx.write_key_word("SHOW BDR ROLE");
            } else if tag == AdminStmtType::UnsetBDRRole {
                ctx.write_key_word("UNSET BDR ROLE");
            } else if tag == AdminStmtType::AlterDDLJob {
                ctx.write_key_word("ALTER DDL JOBS ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.job_number) as i64)]));
                for (i, option) in self.alter_job_options.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_plain(" ");
                    option.restore(ctx)?;
                }
            } else if tag == AdminStmtType::WorkloadRepoCreate {
                ctx.write_key_word("CREATE WORKLOAD SNAPSHOT");
            } else {
                return Err(Error::plain("Unsupported AdminStmt type"));
            }
        }
        Ok(())
    }
}

impl AggregateFuncExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.f);
        ctx.write_plain("(");
        if self.distinct {
            ctx.write_key_word("DISTINCT ");
        }
        {
            let tag = &to_lower(&self.f);
            if same(tag, "group_concat") || same(tag, "json_arrayagg") && self.args.len() == 2 {
                for i in 0..(self.args.len() as i64 - 1) {
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    nn!(item(&self.args, i)).restore(ctx)?;
                }
                if self.order.is_some() {
                    ctx.write_plain(" ");
                    nn!(self.order.as_ref()).restore(ctx)?;
                }
                ctx.write_key_word(" SEPARATOR ");
                let old_flags = ctx.flags;
                ctx.flags |= RestoreFlags::RESTORE_STRING_WITHOUT_CHARSET;
                nn!(self.args.last()).restore(ctx)?;
                ctx.flags = old_flags;
            } else {
                for (i, argv) in self.args.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    argv.restore(ctx)?;
                }
            }
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl AlterDatabaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_skip_placement_rule_for_restore_flag() && self.is_all_placement_options() {
            return Ok(());
        }
        if self.is_all_placement_options() && ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "placement", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("ALTER DATABASE");
        if !self.alter_default_database {
            ctx.write_plain(" ");
            ctx.write_name(self.name.o());
        }
        for (i, option) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterInstanceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER INSTANCE");
        if self.reload_tls {
            ctx.write_key_word(" RELOAD TLS");
        }
        if self.no_rollback_on_error {
            ctx.write_key_word(" NO ROLLBACK ON ERROR");
        }
        Ok(())
    }
}

impl AlterJobOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            ctx.write_plain(&(concat(&[bytes(&self.name), bytes(" = ")])));
            self.value.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterMaterializedViewAction {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == AlterMaterializedViewActionType::Comment {
                ctx.write_key_word("COMMENT ");
                ctx.write_plain("= ");
                ctx.write_string(&self.comment);
            } else if tag == AlterMaterializedViewActionType::Refresh {
                ctx.write_key_word("REFRESH");
                if self.refresh.is_some() {
                    if nn!(self.refresh.as_ref()).start_with.is_some() {
                        ctx.write_key_word(" START WITH ");
                        nn!(nn!(self.refresh.as_ref()).start_with.as_ref()).restore(ctx)?;
                    }
                    if nn!(self.refresh.as_ref()).next.is_some() {
                        ctx.write_key_word(" NEXT ");
                        nn!(nn!(self.refresh.as_ref()).next.as_ref()).restore(ctx)?;
                    }
                }
            } else if tag == AlterMaterializedViewActionType::Attributes {
                ctx.write_key_word("ATTRIBUTES ");
                ctx.write_plain("= ");
                ctx.write_string(&self.attributes);
            }
        }
        Ok(())
    }
}

impl AlterMaterializedViewLogAction {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == AlterMaterializedViewLogActionType::Purge {
                if self.purge.is_some() {
                    return nn!(self.purge.as_ref()).restore(ctx);
                }
            } else if tag == AlterMaterializedViewLogActionType::AddColumn {
                ctx.write_key_word("ADD COLUMN (");
                for (i, col) in self.cols.iter().enumerate() {
                    let i = i as i64;
                    if i > 0 {
                        ctx.write_plain(", ");
                    }
                    ctx.write_name(col.o());
                }
                ctx.write_plain(")");
            }
        }
        Ok(())
    }
}

impl AlterMaterializedViewLogStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER MATERIALIZED VIEW LOG ON ");
        self.table.restore(ctx)?;
        ctx.write_plain(" ");
        for (i, action) in self.actions.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            action.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterMaterializedViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER MATERIALIZED VIEW ");
        self.view_name.restore(ctx)?;
        ctx.write_plain(" ");
        for (i, action) in self.actions.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            action.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterOrderItem {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.column.restore(ctx)?;
        if self.desc {
            ctx.write_key_word(" DESC");
        }
        Ok(())
    }
}

impl AlterPlacementPolicyStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_skip_placement_rule_for_restore_flag() {
            return Ok(());
        }
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "placement", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("ALTER PLACEMENT POLICY ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.policy_name.o());
        for (i, option) in self.placement_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterRangeStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER RANGE ");
        ctx.write_name(self.range_name.o());
        ctx.write_plain(" ");
        self.placement_option.restore(ctx)?;
        Ok(())
    }
}

impl AlterResourceGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "resource_group", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("ALTER RESOURCE GROUP ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.resource_group_name.o());
        for (i, option) in self.resource_group_option_list.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(",");
            }
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterSequenceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER SEQUENCE ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        self.name.restore(ctx)?;
        for (i, option) in self.seq_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterTableSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_all_placement_rule() && ctx.flags.has_skip_placement_rule_for_restore_flag() {
            return Ok(());
        }
        'sw: {
            let tag = self.tp;
            if tag == AlterTableType::SetTiFlashReplica {
                ctx.write_key_word("SET TIFLASH REPLICA ");
                ctx.write_plain(&format_go(
                    "%d",
                    &[Arg::U((nn!(self.ti_flash_replica.as_ref()).count) as u64)],
                ));
                if nn!(self.ti_flash_replica.as_ref()).labels.len() == 0 {
                    break 'sw;
                }
                ctx.write_key_word(" LOCATION LABELS ");
                for (i, v) in nn!(self.ti_flash_replica.as_ref())
                    .labels
                    .iter()
                    .enumerate()
                {
                    let i = i as i64;
                    if i > 0 {
                        ctx.write_plain(", ");
                    }
                    ctx.write_string(v);
                }
            } else if tag == AlterTableType::AddStatistics {
                ctx.write_key_word("ADD STATS_EXTENDED ");
                if self.if_not_exists {
                    ctx.write_key_word("IF NOT EXISTS ");
                }
                ctx.write_name(&nn!(self.statistics.as_ref()).stats_name);
                {
                    let tag = nn!(self.statistics.as_ref()).stats_type;
                    if tag == 0 {
                        ctx.write_key_word(" CARDINALITY(");
                    } else if tag == 1 {
                        ctx.write_key_word(" DEPENDENCY(");
                    } else if tag == 2 {
                        ctx.write_key_word(" CORRELATION(");
                    }
                }
                for (i, col) in nn!(self.statistics.as_ref()).columns.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    col.restore(ctx)?;
                }
                ctx.write_plain(")");
            } else if tag == AlterTableType::DropStatistics {
                ctx.write_key_word("DROP STATS_EXTENDED ");
                if self.if_exists {
                    ctx.write_key_word("IF EXISTS ");
                }
                ctx.write_name(&nn!(self.statistics.as_ref()).stats_name);
            } else if tag == AlterTableType::AddMaskingPolicy {
                ctx.write_key_word("ADD MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
                ctx.write_plain(" ON (");
                nn!(self.masking_policy_column.as_ref()).restore(ctx)?;
                ctx.write_plain(") ");
                ctx.write_key_word("AS ");
                nn!(self.masking_policy_expr.as_ref()).restore(ctx)?;
                if self.masking_policy_restrict_ops != MaskingPolicyRestrictOps(0) {
                    ctx.write_plain(" ");
                    restore_masking_policy_restrict_on(
                        ctx,
                        self.masking_policy_restrict_ops,
                        false,
                    );
                }
                if self.masking_policy_state.explicit {
                    ctx.write_plain(" ");
                    if self.masking_policy_state.enabled {
                        ctx.write_key_word("ENABLE");
                    } else {
                        ctx.write_key_word("DISABLE");
                    }
                }
            } else if tag == AlterTableType::EnableMaskingPolicy {
                ctx.write_key_word("ENABLE MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
            } else if tag == AlterTableType::DisableMaskingPolicy {
                ctx.write_key_word("DISABLE MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
            } else if tag == AlterTableType::DropMaskingPolicy {
                ctx.write_key_word("DROP MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
            } else if tag == AlterTableType::ModifyMaskingPolicyExpression {
                ctx.write_key_word("MODIFY MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
                ctx.write_key_word(" SET EXPRESSION = ");
                nn!(self.masking_policy_expr.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::ModifyMaskingPolicyRestrictOn {
                ctx.write_key_word("MODIFY MASKING POLICY ");
                ctx.write_name(self.masking_policy_name.o());
                ctx.write_key_word(" SET ");
                restore_masking_policy_restrict_on(ctx, self.masking_policy_restrict_ops, true);
            } else if tag == AlterTableType::Option {
                {
                    if self.options.len() == 2
                        && nn!(item(&self.options, 0)).tp == TableOptionType::Charset
                        && nn!(item(&self.options, 1)).tp == TableOptionType::Collate
                    {
                        if nn!(item(&self.options, 0)).uint_value == 1 {
                            ctx.write_key_word("CONVERT TO ");
                        }
                        ctx.write_key_word("CHARACTER SET ");
                        if nn!(item(&self.options, 0)).default {
                            ctx.write_key_word("DEFAULT");
                        } else {
                            ctx.write_key_word(&nn!(item(&self.options, 0)).str_value);
                        }
                        ctx.write_key_word(" COLLATE ");
                        ctx.write_key_word(&nn!(item(&self.options, 1)).str_value);
                    } else if nn!(item(&self.options, 0)).tp == TableOptionType::Charset
                        && nn!(item(&self.options, 0)).default
                    {
                        if nn!(item(&self.options, 0)).uint_value == 1 {
                            ctx.write_key_word("CONVERT TO ");
                        }
                        ctx.write_key_word("CHARACTER SET DEFAULT");
                    } else {
                        for (i, opt) in self.options.iter().enumerate() {
                            let i = i as i64;
                            if i != 0 {
                                ctx.write_plain(" ");
                            }
                            opt.restore(ctx)?;
                        }
                    }
                }
            } else if tag == AlterTableType::AddColumns {
                ctx.write_key_word("ADD COLUMN ");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", "IF NOT EXISTS ");
                }
                if self.position.is_some() && self.new_columns.len() == 1 {
                    nn!(item(&self.new_columns, 0)).restore(ctx)?;
                    if nn!(self.position.as_ref()).tp != ColumnPositionType::None {
                        ctx.write_plain(" ");
                    }
                    nn!(self.position.as_ref()).restore(ctx)?;
                } else {
                    let mut len_cols = (self.new_columns.len() as i64);
                    ctx.write_plain("(");
                    for (i, col) in self.new_columns.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        col.restore(ctx)?;
                    }
                    for (i, constraint) in self.new_constraints.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 || len_cols >= 1 {
                            ctx.write_plain(", ");
                        }
                        constraint.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                }
            } else if tag == AlterTableType::AddConstraint {
                ctx.write_key_word("ADD ");
                nn!(self.constraint.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::DropColumn {
                ctx.write_key_word("DROP COLUMN ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                nn!(self.old_column_name.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::DropPrimaryKey {
                ctx.write_key_word("DROP PRIMARY KEY");
            } else if tag == AlterTableType::DropIndex {
                ctx.write_key_word("DROP INDEX ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                ctx.write_name(&self.name);
            } else if tag == AlterTableType::DropForeignKey {
                ctx.write_key_word("DROP FOREIGN KEY ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                ctx.write_name(&self.name);
            } else if tag == AlterTableType::ModifyColumn {
                ctx.write_key_word("MODIFY COLUMN ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                nn!(item(&self.new_columns, 0)).restore(ctx)?;
                if nn!(self.position.as_ref()).tp != ColumnPositionType::None {
                    ctx.write_plain(" ");
                }
                nn!(self.position.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::ChangeColumn {
                ctx.write_key_word("CHANGE COLUMN ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                nn!(self.old_column_name.as_ref()).restore(ctx)?;
                ctx.write_plain(" ");
                nn!(item(&self.new_columns, 0)).restore(ctx)?;
                if nn!(self.position.as_ref()).tp != ColumnPositionType::None {
                    ctx.write_plain(" ");
                }
                nn!(self.position.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::RenameColumn {
                ctx.write_key_word("RENAME COLUMN ");
                nn!(self.old_column_name.as_ref()).restore(ctx)?;
                ctx.write_key_word(" TO ");
                nn!(self.new_column_name.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::RenameTable {
                ctx.write_key_word("RENAME AS ");
                nn!(self.new_table.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::AlterColumn {
                ctx.write_key_word("ALTER COLUMN ");
                nn!(item(&self.new_columns, 0)).restore(ctx)?;
                if nn!(item(&self.new_columns, 0)).options.len() == 1 {
                    ctx.write_key_word("SET DEFAULT ");
                    let expr = nn!(item(&nn!(item(&self.new_columns, 0)).options, 0))
                        .expr
                        .as_ref();
                    if let Some(value_expr) = expr.as_ref().and_then(|x| x.pick::<ValueExpr>()) {
                        value_expr.restore(ctx)?;
                    } else {
                        ctx.write_plain("(");
                        nn!(expr).restore(ctx)?;
                        ctx.write_plain(")");
                    }
                } else {
                    ctx.write_key_word(" DROP DEFAULT");
                }
            } else if tag == AlterTableType::Lock {
                ctx.write_key_word("LOCK ");
                ctx.write_plain("= ");
                ctx.write_key_word(&self.lock_type.as_text());
            } else if tag == AlterTableType::Writeable {
                ctx.write_key_word("READ ");
                if self.writeable {
                    ctx.write_key_word("WRITE");
                } else {
                    ctx.write_key_word("ONLY");
                }
            } else if tag == AlterTableType::OrderByColumns {
                ctx.write_key_word("ORDER BY ");
                for (i, alter_order_item) in self.order_by_list.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    alter_order_item.restore(ctx)?;
                }
            } else if tag == AlterTableType::Algorithm {
                ctx.write_key_word("ALGORITHM ");
                ctx.write_plain("= ");
                ctx.write_key_word(&self.algorithm.as_text());
            } else if tag == AlterTableType::RenameIndex {
                ctx.write_key_word("RENAME INDEX ");
                ctx.write_name(self.from_key.o());
                ctx.write_key_word(" TO ");
                ctx.write_name(self.to_key.o());
            } else if tag == AlterTableType::Force {
                ctx.write_key_word("FORCE");
                ctx.write_plain(" /* AlterTableForce is not supported */ ");
            } else if tag == AlterTableType::AddPartitions {
                ctx.write_key_word("ADD PARTITION");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", " IF NOT EXISTS");
                }
                if self.no_write_to_binlog {
                    ctx.write_key_word(" NO_WRITE_TO_BINLOG");
                }
                if !self.part_definitions.is_empty() {
                    ctx.write_plain(" (");
                    for (i, def) in self.part_definitions.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        def.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                } else if self.num != 0 {
                    ctx.write_key_word(" PARTITIONS ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.num) as u64)]));
                }
            } else if tag == AlterTableType::DropFirstPartition {
                ctx.write_key_word("FIRST PARTITION LESS THAN (");
                nn!(nn!(self.partition.as_ref()).partition_method.expr.as_ref()).restore(ctx)?;
                ctx.write_key_word(")");
                if self.no_write_to_binlog {
                    ctx.write_key_word(" NO_WRITE_TO_BINLOG");
                }
            } else if tag == AlterTableType::AddLastPartition {
                ctx.write_key_word("LAST PARTITION LESS THAN (");
                nn!(nn!(self.partition.as_ref()).partition_method.expr.as_ref()).restore(ctx)?;
                ctx.write_key_word(")");
                if self.no_write_to_binlog {
                    ctx.write_key_word(" NO_WRITE_TO_BINLOG");
                }
            } else if tag == AlterTableType::PartitionOptions {
                let mut restore_without_special_comment =
                    |ctx: &mut RestoreCtx| -> Result<(), Error> {
                        let mut orig_flags = ctx.flags;
                        ctx.flags &= RestoreFlags(18446744073709543423);
                        ctx.write_key_word("PARTITION ");
                        ctx.write_name(nn!(item(&self.partition_names, 0)).o());
                        ctx.write_plain(" ");
                        for (i, opt) in self.options.iter().enumerate() {
                            let i = i as i64;
                            if i != 0 {
                                ctx.write_plain(" ");
                            }
                            opt.restore(ctx)?;
                        }
                        ctx.flags = orig_flags;
                        Ok(())
                    };
                let mut err = Ok(());
                if ctx.flags.has_tidb_special_comment_flag() {
                    err = ctx
                        .write_with_special_comments("placement", restore_without_special_comment);
                } else {
                    err = restore_without_special_comment(ctx);
                }
                if err.is_err() {
                    return err;
                }
            } else if tag == AlterTableType::PartitionAttributes {
                ctx.write_key_word("PARTITION ");
                ctx.write_name(nn!(item(&self.partition_names, 0)).o());
                ctx.write_plain(" ");
                let spec = self.attributes_spec.as_ref();
                nn!(spec).restore(ctx)?;
            } else if tag == AlterTableType::CoalescePartitions {
                ctx.write_key_word("COALESCE PARTITION ");
                if self.no_write_to_binlog {
                    ctx.write_key_word("NO_WRITE_TO_BINLOG ");
                }
                ctx.write_plain(&format_go("%d", &[Arg::U((self.num) as u64)]));
            } else if tag == AlterTableType::DropPartition {
                ctx.write_key_word("DROP PARTITION ");
                if self.if_exists {
                    ctx.write_key_word_with_special_comments("", "IF EXISTS ");
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::TruncatePartition {
                ctx.write_key_word("TRUNCATE PARTITION ");
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::CheckPartitions {
                ctx.write_key_word("CHECK PARTITION ");
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::OptimizePartition {
                ctx.write_key_word("OPTIMIZE PARTITION ");
                if self.no_write_to_binlog {
                    ctx.write_key_word("NO_WRITE_TO_BINLOG ");
                }
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::RepairPartition {
                ctx.write_key_word("REPAIR PARTITION ");
                if self.no_write_to_binlog {
                    ctx.write_key_word("NO_WRITE_TO_BINLOG ");
                }
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::ImportPartitionTablespace {
                ctx.write_key_word("IMPORT PARTITION ");
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                } else {
                    for (i, name) in self.partition_names.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(",");
                        }
                        ctx.write_name(name.o());
                    }
                }
                ctx.write_key_word(" TABLESPACE");
            } else if tag == AlterTableType::DiscardPartitionTablespace {
                ctx.write_key_word("DISCARD PARTITION ");
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                } else {
                    for (i, name) in self.partition_names.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(",");
                        }
                        ctx.write_name(name.o());
                    }
                }
                ctx.write_key_word(" TABLESPACE");
            } else if tag == AlterTableType::Partition {
                nn!(self.partition.as_ref()).restore(ctx)?;
            } else if tag == AlterTableType::EnableKeys {
                ctx.write_key_word("ENABLE KEYS");
            } else if tag == AlterTableType::DisableKeys {
                ctx.write_key_word("DISABLE KEYS");
            } else if tag == AlterTableType::RemovePartitioning {
                ctx.write_key_word("REMOVE PARTITIONING");
            } else if tag == AlterTableType::WithValidation {
                ctx.write_key_word("WITH VALIDATION");
            } else if tag == AlterTableType::WithoutValidation {
                ctx.write_key_word("WITHOUT VALIDATION");
            } else if tag == AlterTableType::RebuildPartition {
                ctx.write_key_word("REBUILD PARTITION ");
                if self.no_write_to_binlog {
                    ctx.write_key_word("NO_WRITE_TO_BINLOG ");
                }
                if self.on_all_partitions {
                    ctx.write_key_word("ALL");
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(name.o());
                }
            } else if tag == AlterTableType::ReorganizeLastPartition {
                ctx.write_key_word("SPLIT MAXVALUE PARTITION LESS THAN (");
                nn!(nn!(self.partition.as_ref()).partition_method.expr.as_ref()).restore(ctx)?;
                ctx.write_key_word(")");
            } else if tag == AlterTableType::ReorganizeFirstPartition {
                ctx.write_key_word("MERGE FIRST PARTITION LESS THAN (");
                nn!(nn!(self.partition.as_ref()).partition_method.expr.as_ref()).restore(ctx)?;
                ctx.write_key_word(")");
            } else if tag == AlterTableType::ReorganizePartition {
                ctx.write_key_word("REORGANIZE PARTITION");
                if self.no_write_to_binlog {
                    ctx.write_key_word(" NO_WRITE_TO_BINLOG");
                }
                if self.on_all_partitions {
                    return Ok(());
                }
                for (i, name) in self.partition_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    } else {
                        ctx.write_plain(" ");
                    }
                    ctx.write_name(name.o());
                }
                ctx.write_key_word(" INTO ");
                if !self.part_definitions.is_empty() {
                    ctx.write_plain("(");
                    for (i, def) in self.part_definitions.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        def.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                }
            } else if tag == AlterTableType::ExchangePartition {
                ctx.write_key_word("EXCHANGE PARTITION ");
                ctx.write_name(nn!(item(&self.partition_names, 0)).o());
                ctx.write_key_word(" WITH TABLE ");
                let _ = nn!(self.new_table.as_ref()).restore(ctx);
                if !self.with_validation {
                    ctx.write_key_word(" WITHOUT VALIDATION");
                }
            } else if tag == AlterTableType::SecondaryLoad {
                ctx.write_key_word("SECONDARY_LOAD");
            } else if tag == AlterTableType::SecondaryUnload {
                ctx.write_key_word("SECONDARY_UNLOAD");
            } else if tag == AlterTableType::AlterCheck {
                ctx.write_key_word("ALTER CHECK ");
                ctx.write_name(&nn!(self.constraint.as_ref()).name);
                if !nn!(self.constraint.as_ref()).enforced {
                    ctx.write_key_word(" NOT");
                }
                ctx.write_key_word(" ENFORCED");
            } else if tag == AlterTableType::DropCheck {
                ctx.write_key_word("DROP CHECK ");
                ctx.write_name(&nn!(self.constraint.as_ref()).name);
            } else if tag == AlterTableType::ImportTablespace {
                ctx.write_key_word("IMPORT TABLESPACE");
            } else if tag == AlterTableType::DiscardTablespace {
                ctx.write_key_word("DISCARD TABLESPACE");
            } else if tag == AlterTableType::IndexInvisible {
                ctx.write_key_word("ALTER INDEX ");
                ctx.write_name(self.index_name.o());
                {
                    let tag = self.visibility;
                    if tag == IndexVisibility::Visible {
                        ctx.write_key_word(" VISIBLE");
                    } else if tag == IndexVisibility::Invisible {
                        ctx.write_key_word(" INVISIBLE");
                    }
                }
            } else if tag == AlterTableType::Attributes {
                let spec = self.attributes_spec.as_ref();
                nn!(spec).restore(ctx)?;
            } else if tag == AlterTableType::AffinityPolicy
                || tag == AlterTableType::PartitionAffinityPolicy
            {
                if self.tp == AlterTableType::PartitionAffinityPolicy {
                    ctx.write_key_word("PARTITION ");
                    ctx.write_name(nn!(item(&self.partition_names, 0)).o());
                    ctx.write_plain(" ");
                }
                ctx.write_key_word("AFFINITY_POLICY ");
                ctx.write_plain("= ");
                let old_flags = ctx.flags;
                if !self.no_backslash_escapes {
                    ctx.flags |= RestoreFlags::RESTORE_STRING_ESCAPE_BACKSLASH;
                }
                ctx.write_string(&self.affinity_policy);
                ctx.flags = old_flags;
            } else if tag == AlterTableType::Cache {
                ctx.write_key_word("CACHE");
            } else if tag == AlterTableType::NoCache {
                ctx.write_key_word("NOCACHE");
            } else if tag == AlterTableType::StatsOptions {
                let spec = self.stats_options_spec.as_ref();
                nn!(spec).restore(ctx)?;
            } else if tag == AlterTableType::RemoveTTL {
                ctx.write_key_word_with_special_comments("ttl", "REMOVE TTL");
            } else if tag == AlterTableType::SplitIndex {
                let spec = self.split_index.as_ref();
                nn!(spec).restore(ctx)?;
            } else {
                ctx.write_plain(&format_go(
                    " /* AlterTableType(%d) is not supported */ ",
                    &[Arg::I(self.tp as i64)],
                ));
            }
        }
        Ok(())
    }
}

impl AlterTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let last = self.specs.last().map(|s| s.tp);
        if !ctx.flags.has_tidb_special_comment_flag()
            || !matches!(
                last,
                Some(AlterTableType::AffinityPolicy | AlterTableType::PartitionAffinityPolicy)
            )
        {
            return self.restore_inner(ctx);
        }
        let from = ctx.out.len();
        self.restore_inner(ctx)?;
        let body = ctx.out.split_off(from);
        // A server that skips the comment stops at the first end of a comment.
        if contains(&body, "*/") {
            return Err(Error::plain(
                "cannot restore ALTER TABLE AFFINITY_POLICY as a TiDB special comment: statement contains a comment terminator",
            ));
        }
        ctx.write_with_special_comments("affinity_policy", |ctx| {
            ctx.write_plain(&body);
            Ok(())
        })
    }
}

impl AlterUserStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER USER ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        if self.current_auth.is_some() {
            ctx.write_key_word("USER");
            ctx.write_plain("() ");
            nn!(self.current_auth.as_ref()).restore(ctx)?;
            if self.current_dual_password_option != DualPasswordOptionType::Unset {
                ctx.write_plain(" ");
                self.current_dual_password_option.restore(ctx)?;
            }
        } else if self.current_dual_password_option != DualPasswordOptionType::Unset {
            ctx.write_key_word("USER");
            ctx.write_plain("() ");
            self.current_dual_password_option.restore(ctx)?;
        }
        for (i, v) in self.specs.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        if self.auth_token_or_tls_options.len() != 0 {
            ctx.write_key_word(" REQUIRE ");
        }
        for (i, option) in self.auth_token_or_tls_options.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_key_word(" AND ");
            }
            option.restore(ctx)?;
        }
        if self.resource_options.len() != 0 {
            ctx.write_key_word(" WITH");
        }
        for (i, v) in self.resource_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            v.restore(ctx)?;
        }
        for (i, v) in self.password_or_lock_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            v.restore(ctx)?;
        }
        if self.comment_or_attribute_option.is_some() {
            nn!(self.comment_or_attribute_option.as_ref()).restore(ctx)?;
        }
        if self.resource_group_name_option.is_some() {
            nn!(self.resource_group_name_option.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl AnalyzeTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ANALYZE ");
        if self.no_write_to_bin_log {
            ctx.write_key_word("NO_WRITE_TO_BINLOG ");
        }
        if self.incremental {
            ctx.write_key_word("INCREMENTAL TABLE ");
        } else {
            ctx.write_key_word("TABLE ");
        }
        for (i, table) in self.table_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            table.restore(ctx)?;
        }
        if self.partition_names.len() != 0 {
            ctx.write_key_word(" PARTITION ");
        }
        for (i, partition) in self.partition_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            ctx.write_name(partition.o());
        }
        if self.histogram_operation != HistogramOperationType::Nop {
            ctx.write_plain(" ");
            ctx.write_key_word(&self.histogram_operation.as_text());
            ctx.write_plain(" ");
            if self.column_names.len() > 0 {
                ctx.write_key_word("ON ");
                for (i, column_name) in self.column_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(column_name.o());
                }
            }
        }
        {
            let tag = self.column_choice;
            if tag == ColumnChoice::AllColumns {
                ctx.write_key_word(" ALL COLUMNS");
            } else if tag == ColumnChoice::PredicateColumns {
                ctx.write_key_word(" PREDICATE COLUMNS");
            } else if tag == ColumnChoice::ColumnList {
                ctx.write_key_word(" COLUMNS ");
                for (i, column_name) in self.column_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_name(column_name.o());
                }
            }
        }
        if self.index_flag {
            ctx.write_key_word(" INDEX");
        }
        for (i, index) in self.index_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            } else {
                ctx.write_plain(" ");
            }
            ctx.write_name(index.o());
        }
        if self.analyze_opts.len() != 0 {
            ctx.write_key_word(" WITH");
            for (i, opt) in self.analyze_opts.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                if opt.value.is_none() {
                    ctx.write_key_word(" DEFAULT ");
                } else {
                    ctx.write_plain(&format_go(
                        " %v ",
                        &[Arg::S(
                            display_value(nn!(opt.value.as_ref()).value()).as_bytes(),
                        )],
                    ));
                }
                ctx.write_plain(&analyze_option_name(opt.type_));
            }
        }
        Ok(())
    }
}

impl AsOfClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("AS OF TIMESTAMP ");
        self.ts_expr.restore(ctx)?;
        Ok(())
    }
}

impl Assignment {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.column.restore(ctx)?;
        ctx.write_plain("=");
        self.expr.restore(ctx)?;
        Ok(())
    }
}

impl AttributesSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ATTRIBUTES");
        ctx.write_plain("=");
        if self.default {
            ctx.write_key_word("DEFAULT");
            return Ok(());
        }
        ctx.write_string(&self.attributes);
        Ok(())
    }
}

impl AuthOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("IDENTIFIED");
        if !self.auth_plugin.is_empty() {
            ctx.write_key_word(" WITH ");
            ctx.write_string(&self.auth_plugin);
        }
        if self.by_auth_string {
            ctx.write_key_word(" BY ");
            ctx.write_string(&self.auth_string);
        } else if self.by_hash_string {
            ctx.write_key_word(" AS ");
            ctx.write_string(&self.hash_string);
        }
        Ok(())
    }
}

impl AuthTokenOrTLSOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.type_;
            if tag == AuthTokenOrTLSOptionType::TlsNone {
                ctx.write_key_word("NONE");
            } else if tag == AuthTokenOrTLSOptionType::Ssl {
                ctx.write_key_word("SSL");
            } else if tag == AuthTokenOrTLSOptionType::X509 {
                ctx.write_key_word("X509");
            } else if tag == AuthTokenOrTLSOptionType::Cipher {
                ctx.write_key_word("CIPHER ");
                ctx.write_string(&self.value);
            } else if tag == AuthTokenOrTLSOptionType::Issuer {
                ctx.write_key_word("ISSUER ");
                ctx.write_string(&self.value);
            } else if tag == AuthTokenOrTLSOptionType::Subject {
                ctx.write_key_word("SUBJECT ");
                ctx.write_string(&self.value);
            } else if tag == AuthTokenOrTLSOptionType::SAN {
                ctx.write_key_word("SAN ");
                ctx.write_string(&self.value);
            } else if tag == AuthTokenOrTLSOptionType::TokenIssuer {
                ctx.write_key_word("TOKEN_ISSUER ");
                ctx.write_string(&self.value);
            } else {
                return Err(Error::plain(&format_go(
                    "Unsupported AuthTokenOrTLSOption.Type %d",
                    &[Arg::I(self.type_ as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl BRIEOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.tp.as_text());
        ctx.write_plain(" = ");
        {
            let tag = self.tp;
            if tag == BRIEOptionType::BackupTS
                || tag == BRIEOptionType::LastBackupTS
                || tag == BRIEOptionType::Backend
                || tag == BRIEOptionType::OnDuplicate
                || tag == BRIEOptionType::TiKVImporter
                || tag == BRIEOptionType::CSVDelimiter
                || tag == BRIEOptionType::CSVNull
                || tag == BRIEOptionType::CSVSeparator
                || tag == BRIEOptionType::FullBackupStorage
                || tag == BRIEOptionType::RestoredTS
                || tag == BRIEOptionType::StartTS
                || tag == BRIEOptionType::UntilTS
                || tag == BRIEOptionType::GCTTL
                || tag == BRIEOptionType::Compression
                || tag == BRIEOptionType::EncryptionMethod
                || tag == BRIEOptionType::EncryptionKeyFile
            {
                ctx.write_string(&self.str_value);
            } else if tag == BRIEOptionType::BackupTimeAgo {
                ctx.write_plain(&format_go(
                    "%d ",
                    &[Arg::U((self.uint_value / 1000) as u64)],
                ));
                ctx.write_key_word("MICROSECOND AGO");
            } else if tag == BRIEOptionType::RateLimit {
                ctx.write_plain(&format_go(
                    "%d ",
                    &[Arg::U((self.uint_value / 1048576) as u64)],
                ));
                ctx.write_key_word("MB");
                ctx.write_plain("/");
                ctx.write_key_word("SECOND");
            } else if tag == BRIEOptionType::CSVHeader {
                if self.uint_value == 18446744073709551615 {
                    ctx.write_key_word("COLUMNS");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == BRIEOptionType::Checksum || tag == BRIEOptionType::Analyze {
                ctx.write_key_word(
                    &BRIEOptionLevel::from_number((self.uint_value) as i64).as_text(),
                );
            } else {
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            }
        }
        Ok(())
    }
}

impl BRIEStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.kind.as_text());
        {
            let tag = self.kind;
            if tag == BRIEKind::Restore || tag == BRIEKind::Backup {
                {
                    if self.tables.len() != 0 {
                        ctx.write_key_word(" TABLE ");
                        for (index, table) in self.tables.iter().enumerate() {
                            let index = index as i64;
                            if index != 0 {
                                ctx.write_plain(", ");
                            }
                            table.restore(ctx)?;
                        }
                    } else if self.schemas.len() != 0 {
                        ctx.write_key_word(" DATABASE ");
                        for (index, schema) in self.schemas.iter().enumerate() {
                            let index = index as i64;
                            if index != 0 {
                                ctx.write_plain(", ");
                            }
                            ctx.write_name(schema);
                        }
                    } else {
                        ctx.write_key_word(" DATABASE");
                        ctx.write_plain(" *");
                    }
                }
                if self.kind == BRIEKind::Backup {
                    ctx.write_key_word(" TO ");
                    ctx.write_string(&self.storage);
                } else {
                    ctx.write_key_word(" FROM ");
                    ctx.write_string(&self.storage);
                }
            } else if tag == BRIEKind::CancelJob
                || tag == BRIEKind::ShowJob
                || tag == BRIEKind::ShowQuery
            {
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.job_id) as i64)]));
            } else if tag == BRIEKind::StreamStart {
                ctx.write_key_word(" TO ");
                ctx.write_string(&self.storage);
            } else if tag == BRIEKind::RestorePIT
                || tag == BRIEKind::StreamMetaData
                || tag == BRIEKind::ShowBackupMeta
                || tag == BRIEKind::StreamPurge
            {
                ctx.write_key_word(" FROM ");
                ctx.write_string(&self.storage);
            }
        }
        for opt in &self.options {
            ctx.write_plain(" ");
            opt.restore(ctx)?;
        }
        Ok(())
    }
}

impl BeginStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.mode.is_empty() {
            if self.read_only {
                ctx.write_key_word("START TRANSACTION READ ONLY");
                if self.as_of.is_some() {
                    ctx.write_key_word(" ");
                    return nn!(self.as_of.as_ref()).restore(ctx);
                }
            } else if self.causal_consistency_only {
                ctx.write_key_word("START TRANSACTION WITH CAUSAL CONSISTENCY ONLY");
            } else {
                ctx.write_key_word("START TRANSACTION");
            }
        } else {
            ctx.write_key_word("BEGIN ");
            ctx.write_key_word(&self.mode);
        }
        Ok(())
    }
}

impl BetweenExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_restore_bracket_around_between_expr() {
            ctx.write_plain("(");
        }
        restore_under(ctx, &self.expr, BETWEEN, Side::Left)?;
        if self.not {
            ctx.write_key_word(" NOT BETWEEN ");
        } else {
            ctx.write_key_word(" BETWEEN ");
        }
        restore_under(ctx, &self.left, BETWEEN, Side::Right)?;
        ctx.write_key_word(" AND ");
        restore_under(ctx, &self.right, BETWEEN, Side::Right)?;
        if ctx.flags.has_restore_bracket_around_between_expr() {
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl BinaryOperationExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let flags = ctx.flags;
        let bracket = flags.has_restore_bracket_around_binary_operation();
        if bracket {
            ctx.write_plain("(");
            ctx.flags |= RestoreFlags::RESTORE_BRACKET_AROUND_BETWEEN_EXPR;
        }
        restore_under(ctx, &self.l, self.op as u8, Side::Left)?;
        restore_op(ctx, self.op)?;
        restore_under(ctx, &self.r, self.op as u8, Side::Right)?;
        if bracket {
            ctx.write_plain(")");
            ctx.flags = flags;
        }
        Ok(())
    }
}

impl BinlogStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("BINLOG ");
        ctx.write_string(&self.str);
        Ok(())
    }
}

impl ByItem {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.expr.restore(ctx)?;
        if self.desc {
            ctx.write_key_word(" DESC");
        }
        Ok(())
    }
}

impl CalibrateResourceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CALIBRATE RESOURCE");
        self.tp.restore(ctx)?;
        for (i, option) in self
            .dynamic_calibrate_resource_option_list
            .iter()
            .enumerate()
        {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl CallStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CALL ");
        self.procedure.restore(ctx)?;
        Ok(())
    }
}

impl CancelDistributionJobStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CANCEL DISTRIBUTION JOB ");
        ctx.write_plain(&format_go("%d", &[Arg::I((self.job_id) as i64)]));
        Ok(())
    }
}

impl CancelMaterializedViewJobStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == CancelMaterializedViewJobType::Refresh {
                ctx.write_key_word("CANCEL MATERIALIZED VIEW REFRESH JOB ");
            } else if tag == CancelMaterializedViewJobType::LogPurge {
                ctx.write_key_word("CANCEL MATERIALIZED VIEW LOG PURGE JOB ");
            } else {
                return Err(Error::plain(&format_go(
                    "invalid materialized view job cancel type: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        ctx.write_plain(&format_go("%d", &[Arg::I((self.job_id) as i64)]));
        Ok(())
    }
}

impl CaseExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CASE");
        if self.value.is_some() {
            ctx.write_plain(" ");
            nn!(self.value.as_ref()).restore(ctx)?;
        }
        for clause in &self.when_clauses {
            ctx.write_plain(" ");
            clause.restore(ctx)?;
        }
        if self.else_clause.is_some() {
            ctx.write_key_word(" ELSE ");
            nn!(self.else_clause.as_ref()).restore(ctx)?;
        }
        ctx.write_key_word(" END");
        Ok(())
    }
}

impl CleanupTableLockStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ADMIN CLEANUP TABLE LOCK ");
        for (i, v) in self.tables.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl ColumnDef {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.name.restore(ctx)?;
        if self.tp.is_some() {
            ctx.write_plain(" ");
            nn!(self.tp.as_ref()).restore(ctx)?;
        }
        for (i, options) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            options.restore(ctx)?;
        }
        Ok(())
    }
}

impl ColumnName {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if !self.schema.o().is_empty()
            && !ctx.is_cte_table_name(self.table.l())
            && !ctx.flags.has_without_schema_name_flag()
        {
            ctx.write_name(self.schema.o());
            ctx.write_plain(".");
        }
        if !self.table.o().is_empty() && !ctx.flags.has_without_table_name_flag() {
            ctx.write_name(self.table.o());
            ctx.write_plain(".");
        }
        ctx.write_name(self.name.o());
        Ok(())
    }
}

impl ColumnNameExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.name.restore(ctx)?;
        Ok(())
    }
}

impl ColumnNameOrUserVar {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.column_name.is_some() {
            nn!(self.column_name.as_ref()).restore(ctx)?;
        }
        if self.user_var.is_some() {
            nn!(self.user_var.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl ColumnOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == ColumnOptionType::NoOption {
                return Ok(());
            } else if tag == ColumnOptionType::PrimaryKey {
                ctx.write_key_word("PRIMARY KEY");
                let mut pk_tp = self.primary_key_tp.as_text();
                if pk_tp.len() != 0 {
                    ctx.write_plain(" ");
                    ctx.write_key_word_with_special_comments("clustered_index", &pk_tp);
                }
                if same(&self.str_value, "Global") {
                    ctx.write_key_word(" GLOBAL");
                }
            } else if tag == ColumnOptionType::NotNull {
                ctx.write_key_word("NOT NULL");
            } else if tag == ColumnOptionType::AutoIncrement {
                ctx.write_key_word("AUTO_INCREMENT");
            } else if tag == ColumnOptionType::DefaultValue {
                ctx.write_key_word("DEFAULT ");
                let mut print_outer_parentheses = false;
                if let Some(func_call_expr) =
                    self.expr.as_ref().and_then(|x| x.pick::<P<FuncCallExpr>>())
                {
                    {
                        let mut name = func_call_expr.fn_name.l();
                        if !same(name, "current_timestamp") {
                            print_outer_parentheses = true;
                        }
                    }
                }
                if self
                    .expr
                    .as_ref()
                    .and_then(|x| x.pick::<P<ColumnNameExpr>>())
                    .is_some()
                {
                    print_outer_parentheses = true;
                }
                if print_outer_parentheses {
                    ctx.write_plain("(");
                }
                nn!(self.expr.as_ref()).restore(ctx)?;
                if print_outer_parentheses {
                    ctx.write_plain(")");
                }
            } else if tag == ColumnOptionType::UniqKey {
                ctx.write_key_word("UNIQUE KEY");
                if same(&self.str_value, "Global") {
                    ctx.write_key_word(" GLOBAL");
                }
            } else if tag == ColumnOptionType::Null {
                ctx.write_key_word("NULL");
            } else if tag == ColumnOptionType::OnUpdate {
                ctx.write_key_word("ON UPDATE ");
                nn!(self.expr.as_ref()).restore(ctx)?;
            } else if tag == ColumnOptionType::Fulltext {
                return Err(Error::plain(
                    "TiDB Parser ignore the `ColumnOptionFulltext` type now",
                ));
            } else if tag == ColumnOptionType::Comment {
                ctx.write_key_word("COMMENT ");
                nn!(self.expr.as_ref()).restore(ctx)?;
            } else if tag == ColumnOptionType::Generated {
                ctx.write_key_word("GENERATED ALWAYS AS");
                ctx.write_plain("(");
                nn!(self.expr.as_ref()).restore(ctx)?;
                ctx.write_plain(")");
                if self.stored {
                    ctx.write_key_word(" STORED");
                } else {
                    ctx.write_key_word(" VIRTUAL");
                }
            } else if tag == ColumnOptionType::Reference {
                nn!(self.refer.as_ref()).restore(ctx)?;
            } else if tag == ColumnOptionType::Collate {
                if self.str_value.is_empty() {
                    return Err(Error::plain("Empty ColumnOption COLLATE"));
                }
                ctx.write_key_word("COLLATE ");
                ctx.write_plain(&self.str_value);
            } else if tag == ColumnOptionType::Check {
                if !self.constraint_name.is_empty() {
                    ctx.write_key_word("CONSTRAINT ");
                    ctx.write_name(&self.constraint_name);
                    ctx.write_plain(" ");
                }
                ctx.write_key_word("CHECK");
                ctx.write_plain("(");
                nn!(self.expr.as_ref()).restore(ctx)?;
                ctx.write_plain(")");
                if self.enforced {
                    ctx.write_key_word(" ENFORCED");
                } else {
                    ctx.write_key_word(" NOT ENFORCED");
                }
            } else if tag == ColumnOptionType::ColumnFormat {
                ctx.write_key_word("COLUMN_FORMAT ");
                ctx.write_key_word(&self.str_value);
            } else if tag == ColumnOptionType::Storage {
                ctx.write_key_word("STORAGE ");
                ctx.write_key_word(&self.str_value);
            } else if tag == ColumnOptionType::AutoRandom {
                let _ = ctx.write_with_special_comments("auto_rand", |ctx| {
                    ctx.write_key_word("AUTO_RANDOM");
                    let mut opt = &self.auto_rand_opt;
                    if opt.shard_bits != -1 {
                        if opt.range_bits != -1 {
                            ctx.write_plain(&format_go(
                                "(%d, %d)",
                                &[
                                    Arg::I((opt.shard_bits) as i64),
                                    Arg::I((opt.range_bits) as i64),
                                ],
                            ));
                        } else {
                            ctx.write_plain(&format_go("(%d)", &[Arg::I((opt.shard_bits) as i64)]));
                        }
                    }
                    Ok(())
                });
            } else if tag == ColumnOptionType::SecondaryEngineAttribute {
                ctx.write_key_word("SECONDARY_ENGINE_ATTRIBUTE");
                ctx.write_plain(" = ");
                ctx.write_string(&self.str_value);
            } else if tag == ColumnOptionType::MariaDBRowStart {
                ctx.write_key_word("GENERATED ALWAYS AS ROW START");
            } else if tag == ColumnOptionType::MariaDBRowEnd {
                ctx.write_key_word("GENERATED ALWAYS AS ROW END");
            } else if tag == ColumnOptionType::SRID {
                ctx.write_key_word("SRID ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.srid) as u64)]));
            } else {
                return Err(Error::plain(
                    "An error occurred while splicing ColumnOption",
                ));
            }
        }
        Ok(())
    }
}

impl ColumnPosition {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == ColumnPositionType::None {
            } else if tag == ColumnPositionType::First {
                ctx.write_key_word("FIRST");
            } else if tag == ColumnPositionType::After {
                ctx.write_key_word("AFTER ");
                nn!(self.relative_column.as_ref()).restore(ctx)?;
            } else {
                return Err(Error::plain(&format_go(
                    "invalid ColumnPositionType: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl CommentOrAttributeOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.type_ == 14 {
            ctx.write_key_word(" COMMENT ");
            ctx.write_string(&self.value);
        } else if self.type_ == 15 {
            ctx.write_key_word(" ATTRIBUTE ");
            ctx.write_string(&self.value);
        }
        Ok(())
    }
}

impl CommitStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("COMMIT");
        self.completion_type.restore(ctx)?;
        Ok(())
    }
}

impl CommonTableExpression {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_name(self.name.o());
        if self.is_recursive {
            ctx.record_cte_name(self.name.l());
        }
        if self.col_name_list.len() > 0 {
            ctx.write_plain(" (");
            for (j, name) in self.col_name_list.iter().enumerate() {
                let j = j as i64;
                if j != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(name.o());
            }
            ctx.write_plain(")");
        }
        ctx.write_key_word(" AS ");
        nn!(self.query.as_ref()).restore(ctx)?;
        if !self.is_recursive {
            ctx.record_cte_name(self.name.l());
        }
        Ok(())
    }
}

impl CompactTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALTER TABLE ");
        self.table.restore_name(ctx);
        ctx.write_key_word(" COMPACT");
        if self.partition_names.len() != 0 {
            ctx.write_key_word(" PARTITION ");
            for (i, partition) in self.partition_names.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                ctx.write_name(partition.o());
            }
        }
        if self.replica_kind != CompactReplicaKind::All {
            ctx.write_key_word(" ");
            ctx.write_key_word(&Str::from_static(self.replica_kind.as_str()));
            ctx.write_key_word(" REPLICA");
        }
        Ok(())
    }
}

impl CompareMaterializedViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("COMPARE MATERIALIZED VIEW ");
        self.view_name.restore(ctx)?;
        {
            ctx.write_plain(" ");
            self.as_of.restore(ctx)?;
        }
        if self.output_table.is_some() {
            ctx.write_key_word(" OUTPUT INTO TABLE ");
            nn!(self.output_table.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CompareSubqueryExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, &self.l, self.op as u8, Side::Left)?;
        restore_op(ctx, self.op)?;
        if self.all {
            ctx.write_key_word("ALL ");
        } else {
            ctx.write_key_word("ANY ");
        }
        self.r.restore(ctx)?;
        Ok(())
    }
}

impl Constraint {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == ConstraintType::NoConstraint {
                return Ok(());
            } else if tag == ConstraintType::PrimaryKey {
                ctx.write_key_word("PRIMARY KEY");
            } else if tag == ConstraintType::Key {
                ctx.write_key_word("KEY");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", " IF NOT EXISTS");
                }
            } else if tag == ConstraintType::Index {
                ctx.write_key_word("INDEX");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", " IF NOT EXISTS");
                }
            } else if tag == ConstraintType::Uniq {
                ctx.write_key_word("UNIQUE");
            } else if tag == ConstraintType::UniqKey {
                ctx.write_key_word("UNIQUE KEY");
            } else if tag == ConstraintType::UniqIndex {
                ctx.write_key_word("UNIQUE INDEX");
            } else if tag == ConstraintType::Fulltext {
                ctx.write_key_word("FULLTEXT");
            } else if tag == ConstraintType::Spatial {
                ctx.write_key_word("SPATIAL");
            } else if tag == ConstraintType::Check {
                if !self.name.is_empty() {
                    ctx.write_key_word("CONSTRAINT ");
                    ctx.write_name(&self.name);
                    ctx.write_plain(" ");
                }
                ctx.write_key_word("CHECK");
                ctx.write_plain("(");
                nn!(self.expr.as_ref()).restore(ctx)?;
                ctx.write_plain(") ");
                if self.enforced {
                    ctx.write_key_word("ENFORCED");
                } else {
                    ctx.write_key_word("NOT ENFORCED");
                }
                return Ok(());
            } else if tag == ConstraintType::Vector {
                ctx.write_key_word("VECTOR INDEX");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", " IF NOT EXISTS");
                }
            } else if tag == ConstraintType::Columnar {
                ctx.write_key_word("COLUMNAR INDEX");
                if self.if_not_exists {
                    ctx.write_key_word_with_special_comments("", " IF NOT EXISTS");
                }
            }
        }
        if self.tp == ConstraintType::ForeignKey {
            ctx.write_key_word("CONSTRAINT ");
            if !self.name.is_empty() {
                ctx.write_name(&self.name);
                ctx.write_plain(" ");
            }
            ctx.write_key_word("FOREIGN KEY ");
            if self.if_not_exists {
                ctx.write_key_word_with_special_comments("", "IF NOT EXISTS ");
            }
        } else if !self.name.is_empty() || self.is_empty_index {
            ctx.write_plain(" ");
            ctx.write_name(&self.name);
        }
        ctx.write_plain("(");
        if self.full_text_index_part_specifications.len() > 0 {
            for (i, part) in self.full_text_index_part_specifications.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(", ");
                }
                part.restore(ctx)?;
            }
        } else {
            for (i, keys) in self.keys.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(", ");
                }
                keys.restore(ctx)?;
            }
        }
        ctx.write_plain(")");
        if self.refer.is_some() {
            ctx.write_plain(" ");
            nn!(self.refer.as_ref()).restore(ctx)?;
        }
        if self.option.is_some() && !nn!(self.option.as_ref()).is_empty() {
            ctx.write_plain(" ");
            nn!(self.option.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateAffinityTableGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            if contains(self.group_name.o(), "*/") {
                return Err(Error::plain(
                    "cannot restore CREATE AFFINITY TABLE GROUP as a TiDB special comment: group name contains a comment terminator",
                ));
            }
            return restore_stmt_in_special_comment(ctx, "affinity_table_group", |ctx| {
                self.restore(ctx)
            });
        }
        ctx.write_key_word("CREATE AFFINITY TABLE GROUP ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(self.group_name.o());
        ctx.write_key_word(" PARTITIONS ");
        ctx.write_plain(&format_go("%d", &[Arg::U((self.partitions) as u64)]));
        if self.member_slots.is_some() {
            ctx.write_key_word(" MEMBER_SLOTS ");
            ctx.write_plain(&format_go(
                "= %d",
                &[Arg::U((nn!(self.member_slots.clone())) as u64)],
            ));
        }
        Ok(())
    }
}

impl CreateBindingStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE ");
        if self.global_scope {
            ctx.write_key_word("GLOBAL ");
        } else {
            ctx.write_key_word("SESSION ");
        }
        if self.origin_node.is_none() {
            ctx.write_key_word("BINDING FROM HISTORY USING PLAN DIGEST ");
            for (i, v) in self.plan_digests.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                v.restore(ctx)?;
            }
        } else {
            ctx.write_key_word("BINDING FOR ");
            nn!(self.origin_node.as_ref()).restore(ctx)?;
            ctx.write_key_word(" USING ");
            nn!(self.hinted_node.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateDatabaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE DATABASE ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(self.name.o());
        for (i, option) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateIndexStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE ");
        {
            let tag = self.key_type;
            if tag == IndexKeyType::Unique {
                ctx.write_key_word("UNIQUE ");
            } else if tag == IndexKeyType::Spatial {
                ctx.write_key_word("SPATIAL ");
            } else if tag == IndexKeyType::Fulltext {
                ctx.write_key_word("FULLTEXT ");
            } else if tag == IndexKeyType::Vector {
                ctx.write_key_word("VECTOR ");
            } else if tag == IndexKeyType::Columnar {
                ctx.write_key_word("COLUMNAR ");
            }
        }
        ctx.write_key_word("INDEX ");
        if self.if_not_exists {
            ctx.write_key_word_with_special_comments("", "IF NOT EXISTS ");
        }
        ctx.write_name(&self.index_name);
        ctx.write_key_word(" ON ");
        self.table.restore(ctx)?;
        ctx.write_plain(" (");
        if self.full_text_index_part_specifications.len() > 0 {
            for (i, part) in self.full_text_index_part_specifications.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                part.restore(ctx)?;
            }
        } else {
            for (i, index_col_name) in self.index_part_specifications.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                index_col_name.restore(ctx)?;
            }
        }
        ctx.write_plain(")");
        if self.index_option.is_some() && !nn!(self.index_option.as_ref()).is_empty() {
            ctx.write_plain(" ");
            nn!(self.index_option.as_ref()).restore(ctx)?;
        }
        if self.lock_alg.is_some() {
            ctx.write_plain(" ");
            nn!(self.lock_alg.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateMaskingPolicyStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE ");
        if self.or_replace {
            ctx.write_key_word("OR REPLACE ");
        }
        ctx.write_key_word("MASKING POLICY ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(self.policy_name.o());
        ctx.write_key_word(" ON ");
        self.table.restore(ctx)?;
        ctx.write_plain(" (");
        self.column.restore(ctx)?;
        ctx.write_plain(") ");
        ctx.write_key_word("AS ");
        self.expr.restore(ctx)?;
        if self.restrict_ops != MaskingPolicyRestrictOps(0) {
            ctx.write_plain(" ");
            restore_masking_policy_restrict_on(ctx, self.restrict_ops, false);
        }
        if self.masking_policy_state.explicit {
            ctx.write_plain(" ");
            if self.masking_policy_state.enabled {
                ctx.write_key_word("ENABLE");
            } else {
                ctx.write_key_word("DISABLE");
            }
        }
        Ok(())
    }
}

impl CreateMaterializedViewLogStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE MATERIALIZED VIEW LOG ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_key_word("ON ");
        self.table.restore(ctx)?;
        ctx.write_plain(" (");
        for (i, col) in self.cols.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            ctx.write_name(col.o());
        }
        ctx.write_plain(")");
        for (i, option) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        if self.purge.is_some() {
            ctx.write_plain(" ");
            nn!(self.purge.as_ref()).restore(ctx)?;
        }
        if self.accumulation_alert.is_some() {
            ctx.write_plain(" ");
            nn!(self.accumulation_alert.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateMaterializedViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE MATERIALIZED VIEW ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        self.view_name.restore(ctx)?;
        ctx.write_plain(" (");
        for (i, col) in self.cols.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            ctx.write_name(col.o());
        }
        ctx.write_plain(")");
        if !self.comment.is_empty() {
            ctx.write_key_word(" COMMENT ");
            ctx.write_plain("= ");
            ctx.write_string(&self.comment);
        }
        for (i, option) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        if self.refresh.is_some() {
            ctx.write_plain(" ");
            nn!(self.refresh.as_ref()).restore(ctx)?;
        }
        if !self.attributes.is_empty() {
            ctx.write_key_word(" ATTRIBUTES ");
            ctx.write_plain("= ");
            ctx.write_string(&self.attributes);
        }
        ctx.write_key_word(" AS ");
        self.select.restore(ctx)?;
        Ok(())
    }
}

impl CreatePlacementPolicyStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "placement", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("CREATE ");
        if self.or_replace {
            ctx.write_key_word("OR REPLACE ");
        }
        ctx.write_key_word("PLACEMENT POLICY ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(self.policy_name.o());
        for (i, option) in self.placement_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateResourceGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "resource_group", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("CREATE ");
        ctx.write_key_word("RESOURCE GROUP ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(self.resource_group_name.o());
        for (i, option) in self.resource_group_option_list.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(",");
            }
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateSequenceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE ");
        ctx.write_key_word("SEQUENCE ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        self.name.restore(ctx)?;
        for (i, option) in self.seq_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        for (i, option) in self.tbl_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateStatisticsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE STATISTICS ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        ctx.write_name(&self.stats_name);
        {
            let tag = self.stats_type;
            if tag == 0 {
                ctx.write_key_word(" (cardinality) ");
            } else if tag == 1 {
                ctx.write_key_word(" (dependency) ");
            } else if tag == 2 {
                ctx.write_key_word(" (correlation) ");
            }
        }
        ctx.write_key_word("ON ");
        self.table.restore(ctx)?;
        ctx.write_plain("(");
        for (i, col) in self.columns.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            col.restore(ctx)?;
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl CreateTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.temporary_keyword;
            if tag == TemporaryKeyword::None {
                ctx.write_key_word("CREATE TABLE ");
            } else if tag == TemporaryKeyword::Global {
                ctx.write_key_word("CREATE GLOBAL TEMPORARY TABLE ");
            } else if tag == TemporaryKeyword::Local {
                ctx.write_key_word("CREATE TEMPORARY TABLE ");
            }
        }
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        nn!(self.table.as_ref()).restore(ctx)?;
        if self.refer_table.is_some() {
            ctx.write_key_word(" LIKE ");
            nn!(self.refer_table.as_ref()).restore(ctx)?;
        }
        let mut len_cols = (self.cols.len() as i64);
        let mut len_constraints = (self.constraints.len() as i64);
        if (len_cols + len_constraints) > 0 {
            ctx.write_plain(" (");
            for (i, col) in self.cols.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(",");
                }
                col.restore(ctx)?;
            }
            for (i, constraint) in self.constraints.iter().enumerate() {
                let i = i as i64;
                if i > 0 || len_cols >= 1 {
                    ctx.write_plain(",");
                }
                constraint.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        let mut options = table_options_with_restore_ttl_flag(ctx.flags, &self.options);
        for (i, option) in options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            option.restore(ctx)?;
        }
        if self.partition.is_some() {
            ctx.write_plain(" ");
            nn!(self.partition.as_ref()).restore(ctx)?;
        }
        for opt in &self.split_index {
            ctx.write_plain(" ");
            opt.restore(ctx)?;
        }
        if self.select.is_some() {
            {
                let tag = self.on_duplicate;
                if tag == OnDuplicateKeyHandlingType::Error {
                    ctx.write_key_word(" AS ");
                } else if tag == OnDuplicateKeyHandlingType::Ignore {
                    ctx.write_key_word(" IGNORE AS ");
                } else if tag == OnDuplicateKeyHandlingType::Replace {
                    ctx.write_key_word(" REPLACE AS ");
                }
            }
            nn!(self.select.as_ref()).restore(ctx)?;
        }
        if self.temporary_keyword == TemporaryKeyword::Global {
            if self.on_commit_delete {
                ctx.write_key_word(" ON COMMIT DELETE ROWS");
            } else {
                ctx.write_key_word(" ON COMMIT PRESERVE ROWS");
            }
        }
        Ok(())
    }
}

impl CreateUserStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_create_role {
            ctx.write_key_word("CREATE ROLE ");
        } else {
            ctx.write_key_word("CREATE USER ");
        }
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        for (i, v) in self.specs.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        if self.auth_token_or_tls_options.len() != 0 {
            ctx.write_key_word(" REQUIRE ");
        }
        for (i, option) in self.auth_token_or_tls_options.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_key_word(" AND ");
            }
            option.restore(ctx)?;
        }
        if self.resource_options.len() != 0 {
            ctx.write_key_word(" WITH");
        }
        for (i, v) in self.resource_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            v.restore(ctx)?;
        }
        for (i, v) in self.password_or_lock_options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            v.restore(ctx)?;
        }
        if self.comment_or_attribute_option.is_some() {
            nn!(self.comment_or_attribute_option.as_ref()).restore(ctx)?;
        }
        if self.resource_group_name_option.is_some() {
            nn!(self.resource_group_name_option.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl CreateViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE ");
        if self.or_replace {
            ctx.write_key_word("OR REPLACE ");
        }
        ctx.write_key_word("ALGORITHM");
        ctx.write_plain(" = ");
        ctx.write_key_word(&self.algorithm.as_text());
        ctx.write_key_word(" DEFINER");
        ctx.write_plain(" = ");
        if self.definer.current_user {
            ctx.write_key_word("current_user");
        } else {
            ctx.write_name(&self.definer.username);
            if !self.definer.hostname.is_empty() {
                ctx.write_plain("@");
                ctx.write_name(&self.definer.hostname);
            }
        }
        ctx.write_key_word(" SQL SECURITY ");
        ctx.write_key_word(&self.security.as_text());
        ctx.write_key_word(" VIEW ");
        self.view_name.restore(ctx)?;
        for (i, col) in self.cols.iter().enumerate() {
            let i = i as i64;
            if i == 0 {
                ctx.write_plain(" (");
            } else {
                ctx.write_plain(",");
            }
            ctx.write_name(col.o());
            if i == (self.cols.len() as i64 - 1) {
                ctx.write_plain(")");
            }
        }
        ctx.write_key_word(" AS ");
        self.select.restore(ctx)?;
        if self.check_option != ViewCheckOption::Cascaded {
            ctx.write_key_word(" WITH ");
            ctx.write_key_word(&self.check_option.as_text());
            ctx.write_key_word(" CHECK OPTION");
        }
        Ok(())
    }
}

impl DatabaseOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        'sw: {
            let tag = self.tp;
            if tag == DatabaseOptionType::Charset {
                ctx.write_key_word("CHARACTER SET");
                ctx.write_plain(" = ");
                ctx.write_plain(&self.value);
            } else if tag == DatabaseOptionType::Collate {
                ctx.write_key_word("COLLATE");
                ctx.write_plain(" = ");
                ctx.write_plain(&self.value);
            } else if tag == DatabaseOptionType::Encryption {
                ctx.write_key_word("ENCRYPTION");
                ctx.write_plain(" = ");
                ctx.write_string(&self.value);
            } else if tag == DatabaseOptionType::PlacementPolicy {
                let mut placement_opt = &(PlacementOption {
                    tp: PlacementOptionType::Policy,
                    uint_value: self.uint_value,
                    str_value: self.value.clone(),
                });
                return placement_opt.restore(ctx);
            } else if tag == DatabaseOptionType::SetTiFlashReplica {
                ctx.write_key_word("SET TIFLASH REPLICA ");
                ctx.write_plain(&format_go(
                    "%d",
                    &[Arg::U((nn!(self.ti_flash_replica.as_ref()).count) as u64)],
                ));
                if nn!(self.ti_flash_replica.as_ref()).labels.len() == 0 {
                    break 'sw;
                }
                ctx.write_key_word(" LOCATION LABELS ");
                for (i, v) in nn!(self.ti_flash_replica.as_ref())
                    .labels
                    .iter()
                    .enumerate()
                {
                    let i = i as i64;
                    if i > 0 {
                        ctx.write_plain(", ");
                    }
                    ctx.write_string(v);
                }
            } else if tag == DatabaseOptionType::ReadOnly {
                ctx.write_key_word("READ ONLY");
                ctx.write_plain(" = ");
                ctx.write_plain(&self.value);
            } else {
                return Err(Error::plain(&format_go(
                    "invalid DatabaseOptionType: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl DeallocateStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DEALLOCATE PREPARE ");
        ctx.write_name(&self.name);
        Ok(())
    }
}

impl DefaultExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DEFAULT");
        if self.name.is_some() {
            ctx.write_plain("(");
            nn!(self.name.as_ref()).restore(ctx)?;
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl DeleteStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let names = ctx.cte_names.len();
        let r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.with.is_some() {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            ctx.write_key_word("DELETE ");
            if self.table_hints.len() != 0 {
                ctx.write_plain("/*+ ");
                for (i, table_hint) in self.table_hints.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(" ");
                    }
                    table_hint.restore(ctx)?;
                }
                ctx.write_plain("*/ ");
            }
            self.priority.restore(ctx)?;
            if self.priority != PriorityEnum::NoPriority {
                ctx.write_plain(" ");
            }
            if self.quick {
                ctx.write_key_word("QUICK ");
            }
            if self.ignore_err {
                ctx.write_key_word("IGNORE ");
            }
            if self.is_multi_table {
                if self.before_from {
                    nn!(self.tables.as_ref()).restore(ctx)?;
                    ctx.write_key_word(" FROM ");
                    self.table_refs.restore(ctx)?;
                } else {
                    ctx.write_key_word("FROM ");
                    nn!(self.tables.as_ref()).restore(ctx)?;
                    ctx.write_key_word(" USING ");
                    self.table_refs.restore(ctx)?;
                }
            } else {
                ctx.write_key_word("FROM ");
                self.table_refs.restore(ctx)?;
            }
            if self.where_.is_some() {
                ctx.write_key_word(" WHERE ");
                nn!(self.where_.as_ref()).restore(ctx)?;
            }
            if self.order.is_some() {
                ctx.write_plain(" ");
                nn!(self.order.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_plain(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            if self.returning.len() > 0 {
                ctx.write_key_word(" RETURNING ");
                restore_returning_fields(ctx, &self.returning)?;
            }
            Ok(())
        })(ctx);
        ctx.cte_names.truncate(names);
        r
    }
}

impl DeleteTableList {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        for (i, t) in self.tables.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            t.restore(ctx)?;
        }
        Ok(())
    }
}

impl DistributeTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DISTRIBUTE ");
        ctx.write_key_word("TABLE ");
        self.table.restore(ctx)?;
        if self.partition_names.len() > 0 {
            ctx.write_key_word(" PARTITION");
            ctx.write_plain("(");
            for (i, v) in self.partition_names.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(v.o());
            }
            ctx.write_plain(")");
        }
        if self.rule.len() > 0 {
            ctx.write_key_word(" RULE = ");
            ctx.write_string(&self.rule);
        }
        if self.engine.len() > 0 {
            ctx.write_key_word(" ENGINE = ");
            ctx.write_string(&self.engine);
        }
        if self.timeout.len() > 0 {
            ctx.write_key_word(" TIMEOUT = ");
            ctx.write_string(&self.timeout);
        }
        Ok(())
    }
}

impl DoStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DO ");
        for (i, v) in self.exprs.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl DropAffinityTableGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            if contains(self.group_name.o(), "*/") {
                return Err(Error::plain(
                    "cannot restore DROP AFFINITY TABLE GROUP as a TiDB special comment: group name contains a comment terminator",
                ));
            }
            return restore_stmt_in_special_comment(ctx, "affinity_table_group", |ctx| {
                self.restore(ctx)
            });
        }
        ctx.write_key_word("DROP AFFINITY TABLE GROUP ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.group_name.o());
        Ok(())
    }
}

impl DropBindingStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP ");
        if self.global_scope {
            ctx.write_key_word("GLOBAL ");
        } else {
            ctx.write_key_word("SESSION ");
        }
        ctx.write_key_word("BINDING FOR ");
        if self.origin_node.is_none() {
            ctx.write_key_word("SQL DIGEST ");
            for (i, v) in self.sql_digests.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                v.restore(ctx)?;
            }
        } else {
            nn!(self.origin_node.as_ref()).restore(ctx)?;
            if self.hinted_node.is_some() {
                ctx.write_key_word(" USING ");
                nn!(self.hinted_node.as_ref()).restore(ctx)?;
            }
        }
        Ok(())
    }
}

impl DropDatabaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP DATABASE ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.name.o());
        Ok(())
    }
}

impl DropIndexStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP INDEX ");
        if self.if_exists {
            ctx.write_key_word_with_special_comments("", "IF EXISTS ");
        }
        ctx.write_name(&self.index_name);
        ctx.write_key_word(" ON ");
        self.table.restore(ctx)?;
        if self.lock_alg.is_some() {
            ctx.write_plain(" ");
            nn!(self.lock_alg.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl DropMaterializedViewLogStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP MATERIALIZED VIEW LOG ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_key_word("ON ");
        return self.table.restore(ctx);
        Ok(())
    }
}

impl DropMaterializedViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP MATERIALIZED VIEW ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        return self.view_name.restore(ctx);
        Ok(())
    }
}

impl DropPlacementPolicyStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "placement", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("DROP PLACEMENT POLICY ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.policy_name.o());
        Ok(())
    }
}

impl DropProcedureStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP PROCEDURE ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        self.procedure_name.restore(ctx)?;
        Ok(())
    }
}

impl DropQueryWatchStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("QUERY WATCH REMOVE ");
        {
            if !self.group_name_str.o().is_empty() {
                ctx.write_key_word("RESOURCE GROUP ");
                ctx.write_name(self.group_name_str.o());
            } else if self.group_name_expr.is_some() {
                ctx.write_key_word("RESOURCE GROUP ");
                nn!(self.group_name_expr.as_ref()).restore(ctx)?;
            } else {
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            }
        }
        Ok(())
    }
}

impl DropResourceGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_tidb_special_comment_flag() {
            return restore_stmt_in_special_comment(ctx, "resource_group", |ctx| self.restore(ctx));
        }
        ctx.write_key_word("DROP RESOURCE GROUP ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        ctx.write_name(self.resource_group_name.o());
        Ok(())
    }
}

impl DropSequenceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP SEQUENCE ");
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        for (i, sequence) in self.sequences.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            sequence.restore(ctx)?;
        }
        Ok(())
    }
}

impl DropStatisticsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP STATISTICS ");
        ctx.write_name(&self.stats_name);
        Ok(())
    }
}

impl DropStatsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DROP STATS ");
        for (index, table) in self.tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table.restore(ctx)?;
        }
        if self.is_global_stats {
            ctx.write_key_word(" GLOBAL");
            return Ok(());
        }
        if self.partition_names.len() != 0 {
            ctx.write_key_word(" PARTITION ");
        }
        for (i, partition) in self.partition_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            ctx.write_name(partition.o());
        }
        Ok(())
    }
}

impl DropTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_view {
            ctx.write_key_word("DROP VIEW ");
        } else {
            {
                let tag = self.temporary_keyword;
                if tag == TemporaryKeyword::None {
                    ctx.write_key_word("DROP TABLE ");
                } else if tag == TemporaryKeyword::Global {
                    ctx.write_key_word("DROP GLOBAL TEMPORARY TABLE ");
                } else if tag == TemporaryKeyword::Local {
                    ctx.write_key_word("DROP TEMPORARY TABLE ");
                }
            }
        }
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        for (index, table) in self.tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table.restore(ctx)?;
        }
        Ok(())
    }
}

impl DropUserStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_drop_role {
            ctx.write_key_word("DROP ROLE ");
        } else {
            ctx.write_key_word("DROP USER ");
        }
        if self.if_exists {
            ctx.write_key_word("IF EXISTS ");
        }
        for (i, v) in self.user_list.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl DynamicCalibrateResourceOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == DynamicCalibrateType::StartTime {
                ctx.write_key_word("START_TIME ");
                nn!(self.ts.as_ref()).restore(ctx)?;
            } else if tag == DynamicCalibrateType::EndTime {
                ctx.write_key_word("END_TIME ");
                nn!(self.ts.as_ref()).restore(ctx)?;
            } else if tag == DynamicCalibrateType::Duration {
                ctx.write_key_word("DURATION ");
                if self.str_value.len() > 0 {
                    ctx.write_string(&self.str_value);
                } else {
                    ctx.write_key_word("INTERVAL ");
                    nn!(self.ts.as_ref()).restore(ctx)?;
                    ctx.write_plain(" ");
                    ctx.write_key_word(&self.unit.as_text());
                }
            } else {
                return Err(Error::plain(&format_go(
                    "invalid DynamicCalibrateResourceOption: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl ExecuteStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("EXECUTE ");
        ctx.write_name(&self.name);
        if self.using_vars.len() > 0 {
            ctx.write_key_word(" USING ");
            for (i, val) in self.using_vars.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                val.restore(ctx)?;
            }
        }
        Ok(())
    }
}

impl ExistsSubqueryExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.not {
            ctx.write_key_word("NOT EXISTS ");
        } else {
            ctx.write_key_word("EXISTS ");
        }
        self.sel.restore(ctx)?;
        Ok(())
    }
}

impl ExplainForStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("EXPLAIN ");
        ctx.write_key_word("FORMAT ");
        ctx.write_plain("= ");
        ctx.write_string(&self.format);
        ctx.write_plain(" ");
        ctx.write_key_word("FOR ");
        ctx.write_key_word("CONNECTION ");
        ctx.write_plain(&itoa(self.connection_id));
        Ok(())
    }
}

impl ExplainStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if let Some(show_stmt) = self.stmt.as_ref().and_then(|x| x.pick::<P<ShowStmt>>()) {
            ctx.write_key_word("DESC ");
            nn!(show_stmt.table.as_ref()).restore(ctx)?;
            if show_stmt.column.is_some() {
                ctx.write_plain(" ");
                nn!(show_stmt.column.as_ref()).restore(ctx)?;
            }
            return Ok(());
        }
        ctx.write_key_word("EXPLAIN ");
        if self.analyze {
            ctx.write_key_word("ANALYZE ");
        }
        if self.explore {
            ctx.write_key_word("EXPLORE ");
            if !self.replayer_file.is_empty() {
                ctx.write_key_word("REPLAYER ");
                ctx.write_string(&self.replayer_file);
            } else if !self.sql_digest.is_empty() {
                ctx.write_string(&self.sql_digest);
            }
        } else if !self.analyze || !same(&to_lower(&self.format), "row") {
            ctx.write_key_word("FORMAT ");
            ctx.write_plain("= ");
            ctx.write_string(&self.format);
            ctx.write_plain(" ");
        }
        if !self.plan_digest.is_empty() {
            ctx.write_string(&self.plan_digest);
        }
        if self.stmt.is_some() {
            nn!(self.stmt.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl FTSQueryFieldExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.expr.restore(ctx)?;
        if !self.parser_name.is_empty() {
            ctx.write_key_word(" WITH PARSER ");
            ctx.write_key_word(&self.parser_name);
        }
        Ok(())
    }
}

impl FieldList {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        for (i, v) in self.fields.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl FieldsClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.terminated.is_none()
            && self.enclosed.is_none()
            && self.escaped.is_none()
            && self.defined_null_by.is_none()
        {
            return Ok(());
        }
        ctx.write_key_word(" FIELDS");
        if self.terminated.is_some() {
            ctx.write_key_word(" TERMINATED BY ");
            ctx.write_string(nn!(self.terminated.as_ref()));
        }
        if self.enclosed.is_some() {
            if self.opt_enclosed {
                ctx.write_key_word(" OPTIONALLY");
            }
            ctx.write_key_word(" ENCLOSED BY ");
            ctx.write_string(nn!(self.enclosed.as_ref()));
        }
        if self.escaped.is_some() {
            ctx.write_key_word(" ESCAPED BY ");
            ctx.write_string(nn!(self.escaped.as_ref()));
        }
        if self.defined_null_by.is_some() {
            ctx.write_key_word(" DEFINED NULL BY ");
            ctx.write_string(nn!(self.defined_null_by.as_ref()));
            if self.null_value_opt_enclosed {
                ctx.write_key_word(" OPTIONALLY ENCLOSED");
            }
        }
        Ok(())
    }
}

impl FlashBackDatabaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("FLASHBACK DATABASE ");
        ctx.write_name(self.db_name.o());
        if self.new_name.len() > 0 {
            ctx.write_key_word(" TO ");
            ctx.write_name(&self.new_name);
        }
        Ok(())
    }
}

impl FlashBackTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("FLASHBACK TABLE ");
        self.table.restore(ctx)?;
        if self.new_name.len() > 0 {
            ctx.write_key_word(" TO ");
            ctx.write_name(&self.new_name);
        }
        Ok(())
    }
}

impl FlashBackToTimestampStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("FLASHBACK ");
        if self.tables.len() != 0 {
            ctx.write_key_word("TABLE ");
            for (index, table) in self.tables.iter().enumerate() {
                let index = index as i64;
                if index != 0 {
                    ctx.write_plain(", ");
                }
                table.restore(ctx)?;
            }
        } else if !self.db_name.o().is_empty() {
            ctx.write_key_word("DATABASE ");
            ctx.write_name(self.db_name.o());
        } else {
            ctx.write_key_word("CLUSTER");
        }
        if self.flashback_tso == 0 {
            ctx.write_key_word(" TO TIMESTAMP ");
            nn!(self.flashback_ts.as_ref()).restore(ctx)?;
        } else {
            ctx.write_key_word(" TO TSO ");
            ctx.write_plain(&format_go("%d", &[Arg::U((self.flashback_tso) as u64)]));
        }
        Ok(())
    }
}

impl FlushStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("FLUSH ");
        if self.no_write_to_bin_log {
            ctx.write_key_word("NO_WRITE_TO_BINLOG ");
        }
        {
            let tag = self.tp;
            if tag == FlushStmtType::Tables {
                ctx.write_key_word("TABLES");
                for (i, v) in self.tables.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    v.restore(ctx)?;
                }
                if self.read_lock {
                    ctx.write_key_word(" WITH READ LOCK");
                }
            } else if tag == FlushStmtType::Privileges {
                ctx.write_key_word("PRIVILEGES");
            } else if tag == FlushStmtType::Status {
                ctx.write_key_word("STATUS");
            } else if tag == FlushStmtType::TiDBPlugin {
                ctx.write_key_word("TIDB PLUGINS");
                for (i, v) in self.plugins.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    ctx.write_plain(v);
                }
            } else if tag == FlushStmtType::Hosts {
                ctx.write_key_word("HOSTS");
            } else if tag == FlushStmtType::Logs {
                let mut log_type: Str = Default::default();
                {
                    let tag = self.log_type;
                    if tag == LogType::Default {
                        log_type = Str::from_static("LOGS");
                    } else if tag == LogType::Binary {
                        log_type = Str::from_static("BINARY LOGS");
                    } else if tag == LogType::Engine {
                        log_type = Str::from_static("ENGINE LOGS");
                    } else if tag == LogType::Error {
                        log_type = Str::from_static("ERROR LOGS");
                    } else if tag == LogType::General {
                        log_type = Str::from_static("GENERAL LOGS");
                    } else if tag == LogType::Slow {
                        log_type = Str::from_static("SLOW LOGS");
                    }
                }
                ctx.write_key_word(&log_type);
            } else if tag == FlushStmtType::ClientErrorsSummary {
                ctx.write_key_word("CLIENT_ERRORS_SUMMARY");
            } else if tag == FlushStmtType::StatsDelta {
                ctx.write_key_word("STATS_DELTA");
                for (i, obj) in self.flush_objects.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    obj.restore(ctx)?;
                }
                if self.is_cluster {
                    ctx.write_plain(" ");
                    ctx.write_key_word("CLUSTER");
                }
            } else {
                return Err(Error::plain("Unsupported type of FlushStmt"));
            }
        }
        Ok(())
    }
}

impl FrameBound {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.un_bounded {
            ctx.write_key_word("UNBOUNDED");
        }
        {
            let tag = self.type_;
            if tag == BoundType::CurrentRow {
                ctx.write_key_word("CURRENT ROW");
            } else if tag == BoundType::Preceding || tag == BoundType::Following {
                if self.unit != TimeUnitType::Invalid {
                    ctx.write_key_word("INTERVAL ");
                }
                if self.expr.is_some() {
                    nn!(self.expr.as_ref()).restore(ctx)?;
                }
                if self.unit != TimeUnitType::Invalid {
                    ctx.write_plain(" ");
                    ctx.write_key_word(&self.unit.as_text());
                }
                if self.type_ == BoundType::Preceding {
                    ctx.write_key_word(" PRECEDING");
                } else {
                    ctx.write_key_word(" FOLLOWING");
                }
            }
        }
        Ok(())
    }
}

impl FrameClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.type_;
            if tag == FrameType::Rows {
                ctx.write_key_word("ROWS");
            } else if tag == FrameType::Ranges {
                ctx.write_key_word("RANGE");
            } else {
                return Err(Error::plain("Unsupported window function frame type"));
            }
        }
        ctx.write_key_word(" BETWEEN ");
        self.extent.start.restore(ctx)?;
        ctx.write_key_word(" AND ");
        self.extent.end.restore(ctx)?;
        Ok(())
    }
}

impl FullTextIndexPartSpecification {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.column.restore(ctx)?;
        if self.parser_specs.len() == 0 {
            return Ok(());
        }
        ctx.write_key_word(" WITH ");
        ctx.write_plain("(");
        for (i, parser_spec) in self.parser_specs.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            parser_spec.restore(ctx)?;
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl FullTextParserSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.parser_type == FullTextParserType::Invalid && !self.parser_name.o().is_empty() {
            ctx.write_name(self.parser_name.o());
        } else {
            ctx.write_key_word(&self.parser_type.sql_name());
        }
        {
            let tag = self.parser_type;
            if tag == FullTextParserType::NgramV1 {
                return self.restore_ngram_params(ctx);
            } else if tag == FullTextParserType::PathHierarchyV1 {
                return self.restore_path_hierarchy_params(ctx);
            } else {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl FuncCallExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let name = self.fn_name.l().as_bytes();
        let arg = |i: usize| self.args.get(i).ok_or(crate::parse::Missing);
        let literal = match name {
            b"'tidb`.(dateliteral" => "DATE ",
            b"'tidb`.(timeliteral" => "TIME ",
            b"'tidb`.(timestampliteral" => "TIMESTAMP ",
            _ => "",
        };
        if !literal.is_empty() {
            ctx.write_plain(literal);
            return arg(0)?.restore(ctx);
        }
        if name == b"json_memberof" {
            let [a, b] = &self.args[..] else {
                return Err(Error::plain(
                    "Incorrect parameter count in the call to native function 'json_memberof'",
                ));
            };
            restore_under(ctx, a, MEMBER_OF, Side::Left)?;
            ctx.write_key_word(" MEMBER OF ");
            ctx.write_plain("(");
            restore_under(ctx, b, MEMBER_OF, Side::Right)?;
            ctx.write_plain(")");
            return Ok(());
        }
        if !self.schema.is_empty() {
            ctx.write_name(self.schema.o());
            ctx.write_plain(".");
        }
        let mut generic = self.tp == FuncCallExprType::Generic;
        // The form with key words needs the name of a sequence.
        if name == b"setval" && !self.args.is_empty() {
            generic |= !matches!(self.args[0], Expr::TableName(_));
        }
        let mut form = name;
        // A call of a quoted name can have any expression in place of the direction.
        if name == b"trim"
            && self.args.len() == 3
            && !matches!(self.args[2], Expr::TrimDirection(_))
        {
            generic = true;
            form = b"";
        }
        if generic {
            ctx.write_name(self.fn_name.o());
        } else {
            ctx.write_key_word(self.fn_name.o());
        }
        ctx.write_plain("(");
        let between = match form {
            b"convert" => " USING ",
            b"extract" => " FROM ",
            b"position" => " IN ",
            _ => "",
        };
        match form {
            b"convert" | b"extract" | b"position" => {
                arg(0)?.restore(ctx)?;
                ctx.write_key_word(between);
                arg(1)?.restore(ctx)?;
            }
            b"adddate" | b"subdate" | b"date_add" | b"date_sub" => {
                arg(0)?.restore(ctx)?;
                ctx.write_plain(", ");
                ctx.write_key_word("INTERVAL ");
                arg(1)?.restore(ctx)?;
                ctx.write_plain(" ");
                arg(2)?.restore(ctx)?;
            }
            b"trim" => {
                let n = self.args.len();
                if n == 3 {
                    arg(2)?.restore(ctx)?;
                    ctx.write_plain(" ");
                }
                if n == 2 || n == 3 {
                    arg(1)?.restore(ctx)?;
                    ctx.write_key_word(" FROM ");
                }
                if (1..=3).contains(&n) {
                    arg(0)?.restore(ctx)?;
                }
            }
            b"weight_string" => {
                arg(0)?.restore(ctx)?;
                if let [_, Expr::Value(tp), n] = &self.args[..] {
                    ctx.write_key_word(" AS ");
                    ctx.write_key_word(tp.get_string());
                    ctx.write_plain("(");
                    n.restore(ctx)?;
                    ctx.write_plain(")");
                }
            }
            _ => {
                for (i, a) in self.args.iter().enumerate() {
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    a.restore(ctx)?;
                }
            }
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl FuncCastExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.function_type;
            if tag == CastFunctionType::Function {
                ctx.write_key_word("CAST");
                ctx.write_plain("(");
                self.expr.restore(ctx)?;
                ctx.write_key_word(" AS ");
                nn!(self.tp.as_ref()).restore_as_cast_type(ctx, self.explicit_char_set);
                ctx.write_plain(")");
            } else if tag == CastFunctionType::ConvertFunction {
                ctx.write_key_word("CONVERT");
                ctx.write_plain("(");
                self.expr.restore(ctx)?;
                ctx.write_plain(", ");
                nn!(self.tp.as_ref()).restore_as_cast_type(ctx, self.explicit_char_set);
                ctx.write_plain(")");
            } else if tag == CastFunctionType::BinaryOperator {
                ctx.write_key_word("BINARY ");
                restore_expr_with_unary_op_parent(ctx, &self.expr)?;
            }
        }
        Ok(())
    }
}

impl GetFormatSelectorExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.selector.as_text());
        Ok(())
    }
}

impl GrantLevel {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.level;
            if tag == GrantLevelType::DB {
                if self.db_name.is_empty() {
                    ctx.write_plain("*");
                } else {
                    ctx.write_name(&self.db_name);
                    ctx.write_plain(".*");
                }
            } else if tag == GrantLevelType::Global {
                ctx.write_plain("*.*");
            } else if tag == GrantLevelType::Table {
                if !self.db_name.is_empty() {
                    ctx.write_name(&self.db_name);
                    ctx.write_plain(".");
                }
                ctx.write_name(&self.table_name);
            }
        }
        Ok(())
    }
}

impl GrantProxyStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("GRANT PROXY ON ");
        self.local_user.restore(ctx)?;
        ctx.write_key_word(" TO ");
        for (i, v) in self.external_users.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        if self.with_grant {
            ctx.write_key_word(" WITH GRANT OPTION");
        }
        Ok(())
    }
}

impl GrantRoleStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("GRANT ");
        if self.roles.len() > 0 {
            for (i, role) in self.roles.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                role.restore(ctx)?;
            }
        }
        ctx.write_key_word(" TO ");
        for (i, v) in self.users.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl GrantStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("GRANT ");
        for (i, v) in self.privs.iter().enumerate() {
            let i = i as i64;
            if i != 0 && v.priv_ != PrivilegeType::Unset {
                ctx.write_plain(", ");
            } else if v.priv_ == PrivilegeType::Unset {
                ctx.write_plain(" ");
            }
            v.restore(ctx)?;
        }
        ctx.write_key_word(" ON ");
        if self.object_type != ObjectTypeType::None {
            self.object_type.restore(ctx)?;
            ctx.write_plain(" ");
        }
        self.level.restore(ctx)?;
        ctx.write_key_word(" TO ");
        for (i, v) in self.users.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        if !self.auth_token_or_tls_options.is_empty() {
            if self.auth_token_or_tls_options.len() != 0 {
                ctx.write_key_word(" REQUIRE ");
            }
            for (i, option) in self.auth_token_or_tls_options.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_key_word(" AND ");
                }
                option.restore(ctx)?;
            }
        }
        if self.with_grant {
            ctx.write_key_word(" WITH GRANT OPTION");
        }
        Ok(())
    }
}

impl GroupByClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("GROUP BY ");
        for (i, v) in self.items.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            v.restore(ctx)?;
        }
        if self.rollup {
            ctx.write_key_word(" WITH ROLLUP");
        }
        Ok(())
    }
}

impl HavingClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("HAVING ");
        self.expr.restore(ctx)?;
        Ok(())
    }
}

impl HelpStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("HELP ");
        ctx.write_string(&self.topic);
        Ok(())
    }
}

impl HintTable {
    pub fn restore(&self, ctx: &mut RestoreCtx) {
        if !ctx.flags.has_without_schema_name_flag() {
            if !self.db_name.l().is_empty() {
                ctx.write_name(self.db_name.o());
                ctx.write_key_word(".");
            }
        }
        ctx.write_name(self.table_name.o());
        if !self.qb_name.l().is_empty() {
            ctx.write_key_word("@");
            ctx.write_name(self.qb_name.o());
        }
        if self.partition_list.len() > 0 {
            ctx.write_key_word(" PARTITION");
            ctx.write_plain("(");
            for (i, p_) in self.partition_list.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(p_.o());
            }
            ctx.write_plain(")");
        }
    }
}

impl ImportIntoActionStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.tp != ImportIntoActionTp::ImportIntoCancel {
            return Err(Error::plain(&format_go(
                "invalid IMPORT INTO action type: %s",
                &[Arg::S(bytes(self.tp.as_str()))],
            )));
        }
        ctx.write_key_word("CANCEL IMPORT JOB ");
        ctx.write_plain(&format_go("%d", &[Arg::I((self.job_id) as i64)]));
        Ok(())
    }
}

impl ImportIntoStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("IMPORT INTO ");
        self.table.restore(ctx)?;
        if self.columns_and_user_vars.len() != 0 {
            ctx.write_plain(" (");
            for (i, c) in self.columns_and_user_vars.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                c.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        if !self.column_assignments.is_empty() {
            ctx.write_key_word(" SET");
            for (i, assign) in self.column_assignments.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                ctx.write_plain(" ");
                assign.restore(ctx)?;
            }
        }
        ctx.write_key_word(" FROM ");
        if self.select.is_some() {
            nn!(self.select.as_ref()).restore(ctx)?;
        } else {
            ctx.write_string(&self.path);
            if self.format.is_some() {
                ctx.write_key_word(" FORMAT ");
                ctx.write_string(nn!(self.format.as_ref()));
            }
        }
        if self.options.len() > 0 {
            ctx.write_key_word(" WITH");
            for (i, option) in self.options.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                ctx.write_plain(" ");
                option.restore(ctx)?;
            }
        }
        Ok(())
    }
}

impl IndexHint {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut index_hint_type = "";
        {
            let tag = self.hint_type;
            if tag == IndexHintType::Use {
                index_hint_type = "USE INDEX";
            } else if tag == IndexHintType::Ignore {
                index_hint_type = "IGNORE INDEX";
            } else if tag == IndexHintType::Force {
                index_hint_type = "FORCE INDEX";
            } else if tag == IndexHintType::OrderIndex {
                index_hint_type = "ORDER INDEX";
            } else if tag == IndexHintType::NoOrderIndex {
                index_hint_type = "NO ORDER INDEX";
            } else {
                return Err(Error::plain("IndexHintType has an error while matching"));
            }
        }
        let mut index_hint_scope = "";
        {
            let tag = self.hint_scope;
            if tag == IndexHintScope::Scan {
                index_hint_scope = "";
            } else if tag == IndexHintScope::Join {
                index_hint_scope = " FOR JOIN";
            } else if tag == IndexHintScope::OrderBy {
                index_hint_scope = " FOR ORDER BY";
            } else if tag == IndexHintScope::GroupBy {
                index_hint_scope = " FOR GROUP BY";
            } else {
                return Err(Error::plain("IndexHintScope has an error while matching"));
            }
        }
        ctx.write_key_word(index_hint_type);
        ctx.write_key_word(index_hint_scope);
        ctx.write_plain(" (");
        for (i, value) in self.index_names.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(", ");
            }
            ctx.write_name(value.o());
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl IndexLockAndAlgorithm {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut has_prev_option = false;
        if self.algorithm_tp != AlgorithmType::Default {
            ctx.write_key_word("ALGORITHM");
            ctx.write_plain(" = ");
            ctx.write_key_word(&self.algorithm_tp.as_text());
            has_prev_option = true;
        }
        if self.lock_tp != LockType::Default {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("LOCK");
            ctx.write_plain(" = ");
            ctx.write_key_word(&self.lock_tp.as_text());
        }
        Ok(())
    }
}

impl IndexOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut has_prev_option = false;
        if self.add_columnar_replica_on_demand > 0 {
            ctx.write_key_word("ADD_COLUMNAR_REPLICA_ON_DEMAND");
            has_prev_option = true;
        }
        if self.primary_key_tp != PrimaryKeyType::Default {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word_with_special_comments(
                "clustered_index",
                &self.primary_key_tp.as_text(),
            );
            has_prev_option = true;
        }
        if self.key_block_size > 0 {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("KEY_BLOCK_SIZE");
            ctx.write_plain(&format_go("=%d", &[Arg::U((self.key_block_size) as u64)]));
            has_prev_option = true;
        }
        if self.tp != IndexType::Invalid {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("USING ");
            ctx.write_plain(&self.tp.as_text());
            has_prev_option = true;
        }
        if self.full_text_parser.is_some() {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("WITH PARSER ");
            nn!(self.full_text_parser.as_ref()).restore(ctx)?;
            has_prev_option = true;
        }
        if !self.comment.is_empty() {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("COMMENT ");
            ctx.write_string(&self.comment);
            has_prev_option = true;
        }
        if self.global {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            let _ = ctx.write_with_special_comments("global_index", |ctx| {
                ctx.write_key_word("GLOBAL");
                Ok(())
            });
            has_prev_option = true;
        }
        if self.visibility != IndexVisibility::Default {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            {
                let tag = self.visibility;
                if tag == IndexVisibility::Visible {
                    ctx.write_key_word("VISIBLE");
                } else if tag == IndexVisibility::Invisible {
                    ctx.write_key_word("INVISIBLE");
                }
            }
            has_prev_option = true;
        }
        if self.split_opt.is_some() {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_with_special_comments("pre_split", |ctx| {
                ctx.write_key_word("PRE_SPLIT_REGIONS");
                ctx.write_plain(" = ");
                if nn!(self.split_opt.as_ref()).num != 0
                    && nn!(self.split_opt.as_ref()).lower.len() == 0
                {
                    ctx.write_plain(&format_go(
                        "%d",
                        &[Arg::I((nn!(self.split_opt.as_ref()).num) as i64)],
                    ));
                } else {
                    ctx.write_plain("(");
                    nn!(self.split_opt.as_ref()).restore(ctx)?;
                    ctx.write_plain(")");
                }
                Ok(())
            })?;
            has_prev_option = true;
        } else if self.auto_pre_split {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_with_special_comments("auto_presplit", |ctx| {
                ctx.write_key_word("PRE_SPLIT_REGIONS");
                ctx.write_plain(" = ");
                ctx.write_key_word("AUTO");
                Ok(())
            })?;
            has_prev_option = true;
        }
        if !self.secondary_engine_attr.is_empty() {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("SECONDARY_ENGINE_ATTRIBUTE");
            ctx.write_plain(" = ");
            ctx.write_string(&self.secondary_engine_attr);
        }
        if self.condition.is_some() {
            if has_prev_option {
                ctx.write_plain(" ");
            }
            ctx.write_key_word("WHERE ");
            nn!(self.condition.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl IndexPartSpecification {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.expr.is_some() {
            ctx.write_plain("(");
            nn!(self.expr.as_ref()).restore(ctx)?;
            ctx.write_plain(")");
            if self.desc {
                ctx.write_plain(" DESC");
            }
            return Ok(());
        }
        nn!(self.column.as_ref()).restore(ctx)?;
        if self.length > 0 {
            ctx.write_plain(&format_go("(%d)", &[Arg::I((self.length) as i64)]));
        }
        if self.desc {
            ctx.write_plain(" DESC");
        }
        Ok(())
    }
}

impl InsertStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_replace {
            ctx.write_key_word("REPLACE ");
        } else {
            ctx.write_key_word("INSERT ");
        }
        if self.table_hints.len() != 0 {
            ctx.write_plain("/*+ ");
            for (i, table_hint) in self.table_hints.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(" ");
                }
                table_hint.restore(ctx)?;
            }
            ctx.write_plain("*/ ");
        }
        self.priority.restore(ctx)?;
        if self.priority != PriorityEnum::NoPriority {
            ctx.write_plain(" ");
        }
        if self.ignore_err {
            ctx.write_key_word("IGNORE ");
        }
        ctx.write_key_word("INTO ");
        nn!(self.table.as_ref()).restore(ctx)?;
        if self.partition_names.len() != 0 {
            ctx.write_key_word(" PARTITION");
            ctx.write_plain("(");
            for (i, _) in self.partition_names.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(nn!(item(&self.partition_names, i)).o());
            }
            ctx.write_plain(")");
        }
        if self.setlist {
            if self.lists.len() != 1 {
                return Err(Error::plain(&format_go(
                    "Expect len(InsertStmt.Lists)[%d] == 1 for SET x=y",
                    &[Arg::I((self.lists.len() as i64) as i64)],
                )));
            }
            if nn!(item(&self.lists, 0)).len() != self.columns.len() {
                return Err(Error::plain(&format_go(
                    "Expect len(InsertStmt.Columns)[%d] == len(InsertStmt.Lists[0])[%d] for SET x=y",
                    &[
                        Arg::I((self.columns.len() as i64) as i64),
                        Arg::I((nn!(item(&self.lists, 0)).len() as i64) as i64),
                    ],
                )));
            }
            ctx.write_key_word(" SET ");
            for (i, v) in nn!(item(&self.lists, 0)).iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                let mut v = &(Assignment {
                    column: P::new(nn!(item(&self.columns, i)).clone()),
                    expr: v.clone(),
                });
                v.restore(ctx)?;
            }
        } else {
            if !self.columns.is_empty() || self.no_columns {
                ctx.write_plain(" (");
                for (i, v) in self.columns.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    {
                        v.restore(ctx)?;
                    }
                }
                ctx.write_plain(")");
            }
            if !self.lists.is_empty() {
                ctx.write_key_word(" VALUES ");
                for (i, row) in self.lists.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_plain("(");
                    for (j, v) in row.iter().enumerate() {
                        let j = j as i64;
                        if j != 0 {
                            ctx.write_plain(",");
                        }
                        v.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                }
            }
        }
        if self.select.is_some() {
            ctx.write_plain(" ");
            match nn!(self.select.as_ref()) {
                ResultSet::Select(v) => {
                    v.restore(ctx)?;
                }
                ResultSet::SetOpr(v) => {
                    v.restore(ctx)?;
                }
                _ => {
                    return Err(Error::plain(&format_go(
                        "Incorrect type for InsertStmt.Select: %T",
                        &[Arg::S(b"node")],
                    )));
                }
            }
        }
        {
            let mut as_name = self.row_alias.o();
            if !as_name.is_empty() {
                ctx.write_key_word(" AS ");
                ctx.write_name(&as_name);
                if self.column_aliases.len() > 0 {
                    ctx.write_plain("(");
                    for (i, col) in self.column_aliases.iter().enumerate() {
                        let i = i as i64;
                        if i > 0 {
                            ctx.write_plain(", ");
                        }
                        ctx.write_name(col.o());
                    }
                    ctx.write_plain(")");
                }
            }
        }
        if !self.on_duplicate.is_empty() {
            ctx.write_key_word(" ON DUPLICATE KEY UPDATE ");
            for (i, v) in self.on_duplicate.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                v.restore(ctx)?;
            }
        }
        if self.returning.len() > 0 {
            ctx.write_key_word(" RETURNING ");
            restore_returning_fields(ctx, &self.returning)?;
        }
        Ok(())
    }
}

impl IsNullExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, &self.expr, Op::IsNull as u8, Side::Left)?;
        if self.not {
            ctx.write_key_word(" IS NOT NULL");
        } else {
            ctx.write_key_word(" IS NULL");
        }
        Ok(())
    }
}

impl IsTruthExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut parent_op = Op::IsFalsity;
        if self.true_ > 0 {
            parent_op = Op::IsTruth;
        }
        restore_under(ctx, &self.expr, parent_op as u8, Side::Left)?;
        if self.not {
            ctx.write_key_word(" IS NOT");
        } else {
            ctx.write_key_word(" IS");
        }
        if self.true_ > 0 {
            ctx.write_key_word(" TRUE");
        } else {
            ctx.write_key_word(" FALSE");
        }
        Ok(())
    }
}

impl JSONSumCrc32Expr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("JSON_SUM_CRC32");
        ctx.write_plain("(");
        self.expr.restore(ctx)?;
        ctx.write_key_word(" AS ");
        nn!(self.tp.as_ref()).restore_as_cast_type(ctx, self.explicit_char_set);
        ctx.write_plain(")");
        Ok(())
    }
}

impl Join {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let left = nn!(self.left.as_ref());
        let left_join = if let ResultSet::Join(j) = left {
            Some(j)
        } else {
            None
        };
        let comma = left_join.is_some_and(|j| {
            j.right.is_none()
                && matches!(&j.left, Some(ResultSet::TableSource(t)) if matches!(t.source, ResultSet::Select(_) | ResultSet::SetOpr(_)))
        });
        let parens = left_join.is_some() && !comma;
        if parens {
            ctx.write_plain("(");
        }
        left.restore(ctx)?;
        if parens {
            ctx.write_plain(")");
        }
        let Some(right) = &self.right else {
            return Ok(());
        };
        if self.natural_join {
            ctx.write_key_word(" NATURAL");
        }
        match self.tp {
            JoinType::LeftJoin => ctx.write_key_word(" LEFT"),
            JoinType::RightJoin => ctx.write_key_word(" RIGHT"),
            JoinType::FullJoin => ctx.write_key_word(" FULL OUTER"),
            _ => {}
        }
        if self.straight_join {
            ctx.write_key_word(" STRAIGHT_JOIN ");
        } else if comma {
            ctx.write_plain(", ");
        } else {
            ctx.write_key_word(" JOIN ");
        }
        let parens = matches!(right, ResultSet::Join(_));
        if parens {
            ctx.write_plain("(");
        }
        right.restore(ctx)?;
        if parens {
            ctx.write_plain(")");
        }
        if let Some(on) = &self.on {
            ctx.write_plain(" ");
            on.restore(ctx)?;
        }
        if !self.using.is_empty() {
            ctx.write_key_word(" USING ");
            ctx.write_plain("(");
            for (i, c) in self.using.iter().enumerate() {
                if i != 0 {
                    ctx.write_plain(",");
                }
                c.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl KillStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("KILL");
        if self.tidb_extension {
            ctx.write_key_word(" TIDB");
        }
        if self.query {
            ctx.write_key_word(" QUERY");
        }
        if self.expr.is_some() {
            ctx.write_key_word(" ");
            nn!(self.expr.as_ref()).restore(ctx)?;
        } else {
            ctx.write_plain(&format_go(" %d", &[Arg::U((self.connection_id) as u64)]));
        }
        Ok(())
    }
}

impl Limit {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("LIMIT ");
        if self.offset.is_some() {
            nn!(self.offset.as_ref()).restore(ctx)?;
            ctx.write_plain(",");
        }
        self.count.restore(ctx)?;
        Ok(())
    }
}

impl LinesClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.starting.is_none() && self.terminated.is_none() {
            return Ok(());
        }
        ctx.write_key_word(" LINES");
        if self.starting.is_some() {
            ctx.write_key_word(" STARTING BY ");
            ctx.write_string(nn!(self.starting.as_ref()));
        }
        if self.terminated.is_some() {
            ctx.write_key_word(" TERMINATED BY ");
            ctx.write_string(nn!(self.terminated.as_ref()));
        }
        Ok(())
    }
}

impl LoadDataOpt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.value.is_none() {
            ctx.write_plain(&self.name);
        } else {
            ctx.write_plain(&(concat(&[bytes(&self.name), bytes("=")])));
            nn!(self.value.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl LoadDataStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("LOAD DATA ");
        if self.low_priority {
            ctx.write_key_word("LOW_PRIORITY ");
        }
        {
            let tag = self.file_loc_ref;
            if tag == FileLocRefTp::ServerOrRemote {
            } else if tag == FileLocRefTp::Client {
                ctx.write_key_word("LOCAL ");
            }
        }
        ctx.write_key_word("INFILE ");
        ctx.write_string(&self.path);
        if self.format.is_some() {
            ctx.write_key_word(" FORMAT ");
            ctx.write_string(nn!(self.format.as_ref()));
        }
        if self.on_duplicate == OnDuplicateKeyHandlingType::Replace {
            ctx.write_key_word(" REPLACE");
        } else if self.on_duplicate == OnDuplicateKeyHandlingType::Ignore {
            ctx.write_key_word(" IGNORE");
        }
        ctx.write_key_word(" INTO TABLE ");
        self.table.restore(ctx)?;
        if self.charset.is_some() {
            ctx.write_key_word(" CHARACTER SET ");
            ctx.write_plain(nn!(self.charset.as_ref()));
        }
        if self.fields_info.is_some() {
            let _ = nn!(self.fields_info.as_ref()).restore(ctx);
        }
        if self.lines_info.is_some() {
            let _ = nn!(self.lines_info.as_ref()).restore(ctx);
        }
        if self.ignore_lines.is_some() {
            ctx.write_key_word(" IGNORE ");
            ctx.write_plain(&format_go(
                "%d",
                &[Arg::U((nn!(self.ignore_lines.clone())) as u64)],
            ));
            ctx.write_key_word(" LINES");
        }
        if self.columns_and_user_vars.len() != 0 {
            ctx.write_plain(" (");
            for (i, c) in self.columns_and_user_vars.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                c.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        if !self.column_assignments.is_empty() {
            ctx.write_key_word(" SET");
            for (i, assign) in self.column_assignments.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                ctx.write_plain(" ");
                assign.restore(ctx)?;
            }
        }
        if self.options.len() > 0 {
            ctx.write_key_word(" WITH");
            for (i, option) in self.options.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                ctx.write_plain(" ");
                option.restore(ctx)?;
            }
        }
        Ok(())
    }
}

impl LoadStatsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("LOAD STATS ");
        ctx.write_string(&self.path);
        Ok(())
    }
}

impl LockStatsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("LOCK STATS ");
        for (index, table) in self.tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table.restore(ctx)?;
        }
        Ok(())
    }
}

impl LockTablesStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("LOCK TABLES ");
        for (i, tl) in self.table_locks.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            tl.table.restore(ctx)?;
            ctx.write_key_word(&(concat(&[bytes(" "), bytes(&tl.type_.as_text())])));
        }
        Ok(())
    }
}

impl MLogAccumulationAlertClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ALERT ROWS ");
        ctx.write_plain(&format_go("%d", &[Arg::I((self.rows) as i64)]));
        Ok(())
    }
}

impl MLogPurgeClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PURGE");
        if self.immediate {
            ctx.write_key_word(" IMMEDIATE");
            return Ok(());
        }
        if self.start_with.is_some() {
            ctx.write_key_word(" START WITH ");
            nn!(self.start_with.as_ref()).restore(ctx)?;
        }
        if self.next.is_some() {
            ctx.write_key_word(" NEXT ");
            nn!(self.next.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl MViewRefreshClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.method.as_text());
        if self.start_with.is_some() {
            ctx.write_key_word(" START WITH ");
            nn!(self.start_with.as_ref()).restore(ctx)?;
        }
        if self.next.is_some() {
            ctx.write_key_word(" NEXT ");
            nn!(self.next.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl MatchAgainst {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("MATCH");
        ctx.write_plain(" (");
        for (i, v) in self.column_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            v.restore(ctx)?;
        }
        ctx.write_plain(") ");
        ctx.write_key_word("AGAINST");
        ctx.write_plain(" (");
        self.against.restore(ctx)?;
        if self.modifier.is_boolean_mode() {
            ctx.write_plain(" IN BOOLEAN MODE");
            if self.modifier.with_query_expansion() {
                return Err(Error::plain("BOOLEAN MODE doesn't support QUERY EXPANSION"));
            }
        } else if self.modifier.with_query_expansion() {
            ctx.write_plain(" WITH QUERY EXPANSION");
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl MaxValueExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("MAXVALUE");
        Ok(())
    }
}

impl NonTransactionalDMLStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("BATCH ");
        if self.shard_column.is_some() {
            ctx.write_key_word("ON ");
            nn!(self.shard_column.as_ref()).restore(ctx)?;
            ctx.write_plain(" ");
        }
        ctx.write_key_word("LIMIT ");
        ctx.write_plain(&format_go("%d ", &[Arg::U((self.limit) as u64)]));
        if self.dry_run == 2 {
            ctx.write_key_word("DRY RUN ");
        }
        if self.dry_run == 1 {
            ctx.write_key_word("DRY RUN QUERY ");
        }
        self.dml_stmt.restore(ctx)?;
        Ok(())
    }
}

impl OnCondition {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ON ");
        self.expr.restore(ctx)?;
        Ok(())
    }
}

impl OnDeleteOpt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.refer_opt != ReferOptionType::NoOption {
            ctx.write_key_word("ON DELETE ");
            ctx.write_key_word(&self.refer_opt.as_text());
        }
        Ok(())
    }
}

impl OnUpdateOpt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.refer_opt != ReferOptionType::NoOption {
            ctx.write_key_word("ON UPDATE ");
            ctx.write_key_word(&self.refer_opt.as_text());
        }
        Ok(())
    }
}

impl OptimizeTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("OPTIMIZE ");
        if self.no_write_to_bin_log {
            ctx.write_key_word("NO_WRITE_TO_BINLOG ");
        }
        ctx.write_key_word("TABLE ");
        for (index, table) in self.tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table.restore(ctx)?;
        }
        Ok(())
    }
}

impl OrderByClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ORDER BY ");
        for (i, item) in self.items.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            item.restore(ctx)?;
        }
        Ok(())
    }
}

impl ParenthesesExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_restore_skip_redundant_parentheses()
            && can_restore_without_parentheses(ctx, &self.expr)
        {
            self.expr.restore(ctx)?;
            return Ok(());
        }
        ctx.write_plain("(");
        restore_with_reset_parent_context(ctx, |ctx| {
            return self.expr.restore(ctx);
            Ok(())
        })?;
        ctx.write_plain(")");
        Ok(())
    }
}

impl PartitionByClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PARTITION BY ");
        for (i, v) in self.items.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl PartitionDefinition {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PARTITION ");
        ctx.write_name(self.name.o());
        self.clause.restore_inner(ctx)?;
        for (i, opt) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            opt.restore(ctx)?;
        }
        if self.sub.len() > 0 {
            ctx.write_plain(" (");
            for (i, spd) in self.sub.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                spd.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl PartitionMethod {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.linear {
            ctx.write_key_word("LINEAR ");
        }
        ctx.write_key_word(&self.tp.as_text());
        if self.key_algorithm.is_some() {
            ctx.write_key_word(" ALGORITHM");
            ctx.write_plain(&format_go(
                " = %d",
                &[Arg::U((nn!(self.key_algorithm.as_ref()).type_) as u64)],
            ));
        }
        {
            if self.tp == PartitionType::SystemTime {
                if self.expr.is_some() && self.unit != TimeUnitType::Invalid {
                    ctx.write_key_word(" INTERVAL ");
                    nn!(self.expr.as_ref()).restore(ctx)?;
                    ctx.write_plain(" ");
                    ctx.write_key_word(&self.unit.as_text());
                }
                if self.limit > 0 {
                    ctx.write_key_word(" LIMIT ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.limit) as u64)]));
                }
            } else if self.expr.is_some() {
                ctx.write_plain(" (");
                nn!(self.expr.as_ref()).restore(ctx)?;
                ctx.write_plain(")");
            } else {
                if self.tp == PartitionType::Range || self.tp == PartitionType::List {
                    ctx.write_key_word(" COLUMNS");
                }
                ctx.write_plain(" (");
                for (i, col) in self.column_names.iter().enumerate() {
                    let i = i as i64;
                    if i > 0 {
                        ctx.write_plain(",");
                    }
                    col.restore(ctx)?;
                }
                ctx.write_plain(")");
            }
        }
        if self.interval.is_some() {
            ctx.write_plain(" INTERVAL (");
            let _ = nn!(nn!(self.interval.as_ref()).interval_expr.expr.as_ref()).restore(ctx);
            if nn!(self.interval.as_ref()).interval_expr.time_unit != TimeUnitType::Invalid {
                ctx.write_plain(" ");
                ctx.write_key_word(
                    &nn!(self.interval.as_ref())
                        .interval_expr
                        .time_unit
                        .as_text(),
                );
            }
            ctx.write_plain(")");
            if nn!(self.interval.as_ref()).first_range_end.is_some() {
                ctx.write_plain(" FIRST PARTITION LESS THAN (");
                let _ = nn!(nn!(self.interval.as_ref()).first_range_end.as_ref()).restore(ctx);
                ctx.write_plain(")");
            }
            if nn!(self.interval.as_ref()).last_range_end.is_some() {
                ctx.write_plain(" LAST PARTITION LESS THAN (");
                let _ = nn!(nn!(self.interval.as_ref()).last_range_end.as_ref()).restore(ctx);
                ctx.write_plain(")");
            }
            if nn!(self.interval.as_ref()).null_part {
                ctx.write_plain(" NULL PARTITION");
            }
            if nn!(self.interval.as_ref()).max_val_part {
                ctx.write_plain(" MAXVALUE PARTITION");
            }
        }
        Ok(())
    }
}

impl PartitionOptions {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PARTITION BY ");
        self.partition_method.restore(ctx)?;
        if self.partition_method.num > 0 && self.definitions.len() == 0 {
            ctx.write_key_word(" PARTITIONS ");
            ctx.write_plain(&format_go(
                "%d",
                &[Arg::U((self.partition_method.num) as u64)],
            ));
        }
        if self.sub.is_some() {
            ctx.write_key_word(" SUBPARTITION BY ");
            nn!(self.sub.as_ref()).restore(ctx)?;
            if nn!(self.sub.as_ref()).num > 0 {
                ctx.write_key_word(" SUBPARTITIONS ");
                ctx.write_plain(&format_go(
                    "%d",
                    &[Arg::U((nn!(self.sub.as_ref()).num) as u64)],
                ));
            }
        }
        if self.definitions.len() > 0 {
            ctx.write_plain(" (");
            for (i, def) in self.definitions.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(",");
                }
                def.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        if self.update_indexes.len() > 0 {
            ctx.write_plain(" UPDATE INDEXES (");
            for (i, update) in self.update_indexes.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(",");
                }
                ctx.write_name(&update.name);
                if update.option.is_some() && nn!(update.option.as_ref()).global {
                    ctx.write_plain(" GLOBAL");
                } else {
                    ctx.write_plain(" LOCAL");
                }
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl PasswordOrLockOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.type_;
            if tag == 1 {
                ctx.write_key_word("PASSWORD EXPIRE");
            } else if tag == 2 {
                ctx.write_key_word("PASSWORD EXPIRE DEFAULT");
            } else if tag == 3 {
                ctx.write_key_word("PASSWORD EXPIRE NEVER");
            } else if tag == 4 {
                ctx.write_key_word("PASSWORD EXPIRE INTERVAL");
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.count) as i64)]));
                ctx.write_key_word(" DAY");
            } else if tag == 9 {
                ctx.write_key_word("ACCOUNT LOCK");
            } else if tag == 10 {
                ctx.write_key_word("ACCOUNT UNLOCK");
            } else if tag == 11 {
                ctx.write_key_word("FAILED_LOGIN_ATTEMPTS");
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.count) as i64)]));
            } else if tag == 12 {
                ctx.write_key_word("PASSWORD_LOCK_TIME");
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.count) as i64)]));
            } else if tag == 13 {
                ctx.write_key_word("PASSWORD_LOCK_TIME UNBOUNDED");
            } else if tag == 5 {
                ctx.write_key_word("PASSWORD HISTORY");
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.count) as i64)]));
            } else if tag == 6 {
                ctx.write_key_word("PASSWORD HISTORY DEFAULT");
            } else if tag == 7 {
                ctx.write_key_word("PASSWORD REUSE INTERVAL");
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.count) as i64)]));
                ctx.write_key_word(" DAY");
            } else if tag == 8 {
                ctx.write_key_word("PASSWORD REUSE INTERVAL DEFAULT");
            } else {
                return Err(Error::plain(&format_go(
                    "Unsupported PasswordOrLockOption.Type %d",
                    &[Arg::I((self.type_) as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl PatternInExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, &self.expr, Op::In as u8, Side::Left)?;
        if self.not {
            ctx.write_key_word(" NOT IN ");
        } else {
            ctx.write_key_word(" IN ");
        }
        if self.sel.is_some() {
            nn!(self.sel.as_ref()).restore(ctx)?;
        } else {
            ctx.write_plain("(");
            for (i, expr) in self.list.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(",");
                }
                expr.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl PatternLikeOrIlikeExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, nn!(self.expr.as_ref()), Op::Like as u8, Side::Left)?;
        if self.is_like {
            if self.not {
                ctx.write_key_word(" NOT LIKE ");
            } else {
                ctx.write_key_word(" LIKE ");
            }
        } else {
            if self.not {
                ctx.write_key_word(" NOT ILIKE ");
            } else {
                ctx.write_key_word(" ILIKE ");
            }
        }
        restore_under(ctx, &self.pattern, Op::Like as u8, Side::Right)?;
        if self.escape_explicit
            && (self.escape != b'\\' || ctx.flags.has_restore_for_expression_key())
        {
            ctx.write_key_word(" ESCAPE ");
            if self.escape == 0 {
                ctx.write_string("");
            } else {
                ctx.write_string(&char_str(self.escape));
            }
        }
        Ok(())
    }
}

impl PatternRegexpExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, &self.expr, Op::Regexp as u8, Side::Left)?;
        if self.not {
            ctx.write_key_word(" NOT REGEXP ");
        } else {
            ctx.write_key_word(" REGEXP ");
        }
        restore_under(ctx, &self.pattern, Op::Regexp as u8, Side::Right)?;
        Ok(())
    }
}

impl PlacementOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if ctx.flags.has_skip_placement_rule_for_restore_flag() {
            return Ok(());
        }
        let mut fn_ = |ctx: &mut RestoreCtx| -> Result<(), Error> {
            {
                let tag = self.tp;
                if tag == PlacementOptionType::PrimaryRegion {
                    ctx.write_key_word("PRIMARY_REGION ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::Regions {
                    ctx.write_key_word("REGIONS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::FollowerCount {
                    ctx.write_key_word("FOLLOWERS ");
                    ctx.write_plain("= ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                } else if tag == PlacementOptionType::VoterCount {
                    ctx.write_key_word("VOTERS ");
                    ctx.write_plain("= ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                } else if tag == PlacementOptionType::LearnerCount {
                    ctx.write_key_word("LEARNERS ");
                    ctx.write_plain("= ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                } else if tag == PlacementOptionType::Schedule {
                    ctx.write_key_word("SCHEDULE ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::Constraints {
                    ctx.write_key_word("CONSTRAINTS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::LeaderConstraints {
                    ctx.write_key_word("LEADER_CONSTRAINTS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::FollowerConstraints {
                    ctx.write_key_word("FOLLOWER_CONSTRAINTS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::VoterConstraints {
                    ctx.write_key_word("VOTER_CONSTRAINTS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::LearnerConstraints {
                    ctx.write_key_word("LEARNER_CONSTRAINTS ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else if tag == PlacementOptionType::Policy {
                    ctx.write_key_word("PLACEMENT POLICY ");
                    ctx.write_plain("= ");
                    ctx.write_name(&self.str_value);
                } else if tag == PlacementOptionType::SurvivalPreferences {
                    ctx.write_key_word("SURVIVAL_PREFERENCES ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                } else {
                    return Err(Error::plain(&format_go(
                        "invalid PlacementOption: %d",
                        &[Arg::I(self.tp as i64)],
                    )));
                }
            }
            Ok(())
        };
        return ctx.write_with_special_comments("placement", fn_);
        Ok(())
    }
}

impl PlanReplayerStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.load {
            ctx.write_key_word("PLAN REPLAYER LOAD ");
            ctx.write_string(&self.file);
            return Ok(());
        }
        if self.capture {
            ctx.write_key_word("PLAN REPLAYER CAPTURE ");
            ctx.write_string(&self.sql_digest);
            ctx.write_key_word(" ");
            ctx.write_string(&self.plan_digest);
            return Ok(());
        }
        if self.remove {
            ctx.write_key_word("PLAN REPLAYER CAPTURE REMOVE ");
            ctx.write_string(&self.sql_digest);
            ctx.write_key_word(" ");
            ctx.write_string(&self.plan_digest);
            return Ok(());
        }
        ctx.write_key_word("PLAN REPLAYER DUMP ");
        if self.historical_stats_info.is_some() {
            ctx.write_key_word("WITH STATS ");
            nn!(self.historical_stats_info.as_ref()).restore(ctx)?;
            ctx.write_key_word(" ");
        }
        if self.analyze {
            ctx.write_key_word("EXPLAIN ANALYZE ");
        } else {
            ctx.write_key_word("EXPLAIN ");
        }
        if self.stmt_list.len() > 0 {
            ctx.write_plain("(");
            for (i, s) in self.stmt_list.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_string(s);
            }
            ctx.write_plain(")");
            return Ok(());
        }
        if self.stmt.is_none() {
            if self.file.len() > 0 {
                ctx.write_string(&self.file);
                return Ok(());
            }
            ctx.write_key_word("SLOW QUERY");
            if self.where_.is_some() {
                ctx.write_key_word(" WHERE ");
                nn!(self.where_.as_ref()).restore(ctx)?;
            }
            if self.order_by.is_some() {
                ctx.write_key_word(" ");
                nn!(self.order_by.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_key_word(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            return Ok(());
        }
        nn!(self.stmt.as_ref()).restore(ctx)?;
        Ok(())
    }
}

impl PositionExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_plain(&format_go("%d", &[Arg::I((self.n) as i64)]));
        Ok(())
    }
}

impl PrepareStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PREPARE ");
        ctx.write_name(&self.name);
        ctx.write_key_word(" FROM ");
        if !self.sql_text.is_empty() {
            ctx.write_string(&self.sql_text);
            return Ok(());
        }
        if self.sql_var.is_some() {
            nn!(self.sql_var.as_ref()).restore(ctx)?;
            return Ok(());
        }
        return Err(Error::plain("An error occurred while restore PrepareStmt"));
        Ok(())
    }
}

impl PrivElem {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self.priv_ {
            PrivilegeType::AllPriv => ctx.write_key_word("ALL"),
            PrivilegeType::ExtendedPriv => ctx.write_key_word(&self.name),
            p => match mysql::PRIVILEGES.iter().find(|x| x.0 == p as i64) {
                Some(x) => ctx.write_key_word(x.1),
                None => return Err(Error::plain("Undefined privilege type")),
            },
        }
        if !self.cols.is_empty() {
            ctx.write_plain(" (");
            for (i, c) in self.cols.iter().enumerate() {
                if i != 0 {
                    ctx.write_plain(",");
                }
                c.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl ProcedureBlock {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("BEGIN ");
        for procedure_var in &self.procedure_vars {
            procedure_var.restore(ctx)?;
            ctx.write_plain(";");
        }
        for procedure_proc_stmt in &self.procedure_proc_stmts {
            procedure_proc_stmt.restore(ctx)?;
            ctx.write_plain(";");
        }
        ctx.write_key_word(" END");
        Ok(())
    }
}

impl ProcedureCloseCur {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CLOSE ");
        ctx.write_key_word(&self.cur_name);
        Ok(())
    }
}

impl ProcedureCursor {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DECLARE ");
        ctx.write_key_word(&self.cur_name);
        ctx.write_key_word(" CURSOR FOR ");
        self.selectstring.restore(ctx)?;
        Ok(())
    }
}

impl ProcedureDecl {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DECLARE ");
        for (i, name) in self.decl_names.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            ctx.write_name(name);
        }
        ctx.write_plain(" ");
        ctx.write_key_word(&self.decl_type.compact_str());
        if self.decl_default.is_some() {
            ctx.write_key_word(" DEFAULT ");
            nn!(self.decl_default.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl ProcedureElseBlock {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ELSE ");
        for stmt in &self.procedure_if_stmts {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        Ok(())
    }
}

impl ProcedureElseIfBlock {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ELSEIF ");
        self.procedure_if_stmt.restore(ctx)?;
        Ok(())
    }
}

impl ProcedureErrorCon {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.error_con;
            if tag == 0 {
                ctx.write_key_word("SQLWARNING");
            } else if tag == 1 {
                ctx.write_key_word("NOT FOUND");
            } else if tag == 2 {
                ctx.write_key_word("SQLEXCEPTION");
            }
        }
        Ok(())
    }
}

impl ProcedureErrorControl {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("DECLARE ");
        {
            let tag = self.control_handle;
            if tag == 0 {
                ctx.write_key_word("CONTINUE ");
            } else if tag == 1 {
                ctx.write_key_word("EXIT ");
            }
        }
        ctx.write_key_word("HANDLER FOR ");
        for (i, error_info) in self.error_con.iter().enumerate() {
            let i = i as i64;
            error_info.restore(ctx)?;
            if (i + 1) != self.error_con.len() as i64 {
                ctx.write_plain(", ");
            }
        }
        ctx.write_plain(" ");
        self.operate.restore(ctx)?;
        Ok(())
    }
}

impl ProcedureErrorState {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SQLSTATE ");
        ctx.write_string(&self.code_status);
        Ok(())
    }
}

impl ProcedureErrorVal {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_plain(&itoa(self.error_num));
        Ok(())
    }
}

impl ProcedureFetchInto {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("FETCH ");
        ctx.write_key_word(&self.cur_name);
        ctx.write_key_word(" INTO ");
        for (i, var_name) in self.variables.iter().enumerate() {
            let i = i as i64;
            ctx.write_key_word(var_name);
            if (i + 1) < self.variables.len() as i64 {
                ctx.write_key_word(", ");
            }
        }
        Ok(())
    }
}

impl ProcedureIfBlock {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.if_expr.restore(ctx)?;
        ctx.write_key_word(" THEN ");
        for stmt in &self.procedure_if_stmts {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        if self.procedure_else_stmt.is_some() {
            nn!(self.procedure_else_stmt.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl ProcedureIfInfo {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("IF ");
        self.if_body.restore(ctx)?;
        ctx.write_key_word("END IF");
        Ok(())
    }
}

impl ProcedureInfo {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CREATE PROCEDURE ");
        if self.if_not_exists {
            ctx.write_key_word("IF NOT EXISTS ");
        }
        self.procedure_name.restore(ctx)?;
        ctx.write_plain("(");
        for (i, procedure_param) in self.procedure_param.iter().enumerate() {
            let i = i as i64;
            if i > 0 {
                ctx.write_plain(",");
            }
            procedure_param.restore(ctx)?;
        }
        ctx.write_plain(") ");
        nn!(self.procedure_body.as_ref()).restore(ctx)?;
        Ok(())
    }
}

impl ProcedureJump {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_leave {
            ctx.write_key_word("LEAVE ");
        } else {
            ctx.write_key_word("ITERATE ");
        }
        ctx.write_string(&self.name);
        Ok(())
    }
}

impl ProcedureLabelBlock {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_name(&self.label_name);
        ctx.write_key_word(": ");
        self.block.restore(ctx)?;
        if self.label_error {
            return Err(Error::plain(&format_go(
                "the same label has different names,begin: %s,end: %s",
                &[
                    Arg::S(bytes(&self.label_name)),
                    Arg::S(bytes(&self.label_end)),
                ],
            )));
        }
        ctx.write_key_word(" ");
        ctx.write_name(&self.label_name);
        Ok(())
    }
}

impl ProcedureLabelLoop {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_name(&self.label_name);
        ctx.write_key_word(": ");
        self.block.restore(ctx)?;
        if self.label_error {
            return Err(Error::plain(&format_go(
                "the same label has different names,begin: %s,end: %s",
                &[
                    Arg::S(bytes(&self.label_name)),
                    Arg::S(bytes(&self.label_end)),
                ],
            )));
        }
        ctx.write_key_word(" ");
        ctx.write_name(&self.label_name);
        Ok(())
    }
}

impl ProcedureOpenCur {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("OPEN ");
        ctx.write_key_word(&self.cur_name);
        Ok(())
    }
}

impl ProcedureRepeatStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("REPEAT ");
        for stmt in &self.body {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        ctx.write_key_word("UNTIL ");
        self.condition.restore(ctx)?;
        ctx.write_key_word(" END REPEAT");
        Ok(())
    }
}

impl ProcedureWhileStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WHILE ");
        self.condition.restore(ctx)?;
        ctx.write_key_word(" DO ");
        for stmt in &self.body {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        ctx.write_key_word("END WHILE");
        Ok(())
    }
}

impl PurgeMaterializedViewLogStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("PURGE MATERIALIZED VIEW LOG ON ");
        return self.table.restore(ctx);
        Ok(())
    }
}

impl QueryWatchOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == QueryWatchOptionType::ResourceGroup {
                return nn!(self.resource_group_option.as_ref()).restore_inner(ctx);
            } else if tag == QueryWatchOptionType::Action {
                return nn!(self.action_option.as_ref()).restore(ctx);
            } else if tag == QueryWatchOptionType::Type {
                return nn!(self.text_option.as_ref()).restore(ctx);
            }
        }
        Ok(())
    }
}

impl QueryWatchTextOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.type_specified {
            ctx.write_key_word("SQL TEXT ");
            ctx.write_key_word(&self.type_.as_text());
            ctx.write_key_word(" TO ");
        } else {
            {
                let tag = self.type_;
                if tag == RunawayWatchType::Similar {
                    ctx.write_key_word("SQL DIGEST ");
                } else if tag == RunawayWatchType::Plan {
                    ctx.write_key_word("PLAN DIGEST ");
                }
            }
        }
        self.pattern_expr.restore(ctx)?;
        Ok(())
    }
}

impl RecommendIndexStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RECOMMEND INDEX");
        {
            let tag = &self.action;
            if same(tag, "run") || same(tag, "return") {
                if same(&self.action, "return") {
                    ctx.write_key_word(" RETURN RESULT");
                } else {
                    ctx.write_key_word(" RUN");
                }
                if !self.sql.is_empty() || same(&self.action, "return") {
                    ctx.write_key_word(" FOR ");
                    ctx.write_string(&self.sql);
                }
                if self.options.len() > 0 {
                    ctx.write_key_word(" WITH ");
                    for (i, opt) in self.options.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        ctx.write_key_word(&opt.option);
                        ctx.write_plain(" = ");
                        opt.value.restore(ctx)?;
                    }
                }
            } else if same(tag, "show") {
                ctx.write_key_word(" SHOW OPTION");
            } else if same(tag, "apply") {
                ctx.write_key_word(" APPLY ");
                ctx.write_key_word(&format_go("%d", &[Arg::I((self.id) as i64)]));
            } else if same(tag, "ignore") {
                ctx.write_key_word(" IGNORE ");
                ctx.write_key_word(&format_go("%d", &[Arg::I((self.id) as i64)]));
            } else if same(tag, "set") {
                ctx.write_key_word(" SET ");
                for (i, opt) in self.options.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    ctx.write_key_word(&opt.option);
                    ctx.write_plain(" = ");
                    opt.value.restore(ctx)?;
                }
            }
        }
        Ok(())
    }
}

impl RecoverTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RECOVER TABLE ");
        if self.table.is_some() {
            nn!(self.table.as_ref()).restore(ctx)?;
            if self.job_num > 0 {
                ctx.write_plain(&format_go(" %d", &[Arg::I((self.job_num) as i64)]));
            }
        } else {
            ctx.write_key_word("BY JOB ");
            ctx.write_plain(&format_go("%d", &[Arg::I((self.job_id) as i64)]));
        }
        Ok(())
    }
}

impl ReferenceDef {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            ctx.write_key_word("REFERENCES ");
            self.table.restore(ctx)?;
        }
        if !self.index_part_specifications.is_empty() {
            ctx.write_plain("(");
            for (i, index_col_names) in self.index_part_specifications.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(", ");
                }
                index_col_names.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        if self.match_ != MatchType::None {
            ctx.write_key_word(" MATCH ");
            {
                let tag = self.match_;
                if tag == MatchType::Full {
                    ctx.write_key_word("FULL");
                } else if tag == MatchType::Partial {
                    ctx.write_key_word("PARTIAL");
                } else if tag == MatchType::Simple {
                    ctx.write_key_word("SIMPLE");
                }
            }
        }
        if self.on_delete.refer_opt != ReferOptionType::NoOption {
            ctx.write_plain(" ");
            self.on_delete.restore(ctx)?;
        }
        if self.on_update.refer_opt != ReferOptionType::NoOption {
            ctx.write_plain(" ");
            self.on_update.restore(ctx)?;
        }
        Ok(())
    }
}

impl RefreshMaterializedViewStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("REFRESH MATERIALIZED VIEW ");
        self.view_name.restore(ctx)?;
        if self.with_async_mode {
            ctx.write_key_word(" WITH ASYNC MODE");
        }
        ctx.write_plain(" ");
        ctx.write_key_word(&self.type_.as_text());
        if self.type_ == RefreshMaterializedViewType::Complete {
            {
                let tag = self.complete_type;
                if tag == RefreshMaterializedViewCompleteType::InPlace {
                    ctx.write_key_word(" IN PLACE");
                } else if tag == RefreshMaterializedViewCompleteType::OutOfPlace {
                    ctx.write_key_word(" OUT OF PLACE");
                } else if tag == RefreshMaterializedViewCompleteType::DeltaApply {
                    ctx.write_key_word(" DELTA APPLY");
                } else {
                    return Err(Error::plain(
                        "RefreshMaterializedViewStmt: COMPLETE refresh mode must be specified explicitly",
                    ));
                }
            }
        }
        if self.as_of.is_some() {
            ctx.write_plain(" ");
            nn!(self.as_of.as_ref()).restore(ctx)?;
        }
        {
            let tag = self.observe_type;
            if tag == RefreshMaterializedViewObserveType::DryRun {
                ctx.write_key_word(" DRY RUN");
            } else if tag == RefreshMaterializedViewObserveType::Profile {
                ctx.write_key_word(" WITH PROFILE");
            }
        }
        Ok(())
    }
}

impl RefreshStatsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("REFRESH STATS ");
        for (index, refresh_object) in self.refresh_objects.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            refresh_object.restore(ctx)?;
        }
        if self.refresh_mode.is_some() {
            {
                let tag = nn!(self.refresh_mode.clone());
                if tag == RefreshStatsMode::Lite {
                    ctx.write_plain(" ");
                    ctx.write_key_word("LITE");
                } else if tag == RefreshStatsMode::Full {
                    ctx.write_plain(" ");
                    ctx.write_key_word("FULL");
                } else {
                    return Err(Error::plain(&format_go(
                        "invalid refresh stats mode: %d",
                        &[Arg::I(nn!(self.refresh_mode.clone()) as i64)],
                    )));
                }
            }
        }
        if self.is_cluster_wide {
            ctx.write_plain(" ");
            ctx.write_key_word("CLUSTER");
        }
        Ok(())
    }
}

impl ReleaseSavepointStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RELEASE SAVEPOINT ");
        ctx.write_plain(&self.name);
        Ok(())
    }
}

impl RenameTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RENAME TABLE ");
        for (index, table2table) in self.table_to_tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table2table.restore(ctx)?;
        }
        Ok(())
    }
}

impl RenameUserStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RENAME USER ");
        for (index, user2user) in self.user_to_users.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            user2user.restore(ctx)?;
        }
        Ok(())
    }
}

impl RepairAffinityTableGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ADMIN REPAIR AFFINITY TABLE GROUP ");
        ctx.write_name(self.group_name.o());
        if self.force {
            ctx.write_key_word(" FORCE");
        }
        Ok(())
    }
}

impl RepairTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ADMIN REPAIR TABLE ");
        self.table.restore(ctx)?;
        ctx.write_plain(" ");
        self.create_stmt.restore(ctx)?;
        Ok(())
    }
}

impl ResourceGroupBackgroundOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.type_;
            if tag == BackgroundOptionType::TaskNames {
                ctx.write_key_word("TASK_TYPES");
                ctx.write_plain(" = ");
                ctx.write_string(&self.str_value);
            } else if tag == BackgroundOptionType::UtilizationLimit {
                ctx.write_key_word("UTILIZATION_LIMIT");
                ctx.write_plain(" = ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else {
                return Err(Error::plain(&format_go(
                    "unknown ResourceGroupBackgroundOption: %d",
                    &[Arg::I(self.type_ as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl ResourceGroupNameOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(" RESOURCE GROUP ");
        ctx.write_name(&self.value);
        Ok(())
    }
}

impl ResourceGroupOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == ResourceUnitType::RURate {
                ctx.write_key_word("RU_PER_SEC ");
                ctx.write_plain("= ");
                if self.burstable == BurstableType::Unlimited {
                    ctx.write_key_word("UNLIMITED");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == ResourceUnitType::Priority {
                ctx.write_key_word("PRIORITY ");
                ctx.write_plain("= ");
                ctx.write_key_word(&priority_value_to_name(self.uint_value));
            } else if tag == ResourceUnitType::CPU {
                ctx.write_key_word("CPU ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == ResourceUnitType::IOReadBandwidth {
                ctx.write_key_word("IO_READ_BANDWIDTH ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == ResourceUnitType::IOWriteBandwidth {
                ctx.write_key_word("IO_WRITE_BANDWIDTH ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == ResourceUnitType::Burstable {
                ctx.write_key_word("BURSTABLE ");
                ctx.write_plain("= ");
                {
                    let tag = self.burstable;
                    if tag == BurstableType::Disable {
                        ctx.write_plain("OFF");
                    } else if tag == BurstableType::Moderated {
                        ctx.write_plain("MODERATED");
                    } else if tag == BurstableType::Unlimited {
                        ctx.write_plain("UNLIMITED");
                    }
                }
            } else if tag == ResourceUnitType::GroupRunaway {
                ctx.write_plain("QUERY_LIMIT ");
                ctx.write_plain("= ");
                if self.runaway_option_list.len() > 0 {
                    ctx.write_plain("(");
                    for (i, option) in self.runaway_option_list.iter().enumerate() {
                        let i = i as i64;
                        if i > 0 {
                            ctx.write_plain(" ");
                        }
                        option.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                } else {
                    ctx.write_plain("NULL");
                }
            } else if tag == ResourceUnitType::GroupBackground {
                ctx.write_plain("BACKGROUND ");
                ctx.write_plain("= ");
                if self.background_options.len() > 0 {
                    ctx.write_plain("(");
                    for (i, option) in self.background_options.iter().enumerate() {
                        let i = i as i64;
                        if i > 0 {
                            ctx.write_plain(", ");
                        }
                        option.restore(ctx)?;
                    }
                    ctx.write_plain(")");
                } else {
                    ctx.write_plain("NULL");
                }
            } else {
                return Err(Error::plain(&format_go(
                    "invalid ResourceGroupOption: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl ResourceGroupRunawayActionOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ACTION ");
        ctx.write_plain("= ");
        {
            let tag = self.type_;
            if tag == RunawayActionType::None
                || tag == RunawayActionType::DryRun
                || tag == RunawayActionType::Cooldown
                || tag == RunawayActionType::Kill
            {
                ctx.write_key_word(&self.type_.as_text());
            } else if tag == RunawayActionType::SwitchGroup {
                let mut switch_group = self.switch_group_name.o();
                if switch_group.len() == 0 {
                    return Err(Error::plain(
                        "SWITCH_GROUP runaway watch action requires a non-empty group name",
                    ));
                }
                ctx.write_key_word("SWITCH_GROUP");
                ctx.write_plain("(");
                ctx.write_name(&switch_group);
                ctx.write_plain(")");
            }
        }
        Ok(())
    }
}

impl ResourceGroupRunawayOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == RunawayOptionType::Rule {
                let _ = nn!(self.rule_option.as_ref()).restore_inner(ctx);
            } else if tag == RunawayOptionType::Action {
                let _ = nn!(self.action_option.as_ref()).restore(ctx);
            } else if tag == RunawayOptionType::Watch {
                let _ = nn!(self.watch_option.as_ref()).restore_inner(ctx);
            } else {
                return Err(Error::plain(&format_go(
                    "invalid ResourceGroupRunawayOption: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl ResourceOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.type_;
            if tag == 1 {
                ctx.write_key_word("MAX_QUERIES_PER_HOUR ");
            } else if tag == 2 {
                ctx.write_key_word("MAX_UPDATES_PER_HOUR ");
            } else if tag == 3 {
                ctx.write_key_word("MAX_CONNECTIONS_PER_HOUR ");
            } else if tag == 4 {
                ctx.write_key_word("MAX_USER_CONNECTIONS ");
            } else {
                return Err(Error::plain(&format_go(
                    "Unsupported ResourceOption.Type %d",
                    &[Arg::I((self.type_) as i64)],
                )));
            }
        }
        ctx.write_plain(&format_go("%d", &[Arg::I((self.count) as i64)]));
        Ok(())
    }
}

impl RestartStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RESTART");
        Ok(())
    }
}

impl RevokeRoleStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("REVOKE ");
        for (i, role) in self.roles.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            role.restore(ctx)?;
        }
        ctx.write_key_word(" FROM ");
        for (i, v) in self.users.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl RevokeStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("REVOKE ");
        for (i, v) in self.privs.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        ctx.write_key_word(" ON ");
        if self.object_type != ObjectTypeType::None {
            self.object_type.restore(ctx)?;
            ctx.write_plain(" ");
        }
        self.level.restore(ctx)?;
        ctx.write_key_word(" FROM ");
        for (i, v) in self.users.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl RoleIdentity {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_name(&self.username);
        if !self.hostname.is_empty() {
            ctx.write_plain("@");
            ctx.write_name(&self.hostname);
        }
        Ok(())
    }
}

impl RollbackStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ROLLBACK");
        if !self.savepoint_name.is_empty() {
            ctx.write_plain(" TO ");
            ctx.write_plain(&self.savepoint_name);
        }
        self.completion_type.restore(ctx)?;
        Ok(())
    }
}

impl RowExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("ROW");
        ctx.write_plain("(");
        for (i, v) in self.values.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            v.restore(ctx)?;
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl SavepointStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SAVEPOINT ");
        ctx.write_plain(&self.name);
        Ok(())
    }
}

impl SearchCaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CASE ");
        for stmt in &self.when_cases {
            stmt.restore(ctx)?;
        }
        if !self.else_cases.is_empty() {
            ctx.write_key_word(" ELSE ");
            for stmt in &self.else_cases {
                stmt.restore(ctx)?;
                ctx.write_key_word(";");
            }
        }
        ctx.write_key_word(" END CASE");
        Ok(())
    }
}

impl SearchWhenThenStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WHEN ");
        self.expr.restore(ctx)?;
        ctx.write_key_word(" THEN ");
        for stmt in &self.procedure_stmts {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        Ok(())
    }
}

impl SelectField {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.wild_card.is_some() {
            nn!(self.wild_card.as_ref()).restore(ctx)?;
        }
        if self.expr.is_some() {
            nn!(self.expr.as_ref()).restore(ctx)?;
        }
        {
            let mut as_name = self.as_name.o();
            if !as_name.is_empty() {
                ctx.write_key_word(" AS ");
                ctx.write_name(&as_name);
            }
        }
        Ok(())
    }
}

impl SelectIntoOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.tp == SelectIntoType::Vars {
            ctx.write_key_word("INTO ");
            for (i, v) in self.vars.iter().enumerate() {
                let i = i as i64;
                if i > 0 {
                    ctx.write_plain(",");
                }
                v.restore(ctx)?;
            }
            return Ok(());
        }
        if self.tp != SelectIntoType::Outfile {
            return Err(Error::plain("Unsupported SelectionInto type"));
        }
        ctx.write_key_word("INTO OUTFILE ");
        ctx.write_string(&self.file_name);
        if self.fields_info.is_some() {
            nn!(self.fields_info.as_ref()).restore(ctx)?;
        }
        if self.lines_info.is_some() {
            nn!(self.lines_info.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl SelectStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let names = ctx.cte_names.len();
        let r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.with_before_braces {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            if self.is_in_braces {
                ctx.write_plain("(");
            }
            if !self.with_before_braces && self.with.is_some() {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            ctx.write_key_word(&self.kind.as_text());
            ctx.write_plain(" ");
            {
                let tag = self.kind;
                if tag == SelectStmtKind::Select {
                    if nn!(self.select_stmt_opts.as_ref()).priority > PriorityEnum::NoPriority {
                        ctx.write_key_word(priority_name(
                            nn!(self.select_stmt_opts.as_ref()).priority,
                        ));
                        ctx.write_plain(" ");
                    }
                    if nn!(self.select_stmt_opts.as_ref()).sql_small_result {
                        ctx.write_key_word("SQL_SMALL_RESULT ");
                    }
                    if nn!(self.select_stmt_opts.as_ref()).sql_big_result {
                        ctx.write_key_word("SQL_BIG_RESULT ");
                    }
                    if nn!(self.select_stmt_opts.as_ref()).sql_buffer_result {
                        ctx.write_key_word("SQL_BUFFER_RESULT ");
                    }
                    if !nn!(self.select_stmt_opts.as_ref()).sql_cache {
                        ctx.write_key_word("SQL_NO_CACHE ");
                    }
                    if nn!(self.select_stmt_opts.as_ref()).calc_found_rows {
                        ctx.write_key_word("SQL_CALC_FOUND_ROWS ");
                    }
                    if self.table_hints.len() != 0 {
                        ctx.write_plain("/*+ ");
                        for (i, table_hint) in self.table_hints.iter().enumerate() {
                            let i = i as i64;
                            if i != 0 {
                                ctx.write_plain(" ");
                            }
                            table_hint.restore(ctx)?;
                        }
                        ctx.write_plain("*/ ");
                    }
                    if self.distinct {
                        ctx.write_key_word("DISTINCT ");
                    } else if nn!(self.select_stmt_opts.as_ref()).explicit_all {
                        ctx.write_key_word("ALL ");
                    }
                    if nn!(self.select_stmt_opts.as_ref()).straight_join {
                        ctx.write_key_word("STRAIGHT_JOIN ");
                    }
                    {
                        for (i, field) in self.fields.fields.iter().enumerate() {
                            let i = i as i64;
                            if i != 0 {
                                ctx.write_plain(",");
                            }
                            {
                                field.restore(ctx)?;
                            }
                        }
                    }
                    if self.from.is_some() {
                        ctx.write_key_word(" FROM ");
                        {
                            nn!(self.from.as_ref()).restore(ctx)?;
                        }
                    }
                    if self.from.is_none() && self.where_.is_some() {
                        ctx.write_key_word(" FROM DUAL");
                    }
                    if self.where_.is_some() {
                        ctx.write_key_word(" WHERE ");
                        nn!(self.where_.as_ref()).restore(ctx)?;
                    }
                    if self.group_by.is_some() {
                        ctx.write_plain(" ");
                        nn!(self.group_by.as_ref()).restore(ctx)?;
                    }
                    if self.having.is_some() {
                        ctx.write_plain(" ");
                        nn!(self.having.as_ref()).restore(ctx)?;
                    }
                    if !self.window_specs.is_empty() {
                        ctx.write_key_word(" WINDOW ");
                        for (i, windows_spec) in self.window_specs.iter().enumerate() {
                            let i = i as i64;
                            if i != 0 {
                                ctx.write_plain(",");
                            }
                            windows_spec.restore(ctx)?;
                        }
                    }
                } else if tag == SelectStmtKind::Table {
                    nn!(self.from.as_ref()).restore(ctx)?;
                } else if tag == SelectStmtKind::Values {
                    for (i, v) in self.lists.iter().enumerate() {
                        let i = i as i64;
                        v.restore(ctx)?;
                        if i != (self.lists.len() as i64 - 1) {
                            ctx.write_plain(", ");
                        }
                    }
                }
            }
            if self.order_by.is_some() {
                ctx.write_plain(" ");
                nn!(self.order_by.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_plain(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            if self.lock_info.is_some() {
                ctx.write_plain(" ");
                {
                    let tag = nn!(self.lock_info.as_ref()).lock_type;
                    if tag == SelectLockType::None {
                    } else if tag == SelectLockType::ForUpdateNoWait {
                        ctx.write_key_word("for update");
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                        ctx.write_key_word(" nowait");
                    } else if tag == SelectLockType::ForUpdateWaitN {
                        ctx.write_key_word("for update");
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                        ctx.write_key_word(" wait");
                        ctx.write_plain(&format_go(
                            " %d",
                            &[Arg::U((nn!(self.lock_info.as_ref()).wait_sec) as u64)],
                        ));
                    } else if tag == SelectLockType::ForShareNoWait {
                        ctx.write_key_word("for share");
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                        ctx.write_key_word(" nowait");
                    } else if tag == SelectLockType::ForUpdateSkipLocked {
                        ctx.write_key_word("for update");
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                        ctx.write_key_word(" skip locked");
                    } else if tag == SelectLockType::ForShareSkipLocked {
                        ctx.write_key_word("for share");
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                        ctx.write_key_word(" skip locked");
                    } else {
                        ctx.write_key_word(&nn!(self.lock_info.as_ref()).lock_type.as_text());
                        if nn!(self.lock_info.as_ref()).tables.len() != 0 {
                            ctx.write_key_word(" OF ");
                            let _ = restore_tables(ctx, &nn!(self.lock_info.as_ref()).tables);
                        }
                    }
                }
            }
            if self.select_into_opt.is_some() {
                ctx.write_plain(" ");
                nn!(self.select_into_opt.as_ref()).restore(ctx)?;
            }
            Ok(())
        })(ctx);
        ctx.cte_names.truncate(names);
        if self.is_in_braces {
            ctx.write_plain(")");
        }
        r
    }
}

impl SequenceOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == SequenceOptionType::IncrementBy {
                ctx.write_key_word("INCREMENT BY ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else if tag == SequenceOptionType::StartWith {
                ctx.write_key_word("START WITH ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else if tag == SequenceOptionType::NoMinValue {
                ctx.write_key_word("NO MINVALUE");
            } else if tag == SequenceOptionType::MinValue {
                ctx.write_key_word("MINVALUE ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else if tag == SequenceOptionType::NoMaxValue {
                ctx.write_key_word("NO MAXVALUE");
            } else if tag == SequenceOptionType::MaxValue {
                ctx.write_key_word("MAXVALUE ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else if tag == SequenceOptionType::NoCache {
                ctx.write_key_word("NOCACHE");
            } else if tag == SequenceOptionType::Cache {
                ctx.write_key_word("CACHE ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else if tag == SequenceOptionType::NoCycle {
                ctx.write_key_word("NOCYCLE");
            } else if tag == SequenceOptionType::Cycle {
                ctx.write_key_word("CYCLE");
            } else if tag == SequenceOptionType::Restart {
                ctx.write_key_word("RESTART");
            } else if tag == SequenceOptionType::RestartWith {
                ctx.write_key_word("RESTART WITH ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.int_value) as i64)]));
            } else {
                return Err(Error::plain(&format_go(
                    "invalid SequenceOption: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl SetBindingStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET ");
        ctx.write_key_word("BINDING ");
        {
            let tag = self.binding_status_type;
            if tag == BindingStatusType::Enabled {
                ctx.write_key_word("ENABLED ");
            } else if tag == BindingStatusType::Disabled {
                ctx.write_key_word("DISABLED ");
            }
        }
        ctx.write_key_word("FOR ");
        if self.origin_node.is_none() {
            ctx.write_key_word("SQL DIGEST ");
            ctx.write_string(&self.sql_digest);
        } else {
            nn!(self.origin_node.as_ref()).restore(ctx)?;
            if self.hinted_node.is_some() {
                ctx.write_key_word(" USING ");
                nn!(self.hinted_node.as_ref()).restore(ctx)?;
            }
        }
        Ok(())
    }
}

impl SetCollationExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        restore_under(ctx, &self.expr, COLLATE, Side::Left)?;
        ctx.write_key_word(" COLLATE ");
        ctx.write_plain(&self.collate);
        Ok(())
    }
}

impl SetConfigStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET CONFIG ");
        if !self.type_.is_empty() {
            ctx.write_key_word(&self.type_);
        } else {
            ctx.write_string(&self.instance);
        }
        ctx.write_plain(" ");
        ctx.write_key_word(&self.name);
        ctx.write_plain(" = ");
        return self.value.restore(ctx);
        Ok(())
    }
}

impl SetDefaultRoleStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET DEFAULT ROLE");
        {
            let tag = self.set_role_opt;
            if tag == SetRoleStmtType::None {
                ctx.write_key_word(" NONE");
            } else if tag == SetRoleStmtType::All {
                ctx.write_key_word(" ALL");
            }
        }
        for (i, role) in self.role_list.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            role.restore(ctx)?;
            if i != (self.role_list.len() as i64 - 1) {
                ctx.write_plain(",");
            }
        }
        ctx.write_plain(" TO");
        for (i, user) in self.user_list.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            user.restore(ctx)?;
            if i != (self.user_list.len() as i64 - 1) {
                ctx.write_plain(",");
            }
        }
        Ok(())
    }
}

impl SetOprSelectList {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let names = ctx.cte_names.len();
        let r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.with.is_some() {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            for (i, stmt) in self.selects.iter().enumerate() {
                let i = i as i64;
                match &stmt {
                    SetOprNode::Select(select_stmt) => {
                        if i != 0 {
                            ctx.write_key_word(
                                &(concat(&[
                                    bytes(
                                        &(concat(&[
                                            bytes(" "),
                                            bytes(
                                                &nn!(select_stmt.after_set_operator.as_ref())
                                                    .as_text(),
                                            ),
                                        ])),
                                    ),
                                    bytes(" "),
                                ])),
                            );
                        }
                        select_stmt.restore(ctx)?;
                    }
                    SetOprNode::SetOprSelectList(select_stmt) => {
                        if i != 0 {
                            ctx.write_key_word(
                                &(concat(&[
                                    bytes(
                                        &(concat(&[
                                            bytes(" "),
                                            bytes(
                                                &nn!(select_stmt.after_set_operator.as_ref())
                                                    .as_text(),
                                            ),
                                        ])),
                                    ),
                                    bytes(" "),
                                ])),
                            );
                        }
                        ctx.write_plain("(");
                        select_stmt.restore(ctx)?;
                        ctx.write_plain(")");
                    }
                    _ => {}
                }
            }
            if self.order_by.is_some() {
                ctx.write_plain(" ");
                nn!(self.order_by.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_plain(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            Ok(())
        })(ctx);
        ctx.cte_names.truncate(names);
        r
    }
}

impl SetOprStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let names = ctx.cte_names.len();
        let r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.with.is_some() {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            if self.is_in_braces {
                ctx.write_plain("(");
            }
            self.select_list.restore(ctx)?;
            if self.order_by.is_some() {
                ctx.write_plain(" ");
                nn!(self.order_by.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_plain(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            Ok(())
        })(ctx);
        ctx.cte_names.truncate(names);
        if self.is_in_braces {
            ctx.write_plain(")");
        }
        r
    }
}

impl SetPwdStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET PASSWORD");
        if self.user.is_some() {
            ctx.write_key_word(" FOR ");
            nn!(self.user.as_ref()).restore(ctx)?;
        }
        ctx.write_plain("=");
        ctx.write_string(&self.password);
        if self.retain_current_password {
            ctx.write_key_word(" RETAIN CURRENT PASSWORD");
        }
        Ok(())
    }
}

impl SetResourceGroupStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET RESOURCE GROUP ");
        ctx.write_name(self.name.o());
        Ok(())
    }
}

impl SetRoleStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET ROLE");
        {
            let tag = self.set_role_opt;
            if tag == SetRoleStmtType::Default {
                ctx.write_key_word(" DEFAULT");
            } else if tag == SetRoleStmtType::None {
                ctx.write_key_word(" NONE");
            } else if tag == SetRoleStmtType::All {
                ctx.write_key_word(" ALL");
            } else if tag == SetRoleStmtType::AllExcept {
                ctx.write_key_word(" ALL EXCEPT");
            }
        }
        for (i, role) in self.role_list.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            role.restore(ctx)?;
            if i != (self.role_list.len() as i64 - 1) {
                ctx.write_plain(",");
            }
        }
        Ok(())
    }
}

impl SetSessionStatesStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET SESSION_STATES ");
        ctx.write_string(&self.session_states);
        Ok(())
    }
}

impl SetStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SET ");
        for (i, v) in self.variables.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            v.restore(ctx)?;
        }
        Ok(())
    }
}

impl ShowSlow {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == ShowSlowType::Recent {
                ctx.write_key_word("RECENT ");
            } else if tag == ShowSlowType::Top {
                ctx.write_key_word("TOP ");
                {
                    let tag = self.kind;
                    if tag == ShowSlowKind::Default {
                    } else if tag == ShowSlowKind::Internal {
                        ctx.write_key_word("INTERNAL ");
                    } else if tag == ShowSlowKind::All {
                        ctx.write_key_word("ALL ");
                    } else {
                        return Err(Error::plain("Unsupported kind of ShowSlowTop"));
                    }
                }
            } else {
                return Err(Error::plain("Unsupported type of ShowSlow"));
            }
        }
        ctx.write_plain(&format_go("%d", &[Arg::U((self.count) as u64)]));
        Ok(())
    }
}

impl ShowStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut restore_opt_full = |ctx: &mut RestoreCtx| {
            if self.full {
                ctx.write_key_word("FULL ");
            }
        };
        let mut restore_show_database_name_opt = |ctx: &mut RestoreCtx| {
            if !self.db_name.is_empty() {
                ctx.write_key_word(" IN ");
                ctx.write_name(&self.db_name);
            }
        };
        let mut restore_global_scope = |ctx: &mut RestoreCtx| {
            if self.global_scope {
                ctx.write_key_word("GLOBAL ");
            } else {
                ctx.write_key_word("SESSION ");
            }
        };
        let mut restore_show_like_or_where_opt = |ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.pattern.is_some() && true {
                ctx.write_key_word(" LIKE ");
                nn!(self.pattern.as_ref()).pattern.restore(ctx)?;
            } else if self.where_.is_some() {
                ctx.write_key_word(" WHERE ");
                nn!(self.where_.as_ref()).restore(ctx)?;
            }
            Ok(())
        };
        ctx.write_key_word("SHOW ");
        {
            let tag = self.tp;
            if tag == ShowStmtType::BinlogStatus {
                ctx.write_key_word("BINARY LOG STATUS");
            } else if tag == ShowStmtType::CreateTable {
                ctx.write_key_word("CREATE TABLE ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::CreateProcedure {
                ctx.write_key_word("CREATE PROCEDURE ");
                nn!(self.procedure.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::CreateView {
                ctx.write_key_word("CREATE VIEW ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::CreateMaterializedView {
                ctx.write_key_word("CREATE MATERIALIZED VIEW ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::CreateMaterializedViewLog {
                ctx.write_key_word("CREATE MATERIALIZED VIEW LOG ON ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::MaterializedViewRemainLogs {
                ctx.write_key_word("MATERIALIZED VIEW ");
                nn!(self.table.as_ref()).restore(ctx)?;
                ctx.write_key_word(" REMAIN_LOGS");
            } else if tag == ShowStmtType::MaterializedViewLogWaitPurge {
                ctx.write_key_word("MATERIALIZED VIEW LOG ON ");
                nn!(self.table.as_ref()).restore(ctx)?;
                ctx.write_key_word(" WAIT_PURGE");
            } else if tag == ShowStmtType::CreateDatabase {
                ctx.write_key_word("CREATE DATABASE ");
                if self.if_not_exists {
                    ctx.write_key_word("IF NOT EXISTS ");
                }
                ctx.write_name(&self.db_name);
            } else if tag == ShowStmtType::CreateSequence {
                ctx.write_key_word("CREATE SEQUENCE ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::CreatePlacementPolicy {
                ctx.write_key_word("CREATE PLACEMENT POLICY ");
                ctx.write_name(&self.db_name);
            } else if tag == ShowStmtType::CreateResourceGroup {
                ctx.write_key_word("CREATE RESOURCE GROUP ");
                ctx.write_name(&self.resource_group_name);
            } else if tag == ShowStmtType::CreateAffinityTableGroup {
                ctx.write_key_word("CREATE AFFINITY TABLE GROUP ");
                ctx.write_name(&self.affinity_table_group_name);
            } else if tag == ShowStmtType::AffinityTableGroupStatus {
                ctx.write_key_word("AFFINITY TABLE GROUP STATUS ");
                ctx.write_name(&self.affinity_table_group_name);
                if self.where_.is_some() {
                    ctx.write_key_word(" WHERE ");
                    nn!(self.where_.as_ref()).restore(ctx)?;
                }
            } else if tag == ShowStmtType::CreateUser {
                ctx.write_key_word("CREATE USER ");
                nn!(self.user.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::MaskingPolicies {
                ctx.write_key_word("MASKING POLICIES FOR ");
                nn!(self.table.as_ref()).restore(ctx)?;
                if self.where_.is_some() {
                    ctx.write_key_word(" WHERE ");
                    nn!(self.where_.as_ref()).restore(ctx)?;
                }
            } else if tag == ShowStmtType::Grants {
                ctx.write_key_word("GRANTS");
                if self.user.is_some() {
                    ctx.write_key_word(" FOR ");
                    nn!(self.user.as_ref()).restore(ctx)?;
                }
                if !self.roles.is_empty() {
                    ctx.write_key_word(" USING ");
                    for (i, r) in self.roles.iter().enumerate() {
                        let i = i as i64;
                        r.restore(ctx)?;
                        if i != (self.roles.len() as i64 - 1) {
                            ctx.write_plain(", ");
                        }
                    }
                }
            } else if tag == ShowStmtType::MasterStatus {
                ctx.write_key_word("MASTER STATUS");
            } else if tag == ShowStmtType::ProcessList {
                restore_opt_full(ctx);
                ctx.write_key_word("PROCESSLIST");
            } else if tag == ShowStmtType::StatsExtended {
                ctx.write_key_word("STATS_EXTENDED");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsMeta {
                ctx.write_key_word("STATS_META");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsLocked {
                ctx.write_key_word("STATS_LOCKED");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsHistograms {
                ctx.write_key_word("STATS_HISTOGRAMS");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsTopN {
                ctx.write_key_word("STATS_TOPN");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsBuckets {
                ctx.write_key_word("STATS_BUCKETS");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::StatsHealthy {
                ctx.write_key_word("STATS_HEALTHY");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::HistogramsInFlight {
                ctx.write_key_word("HISTOGRAMS_IN_FLIGHT");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::ColumnStatsUsage {
                ctx.write_key_word("COLUMN_STATS_USAGE");
                restore_show_like_or_where_opt(ctx)?;
            } else if tag == ShowStmtType::Profiles {
                ctx.write_key_word("PROFILES");
            } else if tag == ShowStmtType::Profile {
                ctx.write_key_word("PROFILE");
                if self.show_profile_types.len() > 0 {
                    for (i, &tp) in self.show_profile_types.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(",");
                        }
                        ctx.write_plain(" ");
                        {
                            if tp == 1 {
                                ctx.write_key_word("CPU");
                            } else if tp == 2 {
                                ctx.write_key_word("MEMORY");
                            } else if tp == 3 {
                                ctx.write_key_word("BLOCK IO");
                            } else if tp == 4 {
                                ctx.write_key_word("CONTEXT SWITCHES");
                            } else if tp == 6 {
                                ctx.write_key_word("IPC");
                            } else if tp == 5 {
                                ctx.write_key_word("PAGE FAULTS");
                            } else if tp == 8 {
                                ctx.write_key_word("SOURCE");
                            } else if tp == 7 {
                                ctx.write_key_word("SWAPS");
                            } else if tp == 9 {
                                ctx.write_key_word("ALL");
                            }
                        }
                    }
                }
                if self.show_profile_args.is_some() {
                    ctx.write_key_word(" FOR QUERY ");
                    ctx.write_plain(&format_go(
                        "%d",
                        &[Arg::I((nn!(self.show_profile_args.clone())) as i64)],
                    ));
                }
                if self.show_profile_limit.is_some() {
                    ctx.write_plain(" ");
                    nn!(self.show_profile_limit.as_ref()).restore(ctx)?;
                }
            } else if tag == ShowStmtType::Privileges {
                ctx.write_key_word("PRIVILEGES");
            } else if tag == ShowStmtType::Builtins {
                ctx.write_key_word("BUILTINS");
            } else if tag == ShowStmtType::PlacementForDatabase {
                ctx.write_key_word("PLACEMENT FOR DATABASE ");
                ctx.write_name(&self.db_name);
            } else if tag == ShowStmtType::PlacementForTable {
                ctx.write_key_word("PLACEMENT FOR TABLE ");
                nn!(self.table.as_ref()).restore(ctx)?;
            } else if tag == ShowStmtType::PlacementForPartition {
                ctx.write_key_word("PLACEMENT FOR TABLE ");
                nn!(self.table.as_ref()).restore(ctx)?;
                ctx.write_key_word(" PARTITION ");
                ctx.write_name(self.partition.o());
            } else if tag == ShowStmtType::ImportJobs {
                if self.raw_import_job {
                    ctx.write_key_word("RAW ");
                }
                if self.import_job_id.is_some() {
                    ctx.write_key_word("IMPORT JOB ");
                    ctx.write_plain(&format_go(
                        "%d",
                        &[Arg::I((nn!(self.import_job_id.clone())) as i64)],
                    ));
                } else {
                    ctx.write_key_word("IMPORT JOBS");
                    let _ = restore_show_like_or_where_opt(ctx);
                }
            } else if tag == ShowStmtType::ImportGroups {
                if !self.show_group_key.is_empty() {
                    ctx.write_key_word("IMPORT GROUP ");
                    ctx.write_string(&self.show_group_key);
                } else {
                    ctx.write_key_word("IMPORT GROUPS");
                    let _ = restore_show_like_or_where_opt(ctx);
                }
            } else if tag == ShowStmtType::DistributionJobs {
                if self.distribution_job_id.is_some() {
                    ctx.write_key_word("DISTRIBUTION JOB ");
                    ctx.write_plain(&format_go(
                        "%d",
                        &[Arg::I((nn!(self.distribution_job_id.clone())) as i64)],
                    ));
                } else {
                    ctx.write_key_word("DISTRIBUTION JOBS");
                    let _ = restore_show_like_or_where_opt(ctx);
                }
            } else {
                {
                    let tag = self.tp;
                    if tag == ShowStmtType::Engines {
                        ctx.write_key_word("ENGINES");
                    } else if tag == ShowStmtType::Config {
                        ctx.write_key_word("CONFIG");
                    } else if tag == ShowStmtType::Databases {
                        ctx.write_key_word("DATABASES");
                    } else if tag == ShowStmtType::Charset {
                        ctx.write_key_word("CHARSET");
                    } else if tag == ShowStmtType::Tables {
                        restore_opt_full(ctx);
                        ctx.write_key_word("TABLES");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::MaterializedViews {
                        ctx.write_key_word("MATERIALIZED VIEWS");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::MaterializedViewLogs {
                        ctx.write_key_word("MATERIALIZED VIEW LOGS");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::OpenTables {
                        ctx.write_key_word("OPEN TABLES");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::TableStatus {
                        ctx.write_key_word("TABLE STATUS");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::Index {
                        ctx.write_key_word("INDEX IN ");
                        nn!(self.table.as_ref()).restore(ctx)?;
                    } else if tag == ShowStmtType::Columns {
                        if self.extended {
                            ctx.write_key_word("EXTENDED ");
                        }
                        restore_opt_full(ctx);
                        ctx.write_key_word("COLUMNS");
                        if self.table.is_some() {
                            ctx.write_key_word(" IN ");
                            nn!(self.table.as_ref()).restore(ctx)?;
                        }
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::Warnings {
                        ctx.write_key_word("WARNINGS");
                    } else if tag == ShowStmtType::Errors {
                        ctx.write_key_word("ERRORS");
                    } else if tag == ShowStmtType::Variables {
                        restore_global_scope(ctx);
                        ctx.write_key_word("VARIABLES");
                    } else if tag == ShowStmtType::Status {
                        restore_global_scope(ctx);
                        ctx.write_key_word("STATUS");
                    } else if tag == ShowStmtType::Collation {
                        ctx.write_key_word("COLLATION");
                    } else if tag == ShowStmtType::Triggers {
                        ctx.write_key_word("TRIGGERS");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::ProcedureStatus {
                        ctx.write_key_word("PROCEDURE STATUS");
                    } else if tag == ShowStmtType::FunctionStatus {
                        ctx.write_key_word("FUNCTION STATUS");
                    } else if tag == ShowStmtType::Events {
                        ctx.write_key_word("EVENTS");
                        restore_show_database_name_opt(ctx);
                    } else if tag == ShowStmtType::Plugins {
                        ctx.write_key_word("PLUGINS");
                    } else if tag == ShowStmtType::Bindings {
                        if self.global_scope {
                            ctx.write_key_word("GLOBAL ");
                        } else {
                            ctx.write_key_word("SESSION ");
                        }
                        ctx.write_key_word("BINDINGS");
                    } else if tag == ShowStmtType::BindingCacheStatus {
                        ctx.write_key_word("BINDING_CACHE STATUS");
                    } else if tag == ShowStmtType::AnalyzeStatus {
                        ctx.write_key_word("ANALYZE STATUS");
                    } else if tag == ShowStmtType::Distributions {
                        ctx.write_key_word("TABLE ");
                        nn!(self.table.as_ref()).restore(ctx)?;
                        ctx.write_key_word(" DISTRIBUTIONS");
                        restore_show_like_or_where_opt(ctx)?;
                        return Ok(());
                    } else if tag == ShowStmtType::Regions {
                        ctx.write_key_word("TABLE ");
                        nn!(self.table.as_ref()).restore(ctx)?;
                        if self.index_name.l().len() > 0 {
                            ctx.write_key_word(" INDEX ");
                            ctx.write_name(self.index_name.o());
                        }
                        ctx.write_key_word(" REGIONS");
                        restore_show_like_or_where_opt(ctx)?;
                        return Ok(());
                    } else if tag == ShowStmtType::TableNextRowId {
                        ctx.write_key_word("TABLE ");
                        nn!(self.table.as_ref()).restore(ctx)?;
                        ctx.write_key_word(" NEXT_ROW_ID");
                        return Ok(());
                    } else if tag == ShowStmtType::Backups {
                        ctx.write_key_word("BACKUPS");
                    } else if tag == ShowStmtType::Restores {
                        ctx.write_key_word("RESTORES");
                    } else if tag == ShowStmtType::Imports {
                        ctx.write_key_word("IMPORTS");
                    } else if tag == ShowStmtType::Placement {
                        ctx.write_key_word("PLACEMENT");
                    } else if tag == ShowStmtType::PlacementLabels {
                        ctx.write_key_word("PLACEMENT LABELS");
                    } else if tag == ShowStmtType::SessionStates {
                        ctx.write_key_word("SESSION_STATES");
                    } else if tag == ShowStmtType::ReplicaStatus {
                        ctx.write_key_word("REPLICA STATUS");
                    } else if tag == ShowStmtType::StorageClassTransitions {
                        ctx.write_key_word("STORAGE_CLASS TRANSITIONS");
                    } else if tag == ShowStmtType::AffinityTableGroups {
                        ctx.write_key_word("AFFINITY TABLE GROUPS");
                    } else {
                        return Err(Error::plain("Unknown ShowStmt type"));
                    }
                }
                let _ = restore_show_like_or_where_opt(ctx);
            }
        }
        Ok(())
    }
}

impl ShutdownStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SHUTDOWN");
        Ok(())
    }
}

impl SimpleCaseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("CASE ");
        self.condition.restore(ctx)?;
        ctx.write_key_word(" ");
        for stmt in &self.when_cases {
            stmt.restore(ctx)?;
        }
        if !self.else_cases.is_empty() {
            ctx.write_key_word(" ELSE ");
            for stmt in &self.else_cases {
                stmt.restore(ctx)?;
                ctx.write_key_word(";");
            }
        }
        ctx.write_key_word(" END CASE");
        Ok(())
    }
}

impl SimpleWhenThenStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WHEN ");
        self.expr.restore(ctx)?;
        ctx.write_key_word(" THEN ");
        for stmt in &self.procedure_stmts {
            stmt.restore(ctx)?;
            ctx.write_key_word(";");
        }
        Ok(())
    }
}

impl SplitIndexOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SPLIT ");
        if self.table_level {
        } else if self.primary_key {
            ctx.write_key_word("PRIMARY KEY ");
        } else {
            ctx.write_key_word("INDEX ");
            ctx.write_name(self.index_name.o());
            ctx.write_plain(" ");
        }
        return self.split_opt.restore(ctx);
        Ok(())
    }
}

impl SplitOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.value_lists.len() == 0 {
            ctx.write_key_word("BETWEEN ");
            ctx.write_plain("(");
            for (j, v) in self.lower.iter().enumerate() {
                let j = j as i64;
                if j != 0 {
                    ctx.write_plain(",");
                }
                v.restore(ctx)?;
            }
            ctx.write_plain(")");
            ctx.write_key_word(" AND ");
            ctx.write_plain("(");
            for (j, v) in self.upper.iter().enumerate() {
                let j = j as i64;
                if j != 0 {
                    ctx.write_plain(",");
                }
                v.restore(ctx)?;
            }
            ctx.write_plain(")");
            ctx.write_key_word(" REGIONS");
            ctx.write_plain(&format_go(" %d", &[Arg::I((self.num) as i64)]));
            return Ok(());
        }
        ctx.write_key_word("BY ");
        for (i, row) in self.value_lists.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(",");
            }
            ctx.write_plain("(");
            for (j, v) in row.iter().enumerate() {
                let j = j as i64;
                if j != 0 {
                    ctx.write_plain(",");
                }
                v.restore(ctx)?;
            }
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl SplitRegionStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SPLIT ");
        {
            if self.split_syntax_opt.has_region_for {
                ctx.write_key_word("REGION FOR ");
            }
            if self.split_syntax_opt.has_partition {
                ctx.write_key_word("PARTITION ");
            }
        }
        ctx.write_key_word("TABLE ");
        self.table.restore(ctx)?;
        if self.partition_names.len() > 0 {
            ctx.write_key_word(" PARTITION");
            ctx.write_plain("(");
            for (i, v) in self.partition_names.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(v.o());
            }
            ctx.write_plain(")");
        }
        if self.index_name.l().len() > 0 {
            ctx.write_key_word(" INDEX ");
            ctx.write_name(self.index_name.o());
        }
        ctx.write_plain(" ");
        let mut err = self.split_opt.restore(ctx);
        return err;
        Ok(())
    }
}

impl StatsObject {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.stats_object_scope;
            if tag == StatsObjectScopeType::Table {
                if !self.db_name.o().is_empty() {
                    ctx.write_name(self.db_name.o());
                    ctx.write_plain(".");
                }
                ctx.write_name(self.table_name.o());
            } else if tag == StatsObjectScopeType::Database {
                ctx.write_name(self.db_name.o());
                ctx.write_plain(".*");
            } else if tag == StatsObjectScopeType::Global {
                ctx.write_plain("*.*");
            } else {
                return Err(Error::plain(&format_go(
                    "invalid stats object scope: %d",
                    &[Arg::I(self.stats_object_scope as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl StatsOptionsSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("STATS_OPTIONS");
        ctx.write_plain("=");
        if self.default {
            ctx.write_key_word("DEFAULT");
            return Ok(());
        }
        ctx.write_string(&self.stats_options);
        Ok(())
    }
}

impl StoreParameter {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.paramstatus;
            if tag == 0 {
                ctx.write_key_word(" IN ");
            } else if tag == 1 {
                ctx.write_key_word(" OUT ");
            } else if tag == 2 {
                ctx.write_key_word(" INOUT ");
            }
        }
        ctx.write_name(&self.param_name);
        ctx.write_plain(" ");
        ctx.write_key_word(&self.param_type.compact_str());
        Ok(())
    }
}

impl StringOrUserVar {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.string_lit.len() > 0 {
            ctx.write_string(&self.string_lit);
        }
        if self.user_var.is_some() {
            nn!(self.user_var.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl SubPartitionDefinition {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("SUBPARTITION ");
        ctx.write_name(self.name.o());
        for (i, opt) in self.options.iter().enumerate() {
            let i = i as i64;
            ctx.write_plain(" ");
            opt.restore(ctx)?;
        }
        Ok(())
    }
}

impl SubqueryExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_plain("(");
        restore_with_reset_parent_context(ctx, |ctx| {
            return self.query.restore(ctx);
            Ok(())
        })?;
        ctx.write_plain(")");
        Ok(())
    }
}

impl TableName {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.restore_name(ctx);
        self.restore_partitions(ctx);
        self.restore_index_hints(ctx)?;
        if self.as_of.is_some() {
            ctx.write_plain(" ");
            nn!(self.as_of.as_ref()).restore(ctx)?;
        }
        if self.table_sample.is_some() {
            ctx.write_plain(" ");
            nn!(self.table_sample.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl TableNameExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.name.restore(ctx)?;
        Ok(())
    }
}

impl TableOptimizerHint {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(self.hint_name.o());
        ctx.write_plain("(");
        if !same(self.hint_name.l(), "leading") && !self.qb_name.l().is_empty() {
            if !same(self.hint_name.l(), "qb_name") {
                ctx.write_key_word("@");
            }
            ctx.write_name(self.qb_name.o());
        }
        if same(self.hint_name.l(), "qb_name") && self.tables.len() == 0 {
            ctx.write_plain(")");
            return Ok(());
        }
        {
            let tag = self.hint_name.l();
            if same(tag, "mpp_1phase_agg")
                || same(tag, "mpp_2phase_agg")
                || same(tag, "hash_agg")
                || same(tag, "stream_agg")
                || same(tag, "agg_to_cop")
                || same(tag, "read_consistent_replica")
                || same(tag, "no_index_merge")
                || same(tag, "ignore_plan_cache")
                || same(tag, "use_plan_cache")
                || same(tag, "limit_to_cop")
                || same(tag, "straight_join")
                || same(tag, "merge")
                || same(tag, "no_decorrelate")
            {
                ctx.write_plain(")");
                return Ok(());
            }
        }
        if !same(self.hint_name.l(), "leading") && !self.qb_name.l().is_empty() {
            ctx.write_plain(" ");
        }
        'sw: {
            let tag = self.hint_name.l();
            if same(tag, "max_execution_time") {
                ctx.write_plain(&format_go(
                    "%d",
                    &[Arg::U((*nn!(u64::peek(&self.hint_data))) as u64)],
                ));
            } else if same(tag, "resource_group") {
                ctx.write_name(&nn!(Str::peek(&self.hint_data)));
            } else if same(tag, "nth_plan") {
                ctx.write_plain(&format_go(
                    "%d",
                    &[Arg::I((*nn!(i64::peek(&self.hint_data))) as i64)],
                ));
            } else if same(tag, "leading") {
                if let Some(list) = P::<LeadingList>::peek(&self.hint_data)
                    && true
                {
                    let mut qb_on_table = false;
                    if self.tables.len() > 0 && !nn!(item(&self.tables, 0)).qb_name.l().is_empty() {
                        qb_on_table = true;
                    }
                    list.restore_with_qb(ctx, &self.qb_name, false, true, qb_on_table)?;
                } else {
                    for (i, table) in self.tables.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(", ");
                        }
                        table.restore(ctx);
                    }
                }
            } else if same(tag, "tidb_hj")
                || same(tag, "tidb_smj")
                || same(tag, "tidb_inlj")
                || same(tag, "hash_join")
                || same(tag, "hash_join_build")
                || same(tag, "hash_join_probe")
                || same(tag, "merge_join")
                || same(tag, "inl_join")
                || same(tag, "broadcast_join")
                || same(tag, "shuffle_join")
                || same(tag, "inl_hash_join")
                || same(tag, "inl_merge_join")
                || same(tag, "no_hash_join")
                || same(tag, "no_merge_join")
                || same(tag, "no_index_join")
                || same(tag, "no_index_hash_join")
                || same(tag, "no_index_merge_join")
            {
                for (i, table) in self.tables.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    table.restore(ctx);
                }
            } else if same(tag, "use_index")
                || same(tag, "ignore_index")
                || same(tag, "use_index_merge")
                || same(tag, "force_index")
                || same(tag, "order_index")
                || same(tag, "no_order_index")
                || same(tag, "index_lookup_pushdown")
                || same(tag, "no_index_lookup_pushdown")
                || same(tag, "skip_scan")
            {
                nn!(item(&self.tables, 0)).restore(ctx);
                ctx.write_plain(" ");
                for (i, index) in self.indexes.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(", ");
                    }
                    ctx.write_name(index.o());
                }
            } else if same(tag, "no_skip_scan") {
                if self.tables.len() == 0 {
                    break 'sw;
                }
                nn!(item(&self.tables, 0)).restore(ctx);
                for (i, index) in self.indexes.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain(" ");
                    } else {
                        ctx.write_plain(", ");
                    }
                    ctx.write_name(index.o());
                }
            } else if same(tag, "tiflash_lm_filter") {
                nn!(item(&self.tables, 0)).restore(ctx);
                for column in &self.indexes {
                    ctx.write_plain(", ");
                    ctx.write_name(column.o());
                }
            } else if same(tag, "qb_name") {
                if self.tables.len() > 0 {
                    ctx.write_plain(", ");
                    for (i, table) in self.tables.iter().enumerate() {
                        let i = i as i64;
                        if i != 0 {
                            ctx.write_plain(". ");
                        }
                        table.restore(ctx);
                    }
                }
            } else if same(tag, "use_toja") || same(tag, "use_cascades") {
                if *nn!(bool::peek(&self.hint_data)) {
                    ctx.write_plain("TRUE");
                } else {
                    ctx.write_plain("FALSE");
                }
            } else if same(tag, "query_type") {
                ctx.write_key_word(nn!(CiStr::peek(&self.hint_data)).o());
            } else if same(tag, "memory_quota") {
                ctx.write_plain(&format_go(
                    "%d MB",
                    &[Arg::I(
                        ((*nn!(i64::peek(&self.hint_data)) / 1024) / 1024) as i64,
                    )],
                ));
            } else if same(tag, "read_from_storage") {
                ctx.write_key_word(nn!(CiStr::peek(&self.hint_data)).o());
                for (i, table) in self.tables.iter().enumerate() {
                    let i = i as i64;
                    if i == 0 {
                        ctx.write_plain("[");
                    }
                    table.restore(ctx);
                    if i == (self.tables.len() as i64 - 1) {
                        ctx.write_plain("]");
                    } else {
                        ctx.write_plain(", ");
                    }
                }
            } else if same(tag, "time_range") {
                let mut hint_data = &nn!(HintTimeRange::peek(&self.hint_data));
                ctx.write_string(&hint_data.from);
                ctx.write_plain(", ");
                ctx.write_string(&hint_data.to);
            } else if same(tag, "set_var") {
                let mut hint_data = &nn!(HintSetVar::peek(&self.hint_data));
                ctx.write_plain(&hint_data.var_name);
                ctx.write_plain(" = ");
                ctx.write_string(&hint_data.value);
            }
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl TableOption {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == TableOptionType::Engine {
                ctx.write_key_word("ENGINE ");
                ctx.write_plain("= ");
                if !self.str_value.is_empty() {
                    ctx.write_plain(&self.str_value);
                } else {
                    ctx.write_plain("''");
                }
            } else if tag == TableOptionType::EngineAttribute {
                ctx.write_key_word("ENGINE_ATTRIBUTE ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::StorageClass {
                ctx.write_key_word("STORAGE_CLASS ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::Charset {
                if self.uint_value == 1 {
                    ctx.write_key_word("CONVERT TO ");
                } else {
                    ctx.write_key_word("DEFAULT ");
                }
                ctx.write_key_word("CHARACTER SET ");
                if self.uint_value == 0 {
                    ctx.write_key_word("= ");
                }
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_key_word(&self.str_value);
                }
            } else if tag == TableOptionType::Collate {
                ctx.write_key_word("DEFAULT COLLATE ");
                ctx.write_plain("= ");
                ctx.write_key_word(&self.str_value);
            } else if tag == TableOptionType::AutoIncrement {
                if self.bool_value {
                    ctx.write_key_word_with_special_comments("force_inc", "FORCE ");
                }
                ctx.write_key_word("AUTO_INCREMENT ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::AutoIdCache {
                let _ = ctx.write_with_special_comments("auto_id_cache", |ctx| {
                    ctx.write_key_word("AUTO_ID_CACHE ");
                    ctx.write_plain("= ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                    Ok(())
                });
            } else if tag == TableOptionType::AutoRandomBase {
                if self.bool_value {
                    ctx.write_key_word_with_special_comments("force_inc", "FORCE ");
                }
                let _ = ctx.write_with_special_comments("auto_rand_base", |ctx| {
                    ctx.write_key_word("AUTO_RANDOM_BASE ");
                    ctx.write_plain("= ");
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                    Ok(())
                });
            } else if tag == TableOptionType::Comment {
                ctx.write_key_word("COMMENT ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::AvgRowLength {
                ctx.write_key_word("AVG_ROW_LENGTH ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::CheckSum {
                ctx.write_key_word("CHECKSUM ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::Compression {
                ctx.write_key_word("COMPRESSION ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::Connection {
                ctx.write_key_word("CONNECTION ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::Password {
                ctx.write_key_word("PASSWORD ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::KeyBlockSize {
                ctx.write_key_word("KEY_BLOCK_SIZE ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::MaxRows {
                ctx.write_key_word("MAX_ROWS ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::MinRows {
                ctx.write_key_word("MIN_ROWS ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::DelayKeyWrite {
                ctx.write_key_word("DELAY_KEY_WRITE ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::RowFormat {
                ctx.write_key_word("ROW_FORMAT ");
                ctx.write_plain("= ");
                {
                    let tag = self.uint_value;
                    if tag == 1 {
                        ctx.write_key_word("DEFAULT");
                    } else if tag == 2 {
                        ctx.write_key_word("DYNAMIC");
                    } else if tag == 3 {
                        ctx.write_key_word("FIXED");
                    } else if tag == 4 {
                        ctx.write_key_word("COMPRESSED");
                    } else if tag == 5 {
                        ctx.write_key_word("REDUNDANT");
                    } else if tag == 6 {
                        ctx.write_key_word("COMPACT");
                    } else if tag == 7 {
                        ctx.write_key_word("TOKUDB_DEFAULT");
                    } else if tag == 8 {
                        ctx.write_key_word("TOKUDB_FAST");
                    } else if tag == 9 {
                        ctx.write_key_word("TOKUDB_SMALL");
                    } else if tag == 10 {
                        ctx.write_key_word("TOKUDB_ZLIB");
                    } else if tag == 11 {
                        ctx.write_key_word("TOKUDB_QUICKLZ");
                    } else if tag == 12 {
                        ctx.write_key_word("TOKUDB_LZMA");
                    } else if tag == 13 {
                        ctx.write_key_word("TOKUDB_SNAPPY");
                    } else if tag == 15 {
                        ctx.write_key_word("TOKUDB_ZSTD");
                    } else if tag == 14 {
                        ctx.write_key_word("TOKUDB_UNCOMPRESSED");
                    } else {
                        return Err(Error::plain(&format_go(
                            "invalid TableOption: TableOptionRowFormat: %d",
                            &[Arg::U((self.uint_value) as u64)],
                        )));
                    }
                }
            } else if tag == TableOptionType::StatsPersistent {
                ctx.write_key_word("STATS_PERSISTENT ");
                ctx.write_plain("= ");
                ctx.write_key_word("DEFAULT");
                ctx.write_plain(" /* TableOptionStatsPersistent is not supported */ ");
            } else if tag == TableOptionType::StatsAutoRecalc {
                ctx.write_key_word("STATS_AUTO_RECALC ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == TableOptionType::ShardRowID {
                let _ = ctx.write_with_special_comments("", |ctx| {
                    ctx.write_key_word("SHARD_ROW_ID_BITS ");
                    ctx.write_plain(&format_go("= %d", &[Arg::U((self.uint_value) as u64)]));
                    Ok(())
                });
            } else if tag == TableOptionType::PreSplitRegion {
                let _ = ctx.write_with_special_comments("", |ctx| {
                    ctx.write_key_word("PRE_SPLIT_REGIONS ");
                    ctx.write_plain(&format_go("= %d", &[Arg::U((self.uint_value) as u64)]));
                    Ok(())
                });
            } else if tag == TableOptionType::PackKeys {
                ctx.write_key_word("PACK_KEYS ");
                ctx.write_plain("= ");
                ctx.write_key_word("DEFAULT");
                ctx.write_plain(" /* TableOptionPackKeys is not supported */ ");
            } else if tag == TableOptionType::Tablespace {
                ctx.write_key_word("TABLESPACE ");
                ctx.write_plain("= ");
                ctx.write_name(&self.str_value);
            } else if tag == TableOptionType::Nodegroup {
                ctx.write_key_word("NODEGROUP ");
                ctx.write_plain(&format_go("= %d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::DataDirectory {
                ctx.write_key_word("DATA DIRECTORY ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::IndexDirectory {
                ctx.write_key_word("INDEX DIRECTORY ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::StorageMedia {
                ctx.write_key_word("STORAGE ");
                ctx.write_key_word(&self.str_value);
            } else if tag == TableOptionType::StatsSamplePages {
                ctx.write_key_word("STATS_SAMPLE_PAGES ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == TableOptionType::SecondaryEngine {
                ctx.write_key_word("SECONDARY_ENGINE ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::SecondaryEngineNull {
                ctx.write_key_word("SECONDARY_ENGINE ");
                ctx.write_plain("= ");
                ctx.write_key_word("NULL");
            } else if tag == TableOptionType::SecondaryEngineAttribute {
                ctx.write_key_word("SECONDARY_ENGINE_ATTRIBUTE ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::InsertMethod {
                ctx.write_key_word("INSERT_METHOD ");
                ctx.write_plain("= ");
                ctx.write_key_word(&self.str_value);
            } else if tag == TableOptionType::TableCheckSum {
                ctx.write_key_word("TABLE_CHECKSUM ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
            } else if tag == TableOptionType::Union {
                ctx.write_key_word("UNION ");
                ctx.write_plain("= (");
                for (i, table_name) in self.table_names.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    let _ = table_name.restore(ctx);
                }
                ctx.write_plain(")");
            } else if tag == TableOptionType::Encryption {
                ctx.write_key_word("ENCRYPTION ");
                ctx.write_plain("= ");
                ctx.write_string(&self.str_value);
            } else if tag == TableOptionType::PlacementPolicy {
                if ctx.flags.has_skip_placement_rule_for_restore_flag() {
                    return Ok(());
                }
                let mut placement_opt = &(PlacementOption {
                    tp: PlacementOptionType::Policy,
                    uint_value: self.uint_value,
                    str_value: self.str_value.clone(),
                });
                return placement_opt.restore(ctx);
            } else if tag == TableOptionType::StatsBuckets {
                ctx.write_key_word("STATS_BUCKETS ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == TableOptionType::StatsTopN {
                ctx.write_key_word("STATS_TOPN ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                }
            } else if tag == TableOptionType::StatsSampleRate {
                ctx.write_key_word("STATS_SAMPLE_RATE ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_plain(&format_go(
                        "%v",
                        &[Arg::S(
                            display_value(nn!(self.value.as_ref()).value()).as_bytes(),
                        )],
                    ));
                }
            } else if tag == TableOptionType::StatsColsChoice {
                ctx.write_key_word("STATS_COL_CHOICE ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_string(&self.str_value);
                }
            } else if tag == TableOptionType::StatsColList {
                ctx.write_key_word("STATS_COL_LIST ");
                ctx.write_plain("= ");
                if self.default {
                    ctx.write_key_word("DEFAULT");
                } else {
                    ctx.write_string(&self.str_value);
                }
            } else if tag == TableOptionType::TTL {
                let _ = ctx.write_with_special_comments("ttl", |ctx| {
                    ctx.write_key_word("TTL ");
                    ctx.write_plain("= ");
                    ctx.write_name(nn!(self.column_name.as_ref()).name.o());
                    ctx.write_plain(" + INTERVAL ");
                    let mut err = nn!(self.value.as_ref()).restore(ctx);
                    ctx.write_plain(" ");
                    if err.is_err() {
                        return err;
                    }
                    return nn!(self.time_unit_value.as_ref()).restore(ctx);
                    Ok(())
                });
            } else if tag == TableOptionType::TTLEnable {
                let _ = ctx.write_with_special_comments("ttl", |ctx| {
                    ctx.write_key_word("TTL_ENABLE ");
                    ctx.write_plain("= ");
                    if self.bool_value {
                        ctx.write_string("ON");
                    } else {
                        ctx.write_string("OFF");
                    }
                    Ok(())
                });
            } else if tag == TableOptionType::TTLJobInterval {
                let _ = ctx.write_with_special_comments("ttl", |ctx| {
                    ctx.write_key_word("TTL_JOB_INTERVAL ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                    Ok(())
                });
            } else if tag == TableOptionType::AutoextendSize {
                ctx.write_key_word("AUTOEXTEND_SIZE ");
                ctx.write_plain("= ");
                ctx.write_plain(&self.str_value);
            } else if tag == TableOptionType::PageChecksum {
                ctx.write_key_word("PAGE_CHECKSUM ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                return Ok(());
            } else if tag == TableOptionType::PageCompressed {
                ctx.write_key_word("PAGE_COMPRESSED ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                return Ok(());
            } else if tag == TableOptionType::PageCompressionLevel {
                ctx.write_key_word("PAGE_COMPRESSION_LEVEL ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                return Ok(());
            } else if tag == TableOptionType::Transactional {
                ctx.write_key_word("TRANSACTIONAL ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                return Ok(());
            } else if tag == TableOptionType::IetfQuotes {
                ctx.write_key_word("IETF_QUOTES ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%s", &[Arg::S(bytes(&self.str_value))]));
                return Ok(());
            } else if tag == TableOptionType::Sequence {
                ctx.write_key_word("SEQUENCE ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::U((self.uint_value) as u64)]));
                return Ok(());
            } else if tag == TableOptionType::Affinity {
                let _ = ctx.write_with_special_comments("affinity", |ctx| {
                    ctx.write_key_word("AFFINITY ");
                    ctx.write_plain("= ");
                    ctx.write_string(&self.str_value);
                    Ok(())
                });
            } else if tag == TableOptionType::StartTransaction {
                ctx.write_key_word("START TRANSACTION");
            } else if tag == TableOptionType::AffinityTableGroup {
                if ctx.flags.has_tidb_special_comment_flag() && contains(&self.str_value, "*/") {
                    return Err(Error::plain(
                        "cannot restore AFFINITY TABLE GROUP as a TiDB special comment: group name contains a comment terminator",
                    ));
                }
                return ctx.write_with_special_comments("affinity_table_group", |ctx| {
                    ctx.write_key_word("AFFINITY TABLE GROUP ");
                    ctx.write_plain("= ");
                    ctx.write_name(&self.str_value);
                    Ok(())
                });
            } else {
                return Err(Error::plain(&format_go(
                    "invalid TableOption: %d",
                    &[Arg::I(self.tp as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl TableRefsClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        nn!(self.table_refs.as_ref()).restore(ctx)?;
        Ok(())
    }
}

impl TableSample {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("TABLESAMPLE ");
        {
            let tag = self.sample_method;
            if tag == SampleMethodType::Bernoulli {
                ctx.write_key_word("BERNOULLI ");
            } else if tag == SampleMethodType::System {
                ctx.write_key_word("SYSTEM ");
            } else if tag == SampleMethodType::TiDBRegion {
                ctx.write_key_word("REGION ");
            }
        }
        ctx.write_plain("(");
        if self.expr.is_some() {
            nn!(self.expr.as_ref()).restore(ctx)?;
        }
        {
            let tag = self.sample_clause_unit;
            if tag == SampleClauseUnitType::Default {
            } else if tag == SampleClauseUnitType::Percent {
                ctx.write_key_word(" PERCENT");
            } else if tag == SampleClauseUnitType::Row {
                ctx.write_key_word(" ROWS");
            }
        }
        ctx.write_plain(")");
        if self.repeatable_seed.is_some() {
            ctx.write_key_word(" REPEATABLE");
            ctx.write_plain("(");
            nn!(self.repeatable_seed.as_ref()).restore(ctx)?;
            ctx.write_plain(")");
        }
        Ok(())
    }
}

impl TableSource {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let mut is_derived = false;
        match &self.source {
            ResultSet::Select(_) | ResultSet::SetOpr(_) => {
                is_derived = true;
            }
            _ => {}
        }
        if self.lateral && !is_derived {
            return Err(Error::plain(
                "LATERAL cannot be applied to a table name, only to derived tables",
            ));
        }
        if self.column_names.len() > 0 && !is_derived {
            return Err(Error::plain(
                "column alias list cannot be applied to a table name",
            ));
        }
        if self.column_names.len() > 0 && self.as_name.o().is_empty() {
            return Err(Error::plain(
                "column list provided without alias for derived table",
            ));
        }
        let mut need_paren = false;
        match &self.source {
            ResultSet::Select(_) | ResultSet::SetOpr(_) => {
                need_paren = true;
            }
            _ => {}
        }
        if self.lateral {
            ctx.write_key_word("LATERAL ");
        }
        if let Some(tn) = self.source.pick::<P<TableName>>() {
            if need_paren {
                ctx.write_plain("(");
            }
            tn.restore_name(ctx);
            tn.restore_partitions(ctx);
            {
                let mut as_name = self.as_name.o();
                if !as_name.is_empty() {
                    ctx.write_key_word(" AS ");
                    ctx.write_name(&as_name);
                }
            }
            if tn.as_of.is_some() {
                ctx.write_plain(" ");
                nn!(tn.as_of.as_ref()).restore(ctx)?;
            }
            tn.restore_index_hints(ctx)?;
            if tn.table_sample.is_some() {
                ctx.write_plain(" ");
                nn!(tn.table_sample.as_ref()).restore(ctx)?;
            }
            if need_paren {
                ctx.write_plain(")");
            }
        } else {
            if need_paren {
                ctx.write_plain("(");
            }
            self.source.restore(ctx)?;
            if need_paren {
                ctx.write_plain(")");
            }
            {
                let mut as_name = self.as_name.o();
                if !as_name.is_empty() {
                    ctx.write_key_word(" AS ");
                    ctx.write_name(&as_name);
                    if self.column_names.len() > 0 {
                        ctx.write_plain("(");
                        for (i, col) in self.column_names.iter().enumerate() {
                            let i = i as i64;
                            if i > 0 {
                                ctx.write_plain(", ");
                            }
                            ctx.write_name(col.o());
                        }
                        ctx.write_plain(")");
                    }
                }
            }
        }
        Ok(())
    }
}

impl TableToTable {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.old_table.restore(ctx)?;
        ctx.write_key_word(" TO ");
        self.new_table.restore(ctx)?;
        Ok(())
    }
}

impl TimeUnitExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.unit.as_text());
        Ok(())
    }
}

impl TraceStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("TRACE ");
        if self.trace_plan {
            ctx.write_key_word("PLAN ");
            if !self.trace_plan_target.is_empty() {
                ctx.write_key_word("TARGET");
                ctx.write_plain(" = ");
                ctx.write_string(&self.trace_plan_target);
                ctx.write_plain(" ");
            }
        } else if !same(&self.format, "row") {
            ctx.write_key_word("FORMAT");
            ctx.write_plain(" = ");
            ctx.write_string(&self.format);
            ctx.write_plain(" ");
        }
        nn!(self.stmt.as_ref()).restore(ctx)?;
        Ok(())
    }
}

impl TrafficStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.op_type;
            if tag == TrafficOpType::Capture {
                ctx.write_key_word("TRAFFIC CAPTURE TO ");
                ctx.write_string(&self.dir);
                for option in &self.options {
                    ctx.write_plain(" ");
                    {
                        let tag = option.option_type;
                        if tag == TrafficOptionType::Duration {
                            ctx.write_key_word("DURATION ");
                            ctx.write_plain("= ");
                            ctx.write_string(&option.str_value);
                        } else if tag == TrafficOptionType::EncryptionMethod {
                            ctx.write_key_word("ENCRYPTION_METHOD ");
                            ctx.write_plain("= ");
                            ctx.write_string(&option.str_value);
                        } else if tag == TrafficOptionType::Compress {
                            ctx.write_key_word("COMPRESS ");
                            ctx.write_plain("= ");
                            ctx.write_plain(&to_upper(&format_go(
                                "%v",
                                &[Arg::S(if option.bool_value { b"true" } else { b"false" })],
                            )));
                        }
                    }
                }
            } else if tag == TrafficOpType::Replay {
                ctx.write_key_word("TRAFFIC REPLAY FROM ");
                ctx.write_string(&self.dir);
                for option in &self.options {
                    ctx.write_plain(" ");
                    {
                        let tag = option.option_type;
                        if tag == TrafficOptionType::Username {
                            ctx.write_key_word("USER ");
                            ctx.write_plain("= ");
                            ctx.write_string(&option.str_value);
                        } else if tag == TrafficOptionType::Password {
                            ctx.write_key_word("PASSWORD ");
                            ctx.write_plain("= ");
                            ctx.write_string(&option.str_value);
                        } else if tag == TrafficOptionType::Speed {
                            ctx.write_key_word("SPEED ");
                            ctx.write_plain("= ");
                            ctx.write_plain(&format_go(
                                "%v",
                                &[Arg::S(
                                    display_value(nn!(option.float_value.as_ref()).value())
                                        .as_bytes(),
                                )],
                            ));
                        } else if tag == TrafficOptionType::ReadOnly {
                            ctx.write_key_word("READONLY ");
                            ctx.write_plain("= ");
                            ctx.write_plain(&to_upper(&format_go(
                                "%v",
                                &[Arg::S(if option.bool_value { b"true" } else { b"false" })],
                            )));
                        }
                    }
                }
            } else if tag == TrafficOpType::Show {
                ctx.write_key_word("SHOW TRAFFIC JOBS");
            } else if tag == TrafficOpType::Cancel {
                ctx.write_key_word("CANCEL TRAFFIC JOBS");
            }
        }
        Ok(())
    }
}

impl TrimDirectionExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.direction.as_text());
        Ok(())
    }
}

impl TruncateTableStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("TRUNCATE TABLE ");
        self.table.restore(ctx)?;
        Ok(())
    }
}

impl UnaryOperationExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.op.restore(ctx)?;
        restore_expr_with_unary_op_parent(ctx, &self.v)?;
        Ok(())
    }
}

impl UnlockStatsStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("UNLOCK STATS ");
        for (index, table) in self.tables.iter().enumerate() {
            let index = index as i64;
            if index != 0 {
                ctx.write_plain(", ");
            }
            table.restore(ctx)?;
        }
        Ok(())
    }
}

impl UnlockTablesStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("UNLOCK TABLES");
        Ok(())
    }
}

impl UpdateStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let names = ctx.cte_names.len();
        let r = (|ctx: &mut RestoreCtx| -> Result<(), Error> {
            if self.with.is_some() {
                nn!(self.with.as_ref()).restore(ctx)?;
            }
            ctx.write_key_word("UPDATE ");
            if self.table_hints.len() != 0 {
                ctx.write_plain("/*+ ");
                for (i, table_hint) in self.table_hints.iter().enumerate() {
                    let i = i as i64;
                    if i != 0 {
                        ctx.write_plain(" ");
                    }
                    table_hint.restore(ctx)?;
                }
                ctx.write_plain("*/ ");
            }
            self.priority.restore(ctx)?;
            if self.priority != PriorityEnum::NoPriority {
                ctx.write_plain(" ");
            }
            if self.ignore_err {
                ctx.write_key_word("IGNORE ");
            }
            self.table_refs.restore(ctx)?;
            ctx.write_key_word(" SET ");
            for (i, assignment) in self.list.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                assignment.column.restore(ctx)?;
                ctx.write_plain("=");
                assignment.expr.restore(ctx)?;
            }
            if self.where_.is_some() {
                ctx.write_key_word(" WHERE ");
                nn!(self.where_.as_ref()).restore(ctx)?;
            }
            if self.order.is_some() {
                ctx.write_plain(" ");
                nn!(self.order.as_ref()).restore(ctx)?;
            }
            if self.limit.is_some() {
                ctx.write_plain(" ");
                nn!(self.limit.as_ref()).restore(ctx)?;
            }
            if self.returning.len() > 0 {
                ctx.write_key_word(" RETURNING ");
                restore_returning_fields(ctx, &self.returning)?;
            }
            Ok(())
        })(ctx);
        ctx.cte_names.truncate(names);
        r
    }
}

impl UseStmt {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("USE ");
        ctx.write_name(&self.db_name);
        Ok(())
    }
}

impl UserIdentity {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.current_user {
            ctx.write_key_word("CURRENT_USER");
        } else {
            ctx.write_name(&self.username);
            ctx.write_plain("@");
            ctx.write_name(&self.hostname);
        }
        Ok(())
    }
}

impl UserSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.user.restore(ctx)?;
        if self.auth_opt.is_some() {
            ctx.write_plain(" ");
            nn!(self.auth_opt.as_ref()).restore(ctx)?;
        }
        if self.dual_password_option != DualPasswordOptionType::Unset {
            ctx.write_plain(" ");
            self.dual_password_option.restore(ctx)?;
        }
        Ok(())
    }
}

impl UserToUser {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        self.old_user.restore(ctx)?;
        ctx.write_key_word(" TO ");
        self.new_user.restore(ctx)?;
        Ok(())
    }
}

impl ValuesExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("VALUES");
        ctx.write_plain("(");
        self.column.restore(ctx)?;
        ctx.write_plain(")");
        Ok(())
    }
}

impl VariableAssignment {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_system {
            ctx.write_plain("@@");
            if self.is_global {
                ctx.write_key_word("GLOBAL");
            } else if self.is_instance {
                ctx.write_key_word("INSTANCE");
            } else {
                ctx.write_key_word("SESSION");
            }
            ctx.write_plain(".");
        } else if !same(&self.name, "SetNAMES") && !same(&self.name, "SetCharset") {
            ctx.write_key_word("@");
        }
        if same(&self.name, "SetNAMES") {
            ctx.write_key_word("NAMES ");
        } else if same(&self.name, "SetCharset") {
            ctx.write_key_word("CHARSET ");
        } else {
            ctx.write_name(&self.name);
            ctx.write_plain("=");
        }
        if self.is_system && is_embedding_api_key_sys_var(&self.name) {
            ctx.write_string("******");
        } else if same(&self.name, "tidb_cloud_storage_uri") {
            ctx.write_plain(&redact_url(
                &nn!(self.value.pick::<ValueExpr>()).get_string(),
            ));
        } else {
            self.value.restore(ctx)?;
        }
        if self.extend_value.is_some() {
            ctx.write_key_word(" COLLATE ");
            nn!(self.extend_value.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl VariableExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.is_system {
            ctx.write_plain("@@");
            if self.explicit_scope {
                if self.is_global {
                    ctx.write_key_word("GLOBAL");
                } else if self.is_instance {
                    ctx.write_key_word("INSTANCE");
                } else {
                    ctx.write_key_word("SESSION");
                }
                ctx.write_plain(".");
            }
        } else {
            ctx.write_plain("@");
        }
        ctx.write_name(&self.name);
        if self.value.is_some() {
            ctx.write_plain(":=");
            nn!(self.value.as_ref()).restore(ctx)?;
        }
        Ok(())
    }
}

impl WhenClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WHEN ");
        self.expr.restore(ctx)?;
        ctx.write_key_word(" THEN ");
        self.result.restore(ctx)?;
        Ok(())
    }
}

impl WildCardField {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let mut schema = self.schema.o();
            if !schema.is_empty() {
                ctx.write_name(&schema);
                ctx.write_plain(".");
            }
        }
        {
            let mut table = self.table.o();
            if !table.is_empty() {
                ctx.write_name(&table);
                ctx.write_plain(".");
            }
        }
        ctx.write_plain("*");
        Ok(())
    }
}

impl WindowFuncExpr {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(&self.name);
        ctx.write_plain("(");
        for (i, v) in self.args.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            } else if self.distinct {
                ctx.write_key_word("DISTINCT ");
            }
            v.restore(ctx)?;
        }
        ctx.write_plain(")");
        if self.from_last {
            ctx.write_key_word(" FROM LAST");
        }
        if self.ignore_null {
            ctx.write_key_word(" IGNORE NULLS");
        }
        ctx.write_key_word(" OVER ");
        self.spec.restore(ctx)?;
        Ok(())
    }
}

impl WindowSpec {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let mut name = self.name.o();
            if !name.is_empty() {
                ctx.write_name(&name);
                if self.only_alias {
                    return Ok(());
                }
                ctx.write_key_word(" AS ");
            }
        }
        ctx.write_plain("(");
        let mut sep = "";
        {
            let mut ref_name = self.ref_.o();
            if !ref_name.is_empty() {
                ctx.write_name(&ref_name);
                sep = " ";
            }
        }
        if self.partition_by.is_some() {
            ctx.write_plain(sep);
            nn!(self.partition_by.as_ref()).restore(ctx)?;
            sep = " ";
        }
        if self.order_by.is_some() {
            ctx.write_plain(sep);
            nn!(self.order_by.as_ref()).restore(ctx)?;
            sep = " ";
        }
        if self.frame.is_some() {
            ctx.write_plain(sep);
            nn!(self.frame.as_ref()).restore(ctx)?;
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl WithClause {
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WITH ");
        if self.is_recursive {
            ctx.write_key_word("RECURSIVE ");
        }
        for (i, cte) in self.ct_es.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            cte.restore(ctx)?;
        }
        ctx.write_plain(" ");
        Ok(())
    }
}

impl AlterTableStmt {
    fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        use AlterTableType as T;
        let skip = ctx.flags.has_skip_placement_rule_for_restore_flag();
        if skip && self.have_only_placement_options() {
            return Ok(());
        }
        ctx.write_key_word("ALTER TABLE ");
        self.table.restore(ctx)?;
        let mut first = true;
        for spec in &self.specs {
            if skip && spec.is_all_placement_rule() {
                continue;
            }
            let mut changed = None;
            if spec.tp == T::Option {
                if spec.options.is_empty() {
                    continue;
                }
                if ctx.flags.has_restore_with_ttl_enable_off() {
                    let options = table_options_with_restore_ttl_flag(ctx.flags, &spec.options);
                    if options.is_empty() {
                        continue;
                    }
                    changed = Some(AlterTableSpec {
                        options,
                        ..spec.clone()
                    });
                }
            }
            let alone = matches!(
                spec.tp,
                T::Partition
                    | T::RemovePartitioning
                    | T::ImportTablespace
                    | T::DiscardTablespace
                    | T::AffinityPolicy
                    | T::PartitionAffinityPolicy
            );
            ctx.write_plain(if first || alone { " " } else { ", " });
            first = false;
            changed.as_ref().unwrap_or(spec).restore(ctx)?;
        }
        Ok(())
    }
}

impl AlterTableStmt {
    pub fn have_only_placement_options(&self) -> bool {
        for n in &self.specs {
            if n.tp != AlterTableType::PartitionOptions {
                return false;
            }
            if !n.is_all_placement_rule() {
                return false;
            }
        }
        return true;
    }
}

impl PartitionDefinitionClauseHistory {
    pub fn validate(&self, pt: PartitionType, _: i64) -> Result<(), Error> {
        {
            if pt == PartitionType::None || pt == PartitionType::SystemTime {
            } else {
                return Err(errs::AST_ERR_WRONG_PARTITION_TYPE_EXPECTED_SYSTEM_TIME.plain());
            }
        }
        Ok(())
    }
}

impl PartitionDefinitionClauseIn {
    pub(crate) fn validate(&self, pt: PartitionType, columns: i64) -> Result<(), Error> {
        if !matches!(pt, PartitionType::List | PartitionType::None) {
            return Err(
                errs::AST_ERR_PARTITION_WRONG_VALUES.with(&[Arg::S(b"LIST"), Arg::S(b"IN")])
            );
        }
        let only_default = |v: &[Expr]| matches!(v, [Expr::Default(_)]);
        let Some(first) = self.values.first() else {
            return Ok(());
        };
        let (mut next, mut expected) = (1, first.len());
        // DEFAULT can stand alone beside lists of values.
        if only_default(first) && self.values.len() > 1 {
            expected = self.values[1].len();
            next = 2;
        }
        if self.values[next..]
            .iter()
            .any(|v| v.len() != expected && !only_default(v))
        {
            return Err(errs::AST_ERR_PARTITION_COLUMN_LIST.plain());
        }
        if columns == 0 && expected != 1 {
            return Err(errs::AST_ERR_ROW_SINGLE_PARTITION_FIELD.plain());
        }
        if columns > 0
            && expected as i64 != columns
            && !(self.values.len() == 1 && only_default(first))
        {
            return Err(errs::AST_ERR_PARTITION_COLUMN_LIST.plain());
        }
        Ok(())
    }
}

impl PartitionDefinitionClauseLessThan {
    pub fn validate(&self, pt: PartitionType, columns: i64) -> Result<(), Error> {
        {
            if pt == PartitionType::Range || pt == PartitionType::None {
            } else {
                return Err(errs::AST_ERR_PARTITION_WRONG_VALUES
                    .with(&[Arg::S(bytes("RANGE")), Arg::S(bytes("LESS THAN"))]));
            }
        }
        {
            if columns == 0 && self.exprs.len() != 1 {
                return Err(errs::AST_ERR_TOO_MANY_VALUES.with(&[Arg::S(bytes("RANGE"))]));
            } else if columns > 0 && (self.exprs.len() as i64) != columns {
                return Err(errs::AST_ERR_PARTITION_COLUMN_LIST.plain());
            }
        }
        Ok(())
    }
}

impl PartitionDefinitionClauseNone {
    pub fn validate(&self, pt: PartitionType, _: i64) -> Result<(), Error> {
        {
            if pt == PartitionType::None {
            } else if pt == PartitionType::Range {
                return Err(errs::AST_ERR_PARTITION_REQUIRES_VALUES
                    .with(&[Arg::S(bytes("RANGE")), Arg::S(bytes("LESS THAN"))]));
            } else if pt == PartitionType::List {
                return Err(errs::AST_ERR_PARTITION_REQUIRES_VALUES
                    .with(&[Arg::S(bytes("LIST")), Arg::S(bytes("IN"))]));
            } else if pt == PartitionType::SystemTime {
                return Err(errs::AST_ERR_SYSTEM_VERSIONING_WRONG_PARTITIONS.plain());
            }
        }
        Ok(())
    }
}

impl PartitionDefinitionClauseHistory {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.current {
            ctx.write_key_word(" CURRENT");
        } else {
            ctx.write_key_word(" HISTORY");
        }
        Ok(())
    }
}

impl PartitionDefinitionClauseIn {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.values.len() == 0 {
            ctx.write_key_word(" DEFAULT");
            return Ok(());
        }
        if self.values.len() == 1 && nn!(item(&self.values, 0)).len() == 1 {
            if nn!(item(&nn!(item(&self.values, 0)), 0))
                .pick::<P<DefaultExpr>>()
                .is_some()
            {
                ctx.write_key_word(" DEFAULT");
                return Ok(());
            }
        }
        ctx.write_key_word(" VALUES IN ");
        ctx.write_plain("(");
        for (i, val_list) in self.values.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            if val_list.len() == 1 {
                nn!(item(&val_list, 0)).restore(ctx)?;
            } else {
                ctx.write_plain("(");
                for (j, val) in val_list.iter().enumerate() {
                    let j = j as i64;
                    if j != 0 {
                        ctx.write_plain(", ");
                    }
                    val.restore(ctx)?;
                }
                ctx.write_plain(")");
            }
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl PartitionDefinitionClauseLessThan {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word(" VALUES LESS THAN ");
        ctx.write_plain("(");
        for (i, expr) in self.exprs.iter().enumerate() {
            let i = i as i64;
            if i != 0 {
                ctx.write_plain(", ");
            }
            expr.restore(ctx)?;
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl PartitionDefinitionClauseNone {
    pub fn restore_inner(&self, _: &mut RestoreCtx) -> Result<(), Error> {
        Ok(())
    }
}

impl AlterDatabaseStmt {
    pub fn is_all_placement_options(&self) -> bool {
        for n in &self.options {
            {
                let tag = n.tp;
                if tag == DatabaseOptionType::PlacementPolicy {
                } else {
                    return false;
                }
            }
        }
        return true;
    }
}

impl AlterTableSpec {
    pub fn is_all_placement_rule(&self) -> bool {
        {
            let tag = self.tp;
            if tag == AlterTableType::PartitionAttributes
                || tag == AlterTableType::PartitionOptions
                || tag == AlterTableType::Option
                || tag == AlterTableType::Attributes
            {
                for o in &self.options {
                    if o.tp != TableOptionType::PlacementPolicy {
                        return false;
                    }
                }
                return true;
            } else {
                return false;
            }
        }
    }
}

impl LockType {
    pub fn as_text(self) -> &'static str {
        {
            if self == LockType::None {
                return "NONE";
            } else if self == LockType::Default {
                return "DEFAULT";
            } else if self == LockType::Shared {
                return "SHARED";
            } else if self == LockType::Exclusive {
                return "EXCLUSIVE";
            }
        }
        return "";
    }
}

impl AlgorithmType {
    pub fn as_text(self) -> &'static str {
        {
            if self == AlgorithmType::Default {
                return "DEFAULT";
            } else if self == AlgorithmType::Copy {
                return "COPY";
            } else if self == AlgorithmType::Inplace {
                return "INPLACE";
            } else if self == AlgorithmType::Instant {
                return "INSTANT";
            } else {
                return "DEFAULT";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl DualPasswordOptionType {
    pub fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            if self == DualPasswordOptionType::RetainCurrent {
                ctx.write_key_word("RETAIN CURRENT PASSWORD");
            } else if self == DualPasswordOptionType::DiscardOld {
                ctx.write_key_word("DISCARD OLD PASSWORD");
            } else {
                return Err(Error::plain(&format_go(
                    "Unsupported DualPasswordOptionType %d",
                    &[Arg::I(self as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl HistogramOperationType {
    pub fn as_text(self) -> &'static str {
        {
            if self == HistogramOperationType::Update {
                return "UPDATE HISTOGRAM";
            } else if self == HistogramOperationType::Drop {
                return "DROP HISTOGRAM";
            }
        }
        return "";
    }
}

impl BRIEOptionType {
    pub fn as_text(self) -> &'static str {
        {
            if self == BRIEOptionType::RateLimit {
                return "RATE_LIMIT";
            } else if self == BRIEOptionType::Concurrency {
                return "CONCURRENCY";
            } else if self == BRIEOptionType::Checksum {
                return "CHECKSUM";
            } else if self == BRIEOptionType::SendCreds {
                return "SEND_CREDENTIALS_TO_TIKV";
            } else if self == BRIEOptionType::BackupTimeAgo
                || self == BRIEOptionType::BackupTS
                || self == BRIEOptionType::BackupTSO
            {
                return "SNAPSHOT";
            } else if self == BRIEOptionType::LastBackupTS || self == BRIEOptionType::LastBackupTSO
            {
                return "LAST_BACKUP";
            } else if self == BRIEOptionType::Online {
                return "ONLINE";
            } else if self == BRIEOptionType::Checkpoint {
                return "CHECKPOINT";
            } else if self == BRIEOptionType::Analyze {
                return "ANALYZE";
            } else if self == BRIEOptionType::Backend {
                return "BACKEND";
            } else if self == BRIEOptionType::OnDuplicate {
                return "ON_DUPLICATE";
            } else if self == BRIEOptionType::SkipSchemaFiles {
                return "SKIP_SCHEMA_FILES";
            } else if self == BRIEOptionType::StrictFormat {
                return "STRICT_FORMAT";
            } else if self == BRIEOptionType::TiKVImporter {
                return "TIKV_IMPORTER";
            } else if self == BRIEOptionType::Resume {
                return "RESUME";
            } else if self == BRIEOptionType::CSVBackslashEscape {
                return "CSV_BACKSLASH_ESCAPE";
            } else if self == BRIEOptionType::CSVDelimiter {
                return "CSV_DELIMITER";
            } else if self == BRIEOptionType::CSVHeader {
                return "CSV_HEADER";
            } else if self == BRIEOptionType::CSVNotNull {
                return "CSV_NOT_NULL";
            } else if self == BRIEOptionType::CSVNull {
                return "CSV_NULL";
            } else if self == BRIEOptionType::CSVSeparator {
                return "CSV_SEPARATOR";
            } else if self == BRIEOptionType::CSVTrimLastSeparators {
                return "CSV_TRIM_LAST_SEPARATORS";
            } else if self == BRIEOptionType::FullBackupStorage {
                return "FULL_BACKUP_STORAGE";
            } else if self == BRIEOptionType::RestoredTS {
                return "RESTORED_TS";
            } else if self == BRIEOptionType::StartTS {
                return "START_TS";
            } else if self == BRIEOptionType::UntilTS {
                return "UNTIL_TS";
            } else if self == BRIEOptionType::GCTTL {
                return "GC_TTL";
            } else if self == BRIEOptionType::WaitTiflashReady {
                return "WAIT_TIFLASH_READY";
            } else if self == BRIEOptionType::WithSysTable {
                return "WITH_SYS_TABLE";
            } else if self == BRIEOptionType::IgnoreStats {
                return "IGNORE_STATS";
            } else if self == BRIEOptionType::LoadStats {
                return "LOAD_STATS";
            } else if self == BRIEOptionType::ChecksumConcurrency {
                return "CHECKSUM_CONCURRENCY";
            } else if self == BRIEOptionType::CompressionLevel {
                return "COMPRESSION_LEVEL";
            } else if self == BRIEOptionType::Compression {
                return "COMPRESSION_TYPE";
            } else if self == BRIEOptionType::EncryptionMethod {
                return "ENCRYPTION_METHOD";
            } else if self == BRIEOptionType::EncryptionKeyFile {
                return "ENCRYPTION_KEY_FILE";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl BRIEOptionLevel {
    pub fn as_text(self) -> &'static str {
        {
            if self == BRIEOptionLevel::Off {
                return "OFF";
            } else if self == BRIEOptionLevel::Optional {
                return "OPTIONAL";
            } else if self == BRIEOptionLevel::Required {
                return "REQUIRED";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl BRIEKind {
    pub fn as_text(self) -> &'static str {
        {
            if self == BRIEKind::Backup {
                return "BACKUP";
            } else if self == BRIEKind::Restore {
                return "RESTORE";
            } else if self == BRIEKind::StreamStart {
                return "BACKUP LOGS";
            } else if self == BRIEKind::StreamStop {
                return "STOP BACKUP LOGS";
            } else if self == BRIEKind::StreamPause {
                return "PAUSE BACKUP LOGS";
            } else if self == BRIEKind::StreamResume {
                return "RESUME BACKUP LOGS";
            } else if self == BRIEKind::StreamStatus {
                return "SHOW BACKUP LOGS STATUS";
            } else if self == BRIEKind::StreamMetaData {
                return "SHOW BACKUP LOGS METADATA";
            } else if self == BRIEKind::StreamPurge {
                return "PURGE BACKUP LOGS";
            } else if self == BRIEKind::RestorePIT {
                return "RESTORE POINT";
            } else if self == BRIEKind::ShowJob {
                return "SHOW BR JOB";
            } else if self == BRIEKind::ShowQuery {
                return "SHOW BR JOB QUERY";
            } else if self == BRIEKind::CancelJob {
                return "CANCEL BR JOB";
            } else if self == BRIEKind::ShowBackupMeta {
                return "SHOW BACKUP METADATA";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl CalibrateResourceType {
    pub fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            if self == CalibrateResourceType::TPCC {
                ctx.write_key_word(" WORKLOAD TPCC");
            } else if self == CalibrateResourceType::OLTPREADWRITE {
                ctx.write_key_word(" WORKLOAD OLTP_READ_WRITE");
            } else if self == CalibrateResourceType::OLTPREADONLY {
                ctx.write_key_word(" WORKLOAD OLTP_READ_ONLY");
            } else if self == CalibrateResourceType::OLTPWRITEONLY {
                ctx.write_key_word(" WORKLOAD OLTP_WRITE_ONLY");
            } else if self == CalibrateResourceType::TPCH10 {
                ctx.write_key_word(" WORKLOAD TPCH_10");
            }
        }
        Ok(())
    }
}

impl PrimaryKeyType {
    pub fn as_text(self) -> &'static str {
        {
            if self == PrimaryKeyType::Clustered {
                return "CLUSTERED";
            } else if self == PrimaryKeyType::NonClustered {
                return "NONCLUSTERED";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl CompletionType {
    pub fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            if self == CompletionType::Default {
            } else if self == CompletionType::Chain {
                ctx.write_key_word(" AND CHAIN");
            } else if self == CompletionType::Release {
                ctx.write_key_word(" RELEASE");
            }
        }
        Ok(())
    }
}

impl TableName {
    pub fn restore_name(&self, ctx: &mut RestoreCtx) {
        if !ctx.flags.has_without_schema_name_flag() {
            if !self.schema.o().is_empty() {
                ctx.write_name(self.schema.o());
                ctx.write_plain(".");
            } else if !ctx.default_db.is_empty() && !self.is_alias {
                if !ctx.is_cte_table_name(self.name.l()) {
                    let s = ctx.default_db.clone();
                    ctx.write_name(&s);
                    ctx.write_plain(".");
                }
            }
        }
        ctx.write_name(self.name.o());
    }
}

impl IndexOption {
    pub fn is_empty(&self) -> bool {
        if self.primary_key_tp != PrimaryKeyType::Default
            || self.key_block_size > 0
            || self.tp != IndexType::Invalid
            || self.full_text_parser.is_some()
            || !self.comment.is_empty()
            || self.global
            || self.visibility != IndexVisibility::Default
            || self.split_opt.is_some()
            || self.auto_pre_split
            || self.secondary_engine_attr.len() > 0
            || self.condition.is_some()
        {
            return false;
        }
        return true;
    }
}

impl ViewAlgorithm {
    pub fn as_text(self) -> &'static str {
        {
            let tag = self;
            if tag == ViewAlgorithm::Merge {
                return "MERGE";
            } else if tag == ViewAlgorithm::Temptable {
                return "TEMPTABLE";
            } else if tag == ViewAlgorithm::Undefined {
                return "UNDEFINED";
            } else {
                return "UNDEFINED";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl ViewSecurity {
    pub fn as_text(self) -> &'static str {
        {
            let tag = self;
            if tag == ViewSecurity::Invoker {
                return "INVOKER";
            } else if tag == ViewSecurity::Definer {
                return "DEFINER";
            } else {
                return "DEFINER";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl ViewCheckOption {
    pub fn as_text(self) -> &'static str {
        {
            let tag = self;
            if tag == ViewCheckOption::Local {
                return "LOCAL";
            } else if tag == ViewCheckOption::Cascaded {
                return "CASCADED";
            } else {
                return "CASCADED";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl PriorityEnum {
    pub fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self;
            if tag == PriorityEnum::NoPriority {
                return Ok(());
            } else if tag == PriorityEnum::LowPriority {
                ctx.write_key_word("LOW_PRIORITY");
            } else if tag == PriorityEnum::HighPriority {
                ctx.write_key_word("HIGH_PRIORITY");
            } else if tag == PriorityEnum::DelayedPriority {
                ctx.write_key_word("DELAYED");
            } else {
                return Err(Error::plain(&format_go(
                    "undefined PriorityEnum Type[%d]",
                    &[Arg::I(self as i64)],
                )));
            }
        }
        Ok(())
    }
}

impl TimeUnitType {
    pub fn as_text(self) -> &'static str {
        {
            if self == TimeUnitType::Microsecond {
                return "MICROSECOND";
            } else if self == TimeUnitType::Second {
                return "SECOND";
            } else if self == TimeUnitType::Minute {
                return "MINUTE";
            } else if self == TimeUnitType::Hour {
                return "HOUR";
            } else if self == TimeUnitType::Day {
                return "DAY";
            } else if self == TimeUnitType::Week {
                return "WEEK";
            } else if self == TimeUnitType::Month {
                return "MONTH";
            } else if self == TimeUnitType::Quarter {
                return "QUARTER";
            } else if self == TimeUnitType::Year {
                return "YEAR";
            } else if self == TimeUnitType::SecondMicrosecond {
                return "SECOND_MICROSECOND";
            } else if self == TimeUnitType::MinuteMicrosecond {
                return "MINUTE_MICROSECOND";
            } else if self == TimeUnitType::MinuteSecond {
                return "MINUTE_SECOND";
            } else if self == TimeUnitType::HourMicrosecond {
                return "HOUR_MICROSECOND";
            } else if self == TimeUnitType::HourSecond {
                return "HOUR_SECOND";
            } else if self == TimeUnitType::HourMinute {
                return "HOUR_MINUTE";
            } else if self == TimeUnitType::DayMicrosecond {
                return "DAY_MICROSECOND";
            } else if self == TimeUnitType::DaySecond {
                return "DAY_SECOND";
            } else if self == TimeUnitType::DayMinute {
                return "DAY_MINUTE";
            } else if self == TimeUnitType::DayHour {
                return "DAY_HOUR";
            } else if self == TimeUnitType::YearMonth {
                return "YEAR_MONTH";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl FullTextParserSpec {
    pub fn restore_ngram_params(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.ngram.is_none()
            || (nn!(self.ngram.as_ref()).min_gram.is_none()
                && nn!(self.ngram.as_ref()).max_gram.is_none()
                && nn!(self.ngram.as_ref()).granularity.is_none()
                && nn!(self.ngram.as_ref()).lower_case.is_none())
        {
            return Ok(());
        }
        ctx.write_plain("(");
        let mut written = false;
        let mut write_separator = |ctx: &mut RestoreCtx| {
            if written {
                ctx.write_plain(", ");
            }
            written = true;
        };
        if nn!(self.ngram.as_ref()).min_gram.is_some() {
            write_separator(ctx);
            ctx.write_key_word("MIN_GRAM");
            ctx.write_plain(&format_go(
                " = %d",
                &[Arg::U(
                    (nn!(nn!(self.ngram.as_ref()).min_gram.clone())) as u64,
                )],
            ));
        }
        if nn!(self.ngram.as_ref()).max_gram.is_some() {
            write_separator(ctx);
            ctx.write_key_word("MAX_GRAM");
            ctx.write_plain(&format_go(
                " = %d",
                &[Arg::U(
                    (nn!(nn!(self.ngram.as_ref()).max_gram.clone())) as u64,
                )],
            ));
        }
        if nn!(self.ngram.as_ref()).granularity.is_some() {
            write_separator(ctx);
            ctx.write_key_word("GRANULARITY");
            ctx.write_plain(" = ");
            ctx.write_string(nn!(nn!(self.ngram.as_ref()).granularity.as_ref()));
        }
        if nn!(self.ngram.as_ref()).lower_case.is_some() {
            write_separator(ctx);
            ctx.write_key_word("LOWER_CASE");
            ctx.write_plain(" = ");
            if nn!(nn!(self.ngram.as_ref()).lower_case.clone()) {
                ctx.write_key_word("TRUE");
            } else {
                ctx.write_key_word("FALSE");
            }
        }
        ctx.write_plain(")");
        Ok(())
    }
}

impl FullTextParserSpec {
    pub fn restore_path_hierarchy_params(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        if self.path_hierarchy.is_none() || false {
            return Ok(());
        }
        ctx.write_plain("(");
        ctx.write_key_word("DELIMITER");
        ctx.write_plain(" = ");
        let old_flags = ctx.flags;
        if !self.no_backslash_escapes {
            ctx.flags |= RestoreFlags::RESTORE_STRING_ESCAPE_BACKSLASH;
        }
        ctx.write_string(nn!(nn!(self.path_hierarchy.as_ref()).delimiter.as_ref()));
        ctx.write_plain(")");
        ctx.flags = old_flags;
        Ok(())
    }
}

impl GetFormatSelectorType {
    pub fn as_text(self) -> &'static str {
        {
            if self == GetFormatSelectorType::Date {
                return "DATE";
            } else if self == GetFormatSelectorType::Time {
                return "TIME";
            } else if self == GetFormatSelectorType::Datetime {
                return "DATETIME";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl ObjectTypeType {
    pub fn restore(self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            if self == ObjectTypeType::None {
            } else if self == ObjectTypeType::Table {
                ctx.write_key_word("TABLE");
            } else if self == ObjectTypeType::Function {
                ctx.write_key_word("FUNCTION");
            } else if self == ObjectTypeType::Procedure {
                ctx.write_key_word("PROCEDURE");
            } else {
                return Err(Error::plain("Unsupported object type"));
            }
        }
        Ok(())
    }
}

impl IndexType {
    pub fn as_text(self) -> &'static str {
        {
            if self == IndexType::Btree {
                return "BTREE";
            } else if self == IndexType::Hash {
                return "HASH";
            } else if self == IndexType::Rtree {
                return "RTREE";
            } else if self == IndexType::Hypo {
                return "HYPO";
            } else if self == IndexType::HNSW {
                return "HNSW";
            } else if self == IndexType::Vector {
                return "VECTOR";
            } else if self == IndexType::Inverted {
                return "INVERTED";
            } else if self == IndexType::Fulltext {
                return "FULLTEXT";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl TableLockType {
    pub fn as_text(self) -> &'static str {
        {
            if self == TableLockType::None {
                return "NONE";
            } else if self == TableLockType::Read {
                return "READ";
            } else if self == TableLockType::ReadLocal {
                return "READ LOCAL";
            } else if self == TableLockType::ReadOnly {
                return "READ ONLY";
            } else if self == TableLockType::WriteLocal {
                return "WRITE LOCAL";
            } else if self == TableLockType::Write {
                return "WRITE";
            }
        }
        return "";
    }
}

impl MViewRefreshMethod {
    pub fn as_text(self) -> &'static str {
        {
            if self == MViewRefreshMethod::Fast {
                return "REFRESH FAST";
            } else {
                return "UNKNOWN";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl FulltextSearchModifier {
    pub fn with_query_expansion(self) -> bool {
        return (self & FulltextSearchModifier(16)) == FulltextSearchModifier(16);
    }
}

impl FulltextSearchModifier {
    pub fn is_boolean_mode(self) -> bool {
        return (self & FulltextSearchModifier(15)) == FulltextSearchModifier(1);
    }
}

impl ReferOptionType {
    pub fn as_text(self) -> &'static str {
        {
            if self == ReferOptionType::Restrict {
                return "RESTRICT";
            } else if self == ReferOptionType::Cascade {
                return "CASCADE";
            } else if self == ReferOptionType::SetNull {
                return "SET NULL";
            } else if self == ReferOptionType::NoAction {
                return "NO ACTION";
            } else if self == ReferOptionType::SetDefault {
                return "SET DEFAULT";
            }
        }
        return "";
    }
}

impl PartitionType {
    pub fn as_text(self) -> &'static str {
        {
            if self == PartitionType::Range {
                return "RANGE";
            } else if self == PartitionType::Hash {
                return "HASH";
            } else if self == PartitionType::List {
                return "LIST";
            } else if self == PartitionType::Key {
                return "KEY";
            } else if self == PartitionType::SystemTime {
                return "SYSTEM_TIME";
            } else if self == PartitionType::None {
                return "NONE";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl QueryWatchResourceGroupOption {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("RESOURCE GROUP ");
        if self.group_name_expr.is_some() {
            nn!(self.group_name_expr.as_ref()).restore(ctx)?;
        } else {
            ctx.write_name(self.group_name_str.o());
        }
        Ok(())
    }
}

impl RunawayWatchType {
    pub fn as_text(self) -> &'static str {
        {
            if self == RunawayWatchType::Exact {
                return "EXACT";
            } else if self == RunawayWatchType::Similar {
                return "SIMILAR";
            } else if self == RunawayWatchType::Plan {
                return "PLAN";
            } else {
                return "NONE";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl RefreshMaterializedViewType {
    pub fn as_text(self) -> &'static str {
        {
            if self == RefreshMaterializedViewType::Fast {
                return "FAST";
            } else if self == RefreshMaterializedViewType::Complete {
                return "COMPLETE";
            } else {
                return "UNKNOWN";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl RunawayActionType {
    pub fn as_text(self) -> &'static str {
        {
            if self == RunawayActionType::DryRun {
                return "DRYRUN";
            } else if self == RunawayActionType::Cooldown {
                return "COOLDOWN";
            } else if self == RunawayActionType::Kill {
                return "KILL";
            } else if self == RunawayActionType::SwitchGroup {
                return "SWITCH_GROUP";
            } else {
                return "DRYRUN";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl ResourceGroupRunawayRuleOption {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        {
            let tag = self.tp;
            if tag == RunawayRuleOptionType::ExecElapsed {
                ctx.write_key_word("EXEC_ELAPSED ");
                ctx.write_plain("= ");
                ctx.write_string(&self.exec_elapsed);
            } else if tag == RunawayRuleOptionType::ProcessedKeys {
                ctx.write_key_word("PROCESSED_KEYS ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.processed_keys) as i64)]));
            } else if tag == RunawayRuleOptionType::RequestUnit {
                ctx.write_key_word("RU ");
                ctx.write_plain("= ");
                ctx.write_plain(&format_go("%d", &[Arg::I((self.request_unit) as i64)]));
            }
        }
        Ok(())
    }
}

impl ResourceGroupRunawayWatchOption {
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        ctx.write_key_word("WATCH ");
        ctx.write_plain("= ");
        ctx.write_key_word(&self.type_.as_text());
        ctx.write_plain(" ");
        ctx.write_key_word("DURATION ");
        ctx.write_plain("= ");
        if self.duration.len() > 0 {
            ctx.write_string(&self.duration);
        } else {
            ctx.write_key_word("UNLIMITED");
        }
        Ok(())
    }
}

impl SelectStmtKind {
    pub fn as_text(self) -> &'static str {
        {
            let tag = self;
            if tag == SelectStmtKind::Select {
                return "SELECT";
            } else if tag == SelectStmtKind::Table {
                return "TABLE";
            } else if tag == SelectStmtKind::Values {
                return "VALUES";
            }
        }
        return "";
    }
}

impl SelectLockType {
    pub fn as_text(self) -> &'static str {
        {
            if self == SelectLockType::None {
                return "none";
            } else if self == SelectLockType::ForUpdate {
                return "for update";
            } else if self == SelectLockType::ForShare {
                return "for share";
            } else if self == SelectLockType::ForUpdateNoWait {
                return "for update nowait";
            } else if self == SelectLockType::ForUpdateWaitN {
                return "for update wait";
            } else if self == SelectLockType::ForShareNoWait {
                return "for share nowait";
            } else if self == SelectLockType::ForUpdateSkipLocked {
                return "for update skip locked";
            } else if self == SelectLockType::ForShareSkipLocked {
                return "for share skip locked";
            }
        }
        return "unsupported select lock type";
    }
}

impl SetOprType {
    pub fn as_text(self) -> &'static str {
        {
            let tag = self;
            if tag == SetOprType::Union {
                return "UNION";
            } else if tag == SetOprType::UnionAll {
                return "UNION ALL";
            } else if tag == SetOprType::Except {
                return "EXCEPT";
            } else if tag == SetOprType::ExceptAll {
                return "EXCEPT ALL";
            } else if tag == SetOprType::Intersect {
                return "INTERSECT";
            } else if tag == SetOprType::IntersectAll {
                return "INTERSECT ALL";
            }
        }
        return "";
    }
}

impl TableName {
    pub fn restore_partitions(&self, ctx: &mut RestoreCtx) {
        if self.partition_names.len() > 0 {
            ctx.write_key_word(" PARTITION");
            ctx.write_plain("(");
            for (i, v) in self.partition_names.iter().enumerate() {
                let i = i as i64;
                if i != 0 {
                    ctx.write_plain(", ");
                }
                ctx.write_name(v.o());
            }
            ctx.write_plain(")");
        }
    }
}

impl TableName {
    pub fn restore_index_hints(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        for value in &self.index_hints {
            ctx.write_plain(" ");
            value.restore(ctx)?;
        }
        Ok(())
    }
}

impl TrimDirectionType {
    pub fn as_text(self) -> &'static str {
        {
            if self == TrimDirectionType::Both || self == TrimDirectionType::BothDefault {
                return "BOTH";
            } else if self == TrimDirectionType::Leading {
                return "LEADING";
            } else if self == TrimDirectionType::Trailing {
                return "TRAILING";
            } else {
                return "";
            }
        }
        #[allow(unreachable_code)]
        ""
    }
}

impl DeclNode {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::ProcedureCursor(x) => deep(|| x.restore(ctx)),
            Self::ProcedureDecl(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorControl(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<ProcedureCursor>> for DeclNode {
    fn get(&self) -> Option<&P<ProcedureCursor>> {
        if let Self::ProcedureCursor(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureCursor>> {
        if let Self::ProcedureCursor(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureCursor>> {
        if let Self::ProcedureCursor(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureDecl>> for DeclNode {
    fn get(&self) -> Option<&P<ProcedureDecl>> {
        if let Self::ProcedureDecl(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureDecl>> {
        if let Self::ProcedureDecl(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureDecl>> {
        if let Self::ProcedureDecl(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorControl>> for DeclNode {
    fn get(&self) -> Option<&P<ProcedureErrorControl>> {
        if let Self::ProcedureErrorControl(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorControl>> {
        if let Self::ProcedureErrorControl(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorControl>> {
        if let Self::ProcedureErrorControl(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl DeclNode {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl ErrNode {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::ProcedureErrorCon(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorState(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorVal(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<ProcedureErrorCon>> for ErrNode {
    fn get(&self) -> Option<&P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorState>> for ErrNode {
    fn get(&self) -> Option<&P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorVal>> for ErrNode {
    fn get(&self) -> Option<&P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl ErrNode {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl Expr {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::AggregateFunc(x) => deep(|| x.restore(ctx)),
            Self::Between(x) => deep(|| x.restore(ctx)),
            Self::BinaryOperation(x) => deep(|| x.restore(ctx)),
            Self::Case(x) => deep(|| x.restore(ctx)),
            Self::ColumnName(x) => deep(|| x.restore(ctx)),
            Self::CompareSubquery(x) => deep(|| x.restore(ctx)),
            Self::Default(x) => deep(|| x.restore(ctx)),
            Self::ExistsSubquery(x) => deep(|| x.restore(ctx)),
            Self::FTSQueryField(x) => deep(|| x.restore(ctx)),
            Self::FuncCall(x) => deep(|| x.restore(ctx)),
            Self::FuncCast(x) => deep(|| x.restore(ctx)),
            Self::GetFormatSelector(x) => deep(|| x.restore(ctx)),
            Self::IsNull(x) => deep(|| x.restore(ctx)),
            Self::IsTruth(x) => deep(|| x.restore(ctx)),
            Self::JSONSumCrc32(x) => deep(|| x.restore(ctx)),
            Self::MatchAgainst(x) => deep(|| x.restore(ctx)),
            Self::MaxValue(x) => deep(|| x.restore(ctx)),
            Self::Parentheses(x) => deep(|| x.restore(ctx)),
            Self::PatternIn(x) => deep(|| x.restore(ctx)),
            Self::PatternLikeOrIlike(x) => deep(|| x.restore(ctx)),
            Self::PatternRegexp(x) => deep(|| x.restore(ctx)),
            Self::Position(x) => deep(|| x.restore(ctx)),
            Self::Row(x) => deep(|| x.restore(ctx)),
            Self::SetCollation(x) => deep(|| x.restore(ctx)),
            Self::Subquery(x) => deep(|| x.restore(ctx)),
            Self::TableName(x) => deep(|| x.restore(ctx)),
            Self::TimeUnit(x) => deep(|| x.restore(ctx)),
            Self::TrimDirection(x) => deep(|| x.restore(ctx)),
            Self::UnaryOperation(x) => deep(|| x.restore(ctx)),
            Self::Values(x) => deep(|| x.restore(ctx)),
            Self::Variable(x) => deep(|| x.restore(ctx)),
            Self::WindowFunc(x) => deep(|| x.restore(ctx)),
            Self::ParamMarker(x) => deep(|| x.restore(ctx)),
            Self::Value(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<AggregateFuncExpr>> for Expr {
    fn get(&self) -> Option<&P<AggregateFuncExpr>> {
        if let Self::AggregateFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AggregateFuncExpr>> {
        if let Self::AggregateFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AggregateFuncExpr>> {
        if let Self::AggregateFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<BetweenExpr>> for Expr {
    fn get(&self) -> Option<&P<BetweenExpr>> {
        if let Self::Between(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<BetweenExpr>> {
        if let Self::Between(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<BetweenExpr>> {
        if let Self::Between(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<BinaryOperationExpr>> for Expr {
    fn get(&self) -> Option<&P<BinaryOperationExpr>> {
        if let Self::BinaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<BinaryOperationExpr>> {
        if let Self::BinaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<BinaryOperationExpr>> {
        if let Self::BinaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CaseExpr>> for Expr {
    fn get(&self) -> Option<&P<CaseExpr>> {
        if let Self::Case(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CaseExpr>> {
        if let Self::Case(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CaseExpr>> {
        if let Self::Case(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ColumnNameExpr>> for Expr {
    fn get(&self) -> Option<&P<ColumnNameExpr>> {
        if let Self::ColumnName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ColumnNameExpr>> {
        if let Self::ColumnName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ColumnNameExpr>> {
        if let Self::ColumnName(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CompareSubqueryExpr>> for Expr {
    fn get(&self) -> Option<&P<CompareSubqueryExpr>> {
        if let Self::CompareSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CompareSubqueryExpr>> {
        if let Self::CompareSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CompareSubqueryExpr>> {
        if let Self::CompareSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DefaultExpr>> for Expr {
    fn get(&self) -> Option<&P<DefaultExpr>> {
        if let Self::Default(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DefaultExpr>> {
        if let Self::Default(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DefaultExpr>> {
        if let Self::Default(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ExistsSubqueryExpr>> for Expr {
    fn get(&self) -> Option<&P<ExistsSubqueryExpr>> {
        if let Self::ExistsSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ExistsSubqueryExpr>> {
        if let Self::ExistsSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ExistsSubqueryExpr>> {
        if let Self::ExistsSubquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FTSQueryFieldExpr>> for Expr {
    fn get(&self) -> Option<&P<FTSQueryFieldExpr>> {
        if let Self::FTSQueryField(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FTSQueryFieldExpr>> {
        if let Self::FTSQueryField(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FTSQueryFieldExpr>> {
        if let Self::FTSQueryField(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FuncCallExpr>> for Expr {
    fn get(&self) -> Option<&P<FuncCallExpr>> {
        if let Self::FuncCall(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FuncCallExpr>> {
        if let Self::FuncCall(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FuncCallExpr>> {
        if let Self::FuncCall(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FuncCastExpr>> for Expr {
    fn get(&self) -> Option<&P<FuncCastExpr>> {
        if let Self::FuncCast(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FuncCastExpr>> {
        if let Self::FuncCast(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FuncCastExpr>> {
        if let Self::FuncCast(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<GetFormatSelectorExpr>> for Expr {
    fn get(&self) -> Option<&P<GetFormatSelectorExpr>> {
        if let Self::GetFormatSelector(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<GetFormatSelectorExpr>> {
        if let Self::GetFormatSelector(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<GetFormatSelectorExpr>> {
        if let Self::GetFormatSelector(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<IsNullExpr>> for Expr {
    fn get(&self) -> Option<&P<IsNullExpr>> {
        if let Self::IsNull(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<IsNullExpr>> {
        if let Self::IsNull(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<IsNullExpr>> {
        if let Self::IsNull(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<IsTruthExpr>> for Expr {
    fn get(&self) -> Option<&P<IsTruthExpr>> {
        if let Self::IsTruth(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<IsTruthExpr>> {
        if let Self::IsTruth(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<IsTruthExpr>> {
        if let Self::IsTruth(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<JSONSumCrc32Expr>> for Expr {
    fn get(&self) -> Option<&P<JSONSumCrc32Expr>> {
        if let Self::JSONSumCrc32(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<JSONSumCrc32Expr>> {
        if let Self::JSONSumCrc32(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<JSONSumCrc32Expr>> {
        if let Self::JSONSumCrc32(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<MatchAgainst>> for Expr {
    fn get(&self) -> Option<&P<MatchAgainst>> {
        if let Self::MatchAgainst(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<MatchAgainst>> {
        if let Self::MatchAgainst(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<MatchAgainst>> {
        if let Self::MatchAgainst(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<MaxValueExpr>> for Expr {
    fn get(&self) -> Option<&P<MaxValueExpr>> {
        if let Self::MaxValue(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<MaxValueExpr>> {
        if let Self::MaxValue(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<MaxValueExpr>> {
        if let Self::MaxValue(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ParenthesesExpr>> for Expr {
    fn get(&self) -> Option<&P<ParenthesesExpr>> {
        if let Self::Parentheses(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ParenthesesExpr>> {
        if let Self::Parentheses(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ParenthesesExpr>> {
        if let Self::Parentheses(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PatternInExpr>> for Expr {
    fn get(&self) -> Option<&P<PatternInExpr>> {
        if let Self::PatternIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PatternInExpr>> {
        if let Self::PatternIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PatternInExpr>> {
        if let Self::PatternIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PatternLikeOrIlikeExpr>> for Expr {
    fn get(&self) -> Option<&P<PatternLikeOrIlikeExpr>> {
        if let Self::PatternLikeOrIlike(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PatternLikeOrIlikeExpr>> {
        if let Self::PatternLikeOrIlike(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PatternLikeOrIlikeExpr>> {
        if let Self::PatternLikeOrIlike(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PatternRegexpExpr>> for Expr {
    fn get(&self) -> Option<&P<PatternRegexpExpr>> {
        if let Self::PatternRegexp(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PatternRegexpExpr>> {
        if let Self::PatternRegexp(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PatternRegexpExpr>> {
        if let Self::PatternRegexp(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PositionExpr>> for Expr {
    fn get(&self) -> Option<&P<PositionExpr>> {
        if let Self::Position(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PositionExpr>> {
        if let Self::Position(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PositionExpr>> {
        if let Self::Position(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RowExpr>> for Expr {
    fn get(&self) -> Option<&P<RowExpr>> {
        if let Self::Row(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RowExpr>> {
        if let Self::Row(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RowExpr>> {
        if let Self::Row(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetCollationExpr>> for Expr {
    fn get(&self) -> Option<&P<SetCollationExpr>> {
        if let Self::SetCollation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetCollationExpr>> {
        if let Self::SetCollation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetCollationExpr>> {
        if let Self::SetCollation(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SubqueryExpr>> for Expr {
    fn get(&self) -> Option<&P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TableNameExpr>> for Expr {
    fn get(&self) -> Option<&P<TableNameExpr>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TableNameExpr>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TableNameExpr>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TimeUnitExpr>> for Expr {
    fn get(&self) -> Option<&P<TimeUnitExpr>> {
        if let Self::TimeUnit(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TimeUnitExpr>> {
        if let Self::TimeUnit(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TimeUnitExpr>> {
        if let Self::TimeUnit(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TrimDirectionExpr>> for Expr {
    fn get(&self) -> Option<&P<TrimDirectionExpr>> {
        if let Self::TrimDirection(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TrimDirectionExpr>> {
        if let Self::TrimDirection(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TrimDirectionExpr>> {
        if let Self::TrimDirection(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<UnaryOperationExpr>> for Expr {
    fn get(&self) -> Option<&P<UnaryOperationExpr>> {
        if let Self::UnaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<UnaryOperationExpr>> {
        if let Self::UnaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<UnaryOperationExpr>> {
        if let Self::UnaryOperation(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ValuesExpr>> for Expr {
    fn get(&self) -> Option<&P<ValuesExpr>> {
        if let Self::Values(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ValuesExpr>> {
        if let Self::Values(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ValuesExpr>> {
        if let Self::Values(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<VariableExpr>> for Expr {
    fn get(&self) -> Option<&P<VariableExpr>> {
        if let Self::Variable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<VariableExpr>> {
        if let Self::Variable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<VariableExpr>> {
        if let Self::Variable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<WindowFuncExpr>> for Expr {
    fn get(&self) -> Option<&P<WindowFuncExpr>> {
        if let Self::WindowFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<WindowFuncExpr>> {
        if let Self::WindowFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<WindowFuncExpr>> {
        if let Self::WindowFunc(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<ParamMarkerExpr> for Expr {
    fn get(&self) -> Option<&ParamMarkerExpr> {
        if let Self::ParamMarker(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut ParamMarkerExpr> {
        if let Self::ParamMarker(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<ParamMarkerExpr> {
        if let Self::ParamMarker(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<ValueExpr> for Expr {
    fn get(&self) -> Option<&ValueExpr> {
        if let Self::Value(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut ValueExpr> {
        if let Self::Value(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<ValueExpr> {
        if let Self::Value(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Expr {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl SetOprNode {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::Select(x) => deep(|| x.restore(ctx)),
            Self::SetOprSelectList(x) => deep(|| x.restore(ctx)),
            Self::SetOpr(x) => deep(|| x.restore(ctx)),
            Self::Subquery(x) => deep(|| x.restore(ctx)),
            Self::TableName(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<SelectStmt>> for SetOprNode {
    fn get(&self) -> Option<&P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetOprSelectList>> for SetOprNode {
    fn get(&self) -> Option<&P<SetOprSelectList>> {
        if let Self::SetOprSelectList(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetOprSelectList>> {
        if let Self::SetOprSelectList(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetOprSelectList>> {
        if let Self::SetOprSelectList(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetOprStmt>> for SetOprNode {
    fn get(&self) -> Option<&P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SubqueryExpr>> for SetOprNode {
    fn get(&self) -> Option<&P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TableName>> for SetOprNode {
    fn get(&self) -> Option<&P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl SetOprNode {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl PartitionDefinitionClause {
    /// Writes the node as SQL.
    pub fn restore_inner(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::PartitionDefinitionClauseHistory(x) => deep(|| x.restore_inner(ctx)),
            Self::PartitionDefinitionClauseIn(x) => deep(|| x.restore_inner(ctx)),
            Self::PartitionDefinitionClauseLessThan(x) => deep(|| x.restore_inner(ctx)),
            Self::PartitionDefinitionClauseNone(x) => deep(|| x.restore_inner(ctx)),
        }
    }
}

impl PartitionDefinitionClause {
    pub(crate) fn validate(&self, a0: PartitionType, a1: i64) -> Result<(), Error> {
        match self {
            Self::PartitionDefinitionClauseHistory(x) => x.validate(a0, a1),
            Self::PartitionDefinitionClauseIn(x) => x.validate(a0, a1),
            Self::PartitionDefinitionClauseLessThan(x) => x.validate(a0, a1),
            Self::PartitionDefinitionClauseNone(x) => x.validate(a0, a1),
        }
    }
}

impl Pick<P<PartitionDefinitionClauseHistory>> for PartitionDefinitionClause {
    fn get(&self) -> Option<&P<PartitionDefinitionClauseHistory>> {
        if let Self::PartitionDefinitionClauseHistory(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PartitionDefinitionClauseHistory>> {
        if let Self::PartitionDefinitionClauseHistory(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PartitionDefinitionClauseHistory>> {
        if let Self::PartitionDefinitionClauseHistory(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PartitionDefinitionClauseIn>> for PartitionDefinitionClause {
    fn get(&self) -> Option<&P<PartitionDefinitionClauseIn>> {
        if let Self::PartitionDefinitionClauseIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PartitionDefinitionClauseIn>> {
        if let Self::PartitionDefinitionClauseIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PartitionDefinitionClauseIn>> {
        if let Self::PartitionDefinitionClauseIn(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PartitionDefinitionClauseLessThan>> for PartitionDefinitionClause {
    fn get(&self) -> Option<&P<PartitionDefinitionClauseLessThan>> {
        if let Self::PartitionDefinitionClauseLessThan(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PartitionDefinitionClauseLessThan>> {
        if let Self::PartitionDefinitionClauseLessThan(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PartitionDefinitionClauseLessThan>> {
        if let Self::PartitionDefinitionClauseLessThan(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PartitionDefinitionClauseNone>> for PartitionDefinitionClause {
    fn get(&self) -> Option<&P<PartitionDefinitionClauseNone>> {
        if let Self::PartitionDefinitionClauseNone(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PartitionDefinitionClauseNone>> {
        if let Self::PartitionDefinitionClauseNone(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PartitionDefinitionClauseNone>> {
        if let Self::PartitionDefinitionClauseNone(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl PartitionDefinitionClause {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl ResultSet {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::Join(x) => deep(|| x.restore(ctx)),
            Self::Select(x) => deep(|| x.restore(ctx)),
            Self::SetOpr(x) => deep(|| x.restore(ctx)),
            Self::Subquery(x) => deep(|| x.restore(ctx)),
            Self::TableName(x) => deep(|| x.restore(ctx)),
            Self::TableSource(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<Join>> for ResultSet {
    fn get(&self) -> Option<&P<Join>> {
        if let Self::Join(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<Join>> {
        if let Self::Join(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<Join>> {
        if let Self::Join(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SelectStmt>> for ResultSet {
    fn get(&self) -> Option<&P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetOprStmt>> for ResultSet {
    fn get(&self) -> Option<&P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SubqueryExpr>> for ResultSet {
    fn get(&self) -> Option<&P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SubqueryExpr>> {
        if let Self::Subquery(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TableName>> for ResultSet {
    fn get(&self) -> Option<&P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TableName>> {
        if let Self::TableName(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TableSource>> for ResultSet {
    fn get(&self) -> Option<&P<TableSource>> {
        if let Self::TableSource(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TableSource>> {
        if let Self::TableSource(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TableSource>> {
        if let Self::TableSource(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl ResultSet {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}

impl Stmt {
    /// Writes the node as SQL.
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        match self {
            Self::AddQueryWatch(x) => deep(|| x.restore(ctx)),
            Self::Admin(x) => deep(|| x.restore(ctx)),
            Self::AlterDatabase(x) => deep(|| x.restore(ctx)),
            Self::AlterInstance(x) => deep(|| x.restore(ctx)),
            Self::AlterMaterializedViewLog(x) => deep(|| x.restore(ctx)),
            Self::AlterMaterializedView(x) => deep(|| x.restore(ctx)),
            Self::AlterPlacementPolicy(x) => deep(|| x.restore(ctx)),
            Self::AlterRange(x) => deep(|| x.restore(ctx)),
            Self::AlterResourceGroup(x) => deep(|| x.restore(ctx)),
            Self::AlterSequence(x) => deep(|| x.restore(ctx)),
            Self::AlterTable(x) => deep(|| x.restore(ctx)),
            Self::AlterUser(x) => deep(|| x.restore(ctx)),
            Self::AnalyzeTable(x) => deep(|| x.restore(ctx)),
            Self::BRIE(x) => deep(|| x.restore(ctx)),
            Self::Begin(x) => deep(|| x.restore(ctx)),
            Self::Binlog(x) => deep(|| x.restore(ctx)),
            Self::CalibrateResource(x) => deep(|| x.restore(ctx)),
            Self::Call(x) => deep(|| x.restore(ctx)),
            Self::CancelDistributionJob(x) => deep(|| x.restore(ctx)),
            Self::CancelMaterializedViewJob(x) => deep(|| x.restore(ctx)),
            Self::CleanupTableLock(x) => deep(|| x.restore(ctx)),
            Self::Commit(x) => deep(|| x.restore(ctx)),
            Self::CompactTable(x) => deep(|| x.restore(ctx)),
            Self::CompareMaterializedView(x) => deep(|| x.restore(ctx)),
            Self::CreateAffinityTableGroup(x) => deep(|| x.restore(ctx)),
            Self::CreateBinding(x) => deep(|| x.restore(ctx)),
            Self::CreateDatabase(x) => deep(|| x.restore(ctx)),
            Self::CreateIndex(x) => deep(|| x.restore(ctx)),
            Self::CreateMaskingPolicy(x) => deep(|| x.restore(ctx)),
            Self::CreateMaterializedViewLog(x) => deep(|| x.restore(ctx)),
            Self::CreateMaterializedView(x) => deep(|| x.restore(ctx)),
            Self::CreatePlacementPolicy(x) => deep(|| x.restore(ctx)),
            Self::CreateResourceGroup(x) => deep(|| x.restore(ctx)),
            Self::CreateSequence(x) => deep(|| x.restore(ctx)),
            Self::CreateStatistics(x) => deep(|| x.restore(ctx)),
            Self::CreateTable(x) => deep(|| x.restore(ctx)),
            Self::CreateUser(x) => deep(|| x.restore(ctx)),
            Self::CreateView(x) => deep(|| x.restore(ctx)),
            Self::Deallocate(x) => deep(|| x.restore(ctx)),
            Self::Delete(x) => deep(|| x.restore(ctx)),
            Self::DistributeTable(x) => deep(|| x.restore(ctx)),
            Self::Do(x) => deep(|| x.restore(ctx)),
            Self::DropAffinityTableGroup(x) => deep(|| x.restore(ctx)),
            Self::DropBinding(x) => deep(|| x.restore(ctx)),
            Self::DropDatabase(x) => deep(|| x.restore(ctx)),
            Self::DropIndex(x) => deep(|| x.restore(ctx)),
            Self::DropMaterializedViewLog(x) => deep(|| x.restore(ctx)),
            Self::DropMaterializedView(x) => deep(|| x.restore(ctx)),
            Self::DropPlacementPolicy(x) => deep(|| x.restore(ctx)),
            Self::DropProcedure(x) => deep(|| x.restore(ctx)),
            Self::DropQueryWatch(x) => deep(|| x.restore(ctx)),
            Self::DropResourceGroup(x) => deep(|| x.restore(ctx)),
            Self::DropSequence(x) => deep(|| x.restore(ctx)),
            Self::DropStatistics(x) => deep(|| x.restore(ctx)),
            Self::DropStats(x) => deep(|| x.restore(ctx)),
            Self::DropTable(x) => deep(|| x.restore(ctx)),
            Self::DropUser(x) => deep(|| x.restore(ctx)),
            Self::Execute(x) => deep(|| x.restore(ctx)),
            Self::ExplainFor(x) => deep(|| x.restore(ctx)),
            Self::Explain(x) => deep(|| x.restore(ctx)),
            Self::FlashBackDatabase(x) => deep(|| x.restore(ctx)),
            Self::FlashBackTable(x) => deep(|| x.restore(ctx)),
            Self::FlashBackToTimestamp(x) => deep(|| x.restore(ctx)),
            Self::Flush(x) => deep(|| x.restore(ctx)),
            Self::GrantProxy(x) => deep(|| x.restore(ctx)),
            Self::GrantRole(x) => deep(|| x.restore(ctx)),
            Self::Grant(x) => deep(|| x.restore(ctx)),
            Self::Help(x) => deep(|| x.restore(ctx)),
            Self::ImportIntoAction(x) => deep(|| x.restore(ctx)),
            Self::ImportInto(x) => deep(|| x.restore(ctx)),
            Self::Insert(x) => deep(|| x.restore(ctx)),
            Self::Kill(x) => deep(|| x.restore(ctx)),
            Self::LoadData(x) => deep(|| x.restore(ctx)),
            Self::LoadStats(x) => deep(|| x.restore(ctx)),
            Self::LockStats(x) => deep(|| x.restore(ctx)),
            Self::LockTables(x) => deep(|| x.restore(ctx)),
            Self::NonTransactionalDML(x) => deep(|| x.restore(ctx)),
            Self::OptimizeTable(x) => deep(|| x.restore(ctx)),
            Self::PlanReplayer(x) => deep(|| x.restore(ctx)),
            Self::Prepare(x) => deep(|| x.restore(ctx)),
            Self::ProcedureBlock(x) => deep(|| x.restore(ctx)),
            Self::ProcedureCloseCur(x) => deep(|| x.restore(ctx)),
            Self::ProcedureElseBlock(x) => deep(|| x.restore(ctx)),
            Self::ProcedureElseIfBlock(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorCon(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorState(x) => deep(|| x.restore(ctx)),
            Self::ProcedureErrorVal(x) => deep(|| x.restore(ctx)),
            Self::ProcedureFetchInto(x) => deep(|| x.restore(ctx)),
            Self::ProcedureIfBlock(x) => deep(|| x.restore(ctx)),
            Self::ProcedureIfInfo(x) => deep(|| x.restore(ctx)),
            Self::ProcedureInfo(x) => deep(|| x.restore(ctx)),
            Self::ProcedureJump(x) => deep(|| x.restore(ctx)),
            Self::ProcedureLabelBlock(x) => deep(|| x.restore(ctx)),
            Self::ProcedureLabelLoop(x) => deep(|| x.restore(ctx)),
            Self::ProcedureOpenCur(x) => deep(|| x.restore(ctx)),
            Self::ProcedureRepeat(x) => deep(|| x.restore(ctx)),
            Self::ProcedureWhile(x) => deep(|| x.restore(ctx)),
            Self::PurgeMaterializedViewLog(x) => deep(|| x.restore(ctx)),
            Self::RecommendIndex(x) => deep(|| x.restore(ctx)),
            Self::RecoverTable(x) => deep(|| x.restore(ctx)),
            Self::RefreshMaterializedView(x) => deep(|| x.restore(ctx)),
            Self::RefreshStats(x) => deep(|| x.restore(ctx)),
            Self::ReleaseSavepoint(x) => deep(|| x.restore(ctx)),
            Self::RenameTable(x) => deep(|| x.restore(ctx)),
            Self::RenameUser(x) => deep(|| x.restore(ctx)),
            Self::RepairAffinityTableGroup(x) => deep(|| x.restore(ctx)),
            Self::RepairTable(x) => deep(|| x.restore(ctx)),
            Self::Restart(x) => deep(|| x.restore(ctx)),
            Self::RevokeRole(x) => deep(|| x.restore(ctx)),
            Self::Revoke(x) => deep(|| x.restore(ctx)),
            Self::Rollback(x) => deep(|| x.restore(ctx)),
            Self::Savepoint(x) => deep(|| x.restore(ctx)),
            Self::SearchCase(x) => deep(|| x.restore(ctx)),
            Self::SearchWhenThen(x) => deep(|| x.restore(ctx)),
            Self::Select(x) => deep(|| x.restore(ctx)),
            Self::SetBinding(x) => deep(|| x.restore(ctx)),
            Self::SetConfig(x) => deep(|| x.restore(ctx)),
            Self::SetDefaultRole(x) => deep(|| x.restore(ctx)),
            Self::SetOpr(x) => deep(|| x.restore(ctx)),
            Self::SetPwd(x) => deep(|| x.restore(ctx)),
            Self::SetResourceGroup(x) => deep(|| x.restore(ctx)),
            Self::SetRole(x) => deep(|| x.restore(ctx)),
            Self::SetSessionStates(x) => deep(|| x.restore(ctx)),
            Self::Set(x) => deep(|| x.restore(ctx)),
            Self::Show(x) => deep(|| x.restore(ctx)),
            Self::Shutdown(x) => deep(|| x.restore(ctx)),
            Self::SimpleCase(x) => deep(|| x.restore(ctx)),
            Self::SimpleWhenThen(x) => deep(|| x.restore(ctx)),
            Self::SplitRegion(x) => deep(|| x.restore(ctx)),
            Self::Trace(x) => deep(|| x.restore(ctx)),
            Self::Traffic(x) => deep(|| x.restore(ctx)),
            Self::TruncateTable(x) => deep(|| x.restore(ctx)),
            Self::UnlockStats(x) => deep(|| x.restore(ctx)),
            Self::UnlockTables(x) => deep(|| x.restore(ctx)),
            Self::Update(x) => deep(|| x.restore(ctx)),
            Self::Use(x) => deep(|| x.restore(ctx)),
        }
    }
}

impl Pick<P<AddQueryWatchStmt>> for Stmt {
    fn get(&self) -> Option<&P<AddQueryWatchStmt>> {
        if let Self::AddQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AddQueryWatchStmt>> {
        if let Self::AddQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AddQueryWatchStmt>> {
        if let Self::AddQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AdminStmt>> for Stmt {
    fn get(&self) -> Option<&P<AdminStmt>> {
        if let Self::Admin(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AdminStmt>> {
        if let Self::Admin(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AdminStmt>> {
        if let Self::Admin(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterDatabaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterDatabaseStmt>> {
        if let Self::AlterDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterDatabaseStmt>> {
        if let Self::AlterDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterDatabaseStmt>> {
        if let Self::AlterDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterInstanceStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterInstanceStmt>> {
        if let Self::AlterInstance(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterInstanceStmt>> {
        if let Self::AlterInstance(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterInstanceStmt>> {
        if let Self::AlterInstance(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterMaterializedViewLogStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterMaterializedViewLogStmt>> {
        if let Self::AlterMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterMaterializedViewLogStmt>> {
        if let Self::AlterMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterMaterializedViewLogStmt>> {
        if let Self::AlterMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterMaterializedViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterMaterializedViewStmt>> {
        if let Self::AlterMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterMaterializedViewStmt>> {
        if let Self::AlterMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterMaterializedViewStmt>> {
        if let Self::AlterMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterPlacementPolicyStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterPlacementPolicyStmt>> {
        if let Self::AlterPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterPlacementPolicyStmt>> {
        if let Self::AlterPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterPlacementPolicyStmt>> {
        if let Self::AlterPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterRangeStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterRangeStmt>> {
        if let Self::AlterRange(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterRangeStmt>> {
        if let Self::AlterRange(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterRangeStmt>> {
        if let Self::AlterRange(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterResourceGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterResourceGroupStmt>> {
        if let Self::AlterResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterResourceGroupStmt>> {
        if let Self::AlterResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterResourceGroupStmt>> {
        if let Self::AlterResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterSequenceStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterSequenceStmt>> {
        if let Self::AlterSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterSequenceStmt>> {
        if let Self::AlterSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterSequenceStmt>> {
        if let Self::AlterSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterTableStmt>> {
        if let Self::AlterTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterTableStmt>> {
        if let Self::AlterTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterTableStmt>> {
        if let Self::AlterTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AlterUserStmt>> for Stmt {
    fn get(&self) -> Option<&P<AlterUserStmt>> {
        if let Self::AlterUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AlterUserStmt>> {
        if let Self::AlterUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AlterUserStmt>> {
        if let Self::AlterUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<AnalyzeTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<AnalyzeTableStmt>> {
        if let Self::AnalyzeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<AnalyzeTableStmt>> {
        if let Self::AnalyzeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<AnalyzeTableStmt>> {
        if let Self::AnalyzeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<BRIEStmt>> for Stmt {
    fn get(&self) -> Option<&P<BRIEStmt>> {
        if let Self::BRIE(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<BRIEStmt>> {
        if let Self::BRIE(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<BRIEStmt>> {
        if let Self::BRIE(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<BeginStmt>> for Stmt {
    fn get(&self) -> Option<&P<BeginStmt>> {
        if let Self::Begin(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<BeginStmt>> {
        if let Self::Begin(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<BeginStmt>> {
        if let Self::Begin(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<BinlogStmt>> for Stmt {
    fn get(&self) -> Option<&P<BinlogStmt>> {
        if let Self::Binlog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<BinlogStmt>> {
        if let Self::Binlog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<BinlogStmt>> {
        if let Self::Binlog(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CalibrateResourceStmt>> for Stmt {
    fn get(&self) -> Option<&P<CalibrateResourceStmt>> {
        if let Self::CalibrateResource(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CalibrateResourceStmt>> {
        if let Self::CalibrateResource(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CalibrateResourceStmt>> {
        if let Self::CalibrateResource(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CallStmt>> for Stmt {
    fn get(&self) -> Option<&P<CallStmt>> {
        if let Self::Call(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CallStmt>> {
        if let Self::Call(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CallStmt>> {
        if let Self::Call(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CancelDistributionJobStmt>> for Stmt {
    fn get(&self) -> Option<&P<CancelDistributionJobStmt>> {
        if let Self::CancelDistributionJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CancelDistributionJobStmt>> {
        if let Self::CancelDistributionJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CancelDistributionJobStmt>> {
        if let Self::CancelDistributionJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CancelMaterializedViewJobStmt>> for Stmt {
    fn get(&self) -> Option<&P<CancelMaterializedViewJobStmt>> {
        if let Self::CancelMaterializedViewJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CancelMaterializedViewJobStmt>> {
        if let Self::CancelMaterializedViewJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CancelMaterializedViewJobStmt>> {
        if let Self::CancelMaterializedViewJob(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CleanupTableLockStmt>> for Stmt {
    fn get(&self) -> Option<&P<CleanupTableLockStmt>> {
        if let Self::CleanupTableLock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CleanupTableLockStmt>> {
        if let Self::CleanupTableLock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CleanupTableLockStmt>> {
        if let Self::CleanupTableLock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CommitStmt>> for Stmt {
    fn get(&self) -> Option<&P<CommitStmt>> {
        if let Self::Commit(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CommitStmt>> {
        if let Self::Commit(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CommitStmt>> {
        if let Self::Commit(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CompactTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<CompactTableStmt>> {
        if let Self::CompactTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CompactTableStmt>> {
        if let Self::CompactTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CompactTableStmt>> {
        if let Self::CompactTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CompareMaterializedViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<CompareMaterializedViewStmt>> {
        if let Self::CompareMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CompareMaterializedViewStmt>> {
        if let Self::CompareMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CompareMaterializedViewStmt>> {
        if let Self::CompareMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateAffinityTableGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateAffinityTableGroupStmt>> {
        if let Self::CreateAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateAffinityTableGroupStmt>> {
        if let Self::CreateAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateAffinityTableGroupStmt>> {
        if let Self::CreateAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateBindingStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateBindingStmt>> {
        if let Self::CreateBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateBindingStmt>> {
        if let Self::CreateBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateBindingStmt>> {
        if let Self::CreateBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateDatabaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateDatabaseStmt>> {
        if let Self::CreateDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateDatabaseStmt>> {
        if let Self::CreateDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateDatabaseStmt>> {
        if let Self::CreateDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateIndexStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateIndexStmt>> {
        if let Self::CreateIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateIndexStmt>> {
        if let Self::CreateIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateIndexStmt>> {
        if let Self::CreateIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateMaskingPolicyStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateMaskingPolicyStmt>> {
        if let Self::CreateMaskingPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateMaskingPolicyStmt>> {
        if let Self::CreateMaskingPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateMaskingPolicyStmt>> {
        if let Self::CreateMaskingPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateMaterializedViewLogStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateMaterializedViewLogStmt>> {
        if let Self::CreateMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateMaterializedViewLogStmt>> {
        if let Self::CreateMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateMaterializedViewLogStmt>> {
        if let Self::CreateMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateMaterializedViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateMaterializedViewStmt>> {
        if let Self::CreateMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateMaterializedViewStmt>> {
        if let Self::CreateMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateMaterializedViewStmt>> {
        if let Self::CreateMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreatePlacementPolicyStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreatePlacementPolicyStmt>> {
        if let Self::CreatePlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreatePlacementPolicyStmt>> {
        if let Self::CreatePlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreatePlacementPolicyStmt>> {
        if let Self::CreatePlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateResourceGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateResourceGroupStmt>> {
        if let Self::CreateResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateResourceGroupStmt>> {
        if let Self::CreateResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateResourceGroupStmt>> {
        if let Self::CreateResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateSequenceStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateSequenceStmt>> {
        if let Self::CreateSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateSequenceStmt>> {
        if let Self::CreateSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateSequenceStmt>> {
        if let Self::CreateSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateStatisticsStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateStatisticsStmt>> {
        if let Self::CreateStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateStatisticsStmt>> {
        if let Self::CreateStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateStatisticsStmt>> {
        if let Self::CreateStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateTableStmt>> {
        if let Self::CreateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateTableStmt>> {
        if let Self::CreateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateTableStmt>> {
        if let Self::CreateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateUserStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateUserStmt>> {
        if let Self::CreateUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateUserStmt>> {
        if let Self::CreateUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateUserStmt>> {
        if let Self::CreateUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<CreateViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<CreateViewStmt>> {
        if let Self::CreateView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<CreateViewStmt>> {
        if let Self::CreateView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<CreateViewStmt>> {
        if let Self::CreateView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DeallocateStmt>> for Stmt {
    fn get(&self) -> Option<&P<DeallocateStmt>> {
        if let Self::Deallocate(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DeallocateStmt>> {
        if let Self::Deallocate(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DeallocateStmt>> {
        if let Self::Deallocate(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DeleteStmt>> for Stmt {
    fn get(&self) -> Option<&P<DeleteStmt>> {
        if let Self::Delete(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DeleteStmt>> {
        if let Self::Delete(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DeleteStmt>> {
        if let Self::Delete(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DistributeTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<DistributeTableStmt>> {
        if let Self::DistributeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DistributeTableStmt>> {
        if let Self::DistributeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DistributeTableStmt>> {
        if let Self::DistributeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DoStmt>> for Stmt {
    fn get(&self) -> Option<&P<DoStmt>> {
        if let Self::Do(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DoStmt>> {
        if let Self::Do(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DoStmt>> {
        if let Self::Do(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropAffinityTableGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropAffinityTableGroupStmt>> {
        if let Self::DropAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropAffinityTableGroupStmt>> {
        if let Self::DropAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropAffinityTableGroupStmt>> {
        if let Self::DropAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropBindingStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropBindingStmt>> {
        if let Self::DropBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropBindingStmt>> {
        if let Self::DropBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropBindingStmt>> {
        if let Self::DropBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropDatabaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropDatabaseStmt>> {
        if let Self::DropDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropDatabaseStmt>> {
        if let Self::DropDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropDatabaseStmt>> {
        if let Self::DropDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropIndexStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropIndexStmt>> {
        if let Self::DropIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropIndexStmt>> {
        if let Self::DropIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropIndexStmt>> {
        if let Self::DropIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropMaterializedViewLogStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropMaterializedViewLogStmt>> {
        if let Self::DropMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropMaterializedViewLogStmt>> {
        if let Self::DropMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropMaterializedViewLogStmt>> {
        if let Self::DropMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropMaterializedViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropMaterializedViewStmt>> {
        if let Self::DropMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropMaterializedViewStmt>> {
        if let Self::DropMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropMaterializedViewStmt>> {
        if let Self::DropMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropPlacementPolicyStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropPlacementPolicyStmt>> {
        if let Self::DropPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropPlacementPolicyStmt>> {
        if let Self::DropPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropPlacementPolicyStmt>> {
        if let Self::DropPlacementPolicy(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropProcedureStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropProcedureStmt>> {
        if let Self::DropProcedure(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropProcedureStmt>> {
        if let Self::DropProcedure(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropProcedureStmt>> {
        if let Self::DropProcedure(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropQueryWatchStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropQueryWatchStmt>> {
        if let Self::DropQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropQueryWatchStmt>> {
        if let Self::DropQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropQueryWatchStmt>> {
        if let Self::DropQueryWatch(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropResourceGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropResourceGroupStmt>> {
        if let Self::DropResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropResourceGroupStmt>> {
        if let Self::DropResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropResourceGroupStmt>> {
        if let Self::DropResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropSequenceStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropSequenceStmt>> {
        if let Self::DropSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropSequenceStmt>> {
        if let Self::DropSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropSequenceStmt>> {
        if let Self::DropSequence(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropStatisticsStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropStatisticsStmt>> {
        if let Self::DropStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropStatisticsStmt>> {
        if let Self::DropStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropStatisticsStmt>> {
        if let Self::DropStatistics(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropStatsStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropStatsStmt>> {
        if let Self::DropStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropStatsStmt>> {
        if let Self::DropStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropStatsStmt>> {
        if let Self::DropStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropTableStmt>> {
        if let Self::DropTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropTableStmt>> {
        if let Self::DropTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropTableStmt>> {
        if let Self::DropTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<DropUserStmt>> for Stmt {
    fn get(&self) -> Option<&P<DropUserStmt>> {
        if let Self::DropUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<DropUserStmt>> {
        if let Self::DropUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<DropUserStmt>> {
        if let Self::DropUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ExecuteStmt>> for Stmt {
    fn get(&self) -> Option<&P<ExecuteStmt>> {
        if let Self::Execute(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ExecuteStmt>> {
        if let Self::Execute(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ExecuteStmt>> {
        if let Self::Execute(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ExplainForStmt>> for Stmt {
    fn get(&self) -> Option<&P<ExplainForStmt>> {
        if let Self::ExplainFor(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ExplainForStmt>> {
        if let Self::ExplainFor(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ExplainForStmt>> {
        if let Self::ExplainFor(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ExplainStmt>> for Stmt {
    fn get(&self) -> Option<&P<ExplainStmt>> {
        if let Self::Explain(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ExplainStmt>> {
        if let Self::Explain(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ExplainStmt>> {
        if let Self::Explain(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FlashBackDatabaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<FlashBackDatabaseStmt>> {
        if let Self::FlashBackDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FlashBackDatabaseStmt>> {
        if let Self::FlashBackDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FlashBackDatabaseStmt>> {
        if let Self::FlashBackDatabase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FlashBackTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<FlashBackTableStmt>> {
        if let Self::FlashBackTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FlashBackTableStmt>> {
        if let Self::FlashBackTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FlashBackTableStmt>> {
        if let Self::FlashBackTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FlashBackToTimestampStmt>> for Stmt {
    fn get(&self) -> Option<&P<FlashBackToTimestampStmt>> {
        if let Self::FlashBackToTimestamp(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FlashBackToTimestampStmt>> {
        if let Self::FlashBackToTimestamp(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FlashBackToTimestampStmt>> {
        if let Self::FlashBackToTimestamp(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<FlushStmt>> for Stmt {
    fn get(&self) -> Option<&P<FlushStmt>> {
        if let Self::Flush(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<FlushStmt>> {
        if let Self::Flush(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<FlushStmt>> {
        if let Self::Flush(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<GrantProxyStmt>> for Stmt {
    fn get(&self) -> Option<&P<GrantProxyStmt>> {
        if let Self::GrantProxy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<GrantProxyStmt>> {
        if let Self::GrantProxy(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<GrantProxyStmt>> {
        if let Self::GrantProxy(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<GrantRoleStmt>> for Stmt {
    fn get(&self) -> Option<&P<GrantRoleStmt>> {
        if let Self::GrantRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<GrantRoleStmt>> {
        if let Self::GrantRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<GrantRoleStmt>> {
        if let Self::GrantRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<GrantStmt>> for Stmt {
    fn get(&self) -> Option<&P<GrantStmt>> {
        if let Self::Grant(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<GrantStmt>> {
        if let Self::Grant(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<GrantStmt>> {
        if let Self::Grant(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<HelpStmt>> for Stmt {
    fn get(&self) -> Option<&P<HelpStmt>> {
        if let Self::Help(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<HelpStmt>> {
        if let Self::Help(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<HelpStmt>> {
        if let Self::Help(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ImportIntoActionStmt>> for Stmt {
    fn get(&self) -> Option<&P<ImportIntoActionStmt>> {
        if let Self::ImportIntoAction(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ImportIntoActionStmt>> {
        if let Self::ImportIntoAction(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ImportIntoActionStmt>> {
        if let Self::ImportIntoAction(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ImportIntoStmt>> for Stmt {
    fn get(&self) -> Option<&P<ImportIntoStmt>> {
        if let Self::ImportInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ImportIntoStmt>> {
        if let Self::ImportInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ImportIntoStmt>> {
        if let Self::ImportInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<InsertStmt>> for Stmt {
    fn get(&self) -> Option<&P<InsertStmt>> {
        if let Self::Insert(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<InsertStmt>> {
        if let Self::Insert(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<InsertStmt>> {
        if let Self::Insert(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<KillStmt>> for Stmt {
    fn get(&self) -> Option<&P<KillStmt>> {
        if let Self::Kill(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<KillStmt>> {
        if let Self::Kill(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<KillStmt>> {
        if let Self::Kill(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<LoadDataStmt>> for Stmt {
    fn get(&self) -> Option<&P<LoadDataStmt>> {
        if let Self::LoadData(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<LoadDataStmt>> {
        if let Self::LoadData(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<LoadDataStmt>> {
        if let Self::LoadData(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<LoadStatsStmt>> for Stmt {
    fn get(&self) -> Option<&P<LoadStatsStmt>> {
        if let Self::LoadStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<LoadStatsStmt>> {
        if let Self::LoadStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<LoadStatsStmt>> {
        if let Self::LoadStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<LockStatsStmt>> for Stmt {
    fn get(&self) -> Option<&P<LockStatsStmt>> {
        if let Self::LockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<LockStatsStmt>> {
        if let Self::LockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<LockStatsStmt>> {
        if let Self::LockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<LockTablesStmt>> for Stmt {
    fn get(&self) -> Option<&P<LockTablesStmt>> {
        if let Self::LockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<LockTablesStmt>> {
        if let Self::LockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<LockTablesStmt>> {
        if let Self::LockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<NonTransactionalDMLStmt>> for Stmt {
    fn get(&self) -> Option<&P<NonTransactionalDMLStmt>> {
        if let Self::NonTransactionalDML(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<NonTransactionalDMLStmt>> {
        if let Self::NonTransactionalDML(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<NonTransactionalDMLStmt>> {
        if let Self::NonTransactionalDML(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<OptimizeTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<OptimizeTableStmt>> {
        if let Self::OptimizeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<OptimizeTableStmt>> {
        if let Self::OptimizeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<OptimizeTableStmt>> {
        if let Self::OptimizeTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PlanReplayerStmt>> for Stmt {
    fn get(&self) -> Option<&P<PlanReplayerStmt>> {
        if let Self::PlanReplayer(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PlanReplayerStmt>> {
        if let Self::PlanReplayer(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PlanReplayerStmt>> {
        if let Self::PlanReplayer(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PrepareStmt>> for Stmt {
    fn get(&self) -> Option<&P<PrepareStmt>> {
        if let Self::Prepare(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PrepareStmt>> {
        if let Self::Prepare(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PrepareStmt>> {
        if let Self::Prepare(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureBlock>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureBlock>> {
        if let Self::ProcedureBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureBlock>> {
        if let Self::ProcedureBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureBlock>> {
        if let Self::ProcedureBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureCloseCur>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureCloseCur>> {
        if let Self::ProcedureCloseCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureCloseCur>> {
        if let Self::ProcedureCloseCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureCloseCur>> {
        if let Self::ProcedureCloseCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureElseBlock>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureElseBlock>> {
        if let Self::ProcedureElseBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureElseBlock>> {
        if let Self::ProcedureElseBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureElseBlock>> {
        if let Self::ProcedureElseBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureElseIfBlock>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureElseIfBlock>> {
        if let Self::ProcedureElseIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureElseIfBlock>> {
        if let Self::ProcedureElseIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureElseIfBlock>> {
        if let Self::ProcedureElseIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorCon>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorCon>> {
        if let Self::ProcedureErrorCon(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorState>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorState>> {
        if let Self::ProcedureErrorState(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureErrorVal>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureErrorVal>> {
        if let Self::ProcedureErrorVal(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureFetchInto>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureFetchInto>> {
        if let Self::ProcedureFetchInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureFetchInto>> {
        if let Self::ProcedureFetchInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureFetchInto>> {
        if let Self::ProcedureFetchInto(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureIfBlock>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureIfBlock>> {
        if let Self::ProcedureIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureIfBlock>> {
        if let Self::ProcedureIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureIfBlock>> {
        if let Self::ProcedureIfBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureIfInfo>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureIfInfo>> {
        if let Self::ProcedureIfInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureIfInfo>> {
        if let Self::ProcedureIfInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureIfInfo>> {
        if let Self::ProcedureIfInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureInfo>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureInfo>> {
        if let Self::ProcedureInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureInfo>> {
        if let Self::ProcedureInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureInfo>> {
        if let Self::ProcedureInfo(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureJump>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureJump>> {
        if let Self::ProcedureJump(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureJump>> {
        if let Self::ProcedureJump(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureJump>> {
        if let Self::ProcedureJump(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureLabelBlock>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureLabelBlock>> {
        if let Self::ProcedureLabelBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureLabelBlock>> {
        if let Self::ProcedureLabelBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureLabelBlock>> {
        if let Self::ProcedureLabelBlock(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureLabelLoop>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureLabelLoop>> {
        if let Self::ProcedureLabelLoop(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureLabelLoop>> {
        if let Self::ProcedureLabelLoop(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureLabelLoop>> {
        if let Self::ProcedureLabelLoop(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureOpenCur>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureOpenCur>> {
        if let Self::ProcedureOpenCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureOpenCur>> {
        if let Self::ProcedureOpenCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureOpenCur>> {
        if let Self::ProcedureOpenCur(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureRepeatStmt>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureRepeatStmt>> {
        if let Self::ProcedureRepeat(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureRepeatStmt>> {
        if let Self::ProcedureRepeat(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureRepeatStmt>> {
        if let Self::ProcedureRepeat(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ProcedureWhileStmt>> for Stmt {
    fn get(&self) -> Option<&P<ProcedureWhileStmt>> {
        if let Self::ProcedureWhile(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ProcedureWhileStmt>> {
        if let Self::ProcedureWhile(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ProcedureWhileStmt>> {
        if let Self::ProcedureWhile(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<PurgeMaterializedViewLogStmt>> for Stmt {
    fn get(&self) -> Option<&P<PurgeMaterializedViewLogStmt>> {
        if let Self::PurgeMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<PurgeMaterializedViewLogStmt>> {
        if let Self::PurgeMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<PurgeMaterializedViewLogStmt>> {
        if let Self::PurgeMaterializedViewLog(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RecommendIndexStmt>> for Stmt {
    fn get(&self) -> Option<&P<RecommendIndexStmt>> {
        if let Self::RecommendIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RecommendIndexStmt>> {
        if let Self::RecommendIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RecommendIndexStmt>> {
        if let Self::RecommendIndex(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RecoverTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<RecoverTableStmt>> {
        if let Self::RecoverTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RecoverTableStmt>> {
        if let Self::RecoverTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RecoverTableStmt>> {
        if let Self::RecoverTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RefreshMaterializedViewStmt>> for Stmt {
    fn get(&self) -> Option<&P<RefreshMaterializedViewStmt>> {
        if let Self::RefreshMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RefreshMaterializedViewStmt>> {
        if let Self::RefreshMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RefreshMaterializedViewStmt>> {
        if let Self::RefreshMaterializedView(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RefreshStatsStmt>> for Stmt {
    fn get(&self) -> Option<&P<RefreshStatsStmt>> {
        if let Self::RefreshStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RefreshStatsStmt>> {
        if let Self::RefreshStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RefreshStatsStmt>> {
        if let Self::RefreshStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ReleaseSavepointStmt>> for Stmt {
    fn get(&self) -> Option<&P<ReleaseSavepointStmt>> {
        if let Self::ReleaseSavepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ReleaseSavepointStmt>> {
        if let Self::ReleaseSavepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ReleaseSavepointStmt>> {
        if let Self::ReleaseSavepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RenameTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<RenameTableStmt>> {
        if let Self::RenameTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RenameTableStmt>> {
        if let Self::RenameTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RenameTableStmt>> {
        if let Self::RenameTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RenameUserStmt>> for Stmt {
    fn get(&self) -> Option<&P<RenameUserStmt>> {
        if let Self::RenameUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RenameUserStmt>> {
        if let Self::RenameUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RenameUserStmt>> {
        if let Self::RenameUser(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RepairAffinityTableGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<RepairAffinityTableGroupStmt>> {
        if let Self::RepairAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RepairAffinityTableGroupStmt>> {
        if let Self::RepairAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RepairAffinityTableGroupStmt>> {
        if let Self::RepairAffinityTableGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RepairTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<RepairTableStmt>> {
        if let Self::RepairTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RepairTableStmt>> {
        if let Self::RepairTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RepairTableStmt>> {
        if let Self::RepairTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RestartStmt>> for Stmt {
    fn get(&self) -> Option<&P<RestartStmt>> {
        if let Self::Restart(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RestartStmt>> {
        if let Self::Restart(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RestartStmt>> {
        if let Self::Restart(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RevokeRoleStmt>> for Stmt {
    fn get(&self) -> Option<&P<RevokeRoleStmt>> {
        if let Self::RevokeRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RevokeRoleStmt>> {
        if let Self::RevokeRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RevokeRoleStmt>> {
        if let Self::RevokeRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RevokeStmt>> for Stmt {
    fn get(&self) -> Option<&P<RevokeStmt>> {
        if let Self::Revoke(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RevokeStmt>> {
        if let Self::Revoke(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RevokeStmt>> {
        if let Self::Revoke(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<RollbackStmt>> for Stmt {
    fn get(&self) -> Option<&P<RollbackStmt>> {
        if let Self::Rollback(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<RollbackStmt>> {
        if let Self::Rollback(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<RollbackStmt>> {
        if let Self::Rollback(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SavepointStmt>> for Stmt {
    fn get(&self) -> Option<&P<SavepointStmt>> {
        if let Self::Savepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SavepointStmt>> {
        if let Self::Savepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SavepointStmt>> {
        if let Self::Savepoint(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SearchCaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<SearchCaseStmt>> {
        if let Self::SearchCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SearchCaseStmt>> {
        if let Self::SearchCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SearchCaseStmt>> {
        if let Self::SearchCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SearchWhenThenStmt>> for Stmt {
    fn get(&self) -> Option<&P<SearchWhenThenStmt>> {
        if let Self::SearchWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SearchWhenThenStmt>> {
        if let Self::SearchWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SearchWhenThenStmt>> {
        if let Self::SearchWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SelectStmt>> for Stmt {
    fn get(&self) -> Option<&P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SelectStmt>> {
        if let Self::Select(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetBindingStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetBindingStmt>> {
        if let Self::SetBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetBindingStmt>> {
        if let Self::SetBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetBindingStmt>> {
        if let Self::SetBinding(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetConfigStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetConfigStmt>> {
        if let Self::SetConfig(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetConfigStmt>> {
        if let Self::SetConfig(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetConfigStmt>> {
        if let Self::SetConfig(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetDefaultRoleStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetDefaultRoleStmt>> {
        if let Self::SetDefaultRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetDefaultRoleStmt>> {
        if let Self::SetDefaultRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetDefaultRoleStmt>> {
        if let Self::SetDefaultRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetOprStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetOprStmt>> {
        if let Self::SetOpr(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetPwdStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetPwdStmt>> {
        if let Self::SetPwd(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetPwdStmt>> {
        if let Self::SetPwd(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetPwdStmt>> {
        if let Self::SetPwd(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetResourceGroupStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetResourceGroupStmt>> {
        if let Self::SetResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetResourceGroupStmt>> {
        if let Self::SetResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetResourceGroupStmt>> {
        if let Self::SetResourceGroup(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetRoleStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetRoleStmt>> {
        if let Self::SetRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetRoleStmt>> {
        if let Self::SetRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetRoleStmt>> {
        if let Self::SetRole(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetSessionStatesStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetSessionStatesStmt>> {
        if let Self::SetSessionStates(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetSessionStatesStmt>> {
        if let Self::SetSessionStates(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetSessionStatesStmt>> {
        if let Self::SetSessionStates(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SetStmt>> for Stmt {
    fn get(&self) -> Option<&P<SetStmt>> {
        if let Self::Set(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SetStmt>> {
        if let Self::Set(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SetStmt>> {
        if let Self::Set(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ShowStmt>> for Stmt {
    fn get(&self) -> Option<&P<ShowStmt>> {
        if let Self::Show(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ShowStmt>> {
        if let Self::Show(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ShowStmt>> {
        if let Self::Show(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<ShutdownStmt>> for Stmt {
    fn get(&self) -> Option<&P<ShutdownStmt>> {
        if let Self::Shutdown(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<ShutdownStmt>> {
        if let Self::Shutdown(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<ShutdownStmt>> {
        if let Self::Shutdown(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SimpleCaseStmt>> for Stmt {
    fn get(&self) -> Option<&P<SimpleCaseStmt>> {
        if let Self::SimpleCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SimpleCaseStmt>> {
        if let Self::SimpleCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SimpleCaseStmt>> {
        if let Self::SimpleCase(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SimpleWhenThenStmt>> for Stmt {
    fn get(&self) -> Option<&P<SimpleWhenThenStmt>> {
        if let Self::SimpleWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SimpleWhenThenStmt>> {
        if let Self::SimpleWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SimpleWhenThenStmt>> {
        if let Self::SimpleWhenThen(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<SplitRegionStmt>> for Stmt {
    fn get(&self) -> Option<&P<SplitRegionStmt>> {
        if let Self::SplitRegion(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<SplitRegionStmt>> {
        if let Self::SplitRegion(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<SplitRegionStmt>> {
        if let Self::SplitRegion(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TraceStmt>> for Stmt {
    fn get(&self) -> Option<&P<TraceStmt>> {
        if let Self::Trace(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TraceStmt>> {
        if let Self::Trace(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TraceStmt>> {
        if let Self::Trace(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TrafficStmt>> for Stmt {
    fn get(&self) -> Option<&P<TrafficStmt>> {
        if let Self::Traffic(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TrafficStmt>> {
        if let Self::Traffic(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TrafficStmt>> {
        if let Self::Traffic(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<TruncateTableStmt>> for Stmt {
    fn get(&self) -> Option<&P<TruncateTableStmt>> {
        if let Self::TruncateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<TruncateTableStmt>> {
        if let Self::TruncateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<TruncateTableStmt>> {
        if let Self::TruncateTable(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<UnlockStatsStmt>> for Stmt {
    fn get(&self) -> Option<&P<UnlockStatsStmt>> {
        if let Self::UnlockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<UnlockStatsStmt>> {
        if let Self::UnlockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<UnlockStatsStmt>> {
        if let Self::UnlockStats(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<UnlockTablesStmt>> for Stmt {
    fn get(&self) -> Option<&P<UnlockTablesStmt>> {
        if let Self::UnlockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<UnlockTablesStmt>> {
        if let Self::UnlockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<UnlockTablesStmt>> {
        if let Self::UnlockTables(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<UpdateStmt>> for Stmt {
    fn get(&self) -> Option<&P<UpdateStmt>> {
        if let Self::Update(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<UpdateStmt>> {
        if let Self::Update(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<UpdateStmt>> {
        if let Self::Update(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Pick<P<UseStmt>> for Stmt {
    fn get(&self) -> Option<&P<UseStmt>> {
        if let Self::Use(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn get_mut(&mut self) -> Option<&mut P<UseStmt>> {
        if let Self::Use(x) = self {
            Some(x)
        } else {
            None
        }
    }
    fn into(self) -> Option<P<UseStmt>> {
        if let Self::Use(x) = self {
            Some(x)
        } else {
            None
        }
    }
}

impl Stmt {
    /// The node, when it is of type T.
    pub fn pick<T>(&self) -> Option<&T>
    where
        Self: Pick<T>,
    {
        self.get()
    }

    pub fn pick_mut<T>(&mut self) -> Option<&mut T>
    where
        Self: Pick<T>,
    {
        self.get_mut()
    }

    pub fn pick_into<T>(self) -> Option<T>
    where
        Self: Pick<T>,
    {
        Pick::into(self)
    }
}
