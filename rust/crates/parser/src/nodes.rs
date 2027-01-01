// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

#![allow(unused_variables)]

use crate::base::{P, deep};
use crate::*;

/// A node of a syntax tree.
#[derive(Debug, Clone, Copy)]
pub enum NodeRef<'a> {
    AddQueryWatchStmt(&'a AddQueryWatchStmt),
    AdminStmt(&'a AdminStmt),
    AggregateFuncExpr(&'a AggregateFuncExpr),
    AlterDatabaseStmt(&'a AlterDatabaseStmt),
    AlterInstanceStmt(&'a AlterInstanceStmt),
    AlterMaterializedViewAction(&'a AlterMaterializedViewAction),
    AlterMaterializedViewLogAction(&'a AlterMaterializedViewLogAction),
    AlterMaterializedViewLogStmt(&'a AlterMaterializedViewLogStmt),
    AlterMaterializedViewStmt(&'a AlterMaterializedViewStmt),
    AlterPlacementPolicyStmt(&'a AlterPlacementPolicyStmt),
    AlterRangeStmt(&'a AlterRangeStmt),
    AlterResourceGroupStmt(&'a AlterResourceGroupStmt),
    AlterSequenceStmt(&'a AlterSequenceStmt),
    AlterTableSpec(&'a AlterTableSpec),
    AlterTableStmt(&'a AlterTableStmt),
    AlterUserStmt(&'a AlterUserStmt),
    AnalyzeTableStmt(&'a AnalyzeTableStmt),
    AsOfClause(&'a AsOfClause),
    Assignment(&'a Assignment),
    AttributesSpec(&'a AttributesSpec),
    BRIEStmt(&'a BRIEStmt),
    BeginStmt(&'a BeginStmt),
    BetweenExpr(&'a BetweenExpr),
    BinaryOperationExpr(&'a BinaryOperationExpr),
    BinlogStmt(&'a BinlogStmt),
    ByItem(&'a ByItem),
    CalibrateResourceStmt(&'a CalibrateResourceStmt),
    CallStmt(&'a CallStmt),
    CancelDistributionJobStmt(&'a CancelDistributionJobStmt),
    CancelMaterializedViewJobStmt(&'a CancelMaterializedViewJobStmt),
    CaseExpr(&'a CaseExpr),
    CleanupTableLockStmt(&'a CleanupTableLockStmt),
    ColumnDef(&'a ColumnDef),
    ColumnName(&'a ColumnName),
    ColumnNameExpr(&'a ColumnNameExpr),
    ColumnNameOrUserVar(&'a ColumnNameOrUserVar),
    ColumnOption(&'a ColumnOption),
    ColumnPosition(&'a ColumnPosition),
    CommitStmt(&'a CommitStmt),
    CommonTableExpression(&'a CommonTableExpression),
    CompactTableStmt(&'a CompactTableStmt),
    CompareMaterializedViewStmt(&'a CompareMaterializedViewStmt),
    CompareSubqueryExpr(&'a CompareSubqueryExpr),
    Constraint(&'a Constraint),
    CreateAffinityTableGroupStmt(&'a CreateAffinityTableGroupStmt),
    CreateBindingStmt(&'a CreateBindingStmt),
    CreateDatabaseStmt(&'a CreateDatabaseStmt),
    CreateIndexStmt(&'a CreateIndexStmt),
    CreateMaskingPolicyStmt(&'a CreateMaskingPolicyStmt),
    CreateMaterializedViewLogStmt(&'a CreateMaterializedViewLogStmt),
    CreateMaterializedViewStmt(&'a CreateMaterializedViewStmt),
    CreatePlacementPolicyStmt(&'a CreatePlacementPolicyStmt),
    CreateResourceGroupStmt(&'a CreateResourceGroupStmt),
    CreateSequenceStmt(&'a CreateSequenceStmt),
    CreateStatisticsStmt(&'a CreateStatisticsStmt),
    CreateTableStmt(&'a CreateTableStmt),
    CreateUserStmt(&'a CreateUserStmt),
    CreateViewStmt(&'a CreateViewStmt),
    DeallocateStmt(&'a DeallocateStmt),
    DefaultExpr(&'a DefaultExpr),
    DeleteStmt(&'a DeleteStmt),
    DeleteTableList(&'a DeleteTableList),
    DistributeTableStmt(&'a DistributeTableStmt),
    DoStmt(&'a DoStmt),
    DropAffinityTableGroupStmt(&'a DropAffinityTableGroupStmt),
    DropBindingStmt(&'a DropBindingStmt),
    DropDatabaseStmt(&'a DropDatabaseStmt),
    DropIndexStmt(&'a DropIndexStmt),
    DropMaterializedViewLogStmt(&'a DropMaterializedViewLogStmt),
    DropMaterializedViewStmt(&'a DropMaterializedViewStmt),
    DropPlacementPolicyStmt(&'a DropPlacementPolicyStmt),
    DropProcedureStmt(&'a DropProcedureStmt),
    DropQueryWatchStmt(&'a DropQueryWatchStmt),
    DropResourceGroupStmt(&'a DropResourceGroupStmt),
    DropSequenceStmt(&'a DropSequenceStmt),
    DropStatisticsStmt(&'a DropStatisticsStmt),
    DropStatsStmt(&'a DropStatsStmt),
    DropTableStmt(&'a DropTableStmt),
    DropUserStmt(&'a DropUserStmt),
    DynamicCalibrateResourceOption(&'a DynamicCalibrateResourceOption),
    ExecuteStmt(&'a ExecuteStmt),
    ExistsSubqueryExpr(&'a ExistsSubqueryExpr),
    ExplainForStmt(&'a ExplainForStmt),
    ExplainStmt(&'a ExplainStmt),
    FTSQueryFieldExpr(&'a FTSQueryFieldExpr),
    FieldList(&'a FieldList),
    FlashBackDatabaseStmt(&'a FlashBackDatabaseStmt),
    FlashBackTableStmt(&'a FlashBackTableStmt),
    FlashBackToTimestampStmt(&'a FlashBackToTimestampStmt),
    FlushStmt(&'a FlushStmt),
    FrameBound(&'a FrameBound),
    FrameClause(&'a FrameClause),
    FullTextIndexPartSpecification(&'a FullTextIndexPartSpecification),
    FuncCallExpr(&'a FuncCallExpr),
    FuncCastExpr(&'a FuncCastExpr),
    GetFormatSelectorExpr(&'a GetFormatSelectorExpr),
    GrantProxyStmt(&'a GrantProxyStmt),
    GrantRoleStmt(&'a GrantRoleStmt),
    GrantStmt(&'a GrantStmt),
    GroupByClause(&'a GroupByClause),
    HavingClause(&'a HavingClause),
    HelpStmt(&'a HelpStmt),
    ImportIntoActionStmt(&'a ImportIntoActionStmt),
    ImportIntoStmt(&'a ImportIntoStmt),
    IndexLockAndAlgorithm(&'a IndexLockAndAlgorithm),
    IndexOption(&'a IndexOption),
    IndexPartSpecification(&'a IndexPartSpecification),
    InsertStmt(&'a InsertStmt),
    IsNullExpr(&'a IsNullExpr),
    IsTruthExpr(&'a IsTruthExpr),
    JSONSumCrc32Expr(&'a JSONSumCrc32Expr),
    Join(&'a Join),
    KillStmt(&'a KillStmt),
    Limit(&'a Limit),
    LoadDataStmt(&'a LoadDataStmt),
    LoadStatsStmt(&'a LoadStatsStmt),
    LockStatsStmt(&'a LockStatsStmt),
    LockTablesStmt(&'a LockTablesStmt),
    MatchAgainst(&'a MatchAgainst),
    MaxValueExpr(&'a MaxValueExpr),
    NonTransactionalDMLStmt(&'a NonTransactionalDMLStmt),
    OnCondition(&'a OnCondition),
    OnDeleteOpt(&'a OnDeleteOpt),
    OnUpdateOpt(&'a OnUpdateOpt),
    OptimizeTableStmt(&'a OptimizeTableStmt),
    OrderByClause(&'a OrderByClause),
    ParenthesesExpr(&'a ParenthesesExpr),
    PartitionByClause(&'a PartitionByClause),
    PartitionOptions(&'a PartitionOptions),
    PatternInExpr(&'a PatternInExpr),
    PatternLikeOrIlikeExpr(&'a PatternLikeOrIlikeExpr),
    PatternRegexpExpr(&'a PatternRegexpExpr),
    PlanReplayerStmt(&'a PlanReplayerStmt),
    PositionExpr(&'a PositionExpr),
    PrepareStmt(&'a PrepareStmt),
    PrivElem(&'a PrivElem),
    ProcedureBlock(&'a ProcedureBlock),
    ProcedureCloseCur(&'a ProcedureCloseCur),
    ProcedureCursor(&'a ProcedureCursor),
    ProcedureDecl(&'a ProcedureDecl),
    ProcedureElseBlock(&'a ProcedureElseBlock),
    ProcedureElseIfBlock(&'a ProcedureElseIfBlock),
    ProcedureErrorCon(&'a ProcedureErrorCon),
    ProcedureErrorControl(&'a ProcedureErrorControl),
    ProcedureErrorState(&'a ProcedureErrorState),
    ProcedureErrorVal(&'a ProcedureErrorVal),
    ProcedureFetchInto(&'a ProcedureFetchInto),
    ProcedureIfBlock(&'a ProcedureIfBlock),
    ProcedureIfInfo(&'a ProcedureIfInfo),
    ProcedureInfo(&'a ProcedureInfo),
    ProcedureJump(&'a ProcedureJump),
    ProcedureLabelBlock(&'a ProcedureLabelBlock),
    ProcedureLabelLoop(&'a ProcedureLabelLoop),
    ProcedureOpenCur(&'a ProcedureOpenCur),
    ProcedureRepeatStmt(&'a ProcedureRepeatStmt),
    ProcedureWhileStmt(&'a ProcedureWhileStmt),
    PurgeMaterializedViewLogStmt(&'a PurgeMaterializedViewLogStmt),
    QueryWatchOption(&'a QueryWatchOption),
    QueryWatchTextOption(&'a QueryWatchTextOption),
    RecommendIndexStmt(&'a RecommendIndexStmt),
    RecoverTableStmt(&'a RecoverTableStmt),
    ReferenceDef(&'a ReferenceDef),
    RefreshMaterializedViewStmt(&'a RefreshMaterializedViewStmt),
    RefreshStatsStmt(&'a RefreshStatsStmt),
    ReleaseSavepointStmt(&'a ReleaseSavepointStmt),
    RenameTableStmt(&'a RenameTableStmt),
    RenameUserStmt(&'a RenameUserStmt),
    RepairAffinityTableGroupStmt(&'a RepairAffinityTableGroupStmt),
    RepairTableStmt(&'a RepairTableStmt),
    ResourceGroupRunawayActionOption(&'a ResourceGroupRunawayActionOption),
    RestartStmt(&'a RestartStmt),
    RevokeRoleStmt(&'a RevokeRoleStmt),
    RevokeStmt(&'a RevokeStmt),
    RollbackStmt(&'a RollbackStmt),
    RowExpr(&'a RowExpr),
    SavepointStmt(&'a SavepointStmt),
    SearchCaseStmt(&'a SearchCaseStmt),
    SearchWhenThenStmt(&'a SearchWhenThenStmt),
    SelectField(&'a SelectField),
    SelectIntoOption(&'a SelectIntoOption),
    SelectStmt(&'a SelectStmt),
    SetBindingStmt(&'a SetBindingStmt),
    SetCollationExpr(&'a SetCollationExpr),
    SetConfigStmt(&'a SetConfigStmt),
    SetDefaultRoleStmt(&'a SetDefaultRoleStmt),
    SetOprSelectList(&'a SetOprSelectList),
    SetOprStmt(&'a SetOprStmt),
    SetPwdStmt(&'a SetPwdStmt),
    SetResourceGroupStmt(&'a SetResourceGroupStmt),
    SetRoleStmt(&'a SetRoleStmt),
    SetSessionStatesStmt(&'a SetSessionStatesStmt),
    SetStmt(&'a SetStmt),
    ShowStmt(&'a ShowStmt),
    ShutdownStmt(&'a ShutdownStmt),
    SimpleCaseStmt(&'a SimpleCaseStmt),
    SimpleWhenThenStmt(&'a SimpleWhenThenStmt),
    SplitIndexOption(&'a SplitIndexOption),
    SplitOption(&'a SplitOption),
    SplitRegionStmt(&'a SplitRegionStmt),
    StatsOptionsSpec(&'a StatsOptionsSpec),
    StoreParameter(&'a StoreParameter),
    StringOrUserVar(&'a StringOrUserVar),
    SubqueryExpr(&'a SubqueryExpr),
    TableName(&'a TableName),
    TableNameExpr(&'a TableNameExpr),
    TableOptimizerHint(&'a TableOptimizerHint),
    TableOption(&'a TableOption),
    TableRefsClause(&'a TableRefsClause),
    TableSample(&'a TableSample),
    TableSource(&'a TableSource),
    TableToTable(&'a TableToTable),
    TimeUnitExpr(&'a TimeUnitExpr),
    TraceStmt(&'a TraceStmt),
    TrafficStmt(&'a TrafficStmt),
    TrimDirectionExpr(&'a TrimDirectionExpr),
    TruncateTableStmt(&'a TruncateTableStmt),
    UnaryOperationExpr(&'a UnaryOperationExpr),
    UnlockStatsStmt(&'a UnlockStatsStmt),
    UnlockTablesStmt(&'a UnlockTablesStmt),
    UpdateStmt(&'a UpdateStmt),
    UseStmt(&'a UseStmt),
    UserToUser(&'a UserToUser),
    ValuesExpr(&'a ValuesExpr),
    VariableAssignment(&'a VariableAssignment),
    VariableExpr(&'a VariableExpr),
    WhenClause(&'a WhenClause),
    WildCardField(&'a WildCardField),
    WindowFuncExpr(&'a WindowFuncExpr),
    WindowSpec(&'a WindowSpec),
    WithClause(&'a WithClause),
    ValueExpr(&'a ValueExpr),
    ParamMarkerExpr(&'a ParamMarkerExpr),
}

/// A node that can be changed. The enums are nodes too, so that a node can be replaced by one of another type;
/// their only child is the node in them.
#[derive(Debug)]
pub enum NodeMut<'a> {
    AddQueryWatchStmt(&'a mut AddQueryWatchStmt),
    AdminStmt(&'a mut AdminStmt),
    AggregateFuncExpr(&'a mut AggregateFuncExpr),
    AlterDatabaseStmt(&'a mut AlterDatabaseStmt),
    AlterInstanceStmt(&'a mut AlterInstanceStmt),
    AlterMaterializedViewAction(&'a mut AlterMaterializedViewAction),
    AlterMaterializedViewLogAction(&'a mut AlterMaterializedViewLogAction),
    AlterMaterializedViewLogStmt(&'a mut AlterMaterializedViewLogStmt),
    AlterMaterializedViewStmt(&'a mut AlterMaterializedViewStmt),
    AlterPlacementPolicyStmt(&'a mut AlterPlacementPolicyStmt),
    AlterRangeStmt(&'a mut AlterRangeStmt),
    AlterResourceGroupStmt(&'a mut AlterResourceGroupStmt),
    AlterSequenceStmt(&'a mut AlterSequenceStmt),
    AlterTableSpec(&'a mut AlterTableSpec),
    AlterTableStmt(&'a mut AlterTableStmt),
    AlterUserStmt(&'a mut AlterUserStmt),
    AnalyzeTableStmt(&'a mut AnalyzeTableStmt),
    AsOfClause(&'a mut AsOfClause),
    Assignment(&'a mut Assignment),
    AttributesSpec(&'a mut AttributesSpec),
    BRIEStmt(&'a mut BRIEStmt),
    BeginStmt(&'a mut BeginStmt),
    BetweenExpr(&'a mut BetweenExpr),
    BinaryOperationExpr(&'a mut BinaryOperationExpr),
    BinlogStmt(&'a mut BinlogStmt),
    ByItem(&'a mut ByItem),
    CalibrateResourceStmt(&'a mut CalibrateResourceStmt),
    CallStmt(&'a mut CallStmt),
    CancelDistributionJobStmt(&'a mut CancelDistributionJobStmt),
    CancelMaterializedViewJobStmt(&'a mut CancelMaterializedViewJobStmt),
    CaseExpr(&'a mut CaseExpr),
    CleanupTableLockStmt(&'a mut CleanupTableLockStmt),
    ColumnDef(&'a mut ColumnDef),
    ColumnName(&'a mut ColumnName),
    ColumnNameExpr(&'a mut ColumnNameExpr),
    ColumnNameOrUserVar(&'a mut ColumnNameOrUserVar),
    ColumnOption(&'a mut ColumnOption),
    ColumnPosition(&'a mut ColumnPosition),
    CommitStmt(&'a mut CommitStmt),
    CommonTableExpression(&'a mut CommonTableExpression),
    CompactTableStmt(&'a mut CompactTableStmt),
    CompareMaterializedViewStmt(&'a mut CompareMaterializedViewStmt),
    CompareSubqueryExpr(&'a mut CompareSubqueryExpr),
    Constraint(&'a mut Constraint),
    CreateAffinityTableGroupStmt(&'a mut CreateAffinityTableGroupStmt),
    CreateBindingStmt(&'a mut CreateBindingStmt),
    CreateDatabaseStmt(&'a mut CreateDatabaseStmt),
    CreateIndexStmt(&'a mut CreateIndexStmt),
    CreateMaskingPolicyStmt(&'a mut CreateMaskingPolicyStmt),
    CreateMaterializedViewLogStmt(&'a mut CreateMaterializedViewLogStmt),
    CreateMaterializedViewStmt(&'a mut CreateMaterializedViewStmt),
    CreatePlacementPolicyStmt(&'a mut CreatePlacementPolicyStmt),
    CreateResourceGroupStmt(&'a mut CreateResourceGroupStmt),
    CreateSequenceStmt(&'a mut CreateSequenceStmt),
    CreateStatisticsStmt(&'a mut CreateStatisticsStmt),
    CreateTableStmt(&'a mut CreateTableStmt),
    CreateUserStmt(&'a mut CreateUserStmt),
    CreateViewStmt(&'a mut CreateViewStmt),
    DeallocateStmt(&'a mut DeallocateStmt),
    DefaultExpr(&'a mut DefaultExpr),
    DeleteStmt(&'a mut DeleteStmt),
    DeleteTableList(&'a mut DeleteTableList),
    DistributeTableStmt(&'a mut DistributeTableStmt),
    DoStmt(&'a mut DoStmt),
    DropAffinityTableGroupStmt(&'a mut DropAffinityTableGroupStmt),
    DropBindingStmt(&'a mut DropBindingStmt),
    DropDatabaseStmt(&'a mut DropDatabaseStmt),
    DropIndexStmt(&'a mut DropIndexStmt),
    DropMaterializedViewLogStmt(&'a mut DropMaterializedViewLogStmt),
    DropMaterializedViewStmt(&'a mut DropMaterializedViewStmt),
    DropPlacementPolicyStmt(&'a mut DropPlacementPolicyStmt),
    DropProcedureStmt(&'a mut DropProcedureStmt),
    DropQueryWatchStmt(&'a mut DropQueryWatchStmt),
    DropResourceGroupStmt(&'a mut DropResourceGroupStmt),
    DropSequenceStmt(&'a mut DropSequenceStmt),
    DropStatisticsStmt(&'a mut DropStatisticsStmt),
    DropStatsStmt(&'a mut DropStatsStmt),
    DropTableStmt(&'a mut DropTableStmt),
    DropUserStmt(&'a mut DropUserStmt),
    DynamicCalibrateResourceOption(&'a mut DynamicCalibrateResourceOption),
    ExecuteStmt(&'a mut ExecuteStmt),
    ExistsSubqueryExpr(&'a mut ExistsSubqueryExpr),
    ExplainForStmt(&'a mut ExplainForStmt),
    ExplainStmt(&'a mut ExplainStmt),
    FTSQueryFieldExpr(&'a mut FTSQueryFieldExpr),
    FieldList(&'a mut FieldList),
    FlashBackDatabaseStmt(&'a mut FlashBackDatabaseStmt),
    FlashBackTableStmt(&'a mut FlashBackTableStmt),
    FlashBackToTimestampStmt(&'a mut FlashBackToTimestampStmt),
    FlushStmt(&'a mut FlushStmt),
    FrameBound(&'a mut FrameBound),
    FrameClause(&'a mut FrameClause),
    FullTextIndexPartSpecification(&'a mut FullTextIndexPartSpecification),
    FuncCallExpr(&'a mut FuncCallExpr),
    FuncCastExpr(&'a mut FuncCastExpr),
    GetFormatSelectorExpr(&'a mut GetFormatSelectorExpr),
    GrantProxyStmt(&'a mut GrantProxyStmt),
    GrantRoleStmt(&'a mut GrantRoleStmt),
    GrantStmt(&'a mut GrantStmt),
    GroupByClause(&'a mut GroupByClause),
    HavingClause(&'a mut HavingClause),
    HelpStmt(&'a mut HelpStmt),
    ImportIntoActionStmt(&'a mut ImportIntoActionStmt),
    ImportIntoStmt(&'a mut ImportIntoStmt),
    IndexLockAndAlgorithm(&'a mut IndexLockAndAlgorithm),
    IndexOption(&'a mut IndexOption),
    IndexPartSpecification(&'a mut IndexPartSpecification),
    InsertStmt(&'a mut InsertStmt),
    IsNullExpr(&'a mut IsNullExpr),
    IsTruthExpr(&'a mut IsTruthExpr),
    JSONSumCrc32Expr(&'a mut JSONSumCrc32Expr),
    Join(&'a mut Join),
    KillStmt(&'a mut KillStmt),
    Limit(&'a mut Limit),
    LoadDataStmt(&'a mut LoadDataStmt),
    LoadStatsStmt(&'a mut LoadStatsStmt),
    LockStatsStmt(&'a mut LockStatsStmt),
    LockTablesStmt(&'a mut LockTablesStmt),
    MatchAgainst(&'a mut MatchAgainst),
    MaxValueExpr(&'a mut MaxValueExpr),
    NonTransactionalDMLStmt(&'a mut NonTransactionalDMLStmt),
    OnCondition(&'a mut OnCondition),
    OnDeleteOpt(&'a mut OnDeleteOpt),
    OnUpdateOpt(&'a mut OnUpdateOpt),
    OptimizeTableStmt(&'a mut OptimizeTableStmt),
    OrderByClause(&'a mut OrderByClause),
    ParenthesesExpr(&'a mut ParenthesesExpr),
    PartitionByClause(&'a mut PartitionByClause),
    PartitionOptions(&'a mut PartitionOptions),
    PatternInExpr(&'a mut PatternInExpr),
    PatternLikeOrIlikeExpr(&'a mut PatternLikeOrIlikeExpr),
    PatternRegexpExpr(&'a mut PatternRegexpExpr),
    PlanReplayerStmt(&'a mut PlanReplayerStmt),
    PositionExpr(&'a mut PositionExpr),
    PrepareStmt(&'a mut PrepareStmt),
    PrivElem(&'a mut PrivElem),
    ProcedureBlock(&'a mut ProcedureBlock),
    ProcedureCloseCur(&'a mut ProcedureCloseCur),
    ProcedureCursor(&'a mut ProcedureCursor),
    ProcedureDecl(&'a mut ProcedureDecl),
    ProcedureElseBlock(&'a mut ProcedureElseBlock),
    ProcedureElseIfBlock(&'a mut ProcedureElseIfBlock),
    ProcedureErrorCon(&'a mut ProcedureErrorCon),
    ProcedureErrorControl(&'a mut ProcedureErrorControl),
    ProcedureErrorState(&'a mut ProcedureErrorState),
    ProcedureErrorVal(&'a mut ProcedureErrorVal),
    ProcedureFetchInto(&'a mut ProcedureFetchInto),
    ProcedureIfBlock(&'a mut ProcedureIfBlock),
    ProcedureIfInfo(&'a mut ProcedureIfInfo),
    ProcedureInfo(&'a mut ProcedureInfo),
    ProcedureJump(&'a mut ProcedureJump),
    ProcedureLabelBlock(&'a mut ProcedureLabelBlock),
    ProcedureLabelLoop(&'a mut ProcedureLabelLoop),
    ProcedureOpenCur(&'a mut ProcedureOpenCur),
    ProcedureRepeatStmt(&'a mut ProcedureRepeatStmt),
    ProcedureWhileStmt(&'a mut ProcedureWhileStmt),
    PurgeMaterializedViewLogStmt(&'a mut PurgeMaterializedViewLogStmt),
    QueryWatchOption(&'a mut QueryWatchOption),
    QueryWatchTextOption(&'a mut QueryWatchTextOption),
    RecommendIndexStmt(&'a mut RecommendIndexStmt),
    RecoverTableStmt(&'a mut RecoverTableStmt),
    ReferenceDef(&'a mut ReferenceDef),
    RefreshMaterializedViewStmt(&'a mut RefreshMaterializedViewStmt),
    RefreshStatsStmt(&'a mut RefreshStatsStmt),
    ReleaseSavepointStmt(&'a mut ReleaseSavepointStmt),
    RenameTableStmt(&'a mut RenameTableStmt),
    RenameUserStmt(&'a mut RenameUserStmt),
    RepairAffinityTableGroupStmt(&'a mut RepairAffinityTableGroupStmt),
    RepairTableStmt(&'a mut RepairTableStmt),
    ResourceGroupRunawayActionOption(&'a mut ResourceGroupRunawayActionOption),
    RestartStmt(&'a mut RestartStmt),
    RevokeRoleStmt(&'a mut RevokeRoleStmt),
    RevokeStmt(&'a mut RevokeStmt),
    RollbackStmt(&'a mut RollbackStmt),
    RowExpr(&'a mut RowExpr),
    SavepointStmt(&'a mut SavepointStmt),
    SearchCaseStmt(&'a mut SearchCaseStmt),
    SearchWhenThenStmt(&'a mut SearchWhenThenStmt),
    SelectField(&'a mut SelectField),
    SelectIntoOption(&'a mut SelectIntoOption),
    SelectStmt(&'a mut SelectStmt),
    SetBindingStmt(&'a mut SetBindingStmt),
    SetCollationExpr(&'a mut SetCollationExpr),
    SetConfigStmt(&'a mut SetConfigStmt),
    SetDefaultRoleStmt(&'a mut SetDefaultRoleStmt),
    SetOprSelectList(&'a mut SetOprSelectList),
    SetOprStmt(&'a mut SetOprStmt),
    SetPwdStmt(&'a mut SetPwdStmt),
    SetResourceGroupStmt(&'a mut SetResourceGroupStmt),
    SetRoleStmt(&'a mut SetRoleStmt),
    SetSessionStatesStmt(&'a mut SetSessionStatesStmt),
    SetStmt(&'a mut SetStmt),
    ShowStmt(&'a mut ShowStmt),
    ShutdownStmt(&'a mut ShutdownStmt),
    SimpleCaseStmt(&'a mut SimpleCaseStmt),
    SimpleWhenThenStmt(&'a mut SimpleWhenThenStmt),
    SplitIndexOption(&'a mut SplitIndexOption),
    SplitOption(&'a mut SplitOption),
    SplitRegionStmt(&'a mut SplitRegionStmt),
    StatsOptionsSpec(&'a mut StatsOptionsSpec),
    StoreParameter(&'a mut StoreParameter),
    StringOrUserVar(&'a mut StringOrUserVar),
    SubqueryExpr(&'a mut SubqueryExpr),
    TableName(&'a mut TableName),
    TableNameExpr(&'a mut TableNameExpr),
    TableOptimizerHint(&'a mut TableOptimizerHint),
    TableOption(&'a mut TableOption),
    TableRefsClause(&'a mut TableRefsClause),
    TableSample(&'a mut TableSample),
    TableSource(&'a mut TableSource),
    TableToTable(&'a mut TableToTable),
    TimeUnitExpr(&'a mut TimeUnitExpr),
    TraceStmt(&'a mut TraceStmt),
    TrafficStmt(&'a mut TrafficStmt),
    TrimDirectionExpr(&'a mut TrimDirectionExpr),
    TruncateTableStmt(&'a mut TruncateTableStmt),
    UnaryOperationExpr(&'a mut UnaryOperationExpr),
    UnlockStatsStmt(&'a mut UnlockStatsStmt),
    UnlockTablesStmt(&'a mut UnlockTablesStmt),
    UpdateStmt(&'a mut UpdateStmt),
    UseStmt(&'a mut UseStmt),
    UserToUser(&'a mut UserToUser),
    ValuesExpr(&'a mut ValuesExpr),
    VariableAssignment(&'a mut VariableAssignment),
    VariableExpr(&'a mut VariableExpr),
    WhenClause(&'a mut WhenClause),
    WildCardField(&'a mut WildCardField),
    WindowFuncExpr(&'a mut WindowFuncExpr),
    WindowSpec(&'a mut WindowSpec),
    WithClause(&'a mut WithClause),
    ValueExpr(&'a mut ValueExpr),
    ParamMarkerExpr(&'a mut ParamMarkerExpr),
    DeclNode(&'a mut DeclNode),
    ErrNode(&'a mut ErrNode),
    Expr(&'a mut Expr),
    SetOprNode(&'a mut SetOprNode),
    ResultSet(&'a mut ResultSet),
    Stmt(&'a mut Stmt),
}

trait Each {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>));
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>));
}

impl<T: Each> Each for P<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        (**self).each(f);
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        (**self).each_mut(f);
    }
}

impl<T: Each> Each for Option<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        if let Some(x) = self {
            x.each(f);
        }
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        if let Some(x) = self {
            x.each_mut(f);
        }
    }
}

impl<T: Each> Each for Vec<T> {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        self.iter().for_each(|x| x.each(f));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        self.iter_mut().for_each(|x| x.each_mut(f));
    }
}

impl Each for AddQueryWatchStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AddQueryWatchStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AddQueryWatchStmt(self));
    }
}

impl Each for AdminStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AdminStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AdminStmt(self));
    }
}

impl Each for AggregateFuncExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AggregateFuncExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AggregateFuncExpr(self));
    }
}

impl Each for AlterDatabaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterDatabaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterDatabaseStmt(self));
    }
}

impl Each for AlterInstanceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterInstanceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterInstanceStmt(self));
    }
}

impl Each for AlterMaterializedViewAction {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterMaterializedViewAction(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterMaterializedViewAction(self));
    }
}

impl Each for AlterMaterializedViewLogAction {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterMaterializedViewLogAction(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterMaterializedViewLogAction(self));
    }
}

impl Each for AlterMaterializedViewLogStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterMaterializedViewLogStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterMaterializedViewLogStmt(self));
    }
}

impl Each for AlterMaterializedViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterMaterializedViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterMaterializedViewStmt(self));
    }
}

impl Each for AlterPlacementPolicyStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterPlacementPolicyStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterPlacementPolicyStmt(self));
    }
}

impl Each for AlterRangeStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterRangeStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterRangeStmt(self));
    }
}

impl Each for AlterResourceGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterResourceGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterResourceGroupStmt(self));
    }
}

impl Each for AlterSequenceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterSequenceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterSequenceStmt(self));
    }
}

impl Each for AlterTableSpec {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterTableSpec(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterTableSpec(self));
    }
}

impl Each for AlterTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterTableStmt(self));
    }
}

impl Each for AlterUserStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AlterUserStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AlterUserStmt(self));
    }
}

impl Each for AnalyzeTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AnalyzeTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AnalyzeTableStmt(self));
    }
}

impl Each for AsOfClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AsOfClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AsOfClause(self));
    }
}

impl Each for Assignment {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::Assignment(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Assignment(self));
    }
}

impl Each for AttributesSpec {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::AttributesSpec(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::AttributesSpec(self));
    }
}

impl Each for BRIEStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::BRIEStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::BRIEStmt(self));
    }
}

impl Each for BeginStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::BeginStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::BeginStmt(self));
    }
}

impl Each for BetweenExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::BetweenExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::BetweenExpr(self));
    }
}

impl Each for BinaryOperationExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::BinaryOperationExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::BinaryOperationExpr(self));
    }
}

impl Each for BinlogStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::BinlogStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::BinlogStmt(self));
    }
}

impl Each for ByItem {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ByItem(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ByItem(self));
    }
}

impl Each for CalibrateResourceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CalibrateResourceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CalibrateResourceStmt(self));
    }
}

impl Each for CallStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CallStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CallStmt(self));
    }
}

impl Each for CancelDistributionJobStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CancelDistributionJobStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CancelDistributionJobStmt(self));
    }
}

impl Each for CancelMaterializedViewJobStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CancelMaterializedViewJobStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CancelMaterializedViewJobStmt(self));
    }
}

impl Each for CaseExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CaseExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CaseExpr(self));
    }
}

impl Each for CleanupTableLockStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CleanupTableLockStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CleanupTableLockStmt(self));
    }
}

impl Each for ColumnDef {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnDef(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnDef(self));
    }
}

impl Each for ColumnName {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnName(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnName(self));
    }
}

impl Each for ColumnNameExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnNameExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnNameExpr(self));
    }
}

impl Each for ColumnNameOrUserVar {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnNameOrUserVar(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnNameOrUserVar(self));
    }
}

impl Each for ColumnOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnOption(self));
    }
}

impl Each for ColumnPosition {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ColumnPosition(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ColumnPosition(self));
    }
}

impl Each for CommitStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CommitStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CommitStmt(self));
    }
}

impl Each for CommonTableExpression {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CommonTableExpression(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CommonTableExpression(self));
    }
}

impl Each for CompactTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CompactTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CompactTableStmt(self));
    }
}

impl Each for CompareMaterializedViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CompareMaterializedViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CompareMaterializedViewStmt(self));
    }
}

impl Each for CompareSubqueryExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CompareSubqueryExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CompareSubqueryExpr(self));
    }
}

impl Each for Constraint {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::Constraint(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Constraint(self));
    }
}

impl Each for CreateAffinityTableGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateAffinityTableGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateAffinityTableGroupStmt(self));
    }
}

impl Each for CreateBindingStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateBindingStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateBindingStmt(self));
    }
}

impl Each for CreateDatabaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateDatabaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateDatabaseStmt(self));
    }
}

impl Each for CreateIndexStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateIndexStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateIndexStmt(self));
    }
}

impl Each for CreateMaskingPolicyStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateMaskingPolicyStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateMaskingPolicyStmt(self));
    }
}

impl Each for CreateMaterializedViewLogStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateMaterializedViewLogStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateMaterializedViewLogStmt(self));
    }
}

impl Each for CreateMaterializedViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateMaterializedViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateMaterializedViewStmt(self));
    }
}

impl Each for CreatePlacementPolicyStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreatePlacementPolicyStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreatePlacementPolicyStmt(self));
    }
}

impl Each for CreateResourceGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateResourceGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateResourceGroupStmt(self));
    }
}

impl Each for CreateSequenceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateSequenceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateSequenceStmt(self));
    }
}

impl Each for CreateStatisticsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateStatisticsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateStatisticsStmt(self));
    }
}

impl Each for CreateTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateTableStmt(self));
    }
}

impl Each for CreateUserStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateUserStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateUserStmt(self));
    }
}

impl Each for CreateViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::CreateViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::CreateViewStmt(self));
    }
}

impl Each for DeallocateStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DeallocateStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DeallocateStmt(self));
    }
}

impl Each for DefaultExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DefaultExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DefaultExpr(self));
    }
}

impl Each for DeleteStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DeleteStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DeleteStmt(self));
    }
}

impl Each for DeleteTableList {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DeleteTableList(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DeleteTableList(self));
    }
}

impl Each for DistributeTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DistributeTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DistributeTableStmt(self));
    }
}

impl Each for DoStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DoStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DoStmt(self));
    }
}

impl Each for DropAffinityTableGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropAffinityTableGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropAffinityTableGroupStmt(self));
    }
}

impl Each for DropBindingStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropBindingStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropBindingStmt(self));
    }
}

impl Each for DropDatabaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropDatabaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropDatabaseStmt(self));
    }
}

impl Each for DropIndexStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropIndexStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropIndexStmt(self));
    }
}

impl Each for DropMaterializedViewLogStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropMaterializedViewLogStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropMaterializedViewLogStmt(self));
    }
}

impl Each for DropMaterializedViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropMaterializedViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropMaterializedViewStmt(self));
    }
}

impl Each for DropPlacementPolicyStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropPlacementPolicyStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropPlacementPolicyStmt(self));
    }
}

impl Each for DropProcedureStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropProcedureStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropProcedureStmt(self));
    }
}

impl Each for DropQueryWatchStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropQueryWatchStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropQueryWatchStmt(self));
    }
}

impl Each for DropResourceGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropResourceGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropResourceGroupStmt(self));
    }
}

impl Each for DropSequenceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropSequenceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropSequenceStmt(self));
    }
}

impl Each for DropStatisticsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropStatisticsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropStatisticsStmt(self));
    }
}

impl Each for DropStatsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropStatsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropStatsStmt(self));
    }
}

impl Each for DropTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropTableStmt(self));
    }
}

impl Each for DropUserStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DropUserStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DropUserStmt(self));
    }
}

impl Each for DynamicCalibrateResourceOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::DynamicCalibrateResourceOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DynamicCalibrateResourceOption(self));
    }
}

impl Each for ExecuteStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ExecuteStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ExecuteStmt(self));
    }
}

impl Each for ExistsSubqueryExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ExistsSubqueryExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ExistsSubqueryExpr(self));
    }
}

impl Each for ExplainForStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ExplainForStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ExplainForStmt(self));
    }
}

impl Each for ExplainStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ExplainStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ExplainStmt(self));
    }
}

impl Each for FTSQueryFieldExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FTSQueryFieldExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FTSQueryFieldExpr(self));
    }
}

impl Each for FieldList {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FieldList(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FieldList(self));
    }
}

impl Each for FlashBackDatabaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FlashBackDatabaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FlashBackDatabaseStmt(self));
    }
}

impl Each for FlashBackTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FlashBackTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FlashBackTableStmt(self));
    }
}

impl Each for FlashBackToTimestampStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FlashBackToTimestampStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FlashBackToTimestampStmt(self));
    }
}

impl Each for FlushStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FlushStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FlushStmt(self));
    }
}

impl Each for FrameBound {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FrameBound(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FrameBound(self));
    }
}

impl Each for FrameClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FrameClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FrameClause(self));
    }
}

impl Each for FullTextIndexPartSpecification {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FullTextIndexPartSpecification(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FullTextIndexPartSpecification(self));
    }
}

impl Each for FuncCallExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FuncCallExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FuncCallExpr(self));
    }
}

impl Each for FuncCastExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::FuncCastExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::FuncCastExpr(self));
    }
}

impl Each for GetFormatSelectorExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::GetFormatSelectorExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::GetFormatSelectorExpr(self));
    }
}

impl Each for GrantProxyStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::GrantProxyStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::GrantProxyStmt(self));
    }
}

impl Each for GrantRoleStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::GrantRoleStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::GrantRoleStmt(self));
    }
}

impl Each for GrantStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::GrantStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::GrantStmt(self));
    }
}

impl Each for GroupByClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::GroupByClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::GroupByClause(self));
    }
}

impl Each for HavingClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::HavingClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::HavingClause(self));
    }
}

impl Each for HelpStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::HelpStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::HelpStmt(self));
    }
}

impl Each for ImportIntoActionStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ImportIntoActionStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ImportIntoActionStmt(self));
    }
}

impl Each for ImportIntoStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ImportIntoStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ImportIntoStmt(self));
    }
}

impl Each for IndexLockAndAlgorithm {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::IndexLockAndAlgorithm(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::IndexLockAndAlgorithm(self));
    }
}

impl Each for IndexOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::IndexOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::IndexOption(self));
    }
}

impl Each for IndexPartSpecification {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::IndexPartSpecification(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::IndexPartSpecification(self));
    }
}

impl Each for InsertStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::InsertStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::InsertStmt(self));
    }
}

impl Each for IsNullExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::IsNullExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::IsNullExpr(self));
    }
}

impl Each for IsTruthExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::IsTruthExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::IsTruthExpr(self));
    }
}

impl Each for JSONSumCrc32Expr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::JSONSumCrc32Expr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::JSONSumCrc32Expr(self));
    }
}

impl Each for Join {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::Join(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Join(self));
    }
}

impl Each for KillStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::KillStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::KillStmt(self));
    }
}

impl Each for Limit {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::Limit(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Limit(self));
    }
}

impl Each for LoadDataStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::LoadDataStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::LoadDataStmt(self));
    }
}

impl Each for LoadStatsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::LoadStatsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::LoadStatsStmt(self));
    }
}

impl Each for LockStatsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::LockStatsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::LockStatsStmt(self));
    }
}

impl Each for LockTablesStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::LockTablesStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::LockTablesStmt(self));
    }
}

impl Each for MatchAgainst {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::MatchAgainst(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::MatchAgainst(self));
    }
}

impl Each for MaxValueExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::MaxValueExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::MaxValueExpr(self));
    }
}

impl Each for NonTransactionalDMLStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::NonTransactionalDMLStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::NonTransactionalDMLStmt(self));
    }
}

impl Each for OnCondition {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::OnCondition(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::OnCondition(self));
    }
}

impl Each for OnDeleteOpt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::OnDeleteOpt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::OnDeleteOpt(self));
    }
}

impl Each for OnUpdateOpt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::OnUpdateOpt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::OnUpdateOpt(self));
    }
}

impl Each for OptimizeTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::OptimizeTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::OptimizeTableStmt(self));
    }
}

impl Each for OrderByClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::OrderByClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::OrderByClause(self));
    }
}

impl Each for ParenthesesExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ParenthesesExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ParenthesesExpr(self));
    }
}

impl Each for PartitionByClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PartitionByClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PartitionByClause(self));
    }
}

impl Each for PartitionDefinition {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
    }
}

impl Each for PartitionDefinitionClauseHistory {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
    }
}

impl Each for PartitionDefinitionClauseIn {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
        x.values.each(f);
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
        x.values.each_mut(f);
    }
}

impl Each for PartitionDefinitionClauseLessThan {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
        x.exprs.each(f);
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
        x.exprs.each_mut(f);
    }
}

impl Each for PartitionDefinitionClauseNone {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
    }
}

impl Each for PartitionMethod {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        let x = self;
        x.expr.each(f);
        x.column_names.each(f);
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        let x = self;
        x.expr.each_mut(f);
        x.column_names.each_mut(f);
    }
}

impl Each for PartitionOptions {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PartitionOptions(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PartitionOptions(self));
    }
}

impl Each for PatternInExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PatternInExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PatternInExpr(self));
    }
}

impl Each for PatternLikeOrIlikeExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PatternLikeOrIlikeExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PatternLikeOrIlikeExpr(self));
    }
}

impl Each for PatternRegexpExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PatternRegexpExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PatternRegexpExpr(self));
    }
}

impl Each for PlanReplayerStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PlanReplayerStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PlanReplayerStmt(self));
    }
}

impl Each for PositionExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PositionExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PositionExpr(self));
    }
}

impl Each for PrepareStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PrepareStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PrepareStmt(self));
    }
}

impl Each for PrivElem {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PrivElem(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PrivElem(self));
    }
}

impl Each for ProcedureBlock {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureBlock(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureBlock(self));
    }
}

impl Each for ProcedureCloseCur {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureCloseCur(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureCloseCur(self));
    }
}

impl Each for ProcedureCursor {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureCursor(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureCursor(self));
    }
}

impl Each for ProcedureDecl {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureDecl(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureDecl(self));
    }
}

impl Each for ProcedureElseBlock {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureElseBlock(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureElseBlock(self));
    }
}

impl Each for ProcedureElseIfBlock {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureElseIfBlock(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureElseIfBlock(self));
    }
}

impl Each for ProcedureErrorCon {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureErrorCon(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureErrorCon(self));
    }
}

impl Each for ProcedureErrorControl {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureErrorControl(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureErrorControl(self));
    }
}

impl Each for ProcedureErrorState {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureErrorState(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureErrorState(self));
    }
}

impl Each for ProcedureErrorVal {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureErrorVal(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureErrorVal(self));
    }
}

impl Each for ProcedureFetchInto {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureFetchInto(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureFetchInto(self));
    }
}

impl Each for ProcedureIfBlock {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureIfBlock(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureIfBlock(self));
    }
}

impl Each for ProcedureIfInfo {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureIfInfo(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureIfInfo(self));
    }
}

impl Each for ProcedureInfo {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureInfo(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureInfo(self));
    }
}

impl Each for ProcedureJump {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureJump(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureJump(self));
    }
}

impl Each for ProcedureLabelBlock {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureLabelBlock(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureLabelBlock(self));
    }
}

impl Each for ProcedureLabelLoop {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureLabelLoop(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureLabelLoop(self));
    }
}

impl Each for ProcedureOpenCur {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureOpenCur(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureOpenCur(self));
    }
}

impl Each for ProcedureRepeatStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureRepeatStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureRepeatStmt(self));
    }
}

impl Each for ProcedureWhileStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ProcedureWhileStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ProcedureWhileStmt(self));
    }
}

impl Each for PurgeMaterializedViewLogStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::PurgeMaterializedViewLogStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::PurgeMaterializedViewLogStmt(self));
    }
}

impl Each for QueryWatchOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::QueryWatchOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::QueryWatchOption(self));
    }
}

impl Each for QueryWatchTextOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::QueryWatchTextOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::QueryWatchTextOption(self));
    }
}

impl Each for RecommendIndexStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RecommendIndexStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RecommendIndexStmt(self));
    }
}

impl Each for RecoverTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RecoverTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RecoverTableStmt(self));
    }
}

impl Each for ReferenceDef {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ReferenceDef(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ReferenceDef(self));
    }
}

impl Each for RefreshMaterializedViewStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RefreshMaterializedViewStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RefreshMaterializedViewStmt(self));
    }
}

impl Each for RefreshStatsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RefreshStatsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RefreshStatsStmt(self));
    }
}

impl Each for ReleaseSavepointStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ReleaseSavepointStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ReleaseSavepointStmt(self));
    }
}

impl Each for RenameTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RenameTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RenameTableStmt(self));
    }
}

impl Each for RenameUserStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RenameUserStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RenameUserStmt(self));
    }
}

impl Each for RepairAffinityTableGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RepairAffinityTableGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RepairAffinityTableGroupStmt(self));
    }
}

impl Each for RepairTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RepairTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RepairTableStmt(self));
    }
}

impl Each for ResourceGroupRunawayActionOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ResourceGroupRunawayActionOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ResourceGroupRunawayActionOption(self));
    }
}

impl Each for RestartStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RestartStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RestartStmt(self));
    }
}

impl Each for RevokeRoleStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RevokeRoleStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RevokeRoleStmt(self));
    }
}

impl Each for RevokeStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RevokeStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RevokeStmt(self));
    }
}

impl Each for RollbackStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RollbackStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RollbackStmt(self));
    }
}

impl Each for RowExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::RowExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::RowExpr(self));
    }
}

impl Each for SavepointStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SavepointStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SavepointStmt(self));
    }
}

impl Each for SearchCaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SearchCaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SearchCaseStmt(self));
    }
}

impl Each for SearchWhenThenStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SearchWhenThenStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SearchWhenThenStmt(self));
    }
}

impl Each for SelectField {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SelectField(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SelectField(self));
    }
}

impl Each for SelectIntoOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SelectIntoOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SelectIntoOption(self));
    }
}

impl Each for SelectStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SelectStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SelectStmt(self));
    }
}

impl Each for SetBindingStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetBindingStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetBindingStmt(self));
    }
}

impl Each for SetCollationExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetCollationExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetCollationExpr(self));
    }
}

impl Each for SetConfigStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetConfigStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetConfigStmt(self));
    }
}

impl Each for SetDefaultRoleStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetDefaultRoleStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetDefaultRoleStmt(self));
    }
}

impl Each for SetOprSelectList {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetOprSelectList(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetOprSelectList(self));
    }
}

impl Each for SetOprStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetOprStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetOprStmt(self));
    }
}

impl Each for SetPwdStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetPwdStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetPwdStmt(self));
    }
}

impl Each for SetResourceGroupStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetResourceGroupStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetResourceGroupStmt(self));
    }
}

impl Each for SetRoleStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetRoleStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetRoleStmt(self));
    }
}

impl Each for SetSessionStatesStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetSessionStatesStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetSessionStatesStmt(self));
    }
}

impl Each for SetStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SetStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetStmt(self));
    }
}

impl Each for ShowStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ShowStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ShowStmt(self));
    }
}

impl Each for ShutdownStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ShutdownStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ShutdownStmt(self));
    }
}

impl Each for SimpleCaseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SimpleCaseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SimpleCaseStmt(self));
    }
}

impl Each for SimpleWhenThenStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SimpleWhenThenStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SimpleWhenThenStmt(self));
    }
}

impl Each for SplitIndexOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SplitIndexOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SplitIndexOption(self));
    }
}

impl Each for SplitOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SplitOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SplitOption(self));
    }
}

impl Each for SplitRegionStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SplitRegionStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SplitRegionStmt(self));
    }
}

impl Each for StatsOptionsSpec {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::StatsOptionsSpec(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::StatsOptionsSpec(self));
    }
}

impl Each for StoreParameter {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::StoreParameter(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::StoreParameter(self));
    }
}

impl Each for StringOrUserVar {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::StringOrUserVar(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::StringOrUserVar(self));
    }
}

impl Each for SubqueryExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::SubqueryExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SubqueryExpr(self));
    }
}

impl Each for TableName {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableName(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableName(self));
    }
}

impl Each for TableNameExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableNameExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableNameExpr(self));
    }
}

impl Each for TableOptimizerHint {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableOptimizerHint(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableOptimizerHint(self));
    }
}

impl Each for TableOption {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableOption(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableOption(self));
    }
}

impl Each for TableRefsClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableRefsClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableRefsClause(self));
    }
}

impl Each for TableSample {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableSample(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableSample(self));
    }
}

impl Each for TableSource {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableSource(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableSource(self));
    }
}

impl Each for TableToTable {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TableToTable(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TableToTable(self));
    }
}

impl Each for TimeUnitExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TimeUnitExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TimeUnitExpr(self));
    }
}

impl Each for TraceStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TraceStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TraceStmt(self));
    }
}

impl Each for TrafficStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TrafficStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TrafficStmt(self));
    }
}

impl Each for TrimDirectionExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TrimDirectionExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TrimDirectionExpr(self));
    }
}

impl Each for TruncateTableStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::TruncateTableStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::TruncateTableStmt(self));
    }
}

impl Each for UnaryOperationExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UnaryOperationExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UnaryOperationExpr(self));
    }
}

impl Each for UnlockStatsStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UnlockStatsStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UnlockStatsStmt(self));
    }
}

impl Each for UnlockTablesStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UnlockTablesStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UnlockTablesStmt(self));
    }
}

impl Each for UpdateStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UpdateStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UpdateStmt(self));
    }
}

impl Each for UseStmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UseStmt(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UseStmt(self));
    }
}

impl Each for UserToUser {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::UserToUser(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::UserToUser(self));
    }
}

impl Each for ValuesExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ValuesExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ValuesExpr(self));
    }
}

impl Each for VariableAssignment {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::VariableAssignment(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::VariableAssignment(self));
    }
}

impl Each for VariableExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::VariableExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::VariableExpr(self));
    }
}

impl Each for WhenClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::WhenClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::WhenClause(self));
    }
}

impl Each for WildCardField {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::WildCardField(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::WildCardField(self));
    }
}

impl Each for WindowFuncExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::WindowFuncExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::WindowFuncExpr(self));
    }
}

impl Each for WindowSpec {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::WindowSpec(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::WindowSpec(self));
    }
}

impl Each for WithClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::WithClause(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::WithClause(self));
    }
}

impl Each for ValueExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ValueExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ValueExpr(self));
    }
}

impl Each for ParamMarkerExpr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::ParamMarkerExpr(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ParamMarkerExpr(self));
    }
}

impl<'a> From<&'a DeclNode> for NodeRef<'a> {
    fn from(x: &'a DeclNode) -> Self {
        match x {
            DeclNode::ProcedureCursor(x) => Self::ProcedureCursor(x),
            DeclNode::ProcedureDecl(x) => Self::ProcedureDecl(x),
            DeclNode::ProcedureErrorControl(x) => Self::ProcedureErrorControl(x),
        }
    }
}

impl Each for DeclNode {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::DeclNode(self));
    }
}

impl<'a> From<&'a ErrNode> for NodeRef<'a> {
    fn from(x: &'a ErrNode) -> Self {
        match x {
            ErrNode::ProcedureErrorCon(x) => Self::ProcedureErrorCon(x),
            ErrNode::ProcedureErrorState(x) => Self::ProcedureErrorState(x),
            ErrNode::ProcedureErrorVal(x) => Self::ProcedureErrorVal(x),
        }
    }
}

impl Each for ErrNode {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ErrNode(self));
    }
}

impl<'a> From<&'a Expr> for NodeRef<'a> {
    fn from(x: &'a Expr) -> Self {
        match x {
            Expr::AggregateFunc(x) => Self::AggregateFuncExpr(x),
            Expr::Between(x) => Self::BetweenExpr(x),
            Expr::BinaryOperation(x) => Self::BinaryOperationExpr(x),
            Expr::Case(x) => Self::CaseExpr(x),
            Expr::ColumnName(x) => Self::ColumnNameExpr(x),
            Expr::CompareSubquery(x) => Self::CompareSubqueryExpr(x),
            Expr::Default(x) => Self::DefaultExpr(x),
            Expr::ExistsSubquery(x) => Self::ExistsSubqueryExpr(x),
            Expr::FTSQueryField(x) => Self::FTSQueryFieldExpr(x),
            Expr::FuncCall(x) => Self::FuncCallExpr(x),
            Expr::FuncCast(x) => Self::FuncCastExpr(x),
            Expr::GetFormatSelector(x) => Self::GetFormatSelectorExpr(x),
            Expr::IsNull(x) => Self::IsNullExpr(x),
            Expr::IsTruth(x) => Self::IsTruthExpr(x),
            Expr::JSONSumCrc32(x) => Self::JSONSumCrc32Expr(x),
            Expr::MatchAgainst(x) => Self::MatchAgainst(x),
            Expr::MaxValue(x) => Self::MaxValueExpr(x),
            Expr::Parentheses(x) => Self::ParenthesesExpr(x),
            Expr::PatternIn(x) => Self::PatternInExpr(x),
            Expr::PatternLikeOrIlike(x) => Self::PatternLikeOrIlikeExpr(x),
            Expr::PatternRegexp(x) => Self::PatternRegexpExpr(x),
            Expr::Position(x) => Self::PositionExpr(x),
            Expr::Row(x) => Self::RowExpr(x),
            Expr::SetCollation(x) => Self::SetCollationExpr(x),
            Expr::Subquery(x) => Self::SubqueryExpr(x),
            Expr::TableName(x) => Self::TableNameExpr(x),
            Expr::TimeUnit(x) => Self::TimeUnitExpr(x),
            Expr::TrimDirection(x) => Self::TrimDirectionExpr(x),
            Expr::UnaryOperation(x) => Self::UnaryOperationExpr(x),
            Expr::Values(x) => Self::ValuesExpr(x),
            Expr::Variable(x) => Self::VariableExpr(x),
            Expr::WindowFunc(x) => Self::WindowFuncExpr(x),
            Expr::ParamMarker(x) => Self::ParamMarkerExpr(x),
            Expr::Value(x) => Self::ValueExpr(x),
        }
    }
}

impl Each for Expr {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Expr(self));
    }
}

impl<'a> From<&'a SetOprNode> for NodeRef<'a> {
    fn from(x: &'a SetOprNode) -> Self {
        match x {
            SetOprNode::Select(x) => Self::SelectStmt(x),
            SetOprNode::SetOprSelectList(x) => Self::SetOprSelectList(x),
            SetOprNode::SetOpr(x) => Self::SetOprStmt(x),
            SetOprNode::Subquery(x) => Self::SubqueryExpr(x),
            SetOprNode::TableName(x) => Self::TableName(x),
        }
    }
}

impl Each for SetOprNode {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::SetOprNode(self));
    }
}

impl Each for PartitionDefinitionClause {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        match self {
            Self::PartitionDefinitionClauseHistory(x) => x.each(f),
            Self::PartitionDefinitionClauseIn(x) => x.each(f),
            Self::PartitionDefinitionClauseLessThan(x) => x.each(f),
            Self::PartitionDefinitionClauseNone(x) => x.each(f),
        }
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        match self {
            Self::PartitionDefinitionClauseHistory(x) => x.each_mut(f),
            Self::PartitionDefinitionClauseIn(x) => x.each_mut(f),
            Self::PartitionDefinitionClauseLessThan(x) => x.each_mut(f),
            Self::PartitionDefinitionClauseNone(x) => x.each_mut(f),
        }
    }
}

impl<'a> From<&'a ResultSet> for NodeRef<'a> {
    fn from(x: &'a ResultSet) -> Self {
        match x {
            ResultSet::Join(x) => Self::Join(x),
            ResultSet::Select(x) => Self::SelectStmt(x),
            ResultSet::SetOpr(x) => Self::SetOprStmt(x),
            ResultSet::Subquery(x) => Self::SubqueryExpr(x),
            ResultSet::TableName(x) => Self::TableName(x),
            ResultSet::TableSource(x) => Self::TableSource(x),
        }
    }
}

impl Each for ResultSet {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::ResultSet(self));
    }
}

impl<'a> From<&'a Stmt> for NodeRef<'a> {
    fn from(x: &'a Stmt) -> Self {
        match x {
            Stmt::AddQueryWatch(x) => Self::AddQueryWatchStmt(x),
            Stmt::Admin(x) => Self::AdminStmt(x),
            Stmt::AlterDatabase(x) => Self::AlterDatabaseStmt(x),
            Stmt::AlterInstance(x) => Self::AlterInstanceStmt(x),
            Stmt::AlterMaterializedViewLog(x) => Self::AlterMaterializedViewLogStmt(x),
            Stmt::AlterMaterializedView(x) => Self::AlterMaterializedViewStmt(x),
            Stmt::AlterPlacementPolicy(x) => Self::AlterPlacementPolicyStmt(x),
            Stmt::AlterRange(x) => Self::AlterRangeStmt(x),
            Stmt::AlterResourceGroup(x) => Self::AlterResourceGroupStmt(x),
            Stmt::AlterSequence(x) => Self::AlterSequenceStmt(x),
            Stmt::AlterTable(x) => Self::AlterTableStmt(x),
            Stmt::AlterUser(x) => Self::AlterUserStmt(x),
            Stmt::AnalyzeTable(x) => Self::AnalyzeTableStmt(x),
            Stmt::BRIE(x) => Self::BRIEStmt(x),
            Stmt::Begin(x) => Self::BeginStmt(x),
            Stmt::Binlog(x) => Self::BinlogStmt(x),
            Stmt::CalibrateResource(x) => Self::CalibrateResourceStmt(x),
            Stmt::Call(x) => Self::CallStmt(x),
            Stmt::CancelDistributionJob(x) => Self::CancelDistributionJobStmt(x),
            Stmt::CancelMaterializedViewJob(x) => Self::CancelMaterializedViewJobStmt(x),
            Stmt::CleanupTableLock(x) => Self::CleanupTableLockStmt(x),
            Stmt::Commit(x) => Self::CommitStmt(x),
            Stmt::CompactTable(x) => Self::CompactTableStmt(x),
            Stmt::CompareMaterializedView(x) => Self::CompareMaterializedViewStmt(x),
            Stmt::CreateAffinityTableGroup(x) => Self::CreateAffinityTableGroupStmt(x),
            Stmt::CreateBinding(x) => Self::CreateBindingStmt(x),
            Stmt::CreateDatabase(x) => Self::CreateDatabaseStmt(x),
            Stmt::CreateIndex(x) => Self::CreateIndexStmt(x),
            Stmt::CreateMaskingPolicy(x) => Self::CreateMaskingPolicyStmt(x),
            Stmt::CreateMaterializedViewLog(x) => Self::CreateMaterializedViewLogStmt(x),
            Stmt::CreateMaterializedView(x) => Self::CreateMaterializedViewStmt(x),
            Stmt::CreatePlacementPolicy(x) => Self::CreatePlacementPolicyStmt(x),
            Stmt::CreateResourceGroup(x) => Self::CreateResourceGroupStmt(x),
            Stmt::CreateSequence(x) => Self::CreateSequenceStmt(x),
            Stmt::CreateStatistics(x) => Self::CreateStatisticsStmt(x),
            Stmt::CreateTable(x) => Self::CreateTableStmt(x),
            Stmt::CreateUser(x) => Self::CreateUserStmt(x),
            Stmt::CreateView(x) => Self::CreateViewStmt(x),
            Stmt::Deallocate(x) => Self::DeallocateStmt(x),
            Stmt::Delete(x) => Self::DeleteStmt(x),
            Stmt::DistributeTable(x) => Self::DistributeTableStmt(x),
            Stmt::Do(x) => Self::DoStmt(x),
            Stmt::DropAffinityTableGroup(x) => Self::DropAffinityTableGroupStmt(x),
            Stmt::DropBinding(x) => Self::DropBindingStmt(x),
            Stmt::DropDatabase(x) => Self::DropDatabaseStmt(x),
            Stmt::DropIndex(x) => Self::DropIndexStmt(x),
            Stmt::DropMaterializedViewLog(x) => Self::DropMaterializedViewLogStmt(x),
            Stmt::DropMaterializedView(x) => Self::DropMaterializedViewStmt(x),
            Stmt::DropPlacementPolicy(x) => Self::DropPlacementPolicyStmt(x),
            Stmt::DropProcedure(x) => Self::DropProcedureStmt(x),
            Stmt::DropQueryWatch(x) => Self::DropQueryWatchStmt(x),
            Stmt::DropResourceGroup(x) => Self::DropResourceGroupStmt(x),
            Stmt::DropSequence(x) => Self::DropSequenceStmt(x),
            Stmt::DropStatistics(x) => Self::DropStatisticsStmt(x),
            Stmt::DropStats(x) => Self::DropStatsStmt(x),
            Stmt::DropTable(x) => Self::DropTableStmt(x),
            Stmt::DropUser(x) => Self::DropUserStmt(x),
            Stmt::Execute(x) => Self::ExecuteStmt(x),
            Stmt::ExplainFor(x) => Self::ExplainForStmt(x),
            Stmt::Explain(x) => Self::ExplainStmt(x),
            Stmt::FlashBackDatabase(x) => Self::FlashBackDatabaseStmt(x),
            Stmt::FlashBackTable(x) => Self::FlashBackTableStmt(x),
            Stmt::FlashBackToTimestamp(x) => Self::FlashBackToTimestampStmt(x),
            Stmt::Flush(x) => Self::FlushStmt(x),
            Stmt::GrantProxy(x) => Self::GrantProxyStmt(x),
            Stmt::GrantRole(x) => Self::GrantRoleStmt(x),
            Stmt::Grant(x) => Self::GrantStmt(x),
            Stmt::Help(x) => Self::HelpStmt(x),
            Stmt::ImportIntoAction(x) => Self::ImportIntoActionStmt(x),
            Stmt::ImportInto(x) => Self::ImportIntoStmt(x),
            Stmt::Insert(x) => Self::InsertStmt(x),
            Stmt::Kill(x) => Self::KillStmt(x),
            Stmt::LoadData(x) => Self::LoadDataStmt(x),
            Stmt::LoadStats(x) => Self::LoadStatsStmt(x),
            Stmt::LockStats(x) => Self::LockStatsStmt(x),
            Stmt::LockTables(x) => Self::LockTablesStmt(x),
            Stmt::NonTransactionalDML(x) => Self::NonTransactionalDMLStmt(x),
            Stmt::OptimizeTable(x) => Self::OptimizeTableStmt(x),
            Stmt::PlanReplayer(x) => Self::PlanReplayerStmt(x),
            Stmt::Prepare(x) => Self::PrepareStmt(x),
            Stmt::ProcedureBlock(x) => Self::ProcedureBlock(x),
            Stmt::ProcedureCloseCur(x) => Self::ProcedureCloseCur(x),
            Stmt::ProcedureElseBlock(x) => Self::ProcedureElseBlock(x),
            Stmt::ProcedureElseIfBlock(x) => Self::ProcedureElseIfBlock(x),
            Stmt::ProcedureErrorCon(x) => Self::ProcedureErrorCon(x),
            Stmt::ProcedureErrorState(x) => Self::ProcedureErrorState(x),
            Stmt::ProcedureErrorVal(x) => Self::ProcedureErrorVal(x),
            Stmt::ProcedureFetchInto(x) => Self::ProcedureFetchInto(x),
            Stmt::ProcedureIfBlock(x) => Self::ProcedureIfBlock(x),
            Stmt::ProcedureIfInfo(x) => Self::ProcedureIfInfo(x),
            Stmt::ProcedureInfo(x) => Self::ProcedureInfo(x),
            Stmt::ProcedureJump(x) => Self::ProcedureJump(x),
            Stmt::ProcedureLabelBlock(x) => Self::ProcedureLabelBlock(x),
            Stmt::ProcedureLabelLoop(x) => Self::ProcedureLabelLoop(x),
            Stmt::ProcedureOpenCur(x) => Self::ProcedureOpenCur(x),
            Stmt::ProcedureRepeat(x) => Self::ProcedureRepeatStmt(x),
            Stmt::ProcedureWhile(x) => Self::ProcedureWhileStmt(x),
            Stmt::PurgeMaterializedViewLog(x) => Self::PurgeMaterializedViewLogStmt(x),
            Stmt::RecommendIndex(x) => Self::RecommendIndexStmt(x),
            Stmt::RecoverTable(x) => Self::RecoverTableStmt(x),
            Stmt::RefreshMaterializedView(x) => Self::RefreshMaterializedViewStmt(x),
            Stmt::RefreshStats(x) => Self::RefreshStatsStmt(x),
            Stmt::ReleaseSavepoint(x) => Self::ReleaseSavepointStmt(x),
            Stmt::RenameTable(x) => Self::RenameTableStmt(x),
            Stmt::RenameUser(x) => Self::RenameUserStmt(x),
            Stmt::RepairAffinityTableGroup(x) => Self::RepairAffinityTableGroupStmt(x),
            Stmt::RepairTable(x) => Self::RepairTableStmt(x),
            Stmt::Restart(x) => Self::RestartStmt(x),
            Stmt::RevokeRole(x) => Self::RevokeRoleStmt(x),
            Stmt::Revoke(x) => Self::RevokeStmt(x),
            Stmt::Rollback(x) => Self::RollbackStmt(x),
            Stmt::Savepoint(x) => Self::SavepointStmt(x),
            Stmt::SearchCase(x) => Self::SearchCaseStmt(x),
            Stmt::SearchWhenThen(x) => Self::SearchWhenThenStmt(x),
            Stmt::Select(x) => Self::SelectStmt(x),
            Stmt::SetBinding(x) => Self::SetBindingStmt(x),
            Stmt::SetConfig(x) => Self::SetConfigStmt(x),
            Stmt::SetDefaultRole(x) => Self::SetDefaultRoleStmt(x),
            Stmt::SetOpr(x) => Self::SetOprStmt(x),
            Stmt::SetPwd(x) => Self::SetPwdStmt(x),
            Stmt::SetResourceGroup(x) => Self::SetResourceGroupStmt(x),
            Stmt::SetRole(x) => Self::SetRoleStmt(x),
            Stmt::SetSessionStates(x) => Self::SetSessionStatesStmt(x),
            Stmt::Set(x) => Self::SetStmt(x),
            Stmt::Show(x) => Self::ShowStmt(x),
            Stmt::Shutdown(x) => Self::ShutdownStmt(x),
            Stmt::SimpleCase(x) => Self::SimpleCaseStmt(x),
            Stmt::SimpleWhenThen(x) => Self::SimpleWhenThenStmt(x),
            Stmt::SplitRegion(x) => Self::SplitRegionStmt(x),
            Stmt::Trace(x) => Self::TraceStmt(x),
            Stmt::Traffic(x) => Self::TrafficStmt(x),
            Stmt::TruncateTable(x) => Self::TruncateTableStmt(x),
            Stmt::UnlockStats(x) => Self::UnlockStatsStmt(x),
            Stmt::UnlockTables(x) => Self::UnlockTablesStmt(x),
            Stmt::Update(x) => Self::UpdateStmt(x),
            Stmt::Use(x) => Self::UseStmt(x),
        }
    }
}

impl Each for Stmt {
    fn each<'a>(&'a self, f: &mut dyn FnMut(NodeRef<'a>)) {
        f(NodeRef::from(self));
    }
    fn each_mut<'a>(&'a mut self, f: &mut dyn FnMut(NodeMut<'a>)) {
        f(NodeMut::Stmt(self));
    }
}

impl<'a> NodeRef<'a> {
    /// Gives the nodes right below this one, in the order of TiDB's visitors.
    pub fn children(self, f: &mut dyn FnMut(NodeRef<'a>)) {
        match self {
            Self::AddQueryWatchStmt(x) => {
                x.query_watch_option_list.each(f);
            }
            Self::AdminStmt(x) => {
                x.tables.each(f);
                x.where_.each(f);
            }
            Self::AggregateFuncExpr(x) => {
                x.args.each(f);
                x.order.each(f);
            }
            Self::AlterMaterializedViewAction(x) => {
                for x in x.refresh.iter() {
                    x.start_with.each(f);
                    x.next.each(f);
                }
            }
            Self::AlterMaterializedViewLogAction(x) => {
                for x in x.purge.iter() {
                    x.start_with.each(f);
                    x.next.each(f);
                }
            }
            Self::AlterMaterializedViewLogStmt(x) => {
                x.table.each(f);
                x.actions.each(f);
            }
            Self::AlterMaterializedViewStmt(x) => {
                x.view_name.each(f);
                x.actions.each(f);
            }
            Self::AlterSequenceStmt(x) => {
                x.name.each(f);
            }
            Self::AlterTableSpec(x) => {
                x.constraint.each(f);
                x.new_table.each(f);
                x.split_index.each(f);
                x.new_columns.each(f);
                x.new_constraints.each(f);
                x.old_column_name.each(f);
                x.position.each(f);
                x.masking_policy_column.each(f);
                x.masking_policy_expr.each(f);
                x.partition.each(f);
                x.options.each(f);
                x.part_definitions.each(f);
            }
            Self::AlterTableStmt(x) => {
                x.table.each(f);
                x.specs.each(f);
            }
            Self::AnalyzeTableStmt(x) => {
                x.table_names.each(f);
            }
            Self::AsOfClause(x) => {
                x.ts_expr.each(f);
            }
            Self::Assignment(x) => {
                x.column.each(f);
                x.expr.each(f);
            }
            Self::BRIEStmt(x) => {
                x.tables.each(f);
            }
            Self::BeginStmt(x) => {
                x.as_of.each(f);
            }
            Self::BetweenExpr(x) => {
                x.expr.each(f);
                x.left.each(f);
                x.right.each(f);
            }
            Self::BinaryOperationExpr(x) => {
                x.l.each(f);
                x.r.each(f);
            }
            Self::ByItem(x) => {
                x.expr.each(f);
            }
            Self::CalibrateResourceStmt(x) => {
                x.dynamic_calibrate_resource_option_list.each(f);
            }
            Self::CallStmt(x) => {
                x.procedure.each(f);
            }
            Self::CaseExpr(x) => {
                x.value.each(f);
                x.when_clauses.each(f);
                x.else_clause.each(f);
            }
            Self::CleanupTableLockStmt(x) => {
                for x in &x.tables {
                    x.each(f);
                }
            }
            Self::ColumnDef(x) => {
                x.name.each(f);
                x.options.each(f);
            }
            Self::ColumnNameExpr(x) => {
                x.name.each(f);
            }
            Self::ColumnNameOrUserVar(x) => {
                x.column_name.each(f);
                x.user_var.each(f);
            }
            Self::ColumnOption(x) => {
                x.expr.each(f);
            }
            Self::ColumnPosition(x) => {
                x.relative_column.each(f);
            }
            Self::CommonTableExpression(x) => {
                x.query.each(f);
            }
            Self::CompactTableStmt(x) => {
                x.table.each(f);
            }
            Self::CompareMaterializedViewStmt(x) => {
                x.view_name.each(f);
                x.as_of.each(f);
                x.output_table.each(f);
            }
            Self::CompareSubqueryExpr(x) => {
                x.l.each(f);
                x.r.each(f);
            }
            Self::Constraint(x) => {
                if x.full_text_index_part_specifications.is_empty() {
                    x.keys.each(f);
                } else {
                    x.full_text_index_part_specifications.each(f);
                }
                x.refer.each(f);
                x.option.each(f);
                x.expr.each(f);
            }
            Self::CreateBindingStmt(x) => {
                x.origin_node.each(f);
                x.hinted_node.each(f);
                x.plan_digests.each(f);
            }
            Self::CreateIndexStmt(x) => {
                x.table.each(f);
                if x.full_text_index_part_specifications.is_empty() {
                    x.index_part_specifications.each(f);
                } else {
                    x.full_text_index_part_specifications.each(f);
                }
                x.index_option.each(f);
                x.lock_alg.each(f);
            }
            Self::CreateMaskingPolicyStmt(x) => {
                x.table.each(f);
                x.column.each(f);
                x.expr.each(f);
            }
            Self::CreateMaterializedViewLogStmt(x) => {
                x.table.each(f);
                x.options.each(f);
                for x in x.purge.iter() {
                    x.start_with.each(f);
                    x.next.each(f);
                }
            }
            Self::CreateMaterializedViewStmt(x) => {
                x.view_name.each(f);
                x.options.each(f);
                for x in x.refresh.iter() {
                    x.start_with.each(f);
                    x.next.each(f);
                }
                x.select.each(f);
            }
            Self::CreateSequenceStmt(x) => {
                x.name.each(f);
            }
            Self::CreateStatisticsStmt(x) => {
                x.table.each(f);
                x.columns.each(f);
            }
            Self::CreateTableStmt(x) => {
                x.table.each(f);
                x.refer_table.each(f);
                x.cols.each(f);
                x.constraints.each(f);
                x.split_index.each(f);
                x.select.each(f);
                x.partition.each(f);
                x.options.each(f);
            }
            Self::CreateViewStmt(x) => {
                x.view_name.each(f);
                x.select.each(f);
            }
            Self::DeleteStmt(x) => {
                x.with.each(f);
                x.table_refs.each(f);
                x.tables.each(f);
                x.where_.each(f);
                x.order.each(f);
                x.limit.each(f);
                x.returning.each(f);
            }
            Self::DeleteTableList(x) => {
                x.tables.each(f);
            }
            Self::DistributeTableStmt(x) => {
                x.table.each(f);
            }
            Self::DoStmt(x) => {
                x.exprs.each(f);
            }
            Self::DropBindingStmt(x) => {
                x.origin_node.each(f);
                x.hinted_node.each(f);
                x.sql_digests.each(f);
            }
            Self::DropIndexStmt(x) => {
                x.table.each(f);
                x.lock_alg.each(f);
            }
            Self::DropMaterializedViewLogStmt(x) => {
                x.table.each(f);
            }
            Self::DropMaterializedViewStmt(x) => {
                x.view_name.each(f);
            }
            Self::DropSequenceStmt(x) => {
                x.sequences.each(f);
            }
            Self::DropStatsStmt(x) => {
                x.tables.each(f);
            }
            Self::DropTableStmt(x) => {
                x.tables.each(f);
            }
            Self::DynamicCalibrateResourceOption(x) => {
                x.ts.each(f);
            }
            Self::ExecuteStmt(x) => {
                x.using_vars.each(f);
            }
            Self::ExistsSubqueryExpr(x) => {
                x.sel.each(f);
            }
            Self::ExplainStmt(x) => {
                x.stmt.each(f);
            }
            Self::FTSQueryFieldExpr(x) => {
                x.expr.each(f);
            }
            Self::FieldList(x) => {
                x.fields.each(f);
            }
            Self::FlashBackTableStmt(x) => {
                x.table.each(f);
            }
            Self::FlashBackToTimestampStmt(x) => {
                x.tables.each(f);
                x.flashback_ts.each(f);
            }
            Self::FlushStmt(x) => {
                x.tables.each(f);
            }
            Self::FrameBound(x) => {
                x.expr.each(f);
            }
            Self::FrameClause(x) => {
                x.extent.start.each(f);
                x.extent.end.each(f);
            }
            Self::FullTextIndexPartSpecification(x) => {
                x.column.each(f);
            }
            Self::FuncCallExpr(x) => {
                x.args.each(f);
            }
            Self::FuncCastExpr(x) => {
                x.expr.each(f);
            }
            Self::GrantStmt(x) => {
                x.privs.each(f);
            }
            Self::GroupByClause(x) => {
                x.items.each(f);
            }
            Self::HavingClause(x) => {
                x.expr.each(f);
            }
            Self::ImportIntoStmt(x) => {
                x.table.each(f);
                x.columns_and_user_vars.each(f);
                x.column_assignments.each(f);
                x.select.each(f);
            }
            Self::IndexOption(x) => {
                x.split_opt.each(f);
            }
            Self::IndexPartSpecification(x) => {
                x.expr.each(f);
                x.column.each(f);
            }
            Self::InsertStmt(x) => {
                x.select.each(f);
                x.table.each(f);
                x.columns.each(f);
                x.lists.each(f);
                x.on_duplicate.each(f);
                x.returning.each(f);
            }
            Self::IsNullExpr(x) => {
                x.expr.each(f);
            }
            Self::IsTruthExpr(x) => {
                x.expr.each(f);
            }
            Self::JSONSumCrc32Expr(x) => {
                x.expr.each(f);
            }
            Self::Join(x) => {
                x.left.each(f);
                x.right.each(f);
                x.on.each(f);
                x.using.each(f);
            }
            Self::Limit(x) => {
                x.count.each(f);
                x.offset.each(f);
            }
            Self::LoadDataStmt(x) => {
                x.table.each(f);
                x.columns.each(f);
                x.column_assignments.each(f);
                x.columns_and_user_vars.each(f);
            }
            Self::LockStatsStmt(x) => {
                x.tables.each(f);
            }
            Self::LockTablesStmt(x) => {
                for x in &x.table_locks {
                    x.table.each(f);
                }
            }
            Self::MatchAgainst(x) => {
                x.column_names.each(f);
                x.against.each(f);
            }
            Self::NonTransactionalDMLStmt(x) => {
                x.shard_column.each(f);
                x.dml_stmt.each(f);
            }
            Self::OnCondition(x) => {
                x.expr.each(f);
            }
            Self::OrderByClause(x) => {
                x.items.each(f);
            }
            Self::ParenthesesExpr(x) => {
                x.expr.each(f);
            }
            Self::PartitionByClause(x) => {
                x.items.each(f);
            }
            Self::PartitionOptions(x) => {
                x.partition_method.each(f);
                x.sub.each(f);
                x.definitions.each(f);
            }
            Self::PatternInExpr(x) => {
                x.expr.each(f);
                x.list.each(f);
                x.sel.each(f);
            }
            Self::PatternLikeOrIlikeExpr(x) => {
                x.expr.each(f);
                x.pattern.each(f);
            }
            Self::PatternRegexpExpr(x) => {
                x.expr.each(f);
                x.pattern.each(f);
            }
            Self::PlanReplayerStmt(x) => {
                x.historical_stats_info.each(f);
                x.where_.each(f);
                x.order_by.each(f);
                x.limit.each(f);
                x.stmt.each(f);
            }
            Self::PositionExpr(x) => {
                x.p.each(f);
            }
            Self::PrepareStmt(x) => {
                x.sql_var.each(f);
            }
            Self::PrivElem(x) => {
                x.cols.each(f);
            }
            Self::ProcedureBlock(x) => {
                x.procedure_vars.each(f);
            }
            Self::ProcedureDecl(x) => {
                x.decl_default.each(f);
            }
            Self::ProcedureElseIfBlock(x) => {
                x.procedure_if_stmt.each(f);
            }
            Self::ProcedureErrorControl(x) => {
                x.error_con.each(f);
            }
            Self::ProcedureIfBlock(x) => {
                x.if_expr.each(f);
                x.procedure_else_stmt.each(f);
            }
            Self::ProcedureIfInfo(x) => {
                x.if_body.each(f);
            }
            Self::ProcedureInfo(x) => {
                x.procedure_param.each(f);
                x.procedure_body.each(f);
            }
            Self::ProcedureLabelBlock(x) => {
                x.block.each(f);
            }
            Self::ProcedureLabelLoop(x) => {
                x.block.each(f);
            }
            Self::ProcedureRepeatStmt(x) => {
                x.body.each(f);
                x.condition.each(f);
            }
            Self::ProcedureWhileStmt(x) => {
                x.condition.each(f);
                x.body.each(f);
            }
            Self::PurgeMaterializedViewLogStmt(x) => {
                x.table.each(f);
            }
            Self::QueryWatchOption(x) => {
                for x in x.resource_group_option.iter() {
                    x.group_name_expr.each(f);
                }
                x.action_option.each(f);
                x.text_option.each(f);
            }
            Self::QueryWatchTextOption(x) => {
                x.pattern_expr.each(f);
            }
            Self::RecoverTableStmt(x) => {
                x.table.each(f);
            }
            Self::ReferenceDef(x) => {
                x.table.each(f);
                x.index_part_specifications.each(f);
                x.on_delete.each(f);
                x.on_update.each(f);
            }
            Self::RefreshMaterializedViewStmt(x) => {
                x.view_name.each(f);
                x.as_of.each(f);
            }
            Self::RenameTableStmt(x) => {
                x.table_to_tables.each(f);
            }
            Self::RenameUserStmt(x) => {
                x.user_to_users.each(f);
            }
            Self::RepairTableStmt(x) => {
                x.table.each(f);
                x.create_stmt.each(f);
            }
            Self::RevokeStmt(x) => {
                x.privs.each(f);
            }
            Self::RowExpr(x) => {
                x.values.each(f);
            }
            Self::SearchCaseStmt(x) => {
                x.when_cases.each(f);
            }
            Self::SearchWhenThenStmt(x) => {
                x.expr.each(f);
            }
            Self::SelectField(x) => {
                x.expr.each(f);
            }
            Self::SelectStmt(x) => {
                x.with.each(f);
                x.table_hints.each(f);
                x.fields.each(f);
                x.from.each(f);
                x.where_.each(f);
                x.group_by.each(f);
                x.having.each(f);
                x.lists.each(f);
                for x in &x.window_specs {
                    x.each(f);
                }
                x.order_by.each(f);
                x.limit.each(f);
                for x in x.lock_info.iter() {
                    x.tables.each(f);
                }
            }
            Self::SetBindingStmt(x) => {
                x.origin_node.each(f);
                x.hinted_node.each(f);
            }
            Self::SetCollationExpr(x) => {
                x.expr.each(f);
            }
            Self::SetConfigStmt(x) => {
                x.value.each(f);
            }
            Self::SetOprSelectList(x) => {
                x.with.each(f);
                x.selects.each(f);
                x.order_by.each(f);
                x.limit.each(f);
            }
            Self::SetOprStmt(x) => {
                x.with.each(f);
                x.select_list.each(f);
                x.order_by.each(f);
                x.limit.each(f);
            }
            Self::SetStmt(x) => {
                x.variables.each(f);
            }
            Self::ShowStmt(x) => {
                x.table.each(f);
                x.column.each(f);
                x.pattern.each(f);
                x.where_.each(f);
                x.limit.each(f);
            }
            Self::SimpleCaseStmt(x) => {
                x.condition.each(f);
                x.when_cases.each(f);
                x.else_cases.each(f);
            }
            Self::SimpleWhenThenStmt(x) => {
                x.expr.each(f);
            }
            Self::SplitIndexOption(x) => {
                x.split_opt.each(f);
            }
            Self::SplitOption(x) => {
                x.lower.each(f);
                x.upper.each(f);
                x.value_lists.each(f);
            }
            Self::SplitRegionStmt(x) => {
                x.table.each(f);
                x.split_opt.each(f);
            }
            Self::StringOrUserVar(x) => {
                x.user_var.each(f);
            }
            Self::SubqueryExpr(x) => {
                x.query.each(f);
            }
            Self::TableName(x) => {
                x.table_sample.each(f);
                x.as_of.each(f);
            }
            Self::TableNameExpr(x) => {
                x.name.each(f);
            }
            Self::TableOption(x) => {
                x.value.each(f);
                x.time_unit_value.each(f);
            }
            Self::TableRefsClause(x) => {
                x.table_refs.each(f);
            }
            Self::TableSample(x) => {
                x.expr.each(f);
                x.repeatable_seed.each(f);
            }
            Self::TableSource(x) => {
                x.source.each(f);
            }
            Self::TableToTable(x) => {
                x.old_table.each(f);
                x.new_table.each(f);
            }
            Self::TraceStmt(x) => {
                x.stmt.each(f);
            }
            Self::TruncateTableStmt(x) => {
                x.table.each(f);
            }
            Self::UnaryOperationExpr(x) => {
                x.v.each(f);
            }
            Self::UnlockStatsStmt(x) => {
                x.tables.each(f);
            }
            Self::UpdateStmt(x) => {
                x.with.each(f);
                x.table_refs.each(f);
                x.list.each(f);
                x.where_.each(f);
                x.order.each(f);
                x.limit.each(f);
                x.returning.each(f);
            }
            Self::ValuesExpr(x) => {
                x.column.each(f);
            }
            Self::VariableAssignment(x) => {
                x.value.each(f);
            }
            Self::VariableExpr(x) => {
                x.value.each(f);
            }
            Self::WhenClause(x) => {
                x.expr.each(f);
                x.result.each(f);
            }
            Self::WindowFuncExpr(x) => {
                x.args.each(f);
                x.spec.each(f);
            }
            Self::WindowSpec(x) => {
                x.partition_by.each(f);
                x.order_by.each(f);
                x.frame.each(f);
            }
            Self::WithClause(x) => {
                x.ct_es.each(f);
            }
            _ => {}
        }
    }
}

impl<'a> NodeMut<'a> {
    /// Gives the nodes right below this one, in the order of TiDB's visitors.
    pub fn children(self, f: &mut dyn FnMut(NodeMut<'a>)) {
        match self {
            Self::AddQueryWatchStmt(x) => {
                x.query_watch_option_list.each_mut(f);
            }
            Self::AdminStmt(x) => {
                x.tables.each_mut(f);
                x.where_.each_mut(f);
            }
            Self::AggregateFuncExpr(x) => {
                x.args.each_mut(f);
                x.order.each_mut(f);
            }
            Self::AlterMaterializedViewAction(x) => {
                for x in x.refresh.iter_mut() {
                    let x = &mut **x;
                    x.start_with.each_mut(f);
                    x.next.each_mut(f);
                }
            }
            Self::AlterMaterializedViewLogAction(x) => {
                for x in x.purge.iter_mut() {
                    let x = &mut **x;
                    x.start_with.each_mut(f);
                    x.next.each_mut(f);
                }
            }
            Self::AlterMaterializedViewLogStmt(x) => {
                x.table.each_mut(f);
                x.actions.each_mut(f);
            }
            Self::AlterMaterializedViewStmt(x) => {
                x.view_name.each_mut(f);
                x.actions.each_mut(f);
            }
            Self::AlterSequenceStmt(x) => {
                x.name.each_mut(f);
            }
            Self::AlterTableSpec(x) => {
                x.constraint.each_mut(f);
                x.new_table.each_mut(f);
                x.split_index.each_mut(f);
                x.new_columns.each_mut(f);
                x.new_constraints.each_mut(f);
                x.old_column_name.each_mut(f);
                x.position.each_mut(f);
                x.masking_policy_column.each_mut(f);
                x.masking_policy_expr.each_mut(f);
                x.partition.each_mut(f);
                x.options.each_mut(f);
                x.part_definitions.each_mut(f);
            }
            Self::AlterTableStmt(x) => {
                x.table.each_mut(f);
                x.specs.each_mut(f);
            }
            Self::AnalyzeTableStmt(x) => {
                x.table_names.each_mut(f);
            }
            Self::AsOfClause(x) => {
                x.ts_expr.each_mut(f);
            }
            Self::Assignment(x) => {
                x.column.each_mut(f);
                x.expr.each_mut(f);
            }
            Self::BRIEStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::BeginStmt(x) => {
                x.as_of.each_mut(f);
            }
            Self::BetweenExpr(x) => {
                x.expr.each_mut(f);
                x.left.each_mut(f);
                x.right.each_mut(f);
            }
            Self::BinaryOperationExpr(x) => {
                x.l.each_mut(f);
                x.r.each_mut(f);
            }
            Self::ByItem(x) => {
                x.expr.each_mut(f);
            }
            Self::CalibrateResourceStmt(x) => {
                x.dynamic_calibrate_resource_option_list.each_mut(f);
            }
            Self::CallStmt(x) => {
                x.procedure.each_mut(f);
            }
            Self::CaseExpr(x) => {
                x.value.each_mut(f);
                x.when_clauses.each_mut(f);
                x.else_clause.each_mut(f);
            }
            Self::CleanupTableLockStmt(x) => {
                for x in &mut x.tables {
                    x.each_mut(f);
                }
            }
            Self::ColumnDef(x) => {
                x.name.each_mut(f);
                x.options.each_mut(f);
            }
            Self::ColumnNameExpr(x) => {
                x.name.each_mut(f);
            }
            Self::ColumnNameOrUserVar(x) => {
                x.column_name.each_mut(f);
                x.user_var.each_mut(f);
            }
            Self::ColumnOption(x) => {
                x.expr.each_mut(f);
            }
            Self::ColumnPosition(x) => {
                x.relative_column.each_mut(f);
            }
            Self::CommonTableExpression(x) => {
                x.query.each_mut(f);
            }
            Self::CompactTableStmt(x) => {
                x.table.each_mut(f);
            }
            Self::CompareMaterializedViewStmt(x) => {
                x.view_name.each_mut(f);
                x.as_of.each_mut(f);
                x.output_table.each_mut(f);
            }
            Self::CompareSubqueryExpr(x) => {
                x.l.each_mut(f);
                x.r.each_mut(f);
            }
            Self::Constraint(x) => {
                if x.full_text_index_part_specifications.is_empty() {
                    x.keys.each_mut(f);
                } else {
                    x.full_text_index_part_specifications.each_mut(f);
                }
                x.refer.each_mut(f);
                x.option.each_mut(f);
                x.expr.each_mut(f);
            }
            Self::CreateBindingStmt(x) => {
                x.origin_node.each_mut(f);
                x.hinted_node.each_mut(f);
                x.plan_digests.each_mut(f);
            }
            Self::CreateIndexStmt(x) => {
                x.table.each_mut(f);
                if x.full_text_index_part_specifications.is_empty() {
                    x.index_part_specifications.each_mut(f);
                } else {
                    x.full_text_index_part_specifications.each_mut(f);
                }
                x.index_option.each_mut(f);
                x.lock_alg.each_mut(f);
            }
            Self::CreateMaskingPolicyStmt(x) => {
                x.table.each_mut(f);
                x.column.each_mut(f);
                x.expr.each_mut(f);
            }
            Self::CreateMaterializedViewLogStmt(x) => {
                x.table.each_mut(f);
                x.options.each_mut(f);
                for x in x.purge.iter_mut() {
                    let x = &mut **x;
                    x.start_with.each_mut(f);
                    x.next.each_mut(f);
                }
            }
            Self::CreateMaterializedViewStmt(x) => {
                x.view_name.each_mut(f);
                x.options.each_mut(f);
                for x in x.refresh.iter_mut() {
                    let x = &mut **x;
                    x.start_with.each_mut(f);
                    x.next.each_mut(f);
                }
                x.select.each_mut(f);
            }
            Self::CreateSequenceStmt(x) => {
                x.name.each_mut(f);
            }
            Self::CreateStatisticsStmt(x) => {
                x.table.each_mut(f);
                x.columns.each_mut(f);
            }
            Self::CreateTableStmt(x) => {
                x.table.each_mut(f);
                x.refer_table.each_mut(f);
                x.cols.each_mut(f);
                x.constraints.each_mut(f);
                x.split_index.each_mut(f);
                x.select.each_mut(f);
                x.partition.each_mut(f);
                x.options.each_mut(f);
            }
            Self::CreateViewStmt(x) => {
                x.view_name.each_mut(f);
                x.select.each_mut(f);
            }
            Self::DeleteStmt(x) => {
                x.with.each_mut(f);
                x.table_refs.each_mut(f);
                x.tables.each_mut(f);
                x.where_.each_mut(f);
                x.order.each_mut(f);
                x.limit.each_mut(f);
                x.returning.each_mut(f);
            }
            Self::DeleteTableList(x) => {
                x.tables.each_mut(f);
            }
            Self::DistributeTableStmt(x) => {
                x.table.each_mut(f);
            }
            Self::DoStmt(x) => {
                x.exprs.each_mut(f);
            }
            Self::DropBindingStmt(x) => {
                x.origin_node.each_mut(f);
                x.hinted_node.each_mut(f);
                x.sql_digests.each_mut(f);
            }
            Self::DropIndexStmt(x) => {
                x.table.each_mut(f);
                x.lock_alg.each_mut(f);
            }
            Self::DropMaterializedViewLogStmt(x) => {
                x.table.each_mut(f);
            }
            Self::DropMaterializedViewStmt(x) => {
                x.view_name.each_mut(f);
            }
            Self::DropSequenceStmt(x) => {
                x.sequences.each_mut(f);
            }
            Self::DropStatsStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::DropTableStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::DynamicCalibrateResourceOption(x) => {
                x.ts.each_mut(f);
            }
            Self::ExecuteStmt(x) => {
                x.using_vars.each_mut(f);
            }
            Self::ExistsSubqueryExpr(x) => {
                x.sel.each_mut(f);
            }
            Self::ExplainStmt(x) => {
                x.stmt.each_mut(f);
            }
            Self::FTSQueryFieldExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::FieldList(x) => {
                x.fields.each_mut(f);
            }
            Self::FlashBackTableStmt(x) => {
                x.table.each_mut(f);
            }
            Self::FlashBackToTimestampStmt(x) => {
                x.tables.each_mut(f);
                x.flashback_ts.each_mut(f);
            }
            Self::FlushStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::FrameBound(x) => {
                x.expr.each_mut(f);
            }
            Self::FrameClause(x) => {
                x.extent.start.each_mut(f);
                x.extent.end.each_mut(f);
            }
            Self::FullTextIndexPartSpecification(x) => {
                x.column.each_mut(f);
            }
            Self::FuncCallExpr(x) => {
                x.args.each_mut(f);
            }
            Self::FuncCastExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::GrantStmt(x) => {
                x.privs.each_mut(f);
            }
            Self::GroupByClause(x) => {
                x.items.each_mut(f);
            }
            Self::HavingClause(x) => {
                x.expr.each_mut(f);
            }
            Self::ImportIntoStmt(x) => {
                x.table.each_mut(f);
                x.columns_and_user_vars.each_mut(f);
                x.column_assignments.each_mut(f);
                x.select.each_mut(f);
            }
            Self::IndexOption(x) => {
                x.split_opt.each_mut(f);
            }
            Self::IndexPartSpecification(x) => {
                x.expr.each_mut(f);
                x.column.each_mut(f);
            }
            Self::InsertStmt(x) => {
                x.select.each_mut(f);
                x.table.each_mut(f);
                x.columns.each_mut(f);
                x.lists.each_mut(f);
                x.on_duplicate.each_mut(f);
                x.returning.each_mut(f);
            }
            Self::IsNullExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::IsTruthExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::JSONSumCrc32Expr(x) => {
                x.expr.each_mut(f);
            }
            Self::Join(x) => {
                x.left.each_mut(f);
                x.right.each_mut(f);
                x.on.each_mut(f);
                x.using.each_mut(f);
            }
            Self::Limit(x) => {
                x.count.each_mut(f);
                x.offset.each_mut(f);
            }
            Self::LoadDataStmt(x) => {
                x.table.each_mut(f);
                x.columns.each_mut(f);
                x.column_assignments.each_mut(f);
                x.columns_and_user_vars.each_mut(f);
            }
            Self::LockStatsStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::LockTablesStmt(x) => {
                for x in &mut x.table_locks {
                    x.table.each_mut(f);
                }
            }
            Self::MatchAgainst(x) => {
                x.column_names.each_mut(f);
                x.against.each_mut(f);
            }
            Self::NonTransactionalDMLStmt(x) => {
                x.shard_column.each_mut(f);
                x.dml_stmt.each_mut(f);
            }
            Self::OnCondition(x) => {
                x.expr.each_mut(f);
            }
            Self::OrderByClause(x) => {
                x.items.each_mut(f);
            }
            Self::ParenthesesExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::PartitionByClause(x) => {
                x.items.each_mut(f);
            }
            Self::PartitionOptions(x) => {
                x.partition_method.each_mut(f);
                x.sub.each_mut(f);
                x.definitions.each_mut(f);
            }
            Self::PatternInExpr(x) => {
                x.expr.each_mut(f);
                x.list.each_mut(f);
                x.sel.each_mut(f);
            }
            Self::PatternLikeOrIlikeExpr(x) => {
                x.expr.each_mut(f);
                x.pattern.each_mut(f);
            }
            Self::PatternRegexpExpr(x) => {
                x.expr.each_mut(f);
                x.pattern.each_mut(f);
            }
            Self::PlanReplayerStmt(x) => {
                x.historical_stats_info.each_mut(f);
                x.where_.each_mut(f);
                x.order_by.each_mut(f);
                x.limit.each_mut(f);
                x.stmt.each_mut(f);
            }
            Self::PositionExpr(x) => {
                x.p.each_mut(f);
            }
            Self::PrepareStmt(x) => {
                x.sql_var.each_mut(f);
            }
            Self::PrivElem(x) => {
                x.cols.each_mut(f);
            }
            Self::ProcedureBlock(x) => {
                x.procedure_vars.each_mut(f);
            }
            Self::ProcedureDecl(x) => {
                x.decl_default.each_mut(f);
            }
            Self::ProcedureElseIfBlock(x) => {
                x.procedure_if_stmt.each_mut(f);
            }
            Self::ProcedureErrorControl(x) => {
                x.error_con.each_mut(f);
            }
            Self::ProcedureIfBlock(x) => {
                x.if_expr.each_mut(f);
                x.procedure_else_stmt.each_mut(f);
            }
            Self::ProcedureIfInfo(x) => {
                x.if_body.each_mut(f);
            }
            Self::ProcedureInfo(x) => {
                x.procedure_param.each_mut(f);
                x.procedure_body.each_mut(f);
            }
            Self::ProcedureLabelBlock(x) => {
                x.block.each_mut(f);
            }
            Self::ProcedureLabelLoop(x) => {
                x.block.each_mut(f);
            }
            Self::ProcedureRepeatStmt(x) => {
                x.body.each_mut(f);
                x.condition.each_mut(f);
            }
            Self::ProcedureWhileStmt(x) => {
                x.condition.each_mut(f);
                x.body.each_mut(f);
            }
            Self::PurgeMaterializedViewLogStmt(x) => {
                x.table.each_mut(f);
            }
            Self::QueryWatchOption(x) => {
                for x in x.resource_group_option.iter_mut() {
                    let x = &mut **x;
                    x.group_name_expr.each_mut(f);
                }
                x.action_option.each_mut(f);
                x.text_option.each_mut(f);
            }
            Self::QueryWatchTextOption(x) => {
                x.pattern_expr.each_mut(f);
            }
            Self::RecoverTableStmt(x) => {
                x.table.each_mut(f);
            }
            Self::ReferenceDef(x) => {
                x.table.each_mut(f);
                x.index_part_specifications.each_mut(f);
                x.on_delete.each_mut(f);
                x.on_update.each_mut(f);
            }
            Self::RefreshMaterializedViewStmt(x) => {
                x.view_name.each_mut(f);
                x.as_of.each_mut(f);
            }
            Self::RenameTableStmt(x) => {
                x.table_to_tables.each_mut(f);
            }
            Self::RenameUserStmt(x) => {
                x.user_to_users.each_mut(f);
            }
            Self::RepairTableStmt(x) => {
                x.table.each_mut(f);
                x.create_stmt.each_mut(f);
            }
            Self::RevokeStmt(x) => {
                x.privs.each_mut(f);
            }
            Self::RowExpr(x) => {
                x.values.each_mut(f);
            }
            Self::SearchCaseStmt(x) => {
                x.when_cases.each_mut(f);
            }
            Self::SearchWhenThenStmt(x) => {
                x.expr.each_mut(f);
            }
            Self::SelectField(x) => {
                x.expr.each_mut(f);
            }
            Self::SelectStmt(x) => {
                x.with.each_mut(f);
                x.table_hints.each_mut(f);
                x.fields.each_mut(f);
                x.from.each_mut(f);
                x.where_.each_mut(f);
                x.group_by.each_mut(f);
                x.having.each_mut(f);
                x.lists.each_mut(f);
                for x in &mut x.window_specs {
                    x.each_mut(f);
                }
                x.order_by.each_mut(f);
                x.limit.each_mut(f);
                for x in x.lock_info.iter_mut() {
                    let x = &mut **x;
                    x.tables.each_mut(f);
                }
            }
            Self::SetBindingStmt(x) => {
                x.origin_node.each_mut(f);
                x.hinted_node.each_mut(f);
            }
            Self::SetCollationExpr(x) => {
                x.expr.each_mut(f);
            }
            Self::SetConfigStmt(x) => {
                x.value.each_mut(f);
            }
            Self::SetOprSelectList(x) => {
                x.with.each_mut(f);
                x.selects.each_mut(f);
                x.order_by.each_mut(f);
                x.limit.each_mut(f);
            }
            Self::SetOprStmt(x) => {
                x.with.each_mut(f);
                x.select_list.each_mut(f);
                x.order_by.each_mut(f);
                x.limit.each_mut(f);
            }
            Self::SetStmt(x) => {
                x.variables.each_mut(f);
            }
            Self::ShowStmt(x) => {
                x.table.each_mut(f);
                x.column.each_mut(f);
                x.pattern.each_mut(f);
                x.where_.each_mut(f);
                x.limit.each_mut(f);
            }
            Self::SimpleCaseStmt(x) => {
                x.condition.each_mut(f);
                x.when_cases.each_mut(f);
                x.else_cases.each_mut(f);
            }
            Self::SimpleWhenThenStmt(x) => {
                x.expr.each_mut(f);
            }
            Self::SplitIndexOption(x) => {
                x.split_opt.each_mut(f);
            }
            Self::SplitOption(x) => {
                x.lower.each_mut(f);
                x.upper.each_mut(f);
                x.value_lists.each_mut(f);
            }
            Self::SplitRegionStmt(x) => {
                x.table.each_mut(f);
                x.split_opt.each_mut(f);
            }
            Self::StringOrUserVar(x) => {
                x.user_var.each_mut(f);
            }
            Self::SubqueryExpr(x) => {
                x.query.each_mut(f);
            }
            Self::TableName(x) => {
                x.table_sample.each_mut(f);
                x.as_of.each_mut(f);
            }
            Self::TableNameExpr(x) => {
                x.name.each_mut(f);
            }
            Self::TableOption(x) => {
                x.value.each_mut(f);
                x.time_unit_value.each_mut(f);
            }
            Self::TableRefsClause(x) => {
                x.table_refs.each_mut(f);
            }
            Self::TableSample(x) => {
                x.expr.each_mut(f);
                x.repeatable_seed.each_mut(f);
            }
            Self::TableSource(x) => {
                x.source.each_mut(f);
            }
            Self::TableToTable(x) => {
                x.old_table.each_mut(f);
                x.new_table.each_mut(f);
            }
            Self::TraceStmt(x) => {
                x.stmt.each_mut(f);
            }
            Self::TruncateTableStmt(x) => {
                x.table.each_mut(f);
            }
            Self::UnaryOperationExpr(x) => {
                x.v.each_mut(f);
            }
            Self::UnlockStatsStmt(x) => {
                x.tables.each_mut(f);
            }
            Self::UpdateStmt(x) => {
                x.with.each_mut(f);
                x.table_refs.each_mut(f);
                x.list.each_mut(f);
                x.where_.each_mut(f);
                x.order.each_mut(f);
                x.limit.each_mut(f);
                x.returning.each_mut(f);
            }
            Self::ValuesExpr(x) => {
                x.column.each_mut(f);
            }
            Self::VariableAssignment(x) => {
                x.value.each_mut(f);
            }
            Self::VariableExpr(x) => {
                x.value.each_mut(f);
            }
            Self::WhenClause(x) => {
                x.expr.each_mut(f);
                x.result.each_mut(f);
            }
            Self::WindowFuncExpr(x) => {
                x.args.each_mut(f);
                x.spec.each_mut(f);
            }
            Self::WindowSpec(x) => {
                x.partition_by.each_mut(f);
                x.order_by.each_mut(f);
                x.frame.each_mut(f);
            }
            Self::WithClause(x) => {
                x.ct_es.each_mut(f);
            }
            Self::DeclNode(x) => match x {
                DeclNode::ProcedureCursor(x) => x.each_mut(f),
                DeclNode::ProcedureDecl(x) => x.each_mut(f),
                DeclNode::ProcedureErrorControl(x) => x.each_mut(f),
            },
            Self::ErrNode(x) => match x {
                ErrNode::ProcedureErrorCon(x) => x.each_mut(f),
                ErrNode::ProcedureErrorState(x) => x.each_mut(f),
                ErrNode::ProcedureErrorVal(x) => x.each_mut(f),
            },
            Self::Expr(x) => match x {
                Expr::AggregateFunc(x) => x.each_mut(f),
                Expr::Between(x) => x.each_mut(f),
                Expr::BinaryOperation(x) => x.each_mut(f),
                Expr::Case(x) => x.each_mut(f),
                Expr::ColumnName(x) => x.each_mut(f),
                Expr::CompareSubquery(x) => x.each_mut(f),
                Expr::Default(x) => x.each_mut(f),
                Expr::ExistsSubquery(x) => x.each_mut(f),
                Expr::FTSQueryField(x) => x.each_mut(f),
                Expr::FuncCall(x) => x.each_mut(f),
                Expr::FuncCast(x) => x.each_mut(f),
                Expr::GetFormatSelector(x) => x.each_mut(f),
                Expr::IsNull(x) => x.each_mut(f),
                Expr::IsTruth(x) => x.each_mut(f),
                Expr::JSONSumCrc32(x) => x.each_mut(f),
                Expr::MatchAgainst(x) => x.each_mut(f),
                Expr::MaxValue(x) => x.each_mut(f),
                Expr::Parentheses(x) => x.each_mut(f),
                Expr::PatternIn(x) => x.each_mut(f),
                Expr::PatternLikeOrIlike(x) => x.each_mut(f),
                Expr::PatternRegexp(x) => x.each_mut(f),
                Expr::Position(x) => x.each_mut(f),
                Expr::Row(x) => x.each_mut(f),
                Expr::SetCollation(x) => x.each_mut(f),
                Expr::Subquery(x) => x.each_mut(f),
                Expr::TableName(x) => x.each_mut(f),
                Expr::TimeUnit(x) => x.each_mut(f),
                Expr::TrimDirection(x) => x.each_mut(f),
                Expr::UnaryOperation(x) => x.each_mut(f),
                Expr::Values(x) => x.each_mut(f),
                Expr::Variable(x) => x.each_mut(f),
                Expr::WindowFunc(x) => x.each_mut(f),
                Expr::ParamMarker(x) => x.each_mut(f),
                Expr::Value(x) => x.each_mut(f),
            },
            Self::SetOprNode(x) => match x {
                SetOprNode::Select(x) => x.each_mut(f),
                SetOprNode::SetOprSelectList(x) => x.each_mut(f),
                SetOprNode::SetOpr(x) => x.each_mut(f),
                SetOprNode::Subquery(x) => x.each_mut(f),
                SetOprNode::TableName(x) => x.each_mut(f),
            },
            Self::ResultSet(x) => match x {
                ResultSet::Join(x) => x.each_mut(f),
                ResultSet::Select(x) => x.each_mut(f),
                ResultSet::SetOpr(x) => x.each_mut(f),
                ResultSet::Subquery(x) => x.each_mut(f),
                ResultSet::TableName(x) => x.each_mut(f),
                ResultSet::TableSource(x) => x.each_mut(f),
            },
            Self::Stmt(x) => match x {
                Stmt::AddQueryWatch(x) => x.each_mut(f),
                Stmt::Admin(x) => x.each_mut(f),
                Stmt::AlterDatabase(x) => x.each_mut(f),
                Stmt::AlterInstance(x) => x.each_mut(f),
                Stmt::AlterMaterializedViewLog(x) => x.each_mut(f),
                Stmt::AlterMaterializedView(x) => x.each_mut(f),
                Stmt::AlterPlacementPolicy(x) => x.each_mut(f),
                Stmt::AlterRange(x) => x.each_mut(f),
                Stmt::AlterResourceGroup(x) => x.each_mut(f),
                Stmt::AlterSequence(x) => x.each_mut(f),
                Stmt::AlterTable(x) => x.each_mut(f),
                Stmt::AlterUser(x) => x.each_mut(f),
                Stmt::AnalyzeTable(x) => x.each_mut(f),
                Stmt::BRIE(x) => x.each_mut(f),
                Stmt::Begin(x) => x.each_mut(f),
                Stmt::Binlog(x) => x.each_mut(f),
                Stmt::CalibrateResource(x) => x.each_mut(f),
                Stmt::Call(x) => x.each_mut(f),
                Stmt::CancelDistributionJob(x) => x.each_mut(f),
                Stmt::CancelMaterializedViewJob(x) => x.each_mut(f),
                Stmt::CleanupTableLock(x) => x.each_mut(f),
                Stmt::Commit(x) => x.each_mut(f),
                Stmt::CompactTable(x) => x.each_mut(f),
                Stmt::CompareMaterializedView(x) => x.each_mut(f),
                Stmt::CreateAffinityTableGroup(x) => x.each_mut(f),
                Stmt::CreateBinding(x) => x.each_mut(f),
                Stmt::CreateDatabase(x) => x.each_mut(f),
                Stmt::CreateIndex(x) => x.each_mut(f),
                Stmt::CreateMaskingPolicy(x) => x.each_mut(f),
                Stmt::CreateMaterializedViewLog(x) => x.each_mut(f),
                Stmt::CreateMaterializedView(x) => x.each_mut(f),
                Stmt::CreatePlacementPolicy(x) => x.each_mut(f),
                Stmt::CreateResourceGroup(x) => x.each_mut(f),
                Stmt::CreateSequence(x) => x.each_mut(f),
                Stmt::CreateStatistics(x) => x.each_mut(f),
                Stmt::CreateTable(x) => x.each_mut(f),
                Stmt::CreateUser(x) => x.each_mut(f),
                Stmt::CreateView(x) => x.each_mut(f),
                Stmt::Deallocate(x) => x.each_mut(f),
                Stmt::Delete(x) => x.each_mut(f),
                Stmt::DistributeTable(x) => x.each_mut(f),
                Stmt::Do(x) => x.each_mut(f),
                Stmt::DropAffinityTableGroup(x) => x.each_mut(f),
                Stmt::DropBinding(x) => x.each_mut(f),
                Stmt::DropDatabase(x) => x.each_mut(f),
                Stmt::DropIndex(x) => x.each_mut(f),
                Stmt::DropMaterializedViewLog(x) => x.each_mut(f),
                Stmt::DropMaterializedView(x) => x.each_mut(f),
                Stmt::DropPlacementPolicy(x) => x.each_mut(f),
                Stmt::DropProcedure(x) => x.each_mut(f),
                Stmt::DropQueryWatch(x) => x.each_mut(f),
                Stmt::DropResourceGroup(x) => x.each_mut(f),
                Stmt::DropSequence(x) => x.each_mut(f),
                Stmt::DropStatistics(x) => x.each_mut(f),
                Stmt::DropStats(x) => x.each_mut(f),
                Stmt::DropTable(x) => x.each_mut(f),
                Stmt::DropUser(x) => x.each_mut(f),
                Stmt::Execute(x) => x.each_mut(f),
                Stmt::ExplainFor(x) => x.each_mut(f),
                Stmt::Explain(x) => x.each_mut(f),
                Stmt::FlashBackDatabase(x) => x.each_mut(f),
                Stmt::FlashBackTable(x) => x.each_mut(f),
                Stmt::FlashBackToTimestamp(x) => x.each_mut(f),
                Stmt::Flush(x) => x.each_mut(f),
                Stmt::GrantProxy(x) => x.each_mut(f),
                Stmt::GrantRole(x) => x.each_mut(f),
                Stmt::Grant(x) => x.each_mut(f),
                Stmt::Help(x) => x.each_mut(f),
                Stmt::ImportIntoAction(x) => x.each_mut(f),
                Stmt::ImportInto(x) => x.each_mut(f),
                Stmt::Insert(x) => x.each_mut(f),
                Stmt::Kill(x) => x.each_mut(f),
                Stmt::LoadData(x) => x.each_mut(f),
                Stmt::LoadStats(x) => x.each_mut(f),
                Stmt::LockStats(x) => x.each_mut(f),
                Stmt::LockTables(x) => x.each_mut(f),
                Stmt::NonTransactionalDML(x) => x.each_mut(f),
                Stmt::OptimizeTable(x) => x.each_mut(f),
                Stmt::PlanReplayer(x) => x.each_mut(f),
                Stmt::Prepare(x) => x.each_mut(f),
                Stmt::ProcedureBlock(x) => x.each_mut(f),
                Stmt::ProcedureCloseCur(x) => x.each_mut(f),
                Stmt::ProcedureElseBlock(x) => x.each_mut(f),
                Stmt::ProcedureElseIfBlock(x) => x.each_mut(f),
                Stmt::ProcedureErrorCon(x) => x.each_mut(f),
                Stmt::ProcedureErrorState(x) => x.each_mut(f),
                Stmt::ProcedureErrorVal(x) => x.each_mut(f),
                Stmt::ProcedureFetchInto(x) => x.each_mut(f),
                Stmt::ProcedureIfBlock(x) => x.each_mut(f),
                Stmt::ProcedureIfInfo(x) => x.each_mut(f),
                Stmt::ProcedureInfo(x) => x.each_mut(f),
                Stmt::ProcedureJump(x) => x.each_mut(f),
                Stmt::ProcedureLabelBlock(x) => x.each_mut(f),
                Stmt::ProcedureLabelLoop(x) => x.each_mut(f),
                Stmt::ProcedureOpenCur(x) => x.each_mut(f),
                Stmt::ProcedureRepeat(x) => x.each_mut(f),
                Stmt::ProcedureWhile(x) => x.each_mut(f),
                Stmt::PurgeMaterializedViewLog(x) => x.each_mut(f),
                Stmt::RecommendIndex(x) => x.each_mut(f),
                Stmt::RecoverTable(x) => x.each_mut(f),
                Stmt::RefreshMaterializedView(x) => x.each_mut(f),
                Stmt::RefreshStats(x) => x.each_mut(f),
                Stmt::ReleaseSavepoint(x) => x.each_mut(f),
                Stmt::RenameTable(x) => x.each_mut(f),
                Stmt::RenameUser(x) => x.each_mut(f),
                Stmt::RepairAffinityTableGroup(x) => x.each_mut(f),
                Stmt::RepairTable(x) => x.each_mut(f),
                Stmt::Restart(x) => x.each_mut(f),
                Stmt::RevokeRole(x) => x.each_mut(f),
                Stmt::Revoke(x) => x.each_mut(f),
                Stmt::Rollback(x) => x.each_mut(f),
                Stmt::Savepoint(x) => x.each_mut(f),
                Stmt::SearchCase(x) => x.each_mut(f),
                Stmt::SearchWhenThen(x) => x.each_mut(f),
                Stmt::Select(x) => x.each_mut(f),
                Stmt::SetBinding(x) => x.each_mut(f),
                Stmt::SetConfig(x) => x.each_mut(f),
                Stmt::SetDefaultRole(x) => x.each_mut(f),
                Stmt::SetOpr(x) => x.each_mut(f),
                Stmt::SetPwd(x) => x.each_mut(f),
                Stmt::SetResourceGroup(x) => x.each_mut(f),
                Stmt::SetRole(x) => x.each_mut(f),
                Stmt::SetSessionStates(x) => x.each_mut(f),
                Stmt::Set(x) => x.each_mut(f),
                Stmt::Show(x) => x.each_mut(f),
                Stmt::Shutdown(x) => x.each_mut(f),
                Stmt::SimpleCase(x) => x.each_mut(f),
                Stmt::SimpleWhenThen(x) => x.each_mut(f),
                Stmt::SplitRegion(x) => x.each_mut(f),
                Stmt::Trace(x) => x.each_mut(f),
                Stmt::Traffic(x) => x.each_mut(f),
                Stmt::TruncateTable(x) => x.each_mut(f),
                Stmt::UnlockStats(x) => x.each_mut(f),
                Stmt::UnlockTables(x) => x.each_mut(f),
                Stmt::Update(x) => x.each_mut(f),
                Stmt::Use(x) => x.each_mut(f),
            },
            _ => {}
        }
    }
}

/// Tells whether a tree has more than most nodes inside each other.
pub(crate) fn deeper_than(n: NodeRef<'_>, most: usize) -> bool {
    if most == 0 {
        return true;
    }
    let mut deeper = false;
    n.children(&mut |x| deeper = deeper || deep(|| deeper_than(x, most - 1)));
    deeper
}
