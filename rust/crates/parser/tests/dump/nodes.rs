// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

use super::*;

impl Dump for AddQueryWatchStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AddQueryWatchStmt");
        f.field("QueryWatchOptionList", &self.query_watch_option_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.query_watch_option_list.zero()
    }
}

impl Dump for AdminStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AdminStmt");
        f.field("Tp", &self.tp);
        f.field("Index", &self.index);
        f.field("Tables", &self.tables);
        f.field("JobIDs", &self.job_ids);
        f.field("JobNumber", &self.job_number);
        f.field("HandleRanges", &self.handle_ranges);
        f.field("ShowSlow", &self.show_slow);
        f.field("Plugins", &self.plugins);
        f.field("Where", &self.where_);
        f.field("StatementScope", &self.statement_scope);
        f.field("LimitSimple", &self.limit_simple);
        f.field("BDRRole", &self.bdr_role);
        f.field("AlterJobOptions", &self.alter_job_options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.index.zero()
            && self.tables.zero()
            && self.job_ids.zero()
            && self.job_number.zero()
            && self.handle_ranges.zero()
            && self.show_slow.zero()
            && self.plugins.zero()
            && self.where_.zero()
            && self.statement_scope.zero()
            && self.limit_simple.zero()
            && self.bdr_role.zero()
            && self.alter_job_options.zero()
    }
}

impl Dump for AggregateFuncExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AggregateFuncExpr");
        f.field("F", &self.f);
        f.field("Args", &self.args);
        f.field("Distinct", &self.distinct);
        f.field("Order", &self.order);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.f.zero() && self.args.zero() && self.distinct.zero() && self.order.zero()
    }
}

impl Dump for AlterDatabaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterDatabaseStmt");
        f.field("Name", &self.name);
        f.field("AlterDefaultDatabase", &self.alter_default_database);
        f.field("Options", &self.options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.alter_default_database.zero() && self.options.zero()
    }
}

impl Dump for AlterInstanceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterInstanceStmt");
        f.field("ReloadTLS", &self.reload_tls);
        f.field("NoRollbackOnError", &self.no_rollback_on_error);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.reload_tls.zero() && self.no_rollback_on_error.zero()
    }
}

impl Dump for AlterJobOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterJobOption");
        f.field("Name", &self.name);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.value.zero()
    }
}

impl Dump for AlterMaterializedViewAction {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterMaterializedViewAction");
        f.field("Tp", &self.tp);
        f.field("Comment", &self.comment);
        f.field("Refresh", &self.refresh);
        f.field("Attributes", &self.attributes);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.comment.zero() && self.refresh.zero() && self.attributes.zero()
    }
}

impl Dump for AlterMaterializedViewLogAction {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterMaterializedViewLogAction");
        f.field("Tp", &self.tp);
        f.field("Purge", &self.purge);
        f.field("Cols", &self.cols);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.purge.zero() && self.cols.zero()
    }
}

impl Dump for AlterMaterializedViewLogStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterMaterializedViewLogStmt");
        f.field("Table", &self.table);
        f.field("Actions", &self.actions);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.actions.zero()
    }
}

impl Dump for AlterMaterializedViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterMaterializedViewStmt");
        f.field("ViewName", &self.view_name);
        f.field("Actions", &self.actions);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.view_name.zero() && self.actions.zero()
    }
}

impl Dump for AlterOrderItem {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterOrderItem");
        f.field("Column", &self.column);
        f.field("Desc", &self.desc);
        o.close();
    }
    fn zero(&self) -> bool {
        self.column.zero() && self.desc.zero()
    }
}

impl Dump for AlterPlacementPolicyStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterPlacementPolicyStmt");
        f.field("PolicyName", &self.policy_name);
        f.field("IfExists", &self.if_exists);
        f.field("PlacementOptions", &self.placement_options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.policy_name.zero() && self.if_exists.zero() && self.placement_options.zero()
    }
}

impl Dump for AlterRangeStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterRangeStmt");
        f.field("RangeName", &self.range_name);
        f.field("PlacementOption", &self.placement_option);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.range_name.zero() && self.placement_option.zero()
    }
}

impl Dump for AlterResourceGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterResourceGroupStmt");
        f.field("ResourceGroupName", &self.resource_group_name);
        f.field("IfExists", &self.if_exists);
        f.field("ResourceGroupOptionList", &self.resource_group_option_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.resource_group_name.zero()
            && self.if_exists.zero()
            && self.resource_group_option_list.zero()
    }
}

impl Dump for AlterSequenceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterSequenceStmt");
        f.field("Name", &self.name);
        f.field("IfExists", &self.if_exists);
        f.field("SeqOptions", &self.seq_options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.if_exists.zero() && self.seq_options.zero()
    }
}

impl Dump for AlterTableSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterTableSpec");
        f.field("IfExists", &self.if_exists);
        f.field("IfNotExists", &self.if_not_exists);
        f.field("NoWriteToBinlog", &self.no_write_to_binlog);
        f.field("OnAllPartitions", &self.on_all_partitions);
        f.field("Tp", &self.tp);
        f.field("Name", &self.name);
        f.field("IndexName", &self.index_name);
        f.field("Constraint", &self.constraint);
        f.field("SplitIndex", &self.split_index);
        f.field("Options", &self.options);
        f.field("OrderByList", &self.order_by_list);
        f.field("NewTable", &self.new_table);
        f.field("NewColumns", &self.new_columns);
        f.field("NewConstraints", &self.new_constraints);
        f.field("OldColumnName", &self.old_column_name);
        f.field("NewColumnName", &self.new_column_name);
        f.field("Position", &self.position);
        f.field("LockType", &self.lock_type);
        f.field("Algorithm", &self.algorithm);
        f.field("Comment", &self.comment);
        f.field("FromKey", &self.from_key);
        f.field("ToKey", &self.to_key);
        f.field("Partition", &self.partition);
        f.field("PartitionNames", &self.partition_names);
        f.field("PartDefinitions", &self.part_definitions);
        f.field("WithValidation", &self.with_validation);
        f.field("Num", &self.num);
        f.field("Visibility", &self.visibility);
        f.field("TiFlashReplica", &self.ti_flash_replica);
        f.field("Writeable", &self.writeable);
        f.field("Statistics", &self.statistics);
        f.field("MaskingPolicyName", &self.masking_policy_name);
        f.field("MaskingPolicyColumn", &self.masking_policy_column);
        f.field("MaskingPolicyExpr", &self.masking_policy_expr);
        f.field(
            "MaskingPolicyRestrictOps",
            &self.masking_policy_restrict_ops,
        );
        f.field("MaskingPolicyState", &self.masking_policy_state);
        f.field("AttributesSpec", &self.attributes_spec);
        f.field("StatsOptionsSpec", &self.stats_options_spec);
        f.field("AffinityPolicy", &self.affinity_policy);
        o.close();
    }
    fn zero(&self) -> bool {
        self.if_exists.zero()
            && self.if_not_exists.zero()
            && self.no_write_to_binlog.zero()
            && self.on_all_partitions.zero()
            && self.tp.zero()
            && self.name.zero()
            && self.index_name.zero()
            && self.constraint.zero()
            && self.split_index.zero()
            && self.options.zero()
            && self.order_by_list.zero()
            && self.new_table.zero()
            && self.new_columns.zero()
            && self.new_constraints.zero()
            && self.old_column_name.zero()
            && self.new_column_name.zero()
            && self.position.zero()
            && self.lock_type.zero()
            && self.algorithm.zero()
            && self.comment.zero()
            && self.from_key.zero()
            && self.to_key.zero()
            && self.partition.zero()
            && self.partition_names.zero()
            && self.part_definitions.zero()
            && self.with_validation.zero()
            && self.num.zero()
            && self.visibility.zero()
            && self.ti_flash_replica.zero()
            && self.writeable.zero()
            && self.statistics.zero()
            && self.masking_policy_name.zero()
            && self.masking_policy_column.zero()
            && self.masking_policy_expr.zero()
            && self.masking_policy_restrict_ops.zero()
            && self.masking_policy_state.zero()
            && self.attributes_spec.zero()
            && self.stats_options_spec.zero()
            && self.affinity_policy.zero()
    }
}

impl Dump for AlterTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterTableStmt");
        f.field("Table", &self.table);
        f.field("Specs", &self.specs);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.specs.zero()
    }
}

impl Dump for AlterUserStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AlterUserStmt");
        f.field("IfExists", &self.if_exists);
        f.field("CurrentAuth", &self.current_auth);
        f.field(
            "CurrentDualPasswordOption",
            &self.current_dual_password_option,
        );
        f.field("Specs", &self.specs);
        f.field("AuthTokenOrTLSOptions", &self.auth_token_or_tls_options);
        f.field("ResourceOptions", &self.resource_options);
        f.field("PasswordOrLockOptions", &self.password_or_lock_options);
        f.field(
            "CommentOrAttributeOption",
            &self.comment_or_attribute_option,
        );
        f.field("ResourceGroupNameOption", &self.resource_group_name_option);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero()
            && self.current_auth.zero()
            && self.current_dual_password_option.zero()
            && self.specs.zero()
            && self.auth_token_or_tls_options.zero()
            && self.resource_options.zero()
            && self.password_or_lock_options.zero()
            && self.comment_or_attribute_option.zero()
            && self.resource_group_name_option.zero()
    }
}

impl Dump for AnalyzeOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AnalyzeOpt");
        f.field("Type", &self.type_);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.value.zero()
    }
}

impl Dump for AnalyzeTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AnalyzeTableStmt");
        f.field("TableNames", &self.table_names);
        f.field("PartitionNames", &self.partition_names);
        f.field("IndexNames", &self.index_names);
        f.field("AnalyzeOpts", &self.analyze_opts);
        f.field("IndexFlag", &self.index_flag);
        f.field("Incremental", &self.incremental);
        f.field("NoWriteToBinLog", &self.no_write_to_bin_log);
        f.field("HistogramOperation", &self.histogram_operation);
        f.field("ColumnNames", &self.column_names);
        f.field("ColumnChoice", &self.column_choice);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table_names.zero()
            && self.partition_names.zero()
            && self.index_names.zero()
            && self.analyze_opts.zero()
            && self.index_flag.zero()
            && self.incremental.zero()
            && self.no_write_to_bin_log.zero()
            && self.histogram_operation.zero()
            && self.column_names.zero()
            && self.column_choice.zero()
    }
}

impl Dump for AsOfClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AsOfClause");
        f.field("TsExpr", &self.ts_expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.ts_expr.zero()
    }
}

impl Dump for Assignment {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("Assignment");
        f.field("Column", &self.column);
        f.field("Expr", &self.expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.column.zero() && self.expr.zero()
    }
}

impl Dump for AttributesSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AttributesSpec");
        f.field("Attributes", &self.attributes);
        f.field("Default", &self.default);
        o.close();
    }
    fn zero(&self) -> bool {
        self.attributes.zero() && self.default.zero()
    }
}

impl Dump for AuthOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AuthOption");
        f.field("ByAuthString", &self.by_auth_string);
        f.field("AuthString", &self.auth_string);
        f.field("ByHashString", &self.by_hash_string);
        f.field("HashString", &self.hash_string);
        f.field("AuthPlugin", &self.auth_plugin);
        o.close();
    }
    fn zero(&self) -> bool {
        self.by_auth_string.zero()
            && self.auth_string.zero()
            && self.by_hash_string.zero()
            && self.hash_string.zero()
            && self.auth_plugin.zero()
    }
}

impl Dump for AuthTokenOrTLSOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AuthTokenOrTLSOption");
        f.field("Type", &self.type_);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.value.zero()
    }
}

impl Dump for AutoRandomOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("AutoRandomOption");
        f.field("ShardBits", &self.shard_bits);
        f.field("RangeBits", &self.range_bits);
        o.close();
    }
    fn zero(&self) -> bool {
        self.shard_bits.zero() && self.range_bits.zero()
    }
}

impl Dump for BRIEOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BRIEOption");
        f.field("Tp", &self.tp);
        f.field("StrValue", &self.str_value);
        f.field("UintValue", &self.uint_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.str_value.zero() && self.uint_value.zero()
    }
}

impl Dump for BRIEStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BRIEStmt");
        f.field("Kind", &self.kind);
        f.field("Schemas", &self.schemas);
        f.field("Tables", &self.tables);
        f.field("Storage", &self.storage);
        f.field("JobID", &self.job_id);
        f.field("Options", &self.options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.kind.zero()
            && self.schemas.zero()
            && self.tables.zero()
            && self.storage.zero()
            && self.job_id.zero()
            && self.options.zero()
    }
}

impl Dump for BeginStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BeginStmt");
        f.field("Mode", &self.mode);
        f.field("CausalConsistencyOnly", &self.causal_consistency_only);
        f.field("ReadOnly", &self.read_only);
        f.field("AsOf", &self.as_of);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.mode.zero()
            && self.causal_consistency_only.zero()
            && self.read_only.zero()
            && self.as_of.zero()
    }
}

impl Dump for BetweenExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BetweenExpr");
        f.field("Expr", &self.expr);
        f.field("Left", &self.left);
        f.field("Right", &self.right);
        f.field("Not", &self.not);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.left.zero() && self.right.zero() && self.not.zero()
    }
}

impl Dump for BinaryOperationExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BinaryOperationExpr");
        f.field("Op", &self.op);
        f.field("L", &self.l);
        f.field("R", &self.r);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.op.zero() && self.l.zero() && self.r.zero()
    }
}

impl Dump for BinlogStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("BinlogStmt");
        f.field("Str", &self.str);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.str.zero()
    }
}

impl Dump for ByItem {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ByItem");
        f.field("Expr", &self.expr);
        f.field("Desc", &self.desc);
        f.field("NullOrder", &self.null_order);
        o.close();
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.desc.zero() && self.null_order.zero()
    }
}

impl Dump for CalibrateResourceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CalibrateResourceStmt");
        f.field(
            "DynamicCalibrateResourceOptionList",
            &self.dynamic_calibrate_resource_option_list,
        );
        f.field("Tp", &self.tp);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.dynamic_calibrate_resource_option_list.zero() && self.tp.zero()
    }
}

impl Dump for CallStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CallStmt");
        f.field("Procedure", &self.procedure);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure.zero()
    }
}

impl Dump for CancelDistributionJobStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CancelDistributionJobStmt");
        f.field("JobID", &self.job_id);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.job_id.zero()
    }
}

impl Dump for CancelMaterializedViewJobStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CancelMaterializedViewJobStmt");
        f.field("Tp", &self.tp);
        f.field("JobID", &self.job_id);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.job_id.zero()
    }
}

impl Dump for CaseExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CaseExpr");
        f.field("Value", &self.value);
        f.field("WhenClauses", &self.when_clauses);
        f.field("ElseClause", &self.else_clause);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.value.zero() && self.when_clauses.zero() && self.else_clause.zero()
    }
}

impl Dump for CleanupTableLockStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CleanupTableLockStmt");
        f.field("Tables", &self.tables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tables.zero()
    }
}

impl Dump for ColumnDef {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnDef");
        f.field("Name", &self.name);
        f.field("Tp", &self.tp);
        f.field("Options", &self.options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.tp.zero() && self.options.zero()
    }
}

impl Dump for ColumnName {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnName");
        f.field("Schema", &self.schema);
        f.field("Table", &self.table);
        f.field("Name", &self.name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.schema.zero() && self.table.zero() && self.name.zero()
    }
}

impl Dump for ColumnNameExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnNameExpr");
        f.field("Name", &self.name);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for ColumnNameOrUserVar {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnNameOrUserVar");
        f.field("ColumnName", &self.column_name);
        f.field("UserVar", &self.user_var);
        o.close();
    }
    fn zero(&self) -> bool {
        self.column_name.zero() && self.user_var.zero()
    }
}

impl Dump for ColumnOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnOption");
        f.field("Tp", &self.tp);
        f.field("Expr", &self.expr);
        f.field("Stored", &self.stored);
        f.field("Refer", &self.refer);
        f.field("StrValue", &self.str_value);
        f.field("AutoRandOpt", &self.auto_rand_opt);
        f.field("Enforced", &self.enforced);
        f.field("ConstraintName", &self.constraint_name);
        f.field("PrimaryKeyTp", &self.primary_key_tp);
        f.field("SecondaryEngineAttr", &self.secondary_engine_attr);
        f.field("SRID", &self.srid);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.expr.zero()
            && self.stored.zero()
            && self.refer.zero()
            && self.str_value.zero()
            && self.auto_rand_opt.zero()
            && self.enforced.zero()
            && self.constraint_name.zero()
            && self.primary_key_tp.zero()
            && self.secondary_engine_attr.zero()
            && self.srid.zero()
    }
}

impl Dump for ColumnOptionList {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnOptionList");
        f.field("HasCollateOption", &self.has_collate_option);
        f.field("Options", &self.options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.has_collate_option.zero() && self.options.zero()
    }
}

impl Dump for ColumnPosition {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ColumnPosition");
        f.field("Tp", &self.tp);
        f.field("RelativeColumn", &self.relative_column);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.relative_column.zero()
    }
}

impl Dump for CommentOrAttributeOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CommentOrAttributeOption");
        f.field("Type", &self.type_);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.value.zero()
    }
}

impl Dump for CommitStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CommitStmt");
        f.field("CompletionType", &self.completion_type);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.completion_type.zero()
    }
}

impl Dump for CommonTableExpression {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CommonTableExpression");
        f.field("Name", &self.name);
        f.field("Query", &self.query);
        f.field("ColNameList", &self.col_name_list);
        f.field("IsRecursive", &self.is_recursive);
        f.field("ConsumerCount", &self.consumer_count);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.query.zero()
            && self.col_name_list.zero()
            && self.is_recursive.zero()
            && self.consumer_count.zero()
    }
}

impl Dump for CompactTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CompactTableStmt");
        f.field("Table", &self.table);
        f.field("PartitionNames", &self.partition_names);
        f.field("ReplicaKind", &self.replica_kind);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.partition_names.zero() && self.replica_kind.zero()
    }
}

impl Dump for CompareMaterializedViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CompareMaterializedViewStmt");
        f.field("ViewName", &self.view_name);
        f.field("AsOf", &self.as_of);
        f.field("OutputTable", &self.output_table);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.view_name.zero() && self.as_of.zero() && self.output_table.zero()
    }
}

impl Dump for CompareSubqueryExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CompareSubqueryExpr");
        f.field("L", &self.l);
        f.field("Op", &self.op);
        f.field("R", &self.r);
        f.field("All", &self.all);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.l.zero() && self.op.zero() && self.r.zero() && self.all.zero()
    }
}

impl Dump for Constraint {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("Constraint");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Tp", &self.tp);
        f.field("Name", &self.name);
        f.field("Keys", &self.keys);
        f.field(
            "FullTextIndexPartSpecifications",
            &self.full_text_index_part_specifications,
        );
        f.field("Refer", &self.refer);
        f.field("Option", &self.option);
        f.field("Expr", &self.expr);
        f.field("Enforced", &self.enforced);
        f.field("InColumn", &self.in_column);
        f.field("InColumnName", &self.in_column_name);
        f.field("IsEmptyIndex", &self.is_empty_index);
        o.close();
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.tp.zero()
            && self.name.zero()
            && self.keys.zero()
            && self.full_text_index_part_specifications.zero()
            && self.refer.zero()
            && self.option.zero()
            && self.expr.zero()
            && self.enforced.zero()
            && self.in_column.zero()
            && self.in_column_name.zero()
            && self.is_empty_index.zero()
    }
}

impl Dump for CreateAffinityTableGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateAffinityTableGroupStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("GroupName", &self.group_name);
        f.field("Partitions", &self.partitions);
        f.field("MemberSlots", &self.member_slots);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.group_name.zero()
            && self.partitions.zero()
            && self.member_slots.zero()
    }
}

impl Dump for CreateBindingStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateBindingStmt");
        f.field("GlobalScope", &self.global_scope);
        f.field("OriginNode", &self.origin_node);
        f.field("HintedNode", &self.hinted_node);
        f.field("PlanDigests", &self.plan_digests);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.global_scope.zero()
            && self.origin_node.zero()
            && self.hinted_node.zero()
            && self.plan_digests.zero()
    }
}

impl Dump for CreateDatabaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateDatabaseStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Name", &self.name);
        f.field("Options", &self.options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero() && self.name.zero() && self.options.zero()
    }
}

impl Dump for CreateIndexStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateIndexStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("IndexName", &self.index_name);
        f.field("Table", &self.table);
        f.field("IndexPartSpecifications", &self.index_part_specifications);
        f.field(
            "FullTextIndexPartSpecifications",
            &self.full_text_index_part_specifications,
        );
        f.field("IndexOption", &self.index_option);
        f.field("KeyType", &self.key_type);
        f.field("LockAlg", &self.lock_alg);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.index_name.zero()
            && self.table.zero()
            && self.index_part_specifications.zero()
            && self.full_text_index_part_specifications.zero()
            && self.index_option.zero()
            && self.key_type.zero()
            && self.lock_alg.zero()
    }
}

impl Dump for CreateMaskingPolicyStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateMaskingPolicyStmt");
        f.field("OrReplace", &self.or_replace);
        f.field("IfNotExists", &self.if_not_exists);
        f.field("PolicyName", &self.policy_name);
        f.field("Table", &self.table);
        f.field("Column", &self.column);
        f.field("Expr", &self.expr);
        f.field("RestrictOps", &self.restrict_ops);
        f.field("MaskingPolicyState", &self.masking_policy_state);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.or_replace.zero()
            && self.if_not_exists.zero()
            && self.policy_name.zero()
            && self.table.zero()
            && self.column.zero()
            && self.expr.zero()
            && self.restrict_ops.zero()
            && self.masking_policy_state.zero()
    }
}

impl Dump for CreateMaterializedViewLogStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateMaterializedViewLogStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Table", &self.table);
        f.field("Cols", &self.cols);
        f.field("Options", &self.options);
        f.field("Purge", &self.purge);
        f.field("AccumulationAlert", &self.accumulation_alert);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.table.zero()
            && self.cols.zero()
            && self.options.zero()
            && self.purge.zero()
            && self.accumulation_alert.zero()
    }
}

impl Dump for CreateMaterializedViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateMaterializedViewStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("ViewName", &self.view_name);
        f.field("Cols", &self.cols);
        f.field("Comment", &self.comment);
        f.field("Refresh", &self.refresh);
        f.field("Attributes", &self.attributes);
        f.field("Options", &self.options);
        f.field("Select", &self.select);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.view_name.zero()
            && self.cols.zero()
            && self.comment.zero()
            && self.refresh.zero()
            && self.attributes.zero()
            && self.options.zero()
            && self.select.zero()
    }
}

impl Dump for CreatePlacementPolicyStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreatePlacementPolicyStmt");
        f.field("OrReplace", &self.or_replace);
        f.field("IfNotExists", &self.if_not_exists);
        f.field("PolicyName", &self.policy_name);
        f.field("PlacementOptions", &self.placement_options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.or_replace.zero()
            && self.if_not_exists.zero()
            && self.policy_name.zero()
            && self.placement_options.zero()
    }
}

impl Dump for CreateResourceGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateResourceGroupStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("ResourceGroupName", &self.resource_group_name);
        f.field("ResourceGroupOptionList", &self.resource_group_option_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.resource_group_name.zero()
            && self.resource_group_option_list.zero()
    }
}

impl Dump for CreateSequenceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateSequenceStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Name", &self.name);
        f.field("SeqOptions", &self.seq_options);
        f.field("TblOptions", &self.tbl_options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.name.zero()
            && self.seq_options.zero()
            && self.tbl_options.zero()
    }
}

impl Dump for CreateStatisticsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateStatisticsStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("StatsName", &self.stats_name);
        f.field("StatsType", &self.stats_type);
        f.field("Table", &self.table);
        f.field("Columns", &self.columns);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.stats_name.zero()
            && self.stats_type.zero()
            && self.table.zero()
            && self.columns.zero()
    }
}

impl Dump for CreateTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateTableStmt");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("TemporaryKeyword", &self.temporary_keyword);
        f.field("OnCommitDelete", &self.on_commit_delete);
        f.field("Table", &self.table);
        f.field("ReferTable", &self.refer_table);
        f.field("Cols", &self.cols);
        f.field("Constraints", &self.constraints);
        f.field("SplitIndex", &self.split_index);
        f.field("Options", &self.options);
        f.field("Partition", &self.partition);
        f.field("OnDuplicate", &self.on_duplicate);
        f.field("Select", &self.select);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.temporary_keyword.zero()
            && self.on_commit_delete.zero()
            && self.table.zero()
            && self.refer_table.zero()
            && self.cols.zero()
            && self.constraints.zero()
            && self.split_index.zero()
            && self.options.zero()
            && self.partition.zero()
            && self.on_duplicate.zero()
            && self.select.zero()
    }
}

impl Dump for CreateUserStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateUserStmt");
        f.field("IsCreateRole", &self.is_create_role);
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Specs", &self.specs);
        f.field("AuthTokenOrTLSOptions", &self.auth_token_or_tls_options);
        f.field("ResourceOptions", &self.resource_options);
        f.field("PasswordOrLockOptions", &self.password_or_lock_options);
        f.field(
            "CommentOrAttributeOption",
            &self.comment_or_attribute_option,
        );
        f.field("ResourceGroupNameOption", &self.resource_group_name_option);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.is_create_role.zero()
            && self.if_not_exists.zero()
            && self.specs.zero()
            && self.auth_token_or_tls_options.zero()
            && self.resource_options.zero()
            && self.password_or_lock_options.zero()
            && self.comment_or_attribute_option.zero()
            && self.resource_group_name_option.zero()
    }
}

impl Dump for CreateViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("CreateViewStmt");
        f.field("OrReplace", &self.or_replace);
        f.field("ViewName", &self.view_name);
        f.field("Cols", &self.cols);
        f.field("Select", &self.select);
        f.field("SchemaCols", &self.schema_cols);
        f.field("Algorithm", &self.algorithm);
        f.field("Definer", &self.definer);
        f.field("Security", &self.security);
        f.field("CheckOption", &self.check_option);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.or_replace.zero()
            && self.view_name.zero()
            && self.cols.zero()
            && self.select.zero()
            && self.schema_cols.zero()
            && self.algorithm.zero()
            && self.definer.zero()
            && self.security.zero()
            && self.check_option.zero()
    }
}

impl Dump for DatabaseOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DatabaseOption");
        f.field("Tp", &self.tp);
        f.field("Value", &self.value);
        f.field("UintValue", &self.uint_value);
        f.field("TiFlashReplica", &self.ti_flash_replica);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.value.zero()
            && self.uint_value.zero()
            && self.ti_flash_replica.zero()
    }
}

impl Dump for DeallocateStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DeallocateStmt");
        f.field("Name", &self.name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for DefaultExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DefaultExpr");
        f.field("Name", &self.name);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for DeleteStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DeleteStmt");
        f.field("TableRefs", &self.table_refs);
        f.field("Tables", &self.tables);
        f.field("Where", &self.where_);
        f.field("Order", &self.order);
        f.field("Limit", &self.limit);
        f.field("Priority", &self.priority);
        f.field("IgnoreErr", &self.ignore_err);
        f.field("Quick", &self.quick);
        f.field("IsMultiTable", &self.is_multi_table);
        f.field("BeforeFrom", &self.before_from);
        f.field("TableHints", &self.table_hints);
        f.field("With", &self.with);
        f.field("Returning", &self.returning);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table_refs.zero()
            && self.tables.zero()
            && self.where_.zero()
            && self.order.zero()
            && self.limit.zero()
            && self.priority.zero()
            && self.ignore_err.zero()
            && self.quick.zero()
            && self.is_multi_table.zero()
            && self.before_from.zero()
            && self.table_hints.zero()
            && self.with.zero()
            && self.returning.zero()
    }
}

impl Dump for DeleteTableList {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DeleteTableList");
        f.field("Tables", &self.tables);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tables.zero()
    }
}

impl Dump for DistributeTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DistributeTableStmt");
        f.field("Table", &self.table);
        f.field("PartitionNames", &self.partition_names);
        f.field("Rule", &self.rule);
        f.field("Engine", &self.engine);
        f.field("Timeout", &self.timeout);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero()
            && self.partition_names.zero()
            && self.rule.zero()
            && self.engine.zero()
            && self.timeout.zero()
    }
}

impl Dump for DoStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DoStmt");
        f.field("Exprs", &self.exprs);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.exprs.zero()
    }
}

impl Dump for DropAffinityTableGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropAffinityTableGroupStmt");
        f.field("IfExists", &self.if_exists);
        f.field("GroupName", &self.group_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.group_name.zero()
    }
}

impl Dump for DropBindingStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropBindingStmt");
        f.field("GlobalScope", &self.global_scope);
        f.field("OriginNode", &self.origin_node);
        f.field("HintedNode", &self.hinted_node);
        f.field("SQLDigests", &self.sql_digests);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.global_scope.zero()
            && self.origin_node.zero()
            && self.hinted_node.zero()
            && self.sql_digests.zero()
    }
}

impl Dump for DropDatabaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropDatabaseStmt");
        f.field("IfExists", &self.if_exists);
        f.field("Name", &self.name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.name.zero()
    }
}

impl Dump for DropIndexStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropIndexStmt");
        f.field("IfExists", &self.if_exists);
        f.field("IndexName", &self.index_name);
        f.field("Table", &self.table);
        f.field("LockAlg", &self.lock_alg);
        f.field("IsHypo", &self.is_hypo);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero()
            && self.index_name.zero()
            && self.table.zero()
            && self.lock_alg.zero()
            && self.is_hypo.zero()
    }
}

impl Dump for DropMaterializedViewLogStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropMaterializedViewLogStmt");
        f.field("IfExists", &self.if_exists);
        f.field("Table", &self.table);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.table.zero()
    }
}

impl Dump for DropMaterializedViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropMaterializedViewStmt");
        f.field("IfExists", &self.if_exists);
        f.field("ViewName", &self.view_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.view_name.zero()
    }
}

impl Dump for DropPlacementPolicyStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropPlacementPolicyStmt");
        f.field("IfExists", &self.if_exists);
        f.field("PolicyName", &self.policy_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.policy_name.zero()
    }
}

impl Dump for DropProcedureStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropProcedureStmt");
        f.field("IfExists", &self.if_exists);
        f.field("ProcedureName", &self.procedure_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.procedure_name.zero()
    }
}

impl Dump for DropQueryWatchStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropQueryWatchStmt");
        f.field("IntValue", &self.int_value);
        f.field("GroupNameStr", &self.group_name_str);
        f.field("GroupNameExpr", &self.group_name_expr);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.int_value.zero() && self.group_name_str.zero() && self.group_name_expr.zero()
    }
}

impl Dump for DropResourceGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropResourceGroupStmt");
        f.field("IfExists", &self.if_exists);
        f.field("ResourceGroupName", &self.resource_group_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.resource_group_name.zero()
    }
}

impl Dump for DropSequenceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropSequenceStmt");
        f.field("IfExists", &self.if_exists);
        f.field("Sequences", &self.sequences);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.sequences.zero()
    }
}

impl Dump for DropStatisticsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropStatisticsStmt");
        f.field("StatsName", &self.stats_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.stats_name.zero()
    }
}

impl Dump for DropStatsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropStatsStmt");
        f.field("Tables", &self.tables);
        f.field("PartitionNames", &self.partition_names);
        f.field("IsGlobalStats", &self.is_global_stats);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tables.zero() && self.partition_names.zero() && self.is_global_stats.zero()
    }
}

impl Dump for DropTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropTableStmt");
        f.field("IfExists", &self.if_exists);
        f.field("Tables", &self.tables);
        f.field("IsView", &self.is_view);
        f.field("TemporaryKeyword", &self.temporary_keyword);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero()
            && self.tables.zero()
            && self.is_view.zero()
            && self.temporary_keyword.zero()
    }
}

impl Dump for DropUserStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DropUserStmt");
        f.field("IfExists", &self.if_exists);
        f.field("IsDropRole", &self.is_drop_role);
        f.field("UserList", &self.user_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_exists.zero() && self.is_drop_role.zero() && self.user_list.zero()
    }
}

impl Dump for DynamicCalibrateResourceOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("DynamicCalibrateResourceOption");
        f.field("Tp", &self.tp);
        f.field("StrValue", &self.str_value);
        f.field("Ts", &self.ts);
        f.field("Unit", &self.unit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.str_value.zero() && self.ts.zero() && self.unit.zero()
    }
}

impl Dump for ExecuteStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ExecuteStmt");
        f.field("Name", &self.name);
        f.field("UsingVars", &self.using_vars);
        f.field("PrepStmtId", &self.prep_stmt_id);
        f.field("IdxInMulti", &self.idx_in_multi);
        f.field("FromGeneralStmt", &self.from_general_stmt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.using_vars.zero()
            && self.prep_stmt_id.zero()
            && self.idx_in_multi.zero()
            && self.from_general_stmt.zero()
    }
}

impl Dump for ExistsSubqueryExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ExistsSubqueryExpr");
        f.field("Sel", &self.sel);
        f.field("Not", &self.not);
        o.close();
        if !self.not {
            o.pos(self.pos);
        }
    }
    fn zero(&self) -> bool {
        self.sel.zero() && self.not.zero()
    }
}

impl Dump for ExplainForStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ExplainForStmt");
        f.field("Format", &self.format);
        f.field("ConnectionID", &self.connection_id);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.format.zero() && self.connection_id.zero()
    }
}

impl Dump for ExplainStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ExplainStmt");
        f.field("Stmt", &self.stmt);
        f.field("Format", &self.format);
        f.field("Analyze", &self.analyze);
        f.field("Explore", &self.explore);
        f.field("SQLDigest", &self.sql_digest);
        f.field("ReplayerFile", &self.replayer_file);
        f.field("PlanDigest", &self.plan_digest);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.stmt.zero()
            && self.format.zero()
            && self.analyze.zero()
            && self.explore.zero()
            && self.sql_digest.zero()
            && self.replayer_file.zero()
            && self.plan_digest.zero()
    }
}

impl Dump for FTSQueryFieldExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FTSQueryFieldExpr");
        f.field("Expr", &self.expr);
        f.field("ParserName", &self.parser_name);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.parser_name.zero()
    }
}

impl Dump for FieldItem {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FieldItem");
        f.field("Type", &self.type_);
        f.field("Value", &self.value);
        f.field("OptEnclosed", &self.opt_enclosed);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.value.zero() && self.opt_enclosed.zero()
    }
}

impl Dump for FieldList {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FieldList");
        f.field("Fields", &self.fields);
        o.close();
    }
    fn zero(&self) -> bool {
        self.fields.zero()
    }
}

impl Dump for FieldsClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FieldsClause");
        f.field("Terminated", &self.terminated);
        f.field("Enclosed", &self.enclosed);
        f.field("Escaped", &self.escaped);
        f.field("OptEnclosed", &self.opt_enclosed);
        f.field("DefinedNullBy", &self.defined_null_by);
        f.field("NullValueOptEnclosed", &self.null_value_opt_enclosed);
        o.close();
    }
    fn zero(&self) -> bool {
        self.terminated.zero()
            && self.enclosed.zero()
            && self.escaped.zero()
            && self.opt_enclosed.zero()
            && self.defined_null_by.zero()
            && self.null_value_opt_enclosed.zero()
    }
}

impl Dump for FlashBackDatabaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FlashBackDatabaseStmt");
        f.field("DBName", &self.db_name);
        f.field("NewName", &self.new_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.db_name.zero() && self.new_name.zero()
    }
}

impl Dump for FlashBackTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FlashBackTableStmt");
        f.field("Table", &self.table);
        f.field("NewName", &self.new_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.new_name.zero()
    }
}

impl Dump for FlashBackToTimestampStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FlashBackToTimestampStmt");
        f.field("FlashbackTS", &self.flashback_ts);
        f.field("FlashbackTSO", &self.flashback_tso);
        f.field("Tables", &self.tables);
        f.field("DBName", &self.db_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.flashback_ts.zero()
            && self.flashback_tso.zero()
            && self.tables.zero()
            && self.db_name.zero()
    }
}

impl Dump for FloatOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FloatOpt");
        f.field("Flen", &self.flen);
        f.field("Decimal", &self.decimal);
        o.close();
    }
    fn zero(&self) -> bool {
        self.flen.zero() && self.decimal.zero()
    }
}

impl Dump for FlushStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FlushStmt");
        f.field("Tp", &self.tp);
        f.field("NoWriteToBinLog", &self.no_write_to_bin_log);
        f.field("LogType", &self.log_type);
        f.field("Tables", &self.tables);
        f.field("ReadLock", &self.read_lock);
        f.field("Plugins", &self.plugins);
        f.field("IsCluster", &self.is_cluster);
        f.field("FlushObjects", &self.flush_objects);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.no_write_to_bin_log.zero()
            && self.log_type.zero()
            && self.tables.zero()
            && self.read_lock.zero()
            && self.plugins.zero()
            && self.is_cluster.zero()
            && self.flush_objects.zero()
    }
}

impl Dump for FrameBound {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FrameBound");
        f.field("Type", &self.type_);
        f.field("UnBounded", &self.un_bounded);
        f.field("Expr", &self.expr);
        f.field("Unit", &self.unit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.un_bounded.zero() && self.expr.zero() && self.unit.zero()
    }
}

impl Dump for FrameClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FrameClause");
        f.field("Type", &self.type_);
        f.field("Extent", &self.extent);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.extent.zero()
    }
}

impl Dump for FrameExtent {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FrameExtent");
        f.field("Start", &self.start);
        f.field("End", &self.end);
        o.close();
    }
    fn zero(&self) -> bool {
        self.start.zero() && self.end.zero()
    }
}

impl Dump for FullTextIndexPartSpecification {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FullTextIndexPartSpecification");
        f.field("Column", &self.column);
        f.field("ParserSpecs", &self.parser_specs);
        o.close();
    }
    fn zero(&self) -> bool {
        self.column.zero() && self.parser_specs.zero()
    }
}

impl Dump for FullTextNgramParserParams {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FullTextNgramParserParams");
        f.field("MinGram", &self.min_gram);
        f.field("MaxGram", &self.max_gram);
        f.field("Granularity", &self.granularity);
        f.field("LowerCase", &self.lower_case);
        o.close();
    }
    fn zero(&self) -> bool {
        self.min_gram.zero()
            && self.max_gram.zero()
            && self.granularity.zero()
            && self.lower_case.zero()
    }
}

impl Dump for FullTextParserSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FullTextParserSpec");
        f.field("ParserName", &self.parser_name);
        f.field("ParserType", &self.parser_type);
        f.field("Ngram", &self.ngram);
        f.field("PathHierarchy", &self.path_hierarchy);
        f.field("noBackslashEscapes", &self.no_backslash_escapes);
        o.close();
    }
    fn zero(&self) -> bool {
        self.parser_name.zero()
            && self.parser_type.zero()
            && self.ngram.zero()
            && self.path_hierarchy.zero()
            && self.no_backslash_escapes.zero()
    }
}

impl Dump for FullTextPathHierarchyParserParams {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FullTextPathHierarchyParserParams");
        f.field("Delimiter", &self.delimiter);
        o.close();
    }
    fn zero(&self) -> bool {
        self.delimiter.zero()
    }
}

impl Dump for FuncCallExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FuncCallExpr");
        f.field("Tp", &self.tp);
        f.field("Schema", &self.schema);
        f.field("FnName", &self.fn_name);
        f.field("Args", &self.args);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.schema.zero() && self.fn_name.zero() && self.args.zero()
    }
}

impl Dump for FuncCastExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("FuncCastExpr");
        f.field("Expr", &self.expr);
        f.field("Tp", &self.tp);
        f.field("FunctionType", &self.function_type);
        f.field("ExplicitCharSet", &self.explicit_char_set);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero()
            && self.tp.zero()
            && self.function_type.zero()
            && self.explicit_char_set.zero()
    }
}

impl Dump for GetFormatSelectorExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GetFormatSelectorExpr");
        f.field("Selector", &self.selector);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.selector.zero()
    }
}

impl Dump for GrantLevel {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GrantLevel");
        f.field("Level", &self.level);
        f.field("DBName", &self.db_name);
        f.field("TableName", &self.table_name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.level.zero() && self.db_name.zero() && self.table_name.zero()
    }
}

impl Dump for GrantProxyStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GrantProxyStmt");
        f.field("LocalUser", &self.local_user);
        f.field("ExternalUsers", &self.external_users);
        f.field("WithGrant", &self.with_grant);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.local_user.zero() && self.external_users.zero() && self.with_grant.zero()
    }
}

impl Dump for GrantRoleStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GrantRoleStmt");
        f.field("Roles", &self.roles);
        f.field("Users", &self.users);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.roles.zero() && self.users.zero()
    }
}

impl Dump for GrantStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GrantStmt");
        f.field("Privs", &self.privs);
        f.field("ObjectType", &self.object_type);
        f.field("Level", &self.level);
        f.field("Users", &self.users);
        f.field("AuthTokenOrTLSOptions", &self.auth_token_or_tls_options);
        f.field("WithGrant", &self.with_grant);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.privs.zero()
            && self.object_type.zero()
            && self.level.zero()
            && self.users.zero()
            && self.auth_token_or_tls_options.zero()
            && self.with_grant.zero()
    }
}

impl Dump for GroupByClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("GroupByClause");
        f.field("Items", &self.items);
        f.field("Rollup", &self.rollup);
        o.close();
    }
    fn zero(&self) -> bool {
        self.items.zero() && self.rollup.zero()
    }
}

impl Dump for HandleRange {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HandleRange");
        f.field("Begin", &self.begin);
        f.field("End", &self.end);
        o.close();
    }
    fn zero(&self) -> bool {
        self.begin.zero() && self.end.zero()
    }
}

impl Dump for HavingClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HavingClause");
        f.field("Expr", &self.expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.expr.zero()
    }
}

impl Dump for HelpStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HelpStmt");
        f.field("Topic", &self.topic);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.topic.zero()
    }
}

impl Dump for HintSetVar {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HintSetVar");
        f.field("VarName", &self.var_name);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.var_name.zero() && self.value.zero()
    }
}

impl Dump for HintTable {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HintTable");
        f.field("DBName", &self.db_name);
        f.field("TableName", &self.table_name);
        f.field("QBName", &self.qb_name);
        f.field("PartitionList", &self.partition_list);
        o.close();
    }
    fn zero(&self) -> bool {
        self.db_name.zero()
            && self.table_name.zero()
            && self.qb_name.zero()
            && self.partition_list.zero()
    }
}

impl Dump for HintTimeRange {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("HintTimeRange");
        f.field("From", &self.from);
        f.field("To", &self.to);
        o.close();
    }
    fn zero(&self) -> bool {
        self.from.zero() && self.to.zero()
    }
}

impl Dump for ImportIntoActionStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ImportIntoActionStmt");
        f.field("Tp", &self.tp);
        f.field("JobID", &self.job_id);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.job_id.zero()
    }
}

impl Dump for ImportIntoStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ImportIntoStmt");
        f.field("Table", &self.table);
        f.field("ColumnsAndUserVars", &self.columns_and_user_vars);
        f.field("ColumnAssignments", &self.column_assignments);
        f.field("Path", &self.path);
        f.field("Format", &self.format);
        f.field("Options", &self.options);
        f.field("Select", &self.select);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero()
            && self.columns_and_user_vars.zero()
            && self.column_assignments.zero()
            && self.path.zero()
            && self.format.zero()
            && self.options.zero()
            && self.select.zero()
    }
}

impl Dump for IndexHint {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IndexHint");
        f.field("IndexNames", &self.index_names);
        f.field("HintType", &self.hint_type);
        f.field("HintScope", &self.hint_scope);
        o.close();
    }
    fn zero(&self) -> bool {
        self.index_names.zero() && self.hint_type.zero() && self.hint_scope.zero()
    }
}

impl Dump for IndexLockAndAlgorithm {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IndexLockAndAlgorithm");
        f.field("LockTp", &self.lock_tp);
        f.field("AlgorithmTp", &self.algorithm_tp);
        o.close();
    }
    fn zero(&self) -> bool {
        self.lock_tp.zero() && self.algorithm_tp.zero()
    }
}

impl Dump for IndexOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IndexOption");
        f.field("KeyBlockSize", &self.key_block_size);
        f.field("Tp", &self.tp);
        f.field("Comment", &self.comment);
        f.field("FullTextParser", &self.full_text_parser);
        f.field("ParserName", &self.parser_name);
        f.field("Visibility", &self.visibility);
        f.field("PrimaryKeyTp", &self.primary_key_tp);
        f.field("Global", &self.global);
        f.field("SplitOpt", &self.split_opt);
        f.field("AutoPreSplit", &self.auto_pre_split);
        f.field("SecondaryEngineAttr", &self.secondary_engine_attr);
        f.field(
            "AddColumnarReplicaOnDemand",
            &self.add_columnar_replica_on_demand,
        );
        f.field("Condition", &self.condition);
        o.close();
    }
    fn zero(&self) -> bool {
        self.key_block_size.zero()
            && self.tp.zero()
            && self.comment.zero()
            && self.full_text_parser.zero()
            && self.parser_name.zero()
            && self.visibility.zero()
            && self.primary_key_tp.zero()
            && self.global.zero()
            && self.split_opt.zero()
            && self.auto_pre_split.zero()
            && self.secondary_engine_attr.zero()
            && self.add_columnar_replica_on_demand.zero()
            && self.condition.zero()
    }
}

impl Dump for IndexPartSpecification {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IndexPartSpecification");
        f.field("Column", &self.column);
        f.field("Length", &self.length);
        f.field("Desc", &self.desc);
        f.field("Expr", &self.expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.column.zero() && self.length.zero() && self.desc.zero() && self.expr.zero()
    }
}

impl Dump for InsertStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("InsertStmt");
        f.field("IsReplace", &self.is_replace);
        f.field("IgnoreErr", &self.ignore_err);
        f.field("Table", &self.table);
        f.field("Columns", &self.columns);
        f.field("Lists", &self.lists);
        f.field("Setlist", &self.setlist);
        f.field("Priority", &self.priority);
        f.field("OnDuplicate", &self.on_duplicate);
        f.field("Select", &self.select);
        f.field("TableHints", &self.table_hints);
        f.field("PartitionNames", &self.partition_names);
        f.field("Returning", &self.returning);
        f.field("RowAlias", &self.row_alias);
        f.field("ColumnAliases", &self.column_aliases);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.is_replace.zero()
            && self.ignore_err.zero()
            && self.table.zero()
            && self.columns.zero()
            && self.lists.zero()
            && self.setlist.zero()
            && self.priority.zero()
            && self.on_duplicate.zero()
            && self.select.zero()
            && self.table_hints.zero()
            && self.partition_names.zero()
            && self.returning.zero()
            && self.row_alias.zero()
            && self.column_aliases.zero()
    }
}

impl Dump for IsNullExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IsNullExpr");
        f.field("Expr", &self.expr);
        f.field("Not", &self.not);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.not.zero()
    }
}

impl Dump for IsTruthExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("IsTruthExpr");
        f.field("Expr", &self.expr);
        f.field("Not", &self.not);
        f.field("True", &self.true_);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.not.zero() && self.true_.zero()
    }
}

impl Dump for JSONSumCrc32Expr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("JSONSumCrc32Expr");
        f.field("Expr", &self.expr);
        f.field("Tp", &self.tp);
        f.field("ExplicitCharSet", &self.explicit_char_set);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.tp.zero() && self.explicit_char_set.zero()
    }
}

impl Dump for Join {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("Join");
        f.field("Left", &self.left);
        f.field("Right", &self.right);
        f.field("Tp", &self.tp);
        f.field("On", &self.on);
        f.field("Using", &self.using);
        f.field("NaturalJoin", &self.natural_join);
        f.field("StraightJoin", &self.straight_join);
        f.field("ExplicitParens", &self.explicit_parens);
        o.close();
    }
    fn zero(&self) -> bool {
        self.left.zero()
            && self.right.zero()
            && self.tp.zero()
            && self.on.zero()
            && self.using.zero()
            && self.natural_join.zero()
            && self.straight_join.zero()
            && self.explicit_parens.zero()
    }
}

impl Dump for KillStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("KillStmt");
        f.field("Query", &self.query);
        f.field("ConnectionID", &self.connection_id);
        f.field("TiDBExtension", &self.tidb_extension);
        f.field("Expr", &self.expr);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.query.zero()
            && self.connection_id.zero()
            && self.tidb_extension.zero()
            && self.expr.zero()
    }
}

impl Dump for Limit {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("Limit");
        f.field("Count", &self.count);
        f.field("Offset", &self.offset);
        o.close();
    }
    fn zero(&self) -> bool {
        self.count.zero() && self.offset.zero()
    }
}

impl Dump for LimitSimple {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LimitSimple");
        f.field("Count", &self.count);
        f.field("Offset", &self.offset);
        o.close();
    }
    fn zero(&self) -> bool {
        self.count.zero() && self.offset.zero()
    }
}

impl Dump for LinesClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LinesClause");
        f.field("Starting", &self.starting);
        f.field("Terminated", &self.terminated);
        o.close();
    }
    fn zero(&self) -> bool {
        self.starting.zero() && self.terminated.zero()
    }
}

impl Dump for LoadDataOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LoadDataOpt");
        f.field("Name", &self.name);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.value.zero()
    }
}

impl Dump for LoadDataStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LoadDataStmt");
        f.field("LowPriority", &self.low_priority);
        f.field("FileLocRef", &self.file_loc_ref);
        f.field("Path", &self.path);
        f.field("Format", &self.format);
        f.field("OnDuplicate", &self.on_duplicate);
        f.field("Table", &self.table);
        f.field("Charset", &self.charset);
        f.field("Columns", &self.columns);
        f.field("FieldsInfo", &self.fields_info);
        f.field("LinesInfo", &self.lines_info);
        f.field("IgnoreLines", &self.ignore_lines);
        f.field("ColumnAssignments", &self.column_assignments);
        f.field("Options", &self.options);
        f.field("ColumnsAndUserVars", &self.columns_and_user_vars);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.low_priority.zero()
            && self.file_loc_ref.zero()
            && self.path.zero()
            && self.format.zero()
            && self.on_duplicate.zero()
            && self.table.zero()
            && self.charset.zero()
            && self.columns.zero()
            && self.fields_info.zero()
            && self.lines_info.zero()
            && self.ignore_lines.zero()
            && self.column_assignments.zero()
            && self.options.zero()
            && self.columns_and_user_vars.zero()
    }
}

impl Dump for LoadStatsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LoadStatsStmt");
        f.field("Path", &self.path);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.path.zero()
    }
}

impl Dump for LockStatsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LockStatsStmt");
        f.field("Tables", &self.tables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tables.zero()
    }
}

impl Dump for LockTablesStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("LockTablesStmt");
        f.field("TableLocks", &self.table_locks);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table_locks.zero()
    }
}

impl Dump for MLogAccumulationAlertClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("MLogAccumulationAlertClause");
        f.field("Rows", &self.rows);
        o.close();
    }
    fn zero(&self) -> bool {
        self.rows.zero()
    }
}

impl Dump for MLogPurgeClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("MLogPurgeClause");
        f.field("Immediate", &self.immediate);
        f.field("StartWith", &self.start_with);
        f.field("Next", &self.next);
        o.close();
    }
    fn zero(&self) -> bool {
        self.immediate.zero() && self.start_with.zero() && self.next.zero()
    }
}

impl Dump for MViewRefreshClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("MViewRefreshClause");
        f.field("Method", &self.method);
        f.field("StartWith", &self.start_with);
        f.field("Next", &self.next);
        o.close();
    }
    fn zero(&self) -> bool {
        self.method.zero() && self.start_with.zero() && self.next.zero()
    }
}

impl Dump for MaskingPolicyState {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("MaskingPolicyState");
        f.field("Enabled", &self.enabled);
        f.field("Explicit", &self.explicit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.enabled.zero() && self.explicit.zero()
    }
}

impl Dump for MatchAgainst {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("MatchAgainst");
        f.field("ColumnNames", &self.column_names);
        f.field("Against", &self.against);
        f.field("Modifier", &self.modifier);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.column_names.zero() && self.against.zero() && self.modifier.zero()
    }
}

impl Dump for MaxValueExpr {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("MaxValueExpr");
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for NonTransactionalDMLStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("NonTransactionalDMLStmt");
        f.field("DryRun", &self.dry_run);
        f.field("ShardColumn", &self.shard_column);
        f.field("Limit", &self.limit);
        f.field("DMLStmt", &self.dml_stmt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.dry_run.zero() && self.shard_column.zero() && self.limit.zero() && self.dml_stmt.zero()
    }
}

impl Dump for NullString {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("NullString");
        f.field("String", &self.string);
        f.field("Empty", &self.empty);
        o.close();
    }
    fn zero(&self) -> bool {
        self.string.zero() && self.empty.zero()
    }
}

impl Dump for OnCondition {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OnCondition");
        f.field("Expr", &self.expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.expr.zero()
    }
}

impl Dump for OnDeleteOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OnDeleteOpt");
        f.field("ReferOpt", &self.refer_opt);
        o.close();
    }
    fn zero(&self) -> bool {
        self.refer_opt.zero()
    }
}

impl Dump for OnUpdateOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OnUpdateOpt");
        f.field("ReferOpt", &self.refer_opt);
        o.close();
    }
    fn zero(&self) -> bool {
        self.refer_opt.zero()
    }
}

impl Dump for OptBinary {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OptBinary");
        f.field("IsBinary", &self.is_binary);
        f.field("Charset", &self.charset);
        o.close();
    }
    fn zero(&self) -> bool {
        self.is_binary.zero() && self.charset.zero()
    }
}

impl Dump for OptimizeTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OptimizeTableStmt");
        f.field("NoWriteToBinLog", &self.no_write_to_bin_log);
        f.field("Tables", &self.tables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.no_write_to_bin_log.zero() && self.tables.zero()
    }
}

impl Dump for OrderByClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("OrderByClause");
        f.field("Items", &self.items);
        f.field("ForUnion", &self.for_union);
        o.close();
    }
    fn zero(&self) -> bool {
        self.items.zero() && self.for_union.zero()
    }
}

impl Dump for ParenthesesExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ParenthesesExpr");
        f.field("Expr", &self.expr);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero()
    }
}

impl Dump for PartitionByClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionByClause");
        f.field("Items", &self.items);
        o.close();
    }
    fn zero(&self) -> bool {
        self.items.zero()
    }
}

impl Dump for PartitionDefinition {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionDefinition");
        f.field("Name", &self.name);
        f.field("Clause", &self.clause);
        f.field("Options", &self.options);
        f.field("Sub", &self.sub);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.clause.zero() && self.options.zero() && self.sub.zero()
    }
}

impl Dump for PartitionDefinitionClauseHistory {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionDefinitionClauseHistory");
        f.field("Current", &self.current);
        o.close();
    }
    fn zero(&self) -> bool {
        self.current.zero()
    }
}

impl Dump for PartitionDefinitionClauseIn {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionDefinitionClauseIn");
        f.field("Values", &self.values);
        o.close();
    }
    fn zero(&self) -> bool {
        self.values.zero()
    }
}

impl Dump for PartitionDefinitionClauseLessThan {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionDefinitionClauseLessThan");
        f.field("Exprs", &self.exprs);
        o.close();
    }
    fn zero(&self) -> bool {
        self.exprs.zero()
    }
}

impl Dump for PartitionDefinitionClauseNone {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("PartitionDefinitionClauseNone");
        o.close();
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for PartitionInterval {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionInterval");
        f.field("IntervalExpr", &self.interval_expr);
        f.field("FirstRangeEnd", &self.first_range_end);
        f.field("LastRangeEnd", &self.last_range_end);
        f.field("MaxValPart", &self.max_val_part);
        f.field("NullPart", &self.null_part);
        o.close();
    }
    fn zero(&self) -> bool {
        self.interval_expr.zero()
            && self.first_range_end.zero()
            && self.last_range_end.zero()
            && self.max_val_part.zero()
            && self.null_part.zero()
    }
}

impl Dump for PartitionIntervalExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionIntervalExpr");
        f.field("Expr", &self.expr);
        f.field("TimeUnit", &self.time_unit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.time_unit.zero()
    }
}

impl Dump for PartitionKeyAlgorithm {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionKeyAlgorithm");
        f.field("Type", &self.type_);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero()
    }
}

impl Dump for PartitionMethod {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionMethod");
        f.field("Tp", &self.tp);
        f.field("Linear", &self.linear);
        f.field("Expr", &self.expr);
        f.field("ColumnNames", &self.column_names);
        f.field("Unit", &self.unit);
        f.field("Limit", &self.limit);
        f.field("Num", &self.num);
        f.field("KeyAlgorithm", &self.key_algorithm);
        f.field("Interval", &self.interval);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.linear.zero()
            && self.expr.zero()
            && self.column_names.zero()
            && self.unit.zero()
            && self.limit.zero()
            && self.num.zero()
            && self.key_algorithm.zero()
            && self.interval.zero()
    }
}

impl Dump for PartitionOptions {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PartitionOptions");
        f.field("PartitionMethod", &self.partition_method);
        f.field("Sub", &self.sub);
        f.field("Definitions", &self.definitions);
        f.field("UpdateIndexes", &self.update_indexes);
        o.close();
    }
    fn zero(&self) -> bool {
        self.partition_method.zero()
            && self.sub.zero()
            && self.definitions.zero()
            && self.update_indexes.zero()
    }
}

impl Dump for PasswordOrLockOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PasswordOrLockOption");
        f.field("Type", &self.type_);
        f.field("Count", &self.count);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.count.zero()
    }
}

impl Dump for PatternInExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PatternInExpr");
        f.field("Expr", &self.expr);
        f.field("List", &self.list);
        f.field("Not", &self.not);
        f.field("Sel", &self.sel);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.list.zero() && self.not.zero() && self.sel.zero()
    }
}

impl Dump for PatternLikeOrIlikeExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PatternLikeOrIlikeExpr");
        f.field("Expr", &self.expr);
        f.field("Pattern", &self.pattern);
        f.field("Not", &self.not);
        f.field("IsLike", &self.is_like);
        f.field("Escape", &self.escape);
        f.field("EscapeExplicit", &self.escape_explicit);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero()
            && self.pattern.zero()
            && self.not.zero()
            && self.is_like.zero()
            && self.escape.zero()
            && self.escape_explicit.zero()
    }
}

impl Dump for PatternRegexpExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PatternRegexpExpr");
        f.field("Expr", &self.expr);
        f.field("Pattern", &self.pattern);
        f.field("Not", &self.not);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.pattern.zero() && self.not.zero()
    }
}

impl Dump for PlacementOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PlacementOption");
        f.field("Tp", &self.tp);
        f.field("StrValue", &self.str_value);
        f.field("UintValue", &self.uint_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.str_value.zero() && self.uint_value.zero()
    }
}

impl Dump for PlanReplayerStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PlanReplayerStmt");
        f.field("Stmt", &self.stmt);
        f.field("Analyze", &self.analyze);
        f.field("Load", &self.load);
        f.field("HistoricalStatsInfo", &self.historical_stats_info);
        f.field("Capture", &self.capture);
        f.field("Remove", &self.remove);
        f.field("SQLDigest", &self.sql_digest);
        f.field("PlanDigest", &self.plan_digest);
        f.field("File", &self.file);
        f.field("StmtList", &self.stmt_list);
        f.field("Where", &self.where_);
        f.field("OrderBy", &self.order_by);
        f.field("Limit", &self.limit);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.stmt.zero()
            && self.analyze.zero()
            && self.load.zero()
            && self.historical_stats_info.zero()
            && self.capture.zero()
            && self.remove.zero()
            && self.sql_digest.zero()
            && self.plan_digest.zero()
            && self.file.zero()
            && self.stmt_list.zero()
            && self.where_.zero()
            && self.order_by.zero()
            && self.limit.zero()
    }
}

impl Dump for PositionExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PositionExpr");
        f.field("N", &self.n);
        f.field("P", &self.p);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.n.zero() && self.p.zero()
    }
}

impl Dump for PrepareStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PrepareStmt");
        f.field("Name", &self.name);
        f.field("SQLText", &self.sql_text);
        f.field("SQLVar", &self.sql_var);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.sql_text.zero() && self.sql_var.zero()
    }
}

impl Dump for PrivElem {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PrivElem");
        f.field("Priv", &self.priv_);
        f.field("Cols", &self.cols);
        f.field("Name", &self.name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.priv_.zero() && self.cols.zero() && self.name.zero()
    }
}

impl Dump for ProcedureBlock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureBlock");
        f.field("ProcedureVars", &self.procedure_vars);
        f.field("ProcedureProcStmts", &self.procedure_proc_stmts);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_vars.zero() && self.procedure_proc_stmts.zero()
    }
}

impl Dump for ProcedureCloseCur {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureCloseCur");
        f.field("CurName", &self.cur_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.cur_name.zero()
    }
}

impl Dump for ProcedureCursor {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureCursor");
        f.field("ProcedureDeclInfo", &self.procedure_decl_info);
        f.field("CurName", &self.cur_name);
        f.field("Selectstring", &self.selectstring);
        o.close();
    }
    fn zero(&self) -> bool {
        self.procedure_decl_info.zero() && self.cur_name.zero() && self.selectstring.zero()
    }
}

impl Dump for ProcedureDecl {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureDecl");
        f.field("ProcedureDeclInfo", &self.procedure_decl_info);
        f.field("DeclNames", &self.decl_names);
        f.field("DeclType", &self.decl_type);
        f.field("DeclDefault", &self.decl_default);
        o.close();
    }
    fn zero(&self) -> bool {
        self.procedure_decl_info.zero()
            && self.decl_names.zero()
            && self.decl_type.zero()
            && self.decl_default.zero()
    }
}

impl Dump for ProcedureDeclInfo {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("ProcedureDeclInfo");
        o.close();
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for ProcedureElseBlock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureElseBlock");
        f.field("ProcedureIfStmts", &self.procedure_if_stmts);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_if_stmts.zero()
    }
}

impl Dump for ProcedureElseIfBlock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureElseIfBlock");
        f.field("ProcedureIfStmt", &self.procedure_if_stmt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_if_stmt.zero()
    }
}

impl Dump for ProcedureErrorCon {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureErrorCon");
        f.field("ProcedureErrorCondition", &self.procedure_error_condition);
        f.field("ErrorCon", &self.error_con);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_error_condition.zero() && self.error_con.zero()
    }
}

impl Dump for ProcedureErrorCondition {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("ProcedureErrorCondition");
        o.close();
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for ProcedureErrorControl {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureErrorControl");
        f.field("ProcedureDeclInfo", &self.procedure_decl_info);
        f.field("ControlHandle", &self.control_handle);
        f.field("ErrorCon", &self.error_con);
        f.field("Operate", &self.operate);
        o.close();
    }
    fn zero(&self) -> bool {
        self.procedure_decl_info.zero()
            && self.control_handle.zero()
            && self.error_con.zero()
            && self.operate.zero()
    }
}

impl Dump for ProcedureErrorState {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureErrorState");
        f.field("ProcedureErrorCondition", &self.procedure_error_condition);
        f.field("CodeStatus", &self.code_status);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_error_condition.zero() && self.code_status.zero()
    }
}

impl Dump for ProcedureErrorVal {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureErrorVal");
        f.field("ProcedureErrorCondition", &self.procedure_error_condition);
        f.field("ErrorNum", &self.error_num);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.procedure_error_condition.zero() && self.error_num.zero()
    }
}

impl Dump for ProcedureFetchInto {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureFetchInto");
        f.field("CurName", &self.cur_name);
        f.field("Variables", &self.variables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.cur_name.zero() && self.variables.zero()
    }
}

impl Dump for ProcedureIfBlock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureIfBlock");
        f.field("IfExpr", &self.if_expr);
        f.field("ProcedureIfStmts", &self.procedure_if_stmts);
        f.field("ProcedureElseStmt", &self.procedure_else_stmt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_expr.zero() && self.procedure_if_stmts.zero() && self.procedure_else_stmt.zero()
    }
}

impl Dump for ProcedureIfInfo {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureIfInfo");
        f.field("IfBody", &self.if_body);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_body.zero()
    }
}

impl Dump for ProcedureInfo {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureInfo");
        f.field("IfNotExists", &self.if_not_exists);
        f.field("ProcedureName", &self.procedure_name);
        f.field("ProcedureParam", &self.procedure_param);
        f.field("ProcedureBody", &self.procedure_body);
        f.field("ProcedureParamStr", &self.procedure_param_str);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.if_not_exists.zero()
            && self.procedure_name.zero()
            && self.procedure_param.zero()
            && self.procedure_body.zero()
            && self.procedure_param_str.zero()
    }
}

impl Dump for ProcedureJump {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureJump");
        f.field("Name", &self.name);
        f.field("IsLeave", &self.is_leave);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.is_leave.zero()
    }
}

impl Dump for ProcedureLabelBlock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureLabelBlock");
        f.field("LabelName", &self.label_name);
        f.field("Block", &self.block);
        f.field("LabelError", &self.label_error);
        f.field("LabelEnd", &self.label_end);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.label_name.zero()
            && self.block.zero()
            && self.label_error.zero()
            && self.label_end.zero()
    }
}

impl Dump for ProcedureLabelLoop {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureLabelLoop");
        f.field("LabelName", &self.label_name);
        f.field("Block", &self.block);
        f.field("LabelError", &self.label_error);
        f.field("LabelEnd", &self.label_end);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.label_name.zero()
            && self.block.zero()
            && self.label_error.zero()
            && self.label_end.zero()
    }
}

impl Dump for ProcedureOpenCur {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureOpenCur");
        f.field("CurName", &self.cur_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.cur_name.zero()
    }
}

impl Dump for ProcedureRepeatStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureRepeatStmt");
        f.field("Body", &self.body);
        f.field("Condition", &self.condition);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.body.zero() && self.condition.zero()
    }
}

impl Dump for ProcedureWhileStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ProcedureWhileStmt");
        f.field("Condition", &self.condition);
        f.field("Body", &self.body);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.condition.zero() && self.body.zero()
    }
}

impl Dump for PurgeMaterializedViewLogStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("PurgeMaterializedViewLogStmt");
        f.field("Table", &self.table);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero()
    }
}

impl Dump for QueryWatchOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("QueryWatchOption");
        f.field("Tp", &self.tp);
        f.field("ResourceGroupOption", &self.resource_group_option);
        f.field("ActionOption", &self.action_option);
        f.field("TextOption", &self.text_option);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.resource_group_option.zero()
            && self.action_option.zero()
            && self.text_option.zero()
    }
}

impl Dump for QueryWatchResourceGroupOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("QueryWatchResourceGroupOption");
        f.field("GroupNameStr", &self.group_name_str);
        f.field("GroupNameExpr", &self.group_name_expr);
        o.close();
    }
    fn zero(&self) -> bool {
        self.group_name_str.zero() && self.group_name_expr.zero()
    }
}

impl Dump for QueryWatchTextOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("QueryWatchTextOption");
        f.field("Type", &self.type_);
        f.field("PatternExpr", &self.pattern_expr);
        f.field("TypeSpecified", &self.type_specified);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.pattern_expr.zero() && self.type_specified.zero()
    }
}

impl Dump for RecommendIndexOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RecommendIndexOption");
        f.field("Option", &self.option);
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.option.zero() && self.value.zero()
    }
}

impl Dump for RecommendIndexStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RecommendIndexStmt");
        f.field("Action", &self.action);
        f.field("SQL", &self.sql);
        f.field("ID", &self.id);
        f.field("Options", &self.options);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.action.zero() && self.sql.zero() && self.id.zero() && self.options.zero()
    }
}

impl Dump for RecoverTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RecoverTableStmt");
        f.field("JobID", &self.job_id);
        f.field("Table", &self.table);
        f.field("JobNum", &self.job_num);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.job_id.zero() && self.table.zero() && self.job_num.zero()
    }
}

impl Dump for ReferenceDef {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ReferenceDef");
        f.field("Table", &self.table);
        f.field("IndexPartSpecifications", &self.index_part_specifications);
        f.field("OnDelete", &self.on_delete);
        f.field("OnUpdate", &self.on_update);
        f.field("Match", &self.match_);
        o.close();
    }
    fn zero(&self) -> bool {
        self.table.zero()
            && self.index_part_specifications.zero()
            && self.on_delete.zero()
            && self.on_update.zero()
            && self.match_.zero()
    }
}

impl Dump for RefreshMaterializedViewStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RefreshMaterializedViewStmt");
        f.field("ViewName", &self.view_name);
        f.field("WithAsyncMode", &self.with_async_mode);
        f.field("Type", &self.type_);
        f.field("CompleteType", &self.complete_type);
        f.field("ObserveType", &self.observe_type);
        f.field("AsOf", &self.as_of);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.view_name.zero()
            && self.with_async_mode.zero()
            && self.type_.zero()
            && self.complete_type.zero()
            && self.observe_type.zero()
            && self.as_of.zero()
    }
}

impl Dump for RefreshStatsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RefreshStatsStmt");
        f.field("RefreshObjects", &self.refresh_objects);
        f.field("RefreshMode", &self.refresh_mode);
        f.field("IsClusterWide", &self.is_cluster_wide);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.refresh_objects.zero() && self.refresh_mode.zero() && self.is_cluster_wide.zero()
    }
}

impl Dump for ReleaseSavepointStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ReleaseSavepointStmt");
        f.field("Name", &self.name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for RenameTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RenameTableStmt");
        f.field("TableToTables", &self.table_to_tables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table_to_tables.zero()
    }
}

impl Dump for RenameUserStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RenameUserStmt");
        f.field("UserToUsers", &self.user_to_users);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.user_to_users.zero()
    }
}

impl Dump for RepairAffinityTableGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RepairAffinityTableGroupStmt");
        f.field("GroupName", &self.group_name);
        f.field("Force", &self.force);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.group_name.zero() && self.force.zero()
    }
}

impl Dump for RepairTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RepairTableStmt");
        f.field("Table", &self.table);
        f.field("CreateStmt", &self.create_stmt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.create_stmt.zero()
    }
}

impl Dump for ResourceGroupBackgroundOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupBackgroundOption");
        f.field("Type", &self.type_);
        f.field("StrValue", &self.str_value);
        f.field("UintValue", &self.uint_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.str_value.zero() && self.uint_value.zero()
    }
}

impl Dump for ResourceGroupNameOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupNameOption");
        f.field("Value", &self.value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.value.zero()
    }
}

impl Dump for ResourceGroupOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupOption");
        f.field("Tp", &self.tp);
        f.field("StrValue", &self.str_value);
        f.field("UintValue", &self.uint_value);
        f.field("Burstable", &self.burstable);
        f.field("RunawayOptionList", &self.runaway_option_list);
        f.field("BackgroundOptions", &self.background_options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.str_value.zero()
            && self.uint_value.zero()
            && self.burstable.zero()
            && self.runaway_option_list.zero()
            && self.background_options.zero()
    }
}

impl Dump for ResourceGroupRunawayActionOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupRunawayActionOption");
        f.field("Type", &self.type_);
        f.field("SwitchGroupName", &self.switch_group_name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.switch_group_name.zero()
    }
}

impl Dump for ResourceGroupRunawayOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupRunawayOption");
        f.field("Tp", &self.tp);
        f.field("RuleOption", &self.rule_option);
        f.field("ActionOption", &self.action_option);
        f.field("WatchOption", &self.watch_option);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.rule_option.zero()
            && self.action_option.zero()
            && self.watch_option.zero()
    }
}

impl Dump for ResourceGroupRunawayRuleOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupRunawayRuleOption");
        f.field("Tp", &self.tp);
        f.field("ExecElapsed", &self.exec_elapsed);
        f.field("ProcessedKeys", &self.processed_keys);
        f.field("RequestUnit", &self.request_unit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.exec_elapsed.zero()
            && self.processed_keys.zero()
            && self.request_unit.zero()
    }
}

impl Dump for ResourceGroupRunawayWatchOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceGroupRunawayWatchOption");
        f.field("Type", &self.type_);
        f.field("Duration", &self.duration);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.duration.zero()
    }
}

impl Dump for ResourceOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ResourceOption");
        f.field("Type", &self.type_);
        f.field("Count", &self.count);
        o.close();
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.count.zero()
    }
}

impl Dump for RestartStmt {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("RestartStmt");
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for RevokeRoleStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RevokeRoleStmt");
        f.field("Roles", &self.roles);
        f.field("Users", &self.users);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.roles.zero() && self.users.zero()
    }
}

impl Dump for RevokeStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RevokeStmt");
        f.field("Privs", &self.privs);
        f.field("ObjectType", &self.object_type);
        f.field("Level", &self.level);
        f.field("Users", &self.users);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.privs.zero() && self.object_type.zero() && self.level.zero() && self.users.zero()
    }
}

impl Dump for RoleIdentity {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RoleIdentity");
        f.field("Username", &self.username);
        f.field("Hostname", &self.hostname);
        o.close();
    }
    fn zero(&self) -> bool {
        self.username.zero() && self.hostname.zero()
    }
}

impl Dump for RoleOrPriv {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RoleOrPriv");
        f.field("Symbols", &self.symbols);
        f.field("Node", &self.node);
        o.close();
    }
    fn zero(&self) -> bool {
        self.symbols.zero() && self.node.zero()
    }
}

impl Dump for RollbackStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RollbackStmt");
        f.field("CompletionType", &self.completion_type);
        f.field("SavepointName", &self.savepoint_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.completion_type.zero() && self.savepoint_name.zero()
    }
}

impl Dump for RowExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("RowExpr");
        f.field("Values", &self.values);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.values.zero()
    }
}

impl Dump for SavepointStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SavepointStmt");
        f.field("Name", &self.name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for SearchCaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SearchCaseStmt");
        f.field("WhenCases", &self.when_cases);
        f.field("ElseCases", &self.else_cases);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.when_cases.zero() && self.else_cases.zero()
    }
}

impl Dump for SearchWhenThenStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SearchWhenThenStmt");
        f.field("Expr", &self.expr);
        f.field("ProcedureStmts", &self.procedure_stmts);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.procedure_stmts.zero()
    }
}

impl Dump for SelectField {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SelectField");
        f.field("Offset", &self.offset);
        f.field("WildCard", &self.wild_card);
        f.field("Expr", &self.expr);
        f.field("AsName", &self.as_name);
        f.field("Auxiliary", &self.auxiliary);
        f.field("AuxiliaryColInAgg", &self.auxiliary_col_in_agg);
        f.field("AuxiliaryColInOrderBy", &self.auxiliary_col_in_order_by);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.offset.zero()
            && self.wild_card.zero()
            && self.expr.zero()
            && self.as_name.zero()
            && self.auxiliary.zero()
            && self.auxiliary_col_in_agg.zero()
            && self.auxiliary_col_in_order_by.zero()
    }
}

impl Dump for SelectIntoOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SelectIntoOption");
        f.field("Tp", &self.tp);
        f.field("FileName", &self.file_name);
        f.field("FieldsInfo", &self.fields_info);
        f.field("LinesInfo", &self.lines_info);
        f.field("Vars", &self.vars);
        f.field("Twice", &self.twice);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.file_name.zero()
            && self.fields_info.zero()
            && self.lines_info.zero()
            && self.vars.zero()
            && self.twice.zero()
    }
}

impl Dump for SelectLockInfo {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SelectLockInfo");
        f.field("LockType", &self.lock_type);
        f.field("WaitSec", &self.wait_sec);
        f.field("Tables", &self.tables);
        o.close();
    }
    fn zero(&self) -> bool {
        self.lock_type.zero() && self.wait_sec.zero() && self.tables.zero()
    }
}

impl Dump for SelectStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SelectStmt");
        f.field("SelectStmtOpts", &self.select_stmt_opts);
        f.field("Distinct", &self.distinct);
        f.field("From", &self.from);
        f.field("Where", &self.where_);
        f.field("Fields", &self.fields);
        f.field("GroupBy", &self.group_by);
        f.field("Having", &self.having);
        f.field("WindowSpecs", &self.window_specs);
        f.field("OrderBy", &self.order_by);
        f.field("Limit", &self.limit);
        f.field("LockInfo", &self.lock_info);
        f.field("TableHints", &self.table_hints);
        f.field("IsInBraces", &self.is_in_braces);
        f.field("WithBeforeBraces", &self.with_before_braces);
        f.field("QueryBlockOffset", &self.query_block_offset);
        f.field("SelectIntoOpt", &self.select_into_opt);
        f.field("AfterSetOperator", &self.after_set_operator);
        f.field("Kind", &self.kind);
        f.field("Lists", &self.lists);
        f.field("With", &self.with);
        f.field("AsViewSchema", &self.as_view_schema);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.select_stmt_opts.zero()
            && self.distinct.zero()
            && self.from.zero()
            && self.where_.zero()
            && self.fields.zero()
            && self.group_by.zero()
            && self.having.zero()
            && self.window_specs.zero()
            && self.order_by.zero()
            && self.limit.zero()
            && self.lock_info.zero()
            && self.table_hints.zero()
            && self.is_in_braces.zero()
            && self.with_before_braces.zero()
            && self.query_block_offset.zero()
            && self.select_into_opt.zero()
            && self.after_set_operator.zero()
            && self.kind.zero()
            && self.lists.zero()
            && self.with.zero()
            && self.as_view_schema.zero()
    }
}

impl Dump for SelectStmtOpts {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SelectStmtOpts");
        f.field("Distinct", &self.distinct);
        f.field("SQLBigResult", &self.sql_big_result);
        f.field("SQLBufferResult", &self.sql_buffer_result);
        f.field("SQLCache", &self.sql_cache);
        f.field("SQLSmallResult", &self.sql_small_result);
        f.field("CalcFoundRows", &self.calc_found_rows);
        f.field("StraightJoin", &self.straight_join);
        f.field("Priority", &self.priority);
        f.field("TableHints", &self.table_hints);
        f.field("ExplicitAll", &self.explicit_all);
        o.close();
    }
    fn zero(&self) -> bool {
        self.distinct.zero()
            && self.sql_big_result.zero()
            && self.sql_buffer_result.zero()
            && self.sql_cache.zero()
            && self.sql_small_result.zero()
            && self.calc_found_rows.zero()
            && self.straight_join.zero()
            && self.priority.zero()
            && self.table_hints.zero()
            && self.explicit_all.zero()
    }
}

impl Dump for SequenceOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SequenceOption");
        f.field("Tp", &self.tp);
        f.field("IntValue", &self.int_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.int_value.zero()
    }
}

impl Dump for SetBindingStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetBindingStmt");
        f.field("BindingStatusType", &self.binding_status_type);
        f.field("OriginNode", &self.origin_node);
        f.field("HintedNode", &self.hinted_node);
        f.field("SQLDigest", &self.sql_digest);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.binding_status_type.zero()
            && self.origin_node.zero()
            && self.hinted_node.zero()
            && self.sql_digest.zero()
    }
}

impl Dump for SetCollationExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetCollationExpr");
        f.field("Expr", &self.expr);
        f.field("Collate", &self.collate);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.collate.zero()
    }
}

impl Dump for SetConfigStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetConfigStmt");
        f.field("Type", &self.type_);
        f.field("Instance", &self.instance);
        f.field("Name", &self.name);
        f.field("Value", &self.value);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.type_.zero() && self.instance.zero() && self.name.zero() && self.value.zero()
    }
}

impl Dump for SetDefaultRoleStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetDefaultRoleStmt");
        f.field("SetRoleOpt", &self.set_role_opt);
        f.field("RoleList", &self.role_list);
        f.field("UserList", &self.user_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.set_role_opt.zero() && self.role_list.zero() && self.user_list.zero()
    }
}

impl Dump for SetOprSelectList {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetOprSelectList");
        f.field("With", &self.with);
        f.field("AfterSetOperator", &self.after_set_operator);
        f.field("Selects", &self.selects);
        f.field("Limit", &self.limit);
        f.field("OrderBy", &self.order_by);
        o.close();
    }
    fn zero(&self) -> bool {
        self.with.zero()
            && self.after_set_operator.zero()
            && self.selects.zero()
            && self.limit.zero()
            && self.order_by.zero()
    }
}

impl Dump for SetOprStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetOprStmt");
        f.field("IsInBraces", &self.is_in_braces);
        f.field("SelectList", &self.select_list);
        f.field("OrderBy", &self.order_by);
        f.field("Limit", &self.limit);
        f.field("With", &self.with);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.is_in_braces.zero()
            && self.select_list.zero()
            && self.order_by.zero()
            && self.limit.zero()
            && self.with.zero()
    }
}

impl Dump for SetPwdStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetPwdStmt");
        f.field("User", &self.user);
        f.field("Password", &self.password);
        f.field("RetainCurrentPassword", &self.retain_current_password);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.user.zero() && self.password.zero() && self.retain_current_password.zero()
    }
}

impl Dump for SetResourceGroupStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetResourceGroupStmt");
        f.field("Name", &self.name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for SetRoleStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetRoleStmt");
        f.field("SetRoleOpt", &self.set_role_opt);
        f.field("RoleList", &self.role_list);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.set_role_opt.zero() && self.role_list.zero()
    }
}

impl Dump for SetSessionStatesStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetSessionStatesStmt");
        f.field("SessionStates", &self.session_states);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.session_states.zero()
    }
}

impl Dump for SetStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SetStmt");
        f.field("Variables", &self.variables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.variables.zero()
    }
}

impl Dump for ShowSlow {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ShowSlow");
        f.field("Tp", &self.tp);
        f.field("Count", &self.count);
        f.field("Kind", &self.kind);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero() && self.count.zero() && self.kind.zero()
    }
}

impl Dump for ShowStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ShowStmt");
        f.field("Tp", &self.tp);
        f.field("DBName", &self.db_name);
        f.field("Table", &self.table);
        f.field("Procedure", &self.procedure);
        f.field("Partition", &self.partition);
        f.field("Column", &self.column);
        f.field("IndexName", &self.index_name);
        f.field("ResourceGroupName", &self.resource_group_name);
        f.field("Flag", &self.flag);
        f.field("Full", &self.full);
        f.field("User", &self.user);
        f.field("Roles", &self.roles);
        f.field("IfNotExists", &self.if_not_exists);
        f.field("Extended", &self.extended);
        f.field("Limit", &self.limit);
        f.field("CountWarningsOrErrors", &self.count_warnings_or_errors);
        f.field("GlobalScope", &self.global_scope);
        f.field("Pattern", &self.pattern);
        f.field("Where", &self.where_);
        f.field("ShowProfileTypes", &self.show_profile_types);
        f.field("ShowProfileArgs", &self.show_profile_args);
        f.field("ShowProfileLimit", &self.show_profile_limit);
        f.field("ShowGroupKey", &self.show_group_key);
        f.field("ImportJobID", &self.import_job_id);
        f.field("RawImportJob", &self.raw_import_job);
        f.field("DistributionJobID", &self.distribution_job_id);
        f.field("AffinityTableGroupName", &self.affinity_table_group_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.db_name.zero()
            && self.table.zero()
            && self.procedure.zero()
            && self.partition.zero()
            && self.column.zero()
            && self.index_name.zero()
            && self.resource_group_name.zero()
            && self.flag.zero()
            && self.full.zero()
            && self.user.zero()
            && self.roles.zero()
            && self.if_not_exists.zero()
            && self.extended.zero()
            && self.limit.zero()
            && self.count_warnings_or_errors.zero()
            && self.global_scope.zero()
            && self.pattern.zero()
            && self.where_.zero()
            && self.show_profile_types.zero()
            && self.show_profile_args.zero()
            && self.show_profile_limit.zero()
            && self.show_group_key.zero()
            && self.import_job_id.zero()
            && self.raw_import_job.zero()
            && self.distribution_job_id.zero()
            && self.affinity_table_group_name.zero()
    }
}

impl Dump for ShutdownStmt {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("ShutdownStmt");
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for SimpleCaseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SimpleCaseStmt");
        f.field("Condition", &self.condition);
        f.field("WhenCases", &self.when_cases);
        f.field("ElseCases", &self.else_cases);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.condition.zero() && self.when_cases.zero() && self.else_cases.zero()
    }
}

impl Dump for SimpleWhenThenStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SimpleWhenThenStmt");
        f.field("Expr", &self.expr);
        f.field("ProcedureStmts", &self.procedure_stmts);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.procedure_stmts.zero()
    }
}

impl Dump for SplitIndexOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SplitIndexOption");
        f.field("TableLevel", &self.table_level);
        f.field("PrimaryKey", &self.primary_key);
        f.field("IndexName", &self.index_name);
        f.field("SplitOpt", &self.split_opt);
        o.close();
    }
    fn zero(&self) -> bool {
        self.table_level.zero()
            && self.primary_key.zero()
            && self.index_name.zero()
            && self.split_opt.zero()
    }
}

impl Dump for SplitOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SplitOption");
        f.field("Lower", &self.lower);
        f.field("Upper", &self.upper);
        f.field("Num", &self.num);
        f.field("ValueLists", &self.value_lists);
        o.close();
    }
    fn zero(&self) -> bool {
        self.lower.zero() && self.upper.zero() && self.num.zero() && self.value_lists.zero()
    }
}

impl Dump for SplitRegionStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SplitRegionStmt");
        f.field("Table", &self.table);
        f.field("IndexName", &self.index_name);
        f.field("PartitionNames", &self.partition_names);
        f.field("SplitSyntaxOpt", &self.split_syntax_opt);
        f.field("SplitOpt", &self.split_opt);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero()
            && self.index_name.zero()
            && self.partition_names.zero()
            && self.split_syntax_opt.zero()
            && self.split_opt.zero()
    }
}

impl Dump for SplitSyntaxOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SplitSyntaxOption");
        f.field("HasRegionFor", &self.has_region_for);
        f.field("HasPartition", &self.has_partition);
        o.close();
    }
    fn zero(&self) -> bool {
        self.has_region_for.zero() && self.has_partition.zero()
    }
}

impl Dump for StatisticsSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("StatisticsSpec");
        f.field("StatsName", &self.stats_name);
        f.field("StatsType", &self.stats_type);
        f.field("Columns", &self.columns);
        o.close();
    }
    fn zero(&self) -> bool {
        self.stats_name.zero() && self.stats_type.zero() && self.columns.zero()
    }
}

impl Dump for StatsObject {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("StatsObject");
        f.field("StatsObjectScope", &self.stats_object_scope);
        f.field("DBName", &self.db_name);
        f.field("TableName", &self.table_name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.stats_object_scope.zero() && self.db_name.zero() && self.table_name.zero()
    }
}

impl Dump for StatsOptionsSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("StatsOptionsSpec");
        f.field("StatsOptions", &self.stats_options);
        f.field("Default", &self.default);
        o.close();
    }
    fn zero(&self) -> bool {
        self.stats_options.zero() && self.default.zero()
    }
}

impl Dump for StoreParameter {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("StoreParameter");
        f.field("Paramstatus", &self.paramstatus);
        f.field("ParamType", &self.param_type);
        f.field("ParamName", &self.param_name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.paramstatus.zero() && self.param_type.zero() && self.param_name.zero()
    }
}

impl Dump for StringOrUserVar {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("StringOrUserVar");
        f.field("StringLit", &self.string_lit);
        f.field("UserVar", &self.user_var);
        o.close();
    }
    fn zero(&self) -> bool {
        self.string_lit.zero() && self.user_var.zero()
    }
}

impl Dump for SubPartitionDefinition {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SubPartitionDefinition");
        f.field("Name", &self.name);
        f.field("Options", &self.options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero() && self.options.zero()
    }
}

impl Dump for SubqueryExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("SubqueryExpr");
        f.field("Query", &self.query);
        f.field("Evaluated", &self.evaluated);
        f.field("Correlated", &self.correlated);
        f.field("MultiRows", &self.multi_rows);
        f.field("Exists", &self.exists);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.query.zero()
            && self.evaluated.zero()
            && self.correlated.zero()
            && self.multi_rows.zero()
            && self.exists.zero()
    }
}

impl Dump for TableLock {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableLock");
        f.field("Table", &self.table);
        f.field("Type", &self.type_);
        o.close();
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.type_.zero()
    }
}

impl Dump for TableName {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableName");
        f.field("Schema", &self.schema);
        f.field("Name", &self.name);
        f.field("IndexHints", &self.index_hints);
        f.field("PartitionNames", &self.partition_names);
        f.field("TableSample", &self.table_sample);
        f.field("AsOf", &self.as_of);
        f.field("IsAlias", &self.is_alias);
        o.close();
    }
    fn zero(&self) -> bool {
        self.schema.zero()
            && self.name.zero()
            && self.index_hints.zero()
            && self.partition_names.zero()
            && self.table_sample.zero()
            && self.as_of.zero()
            && self.is_alias.zero()
    }
}

impl Dump for TableNameExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableNameExpr");
        f.field("Name", &self.name);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.name.zero()
    }
}

impl Dump for TableOptimizerHint {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableOptimizerHint");
        f.field("HintName", &self.hint_name);
        f.field("HintData", &self.hint_data);
        f.field("QBName", &self.qb_name);
        f.field("Tables", &self.tables);
        f.field("Indexes", &self.indexes);
        o.close();
    }
    fn zero(&self) -> bool {
        self.hint_name.zero()
            && self.hint_data.zero()
            && self.qb_name.zero()
            && self.tables.zero()
            && self.indexes.zero()
    }
}

impl Dump for TableOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableOption");
        f.field("Tp", &self.tp);
        f.field("Default", &self.default);
        f.field("StrValue", &self.str_value);
        f.field("UintValue", &self.uint_value);
        f.field("BoolValue", &self.bool_value);
        f.field("TimeUnitValue", &self.time_unit_value);
        f.field("Value", &self.value);
        f.field("TableNames", &self.table_names);
        f.field("ColumnName", &self.column_name);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
            && self.default.zero()
            && self.str_value.zero()
            && self.uint_value.zero()
            && self.bool_value.zero()
            && self.time_unit_value.zero()
            && self.value.zero()
            && self.table_names.zero()
            && self.column_name.zero()
    }
}

impl Dump for TableRefsClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableRefsClause");
        f.field("TableRefs", &self.table_refs);
        o.close();
    }
    fn zero(&self) -> bool {
        self.table_refs.zero()
    }
}

impl Dump for TableSample {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableSample");
        f.field("SampleMethod", &self.sample_method);
        f.field("Expr", &self.expr);
        f.field("SampleClauseUnit", &self.sample_clause_unit);
        f.field("RepeatableSeed", &self.repeatable_seed);
        o.close();
    }
    fn zero(&self) -> bool {
        self.sample_method.zero()
            && self.expr.zero()
            && self.sample_clause_unit.zero()
            && self.repeatable_seed.zero()
    }
}

impl Dump for TableSource {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableSource");
        f.field("Source", &self.source);
        f.field("AsName", &self.as_name);
        f.field("Lateral", &self.lateral);
        f.field("ColumnNames", &self.column_names);
        o.close();
    }
    fn zero(&self) -> bool {
        self.source.zero() && self.as_name.zero() && self.lateral.zero() && self.column_names.zero()
    }
}

impl Dump for TableToTable {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TableToTable");
        f.field("OldTable", &self.old_table);
        f.field("NewTable", &self.new_table);
        o.close();
    }
    fn zero(&self) -> bool {
        self.old_table.zero() && self.new_table.zero()
    }
}

impl Dump for TextString {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TextString");
        f.field("Value", &self.value);
        f.field("IsBinaryLiteral", &self.is_binary_literal);
        o.close();
    }
    fn zero(&self) -> bool {
        self.value.zero() && self.is_binary_literal.zero()
    }
}

impl Dump for TiFlashReplicaSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TiFlashReplicaSpec");
        f.field("Count", &self.count);
        f.field("Labels", &self.labels);
        f.field("Hypo", &self.hypo);
        o.close();
    }
    fn zero(&self) -> bool {
        self.count.zero() && self.labels.zero() && self.hypo.zero()
    }
}

impl Dump for TimeUnitExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TimeUnitExpr");
        f.field("Unit", &self.unit);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.unit.zero()
    }
}

impl Dump for TraceStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TraceStmt");
        f.field("Stmt", &self.stmt);
        f.field("Format", &self.format);
        f.field("TracePlan", &self.trace_plan);
        f.field("TracePlanTarget", &self.trace_plan_target);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.stmt.zero()
            && self.format.zero()
            && self.trace_plan.zero()
            && self.trace_plan_target.zero()
    }
}

impl Dump for TrafficOption {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TrafficOption");
        f.field("OptionType", &self.option_type);
        f.field("FloatValue", &self.float_value);
        f.field("StrValue", &self.str_value);
        f.field("BoolValue", &self.bool_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.option_type.zero()
            && self.float_value.zero()
            && self.str_value.zero()
            && self.bool_value.zero()
    }
}

impl Dump for TrafficStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TrafficStmt");
        f.field("OpType", &self.op_type);
        f.field("Options", &self.options);
        f.field("Dir", &self.dir);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.op_type.zero() && self.options.zero() && self.dir.zero()
    }
}

impl Dump for TrimDirectionExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TrimDirectionExpr");
        f.field("Direction", &self.direction);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.direction.zero()
    }
}

impl Dump for TruncateTableStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TruncateTableStmt");
        f.field("Table", &self.table);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table.zero()
    }
}

impl Dump for TypeOpt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("TypeOpt");
        f.field("IsUnsigned", &self.is_unsigned);
        f.field("IsZerofill", &self.is_zerofill);
        o.close();
    }
    fn zero(&self) -> bool {
        self.is_unsigned.zero() && self.is_zerofill.zero()
    }
}

impl Dump for UnaryOperationExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UnaryOperationExpr");
        f.field("Op", &self.op);
        f.field("V", &self.v);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.op.zero() && self.v.zero()
    }
}

impl Dump for UnlockStatsStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UnlockStatsStmt");
        f.field("Tables", &self.tables);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.tables.zero()
    }
}

impl Dump for UnlockTablesStmt {
    fn dump(&self, o: &mut Out) {
        let _ = o.open("UnlockTablesStmt");
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        true
    }
}

impl Dump for UpdateStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UpdateStmt");
        f.field("TableRefs", &self.table_refs);
        f.field("List", &self.list);
        f.field("Where", &self.where_);
        f.field("Order", &self.order);
        f.field("Limit", &self.limit);
        f.field("Priority", &self.priority);
        f.field("IgnoreErr", &self.ignore_err);
        f.field("MultipleTable", &self.multiple_table);
        f.field("TableHints", &self.table_hints);
        f.field("With", &self.with);
        f.field("Returning", &self.returning);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.table_refs.zero()
            && self.list.zero()
            && self.where_.zero()
            && self.order.zero()
            && self.limit.zero()
            && self.priority.zero()
            && self.ignore_err.zero()
            && self.multiple_table.zero()
            && self.table_hints.zero()
            && self.with.zero()
            && self.returning.zero()
    }
}

impl Dump for UseStmt {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UseStmt");
        f.field("DBName", &self.db_name);
        o.close();
        o.text(&self.text);
    }
    fn zero(&self) -> bool {
        self.db_name.zero()
    }
}

impl Dump for UserIdentity {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UserIdentity");
        f.field("Username", &self.username);
        f.field("Hostname", &self.hostname);
        f.field("CurrentUser", &self.current_user);
        f.field("AuthUsername", &self.auth_username);
        f.field("AuthHostname", &self.auth_hostname);
        f.field("AuthPlugin", &self.auth_plugin);
        o.close();
    }
    fn zero(&self) -> bool {
        self.username.zero()
            && self.hostname.zero()
            && self.current_user.zero()
            && self.auth_username.zero()
            && self.auth_hostname.zero()
            && self.auth_plugin.zero()
    }
}

impl Dump for UserSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UserSpec");
        f.field("User", &self.user);
        f.field("AuthOpt", &self.auth_opt);
        f.field("DualPasswordOption", &self.dual_password_option);
        f.field("IsRole", &self.is_role);
        o.close();
    }
    fn zero(&self) -> bool {
        self.user.zero()
            && self.auth_opt.zero()
            && self.dual_password_option.zero()
            && self.is_role.zero()
    }
}

impl Dump for UserToUser {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("UserToUser");
        f.field("OldUser", &self.old_user);
        f.field("NewUser", &self.new_user);
        o.close();
    }
    fn zero(&self) -> bool {
        self.old_user.zero() && self.new_user.zero()
    }
}

impl Dump for ValuesExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("ValuesExpr");
        f.field("Column", &self.column);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.column.zero()
    }
}

impl Dump for VariableAssignment {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("VariableAssignment");
        f.field("Name", &self.name);
        f.field("Value", &self.value);
        f.field("IsInstance", &self.is_instance);
        f.field("IsGlobal", &self.is_global);
        f.field("IsSystem", &self.is_system);
        f.field("ExtendValue", &self.extend_value);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.value.zero()
            && self.is_instance.zero()
            && self.is_global.zero()
            && self.is_system.zero()
            && self.extend_value.zero()
    }
}

impl Dump for VariableExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("VariableExpr");
        f.field("Name", &self.name);
        f.field("IsGlobal", &self.is_global);
        f.field("IsInstance", &self.is_instance);
        f.field("IsSystem", &self.is_system);
        f.field("ExplicitScope", &self.explicit_scope);
        f.field("Value", &self.value);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.is_global.zero()
            && self.is_instance.zero()
            && self.is_system.zero()
            && self.explicit_scope.zero()
            && self.value.zero()
    }
}

impl Dump for VectorElementType {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("VectorElementType");
        f.field("Tp", &self.tp);
        o.close();
    }
    fn zero(&self) -> bool {
        self.tp.zero()
    }
}

impl Dump for WhenClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("WhenClause");
        f.field("Expr", &self.expr);
        f.field("Result", &self.result);
        o.close();
    }
    fn zero(&self) -> bool {
        self.expr.zero() && self.result.zero()
    }
}

impl Dump for WildCardField {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("WildCardField");
        f.field("Table", &self.table);
        f.field("Schema", &self.schema);
        o.close();
    }
    fn zero(&self) -> bool {
        self.table.zero() && self.schema.zero()
    }
}

impl Dump for WindowFuncExpr {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("WindowFuncExpr");
        f.field("Name", &self.name);
        f.field("Args", &self.args);
        f.field("Distinct", &self.distinct);
        f.field("IgnoreNull", &self.ignore_null);
        f.field("FromLast", &self.from_last);
        f.field("Spec", &self.spec);
        o.close();
        o.pos(self.pos);
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.args.zero()
            && self.distinct.zero()
            && self.ignore_null.zero()
            && self.from_last.zero()
            && self.spec.zero()
    }
}

impl Dump for WindowSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("WindowSpec");
        f.field("Name", &self.name);
        f.field("Ref", &self.ref_);
        f.field("PartitionBy", &self.partition_by);
        f.field("OrderBy", &self.order_by);
        f.field("Frame", &self.frame);
        f.field("OnlyAlias", &self.only_alias);
        o.close();
    }
    fn zero(&self) -> bool {
        self.name.zero()
            && self.ref_.zero()
            && self.partition_by.zero()
            && self.order_by.zero()
            && self.frame.zero()
            && self.only_alias.zero()
    }
}

impl Dump for WithClause {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("WithClause");
        f.field("IsRecursive", &self.is_recursive);
        f.field("CTEs", &self.ct_es);
        o.close();
    }
    fn zero(&self) -> bool {
        self.is_recursive.zero() && self.ct_es.zero()
    }
}

impl Dump for InsertRowAlias {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("insertRowAlias");
        f.field("rowAlias", &self.row_alias);
        f.field("columnAliases", &self.column_aliases);
        o.close();
    }
    fn zero(&self) -> bool {
        self.row_alias.zero() && self.column_aliases.zero()
    }
}

impl Dump for LikeEscapeSpec {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("likeEscapeSpec");
        f.field("escape", &self.escape);
        f.field("explicit", &self.explicit);
        o.close();
    }
    fn zero(&self) -> bool {
        self.escape.zero() && self.explicit.zero()
    }
}

impl Dump for MlogCreateOptions {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("mlogCreateOptions");
        f.field("hasShardRowIDBits", &self.has_shard_row_id_bits);
        f.field("hasPreSplitRegion", &self.has_pre_split_region);
        f.field("options", &self.options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.has_shard_row_id_bits.zero() && self.has_pre_split_region.zero() && self.options.zero()
    }
}

impl Dump for MviewCreateOptions {
    fn dump(&self, o: &mut Out) {
        let mut f = o.open("mviewCreateOptions");
        f.field("hasComment", &self.has_comment);
        f.field("comment", &self.comment);
        f.field("hasShardRowIDBits", &self.has_shard_row_id_bits);
        f.field("hasPreSplitRegion", &self.has_pre_split_region);
        f.field("options", &self.options);
        o.close();
    }
    fn zero(&self) -> bool {
        self.has_comment.zero()
            && self.comment.zero()
            && self.has_shard_row_id_bits.zero()
            && self.has_pre_split_region.zero()
            && self.options.zero()
    }
}

impl Dump for DeclNode {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::ProcedureCursor(x) => x.dump(o),
            Self::ProcedureDecl(x) => x.dump(o),
            Self::ProcedureErrorControl(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for ErrNode {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::ProcedureErrorCon(x) => x.dump(o),
            Self::ProcedureErrorState(x) => x.dump(o),
            Self::ProcedureErrorVal(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for Expr {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::AggregateFunc(x) => x.dump(o),
            Self::Between(x) => x.dump(o),
            Self::BinaryOperation(x) => x.dump(o),
            Self::Case(x) => x.dump(o),
            Self::ColumnName(x) => x.dump(o),
            Self::CompareSubquery(x) => x.dump(o),
            Self::Default(x) => x.dump(o),
            Self::ExistsSubquery(x) => x.dump(o),
            Self::FTSQueryField(x) => x.dump(o),
            Self::FuncCall(x) => x.dump(o),
            Self::FuncCast(x) => x.dump(o),
            Self::GetFormatSelector(x) => x.dump(o),
            Self::IsNull(x) => x.dump(o),
            Self::IsTruth(x) => x.dump(o),
            Self::JSONSumCrc32(x) => x.dump(o),
            Self::MatchAgainst(x) => x.dump(o),
            Self::MaxValue(x) => x.dump(o),
            Self::Parentheses(x) => x.dump(o),
            Self::PatternIn(x) => x.dump(o),
            Self::PatternLikeOrIlike(x) => x.dump(o),
            Self::PatternRegexp(x) => x.dump(o),
            Self::Position(x) => x.dump(o),
            Self::Row(x) => x.dump(o),
            Self::SetCollation(x) => x.dump(o),
            Self::Subquery(x) => x.dump(o),
            Self::TableName(x) => x.dump(o),
            Self::TimeUnit(x) => x.dump(o),
            Self::TrimDirection(x) => x.dump(o),
            Self::UnaryOperation(x) => x.dump(o),
            Self::Values(x) => x.dump(o),
            Self::Variable(x) => x.dump(o),
            Self::WindowFunc(x) => x.dump(o),
            Self::ParamMarker(x) => x.dump(o),
            Self::Value(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for SetOprNode {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::Select(x) => x.dump(o),
            Self::SetOprSelectList(x) => x.dump(o),
            Self::SetOpr(x) => x.dump(o),
            Self::Subquery(x) => x.dump(o),
            Self::TableName(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for PartitionDefinitionClause {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::PartitionDefinitionClauseHistory(x) => x.dump(o),
            Self::PartitionDefinitionClauseIn(x) => x.dump(o),
            Self::PartitionDefinitionClauseLessThan(x) => x.dump(o),
            Self::PartitionDefinitionClauseNone(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for ResultSet {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::Join(x) => x.dump(o),
            Self::Select(x) => x.dump(o),
            Self::SetOpr(x) => x.dump(o),
            Self::Subquery(x) => x.dump(o),
            Self::TableName(x) => x.dump(o),
            Self::TableSource(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for Stmt {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::AddQueryWatch(x) => x.dump(o),
            Self::Admin(x) => x.dump(o),
            Self::AlterDatabase(x) => x.dump(o),
            Self::AlterInstance(x) => x.dump(o),
            Self::AlterMaterializedViewLog(x) => x.dump(o),
            Self::AlterMaterializedView(x) => x.dump(o),
            Self::AlterPlacementPolicy(x) => x.dump(o),
            Self::AlterRange(x) => x.dump(o),
            Self::AlterResourceGroup(x) => x.dump(o),
            Self::AlterSequence(x) => x.dump(o),
            Self::AlterTable(x) => x.dump(o),
            Self::AlterUser(x) => x.dump(o),
            Self::AnalyzeTable(x) => x.dump(o),
            Self::BRIE(x) => x.dump(o),
            Self::Begin(x) => x.dump(o),
            Self::Binlog(x) => x.dump(o),
            Self::CalibrateResource(x) => x.dump(o),
            Self::Call(x) => x.dump(o),
            Self::CancelDistributionJob(x) => x.dump(o),
            Self::CancelMaterializedViewJob(x) => x.dump(o),
            Self::CleanupTableLock(x) => x.dump(o),
            Self::Commit(x) => x.dump(o),
            Self::CompactTable(x) => x.dump(o),
            Self::CompareMaterializedView(x) => x.dump(o),
            Self::CreateAffinityTableGroup(x) => x.dump(o),
            Self::CreateBinding(x) => x.dump(o),
            Self::CreateDatabase(x) => x.dump(o),
            Self::CreateIndex(x) => x.dump(o),
            Self::CreateMaskingPolicy(x) => x.dump(o),
            Self::CreateMaterializedViewLog(x) => x.dump(o),
            Self::CreateMaterializedView(x) => x.dump(o),
            Self::CreatePlacementPolicy(x) => x.dump(o),
            Self::CreateResourceGroup(x) => x.dump(o),
            Self::CreateSequence(x) => x.dump(o),
            Self::CreateStatistics(x) => x.dump(o),
            Self::CreateTable(x) => x.dump(o),
            Self::CreateUser(x) => x.dump(o),
            Self::CreateView(x) => x.dump(o),
            Self::Deallocate(x) => x.dump(o),
            Self::Delete(x) => x.dump(o),
            Self::DistributeTable(x) => x.dump(o),
            Self::Do(x) => x.dump(o),
            Self::DropAffinityTableGroup(x) => x.dump(o),
            Self::DropBinding(x) => x.dump(o),
            Self::DropDatabase(x) => x.dump(o),
            Self::DropIndex(x) => x.dump(o),
            Self::DropMaterializedViewLog(x) => x.dump(o),
            Self::DropMaterializedView(x) => x.dump(o),
            Self::DropPlacementPolicy(x) => x.dump(o),
            Self::DropProcedure(x) => x.dump(o),
            Self::DropQueryWatch(x) => x.dump(o),
            Self::DropResourceGroup(x) => x.dump(o),
            Self::DropSequence(x) => x.dump(o),
            Self::DropStatistics(x) => x.dump(o),
            Self::DropStats(x) => x.dump(o),
            Self::DropTable(x) => x.dump(o),
            Self::DropUser(x) => x.dump(o),
            Self::Execute(x) => x.dump(o),
            Self::ExplainFor(x) => x.dump(o),
            Self::Explain(x) => x.dump(o),
            Self::FlashBackDatabase(x) => x.dump(o),
            Self::FlashBackTable(x) => x.dump(o),
            Self::FlashBackToTimestamp(x) => x.dump(o),
            Self::Flush(x) => x.dump(o),
            Self::GrantProxy(x) => x.dump(o),
            Self::GrantRole(x) => x.dump(o),
            Self::Grant(x) => x.dump(o),
            Self::Help(x) => x.dump(o),
            Self::ImportIntoAction(x) => x.dump(o),
            Self::ImportInto(x) => x.dump(o),
            Self::Insert(x) => x.dump(o),
            Self::Kill(x) => x.dump(o),
            Self::LoadData(x) => x.dump(o),
            Self::LoadStats(x) => x.dump(o),
            Self::LockStats(x) => x.dump(o),
            Self::LockTables(x) => x.dump(o),
            Self::NonTransactionalDML(x) => x.dump(o),
            Self::OptimizeTable(x) => x.dump(o),
            Self::PlanReplayer(x) => x.dump(o),
            Self::Prepare(x) => x.dump(o),
            Self::ProcedureBlock(x) => x.dump(o),
            Self::ProcedureCloseCur(x) => x.dump(o),
            Self::ProcedureElseBlock(x) => x.dump(o),
            Self::ProcedureElseIfBlock(x) => x.dump(o),
            Self::ProcedureErrorCon(x) => x.dump(o),
            Self::ProcedureErrorState(x) => x.dump(o),
            Self::ProcedureErrorVal(x) => x.dump(o),
            Self::ProcedureFetchInto(x) => x.dump(o),
            Self::ProcedureIfBlock(x) => x.dump(o),
            Self::ProcedureIfInfo(x) => x.dump(o),
            Self::ProcedureInfo(x) => x.dump(o),
            Self::ProcedureJump(x) => x.dump(o),
            Self::ProcedureLabelBlock(x) => x.dump(o),
            Self::ProcedureLabelLoop(x) => x.dump(o),
            Self::ProcedureOpenCur(x) => x.dump(o),
            Self::ProcedureRepeat(x) => x.dump(o),
            Self::ProcedureWhile(x) => x.dump(o),
            Self::PurgeMaterializedViewLog(x) => x.dump(o),
            Self::RecommendIndex(x) => x.dump(o),
            Self::RecoverTable(x) => x.dump(o),
            Self::RefreshMaterializedView(x) => x.dump(o),
            Self::RefreshStats(x) => x.dump(o),
            Self::ReleaseSavepoint(x) => x.dump(o),
            Self::RenameTable(x) => x.dump(o),
            Self::RenameUser(x) => x.dump(o),
            Self::RepairAffinityTableGroup(x) => x.dump(o),
            Self::RepairTable(x) => x.dump(o),
            Self::Restart(x) => x.dump(o),
            Self::RevokeRole(x) => x.dump(o),
            Self::Revoke(x) => x.dump(o),
            Self::Rollback(x) => x.dump(o),
            Self::Savepoint(x) => x.dump(o),
            Self::SearchCase(x) => x.dump(o),
            Self::SearchWhenThen(x) => x.dump(o),
            Self::Select(x) => x.dump(o),
            Self::SetBinding(x) => x.dump(o),
            Self::SetConfig(x) => x.dump(o),
            Self::SetDefaultRole(x) => x.dump(o),
            Self::SetOpr(x) => x.dump(o),
            Self::SetPwd(x) => x.dump(o),
            Self::SetResourceGroup(x) => x.dump(o),
            Self::SetRole(x) => x.dump(o),
            Self::SetSessionStates(x) => x.dump(o),
            Self::Set(x) => x.dump(o),
            Self::Show(x) => x.dump(o),
            Self::Shutdown(x) => x.dump(o),
            Self::SimpleCase(x) => x.dump(o),
            Self::SimpleWhenThen(x) => x.dump(o),
            Self::SplitRegion(x) => x.dump(o),
            Self::Trace(x) => x.dump(o),
            Self::Traffic(x) => x.dump(o),
            Self::TruncateTable(x) => x.dump(o),
            Self::UnlockStats(x) => x.dump(o),
            Self::UnlockTables(x) => x.dump(o),
            Self::Update(x) => x.dump(o),
            Self::Use(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for AdminStmtType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AlgorithmType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AlterMaterializedViewActionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AlterMaterializedViewLogActionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AlterTableType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AnalyzeOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for AuthTokenOrTLSOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BDRRole {
    fn dump(&self, o: &mut Out) {
        (self.as_str()).dump(o);
    }
    fn zero(&self) -> bool {
        (self.as_str()).zero()
    }
}

impl Dump for BRIEKind {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BRIEOptionLevel {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BRIEOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BackgroundOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BindingStatusType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BoundType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for BurstableType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for CalibrateResourceType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for CancelMaterializedViewJobType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for CastFunctionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ColumnChoice {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ColumnOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ColumnPositionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for CompactReplicaKind {
    fn dump(&self, o: &mut Out) {
        (self.as_str()).dump(o);
    }
    fn zero(&self) -> bool {
        (self.as_str()).zero()
    }
}

impl Dump for CompletionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ConstraintType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for DatabaseOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for DualPasswordOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for DynamicCalibrateType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for FileLocRefTp {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for FlushStmtType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for FrameType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for FullTextParserType {
    fn dump(&self, o: &mut Out) {
        (self.as_str()).dump(o);
    }
    fn zero(&self) -> bool {
        (self.as_str()).zero()
    }
}

impl Dump for FulltextSearchModifier {
    fn dump(&self, o: &mut Out) {
        (self.0).dump(o);
    }
    fn zero(&self) -> bool {
        (self.0).zero()
    }
}

impl Dump for FuncCallExprType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for GeometryType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for GetFormatSelectorType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for GrantLevelType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for HistogramOperationType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ImportIntoActionTp {
    fn dump(&self, o: &mut Out) {
        (self.as_str()).dump(o);
    }
    fn zero(&self) -> bool {
        (self.as_str()).zero()
    }
}

impl Dump for IndexHintScope {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for IndexHintType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for IndexKeyType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for IndexType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for IndexVisibility {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for JoinType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for LockType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for LogType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for MViewRefreshMethod {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for MaskingPolicyRestrictOps {
    fn dump(&self, o: &mut Out) {
        (self.0).dump(o);
    }
    fn zero(&self) -> bool {
        (self.0).zero()
    }
}

impl Dump for MatchType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ObjectTypeType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for OnDuplicateKeyHandlingType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for Op {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for PartitionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for PlacementOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for PrimaryKeyType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for PriorityEnum {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for PrivilegeType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for QueryWatchOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ReferOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RefreshMaterializedViewCompleteType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RefreshMaterializedViewObserveType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RefreshMaterializedViewType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RefreshStatsMode {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ResourceUnitType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RunawayActionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RunawayOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RunawayRuleOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for RunawayWatchType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SampleClauseUnitType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SampleMethodType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SelectIntoType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SelectLockType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SelectStmtKind {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SequenceOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SetOprType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for SetRoleStmtType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ShowSlowKind {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ShowSlowType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ShowStmtType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for StatementScope {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for StatsObjectScopeType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TableLockType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TableOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TemporaryKeyword {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TimeUnitType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TrafficOpType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TrafficOptionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for TrimDirectionType {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ViewAlgorithm {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ViewCheckOption {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}

impl Dump for ViewSecurity {
    fn dump(&self, o: &mut Out) {
        (*self as i64).dump(o);
    }
    fn zero(&self) -> bool {
        (*self as i64).zero()
    }
}
