// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

#![allow(clippy::derive_partial_eq_without_eq, non_camel_case_types)]

use crate::*;

/// AddQueryWatchStmt is a statement to add a runaway watch item.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddQueryWatchStmt {
    pub query_watch_option_list: Vec<QueryWatchOption>,
    pub text: Text,
}

/// AdminStmt is the struct for Admin statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AdminStmt {
    pub tp: AdminStmtType,
    pub index: Str,
    pub tables: Vec<TableName>,
    pub job_ids: Vec<i64>,
    pub job_number: i64,
    pub handle_ranges: Vec<HandleRange>,
    pub show_slow: Option<P<ShowSlow>>,
    pub plugins: Vec<Str>,
    pub where_: Option<Expr>,
    pub statement_scope: StatementScope,
    pub limit_simple: LimitSimple,
    pub bdr_role: BDRRole,
    pub alter_job_options: Vec<AlterJobOption>,
    pub text: Text,
}

/// AggregateFuncExpr represents aggregate function expression.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AggregateFuncExpr {
    pub f: Str,
    pub args: Vec<Expr>,
    pub distinct: bool,
    pub order: Option<P<OrderByClause>>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// AlterDatabaseStmt is a statement to change the structure of a database.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterDatabaseStmt {
    pub name: CiStr,
    pub alter_default_database: bool,
    pub options: Vec<DatabaseOption>,
    pub text: Text,
}

/// AlterInstanceStmt modifies instance.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterInstanceStmt {
    pub reload_tls: bool,
    pub no_rollback_on_error: bool,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterJobOption {
    pub name: Str,
    pub value: Expr,
}

/// AlterMaterializedViewAction is one action in ALTER MATERIALIZED VIEW.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterMaterializedViewAction {
    pub tp: AlterMaterializedViewActionType,
    pub comment: Str,
    pub refresh: Option<P<MViewRefreshClause>>,
    pub attributes: Str,
}

/// AlterMaterializedViewLogAction is one action in ALTER MATERIALIZED VIEW LOG.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterMaterializedViewLogAction {
    pub tp: AlterMaterializedViewLogActionType,
    pub purge: Option<P<MLogPurgeClause>>,
    pub cols: Vec<CiStr>,
}

/// AlterMaterializedViewLogStmt is a statement to alter a materialized view log.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterMaterializedViewLogStmt {
    pub table: P<TableName>,
    pub actions: Vec<AlterMaterializedViewLogAction>,
    pub text: Text,
}

/// AlterMaterializedViewStmt is a statement to alter a materialized view.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterMaterializedViewStmt {
    pub view_name: P<TableName>,
    pub actions: Vec<AlterMaterializedViewAction>,
    pub text: Text,
}

/// AlterOrderItem represents an item in order by at alter table stmt.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterOrderItem {
    pub column: P<ColumnName>,
    pub desc: bool,
}

/// AlterPlacementPolicyStmt is a statement to alter placement policy option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterPlacementPolicyStmt {
    pub policy_name: CiStr,
    pub if_exists: bool,
    pub placement_options: Vec<PlacementOption>,
    pub text: Text,
}

/// AlterRangeStmt modifies range configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterRangeStmt {
    pub range_name: CiStr,
    pub placement_option: P<PlacementOption>,
    pub text: Text,
}

/// AlterResourceGroupStmt is a statement to alter placement policy option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterResourceGroupStmt {
    pub resource_group_name: CiStr,
    pub if_exists: bool,
    pub resource_group_option_list: Vec<ResourceGroupOption>,
    pub text: Text,
}

/// AlterSequenceStmt is a statement to alter sequence option.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterSequenceStmt {
    pub name: P<TableName>,
    pub if_exists: bool,
    pub seq_options: Vec<SequenceOption>,
    pub text: Text,
}

/// AlterTableSpec represents alter table specification.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterTableSpec {
    pub if_exists: bool,
    pub if_not_exists: bool,
    pub no_write_to_binlog: bool,
    pub on_all_partitions: bool,
    pub tp: AlterTableType,
    pub name: Str,
    pub index_name: CiStr,
    pub constraint: Option<P<Constraint>>,
    pub split_index: Option<P<SplitIndexOption>>,
    pub options: Vec<TableOption>,
    pub order_by_list: Vec<AlterOrderItem>,
    pub new_table: Option<P<TableName>>,
    pub new_columns: Vec<ColumnDef>,
    pub new_constraints: Vec<Constraint>,
    pub old_column_name: Option<P<ColumnName>>,
    pub new_column_name: Option<P<ColumnName>>,
    pub position: Option<P<ColumnPosition>>,
    pub lock_type: LockType,
    pub algorithm: AlgorithmType,
    pub comment: Str,
    pub from_key: CiStr,
    pub to_key: CiStr,
    pub partition: Option<P<PartitionOptions>>,
    pub partition_names: Vec<CiStr>,
    pub part_definitions: Vec<PartitionDefinition>,
    pub with_validation: bool,
    pub num: u64,
    pub visibility: IndexVisibility,
    pub ti_flash_replica: Option<P<TiFlashReplicaSpec>>,
    pub writeable: bool,
    pub statistics: Option<P<StatisticsSpec>>,
    pub masking_policy_name: CiStr,
    pub masking_policy_column: Option<P<ColumnName>>,
    pub masking_policy_expr: Option<Expr>,
    pub masking_policy_restrict_ops: MaskingPolicyRestrictOps,
    pub masking_policy_state: MaskingPolicyState,
    pub attributes_spec: Option<P<AttributesSpec>>,
    pub stats_options_spec: Option<P<StatsOptionsSpec>>,
    pub affinity_policy: Str,
    /// The statement was read with NO_BACKSLASH_ESCAPES.
    pub no_backslash_escapes: bool,
}

/// AlterTableStmt is a statement to change the structure of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct AlterTableStmt {
    pub table: P<TableName>,
    pub specs: Vec<AlterTableSpec>,
    pub text: Text,
}

/// AlterUserStmt modifies user account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlterUserStmt {
    pub if_exists: bool,
    pub current_auth: Option<P<AuthOption>>,
    pub current_dual_password_option: DualPasswordOptionType,
    pub specs: Vec<UserSpec>,
    pub auth_token_or_tls_options: Vec<AuthTokenOrTLSOption>,
    pub resource_options: Vec<ResourceOption>,
    pub password_or_lock_options: Vec<PasswordOrLockOption>,
    pub comment_or_attribute_option: Option<P<CommentOrAttributeOption>>,
    pub resource_group_name_option: Option<P<ResourceGroupNameOption>>,
    pub text: Text,
}

/// AnalyzeOpt stores the analyze option type and value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnalyzeOpt {
    pub type_: AnalyzeOptionType,
    pub value: Option<ValueExpr>,
}

/// AnalyzeTableStmt is used to create table statistics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnalyzeTableStmt {
    pub table_names: Vec<TableName>,
    pub partition_names: Vec<CiStr>,
    pub index_names: Vec<CiStr>,
    pub analyze_opts: Vec<AnalyzeOpt>,
    pub index_flag: bool,
    pub incremental: bool,
    pub no_write_to_bin_log: bool,
    pub histogram_operation: HistogramOperationType,
    pub column_names: Vec<CiStr>,
    pub column_choice: ColumnChoice,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsOfClause {
    pub ts_expr: Expr,
}

/// Assignment is the expression for assignment, like a = 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    pub column: P<ColumnName>,
    pub expr: Expr,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttributesSpec {
    pub attributes: Str,
    pub default: bool,
}

/// AuthOption is used for parsing create use statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuthOption {
    pub by_auth_string: bool,
    pub auth_string: Str,
    pub by_hash_string: bool,
    pub hash_string: Str,
    pub auth_plugin: Str,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuthTokenOrTLSOption {
    pub type_: AuthTokenOrTLSOptionType,
    pub value: Str,
}

/// AutoRandomOption contains the length of shard bits and range bits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AutoRandomOption {
    pub shard_bits: i64,
    pub range_bits: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BRIEOption {
    pub tp: BRIEOptionType,
    pub str_value: Str,
    pub uint_value: u64,
}

/// BRIEStmt is a statement for backup, restore, import and export.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BRIEStmt {
    pub kind: BRIEKind,
    pub schemas: Vec<Str>,
    pub tables: Vec<TableName>,
    pub storage: Str,
    pub job_id: i64,
    pub options: Vec<BRIEOption>,
    pub text: Text,
}

/// BeginStmt is a statement to start a new transaction.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BeginStmt {
    pub mode: Str,
    pub causal_consistency_only: bool,
    pub read_only: bool,
    pub as_of: Option<P<AsOfClause>>,
    pub text: Text,
}

/// BetweenExpr is for "between and" or "not between and" expression.
#[derive(Debug, Clone, PartialEq)]
pub struct BetweenExpr {
    pub expr: Expr,
    pub left: Expr,
    pub right: Expr,
    pub not: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// BinaryOperationExpr is for binary operation like `1 + 1`, `1 - 1`, etc.
#[derive(Debug, Clone, PartialEq)]
pub struct BinaryOperationExpr {
    pub op: Op,
    pub l: Expr,
    pub r: Expr,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// BinlogStmt is an internal-use statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BinlogStmt {
    pub str: Str,
    pub text: Text,
}

/// ByItem represents an item in order by or group by.
#[derive(Debug, Clone, PartialEq)]
pub struct ByItem {
    pub expr: Expr,
    pub desc: bool,
    pub null_order: bool,
}

/// CalibrateResourceStmt is a statement to fetch the cluster RU capacity
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CalibrateResourceStmt {
    pub dynamic_calibrate_resource_option_list: Vec<DynamicCalibrateResourceOption>,
    pub tp: CalibrateResourceType,
    pub text: Text,
}

/// CallStmt represents a call procedure query node.
#[derive(Debug, Clone, PartialEq)]
pub struct CallStmt {
    pub procedure: P<FuncCallExpr>,
    pub text: Text,
}

/// CancelDistributionJobStmt represent CANCEL DISTRIBUTION JOB statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CancelDistributionJobStmt {
    pub job_id: i64,
    pub text: Text,
}

/// CancelMaterializedViewJobStmt represents CANCEL MATERIALIZED VIEW JOB, include materialized view log purge and materialized view refresh jobs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CancelMaterializedViewJobStmt {
    pub tp: CancelMaterializedViewJobType,
    pub job_id: i64,
    pub text: Text,
}

/// CaseExpr is the case expression.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CaseExpr {
    pub value: Option<Expr>,
    pub when_clauses: Vec<WhenClause>,
    pub else_clause: Option<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// CleanupTableLockStmt is a statement to cleanup table lock.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CleanupTableLockStmt {
    pub tables: Vec<TableName>,
    pub text: Text,
}

/// ColumnDef is used for parsing column definition from SQL.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    pub name: P<ColumnName>,
    pub tp: Option<P<FieldType>>,
    pub options: Vec<ColumnOption>,
}

/// ColumnName represents column name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnName {
    pub schema: CiStr,
    pub table: CiStr,
    pub name: CiStr,
}

/// ColumnNameExpr represents a column name expression.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnNameExpr {
    pub name: P<ColumnName>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnNameOrUserVar {
    pub column_name: Option<P<ColumnName>>,
    pub user_var: Option<P<VariableExpr>>,
}

/// ColumnOption is used for parsing column constraint info from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnOption {
    pub tp: ColumnOptionType,
    pub expr: Option<Expr>,
    pub stored: bool,
    pub refer: Option<P<ReferenceDef>>,
    pub str_value: Str,
    pub auto_rand_opt: AutoRandomOption,
    pub enforced: bool,
    pub constraint_name: Str,
    pub primary_key_tp: PrimaryKeyType,
    pub secondary_engine_attr: Str,
    pub srid: u32,
}

/// ColumnOptionList stores column options.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnOptionList {
    pub has_collate_option: bool,
    pub options: Vec<ColumnOption>,
}

/// ColumnPosition represent the position of the newly added column
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnPosition {
    pub tp: ColumnPositionType,
    pub relative_column: Option<P<ColumnName>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommentOrAttributeOption {
    pub type_: i64,
    pub value: Str,
}

/// CommitStmt is a statement to commit the current transaction.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommitStmt {
    pub completion_type: CompletionType,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommonTableExpression {
    pub name: CiStr,
    pub query: Option<P<SubqueryExpr>>,
    pub col_name_list: Vec<CiStr>,
    pub is_recursive: bool,
    pub consumer_count: i64,
}

/// CompactTableStmt is a statement to manually compact a table.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactTableStmt {
    pub table: P<TableName>,
    pub partition_names: Vec<CiStr>,
    pub replica_kind: CompactReplicaKind,
    pub text: Text,
}

/// CompareMaterializedViewStmt is a statement to compare a materialized view with its source query snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct CompareMaterializedViewStmt {
    pub view_name: P<TableName>,
    pub as_of: P<AsOfClause>,
    pub output_table: Option<P<TableName>>,
    pub text: Text,
}

/// CompareSubqueryExpr is the expression for "expr cmp (select ...)".
#[derive(Debug, Clone, PartialEq)]
pub struct CompareSubqueryExpr {
    pub l: Expr,
    pub op: Op,
    pub r: Expr,
    pub all: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// Constraint is constraint for table definition.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Constraint {
    pub if_not_exists: bool,
    pub tp: ConstraintType,
    pub name: Str,
    pub keys: Vec<IndexPartSpecification>,
    pub full_text_index_part_specifications: Vec<FullTextIndexPartSpecification>,
    pub refer: Option<P<ReferenceDef>>,
    pub option: Option<P<IndexOption>>,
    pub expr: Option<Expr>,
    pub enforced: bool,
    pub in_column: bool,
    pub in_column_name: Str,
    pub is_empty_index: bool,
}

/// CreateAffinityTableGroupStmt is a statement to create an affinity table group.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateAffinityTableGroupStmt {
    pub if_not_exists: bool,
    pub group_name: CiStr,
    pub partitions: u64,
    pub member_slots: Option<u64>,
    pub text: Text,
}

/// CreateBindingStmt creates sql binding hint.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateBindingStmt {
    pub global_scope: bool,
    pub origin_node: Option<Stmt>,
    pub hinted_node: Option<Stmt>,
    pub plan_digests: Vec<StringOrUserVar>,
    pub text: Text,
}

/// CreateDatabaseStmt is a statement to create a database.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateDatabaseStmt {
    pub if_not_exists: bool,
    pub name: CiStr,
    pub options: Vec<DatabaseOption>,
    pub text: Text,
}

/// CreateIndexStmt is a statement to create an index.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndexStmt {
    pub if_not_exists: bool,
    pub index_name: Str,
    pub table: P<TableName>,
    pub index_part_specifications: Vec<IndexPartSpecification>,
    pub full_text_index_part_specifications: Vec<FullTextIndexPartSpecification>,
    pub index_option: Option<P<IndexOption>>,
    pub key_type: IndexKeyType,
    pub lock_alg: Option<P<IndexLockAndAlgorithm>>,
    pub text: Text,
}

/// CreateMaskingPolicyStmt is a statement to create a masking policy.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateMaskingPolicyStmt {
    pub or_replace: bool,
    pub if_not_exists: bool,
    pub policy_name: CiStr,
    pub table: P<TableName>,
    pub column: P<ColumnName>,
    pub expr: Expr,
    pub restrict_ops: MaskingPolicyRestrictOps,
    pub masking_policy_state: MaskingPolicyState,
    pub text: Text,
}

/// CreateMaterializedViewLogStmt is a statement to create a materialized view log on a base table.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateMaterializedViewLogStmt {
    pub if_not_exists: bool,
    pub table: P<TableName>,
    pub cols: Vec<CiStr>,
    pub options: Vec<TableOption>,
    pub purge: Option<P<MLogPurgeClause>>,
    pub accumulation_alert: Option<P<MLogAccumulationAlertClause>>,
    pub text: Text,
}

/// CreateMaterializedViewStmt is a statement to create a materialized view.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateMaterializedViewStmt {
    pub if_not_exists: bool,
    pub view_name: P<TableName>,
    pub cols: Vec<CiStr>,
    pub comment: Str,
    pub refresh: Option<P<MViewRefreshClause>>,
    pub attributes: Str,
    pub options: Vec<TableOption>,
    pub select: ResultSet,
    pub text: Text,
}

/// CreatePlacementPolicyStmt is a statement to create a policy.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreatePlacementPolicyStmt {
    pub or_replace: bool,
    pub if_not_exists: bool,
    pub policy_name: CiStr,
    pub placement_options: Vec<PlacementOption>,
    pub text: Text,
}

/// CreateResourceGroupStmt is a statement to create a policy.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateResourceGroupStmt {
    pub if_not_exists: bool,
    pub resource_group_name: CiStr,
    pub resource_group_option_list: Vec<ResourceGroupOption>,
    pub text: Text,
}

/// CreateSequenceStmt is a statement to create a Sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateSequenceStmt {
    pub if_not_exists: bool,
    pub name: P<TableName>,
    pub seq_options: Vec<SequenceOption>,
    pub tbl_options: Vec<TableOption>,
    pub text: Text,
}

/// CreateStatisticsStmt is a statement to create extended statistics.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateStatisticsStmt {
    pub if_not_exists: bool,
    pub stats_name: Str,
    pub stats_type: u8,
    pub table: P<TableName>,
    pub columns: Vec<ColumnName>,
    pub text: Text,
}

/// CreateTableStmt is a statement to create a table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateTableStmt {
    pub if_not_exists: bool,
    pub temporary_keyword: TemporaryKeyword,
    pub on_commit_delete: bool,
    pub table: Option<P<TableName>>,
    pub refer_table: Option<P<TableName>>,
    pub cols: Vec<ColumnDef>,
    pub constraints: Vec<Constraint>,
    pub split_index: Vec<SplitIndexOption>,
    pub options: Vec<TableOption>,
    pub partition: Option<P<PartitionOptions>>,
    pub on_duplicate: OnDuplicateKeyHandlingType,
    pub select: Option<ResultSet>,
    pub text: Text,
}

/// CreateUserStmt creates user account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CreateUserStmt {
    pub is_create_role: bool,
    pub if_not_exists: bool,
    pub specs: Vec<UserSpec>,
    pub auth_token_or_tls_options: Vec<AuthTokenOrTLSOption>,
    pub resource_options: Vec<ResourceOption>,
    pub password_or_lock_options: Vec<PasswordOrLockOption>,
    pub comment_or_attribute_option: Option<P<CommentOrAttributeOption>>,
    pub resource_group_name_option: Option<P<ResourceGroupNameOption>>,
    pub text: Text,
}

/// CreateViewStmt is a statement to create a View.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateViewStmt {
    pub or_replace: bool,
    pub view_name: P<TableName>,
    pub cols: Vec<CiStr>,
    pub select: Stmt,
    pub schema_cols: Vec<CiStr>,
    pub algorithm: ViewAlgorithm,
    pub definer: P<UserIdentity>,
    pub security: ViewSecurity,
    pub check_option: ViewCheckOption,
    pub text: Text,
}

/// DatabaseOption represents database option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DatabaseOption {
    pub tp: DatabaseOptionType,
    pub value: Str,
    pub uint_value: u64,
    pub ti_flash_replica: Option<P<TiFlashReplicaSpec>>,
}

/// DeallocateStmt is a statement to release PreparedStmt.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeallocateStmt {
    pub name: Str,
    pub text: Text,
}

/// DefaultExpr is the default expression using default value for a column.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DefaultExpr {
    pub name: Option<P<ColumnName>>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// DeleteStmt is a statement to delete rows from table.
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteStmt {
    pub table_refs: P<TableRefsClause>,
    pub tables: Option<P<DeleteTableList>>,
    pub where_: Option<Expr>,
    pub order: Option<P<OrderByClause>>,
    pub limit: Option<P<Limit>>,
    pub priority: PriorityEnum,
    pub ignore_err: bool,
    pub quick: bool,
    pub is_multi_table: bool,
    pub before_from: bool,
    pub table_hints: Vec<TableOptimizerHint>,
    pub with: Option<P<WithClause>>,
    pub returning: Vec<SelectField>,
    pub text: Text,
}

/// DeleteTableList is the tablelist used in delete statement multi-table mode.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeleteTableList {
    pub tables: Vec<TableName>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DistributeTableStmt {
    pub table: P<TableName>,
    pub partition_names: Vec<CiStr>,
    pub rule: Str,
    pub engine: Str,
    pub timeout: Str,
    pub text: Text,
}

/// DoStmt is the struct for DO statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DoStmt {
    pub exprs: Vec<Expr>,
    pub text: Text,
}

/// DropAffinityTableGroupStmt is a statement to drop an affinity table group.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropAffinityTableGroupStmt {
    pub if_exists: bool,
    pub group_name: CiStr,
    pub text: Text,
}

/// DropBindingStmt deletes sql binding hint.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropBindingStmt {
    pub global_scope: bool,
    pub origin_node: Option<Stmt>,
    pub hinted_node: Option<Stmt>,
    pub sql_digests: Vec<StringOrUserVar>,
    pub text: Text,
}

/// DropDatabaseStmt is a statement to drop a database and all tables in the database.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropDatabaseStmt {
    pub if_exists: bool,
    pub name: CiStr,
    pub text: Text,
}

/// DropIndexStmt is a statement to drop the index.
#[derive(Debug, Clone, PartialEq)]
pub struct DropIndexStmt {
    pub if_exists: bool,
    pub index_name: Str,
    pub table: P<TableName>,
    pub lock_alg: Option<P<IndexLockAndAlgorithm>>,
    pub is_hypo: bool,
    pub text: Text,
}

/// DropMaterializedViewLogStmt is a statement to drop a materialized view log.
#[derive(Debug, Clone, PartialEq)]
pub struct DropMaterializedViewLogStmt {
    pub if_exists: bool,
    pub table: P<TableName>,
    pub text: Text,
}

/// DropMaterializedViewStmt is a statement to drop a materialized view.
#[derive(Debug, Clone, PartialEq)]
pub struct DropMaterializedViewStmt {
    pub if_exists: bool,
    pub view_name: P<TableName>,
    pub text: Text,
}

/// DropPlacementPolicyStmt is a statement to drop a Policy.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropPlacementPolicyStmt {
    pub if_exists: bool,
    pub policy_name: CiStr,
    pub text: Text,
}

/// DropProcedureStmt represents the ast of `drop procedure`
#[derive(Debug, Clone, PartialEq)]
pub struct DropProcedureStmt {
    pub if_exists: bool,
    pub procedure_name: P<TableName>,
    pub text: Text,
}

/// DropQueryWatchStmt is a statement to drop a runaway watch item.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropQueryWatchStmt {
    pub int_value: i64,
    pub group_name_str: CiStr,
    pub group_name_expr: Option<Expr>,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropResourceGroupStmt {
    pub if_exists: bool,
    pub resource_group_name: CiStr,
    pub text: Text,
}

/// DropSequenceStmt is a statement to drop a Sequence.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropSequenceStmt {
    pub if_exists: bool,
    pub sequences: Vec<TableName>,
    pub text: Text,
}

/// DropStatisticsStmt is a statement to drop extended statistics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropStatisticsStmt {
    pub stats_name: Str,
    pub text: Text,
}

/// DropStatsStmt is used to drop table statistics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropStatsStmt {
    pub tables: Vec<TableName>,
    pub partition_names: Vec<CiStr>,
    pub is_global_stats: bool,
    pub text: Text,
}

/// DropTableStmt is a statement to drop one or more tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropTableStmt {
    pub if_exists: bool,
    pub tables: Vec<TableName>,
    pub is_view: bool,
    pub temporary_keyword: TemporaryKeyword,
    pub text: Text,
}

/// DropUserStmt creates user account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DropUserStmt {
    pub if_exists: bool,
    pub is_drop_role: bool,
    pub user_list: Vec<UserIdentity>,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DynamicCalibrateResourceOption {
    pub tp: DynamicCalibrateType,
    pub str_value: Str,
    pub ts: Option<Expr>,
    pub unit: TimeUnitType,
}

/// ExecuteStmt is a statement to execute PreparedStmt.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExecuteStmt {
    pub name: Str,
    pub using_vars: Vec<Expr>,
    pub prep_stmt_id: u32,
    pub idx_in_multi: i64,
    pub from_general_stmt: bool,
    pub text: Text,
}

/// ExistsSubqueryExpr is the expression for "exists (select ...)".
#[derive(Debug, Clone, PartialEq)]
pub struct ExistsSubqueryExpr {
    pub sel: Expr,
    pub not: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// ExplainForStmt is a statement to provite information about how is SQL statement executeing
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExplainForStmt {
    pub format: Str,
    pub into: Str,
    pub analyze: bool,
    pub connection_id: u64,
    pub text: Text,
}

/// ExplainStmt is a statement to provide information about how is SQL statement executed
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExplainStmt {
    pub stmt: Option<Stmt>,
    pub format: Str,
    pub analyze: bool,
    pub into: Str,
    pub schema: Str,
    pub column: Str,
    pub text: Text,
}

/// FTSQueryFieldExpr is a column reference with an optional full-text analyzer
#[derive(Debug, Clone, PartialEq)]
pub struct FTSQueryFieldExpr {
    pub expr: Expr,
    pub parser_name: Str,
    /// Where the expression begins in the text.
    pub pos: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FieldItem {
    pub type_: i64,
    pub value: Str,
    pub opt_enclosed: bool,
}

/// FieldList represents field list in select statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FieldList {
    pub fields: Vec<SelectField>,
}

/// FieldsClause represents fields references clause in load data statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FieldsClause {
    pub terminated: Option<Str>,
    pub enclosed: Option<Str>,
    pub escaped: Option<Str>,
    pub opt_enclosed: bool,
    pub defined_null_by: Option<Str>,
    pub null_value_opt_enclosed: bool,
}

/// FlashBackDatabaseStmt is a statement to restore a database and all tables in the database.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlashBackDatabaseStmt {
    pub db_name: CiStr,
    pub new_name: Str,
    pub text: Text,
}

/// FlashBackTableStmt is a statement to restore a dropped/truncate table.
#[derive(Debug, Clone, PartialEq)]
pub struct FlashBackTableStmt {
    pub table: P<TableName>,
    pub new_name: Str,
    pub text: Text,
}

/// FlashBackToTimestampStmt is a statement to restore the cluster to the specified timestamp
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlashBackToTimestampStmt {
    pub flashback_ts: Option<Expr>,
    pub flashback_tso: u64,
    pub tables: Vec<TableName>,
    pub db_name: CiStr,
    pub text: Text,
}

/// FloatOpt is used for parsing floating-point type option from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FloatOpt {
    pub flen: i64,
    pub decimal: i64,
}

/// FlushStmt is a statement to flush tables/privileges/optimizer costs and so on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlushStmt {
    pub tp: FlushStmtType,
    pub no_write_to_bin_log: bool,
    pub log_type: LogType,
    pub tables: Vec<TableName>,
    pub read_lock: bool,
    pub plugins: Vec<Str>,
    pub is_cluster: bool,
    pub flush_objects: Vec<StatsObject>,
    pub text: Text,
}

/// FrameBound represents frame bound.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameBound {
    pub type_: BoundType,
    pub un_bounded: bool,
    pub expr: Option<Expr>,
    pub unit: TimeUnitType,
}

/// FrameClause represents frame clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameClause {
    pub type_: FrameType,
    pub extent: FrameExtent,
}

/// FrameExtent represents frame extent.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameExtent {
    pub start: FrameBound,
    pub end: FrameBound,
}

/// FullTextIndexPartSpecification is one column and its parsers in a FULLTEXT index.
#[derive(Debug, Clone, PartialEq)]
pub struct FullTextIndexPartSpecification {
    pub column: P<ColumnName>,
    pub parser_specs: Vec<FullTextParserSpec>,
}

/// FullTextNgramParserParams contains only parameters accepted by NGRAM.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FullTextNgramParserParams {
    pub min_gram: Option<u64>,
    pub max_gram: Option<u64>,
    pub granularity: Option<Str>,
    pub lower_case: Option<bool>,
}

/// FullTextParserSpec is a typed FULLTEXT parser and its parser-specific options.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FullTextParserSpec {
    pub parser_name: CiStr,
    pub parser_type: FullTextParserType,
    pub ngram: Option<P<FullTextNgramParserParams>>,
    pub path_hierarchy: Option<P<FullTextPathHierarchyParserParams>>,
    pub no_backslash_escapes: bool,
}

/// FullTextPathHierarchyParserParams contains only parameters accepted by PATH_HIERARCHY.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FullTextPathHierarchyParserParams {
    pub delimiter: Option<Str>,
}

/// FuncCallExpr is for function expression.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FuncCallExpr {
    pub tp: FuncCallExprType,
    pub schema: CiStr,
    pub fn_name: CiStr,
    pub args: Vec<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// FuncCastExpr is the cast function converting value to another type, e.g, cast(expr AS signed).
#[derive(Debug, Clone, PartialEq)]
pub struct FuncCastExpr {
    pub expr: Expr,
    pub tp: Option<P<FieldType>>,
    pub function_type: CastFunctionType,
    pub explicit_char_set: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// GetFormatSelectorExpr is an expression used as the first argument of GET_FORMAT() function.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GetFormatSelectorExpr {
    pub selector: GetFormatSelectorType,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// GrantLevel is used for store the privilege scope.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GrantLevel {
    pub level: GrantLevelType,
    pub db_name: Str,
    pub table_name: Str,
}

/// GrantProxyStmt is the struct for GRANT PROXY statement.
#[derive(Debug, Clone, PartialEq)]
pub struct GrantProxyStmt {
    pub local_user: P<UserIdentity>,
    pub external_users: Vec<UserIdentity>,
    pub with_grant: bool,
    pub text: Text,
}

/// GrantRoleStmt is the struct for GRANT TO statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GrantRoleStmt {
    pub roles: Vec<RoleIdentity>,
    pub users: Vec<UserIdentity>,
    pub text: Text,
}

/// GrantStmt is the struct for GRANT statement.
#[derive(Debug, Clone, PartialEq)]
pub struct GrantStmt {
    pub privs: Vec<PrivElem>,
    pub object_type: ObjectTypeType,
    pub level: P<GrantLevel>,
    pub users: Vec<UserSpec>,
    pub auth_token_or_tls_options: Vec<AuthTokenOrTLSOption>,
    pub with_grant: bool,
    pub text: Text,
}

/// GroupByClause represents group by clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GroupByClause {
    pub items: Vec<ByItem>,
    pub rollup: bool,
}

/// HandleRange represents a range where handle value >= Begin and \< End.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HandleRange {
    pub begin: i64,
    pub end: i64,
}

/// HavingClause represents having clause.
#[derive(Debug, Clone, PartialEq)]
pub struct HavingClause {
    pub expr: Expr,
}

/// HelpStmt is a statement for server side help
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HelpStmt {
    pub topic: Str,
    pub text: Text,
}

/// HintSetVar is the payload of `SET_VAR` hint
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HintSetVar {
    pub var_name: Str,
    pub value: Str,
}

/// HintTable is table in the hint. It may have query block info.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HintTable {
    pub db_name: CiStr,
    pub table_name: CiStr,
    pub qb_name: CiStr,
    pub partition_list: Vec<CiStr>,
}

/// HintTimeRange is the payload of `TIME_RANGE` hint
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HintTimeRange {
    pub from: Str,
    pub to: Str,
}

/// ImportIntoActionStmt represent CANCEL IMPORT INTO JOB statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportIntoActionStmt {
    pub tp: ImportIntoActionTp,
    pub job_id: i64,
    pub text: Text,
}

/// ImportIntoStmt represents a IMPORT INTO statement node.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportIntoStmt {
    pub table: P<TableName>,
    pub columns_and_user_vars: Vec<ColumnNameOrUserVar>,
    pub column_assignments: Vec<Assignment>,
    pub path: Str,
    pub format: Option<Str>,
    pub options: Vec<LoadDataOpt>,
    pub select: Option<ResultSet>,
    pub text: Text,
}

/// IndexHint represents a hint for optimizer to use/ignore/force for join/order by/group by.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexHint {
    pub index_names: Vec<CiStr>,
    pub hint_type: IndexHintType,
    pub hint_scope: IndexHintScope,
}

/// IndexLockAndAlgorithm stores the algorithm option and the lock option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexLockAndAlgorithm {
    pub lock_tp: LockType,
    pub algorithm_tp: AlgorithmType,
}

/// IndexOption is the index options.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexOption {
    pub key_block_size: u64,
    pub tp: IndexType,
    pub comment: Str,
    pub full_text_parser: Option<P<FullTextParserSpec>>,
    pub parser_name: CiStr,
    pub visibility: IndexVisibility,
    pub primary_key_tp: PrimaryKeyType,
    pub global: bool,
    pub split_opt: Option<P<SplitOption>>,
    pub auto_pre_split: bool,
    pub secondary_engine_attr: Str,
    pub add_columnar_replica_on_demand: i64,
    pub condition: Option<Expr>,
}

/// IndexPartSpecifications is used for parsing index column name or index expression from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexPartSpecification {
    pub column: Option<P<ColumnName>>,
    pub length: i64,
    pub desc: bool,
    pub expr: Option<Expr>,
}

/// InsertStmt is a statement to insert new rows into an existing table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InsertStmt {
    pub is_replace: bool,
    pub ignore_err: bool,
    pub table: Option<P<TableRefsClause>>,
    pub columns: Vec<ColumnName>,
    pub lists: Vec<Vec<Expr>>,
    pub setlist: bool,
    pub priority: PriorityEnum,
    pub on_duplicate: Vec<Assignment>,
    pub select: Option<ResultSet>,
    pub table_hints: Vec<TableOptimizerHint>,
    pub partition_names: Vec<CiStr>,
    pub returning: Vec<SelectField>,
    pub row_alias: CiStr,
    pub column_aliases: Vec<CiStr>,
    /// There are parentheses for columns, without columns in them.
    pub no_columns: bool,
    pub text: Text,
}

/// IsNullExpr is the expression for null check.
#[derive(Debug, Clone, PartialEq)]
pub struct IsNullExpr {
    pub expr: Expr,
    pub not: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// IsTruthExpr is the expression for true/false check.
#[derive(Debug, Clone, PartialEq)]
pub struct IsTruthExpr {
    pub expr: Expr,
    pub not: bool,
    pub true_: i64,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// JSONSumCrc32Expr is the function to calculate sum of crc32 values for array in json
#[derive(Debug, Clone, PartialEq)]
pub struct JSONSumCrc32Expr {
    pub expr: Expr,
    pub tp: Option<P<FieldType>>,
    pub explicit_char_set: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// Join represents table join.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Join {
    pub left: Option<ResultSet>,
    pub right: Option<ResultSet>,
    pub tp: JoinType,
    pub on: Option<P<OnCondition>>,
    pub using: Vec<ColumnName>,
    pub natural_join: bool,
    pub straight_join: bool,
    pub explicit_parens: bool,
}

/// KillStmt is a statement to kill a query or connection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KillStmt {
    pub query: bool,
    pub connection_id: u64,
    pub tidb_extension: bool,
    pub expr: Option<Expr>,
    pub text: Text,
}

/// Limit is the limit clause.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    pub count: Expr,
    pub offset: Option<Expr>,
}

/// LimitSimple is the struct for Admin statement limit option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LimitSimple {
    pub count: u64,
    pub offset: u64,
}

/// LinesClause represents lines references clause in load data statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LinesClause {
    pub starting: Option<Str>,
    pub terminated: Option<Str>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadDataOpt {
    pub name: Str,
    pub value: Option<Expr>,
}

/// LoadDataStmt is a statement to load data from a specified file, then insert this rows into an existing table.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadDataStmt {
    pub low_priority: bool,
    pub file_loc_ref: FileLocRefTp,
    pub path: Str,
    pub format: Option<Str>,
    pub on_duplicate: OnDuplicateKeyHandlingType,
    pub table: P<TableName>,
    pub charset: Option<Str>,
    pub columns: Vec<ColumnName>,
    pub fields_info: Option<P<FieldsClause>>,
    pub lines_info: Option<P<LinesClause>>,
    pub ignore_lines: Option<u64>,
    pub column_assignments: Vec<Assignment>,
    pub options: Vec<LoadDataOpt>,
    pub columns_and_user_vars: Vec<ColumnNameOrUserVar>,
    pub text: Text,
}

/// LoadStatsStmt is the statement node for loading statistic.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadStatsStmt {
    pub path: Str,
    pub text: Text,
}

/// LockStatsStmt is the statement node for lock table statistic
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockStatsStmt {
    pub tables: Vec<TableName>,
    pub text: Text,
}

/// LockTablesStmt is a statement to lock tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockTablesStmt {
    pub table_locks: Vec<TableLock>,
    pub text: Text,
}

/// MLogAccumulationAlertClause is the accumulation alert clause in CREATE MATERIALIZED VIEW LOG.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MLogAccumulationAlertClause {
    pub rows: i64,
}

/// MLogPurgeClause is the purge clause in CREATE/ALTER MATERIALIZED VIEW LOG.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MLogPurgeClause {
    pub immediate: bool,
    pub start_with: Option<Expr>,
    pub next: Option<Expr>,
}

/// MViewRefreshClause is the refresh clause in CREATE/ALTER MATERIALIZED VIEW.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MViewRefreshClause {
    pub method: MViewRefreshMethod,
    pub start_with: Option<Expr>,
    pub next: Option<Expr>,
}

/// MaskingPolicyState represents the optional ENABLE/DISABLE state of a masking policy.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaskingPolicyState {
    pub enabled: bool,
    pub explicit: bool,
}

/// MatchAgainst is the expression for matching against fulltext index.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchAgainst {
    pub column_names: Vec<ColumnName>,
    pub against: Expr,
    pub modifier: FulltextSearchModifier,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// MaxValueExpr is the expression for "maxvalue" used in partition.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaxValueExpr {
    /// Where the expression begins in the text.
    pub pos: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NonTransactionalDMLStmt {
    pub dry_run: i64,
    pub shard_column: Option<P<ColumnName>>,
    pub limit: u64,
    pub dml_stmt: Stmt,
    pub text: Text,
}

/// NullString represents a string that may be nil.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NullString {
    pub string: Str,
    pub empty: bool,
}

/// OnCondition represents JOIN on condition.
#[derive(Debug, Clone, PartialEq)]
pub struct OnCondition {
    pub expr: Expr,
}

/// OnDeleteOpt is used for optional on delete clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnDeleteOpt {
    pub refer_opt: ReferOptionType,
}

/// OnUpdateOpt is used for optional on update clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnUpdateOpt {
    pub refer_opt: ReferOptionType,
}

/// OptBinary is used for parser.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptBinary {
    pub is_binary: bool,
    pub charset: Str,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptimizeTableStmt {
    pub no_write_to_bin_log: bool,
    pub tables: Vec<TableName>,
    pub text: Text,
}

/// OrderByClause represents order by clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OrderByClause {
    pub items: Vec<ByItem>,
    pub for_union: bool,
}

/// ParenthesesExpr is the parentheses' expression.
#[derive(Debug, Clone, PartialEq)]
pub struct ParenthesesExpr {
    pub expr: Expr,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// PartitionByClause represents partition by clause.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionByClause {
    pub items: Vec<ByItem>,
}

/// PartitionDefinition defines a single partition.
#[derive(Debug, Clone, PartialEq)]
pub struct PartitionDefinition {
    pub name: CiStr,
    pub clause: PartitionDefinitionClause,
    pub options: Vec<TableOption>,
    pub sub: Vec<SubPartitionDefinition>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionDefinitionClauseHistory {
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionDefinitionClauseIn {
    pub values: Vec<Vec<Expr>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionDefinitionClauseLessThan {
    pub exprs: Vec<Expr>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionDefinitionClauseNone {}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionInterval {
    pub interval_expr: PartitionIntervalExpr,
    pub first_range_end: Option<Expr>,
    pub last_range_end: Option<Expr>,
    pub max_val_part: bool,
    pub null_part: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionIntervalExpr {
    pub expr: Option<Expr>,
    pub time_unit: TimeUnitType,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionKeyAlgorithm {
    pub type_: u64,
}

/// PartitionMethod describes how partitions or subpartitions are constructed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionMethod {
    pub tp: PartitionType,
    pub linear: bool,
    pub expr: Option<Expr>,
    pub column_names: Vec<ColumnName>,
    pub unit: TimeUnitType,
    pub limit: u64,
    pub num: u64,
    pub key_algorithm: Option<P<PartitionKeyAlgorithm>>,
    pub interval: Option<P<PartitionInterval>>,
}

/// PartitionOptions specifies the partition options.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PartitionOptions {
    pub partition_method: PartitionMethod,
    pub sub: Option<P<PartitionMethod>>,
    pub definitions: Vec<PartitionDefinition>,
    pub update_indexes: Vec<Constraint>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PasswordOrLockOption {
    pub type_: i64,
    pub count: i64,
}

/// PatternInExpr is the expression for in operator, like "expr in (1, 2, 3)" or "expr in (select c from t)".
#[derive(Debug, Clone, PartialEq)]
pub struct PatternInExpr {
    pub expr: Expr,
    pub list: Vec<Expr>,
    pub not: bool,
    pub sel: Option<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// PatternLikeOrIlikeExpr is the expression for like operator, e.g, expr like "%123%"
#[derive(Debug, Clone, PartialEq)]
pub struct PatternLikeOrIlikeExpr {
    pub expr: Option<Expr>,
    pub pattern: Expr,
    pub not: bool,
    pub is_like: bool,
    pub escape: u8,
    pub escape_explicit: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// PatternRegexpExpr is the pattern expression for pattern match.
#[derive(Debug, Clone, PartialEq)]
pub struct PatternRegexpExpr {
    pub expr: Expr,
    pub pattern: Expr,
    pub not: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// PlacementOption is used for parsing placement option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlacementOption {
    pub tp: PlacementOptionType,
    pub str_value: Str,
    pub uint_value: u64,
}

/// PlanReplayerStmt is a statement to dump or load information for recreating plans
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlanReplayerStmt {
    pub stmt: Option<Stmt>,
    pub analyze: bool,
    pub load: bool,
    pub historical_stats_info: Option<P<AsOfClause>>,
    pub capture: bool,
    pub remove: bool,
    pub sql_digest: Str,
    pub plan_digest: Str,
    pub file: Str,
    pub stmt_list: Vec<Str>,
    pub where_: Option<Expr>,
    pub order_by: Option<P<OrderByClause>>,
    pub limit: Option<P<Limit>>,
    pub text: Text,
}

/// PositionExpr is the expression for order by and group by position.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PositionExpr {
    pub n: i64,
    pub p: Option<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// PrepareStmt is a statement to prepares a SQL statement which contains placeholders,
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrepareStmt {
    pub name: Str,
    pub sql_text: Str,
    pub sql_var: Option<P<VariableExpr>>,
    pub text: Text,
}

/// PrivElem is the privilege type and optional column list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PrivElem {
    pub priv_: PrivilegeType,
    pub cols: Vec<ColumnName>,
    pub name: Str,
}

/// ProcedureBlock represents a procedure block.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureBlock {
    pub procedure_vars: Vec<DeclNode>,
    pub procedure_proc_stmts: Vec<Stmt>,
    pub text: Text,
}

/// ProcedureCloseCur store close cursor statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureCloseCur {
    pub cur_name: Str,
    pub text: Text,
}

/// ProcedureCursor stores procedure cursor statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureCursor {
    pub procedure_decl_info: ProcedureDeclInfo,
    pub cur_name: Str,
    pub selectstring: Stmt,
}

/// ProcedureDecl represents the internal variables of stored procedure .
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureDecl {
    pub procedure_decl_info: ProcedureDeclInfo,
    pub decl_names: Vec<Str>,
    pub decl_type: P<FieldType>,
    pub decl_default: Option<Expr>,
}

/// ProcedureDeclInfo is the base node of a procedure variable.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureDeclInfo {}

/// ProcedureElseBlock stores procedure `else` statement info.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureElseBlock {
    pub procedure_if_stmts: Vec<Stmt>,
    pub text: Text,
}

/// ProcedureElseIfBlock stores the `elseif` statement info of procedure.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureElseIfBlock {
    pub procedure_if_stmt: P<ProcedureIfBlock>,
    pub text: Text,
}

/// ProcedureErrorCon stores procedure handler status info.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureErrorCon {
    pub procedure_error_condition: ProcedureErrorCondition,
    pub error_con: i64,
    pub text: Text,
}

/// ProcedureErrorCondition is the base node of a condition value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureErrorCondition {}

/// ProcedureErrorControl stored procedure handler statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureErrorControl {
    pub procedure_decl_info: ProcedureDeclInfo,
    pub control_handle: i64,
    pub error_con: Vec<ErrNode>,
    pub operate: Stmt,
}

/// ProcedureErrorState store procedure handler SQLSTATE string.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureErrorState {
    pub procedure_error_condition: ProcedureErrorCondition,
    pub code_status: Str,
    pub text: Text,
}

/// ProcedureErrorVal store procedure handler error code.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureErrorVal {
    pub procedure_error_condition: ProcedureErrorCondition,
    pub error_num: u64,
    pub text: Text,
}

/// ProcedureFetchInto store cursor read data command.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureFetchInto {
    pub cur_name: Str,
    pub variables: Vec<Str>,
    pub text: Text,
}

/// ProcedureIfBlock stores `expr ... else if ... else ...` statement in procedure.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureIfBlock {
    pub if_expr: Expr,
    pub procedure_if_stmts: Vec<Stmt>,
    pub procedure_else_stmt: Option<Stmt>,
    pub text: Text,
}

/// ProcedureIfInfo stores the `if statement` of procedure.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureIfInfo {
    pub if_body: P<ProcedureIfBlock>,
    pub text: Text,
}

/// ProcedureInfo stores all procedure information.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureInfo {
    pub if_not_exists: bool,
    pub procedure_name: P<TableName>,
    pub procedure_param: Vec<StoreParameter>,
    pub procedure_body: Option<Stmt>,
    pub procedure_param_str: Str,
    pub text: Text,
}

/// ProcedureJump stores the Jump statements(leave and iterate) in procedure.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureJump {
    pub name: Str,
    pub is_leave: bool,
    pub text: Text,
}

/// ProcedureLabelBlock stored procedure block label statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureLabelBlock {
    pub label_name: Str,
    pub block: P<ProcedureBlock>,
    pub label_error: bool,
    pub label_end: Str,
    pub text: Text,
}

/// ProcedureLabelLoop stores  the labeled loop block info in procedure.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureLabelLoop {
    pub label_name: Str,
    pub block: Stmt,
    pub label_error: bool,
    pub label_end: Str,
    pub text: Text,
}

/// ProcedureOpenCur store open cursor statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcedureOpenCur {
    pub cur_name: Str,
    pub text: Text,
}

/// ProcedureRepeatStmt store `repeat ... until expr end repeat` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureRepeatStmt {
    pub body: Vec<Stmt>,
    pub condition: Expr,
    pub text: Text,
}

/// ProcedureWhileStmt stores `while expr do ... end while` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcedureWhileStmt {
    pub condition: Expr,
    pub body: Vec<Stmt>,
    pub text: Text,
}

/// PurgeMaterializedViewLogStmt is a statement to purge a materialized view log on a base table.
#[derive(Debug, Clone, PartialEq)]
pub struct PurgeMaterializedViewLogStmt {
    pub table: P<TableName>,
    pub text: Text,
}

/// QueryWatchOption is used for parsing manual management of watching runaway queries option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueryWatchOption {
    pub tp: QueryWatchOptionType,
    pub resource_group_option: Option<P<QueryWatchResourceGroupOption>>,
    pub action_option: Option<P<ResourceGroupRunawayActionOption>>,
    pub text_option: Option<P<QueryWatchTextOption>>,
}

/// QueryWatchResourceGroupOption is used for parsing the query watch resource group name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueryWatchResourceGroupOption {
    pub group_name_str: CiStr,
    pub group_name_expr: Option<Expr>,
}

/// QueryWatchTextOption is used for parsing the query watch text option.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryWatchTextOption {
    pub type_: RunawayWatchType,
    pub pattern_expr: Expr,
    pub type_specified: bool,
}

/// RecommendIndexOption is the option for recommend index.
#[derive(Debug, Clone, PartialEq)]
pub struct RecommendIndexOption {
    pub option: Str,
    pub value: ValueExpr,
}

/// RecommendIndexStmt is a statement to recommend index.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecommendIndexStmt {
    pub action: Str,
    pub sql: Str,
    pub id: i64,
    pub options: Vec<RecommendIndexOption>,
    pub text: Text,
}

/// RecoverTableStmt is a statement to recover dropped table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecoverTableStmt {
    pub job_id: i64,
    pub table: Option<P<TableName>>,
    pub job_num: i64,
    pub text: Text,
}

/// ReferenceDef is used for parsing foreign key reference option from SQL.
#[derive(Debug, Clone, PartialEq)]
pub struct ReferenceDef {
    pub table: P<TableName>,
    pub index_part_specifications: Vec<IndexPartSpecification>,
    pub on_delete: P<OnDeleteOpt>,
    pub on_update: P<OnUpdateOpt>,
    pub match_: MatchType,
}

/// RefreshMaterializedViewStmt is a statement to trigger a refresh on a materialized view.
#[derive(Debug, Clone, PartialEq)]
pub struct RefreshMaterializedViewStmt {
    pub view_name: P<TableName>,
    pub with_async_mode: bool,
    pub type_: RefreshMaterializedViewType,
    pub complete_type: RefreshMaterializedViewCompleteType,
    pub observe_type: RefreshMaterializedViewObserveType,
    pub as_of: Option<P<AsOfClause>>,
    pub text: Text,
}

/// RefreshStatsStmt is the statement node for refreshing statistics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RefreshStatsStmt {
    pub refresh_objects: Vec<StatsObject>,
    pub refresh_mode: Option<RefreshStatsMode>,
    pub is_cluster_wide: bool,
    pub text: Text,
}

/// ReleaseSavepointStmt is the statement of RELEASE SAVEPOINT.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReleaseSavepointStmt {
    pub name: Str,
    pub text: Text,
}

/// RenameTableStmt is a statement to rename a table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenameTableStmt {
    pub table_to_tables: Vec<TableToTable>,
    pub text: Text,
}

/// RenameUserStmt is a statement to rename a user.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenameUserStmt {
    pub user_to_users: Vec<UserToUser>,
    pub text: Text,
}

/// RepairAffinityTableGroupStmt is a synchronous admin statement to repair the PD affinity groups
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepairAffinityTableGroupStmt {
    pub group_name: CiStr,
    pub force: bool,
    pub text: Text,
}

/// RepairTableStmt is a statement to repair tableInfo.
#[derive(Debug, Clone, PartialEq)]
pub struct RepairTableStmt {
    pub table: P<TableName>,
    pub create_stmt: P<CreateTableStmt>,
    pub text: Text,
}

/// ResourceGroupBackgroundOption is used to config background job settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupBackgroundOption {
    pub type_: BackgroundOptionType,
    pub str_value: Str,
    pub uint_value: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupNameOption {
    pub value: Str,
}

/// ResourceGroupOption is used for parsing resource group option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupOption {
    pub tp: ResourceUnitType,
    pub str_value: Str,
    pub uint_value: u64,
    pub burstable: BurstableType,
    pub runaway_option_list: Vec<ResourceGroupRunawayOption>,
    pub background_options: Vec<ResourceGroupBackgroundOption>,
}

/// ResourceGroupRunawayActionOption is used for parsing the resource group runaway action.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupRunawayActionOption {
    pub type_: RunawayActionType,
    pub switch_group_name: CiStr,
}

/// ResourceGroupRunawayOption is used for parsing resource group runaway rule option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupRunawayOption {
    pub tp: RunawayOptionType,
    pub rule_option: Option<P<ResourceGroupRunawayRuleOption>>,
    pub action_option: Option<P<ResourceGroupRunawayActionOption>>,
    pub watch_option: Option<P<ResourceGroupRunawayWatchOption>>,
}

/// ResourceGroupRunawayRuleOption is used for parsing the resource group/query watch runaway rule.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupRunawayRuleOption {
    pub tp: RunawayRuleOptionType,
    pub exec_elapsed: Str,
    pub processed_keys: i64,
    pub request_unit: i64,
}

/// ResourceGroupRunawayWatchOption is used for parsing the resource group runaway watch.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceGroupRunawayWatchOption {
    pub type_: RunawayWatchType,
    pub duration: Str,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResourceOption {
    pub type_: i64,
    pub count: i64,
}

/// RestartStmt is a statement to restart the TiDB server.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RestartStmt {
    pub text: Text,
}

/// RevokeStmt is the struct for REVOKE statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RevokeRoleStmt {
    pub roles: Vec<RoleIdentity>,
    pub users: Vec<UserIdentity>,
    pub text: Text,
}

/// RevokeStmt is the struct for REVOKE statement.
#[derive(Debug, Clone, PartialEq)]
pub struct RevokeStmt {
    pub privs: Vec<PrivElem>,
    pub object_type: ObjectTypeType,
    pub level: P<GrantLevel>,
    pub users: Vec<UserSpec>,
    pub text: Text,
}

/// RoleIdentity represents a role name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoleIdentity {
    pub username: Str,
    pub hostname: Str,
}

/// RoleOrPriv is a temporary structure to be further processed into auth.RoleIdentity or PrivElem
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoleOrPriv {
    pub symbols: Str,
    pub node: Option<RoleNode>,
}

/// RollbackStmt is a statement to roll back the current transaction.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RollbackStmt {
    pub completion_type: CompletionType,
    pub savepoint_name: Str,
    pub text: Text,
}

/// RowExpr is the expression for row constructor.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowExpr {
    pub values: Vec<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// SavepointStmt is the statement of SAVEPOINT.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SavepointStmt {
    pub name: Str,
    pub text: Text,
}

/// SearchCaseStmt store `case SimpleWhenThenStmt else ...` statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchCaseStmt {
    pub when_cases: Vec<SearchWhenThenStmt>,
    pub else_cases: Vec<Stmt>,
    pub text: Text,
}

/// SearchWhenThenStmt stores SearchCaseStmt whencase `case expr then ...` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchWhenThenStmt {
    pub expr: Expr,
    pub procedure_stmts: Vec<Stmt>,
    pub text: Text,
}

/// SelectField represents fields in select statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectField {
    pub offset: i64,
    pub wild_card: Option<P<WildCardField>>,
    pub expr: Option<Expr>,
    pub as_name: CiStr,
    pub auxiliary: bool,
    pub auxiliary_col_in_agg: bool,
    pub auxiliary_col_in_order_by: bool,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectIntoOption {
    pub tp: SelectIntoType,
    pub file_name: Str,
    pub fields_info: Option<P<FieldsClause>>,
    pub lines_info: Option<P<LinesClause>>,
    pub vars: Vec<ColumnNameOrUserVar>,
    pub twice: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectLockInfo {
    pub lock_type: SelectLockType,
    pub wait_sec: u64,
    pub tables: Vec<TableName>,
}

/// SelectStmt represents the select query node.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectStmt {
    pub select_stmt_opts: Option<P<SelectStmtOpts>>,
    pub distinct: bool,
    pub from: Option<P<TableRefsClause>>,
    pub where_: Option<Expr>,
    pub fields: P<FieldList>,
    pub group_by: Option<P<GroupByClause>>,
    pub having: Option<P<HavingClause>>,
    pub window_specs: Vec<WindowSpec>,
    pub order_by: Option<P<OrderByClause>>,
    pub limit: Option<P<Limit>>,
    pub lock_info: Option<P<SelectLockInfo>>,
    pub table_hints: Vec<TableOptimizerHint>,
    pub is_in_braces: bool,
    pub with_before_braces: bool,
    pub query_block_offset: i64,
    pub select_into_opt: Option<P<SelectIntoOption>>,
    pub after_set_operator: Option<SetOprType>,
    pub kind: SelectStmtKind,
    pub lists: Vec<RowExpr>,
    pub with: Option<P<WithClause>>,
    pub as_view_schema: bool,
    pub text: Text,
}

/// SelectStmtOpts wrap around select hints and switches
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectStmtOpts {
    pub distinct: bool,
    pub sql_big_result: bool,
    pub sql_buffer_result: bool,
    pub sql_cache: bool,
    pub sql_small_result: bool,
    pub calc_found_rows: bool,
    pub straight_join: bool,
    pub priority: PriorityEnum,
    pub table_hints: Vec<TableOptimizerHint>,
    pub explicit_all: bool,
}

/// SequenceOption is used for parsing sequence option from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SequenceOption {
    pub tp: SequenceOptionType,
    pub int_value: i64,
}

/// SetBindingStmt sets sql binding status.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetBindingStmt {
    pub binding_status_type: BindingStatusType,
    pub origin_node: Option<Stmt>,
    pub hinted_node: Option<Stmt>,
    pub sql_digest: Str,
    pub text: Text,
}

/// SetCollationExpr is the expression for the `COLLATE collation_name` clause.
#[derive(Debug, Clone, PartialEq)]
pub struct SetCollationExpr {
    pub expr: Expr,
    pub collate: Str,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// SetConfigStmt is the statement to set cluster configs.
#[derive(Debug, Clone, PartialEq)]
pub struct SetConfigStmt {
    pub type_: Str,
    pub instance: Str,
    pub name: Str,
    pub value: Expr,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetDefaultRoleStmt {
    pub set_role_opt: SetRoleStmtType,
    pub role_list: Vec<RoleIdentity>,
    pub user_list: Vec<UserIdentity>,
    pub text: Text,
}

/// SetOprSelectList represents the SelectStmt/TableStmt/ValuesStmt list in a union statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetOprSelectList {
    pub with: Option<P<WithClause>>,
    pub after_set_operator: Option<SetOprType>,
    pub selects: Vec<SetOprNode>,
    pub limit: Option<P<Limit>>,
    pub order_by: Option<P<OrderByClause>>,
}

/// SetOprStmt represents "union/except/intersect statement"
#[derive(Debug, Clone, PartialEq)]
pub struct SetOprStmt {
    pub is_in_braces: bool,
    pub select_list: P<SetOprSelectList>,
    pub order_by: Option<P<OrderByClause>>,
    pub limit: Option<P<Limit>>,
    pub with: Option<P<WithClause>>,
    pub text: Text,
}

/// SetPwdStmt is a statement to assign a password to user account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetPwdStmt {
    pub user: Option<P<UserIdentity>>,
    pub password: Str,
    pub retain_current_password: bool,
    pub text: Text,
}

/// SetResourceGroupStmt is a statement to set the resource group name for current session.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetResourceGroupStmt {
    pub name: CiStr,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetRoleStmt {
    pub set_role_opt: SetRoleStmtType,
    pub role_list: Vec<RoleIdentity>,
    pub text: Text,
}

/// SetSessionStatesStmt is a statement to restore session states.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetSessionStatesStmt {
    pub session_states: Str,
    pub text: Text,
}

/// SetStmt is the statement to set variables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SetStmt {
    pub variables: Vec<VariableAssignment>,
    pub text: Text,
}

/// ShowSlow is used for the following command:
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShowSlow {
    pub tp: ShowSlowType,
    pub count: u64,
    pub kind: ShowSlowKind,
}

/// ShowStmt is a statement to provide information about databases, tables, columns and so on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShowStmt {
    pub tp: ShowStmtType,
    pub db_name: Str,
    pub table: Option<P<TableName>>,
    pub procedure: Option<P<TableName>>,
    pub partition: CiStr,
    pub column: Option<P<ColumnName>>,
    pub index_name: CiStr,
    pub resource_group_name: Str,
    pub flag: i64,
    pub full: bool,
    pub user: Option<P<UserIdentity>>,
    pub roles: Vec<RoleIdentity>,
    pub if_not_exists: bool,
    pub extended: bool,
    pub limit: Option<P<Limit>>,
    pub count_warnings_or_errors: bool,
    pub global_scope: bool,
    pub pattern: Option<P<PatternLikeOrIlikeExpr>>,
    pub where_: Option<Expr>,
    pub show_profile_types: Vec<i64>,
    pub show_profile_args: Option<i64>,
    pub show_profile_limit: Option<P<Limit>>,
    pub show_group_key: Str,
    pub import_job_id: Option<i64>,
    pub raw_import_job: bool,
    pub distribution_job_id: Option<i64>,
    pub affinity_table_group_name: Str,
    pub text: Text,
}

/// ShutdownStmt is a statement to stop the TiDB server.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ShutdownStmt {
    pub text: Text,
}

/// SimpleCaseStmt store WhenCases SimpleWhenThenStmt `case expr SimpleWhenThenStmt else ...` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleCaseStmt {
    pub condition: Expr,
    pub when_cases: Vec<SimpleWhenThenStmt>,
    pub else_cases: Vec<Stmt>,
    pub text: Text,
}

/// SimpleWhenThenStmt stores `case expr then ...` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleWhenThenStmt {
    pub expr: Expr,
    pub procedure_stmts: Vec<Stmt>,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitIndexOption {
    pub table_level: bool,
    pub primary_key: bool,
    pub index_name: CiStr,
    pub split_opt: P<SplitOption>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SplitOption {
    pub lower: Vec<Expr>,
    pub upper: Vec<Expr>,
    pub num: i64,
    pub value_lists: Vec<Vec<Expr>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplitRegionStmt {
    pub table: P<TableName>,
    pub index_name: CiStr,
    pub partition_names: Vec<CiStr>,
    pub split_syntax_opt: P<SplitSyntaxOption>,
    pub split_opt: P<SplitOption>,
    pub text: Text,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SplitSyntaxOption {
    pub has_region_for: bool,
    pub has_partition: bool,
}

/// StatisticsSpec is the specification for ADD /DROP STATISTICS.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatisticsSpec {
    pub stats_name: Str,
    pub stats_type: u8,
    pub columns: Vec<ColumnName>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatsObject {
    pub stats_object_scope: StatsObjectScopeType,
    pub db_name: CiStr,
    pub table_name: CiStr,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatsOptionsSpec {
    pub stats_options: Str,
    pub default: bool,
}

/// StoreParameter is the parameter of stored procedure.
#[derive(Debug, Clone, PartialEq)]
pub struct StoreParameter {
    pub paramstatus: i64,
    pub param_type: P<FieldType>,
    pub param_name: Str,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StringOrUserVar {
    pub string_lit: Str,
    pub user_var: Option<P<VariableExpr>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubPartitionDefinition {
    pub name: CiStr,
    pub options: Vec<TableOption>,
}

/// SubqueryExpr represents a subquery.
#[derive(Debug, Clone, PartialEq)]
pub struct SubqueryExpr {
    pub query: ResultSet,
    pub evaluated: bool,
    pub correlated: bool,
    pub multi_rows: bool,
    pub exists: bool,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// TableLock contains the table name and lock type.
#[derive(Debug, Clone, PartialEq)]
pub struct TableLock {
    pub table: P<TableName>,
    pub type_: TableLockType,
}

/// TableName represents a table name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableName {
    pub schema: CiStr,
    pub name: CiStr,
    pub index_hints: Vec<IndexHint>,
    pub partition_names: Vec<CiStr>,
    pub table_sample: Option<P<TableSample>>,
    pub as_of: Option<P<AsOfClause>>,
    pub is_alias: bool,
}

/// TableNameExpr represents a table-level object name expression, such as sequence/table/view etc.
#[derive(Debug, Clone, PartialEq)]
pub struct TableNameExpr {
    pub name: P<TableName>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// TableOptimizerHint is Table level optimizer hint
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableOptimizerHint {
    pub hint_name: CiStr,
    pub hint_data: HintData,
    pub qb_name: CiStr,
    pub tables: Vec<HintTable>,
    pub indexes: Vec<CiStr>,
}

/// TableOption is used for parsing table option from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableOption {
    pub tp: TableOptionType,
    pub default: bool,
    pub str_value: Str,
    pub uint_value: u64,
    pub bool_value: bool,
    pub time_unit_value: Option<P<TimeUnitExpr>>,
    pub value: Option<ValueExpr>,
    pub table_names: Vec<TableName>,
    pub column_name: Option<P<ColumnName>>,
}

/// TableRefsClause represents table references clause in dml statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableRefsClause {
    pub table_refs: Option<P<Join>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableSample {
    pub sample_method: SampleMethodType,
    pub expr: Option<Expr>,
    pub sample_clause_unit: SampleClauseUnitType,
    pub repeatable_seed: Option<Expr>,
}

/// TableSource represents table source with a name.
#[derive(Debug, Clone, PartialEq)]
pub struct TableSource {
    pub source: ResultSet,
    pub as_name: CiStr,
    pub lateral: bool,
    pub column_names: Vec<CiStr>,
}

/// TableToTable represents renaming old table to new table used in RenameTableStmt.
#[derive(Debug, Clone, PartialEq)]
pub struct TableToTable {
    pub old_table: P<TableName>,
    pub new_table: P<TableName>,
}

/// TextString represent a string, it can be a binary literal.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextString {
    pub value: Str,
    pub is_binary_literal: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TiFlashReplicaSpec {
    pub count: u64,
    pub labels: Vec<Str>,
    pub hypo: bool,
}

/// TimeUnitExpr is an expression representing a time or timestamp unit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TimeUnitExpr {
    pub unit: TimeUnitType,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// TraceStmt is a statement to trace what sql actually does at background.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TraceStmt {
    pub stmt: Option<Stmt>,
    pub format: Str,
    pub trace_plan: bool,
    pub trace_plan_target: Str,
    pub text: Text,
}

/// TrafficOption is traffic option.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrafficOption {
    pub option_type: TrafficOptionType,
    pub float_value: Option<ValueExpr>,
    pub str_value: Str,
    pub bool_value: bool,
}

/// TrafficStmt is traffic operation statement.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrafficStmt {
    pub op_type: TrafficOpType,
    pub options: Vec<TrafficOption>,
    pub dir: Str,
    pub text: Text,
}

/// TrimDirectionExpr is an expression representing the trim direction used in the TRIM() function.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrimDirectionExpr {
    pub direction: TrimDirectionType,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// TruncateTableStmt is a statement to empty a table completely.
#[derive(Debug, Clone, PartialEq)]
pub struct TruncateTableStmt {
    pub table: P<TableName>,
    pub text: Text,
}

/// TypeOpt is used for parsing data type option from SQL.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TypeOpt {
    pub is_unsigned: bool,
    pub is_zerofill: bool,
}

/// UnaryOperationExpr is the expression for unary operator.
#[derive(Debug, Clone, PartialEq)]
pub struct UnaryOperationExpr {
    pub op: Op,
    pub v: Expr,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// UnlockStatsStmt is the statement node for unlock table statistic
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UnlockStatsStmt {
    pub tables: Vec<TableName>,
    pub text: Text,
}

/// UnlockTablesStmt is a statement to unlock tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UnlockTablesStmt {
    pub text: Text,
}

/// UpdateStmt is a statement to update columns of existing rows in tables with new values.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateStmt {
    pub table_refs: P<TableRefsClause>,
    pub list: Vec<Assignment>,
    pub where_: Option<Expr>,
    pub order: Option<P<OrderByClause>>,
    pub limit: Option<P<Limit>>,
    pub priority: PriorityEnum,
    pub ignore_err: bool,
    pub multiple_table: bool,
    pub table_hints: Vec<TableOptimizerHint>,
    pub with: Option<P<WithClause>>,
    pub returning: Vec<SelectField>,
    pub text: Text,
}

/// UseStmt is a statement to use the DBName database as the current database.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UseStmt {
    pub db_name: Str,
    pub text: Text,
}

/// UserIdentity represents username and hostname.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserIdentity {
    pub username: Str,
    pub hostname: Str,
    pub current_user: bool,
    pub auth_username: Str,
    pub auth_hostname: Str,
    pub auth_plugin: Str,
}

/// UserSpec is used for parsing create user statement.
#[derive(Debug, Clone, PartialEq)]
pub struct UserSpec {
    pub user: P<UserIdentity>,
    pub auth_opt: Option<P<AuthOption>>,
    pub dual_password_option: DualPasswordOptionType,
    pub is_role: bool,
}

/// UserToUser represents renaming old user to new user used in RenameUserStmt.
#[derive(Debug, Clone, PartialEq)]
pub struct UserToUser {
    pub old_user: P<UserIdentity>,
    pub new_user: P<UserIdentity>,
}

/// ValuesExpr is the expression used in INSERT VALUES.
#[derive(Debug, Clone, PartialEq)]
pub struct ValuesExpr {
    pub column: P<ColumnNameExpr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// VariableAssignment is a variable assignment struct.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableAssignment {
    pub name: Str,
    pub value: Expr,
    pub is_instance: bool,
    pub is_global: bool,
    pub is_system: bool,
    pub extend_value: Option<ValueExpr>,
}

/// VariableExpr is the expression for variable.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VariableExpr {
    pub name: Str,
    pub is_global: bool,
    pub is_instance: bool,
    pub is_system: bool,
    pub explicit_scope: bool,
    pub value: Option<Expr>,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// OptVectorType represents the element type of the vector.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VectorElementType {
    pub tp: u8,
}

/// WhenClause is the when clause in Case expression for "when condition then result".
#[derive(Debug, Clone, PartialEq)]
pub struct WhenClause {
    pub expr: Expr,
    pub result: Expr,
}

/// WildCardField is a special type of select field content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WildCardField {
    pub table: CiStr,
    pub schema: CiStr,
}

/// WindowFuncExpr represents window function expression.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowFuncExpr {
    pub name: Str,
    pub args: Vec<Expr>,
    pub distinct: bool,
    pub ignore_null: bool,
    pub from_last: bool,
    pub spec: WindowSpec,
    /// Where the expression begins in the text.
    pub pos: u32,
}

/// WindowSpec is the specification of a window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowSpec {
    pub name: CiStr,
    pub ref_: CiStr,
    pub partition_by: Option<P<PartitionByClause>>,
    pub order_by: Option<P<OrderByClause>>,
    pub frame: Option<P<FrameClause>>,
    pub only_alias: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WithClause {
    pub is_recursive: bool,
    pub ct_es: Vec<CommonTableExpression>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InsertRowAlias {
    pub row_alias: CiStr,
    pub column_aliases: Vec<CiStr>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LikeEscapeSpec {
    pub escape: Str,
    pub explicit: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MlogCreateOptions {
    pub has_shard_row_id_bits: bool,
    pub has_pre_split_region: bool,
    pub options: Vec<TableOption>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MviewCreateOptions {
    pub has_comment: bool,
    pub comment: Str,
    pub has_shard_row_id_bits: bool,
    pub has_pre_split_region: bool,
    pub options: Vec<TableOption>,
}

/// DeclNode expresses procedure block variable interface(include handler\cursor\sp variable)
#[derive(Debug, Clone, PartialEq)]
pub enum DeclNode {
    ProcedureCursor(P<ProcedureCursor>),
    ProcedureDecl(P<ProcedureDecl>),
    ProcedureErrorControl(P<ProcedureErrorControl>),
}

impl From<P<ProcedureCursor>> for DeclNode {
    fn from(x: P<ProcedureCursor>) -> Self {
        Self::ProcedureCursor(x)
    }
}

impl From<P<ProcedureDecl>> for DeclNode {
    fn from(x: P<ProcedureDecl>) -> Self {
        Self::ProcedureDecl(x)
    }
}

impl From<P<ProcedureErrorControl>> for DeclNode {
    fn from(x: P<ProcedureErrorControl>) -> Self {
        Self::ProcedureErrorControl(x)
    }
}

/// ErrNode expresses all types of handler condition value.
#[derive(Debug, Clone, PartialEq)]
pub enum ErrNode {
    ProcedureErrorCon(P<ProcedureErrorCon>),
    ProcedureErrorState(P<ProcedureErrorState>),
    ProcedureErrorVal(P<ProcedureErrorVal>),
}

impl From<P<ProcedureErrorCon>> for ErrNode {
    fn from(x: P<ProcedureErrorCon>) -> Self {
        Self::ProcedureErrorCon(x)
    }
}

impl From<P<ProcedureErrorState>> for ErrNode {
    fn from(x: P<ProcedureErrorState>) -> Self {
        Self::ProcedureErrorState(x)
    }
}

impl From<P<ProcedureErrorVal>> for ErrNode {
    fn from(x: P<ProcedureErrorVal>) -> Self {
        Self::ProcedureErrorVal(x)
    }
}

impl TryFrom<Stmt> for ErrNode {
    type Error = Stmt;
    fn try_from(x: Stmt) -> Result<Self, Stmt> {
        match x {
            Stmt::ProcedureErrorCon(x) => Ok(Self::ProcedureErrorCon(x)),
            Stmt::ProcedureErrorState(x) => Ok(Self::ProcedureErrorState(x)),
            Stmt::ProcedureErrorVal(x) => Ok(Self::ProcedureErrorVal(x)),
            x => Err(x),
        }
    }
}

/// ExprNode is a node that can be evaluated.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    AggregateFunc(P<AggregateFuncExpr>),
    Between(P<BetweenExpr>),
    BinaryOperation(P<BinaryOperationExpr>),
    Case(P<CaseExpr>),
    ColumnName(P<ColumnNameExpr>),
    CompareSubquery(P<CompareSubqueryExpr>),
    Default(P<DefaultExpr>),
    ExistsSubquery(P<ExistsSubqueryExpr>),
    FTSQueryField(P<FTSQueryFieldExpr>),
    FuncCall(P<FuncCallExpr>),
    FuncCast(P<FuncCastExpr>),
    GetFormatSelector(P<GetFormatSelectorExpr>),
    IsNull(P<IsNullExpr>),
    IsTruth(P<IsTruthExpr>),
    JSONSumCrc32(P<JSONSumCrc32Expr>),
    MatchAgainst(P<MatchAgainst>),
    MaxValue(P<MaxValueExpr>),
    Parentheses(P<ParenthesesExpr>),
    PatternIn(P<PatternInExpr>),
    PatternLikeOrIlike(P<PatternLikeOrIlikeExpr>),
    PatternRegexp(P<PatternRegexpExpr>),
    Position(P<PositionExpr>),
    Row(P<RowExpr>),
    SetCollation(P<SetCollationExpr>),
    Subquery(P<SubqueryExpr>),
    TableName(P<TableNameExpr>),
    TimeUnit(P<TimeUnitExpr>),
    TrimDirection(P<TrimDirectionExpr>),
    UnaryOperation(P<UnaryOperationExpr>),
    Values(P<ValuesExpr>),
    Variable(P<VariableExpr>),
    WindowFunc(P<WindowFuncExpr>),
    ParamMarker(ParamMarkerExpr),
    Value(ValueExpr),
}

impl From<P<AggregateFuncExpr>> for Expr {
    fn from(x: P<AggregateFuncExpr>) -> Self {
        Self::AggregateFunc(x)
    }
}

impl From<P<BetweenExpr>> for Expr {
    fn from(x: P<BetweenExpr>) -> Self {
        Self::Between(x)
    }
}

impl From<P<BinaryOperationExpr>> for Expr {
    fn from(x: P<BinaryOperationExpr>) -> Self {
        Self::BinaryOperation(x)
    }
}

impl From<P<CaseExpr>> for Expr {
    fn from(x: P<CaseExpr>) -> Self {
        Self::Case(x)
    }
}

impl From<P<ColumnNameExpr>> for Expr {
    fn from(x: P<ColumnNameExpr>) -> Self {
        Self::ColumnName(x)
    }
}

impl From<P<CompareSubqueryExpr>> for Expr {
    fn from(x: P<CompareSubqueryExpr>) -> Self {
        Self::CompareSubquery(x)
    }
}

impl From<P<DefaultExpr>> for Expr {
    fn from(x: P<DefaultExpr>) -> Self {
        Self::Default(x)
    }
}

impl From<P<ExistsSubqueryExpr>> for Expr {
    fn from(x: P<ExistsSubqueryExpr>) -> Self {
        Self::ExistsSubquery(x)
    }
}

impl From<P<FTSQueryFieldExpr>> for Expr {
    fn from(x: P<FTSQueryFieldExpr>) -> Self {
        Self::FTSQueryField(x)
    }
}

impl From<P<FuncCallExpr>> for Expr {
    fn from(x: P<FuncCallExpr>) -> Self {
        Self::FuncCall(x)
    }
}

impl From<P<FuncCastExpr>> for Expr {
    fn from(x: P<FuncCastExpr>) -> Self {
        Self::FuncCast(x)
    }
}

impl From<P<GetFormatSelectorExpr>> for Expr {
    fn from(x: P<GetFormatSelectorExpr>) -> Self {
        Self::GetFormatSelector(x)
    }
}

impl From<P<IsNullExpr>> for Expr {
    fn from(x: P<IsNullExpr>) -> Self {
        Self::IsNull(x)
    }
}

impl From<P<IsTruthExpr>> for Expr {
    fn from(x: P<IsTruthExpr>) -> Self {
        Self::IsTruth(x)
    }
}

impl From<P<JSONSumCrc32Expr>> for Expr {
    fn from(x: P<JSONSumCrc32Expr>) -> Self {
        Self::JSONSumCrc32(x)
    }
}

impl From<P<MatchAgainst>> for Expr {
    fn from(x: P<MatchAgainst>) -> Self {
        Self::MatchAgainst(x)
    }
}

impl From<P<MaxValueExpr>> for Expr {
    fn from(x: P<MaxValueExpr>) -> Self {
        Self::MaxValue(x)
    }
}

impl From<P<ParenthesesExpr>> for Expr {
    fn from(x: P<ParenthesesExpr>) -> Self {
        Self::Parentheses(x)
    }
}

impl From<P<PatternInExpr>> for Expr {
    fn from(x: P<PatternInExpr>) -> Self {
        Self::PatternIn(x)
    }
}

impl From<P<PatternLikeOrIlikeExpr>> for Expr {
    fn from(x: P<PatternLikeOrIlikeExpr>) -> Self {
        Self::PatternLikeOrIlike(x)
    }
}

impl From<P<PatternRegexpExpr>> for Expr {
    fn from(x: P<PatternRegexpExpr>) -> Self {
        Self::PatternRegexp(x)
    }
}

impl From<P<PositionExpr>> for Expr {
    fn from(x: P<PositionExpr>) -> Self {
        Self::Position(x)
    }
}

impl From<P<RowExpr>> for Expr {
    fn from(x: P<RowExpr>) -> Self {
        Self::Row(x)
    }
}

impl From<P<SetCollationExpr>> for Expr {
    fn from(x: P<SetCollationExpr>) -> Self {
        Self::SetCollation(x)
    }
}

impl From<P<SubqueryExpr>> for Expr {
    fn from(x: P<SubqueryExpr>) -> Self {
        Self::Subquery(x)
    }
}

impl From<P<TableNameExpr>> for Expr {
    fn from(x: P<TableNameExpr>) -> Self {
        Self::TableName(x)
    }
}

impl From<P<TimeUnitExpr>> for Expr {
    fn from(x: P<TimeUnitExpr>) -> Self {
        Self::TimeUnit(x)
    }
}

impl From<P<TrimDirectionExpr>> for Expr {
    fn from(x: P<TrimDirectionExpr>) -> Self {
        Self::TrimDirection(x)
    }
}

impl From<P<UnaryOperationExpr>> for Expr {
    fn from(x: P<UnaryOperationExpr>) -> Self {
        Self::UnaryOperation(x)
    }
}

impl From<P<ValuesExpr>> for Expr {
    fn from(x: P<ValuesExpr>) -> Self {
        Self::Values(x)
    }
}

impl From<P<VariableExpr>> for Expr {
    fn from(x: P<VariableExpr>) -> Self {
        Self::Variable(x)
    }
}

impl From<P<WindowFuncExpr>> for Expr {
    fn from(x: P<WindowFuncExpr>) -> Self {
        Self::WindowFunc(x)
    }
}

impl From<ParamMarkerExpr> for Expr {
    fn from(x: ParamMarkerExpr) -> Self {
        Self::ParamMarker(x)
    }
}

impl From<ValueExpr> for Expr {
    fn from(x: ValueExpr) -> Self {
        Self::Value(x)
    }
}

impl TryFrom<SetOprNode> for Expr {
    type Error = SetOprNode;
    fn try_from(x: SetOprNode) -> Result<Self, SetOprNode> {
        match x {
            SetOprNode::Subquery(x) => Ok(Self::Subquery(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<ResultSet> for Expr {
    type Error = ResultSet;
    fn try_from(x: ResultSet) -> Result<Self, ResultSet> {
        match x {
            ResultSet::Subquery(x) => Ok(Self::Subquery(x)),
            x => Err(x),
        }
    }
}

/// Node is the basic element of the AST.
#[derive(Debug, Clone, PartialEq)]
pub enum SetOprNode {
    Select(P<SelectStmt>),
    SetOprSelectList(P<SetOprSelectList>),
    SetOpr(P<SetOprStmt>),
    Subquery(P<SubqueryExpr>),
    TableName(P<TableName>),
}

impl From<P<SelectStmt>> for SetOprNode {
    fn from(x: P<SelectStmt>) -> Self {
        Self::Select(x)
    }
}

impl From<P<SetOprSelectList>> for SetOprNode {
    fn from(x: P<SetOprSelectList>) -> Self {
        Self::SetOprSelectList(x)
    }
}

impl From<P<SetOprStmt>> for SetOprNode {
    fn from(x: P<SetOprStmt>) -> Self {
        Self::SetOpr(x)
    }
}

impl From<P<SubqueryExpr>> for SetOprNode {
    fn from(x: P<SubqueryExpr>) -> Self {
        Self::Subquery(x)
    }
}

impl From<P<TableName>> for SetOprNode {
    fn from(x: P<TableName>) -> Self {
        Self::TableName(x)
    }
}

impl TryFrom<Expr> for SetOprNode {
    type Error = Expr;
    fn try_from(x: Expr) -> Result<Self, Expr> {
        match x {
            Expr::Subquery(x) => Ok(Self::Subquery(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<ResultSet> for SetOprNode {
    type Error = ResultSet;
    fn try_from(x: ResultSet) -> Result<Self, ResultSet> {
        match x {
            ResultSet::Select(x) => Ok(Self::Select(x)),
            ResultSet::SetOpr(x) => Ok(Self::SetOpr(x)),
            ResultSet::Subquery(x) => Ok(Self::Subquery(x)),
            ResultSet::TableName(x) => Ok(Self::TableName(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<Stmt> for SetOprNode {
    type Error = Stmt;
    fn try_from(x: Stmt) -> Result<Self, Stmt> {
        match x {
            Stmt::Select(x) => Ok(Self::Select(x)),
            Stmt::SetOpr(x) => Ok(Self::SetOpr(x)),
            x => Err(x),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PartitionDefinitionClause {
    PartitionDefinitionClauseHistory(P<PartitionDefinitionClauseHistory>),
    PartitionDefinitionClauseIn(P<PartitionDefinitionClauseIn>),
    PartitionDefinitionClauseLessThan(P<PartitionDefinitionClauseLessThan>),
    PartitionDefinitionClauseNone(P<PartitionDefinitionClauseNone>),
}

impl From<P<PartitionDefinitionClauseHistory>> for PartitionDefinitionClause {
    fn from(x: P<PartitionDefinitionClauseHistory>) -> Self {
        Self::PartitionDefinitionClauseHistory(x)
    }
}

impl From<P<PartitionDefinitionClauseIn>> for PartitionDefinitionClause {
    fn from(x: P<PartitionDefinitionClauseIn>) -> Self {
        Self::PartitionDefinitionClauseIn(x)
    }
}

impl From<P<PartitionDefinitionClauseLessThan>> for PartitionDefinitionClause {
    fn from(x: P<PartitionDefinitionClauseLessThan>) -> Self {
        Self::PartitionDefinitionClauseLessThan(x)
    }
}

impl From<P<PartitionDefinitionClauseNone>> for PartitionDefinitionClause {
    fn from(x: P<PartitionDefinitionClauseNone>) -> Self {
        Self::PartitionDefinitionClauseNone(x)
    }
}

/// ResultSetNode interface has a ResultFields property, represents a Node that returns result set.
#[derive(Debug, Clone, PartialEq)]
pub enum ResultSet {
    Join(P<Join>),
    Select(P<SelectStmt>),
    SetOpr(P<SetOprStmt>),
    Subquery(P<SubqueryExpr>),
    TableName(P<TableName>),
    TableSource(P<TableSource>),
}

impl From<P<Join>> for ResultSet {
    fn from(x: P<Join>) -> Self {
        Self::Join(x)
    }
}

impl From<P<SelectStmt>> for ResultSet {
    fn from(x: P<SelectStmt>) -> Self {
        Self::Select(x)
    }
}

impl From<P<SetOprStmt>> for ResultSet {
    fn from(x: P<SetOprStmt>) -> Self {
        Self::SetOpr(x)
    }
}

impl From<P<SubqueryExpr>> for ResultSet {
    fn from(x: P<SubqueryExpr>) -> Self {
        Self::Subquery(x)
    }
}

impl From<P<TableName>> for ResultSet {
    fn from(x: P<TableName>) -> Self {
        Self::TableName(x)
    }
}

impl From<P<TableSource>> for ResultSet {
    fn from(x: P<TableSource>) -> Self {
        Self::TableSource(x)
    }
}

impl TryFrom<Expr> for ResultSet {
    type Error = Expr;
    fn try_from(x: Expr) -> Result<Self, Expr> {
        match x {
            Expr::Subquery(x) => Ok(Self::Subquery(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<SetOprNode> for ResultSet {
    type Error = SetOprNode;
    fn try_from(x: SetOprNode) -> Result<Self, SetOprNode> {
        match x {
            SetOprNode::Select(x) => Ok(Self::Select(x)),
            SetOprNode::SetOpr(x) => Ok(Self::SetOpr(x)),
            SetOprNode::Subquery(x) => Ok(Self::Subquery(x)),
            SetOprNode::TableName(x) => Ok(Self::TableName(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<Stmt> for ResultSet {
    type Error = Stmt;
    fn try_from(x: Stmt) -> Result<Self, Stmt> {
        match x {
            Stmt::Select(x) => Ok(Self::Select(x)),
            Stmt::SetOpr(x) => Ok(Self::SetOpr(x)),
            x => Err(x),
        }
    }
}

/// StmtNode represents statement node.
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    AddQueryWatch(P<AddQueryWatchStmt>),
    Admin(P<AdminStmt>),
    AlterDatabase(P<AlterDatabaseStmt>),
    AlterInstance(P<AlterInstanceStmt>),
    AlterMaterializedViewLog(P<AlterMaterializedViewLogStmt>),
    AlterMaterializedView(P<AlterMaterializedViewStmt>),
    AlterPlacementPolicy(P<AlterPlacementPolicyStmt>),
    AlterRange(P<AlterRangeStmt>),
    AlterResourceGroup(P<AlterResourceGroupStmt>),
    AlterSequence(P<AlterSequenceStmt>),
    AlterTable(P<AlterTableStmt>),
    AlterUser(P<AlterUserStmt>),
    AnalyzeTable(P<AnalyzeTableStmt>),
    BRIE(P<BRIEStmt>),
    Begin(P<BeginStmt>),
    Binlog(P<BinlogStmt>),
    CalibrateResource(P<CalibrateResourceStmt>),
    Call(P<CallStmt>),
    CancelDistributionJob(P<CancelDistributionJobStmt>),
    CancelMaterializedViewJob(P<CancelMaterializedViewJobStmt>),
    CleanupTableLock(P<CleanupTableLockStmt>),
    Commit(P<CommitStmt>),
    CompactTable(P<CompactTableStmt>),
    CompareMaterializedView(P<CompareMaterializedViewStmt>),
    CreateAffinityTableGroup(P<CreateAffinityTableGroupStmt>),
    CreateBinding(P<CreateBindingStmt>),
    CreateDatabase(P<CreateDatabaseStmt>),
    CreateIndex(P<CreateIndexStmt>),
    CreateMaskingPolicy(P<CreateMaskingPolicyStmt>),
    CreateMaterializedViewLog(P<CreateMaterializedViewLogStmt>),
    CreateMaterializedView(P<CreateMaterializedViewStmt>),
    CreatePlacementPolicy(P<CreatePlacementPolicyStmt>),
    CreateResourceGroup(P<CreateResourceGroupStmt>),
    CreateSequence(P<CreateSequenceStmt>),
    CreateStatistics(P<CreateStatisticsStmt>),
    CreateTable(P<CreateTableStmt>),
    CreateUser(P<CreateUserStmt>),
    CreateView(P<CreateViewStmt>),
    Deallocate(P<DeallocateStmt>),
    Delete(P<DeleteStmt>),
    DistributeTable(P<DistributeTableStmt>),
    Do(P<DoStmt>),
    DropAffinityTableGroup(P<DropAffinityTableGroupStmt>),
    DropBinding(P<DropBindingStmt>),
    DropDatabase(P<DropDatabaseStmt>),
    DropIndex(P<DropIndexStmt>),
    DropMaterializedViewLog(P<DropMaterializedViewLogStmt>),
    DropMaterializedView(P<DropMaterializedViewStmt>),
    DropPlacementPolicy(P<DropPlacementPolicyStmt>),
    DropProcedure(P<DropProcedureStmt>),
    DropQueryWatch(P<DropQueryWatchStmt>),
    DropResourceGroup(P<DropResourceGroupStmt>),
    DropSequence(P<DropSequenceStmt>),
    DropStatistics(P<DropStatisticsStmt>),
    DropStats(P<DropStatsStmt>),
    DropTable(P<DropTableStmt>),
    DropUser(P<DropUserStmt>),
    Execute(P<ExecuteStmt>),
    ExplainFor(P<ExplainForStmt>),
    Explain(P<ExplainStmt>),
    FlashBackDatabase(P<FlashBackDatabaseStmt>),
    FlashBackTable(P<FlashBackTableStmt>),
    FlashBackToTimestamp(P<FlashBackToTimestampStmt>),
    Flush(P<FlushStmt>),
    GrantProxy(P<GrantProxyStmt>),
    GrantRole(P<GrantRoleStmt>),
    Grant(P<GrantStmt>),
    Help(P<HelpStmt>),
    ImportIntoAction(P<ImportIntoActionStmt>),
    ImportInto(P<ImportIntoStmt>),
    Insert(P<InsertStmt>),
    Kill(P<KillStmt>),
    LoadData(P<LoadDataStmt>),
    LoadStats(P<LoadStatsStmt>),
    LockStats(P<LockStatsStmt>),
    LockTables(P<LockTablesStmt>),
    NonTransactionalDML(P<NonTransactionalDMLStmt>),
    OptimizeTable(P<OptimizeTableStmt>),
    PlanReplayer(P<PlanReplayerStmt>),
    Prepare(P<PrepareStmt>),
    ProcedureBlock(P<ProcedureBlock>),
    ProcedureCloseCur(P<ProcedureCloseCur>),
    ProcedureElseBlock(P<ProcedureElseBlock>),
    ProcedureElseIfBlock(P<ProcedureElseIfBlock>),
    ProcedureErrorCon(P<ProcedureErrorCon>),
    ProcedureErrorState(P<ProcedureErrorState>),
    ProcedureErrorVal(P<ProcedureErrorVal>),
    ProcedureFetchInto(P<ProcedureFetchInto>),
    ProcedureIfBlock(P<ProcedureIfBlock>),
    ProcedureIfInfo(P<ProcedureIfInfo>),
    ProcedureInfo(P<ProcedureInfo>),
    ProcedureJump(P<ProcedureJump>),
    ProcedureLabelBlock(P<ProcedureLabelBlock>),
    ProcedureLabelLoop(P<ProcedureLabelLoop>),
    ProcedureOpenCur(P<ProcedureOpenCur>),
    ProcedureRepeat(P<ProcedureRepeatStmt>),
    ProcedureWhile(P<ProcedureWhileStmt>),
    PurgeMaterializedViewLog(P<PurgeMaterializedViewLogStmt>),
    RecommendIndex(P<RecommendIndexStmt>),
    RecoverTable(P<RecoverTableStmt>),
    RefreshMaterializedView(P<RefreshMaterializedViewStmt>),
    RefreshStats(P<RefreshStatsStmt>),
    ReleaseSavepoint(P<ReleaseSavepointStmt>),
    RenameTable(P<RenameTableStmt>),
    RenameUser(P<RenameUserStmt>),
    RepairAffinityTableGroup(P<RepairAffinityTableGroupStmt>),
    RepairTable(P<RepairTableStmt>),
    Restart(P<RestartStmt>),
    RevokeRole(P<RevokeRoleStmt>),
    Revoke(P<RevokeStmt>),
    Rollback(P<RollbackStmt>),
    Savepoint(P<SavepointStmt>),
    SearchCase(P<SearchCaseStmt>),
    SearchWhenThen(P<SearchWhenThenStmt>),
    Select(P<SelectStmt>),
    SetBinding(P<SetBindingStmt>),
    SetConfig(P<SetConfigStmt>),
    SetDefaultRole(P<SetDefaultRoleStmt>),
    SetOpr(P<SetOprStmt>),
    SetPwd(P<SetPwdStmt>),
    SetResourceGroup(P<SetResourceGroupStmt>),
    SetRole(P<SetRoleStmt>),
    SetSessionStates(P<SetSessionStatesStmt>),
    Set(P<SetStmt>),
    Show(P<ShowStmt>),
    Shutdown(P<ShutdownStmt>),
    SimpleCase(P<SimpleCaseStmt>),
    SimpleWhenThen(P<SimpleWhenThenStmt>),
    SplitRegion(P<SplitRegionStmt>),
    Trace(P<TraceStmt>),
    Traffic(P<TrafficStmt>),
    TruncateTable(P<TruncateTableStmt>),
    UnlockStats(P<UnlockStatsStmt>),
    UnlockTables(P<UnlockTablesStmt>),
    Update(P<UpdateStmt>),
    Use(P<UseStmt>),
}

impl From<P<AddQueryWatchStmt>> for Stmt {
    fn from(x: P<AddQueryWatchStmt>) -> Self {
        Self::AddQueryWatch(x)
    }
}

impl From<P<AdminStmt>> for Stmt {
    fn from(x: P<AdminStmt>) -> Self {
        Self::Admin(x)
    }
}

impl From<P<AlterDatabaseStmt>> for Stmt {
    fn from(x: P<AlterDatabaseStmt>) -> Self {
        Self::AlterDatabase(x)
    }
}

impl From<P<AlterInstanceStmt>> for Stmt {
    fn from(x: P<AlterInstanceStmt>) -> Self {
        Self::AlterInstance(x)
    }
}

impl From<P<AlterMaterializedViewLogStmt>> for Stmt {
    fn from(x: P<AlterMaterializedViewLogStmt>) -> Self {
        Self::AlterMaterializedViewLog(x)
    }
}

impl From<P<AlterMaterializedViewStmt>> for Stmt {
    fn from(x: P<AlterMaterializedViewStmt>) -> Self {
        Self::AlterMaterializedView(x)
    }
}

impl From<P<AlterPlacementPolicyStmt>> for Stmt {
    fn from(x: P<AlterPlacementPolicyStmt>) -> Self {
        Self::AlterPlacementPolicy(x)
    }
}

impl From<P<AlterRangeStmt>> for Stmt {
    fn from(x: P<AlterRangeStmt>) -> Self {
        Self::AlterRange(x)
    }
}

impl From<P<AlterResourceGroupStmt>> for Stmt {
    fn from(x: P<AlterResourceGroupStmt>) -> Self {
        Self::AlterResourceGroup(x)
    }
}

impl From<P<AlterSequenceStmt>> for Stmt {
    fn from(x: P<AlterSequenceStmt>) -> Self {
        Self::AlterSequence(x)
    }
}

impl From<P<AlterTableStmt>> for Stmt {
    fn from(x: P<AlterTableStmt>) -> Self {
        Self::AlterTable(x)
    }
}

impl From<P<AlterUserStmt>> for Stmt {
    fn from(x: P<AlterUserStmt>) -> Self {
        Self::AlterUser(x)
    }
}

impl From<P<AnalyzeTableStmt>> for Stmt {
    fn from(x: P<AnalyzeTableStmt>) -> Self {
        Self::AnalyzeTable(x)
    }
}

impl From<P<BRIEStmt>> for Stmt {
    fn from(x: P<BRIEStmt>) -> Self {
        Self::BRIE(x)
    }
}

impl From<P<BeginStmt>> for Stmt {
    fn from(x: P<BeginStmt>) -> Self {
        Self::Begin(x)
    }
}

impl From<P<BinlogStmt>> for Stmt {
    fn from(x: P<BinlogStmt>) -> Self {
        Self::Binlog(x)
    }
}

impl From<P<CalibrateResourceStmt>> for Stmt {
    fn from(x: P<CalibrateResourceStmt>) -> Self {
        Self::CalibrateResource(x)
    }
}

impl From<P<CallStmt>> for Stmt {
    fn from(x: P<CallStmt>) -> Self {
        Self::Call(x)
    }
}

impl From<P<CancelDistributionJobStmt>> for Stmt {
    fn from(x: P<CancelDistributionJobStmt>) -> Self {
        Self::CancelDistributionJob(x)
    }
}

impl From<P<CancelMaterializedViewJobStmt>> for Stmt {
    fn from(x: P<CancelMaterializedViewJobStmt>) -> Self {
        Self::CancelMaterializedViewJob(x)
    }
}

impl From<P<CleanupTableLockStmt>> for Stmt {
    fn from(x: P<CleanupTableLockStmt>) -> Self {
        Self::CleanupTableLock(x)
    }
}

impl From<P<CommitStmt>> for Stmt {
    fn from(x: P<CommitStmt>) -> Self {
        Self::Commit(x)
    }
}

impl From<P<CompactTableStmt>> for Stmt {
    fn from(x: P<CompactTableStmt>) -> Self {
        Self::CompactTable(x)
    }
}

impl From<P<CompareMaterializedViewStmt>> for Stmt {
    fn from(x: P<CompareMaterializedViewStmt>) -> Self {
        Self::CompareMaterializedView(x)
    }
}

impl From<P<CreateAffinityTableGroupStmt>> for Stmt {
    fn from(x: P<CreateAffinityTableGroupStmt>) -> Self {
        Self::CreateAffinityTableGroup(x)
    }
}

impl From<P<CreateBindingStmt>> for Stmt {
    fn from(x: P<CreateBindingStmt>) -> Self {
        Self::CreateBinding(x)
    }
}

impl From<P<CreateDatabaseStmt>> for Stmt {
    fn from(x: P<CreateDatabaseStmt>) -> Self {
        Self::CreateDatabase(x)
    }
}

impl From<P<CreateIndexStmt>> for Stmt {
    fn from(x: P<CreateIndexStmt>) -> Self {
        Self::CreateIndex(x)
    }
}

impl From<P<CreateMaskingPolicyStmt>> for Stmt {
    fn from(x: P<CreateMaskingPolicyStmt>) -> Self {
        Self::CreateMaskingPolicy(x)
    }
}

impl From<P<CreateMaterializedViewLogStmt>> for Stmt {
    fn from(x: P<CreateMaterializedViewLogStmt>) -> Self {
        Self::CreateMaterializedViewLog(x)
    }
}

impl From<P<CreateMaterializedViewStmt>> for Stmt {
    fn from(x: P<CreateMaterializedViewStmt>) -> Self {
        Self::CreateMaterializedView(x)
    }
}

impl From<P<CreatePlacementPolicyStmt>> for Stmt {
    fn from(x: P<CreatePlacementPolicyStmt>) -> Self {
        Self::CreatePlacementPolicy(x)
    }
}

impl From<P<CreateResourceGroupStmt>> for Stmt {
    fn from(x: P<CreateResourceGroupStmt>) -> Self {
        Self::CreateResourceGroup(x)
    }
}

impl From<P<CreateSequenceStmt>> for Stmt {
    fn from(x: P<CreateSequenceStmt>) -> Self {
        Self::CreateSequence(x)
    }
}

impl From<P<CreateStatisticsStmt>> for Stmt {
    fn from(x: P<CreateStatisticsStmt>) -> Self {
        Self::CreateStatistics(x)
    }
}

impl From<P<CreateTableStmt>> for Stmt {
    fn from(x: P<CreateTableStmt>) -> Self {
        Self::CreateTable(x)
    }
}

impl From<P<CreateUserStmt>> for Stmt {
    fn from(x: P<CreateUserStmt>) -> Self {
        Self::CreateUser(x)
    }
}

impl From<P<CreateViewStmt>> for Stmt {
    fn from(x: P<CreateViewStmt>) -> Self {
        Self::CreateView(x)
    }
}

impl From<P<DeallocateStmt>> for Stmt {
    fn from(x: P<DeallocateStmt>) -> Self {
        Self::Deallocate(x)
    }
}

impl From<P<DeleteStmt>> for Stmt {
    fn from(x: P<DeleteStmt>) -> Self {
        Self::Delete(x)
    }
}

impl From<P<DistributeTableStmt>> for Stmt {
    fn from(x: P<DistributeTableStmt>) -> Self {
        Self::DistributeTable(x)
    }
}

impl From<P<DoStmt>> for Stmt {
    fn from(x: P<DoStmt>) -> Self {
        Self::Do(x)
    }
}

impl From<P<DropAffinityTableGroupStmt>> for Stmt {
    fn from(x: P<DropAffinityTableGroupStmt>) -> Self {
        Self::DropAffinityTableGroup(x)
    }
}

impl From<P<DropBindingStmt>> for Stmt {
    fn from(x: P<DropBindingStmt>) -> Self {
        Self::DropBinding(x)
    }
}

impl From<P<DropDatabaseStmt>> for Stmt {
    fn from(x: P<DropDatabaseStmt>) -> Self {
        Self::DropDatabase(x)
    }
}

impl From<P<DropIndexStmt>> for Stmt {
    fn from(x: P<DropIndexStmt>) -> Self {
        Self::DropIndex(x)
    }
}

impl From<P<DropMaterializedViewLogStmt>> for Stmt {
    fn from(x: P<DropMaterializedViewLogStmt>) -> Self {
        Self::DropMaterializedViewLog(x)
    }
}

impl From<P<DropMaterializedViewStmt>> for Stmt {
    fn from(x: P<DropMaterializedViewStmt>) -> Self {
        Self::DropMaterializedView(x)
    }
}

impl From<P<DropPlacementPolicyStmt>> for Stmt {
    fn from(x: P<DropPlacementPolicyStmt>) -> Self {
        Self::DropPlacementPolicy(x)
    }
}

impl From<P<DropProcedureStmt>> for Stmt {
    fn from(x: P<DropProcedureStmt>) -> Self {
        Self::DropProcedure(x)
    }
}

impl From<P<DropQueryWatchStmt>> for Stmt {
    fn from(x: P<DropQueryWatchStmt>) -> Self {
        Self::DropQueryWatch(x)
    }
}

impl From<P<DropResourceGroupStmt>> for Stmt {
    fn from(x: P<DropResourceGroupStmt>) -> Self {
        Self::DropResourceGroup(x)
    }
}

impl From<P<DropSequenceStmt>> for Stmt {
    fn from(x: P<DropSequenceStmt>) -> Self {
        Self::DropSequence(x)
    }
}

impl From<P<DropStatisticsStmt>> for Stmt {
    fn from(x: P<DropStatisticsStmt>) -> Self {
        Self::DropStatistics(x)
    }
}

impl From<P<DropStatsStmt>> for Stmt {
    fn from(x: P<DropStatsStmt>) -> Self {
        Self::DropStats(x)
    }
}

impl From<P<DropTableStmt>> for Stmt {
    fn from(x: P<DropTableStmt>) -> Self {
        Self::DropTable(x)
    }
}

impl From<P<DropUserStmt>> for Stmt {
    fn from(x: P<DropUserStmt>) -> Self {
        Self::DropUser(x)
    }
}

impl From<P<ExecuteStmt>> for Stmt {
    fn from(x: P<ExecuteStmt>) -> Self {
        Self::Execute(x)
    }
}

impl From<P<ExplainForStmt>> for Stmt {
    fn from(x: P<ExplainForStmt>) -> Self {
        Self::ExplainFor(x)
    }
}

impl From<P<ExplainStmt>> for Stmt {
    fn from(x: P<ExplainStmt>) -> Self {
        Self::Explain(x)
    }
}

impl From<P<FlashBackDatabaseStmt>> for Stmt {
    fn from(x: P<FlashBackDatabaseStmt>) -> Self {
        Self::FlashBackDatabase(x)
    }
}

impl From<P<FlashBackTableStmt>> for Stmt {
    fn from(x: P<FlashBackTableStmt>) -> Self {
        Self::FlashBackTable(x)
    }
}

impl From<P<FlashBackToTimestampStmt>> for Stmt {
    fn from(x: P<FlashBackToTimestampStmt>) -> Self {
        Self::FlashBackToTimestamp(x)
    }
}

impl From<P<FlushStmt>> for Stmt {
    fn from(x: P<FlushStmt>) -> Self {
        Self::Flush(x)
    }
}

impl From<P<GrantProxyStmt>> for Stmt {
    fn from(x: P<GrantProxyStmt>) -> Self {
        Self::GrantProxy(x)
    }
}

impl From<P<GrantRoleStmt>> for Stmt {
    fn from(x: P<GrantRoleStmt>) -> Self {
        Self::GrantRole(x)
    }
}

impl From<P<GrantStmt>> for Stmt {
    fn from(x: P<GrantStmt>) -> Self {
        Self::Grant(x)
    }
}

impl From<P<HelpStmt>> for Stmt {
    fn from(x: P<HelpStmt>) -> Self {
        Self::Help(x)
    }
}

impl From<P<ImportIntoActionStmt>> for Stmt {
    fn from(x: P<ImportIntoActionStmt>) -> Self {
        Self::ImportIntoAction(x)
    }
}

impl From<P<ImportIntoStmt>> for Stmt {
    fn from(x: P<ImportIntoStmt>) -> Self {
        Self::ImportInto(x)
    }
}

impl From<P<InsertStmt>> for Stmt {
    fn from(x: P<InsertStmt>) -> Self {
        Self::Insert(x)
    }
}

impl From<P<KillStmt>> for Stmt {
    fn from(x: P<KillStmt>) -> Self {
        Self::Kill(x)
    }
}

impl From<P<LoadDataStmt>> for Stmt {
    fn from(x: P<LoadDataStmt>) -> Self {
        Self::LoadData(x)
    }
}

impl From<P<LoadStatsStmt>> for Stmt {
    fn from(x: P<LoadStatsStmt>) -> Self {
        Self::LoadStats(x)
    }
}

impl From<P<LockStatsStmt>> for Stmt {
    fn from(x: P<LockStatsStmt>) -> Self {
        Self::LockStats(x)
    }
}

impl From<P<LockTablesStmt>> for Stmt {
    fn from(x: P<LockTablesStmt>) -> Self {
        Self::LockTables(x)
    }
}

impl From<P<NonTransactionalDMLStmt>> for Stmt {
    fn from(x: P<NonTransactionalDMLStmt>) -> Self {
        Self::NonTransactionalDML(x)
    }
}

impl From<P<OptimizeTableStmt>> for Stmt {
    fn from(x: P<OptimizeTableStmt>) -> Self {
        Self::OptimizeTable(x)
    }
}

impl From<P<PlanReplayerStmt>> for Stmt {
    fn from(x: P<PlanReplayerStmt>) -> Self {
        Self::PlanReplayer(x)
    }
}

impl From<P<PrepareStmt>> for Stmt {
    fn from(x: P<PrepareStmt>) -> Self {
        Self::Prepare(x)
    }
}

impl From<P<ProcedureBlock>> for Stmt {
    fn from(x: P<ProcedureBlock>) -> Self {
        Self::ProcedureBlock(x)
    }
}

impl From<P<ProcedureCloseCur>> for Stmt {
    fn from(x: P<ProcedureCloseCur>) -> Self {
        Self::ProcedureCloseCur(x)
    }
}

impl From<P<ProcedureElseBlock>> for Stmt {
    fn from(x: P<ProcedureElseBlock>) -> Self {
        Self::ProcedureElseBlock(x)
    }
}

impl From<P<ProcedureElseIfBlock>> for Stmt {
    fn from(x: P<ProcedureElseIfBlock>) -> Self {
        Self::ProcedureElseIfBlock(x)
    }
}

impl From<P<ProcedureErrorCon>> for Stmt {
    fn from(x: P<ProcedureErrorCon>) -> Self {
        Self::ProcedureErrorCon(x)
    }
}

impl From<P<ProcedureErrorState>> for Stmt {
    fn from(x: P<ProcedureErrorState>) -> Self {
        Self::ProcedureErrorState(x)
    }
}

impl From<P<ProcedureErrorVal>> for Stmt {
    fn from(x: P<ProcedureErrorVal>) -> Self {
        Self::ProcedureErrorVal(x)
    }
}

impl From<P<ProcedureFetchInto>> for Stmt {
    fn from(x: P<ProcedureFetchInto>) -> Self {
        Self::ProcedureFetchInto(x)
    }
}

impl From<P<ProcedureIfBlock>> for Stmt {
    fn from(x: P<ProcedureIfBlock>) -> Self {
        Self::ProcedureIfBlock(x)
    }
}

impl From<P<ProcedureIfInfo>> for Stmt {
    fn from(x: P<ProcedureIfInfo>) -> Self {
        Self::ProcedureIfInfo(x)
    }
}

impl From<P<ProcedureInfo>> for Stmt {
    fn from(x: P<ProcedureInfo>) -> Self {
        Self::ProcedureInfo(x)
    }
}

impl From<P<ProcedureJump>> for Stmt {
    fn from(x: P<ProcedureJump>) -> Self {
        Self::ProcedureJump(x)
    }
}

impl From<P<ProcedureLabelBlock>> for Stmt {
    fn from(x: P<ProcedureLabelBlock>) -> Self {
        Self::ProcedureLabelBlock(x)
    }
}

impl From<P<ProcedureLabelLoop>> for Stmt {
    fn from(x: P<ProcedureLabelLoop>) -> Self {
        Self::ProcedureLabelLoop(x)
    }
}

impl From<P<ProcedureOpenCur>> for Stmt {
    fn from(x: P<ProcedureOpenCur>) -> Self {
        Self::ProcedureOpenCur(x)
    }
}

impl From<P<ProcedureRepeatStmt>> for Stmt {
    fn from(x: P<ProcedureRepeatStmt>) -> Self {
        Self::ProcedureRepeat(x)
    }
}

impl From<P<ProcedureWhileStmt>> for Stmt {
    fn from(x: P<ProcedureWhileStmt>) -> Self {
        Self::ProcedureWhile(x)
    }
}

impl From<P<PurgeMaterializedViewLogStmt>> for Stmt {
    fn from(x: P<PurgeMaterializedViewLogStmt>) -> Self {
        Self::PurgeMaterializedViewLog(x)
    }
}

impl From<P<RecommendIndexStmt>> for Stmt {
    fn from(x: P<RecommendIndexStmt>) -> Self {
        Self::RecommendIndex(x)
    }
}

impl From<P<RecoverTableStmt>> for Stmt {
    fn from(x: P<RecoverTableStmt>) -> Self {
        Self::RecoverTable(x)
    }
}

impl From<P<RefreshMaterializedViewStmt>> for Stmt {
    fn from(x: P<RefreshMaterializedViewStmt>) -> Self {
        Self::RefreshMaterializedView(x)
    }
}

impl From<P<RefreshStatsStmt>> for Stmt {
    fn from(x: P<RefreshStatsStmt>) -> Self {
        Self::RefreshStats(x)
    }
}

impl From<P<ReleaseSavepointStmt>> for Stmt {
    fn from(x: P<ReleaseSavepointStmt>) -> Self {
        Self::ReleaseSavepoint(x)
    }
}

impl From<P<RenameTableStmt>> for Stmt {
    fn from(x: P<RenameTableStmt>) -> Self {
        Self::RenameTable(x)
    }
}

impl From<P<RenameUserStmt>> for Stmt {
    fn from(x: P<RenameUserStmt>) -> Self {
        Self::RenameUser(x)
    }
}

impl From<P<RepairAffinityTableGroupStmt>> for Stmt {
    fn from(x: P<RepairAffinityTableGroupStmt>) -> Self {
        Self::RepairAffinityTableGroup(x)
    }
}

impl From<P<RepairTableStmt>> for Stmt {
    fn from(x: P<RepairTableStmt>) -> Self {
        Self::RepairTable(x)
    }
}

impl From<P<RestartStmt>> for Stmt {
    fn from(x: P<RestartStmt>) -> Self {
        Self::Restart(x)
    }
}

impl From<P<RevokeRoleStmt>> for Stmt {
    fn from(x: P<RevokeRoleStmt>) -> Self {
        Self::RevokeRole(x)
    }
}

impl From<P<RevokeStmt>> for Stmt {
    fn from(x: P<RevokeStmt>) -> Self {
        Self::Revoke(x)
    }
}

impl From<P<RollbackStmt>> for Stmt {
    fn from(x: P<RollbackStmt>) -> Self {
        Self::Rollback(x)
    }
}

impl From<P<SavepointStmt>> for Stmt {
    fn from(x: P<SavepointStmt>) -> Self {
        Self::Savepoint(x)
    }
}

impl From<P<SearchCaseStmt>> for Stmt {
    fn from(x: P<SearchCaseStmt>) -> Self {
        Self::SearchCase(x)
    }
}

impl From<P<SearchWhenThenStmt>> for Stmt {
    fn from(x: P<SearchWhenThenStmt>) -> Self {
        Self::SearchWhenThen(x)
    }
}

impl From<P<SelectStmt>> for Stmt {
    fn from(x: P<SelectStmt>) -> Self {
        Self::Select(x)
    }
}

impl From<P<SetBindingStmt>> for Stmt {
    fn from(x: P<SetBindingStmt>) -> Self {
        Self::SetBinding(x)
    }
}

impl From<P<SetConfigStmt>> for Stmt {
    fn from(x: P<SetConfigStmt>) -> Self {
        Self::SetConfig(x)
    }
}

impl From<P<SetDefaultRoleStmt>> for Stmt {
    fn from(x: P<SetDefaultRoleStmt>) -> Self {
        Self::SetDefaultRole(x)
    }
}

impl From<P<SetOprStmt>> for Stmt {
    fn from(x: P<SetOprStmt>) -> Self {
        Self::SetOpr(x)
    }
}

impl From<P<SetPwdStmt>> for Stmt {
    fn from(x: P<SetPwdStmt>) -> Self {
        Self::SetPwd(x)
    }
}

impl From<P<SetResourceGroupStmt>> for Stmt {
    fn from(x: P<SetResourceGroupStmt>) -> Self {
        Self::SetResourceGroup(x)
    }
}

impl From<P<SetRoleStmt>> for Stmt {
    fn from(x: P<SetRoleStmt>) -> Self {
        Self::SetRole(x)
    }
}

impl From<P<SetSessionStatesStmt>> for Stmt {
    fn from(x: P<SetSessionStatesStmt>) -> Self {
        Self::SetSessionStates(x)
    }
}

impl From<P<SetStmt>> for Stmt {
    fn from(x: P<SetStmt>) -> Self {
        Self::Set(x)
    }
}

impl From<P<ShowStmt>> for Stmt {
    fn from(x: P<ShowStmt>) -> Self {
        Self::Show(x)
    }
}

impl From<P<ShutdownStmt>> for Stmt {
    fn from(x: P<ShutdownStmt>) -> Self {
        Self::Shutdown(x)
    }
}

impl From<P<SimpleCaseStmt>> for Stmt {
    fn from(x: P<SimpleCaseStmt>) -> Self {
        Self::SimpleCase(x)
    }
}

impl From<P<SimpleWhenThenStmt>> for Stmt {
    fn from(x: P<SimpleWhenThenStmt>) -> Self {
        Self::SimpleWhenThen(x)
    }
}

impl From<P<SplitRegionStmt>> for Stmt {
    fn from(x: P<SplitRegionStmt>) -> Self {
        Self::SplitRegion(x)
    }
}

impl From<P<TraceStmt>> for Stmt {
    fn from(x: P<TraceStmt>) -> Self {
        Self::Trace(x)
    }
}

impl From<P<TrafficStmt>> for Stmt {
    fn from(x: P<TrafficStmt>) -> Self {
        Self::Traffic(x)
    }
}

impl From<P<TruncateTableStmt>> for Stmt {
    fn from(x: P<TruncateTableStmt>) -> Self {
        Self::TruncateTable(x)
    }
}

impl From<P<UnlockStatsStmt>> for Stmt {
    fn from(x: P<UnlockStatsStmt>) -> Self {
        Self::UnlockStats(x)
    }
}

impl From<P<UnlockTablesStmt>> for Stmt {
    fn from(x: P<UnlockTablesStmt>) -> Self {
        Self::UnlockTables(x)
    }
}

impl From<P<UpdateStmt>> for Stmt {
    fn from(x: P<UpdateStmt>) -> Self {
        Self::Update(x)
    }
}

impl From<P<UseStmt>> for Stmt {
    fn from(x: P<UseStmt>) -> Self {
        Self::Use(x)
    }
}

impl From<ErrNode> for Stmt {
    fn from(x: ErrNode) -> Self {
        match x {
            ErrNode::ProcedureErrorCon(x) => Self::ProcedureErrorCon(x),
            ErrNode::ProcedureErrorState(x) => Self::ProcedureErrorState(x),
            ErrNode::ProcedureErrorVal(x) => Self::ProcedureErrorVal(x),
        }
    }
}

impl TryFrom<SetOprNode> for Stmt {
    type Error = SetOprNode;
    fn try_from(x: SetOprNode) -> Result<Self, SetOprNode> {
        match x {
            SetOprNode::Select(x) => Ok(Self::Select(x)),
            SetOprNode::SetOpr(x) => Ok(Self::SetOpr(x)),
            x => Err(x),
        }
    }
}

impl TryFrom<ResultSet> for Stmt {
    type Error = ResultSet;
    fn try_from(x: ResultSet) -> Result<Self, ResultSet> {
        match x {
            ResultSet::Select(x) => Ok(Self::Select(x)),
            ResultSet::SetOpr(x) => Ok(Self::SetOpr(x)),
            x => Err(x),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtTexter {}

impl Expr {
    /// Where the expression begins in the text.
    pub fn pos(&self) -> u32 {
        match self {
            Self::AggregateFunc(x) => x.pos,
            Self::Between(x) => x.pos,
            Self::BinaryOperation(x) => x.pos,
            Self::Case(x) => x.pos,
            Self::ColumnName(x) => x.pos,
            Self::CompareSubquery(x) => x.pos,
            Self::Default(x) => x.pos,
            Self::ExistsSubquery(x) => x.pos,
            Self::FTSQueryField(x) => x.pos,
            Self::FuncCall(x) => x.pos,
            Self::FuncCast(x) => x.pos,
            Self::GetFormatSelector(x) => x.pos,
            Self::IsNull(x) => x.pos,
            Self::IsTruth(x) => x.pos,
            Self::JSONSumCrc32(x) => x.pos,
            Self::MatchAgainst(x) => x.pos,
            Self::MaxValue(x) => x.pos,
            Self::Parentheses(x) => x.pos,
            Self::PatternIn(x) => x.pos,
            Self::PatternLikeOrIlike(x) => x.pos,
            Self::PatternRegexp(x) => x.pos,
            Self::Position(x) => x.pos,
            Self::Row(x) => x.pos,
            Self::SetCollation(x) => x.pos,
            Self::Subquery(x) => x.pos,
            Self::TableName(x) => x.pos,
            Self::TimeUnit(x) => x.pos,
            Self::TrimDirection(x) => x.pos,
            Self::UnaryOperation(x) => x.pos,
            Self::Values(x) => x.pos,
            Self::Variable(x) => x.pos,
            Self::WindowFunc(x) => x.pos,
            Self::ParamMarker(x) => x.pos,
            Self::Value(x) => x.pos,
        }
    }

    pub fn set_pos(&mut self, pos: u32) {
        match self {
            Self::AggregateFunc(x) => x.pos = pos,
            Self::Between(x) => x.pos = pos,
            Self::BinaryOperation(x) => x.pos = pos,
            Self::Case(x) => x.pos = pos,
            Self::ColumnName(x) => x.pos = pos,
            Self::CompareSubquery(x) => x.pos = pos,
            Self::Default(x) => x.pos = pos,
            Self::ExistsSubquery(x) => x.pos = pos,
            Self::FTSQueryField(x) => x.pos = pos,
            Self::FuncCall(x) => x.pos = pos,
            Self::FuncCast(x) => x.pos = pos,
            Self::GetFormatSelector(x) => x.pos = pos,
            Self::IsNull(x) => x.pos = pos,
            Self::IsTruth(x) => x.pos = pos,
            Self::JSONSumCrc32(x) => x.pos = pos,
            Self::MatchAgainst(x) => x.pos = pos,
            Self::MaxValue(x) => x.pos = pos,
            Self::Parentheses(x) => x.pos = pos,
            Self::PatternIn(x) => x.pos = pos,
            Self::PatternLikeOrIlike(x) => x.pos = pos,
            Self::PatternRegexp(x) => x.pos = pos,
            Self::Position(x) => x.pos = pos,
            Self::Row(x) => x.pos = pos,
            Self::SetCollation(x) => x.pos = pos,
            Self::Subquery(x) => x.pos = pos,
            Self::TableName(x) => x.pos = pos,
            Self::TimeUnit(x) => x.pos = pos,
            Self::TrimDirection(x) => x.pos = pos,
            Self::UnaryOperation(x) => x.pos = pos,
            Self::Values(x) => x.pos = pos,
            Self::Variable(x) => x.pos = pos,
            Self::WindowFunc(x) => x.pos = pos,
            Self::ParamMarker(x) => x.pos = pos,
            Self::Value(x) => x.pos = pos,
        }
    }
}

impl Stmt {
    /// The text of the statement.
    pub fn text(&self) -> Option<&Text> {
        match self {
            Self::AddQueryWatch(x) => Some(&x.text),
            Self::Admin(x) => Some(&x.text),
            Self::AlterDatabase(x) => Some(&x.text),
            Self::AlterInstance(x) => Some(&x.text),
            Self::AlterMaterializedViewLog(x) => Some(&x.text),
            Self::AlterMaterializedView(x) => Some(&x.text),
            Self::AlterPlacementPolicy(x) => Some(&x.text),
            Self::AlterRange(x) => Some(&x.text),
            Self::AlterResourceGroup(x) => Some(&x.text),
            Self::AlterSequence(x) => Some(&x.text),
            Self::AlterTable(x) => Some(&x.text),
            Self::AlterUser(x) => Some(&x.text),
            Self::AnalyzeTable(x) => Some(&x.text),
            Self::BRIE(x) => Some(&x.text),
            Self::Begin(x) => Some(&x.text),
            Self::Binlog(x) => Some(&x.text),
            Self::CalibrateResource(x) => Some(&x.text),
            Self::Call(x) => Some(&x.text),
            Self::CancelDistributionJob(x) => Some(&x.text),
            Self::CancelMaterializedViewJob(x) => Some(&x.text),
            Self::CleanupTableLock(x) => Some(&x.text),
            Self::Commit(x) => Some(&x.text),
            Self::CompactTable(x) => Some(&x.text),
            Self::CompareMaterializedView(x) => Some(&x.text),
            Self::CreateAffinityTableGroup(x) => Some(&x.text),
            Self::CreateBinding(x) => Some(&x.text),
            Self::CreateDatabase(x) => Some(&x.text),
            Self::CreateIndex(x) => Some(&x.text),
            Self::CreateMaskingPolicy(x) => Some(&x.text),
            Self::CreateMaterializedViewLog(x) => Some(&x.text),
            Self::CreateMaterializedView(x) => Some(&x.text),
            Self::CreatePlacementPolicy(x) => Some(&x.text),
            Self::CreateResourceGroup(x) => Some(&x.text),
            Self::CreateSequence(x) => Some(&x.text),
            Self::CreateStatistics(x) => Some(&x.text),
            Self::CreateTable(x) => Some(&x.text),
            Self::CreateUser(x) => Some(&x.text),
            Self::CreateView(x) => Some(&x.text),
            Self::Deallocate(x) => Some(&x.text),
            Self::Delete(x) => Some(&x.text),
            Self::DistributeTable(x) => Some(&x.text),
            Self::Do(x) => Some(&x.text),
            Self::DropAffinityTableGroup(x) => Some(&x.text),
            Self::DropBinding(x) => Some(&x.text),
            Self::DropDatabase(x) => Some(&x.text),
            Self::DropIndex(x) => Some(&x.text),
            Self::DropMaterializedViewLog(x) => Some(&x.text),
            Self::DropMaterializedView(x) => Some(&x.text),
            Self::DropPlacementPolicy(x) => Some(&x.text),
            Self::DropProcedure(x) => Some(&x.text),
            Self::DropQueryWatch(x) => Some(&x.text),
            Self::DropResourceGroup(x) => Some(&x.text),
            Self::DropSequence(x) => Some(&x.text),
            Self::DropStatistics(x) => Some(&x.text),
            Self::DropStats(x) => Some(&x.text),
            Self::DropTable(x) => Some(&x.text),
            Self::DropUser(x) => Some(&x.text),
            Self::Execute(x) => Some(&x.text),
            Self::ExplainFor(x) => Some(&x.text),
            Self::Explain(x) => Some(&x.text),
            Self::FlashBackDatabase(x) => Some(&x.text),
            Self::FlashBackTable(x) => Some(&x.text),
            Self::FlashBackToTimestamp(x) => Some(&x.text),
            Self::Flush(x) => Some(&x.text),
            Self::GrantProxy(x) => Some(&x.text),
            Self::GrantRole(x) => Some(&x.text),
            Self::Grant(x) => Some(&x.text),
            Self::Help(x) => Some(&x.text),
            Self::ImportIntoAction(x) => Some(&x.text),
            Self::ImportInto(x) => Some(&x.text),
            Self::Insert(x) => Some(&x.text),
            Self::Kill(x) => Some(&x.text),
            Self::LoadData(x) => Some(&x.text),
            Self::LoadStats(x) => Some(&x.text),
            Self::LockStats(x) => Some(&x.text),
            Self::LockTables(x) => Some(&x.text),
            Self::NonTransactionalDML(x) => Some(&x.text),
            Self::OptimizeTable(x) => Some(&x.text),
            Self::PlanReplayer(x) => Some(&x.text),
            Self::Prepare(x) => Some(&x.text),
            Self::ProcedureBlock(x) => Some(&x.text),
            Self::ProcedureCloseCur(x) => Some(&x.text),
            Self::ProcedureElseBlock(x) => Some(&x.text),
            Self::ProcedureElseIfBlock(x) => Some(&x.text),
            Self::ProcedureErrorCon(x) => Some(&x.text),
            Self::ProcedureErrorState(x) => Some(&x.text),
            Self::ProcedureErrorVal(x) => Some(&x.text),
            Self::ProcedureFetchInto(x) => Some(&x.text),
            Self::ProcedureIfBlock(x) => Some(&x.text),
            Self::ProcedureIfInfo(x) => Some(&x.text),
            Self::ProcedureInfo(x) => Some(&x.text),
            Self::ProcedureJump(x) => Some(&x.text),
            Self::ProcedureLabelBlock(x) => Some(&x.text),
            Self::ProcedureLabelLoop(x) => Some(&x.text),
            Self::ProcedureOpenCur(x) => Some(&x.text),
            Self::ProcedureRepeat(x) => Some(&x.text),
            Self::ProcedureWhile(x) => Some(&x.text),
            Self::PurgeMaterializedViewLog(x) => Some(&x.text),
            Self::RecommendIndex(x) => Some(&x.text),
            Self::RecoverTable(x) => Some(&x.text),
            Self::RefreshMaterializedView(x) => Some(&x.text),
            Self::RefreshStats(x) => Some(&x.text),
            Self::ReleaseSavepoint(x) => Some(&x.text),
            Self::RenameTable(x) => Some(&x.text),
            Self::RenameUser(x) => Some(&x.text),
            Self::RepairAffinityTableGroup(x) => Some(&x.text),
            Self::RepairTable(x) => Some(&x.text),
            Self::Restart(x) => Some(&x.text),
            Self::RevokeRole(x) => Some(&x.text),
            Self::Revoke(x) => Some(&x.text),
            Self::Rollback(x) => Some(&x.text),
            Self::Savepoint(x) => Some(&x.text),
            Self::SearchCase(x) => Some(&x.text),
            Self::SearchWhenThen(x) => Some(&x.text),
            Self::Select(x) => Some(&x.text),
            Self::SetBinding(x) => Some(&x.text),
            Self::SetConfig(x) => Some(&x.text),
            Self::SetDefaultRole(x) => Some(&x.text),
            Self::SetOpr(x) => Some(&x.text),
            Self::SetPwd(x) => Some(&x.text),
            Self::SetResourceGroup(x) => Some(&x.text),
            Self::SetRole(x) => Some(&x.text),
            Self::SetSessionStates(x) => Some(&x.text),
            Self::Set(x) => Some(&x.text),
            Self::Show(x) => Some(&x.text),
            Self::Shutdown(x) => Some(&x.text),
            Self::SimpleCase(x) => Some(&x.text),
            Self::SimpleWhenThen(x) => Some(&x.text),
            Self::SplitRegion(x) => Some(&x.text),
            Self::Trace(x) => Some(&x.text),
            Self::Traffic(x) => Some(&x.text),
            Self::TruncateTable(x) => Some(&x.text),
            Self::UnlockStats(x) => Some(&x.text),
            Self::UnlockTables(x) => Some(&x.text),
            Self::Update(x) => Some(&x.text),
            Self::Use(x) => Some(&x.text),
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut Text> {
        match self {
            Self::AddQueryWatch(x) => Some(&mut x.text),
            Self::Admin(x) => Some(&mut x.text),
            Self::AlterDatabase(x) => Some(&mut x.text),
            Self::AlterInstance(x) => Some(&mut x.text),
            Self::AlterMaterializedViewLog(x) => Some(&mut x.text),
            Self::AlterMaterializedView(x) => Some(&mut x.text),
            Self::AlterPlacementPolicy(x) => Some(&mut x.text),
            Self::AlterRange(x) => Some(&mut x.text),
            Self::AlterResourceGroup(x) => Some(&mut x.text),
            Self::AlterSequence(x) => Some(&mut x.text),
            Self::AlterTable(x) => Some(&mut x.text),
            Self::AlterUser(x) => Some(&mut x.text),
            Self::AnalyzeTable(x) => Some(&mut x.text),
            Self::BRIE(x) => Some(&mut x.text),
            Self::Begin(x) => Some(&mut x.text),
            Self::Binlog(x) => Some(&mut x.text),
            Self::CalibrateResource(x) => Some(&mut x.text),
            Self::Call(x) => Some(&mut x.text),
            Self::CancelDistributionJob(x) => Some(&mut x.text),
            Self::CancelMaterializedViewJob(x) => Some(&mut x.text),
            Self::CleanupTableLock(x) => Some(&mut x.text),
            Self::Commit(x) => Some(&mut x.text),
            Self::CompactTable(x) => Some(&mut x.text),
            Self::CompareMaterializedView(x) => Some(&mut x.text),
            Self::CreateAffinityTableGroup(x) => Some(&mut x.text),
            Self::CreateBinding(x) => Some(&mut x.text),
            Self::CreateDatabase(x) => Some(&mut x.text),
            Self::CreateIndex(x) => Some(&mut x.text),
            Self::CreateMaskingPolicy(x) => Some(&mut x.text),
            Self::CreateMaterializedViewLog(x) => Some(&mut x.text),
            Self::CreateMaterializedView(x) => Some(&mut x.text),
            Self::CreatePlacementPolicy(x) => Some(&mut x.text),
            Self::CreateResourceGroup(x) => Some(&mut x.text),
            Self::CreateSequence(x) => Some(&mut x.text),
            Self::CreateStatistics(x) => Some(&mut x.text),
            Self::CreateTable(x) => Some(&mut x.text),
            Self::CreateUser(x) => Some(&mut x.text),
            Self::CreateView(x) => Some(&mut x.text),
            Self::Deallocate(x) => Some(&mut x.text),
            Self::Delete(x) => Some(&mut x.text),
            Self::DistributeTable(x) => Some(&mut x.text),
            Self::Do(x) => Some(&mut x.text),
            Self::DropAffinityTableGroup(x) => Some(&mut x.text),
            Self::DropBinding(x) => Some(&mut x.text),
            Self::DropDatabase(x) => Some(&mut x.text),
            Self::DropIndex(x) => Some(&mut x.text),
            Self::DropMaterializedViewLog(x) => Some(&mut x.text),
            Self::DropMaterializedView(x) => Some(&mut x.text),
            Self::DropPlacementPolicy(x) => Some(&mut x.text),
            Self::DropProcedure(x) => Some(&mut x.text),
            Self::DropQueryWatch(x) => Some(&mut x.text),
            Self::DropResourceGroup(x) => Some(&mut x.text),
            Self::DropSequence(x) => Some(&mut x.text),
            Self::DropStatistics(x) => Some(&mut x.text),
            Self::DropStats(x) => Some(&mut x.text),
            Self::DropTable(x) => Some(&mut x.text),
            Self::DropUser(x) => Some(&mut x.text),
            Self::Execute(x) => Some(&mut x.text),
            Self::ExplainFor(x) => Some(&mut x.text),
            Self::Explain(x) => Some(&mut x.text),
            Self::FlashBackDatabase(x) => Some(&mut x.text),
            Self::FlashBackTable(x) => Some(&mut x.text),
            Self::FlashBackToTimestamp(x) => Some(&mut x.text),
            Self::Flush(x) => Some(&mut x.text),
            Self::GrantProxy(x) => Some(&mut x.text),
            Self::GrantRole(x) => Some(&mut x.text),
            Self::Grant(x) => Some(&mut x.text),
            Self::Help(x) => Some(&mut x.text),
            Self::ImportIntoAction(x) => Some(&mut x.text),
            Self::ImportInto(x) => Some(&mut x.text),
            Self::Insert(x) => Some(&mut x.text),
            Self::Kill(x) => Some(&mut x.text),
            Self::LoadData(x) => Some(&mut x.text),
            Self::LoadStats(x) => Some(&mut x.text),
            Self::LockStats(x) => Some(&mut x.text),
            Self::LockTables(x) => Some(&mut x.text),
            Self::NonTransactionalDML(x) => Some(&mut x.text),
            Self::OptimizeTable(x) => Some(&mut x.text),
            Self::PlanReplayer(x) => Some(&mut x.text),
            Self::Prepare(x) => Some(&mut x.text),
            Self::ProcedureBlock(x) => Some(&mut x.text),
            Self::ProcedureCloseCur(x) => Some(&mut x.text),
            Self::ProcedureElseBlock(x) => Some(&mut x.text),
            Self::ProcedureElseIfBlock(x) => Some(&mut x.text),
            Self::ProcedureErrorCon(x) => Some(&mut x.text),
            Self::ProcedureErrorState(x) => Some(&mut x.text),
            Self::ProcedureErrorVal(x) => Some(&mut x.text),
            Self::ProcedureFetchInto(x) => Some(&mut x.text),
            Self::ProcedureIfBlock(x) => Some(&mut x.text),
            Self::ProcedureIfInfo(x) => Some(&mut x.text),
            Self::ProcedureInfo(x) => Some(&mut x.text),
            Self::ProcedureJump(x) => Some(&mut x.text),
            Self::ProcedureLabelBlock(x) => Some(&mut x.text),
            Self::ProcedureLabelLoop(x) => Some(&mut x.text),
            Self::ProcedureOpenCur(x) => Some(&mut x.text),
            Self::ProcedureRepeat(x) => Some(&mut x.text),
            Self::ProcedureWhile(x) => Some(&mut x.text),
            Self::PurgeMaterializedViewLog(x) => Some(&mut x.text),
            Self::RecommendIndex(x) => Some(&mut x.text),
            Self::RecoverTable(x) => Some(&mut x.text),
            Self::RefreshMaterializedView(x) => Some(&mut x.text),
            Self::RefreshStats(x) => Some(&mut x.text),
            Self::ReleaseSavepoint(x) => Some(&mut x.text),
            Self::RenameTable(x) => Some(&mut x.text),
            Self::RenameUser(x) => Some(&mut x.text),
            Self::RepairAffinityTableGroup(x) => Some(&mut x.text),
            Self::RepairTable(x) => Some(&mut x.text),
            Self::Restart(x) => Some(&mut x.text),
            Self::RevokeRole(x) => Some(&mut x.text),
            Self::Revoke(x) => Some(&mut x.text),
            Self::Rollback(x) => Some(&mut x.text),
            Self::Savepoint(x) => Some(&mut x.text),
            Self::SearchCase(x) => Some(&mut x.text),
            Self::SearchWhenThen(x) => Some(&mut x.text),
            Self::Select(x) => Some(&mut x.text),
            Self::SetBinding(x) => Some(&mut x.text),
            Self::SetConfig(x) => Some(&mut x.text),
            Self::SetDefaultRole(x) => Some(&mut x.text),
            Self::SetOpr(x) => Some(&mut x.text),
            Self::SetPwd(x) => Some(&mut x.text),
            Self::SetResourceGroup(x) => Some(&mut x.text),
            Self::SetRole(x) => Some(&mut x.text),
            Self::SetSessionStates(x) => Some(&mut x.text),
            Self::Set(x) => Some(&mut x.text),
            Self::Show(x) => Some(&mut x.text),
            Self::Shutdown(x) => Some(&mut x.text),
            Self::SimpleCase(x) => Some(&mut x.text),
            Self::SimpleWhenThen(x) => Some(&mut x.text),
            Self::SplitRegion(x) => Some(&mut x.text),
            Self::Trace(x) => Some(&mut x.text),
            Self::Traffic(x) => Some(&mut x.text),
            Self::TruncateTable(x) => Some(&mut x.text),
            Self::UnlockStats(x) => Some(&mut x.text),
            Self::UnlockTables(x) => Some(&mut x.text),
            Self::Update(x) => Some(&mut x.text),
            Self::Use(x) => Some(&mut x.text),
        }
    }
}

impl ResultSet {
    /// The text of the statement.
    pub fn text(&self) -> Option<&Text> {
        match self {
            Self::Select(x) => Some(&x.text),
            Self::SetOpr(x) => Some(&x.text),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut Text> {
        match self {
            Self::Select(x) => Some(&mut x.text),
            Self::SetOpr(x) => Some(&mut x.text),
            _ => None,
        }
    }
}

/// AdminStmtType is the type for admin statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AdminStmtType {
    ShowDDL = 1,
    CheckTable = 2,
    ShowDDLJobs = 3,
    CancelDDLJobs = 4,
    PauseDDLJobs = 5,
    ResumeDDLJobs = 6,
    CheckIndex = 7,
    RecoverIndex = 8,
    CleanupIndex = 9,
    CheckIndexRange = 10,
    ShowDDLJobQueries = 11,
    ShowDDLJobQueriesWithRange = 12,
    ChecksumTable = 13,
    ShowSlow = 14,
    ShowNextRowID = 15,
    ReloadExprPushdownBlacklist = 16,
    ReloadOptRuleBlacklist = 17,
    PluginDisable = 18,
    PluginEnable = 19,
    FlushBindings = 20,
    CaptureBindings = 21,
    EvolveBindings = 22,
    ReloadBindings = 23,
    ReloadStatistics = 24,
    FlushPlanCache = 25,
    SetBDRRole = 26,
    ShowBDRRole = 27,
    UnsetBDRRole = 28,
    AlterDDLJob = 29,
    WorkloadRepoCreate = 30,
    ReloadClusterBindings = 31,
    AdminTpCount = 32,
    /// Not given.
    #[default]
    Unset = 0,
}

/// AlgorithmType is the algorithm of the DDL operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AlgorithmType {
    #[default]
    Default = 0,
    Copy = 1,
    Inplace = 2,
    Instant = 3,
}

/// AlterMaterializedViewActionType is the type of ALTER MATERIALIZED VIEW action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AlterMaterializedViewActionType {
    #[default]
    Comment = 0,
    Refresh = 1,
    Attributes = 2,
}

/// AlterMaterializedViewLogActionType is the type of ALTER MATERIALIZED VIEW LOG action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AlterMaterializedViewLogActionType {
    #[default]
    Purge = 0,
    AddColumn = 1,
}

/// AlterTableType is the type for AlterTableSpec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AlterTableType {
    Option = 1,
    AddColumns = 2,
    AddConstraint = 3,
    DropColumn = 4,
    DropPrimaryKey = 5,
    DropIndex = 6,
    DropForeignKey = 7,
    ModifyColumn = 8,
    ChangeColumn = 9,
    RenameColumn = 10,
    RenameTable = 11,
    AlterColumn = 12,
    Lock = 13,
    Writeable = 14,
    Algorithm = 15,
    RenameIndex = 16,
    Force = 17,
    AddPartitions = 18,
    __DEPRECATED_AlterTableAlterPartition = 19,
    PartitionAttributes = 20,
    PartitionOptions = 21,
    CoalescePartitions = 22,
    DropPartition = 23,
    TruncatePartition = 24,
    Partition = 25,
    EnableKeys = 26,
    DisableKeys = 27,
    RemovePartitioning = 28,
    WithValidation = 29,
    WithoutValidation = 30,
    SecondaryLoad = 31,
    SecondaryUnload = 32,
    RebuildPartition = 33,
    ReorganizePartition = 34,
    CheckPartitions = 35,
    ExchangePartition = 36,
    OptimizePartition = 37,
    RepairPartition = 38,
    ImportPartitionTablespace = 39,
    DiscardPartitionTablespace = 40,
    AlterCheck = 41,
    DropCheck = 42,
    ImportTablespace = 43,
    DiscardTablespace = 44,
    IndexInvisible = 45,
    OrderByColumns = 46,
    SetTiFlashReplica = 47,
    __DEPRECATED_AlterTablePlacement = 48,
    AddStatistics = 49,
    DropStatistics = 50,
    Attributes = 51,
    Cache = 52,
    NoCache = 53,
    StatsOptions = 54,
    DropFirstPartition = 55,
    AddLastPartition = 56,
    ReorganizeLastPartition = 57,
    ReorganizeFirstPartition = 58,
    RemoveTTL = 59,
    SplitIndex = 60,
    AddMaskingPolicy = 61,
    EnableMaskingPolicy = 62,
    DisableMaskingPolicy = 63,
    DropMaskingPolicy = 64,
    ModifyMaskingPolicyExpression = 65,
    ModifyMaskingPolicyRestrictOn = 66,
    AffinityPolicy = 67,
    PartitionAffinityPolicy = 68,
    /// Not given.
    #[default]
    Unset = 0,
}

/// AnalyzeOptType is the type for analyze options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AnalyzeOptionType {
    #[default]
    NumBuckets = 0,
    NumTopN = 1,
    CMSketchDepth = 2,
    CMSketchWidth = 3,
    NumSamples = 4,
    SampleRate = 5,
    NDVRate = 6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum AuthTokenOrTLSOptionType {
    #[default]
    TlsNone = 0,
    Ssl = 1,
    X509 = 2,
    Cipher = 3,
    Issuer = 4,
    Subject = 5,
    SAN = 6,
    TokenIssuer = 7,
}

/// BDRRole represents the role of the cluster in BDR mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum BDRRole {
    Primary,
    Secondary,
    #[default]
    None,
}

impl BDRRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::None => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BRIEKind {
    #[default]
    Backup = 0,
    CancelJob = 1,
    StreamStart = 2,
    StreamMetaData = 3,
    StreamStatus = 4,
    StreamPause = 5,
    StreamResume = 6,
    StreamStop = 7,
    StreamPurge = 8,
    Restore = 9,
    RestorePIT = 10,
    ShowJob = 11,
    ShowQuery = 12,
    ShowBackupMeta = 13,
    BrieKindCount = 14,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BRIEOptionLevel {
    #[default]
    Off = 0,
    Required = 1,
    Optional = 2,
}

impl BRIEOptionLevel {
    #[allow(dead_code)]
    pub(crate) fn from_number(n: i64) -> Self {
        match n {
            0 => Self::Off,
            1 => Self::Required,
            2 => Self::Optional,
            _ => Self::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BRIEOptionType {
    RateLimit = 16,
    Concurrency = 17,
    Checksum = 18,
    SendCreds = 19,
    Checkpoint = 20,
    StartTS = 21,
    UntilTS = 22,
    ChecksumConcurrency = 23,
    EncryptionMethod = 24,
    EncryptionKeyFile = 25,
    BackupTimeAgo = 26,
    BackupTS = 27,
    BackupTSO = 28,
    LastBackupTS = 29,
    LastBackupTSO = 30,
    GCTTL = 31,
    CompressionLevel = 32,
    Compression = 33,
    IgnoreStats = 34,
    LoadStats = 35,
    Online = 36,
    FullBackupStorage = 37,
    RestoredTS = 38,
    WaitTiflashReady = 39,
    WithSysTable = 40,
    Analyze = 41,
    Backend = 42,
    OnDuplicate = 43,
    SkipSchemaFiles = 44,
    StrictFormat = 45,
    TiKVImporter = 46,
    Resume = 47,
    CSVBackslashEscape = 48,
    CSVDelimiter = 49,
    CSVHeader = 50,
    CSVNotNull = 51,
    CSVNull = 52,
    CSVSeparator = 53,
    CSVTrimLastSeparators = 54,
    /// Not given.
    #[default]
    Unset = 0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BackgroundOptionType {
    #[default]
    None = 0,
    TaskNames = 1,
    UtilizationLimit = 2,
}

/// BindingStatusType defines the status type for the binding
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BindingStatusType {
    #[default]
    Enabled = 0,
    Disabled = 1,
}

/// FrameType is the type of window function frame bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BoundType {
    #[default]
    Following = 0,
    Preceding = 1,
    CurrentRow = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum BurstableType {
    #[default]
    Disable = 0,
    Moderated = 1,
    Unlimited = 2,
}

/// CalibrateResourceType is the type for CalibrateResource statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum CalibrateResourceType {
    #[default]
    WorkloadNone = 0,
    TPCC = 1,
    OLTPREADWRITE = 2,
    OLTPREADONLY = 3,
    OLTPWRITEONLY = 4,
    TPCH10 = 5,
}

/// CancelMaterializedViewJobType identifies the materialized-view job targeted by CANCEL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum CancelMaterializedViewJobType {
    LogPurge = 1,
    Refresh = 2,
    /// Not given.
    #[default]
    Unset = 0,
}

/// CastFunctionType is the type for cast function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum CastFunctionType {
    Function = 1,
    ConvertFunction = 2,
    BinaryOperator = 3,
    /// Not given.
    #[default]
    Unset = 0,
}

/// ColumnChoice is the type of the column choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ColumnChoice {
    #[default]
    DefaultChoice = 0,
    AllColumns = 1,
    PredicateColumns = 2,
    ColumnList = 3,
}

/// ColumnOptionType is the type for ColumnOption.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ColumnOptionType {
    #[default]
    NoOption = 0,
    PrimaryKey = 1,
    NotNull = 2,
    AutoIncrement = 3,
    DefaultValue = 4,
    UniqKey = 5,
    Null = 6,
    OnUpdate = 7,
    Fulltext = 8,
    Comment = 9,
    Generated = 10,
    Reference = 11,
    Collate = 12,
    Check = 13,
    ColumnFormat = 14,
    Storage = 15,
    AutoRandom = 16,
    SecondaryEngineAttribute = 17,
    MariaDBRowStart = 18,
    MariaDBRowEnd = 19,
    SRID = 20,
}

/// ColumnPositionType is the type for ColumnPosition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ColumnPositionType {
    #[default]
    None = 0,
    First = 1,
    After = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum CompactReplicaKind {
    All,
    TiFlash,
    TiKV,
    /// Not given.
    #[default]
    Unset,
}

impl CompactReplicaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::TiFlash => "TIFLASH",
            Self::TiKV => "TIKV",
            Self::Unset => "",
        }
    }
}

/// CompletionType defines completion_type used in COMMIT and ROLLBACK statements
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum CompletionType {
    #[default]
    Default = 0,
    Chain = 1,
    Release = 2,
}

/// ConstraintType is the type for Constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ConstraintType {
    #[default]
    NoConstraint = 0,
    PrimaryKey = 1,
    Key = 2,
    Index = 3,
    Uniq = 4,
    UniqKey = 5,
    UniqIndex = 6,
    ForeignKey = 7,
    Fulltext = 8,
    Check = 9,
    Vector = 10,
    Columnar = 11,
    Spatial = 12,
}

/// DatabaseOptionType is the type for database options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i64)]
pub enum DatabaseOptionType {
    #[default]
    None = 0,
    Charset = 1,
    Collate = 2,
    Encryption = 3,
    SetTiFlashReplica = 4,
    ReadOnly = 5,
    PlacementPolicy = 12300,
}

impl DatabaseOptionType {
    #[allow(dead_code)]
    pub(crate) fn from_number(n: i64) -> Self {
        match n {
            0 => Self::None,
            1 => Self::Charset,
            12300 => Self::PlacementPolicy,
            2 => Self::Collate,
            3 => Self::Encryption,
            4 => Self::SetTiFlashReplica,
            5 => Self::ReadOnly,
            _ => Self::default(),
        }
    }
}

/// DualPasswordOptionType identifies the per-UserSpec MySQL 8.0 dual-password
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum DualPasswordOptionType {
    RetainCurrent = 1,
    DiscardOld = 2,
    /// Not given.
    #[default]
    Unset = 0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum DynamicCalibrateType {
    #[default]
    StartTime = 0,
    EndTime = 1,
    Duration = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum FileLocRefTp {
    #[default]
    ServerOrRemote = 0,
    Client = 1,
}

/// FlushStmtType is the type for FLUSH statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum FlushStmtType {
    #[default]
    None = 0,
    Tables = 1,
    Privileges = 2,
    Status = 3,
    TiDBPlugin = 4,
    Hosts = 5,
    Logs = 6,
    ClientErrorsSummary = 7,
    StatsDelta = 8,
}

/// FrameType is the type of window function frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum FrameType {
    #[default]
    Rows = 0,
    Ranges = 1,
    Groups = 2,
}

/// FullTextParserType is the tokenizer kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum FullTextParserType {
    Invalid,
    StandardV1,
    MultilingualV1,
    NgramV1,
    ExactV1,
    PathHierarchyV1,
    /// Not given.
    #[default]
    Unset,
}

impl FullTextParserType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Invalid => "INVALID",
            Self::StandardV1 => "STANDARD_V1",
            Self::MultilingualV1 => "MULTILINGUAL_V1",
            Self::NgramV1 => "NGRAM_V1",
            Self::ExactV1 => "EXACT_VALUE_V1",
            Self::PathHierarchyV1 => "PATH_HIERARCHY_V1",
            Self::Unset => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FulltextSearchModifier(pub u64);

impl FulltextSearchModifier {}

impl std::ops::BitOr for FulltextSearchModifier {
    type Output = Self;
    fn bitor(self, x: Self) -> Self {
        Self(self.0 | x.0)
    }
}

impl std::ops::BitAnd for FulltextSearchModifier {
    type Output = Self;
    fn bitand(self, x: Self) -> Self {
        Self(self.0 & x.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum FuncCallExprType {
    #[default]
    Keyword = 0,
    Generic = 1,
}

/// GeometryType is the subtype of a TypeGeometry field, the kind of geometry a column
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum GeometryType {
    #[default]
    Geometry = 0,
    Point = 1,
    LineString = 2,
    Polygon = 3,
    MultiPoint = 4,
    MultiLineString = 5,
    MultiPolygon = 6,
    GeometryCollection = 7,
}

impl GeometryType {
    #[allow(dead_code)]
    pub(crate) fn from_number(n: i64) -> Self {
        match n {
            0 => Self::Geometry,
            1 => Self::Point,
            2 => Self::LineString,
            3 => Self::Polygon,
            4 => Self::MultiPoint,
            5 => Self::MultiLineString,
            6 => Self::MultiPolygon,
            7 => Self::GeometryCollection,
            _ => Self::default(),
        }
    }
}

/// GetFormatSelectorType is the type for the first argument of GET_FORMAT() function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum GetFormatSelectorType {
    Date = 1,
    Time = 2,
    Datetime = 3,
    /// Not given.
    #[default]
    Unset = 0,
}

/// GrantLevelType is the type for grant level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum GrantLevelType {
    None = 1,
    Global = 2,
    DB = 3,
    Table = 4,
    /// Not given.
    #[default]
    Unset = 0,
}

/// HistogramOperationType is the type for histogram operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum HistogramOperationType {
    #[default]
    Nop = 0,
    Update = 1,
    Drop = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum ImportIntoActionTp {
    ImportIntoCancel,
    /// Not given.
    #[default]
    Unset,
}

impl ImportIntoActionTp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImportIntoCancel => "cancel",
            Self::Unset => "",
        }
    }
}

/// IndexHintScope is the type for index hint for join, order by or group by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum IndexHintScope {
    Scan = 1,
    Join = 2,
    OrderBy = 3,
    GroupBy = 4,
    /// Not given.
    #[default]
    Unset = 0,
}

/// IndexHintType is the type for index hint use, ignore or force.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum IndexHintType {
    Use = 1,
    Ignore = 2,
    Force = 3,
    OrderIndex = 4,
    NoOrderIndex = 5,
    /// Not given.
    #[default]
    Unset = 0,
}

/// IndexKeyType is the type for index key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum IndexKeyType {
    #[default]
    None = 0,
    Unique = 1,
    Spatial = 2,
    Fulltext = 3,
    Vector = 4,
    Columnar = 5,
}

/// IndexType is the type of index
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum IndexType {
    #[default]
    Invalid = 0,
    Btree = 1,
    Hash = 2,
    Rtree = 3,
    Hypo = 4,
    Vector = 5,
    Inverted = 6,
    HNSW = 7,
    Fulltext = 8,
}

/// IndexVisibility is the option for index visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum IndexVisibility {
    #[default]
    Default = 0,
    Visible = 1,
    Invisible = 2,
}

/// JoinType is join type, including cross/left/right/full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum JoinType {
    CrossJoin = 1,
    LeftJoin = 2,
    RightJoin = 3,
    FullJoin = 4,
    /// Not given.
    #[default]
    Unset = 0,
}

/// LockType is the type for AlterTableSpec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum LockType {
    None = 1,
    Default = 2,
    Shared = 3,
    Exclusive = 4,
    /// Not given.
    #[default]
    Unset = 0,
}

/// LogType is the log type used in FLUSH statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum LogType {
    #[default]
    Default = 0,
    Binary = 1,
    Engine = 2,
    Error = 3,
    General = 4,
    Slow = 5,
}

/// MViewRefreshMethod is the refresh method of a materialized view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum MViewRefreshMethod {
    #[default]
    Fast = 0,
}

/// MaskingPolicyRestrictOps is a bitmask of operations restricted by a masking policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MaskingPolicyRestrictOps(pub u64);

impl MaskingPolicyRestrictOps {
    pub const NONE: Self = Self(0);
    pub const INSERT_INTO_SELECT: Self = Self(2);
    pub const UPDATE_SELECT: Self = Self(4);
    pub const DELETE_SELECT: Self = Self(8);
    pub const CTAS: Self = Self(16);
}

impl std::ops::BitOr for MaskingPolicyRestrictOps {
    type Output = Self;
    fn bitor(self, x: Self) -> Self {
        Self(self.0 | x.0)
    }
}

impl std::ops::BitAnd for MaskingPolicyRestrictOps {
    type Output = Self;
    fn bitand(self, x: Self) -> Self {
        Self(self.0 & x.0)
    }
}

/// MatchType is the type for reference match type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum MatchType {
    #[default]
    None = 0,
    Full = 1,
    Partial = 2,
    Simple = 3,
}

/// ObjectTypeType is the type for object type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ObjectTypeType {
    None = 1,
    Table = 2,
    Function = 3,
    Procedure = 4,
    /// Not given.
    #[default]
    Unset = 0,
}

/// OnDuplicateKeyHandlingType is the option that handle unique key values in 'CREATE TABLE ... SELECT' or `LOAD DATA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum OnDuplicateKeyHandlingType {
    #[default]
    Error = 0,
    Ignore = 1,
    Replace = 2,
}

/// Op is opcode type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum Op {
    LogicAnd = 1,
    LeftShift = 2,
    RightShift = 3,
    LogicOr = 4,
    GE = 5,
    LE = 6,
    EQ = 7,
    NE = 8,
    LT = 9,
    GT = 10,
    Plus = 11,
    Minus = 12,
    And = 13,
    Or = 14,
    Mod = 15,
    Xor = 16,
    Div = 17,
    Mul = 18,
    Not = 19,
    Not2 = 20,
    BitNeg = 21,
    IntDiv = 22,
    LogicXor = 23,
    NullEQ = 24,
    In = 25,
    Like = 26,
    Case = 27,
    Regexp = 28,
    IsNull = 29,
    IsTruth = 30,
    IsFalsity = 31,
    /// Not given.
    #[default]
    Unset = 0,
}

/// PartitionType is the type for PartitionInfo
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum PartitionType {
    #[default]
    None = 0,
    Range = 1,
    Hash = 2,
    List = 3,
    Key = 4,
    SystemTime = 5,
}

/// PlacementOptionType is the type for PlacementOption
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i64)]
pub enum PlacementOptionType {
    PrimaryRegion = 12288,
    Regions = 12289,
    FollowerCount = 12290,
    VoterCount = 12291,
    LearnerCount = 12292,
    Schedule = 12293,
    Constraints = 12294,
    LeaderConstraints = 12295,
    LearnerConstraints = 12296,
    FollowerConstraints = 12297,
    VoterConstraints = 12298,
    SurvivalPreferences = 12299,
    Policy = 12300,
    /// Not given.
    #[default]
    Unset = 0,
}

impl PlacementOptionType {
    #[allow(dead_code)]
    pub(crate) fn from_number(n: i64) -> Self {
        match n {
            12288 => Self::PrimaryRegion,
            12289 => Self::Regions,
            12290 => Self::FollowerCount,
            12291 => Self::VoterCount,
            12292 => Self::LearnerCount,
            12293 => Self::Schedule,
            12294 => Self::Constraints,
            12295 => Self::LeaderConstraints,
            12296 => Self::LearnerConstraints,
            12297 => Self::FollowerConstraints,
            12298 => Self::VoterConstraints,
            12299 => Self::SurvivalPreferences,
            12300 => Self::Policy,
            _ => Self::default(),
        }
    }
}

/// PrimaryKeyType is the type of primary key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum PrimaryKeyType {
    #[default]
    Default = 0,
    Clustered = 1,
    NonClustered = 2,
}

/// PriorityEnum is defined for Priority const values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum PriorityEnum {
    #[default]
    NoPriority = 0,
    LowPriority = 1,
    HighPriority = 2,
    DelayedPriority = 3,
}

/// PrivilegeType privilege
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i64)]
pub enum PrivilegeType {
    UsagePriv = 1,
    CreatePriv = 2,
    SelectPriv = 4,
    InsertPriv = 8,
    UpdatePriv = 16,
    DeletePriv = 32,
    ShowDBPriv = 64,
    SuperPriv = 128,
    CreateUserPriv = 256,
    TriggerPriv = 512,
    DropPriv = 1024,
    ProcessPriv = 2048,
    GrantPriv = 4096,
    ReferencesPriv = 8192,
    AlterPriv = 16384,
    ExecutePriv = 32768,
    IndexPriv = 65536,
    CreateViewPriv = 131072,
    ShowViewPriv = 262144,
    CreateRolePriv = 524288,
    DropRolePriv = 1048576,
    CreateTMPTablePriv = 2097152,
    LockTablesPriv = 4194304,
    CreateRoutinePriv = 8388608,
    AlterRoutinePriv = 16777216,
    EventPriv = 33554432,
    ShutdownPriv = 67108864,
    ReloadPriv = 134217728,
    FilePriv = 268435456,
    ConfigPriv = 536870912,
    CreateTablespacePriv = 1073741824,
    ReplicationClientPriv = 2147483648,
    ReplicationSlavePriv = 4294967296,
    OperateViewPriv = 8589934592,
    AllPriv = 17179869184,
    ExtendedPriv = 34359738368,
    AllPrivMask = 17179869183,
    AllTablePrivMask = 8590419518,
    /// Not given.
    #[default]
    Unset = 0,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum QueryWatchOptionType {
    #[default]
    ResourceGroup = 0,
    Action = 1,
    Type = 2,
}

/// ReferOptionType is the type for refer options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ReferOptionType {
    #[default]
    NoOption = 0,
    Restrict = 1,
    Cascade = 2,
    SetNull = 3,
    NoAction = 4,
    SetDefault = 5,
}

/// RefreshMaterializedViewCompleteType identifies a complete refresh implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RefreshMaterializedViewCompleteType {
    InPlace = 1,
    OutOfPlace = 2,
    DeltaApply = 3,
    /// Not given.
    #[default]
    Unset = 0,
}

/// RefreshMaterializedViewObserveType identifies an optional statement output mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RefreshMaterializedViewObserveType {
    #[default]
    None = 0,
    DryRun = 1,
    Profile = 2,
}

/// RefreshMaterializedViewType identifies the refresh strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RefreshMaterializedViewType {
    #[default]
    Fast = 0,
    Complete = 1,
}

/// RefreshStatsMode represents the refresh strategy requested by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RefreshStatsMode {
    #[default]
    Lite = 0,
    Full = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ResourceUnitType {
    #[default]
    RURate = 0,
    Priority = 1,
    Burstable = 2,
    CPU = 3,
    IOReadBandwidth = 4,
    IOWriteBandwidth = 5,
    BurstableOpiton = 6,
    UnlimitedOption = 7,
    GroupRunaway = 8,
    GroupBackground = 9,
}

/// RunawayActionType is the type of runaway action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RunawayActionType {
    #[default]
    None = 0,
    DryRun = 1,
    Cooldown = 2,
    Kill = 3,
    SwitchGroup = 4,
}

/// RunawayOptionType is the runaway's option type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RunawayOptionType {
    #[default]
    Rule = 0,
    Action = 1,
    Watch = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RunawayRuleOptionType {
    #[default]
    ExecElapsed = 0,
    ProcessedKeys = 1,
    RequestUnit = 2,
}

/// RunawayWatchType is the type of runaway watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum RunawayWatchType {
    #[default]
    None = 0,
    Exact = 1,
    Similar = 2,
    Plan = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SampleClauseUnitType {
    #[default]
    Default = 0,
    Row = 1,
    Percent = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SampleMethodType {
    #[default]
    None = 0,
    System = 1,
    Bernoulli = 2,
    TiDBRegion = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SelectIntoType {
    Outfile = 1,
    Dumpfile = 2,
    Vars = 3,
    /// Not given.
    #[default]
    Unset = 0,
}

/// SelectLockType is the lock type for SelectStmt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SelectLockType {
    #[default]
    None = 0,
    ForUpdate = 1,
    ForShare = 2,
    ForUpdateNoWait = 3,
    ForUpdateWaitN = 4,
    ForShareNoWait = 5,
    ForUpdateSkipLocked = 6,
    ForShareSkipLocked = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SelectStmtKind {
    #[default]
    Select = 0,
    Table = 1,
    Values = 2,
}

/// SequenceOptionType is the type for SequenceOption
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SequenceOptionType {
    #[default]
    None = 0,
    IncrementBy = 1,
    StartWith = 2,
    NoMinValue = 3,
    MinValue = 4,
    NoMaxValue = 5,
    MaxValue = 6,
    NoCache = 7,
    Cache = 8,
    NoCycle = 9,
    Cycle = 10,
    Restart = 11,
    RestartWith = 12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SetOprType {
    #[default]
    Union = 0,
    UnionAll = 1,
    Except = 2,
    ExceptAll = 3,
    Intersect = 4,
    IntersectAll = 5,
}

/// SetRoleStmtType is the type for FLUSH statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum SetRoleStmtType {
    #[default]
    Default = 0,
    None = 1,
    All = 2,
    AllExcept = 3,
    Regular = 4,
}

/// ShowSlowKind defines the kind for SlowSlow statement when the type is ShowSlowTop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ShowSlowKind {
    #[default]
    Default = 0,
    Internal = 1,
    All = 2,
}

/// ShowSlowType defines the type for SlowSlow statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ShowSlowType {
    #[default]
    Top = 0,
    Recent = 1,
}

/// ShowStmtType is the type for SHOW statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ShowStmtType {
    #[default]
    None = 0,
    Engines = 1,
    Databases = 2,
    Tables = 3,
    MaterializedViews = 4,
    MaterializedViewLogs = 5,
    MaterializedViewRemainLogs = 6,
    MaterializedViewLogWaitPurge = 7,
    TableStatus = 8,
    Columns = 9,
    Warnings = 10,
    Charset = 11,
    Variables = 12,
    Status = 13,
    Collation = 14,
    CreateTable = 15,
    CreateView = 16,
    CreateMaterializedView = 17,
    CreateMaterializedViewLog = 18,
    CreateUser = 19,
    CreateSequence = 20,
    CreatePlacementPolicy = 21,
    Grants = 22,
    MaskingPolicies = 23,
    Triggers = 24,
    ProcedureStatus = 25,
    FunctionStatus = 26,
    Index = 27,
    ProcessList = 28,
    CreateDatabase = 29,
    Config = 30,
    Events = 31,
    StatsExtended = 32,
    StatsMeta = 33,
    StatsHistograms = 34,
    StatsTopN = 35,
    StatsBuckets = 36,
    StatsHealthy = 37,
    StatsLocked = 38,
    HistogramsInFlight = 39,
    ColumnStatsUsage = 40,
    Plugins = 41,
    Profile = 42,
    Profiles = 43,
    MasterStatus = 44,
    Privileges = 45,
    Errors = 46,
    Bindings = 47,
    BindingCacheStatus = 48,
    OpenTables = 49,
    AnalyzeStatus = 50,
    Regions = 51,
    Builtins = 52,
    TableNextRowId = 53,
    Backups = 54,
    Restores = 55,
    Imports = 56,
    CreateImport = 57,
    Placement = 58,
    PlacementForDatabase = 59,
    PlacementForTable = 60,
    PlacementForPartition = 61,
    PlacementLabels = 62,
    SessionStates = 63,
    CreateResourceGroup = 64,
    ImportJobs = 65,
    ImportGroups = 66,
    CreateProcedure = 67,
    BinlogStatus = 68,
    ReplicaStatus = 69,
    Distributions = 70,
    DistributionJobs = 71,
    Affinity = 72,
    StorageClassTransitions = 73,
    AffinityTableGroups = 74,
    AffinityTableGroupStatus = 75,
    CreateAffinityTableGroup = 76,
    ShowTpCount = 77,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum StatementScope {
    #[default]
    None = 0,
    Session = 1,
    Instance = 2,
    Global = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum StatsObjectScopeType {
    Table = 1,
    Database = 2,
    Global = 3,
    /// Not given.
    #[default]
    Unset = 0,
}

/// TableLockType is the type of the table lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TableLockType {
    #[default]
    None = 0,
    Read = 1,
    ReadLocal = 2,
    ReadOnly = 3,
    Write = 4,
    WriteLocal = 5,
}

/// TableOptionType is the type for TableOption
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(i64)]
pub enum TableOptionType {
    #[default]
    None = 0,
    Engine = 1,
    Charset = 2,
    Collate = 3,
    AutoIdCache = 4,
    AutoIncrement = 5,
    AutoRandomBase = 6,
    Comment = 7,
    AvgRowLength = 8,
    CheckSum = 9,
    Compression = 10,
    Connection = 11,
    Password = 12,
    KeyBlockSize = 13,
    MaxRows = 14,
    MinRows = 15,
    DelayKeyWrite = 16,
    RowFormat = 17,
    StatsPersistent = 18,
    StatsAutoRecalc = 19,
    ShardRowID = 20,
    PreSplitRegion = 21,
    PackKeys = 22,
    Tablespace = 23,
    Nodegroup = 24,
    DataDirectory = 25,
    IndexDirectory = 26,
    StorageMedia = 27,
    StatsSamplePages = 28,
    SecondaryEngine = 29,
    SecondaryEngineNull = 30,
    InsertMethod = 31,
    TableCheckSum = 32,
    Union = 33,
    Encryption = 34,
    TTL = 35,
    TTLEnable = 36,
    TTLJobInterval = 37,
    EngineAttribute = 38,
    StorageClass = 39,
    SecondaryEngineAttribute = 40,
    AutoextendSize = 41,
    PageChecksum = 42,
    PageCompressed = 43,
    PageCompressionLevel = 44,
    Transactional = 45,
    IetfQuotes = 46,
    Sequence = 47,
    Affinity = 48,
    StartTransaction = 49,
    AffinityTableGroup = 50,
    PlacementPolicy = 12300,
    StatsBuckets = 20480,
    StatsTopN = 20481,
    StatsColsChoice = 20482,
    StatsColList = 20483,
    StatsSampleRate = 20484,
}

impl TableOptionType {
    #[allow(dead_code)]
    pub(crate) fn from_number(n: i64) -> Self {
        match n {
            0 => Self::None,
            1 => Self::Engine,
            10 => Self::Compression,
            11 => Self::Connection,
            12 => Self::Password,
            12300 => Self::PlacementPolicy,
            13 => Self::KeyBlockSize,
            14 => Self::MaxRows,
            15 => Self::MinRows,
            16 => Self::DelayKeyWrite,
            17 => Self::RowFormat,
            18 => Self::StatsPersistent,
            19 => Self::StatsAutoRecalc,
            2 => Self::Charset,
            20 => Self::ShardRowID,
            20480 => Self::StatsBuckets,
            20481 => Self::StatsTopN,
            20482 => Self::StatsColsChoice,
            20483 => Self::StatsColList,
            20484 => Self::StatsSampleRate,
            21 => Self::PreSplitRegion,
            22 => Self::PackKeys,
            23 => Self::Tablespace,
            24 => Self::Nodegroup,
            25 => Self::DataDirectory,
            26 => Self::IndexDirectory,
            27 => Self::StorageMedia,
            28 => Self::StatsSamplePages,
            29 => Self::SecondaryEngine,
            3 => Self::Collate,
            30 => Self::SecondaryEngineNull,
            31 => Self::InsertMethod,
            32 => Self::TableCheckSum,
            33 => Self::Union,
            34 => Self::Encryption,
            35 => Self::TTL,
            36 => Self::TTLEnable,
            37 => Self::TTLJobInterval,
            38 => Self::EngineAttribute,
            39 => Self::StorageClass,
            4 => Self::AutoIdCache,
            40 => Self::SecondaryEngineAttribute,
            41 => Self::AutoextendSize,
            42 => Self::PageChecksum,
            43 => Self::PageCompressed,
            44 => Self::PageCompressionLevel,
            45 => Self::Transactional,
            46 => Self::IetfQuotes,
            47 => Self::Sequence,
            48 => Self::Affinity,
            49 => Self::StartTransaction,
            5 => Self::AutoIncrement,
            50 => Self::AffinityTableGroup,
            6 => Self::AutoRandomBase,
            7 => Self::Comment,
            8 => Self::AvgRowLength,
            9 => Self::CheckSum,
            _ => Self::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TemporaryKeyword {
    #[default]
    None = 0,
    Global = 1,
    Local = 2,
}

/// TimeUnitType is the type for time and timestamp units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TimeUnitType {
    #[default]
    Invalid = 0,
    Microsecond = 1,
    Second = 2,
    Minute = 3,
    Hour = 4,
    Day = 5,
    Week = 6,
    Month = 7,
    Quarter = 8,
    Year = 9,
    SecondMicrosecond = 10,
    MinuteMicrosecond = 11,
    MinuteSecond = 12,
    HourMicrosecond = 13,
    HourSecond = 14,
    HourMinute = 15,
    DayMicrosecond = 16,
    DaySecond = 17,
    DayMinute = 18,
    DayHour = 19,
    YearMonth = 20,
}

/// TrafficOpType is traffic operation type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TrafficOpType {
    #[default]
    Capture = 0,
    Replay = 1,
    Show = 2,
    Cancel = 3,
}

/// TrafficOptionType is traffic option type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TrafficOptionType {
    #[default]
    Duration = 0,
    EncryptionMethod = 1,
    Compress = 2,
    Username = 3,
    Password = 4,
    Speed = 5,
    ReadOnly = 6,
}

/// TrimDirectionType is the type for trim direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum TrimDirectionType {
    #[default]
    BothDefault = 0,
    Both = 1,
    Leading = 2,
    Trailing = 3,
}

/// ViewAlgorithm is VIEW's SQL ALGORITHM characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ViewAlgorithm {
    #[default]
    Undefined = 0,
    Merge = 1,
    Temptable = 2,
}

/// ViewCheckOption is VIEW's WITH CHECK OPTION clause part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ViewCheckOption {
    #[default]
    Local = 0,
    Cascaded = 1,
}

/// ViewSecurity is VIEW's SQL SECURITY characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum ViewSecurity {
    #[default]
    Definer = 0,
    Invoker = 1,
}
