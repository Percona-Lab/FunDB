// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

use crate::base::*;
use crate::parse::FromVal;
use crate::*;

/// A semantic value of the parser.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub enum Val<'a> {
    #[default]
    None,
    /// A part of the statement.
    Ident(&'a [u8]),
    Str(Str),
    /// A literal.
    Lit(Value),
    Any(Vec<Val<'a>>),
    Expr(Expr),
    Stmt(Stmt),
    /// A complete statement, for the list of results.
    Done(Stmt),
    AlgorithmType(AlgorithmType),
    AlterInstanceStmt(P<AlterInstanceStmt>),
    AlterJobOption(P<AlterJobOption>),
    AlterJobOptionList(Vec<AlterJobOption>),
    AlterMaterializedViewAction(P<AlterMaterializedViewAction>),
    AlterMaterializedViewActionList(Vec<AlterMaterializedViewAction>),
    AlterMaterializedViewLogAction(P<AlterMaterializedViewLogAction>),
    AlterMaterializedViewLogActionList(Vec<AlterMaterializedViewLogAction>),
    AlterOrderItem(P<AlterOrderItem>),
    AlterOrderItemList(Vec<AlterOrderItem>),
    AlterTableSpec(P<AlterTableSpec>),
    AlterTableSpecList(Vec<AlterTableSpec>),
    AnalyzeOpt(P<AnalyzeOpt>),
    AnalyzeOptList(Vec<AnalyzeOpt>),
    AsOfClause(P<AsOfClause>),
    Assignment(P<Assignment>),
    AssignmentList(Vec<Assignment>),
    AttributesSpec(P<AttributesSpec>),
    AuthOption(P<AuthOption>),
    AuthTokenOrTLSOption(P<AuthTokenOrTLSOption>),
    AuthTokenOrTLSOptionList(Vec<AuthTokenOrTLSOption>),
    AutoRandomOption(P<AutoRandomOption>),
    BDRRole(BDRRole),
    BRIEOption(P<BRIEOption>),
    BRIEOptionLevel(BRIEOptionLevel),
    BRIEOptionList(Vec<BRIEOption>),
    BRIEOptionType(BRIEOptionType),
    BRIEStmt(P<BRIEStmt>),
    BindingStatusType(BindingStatusType),
    Bool(bool),
    ByItem(P<ByItem>),
    ByItemList(Vec<ByItem>),
    Byte(u8),
    CalibrateResourceStmt(P<CalibrateResourceStmt>),
    CalibrateResourceType(CalibrateResourceType),
    CiStr(CiStr),
    CiStrList(Vec<CiStr>),
    ColumnChoice(ColumnChoice),
    ColumnDef(P<ColumnDef>),
    ColumnName(P<ColumnName>),
    ColumnNameExpr(P<ColumnNameExpr>),
    ColumnNameList(Vec<ColumnName>),
    ColumnNameOrUserVar(P<ColumnNameOrUserVar>),
    ColumnNameOrUserVarList(Vec<ColumnNameOrUserVar>),
    ColumnOption(P<ColumnOption>),
    ColumnOptionList(P<ColumnOptionList>),
    ColumnPosition(P<ColumnPosition>),
    CommentOrAttributeOption(P<CommentOrAttributeOption>),
    CommonTableExpression(P<CommonTableExpression>),
    CompletionType(CompletionType),
    Constraint(P<Constraint>),
    ConstraintList(Vec<Constraint>),
    CreateTableStmt(P<CreateTableStmt>),
    DatabaseOption(P<DatabaseOption>),
    DatabaseOptionList(Vec<DatabaseOption>),
    DeclNode(DeclNode),
    DeclNodeList(Vec<DeclNode>),
    DeleteStmt(P<DeleteStmt>),
    DynamicCalibrateResourceOption(P<DynamicCalibrateResourceOption>),
    DynamicCalibrateResourceOptionList(Vec<DynamicCalibrateResourceOption>),
    ErrNode(ErrNode),
    ErrNodeList(Vec<ErrNode>),
    ExistsSubqueryExpr(P<ExistsSubqueryExpr>),
    ExplainStmt(P<ExplainStmt>),
    ExprList(Vec<Expr>),
    ExprListList(Vec<Vec<Expr>>),
    FieldItem(P<FieldItem>),
    FieldItemList(Vec<FieldItem>),
    FieldList(P<FieldList>),
    FieldType(P<FieldType>),
    FieldsClause(P<FieldsClause>),
    FloatOpt(P<FloatOpt>),
    FlushStmt(P<FlushStmt>),
    FrameBound(P<FrameBound>),
    FrameClause(P<FrameClause>),
    FrameExtent(P<FrameExtent>),
    FrameType(FrameType),
    FullTextIndexPartSpecification(P<FullTextIndexPartSpecification>),
    FullTextIndexPartSpecificationList(Vec<FullTextIndexPartSpecification>),
    FullTextParserSpec(P<FullTextParserSpec>),
    FullTextParserSpecList(Vec<FullTextParserSpec>),
    FuncCallExpr(P<FuncCallExpr>),
    GeometryType(GeometryType),
    GetFormatSelectorType(GetFormatSelectorType),
    GrantLevel(P<GrantLevel>),
    GroupByClause(P<GroupByClause>),
    HandleRange(P<HandleRange>),
    HandleRangeList(Vec<HandleRange>),
    HavingClause(P<HavingClause>),
    IndexHint(P<IndexHint>),
    IndexHintList(Vec<IndexHint>),
    IndexHintScope(IndexHintScope),
    IndexHintType(IndexHintType),
    IndexKeyType(IndexKeyType),
    IndexLockAndAlgorithm(P<IndexLockAndAlgorithm>),
    IndexOption(P<IndexOption>),
    IndexPartSpecification(P<IndexPartSpecification>),
    IndexPartSpecificationList(Vec<IndexPartSpecification>),
    IndexType(IndexType),
    IndexVisibility(IndexVisibility),
    InsertRowAlias(P<InsertRowAlias>),
    InsertStmt(P<InsertStmt>),
    Int(i64),
    Int64(i64),
    Int64List(Vec<i64>),
    IntList(Vec<i64>),
    Join(P<Join>),
    JoinType(JoinType),
    LikeEscapeSpec(P<LikeEscapeSpec>),
    Limit(P<Limit>),
    LimitSimple(P<LimitSimple>),
    LinesClause(P<LinesClause>),
    LoadDataOpt(P<LoadDataOpt>),
    LoadDataOptList(Vec<LoadDataOpt>),
    LockType(LockType),
    LogType(LogType),
    MLogAccumulationAlertClause(P<MLogAccumulationAlertClause>),
    MLogPurgeClause(P<MLogPurgeClause>),
    MViewRefreshClause(P<MViewRefreshClause>),
    MaskingPolicyRestrictOps(MaskingPolicyRestrictOps),
    MaskingPolicyState(P<MaskingPolicyState>),
    MatchType(MatchType),
    MlogCreateOptions(P<MlogCreateOptions>),
    MviewCreateOptions(P<MviewCreateOptions>),
    NullString(P<NullString>),
    ObjectTypeType(ObjectTypeType),
    OnDeleteOpt(P<OnDeleteOpt>),
    OnDuplicateKeyHandlingType(OnDuplicateKeyHandlingType),
    OnUpdateOpt(P<OnUpdateOpt>),
    Op(Op),
    OptBinary(P<OptBinary>),
    OptInt64(Option<i64>),
    OptRefreshStatsMode(Option<RefreshStatsMode>),
    OptSetOprType(Option<SetOprType>),
    OptStr(Option<Str>),
    OptUint64(Option<u64>),
    OrderByClause(P<OrderByClause>),
    ParamMarkerExpr(ParamMarkerExpr),
    PartitionByClause(P<PartitionByClause>),
    PartitionDefinition(P<PartitionDefinition>),
    PartitionDefinitionClause(PartitionDefinitionClause),
    PartitionDefinitionClauseHistory(P<PartitionDefinitionClauseHistory>),
    PartitionDefinitionClauseIn(P<PartitionDefinitionClauseIn>),
    PartitionDefinitionClauseLessThan(P<PartitionDefinitionClauseLessThan>),
    PartitionDefinitionClauseNone(P<PartitionDefinitionClauseNone>),
    PartitionDefinitionList(Vec<PartitionDefinition>),
    PartitionInterval(P<PartitionInterval>),
    PartitionIntervalExpr(P<PartitionIntervalExpr>),
    PartitionIntervalPtr(P<PartitionInterval>),
    PartitionKeyAlgorithm(P<PartitionKeyAlgorithm>),
    PartitionMethod(P<PartitionMethod>),
    PartitionOptions(P<PartitionOptions>),
    PasswordOrLockOption(P<PasswordOrLockOption>),
    PasswordOrLockOptionList(Vec<PasswordOrLockOption>),
    PatternLikeOrIlikeExpr(P<PatternLikeOrIlikeExpr>),
    PlacementOption(P<PlacementOption>),
    PlacementOptionList(Vec<PlacementOption>),
    PrimaryKeyType(PrimaryKeyType),
    PriorityEnum(PriorityEnum),
    PrivElem(P<PrivElem>),
    PrivilegeType(PrivilegeType),
    ProcedureBlock(P<ProcedureBlock>),
    ProcedureCursor(P<ProcedureCursor>),
    ProcedureDecl(P<ProcedureDecl>),
    ProcedureErrorControl(P<ProcedureErrorControl>),
    ProcedureIfBlock(P<ProcedureIfBlock>),
    QueryWatchOption(P<QueryWatchOption>),
    QueryWatchOptionList(Vec<QueryWatchOption>),
    QueryWatchTextOption(P<QueryWatchTextOption>),
    RecommendIndexOption(P<RecommendIndexOption>),
    RecommendIndexOptionList(Vec<RecommendIndexOption>),
    ReferOptionType(ReferOptionType),
    ReferenceDef(P<ReferenceDef>),
    RefreshMaterializedViewCompleteType(RefreshMaterializedViewCompleteType),
    RefreshMaterializedViewObserveType(RefreshMaterializedViewObserveType),
    RefreshStatsMode(RefreshStatsMode),
    ResourceGroupBackgroundOption(P<ResourceGroupBackgroundOption>),
    ResourceGroupBackgroundOptionList(Vec<ResourceGroupBackgroundOption>),
    ResourceGroupNameOption(P<ResourceGroupNameOption>),
    ResourceGroupOption(P<ResourceGroupOption>),
    ResourceGroupOptionList(Vec<ResourceGroupOption>),
    ResourceGroupRunawayActionOption(P<ResourceGroupRunawayActionOption>),
    ResourceGroupRunawayOption(P<ResourceGroupRunawayOption>),
    ResourceGroupRunawayOptionList(Vec<ResourceGroupRunawayOption>),
    ResourceOption(P<ResourceOption>),
    ResourceOptionList(Vec<ResourceOption>),
    ResultSet(ResultSet),
    RoleIdentity(P<RoleIdentity>),
    RoleIdentityList(Vec<RoleIdentity>),
    RoleOrPriv(P<RoleOrPriv>),
    RoleOrPrivList(Vec<RoleOrPriv>),
    RowExpr(P<RowExpr>),
    RowExprList(Vec<RowExpr>),
    RunawayWatchType(RunawayWatchType),
    SampleClauseUnitType(SampleClauseUnitType),
    SampleMethodType(SampleMethodType),
    SearchWhenThenStmt(P<SearchWhenThenStmt>),
    SearchWhenThenStmtList(Vec<SearchWhenThenStmt>),
    SelectField(P<SelectField>),
    SelectFieldList(Vec<SelectField>),
    SelectIntoOption(P<SelectIntoOption>),
    SelectLockInfo(P<SelectLockInfo>),
    SelectStmt(P<SelectStmt>),
    SelectStmtOpts(P<SelectStmtOpts>),
    SequenceOption(P<SequenceOption>),
    SequenceOptionList(Vec<SequenceOption>),
    SetOprNodeList(Vec<SetOprNode>),
    SetOprStmt(P<SetOprStmt>),
    SetRoleStmt(P<SetRoleStmt>),
    ShowSlow(P<ShowSlow>),
    ShowStmt(P<ShowStmt>),
    SimpleWhenThenStmt(P<SimpleWhenThenStmt>),
    SimpleWhenThenStmtList(Vec<SimpleWhenThenStmt>),
    SplitIndexOption(P<SplitIndexOption>),
    SplitIndexOptionList(Vec<SplitIndexOption>),
    SplitOption(P<SplitOption>),
    SplitSyntaxOption(P<SplitSyntaxOption>),
    StatementScope(StatementScope),
    StatsObject(P<StatsObject>),
    StatsObjectList(Vec<StatsObject>),
    StatsOptionsSpec(P<StatsOptionsSpec>),
    StmtList(Vec<Stmt>),
    StmtTexter(StmtTexter),
    StoreParameter(P<StoreParameter>),
    StoreParameterList(Vec<StoreParameter>),
    StrList(Vec<Str>),
    StringOrUserVar(P<StringOrUserVar>),
    StringOrUserVarList(Vec<StringOrUserVar>),
    SubPartitionDefinition(P<SubPartitionDefinition>),
    SubPartitionDefinitionList(Vec<SubPartitionDefinition>),
    SubqueryExpr(P<SubqueryExpr>),
    TableLock(P<TableLock>),
    TableLockList(Vec<TableLock>),
    TableLockType(TableLockType),
    TableName(P<TableName>),
    TableNameList(Vec<TableName>),
    TableOptimizerHintList(Vec<TableOptimizerHint>),
    TableOption(P<TableOption>),
    TableOptionList(Vec<TableOption>),
    TableRefsClause(P<TableRefsClause>),
    TableSample(P<TableSample>),
    TableSource(P<TableSource>),
    TableToTable(P<TableToTable>),
    TableToTableList(Vec<TableToTable>),
    TemporaryKeyword(TemporaryKeyword),
    TextString(P<TextString>),
    TextStringList(Vec<TextString>),
    TimeUnitType(TimeUnitType),
    TrafficOption(P<TrafficOption>),
    TrafficOptionList(Vec<TrafficOption>),
    TrimDirectionType(TrimDirectionType),
    TypeOpt(P<TypeOpt>),
    TypeOptList(Vec<TypeOpt>),
    Uint64(u64),
    UpdateStmt(P<UpdateStmt>),
    UserIdentity(P<UserIdentity>),
    UserIdentityList(Vec<UserIdentity>),
    UserSpec(P<UserSpec>),
    UserSpecList(Vec<UserSpec>),
    UserToUser(P<UserToUser>),
    UserToUserList(Vec<UserToUser>),
    ValueExpr(ValueExpr),
    VariableAssignment(P<VariableAssignment>),
    VariableAssignmentList(Vec<VariableAssignment>),
    VariableExpr(P<VariableExpr>),
    VectorElementType(P<VectorElementType>),
    ViewAlgorithm(ViewAlgorithm),
    ViewCheckOption(ViewCheckOption),
    ViewSecurity(ViewSecurity),
    WhenClause(P<WhenClause>),
    WhenClauseList(Vec<WhenClause>),
    WindowSpec(P<WindowSpec>),
    WindowSpecList(Vec<WindowSpec>),
    WindowSpecPtr(P<WindowSpec>),
    WithClause(P<WithClause>),
}

impl<'a> FromVal<'a> for AlgorithmType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlgorithmType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlgorithmType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlgorithmType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterInstanceStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterInstanceStmt(x) => Some(x),
            Val::Stmt(Stmt::AlterInstance(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterInstanceStmt(x) => Some(x),
            Val::Stmt(Stmt::AlterInstance(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterInstanceStmt(x) => Some(x),
            Val::Stmt(Stmt::AlterInstance(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterJobOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterJobOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterJobOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterJobOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AlterJobOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterJobOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterJobOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterJobOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterMaterializedViewAction> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterMaterializedViewAction(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterMaterializedViewAction(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterMaterializedViewAction(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AlterMaterializedViewAction> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterMaterializedViewActionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterMaterializedViewActionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterMaterializedViewActionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterMaterializedViewLogAction> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterMaterializedViewLogAction(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterMaterializedViewLogAction(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterMaterializedViewLogAction(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AlterMaterializedViewLogAction> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterMaterializedViewLogActionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterMaterializedViewLogActionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterMaterializedViewLogActionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterOrderItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterOrderItem(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterOrderItem(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterOrderItem(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AlterOrderItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterOrderItemList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterOrderItemList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterOrderItemList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AlterTableSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterTableSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterTableSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterTableSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AlterTableSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AlterTableSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AlterTableSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AlterTableSpecList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for AnalyzeOpt {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AnalyzeOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AnalyzeOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AnalyzeOpt(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AnalyzeOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AnalyzeOptList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AnalyzeOptList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AnalyzeOptList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AsOfClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AsOfClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AsOfClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AsOfClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<Assignment> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Assignment(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Assignment(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Assignment(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Assignment> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AssignmentList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AssignmentList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AssignmentList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AttributesSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AttributesSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AttributesSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AttributesSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AuthOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AuthOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AuthOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AuthOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<AuthTokenOrTLSOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AuthTokenOrTLSOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AuthTokenOrTLSOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AuthTokenOrTLSOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<AuthTokenOrTLSOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AuthTokenOrTLSOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AuthTokenOrTLSOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AuthTokenOrTLSOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for AutoRandomOption {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::AutoRandomOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::AutoRandomOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::AutoRandomOption(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for BDRRole {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BDRRole(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BDRRole(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BDRRole(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<BRIEOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BRIEOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BRIEOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BRIEOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for BRIEOptionLevel {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BRIEOptionLevel(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BRIEOptionLevel(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BRIEOptionLevel(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<BRIEOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BRIEOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BRIEOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BRIEOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for BRIEOptionType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BRIEOptionType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BRIEOptionType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BRIEOptionType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<BRIEStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BRIEStmt(x) => Some(x),
            Val::Stmt(Stmt::BRIE(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BRIEStmt(x) => Some(x),
            Val::Stmt(Stmt::BRIE(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BRIEStmt(x) => Some(x),
            Val::Stmt(Stmt::BRIE(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for BindingStatusType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::BindingStatusType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::BindingStatusType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::BindingStatusType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for bool {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Bool(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Bool(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Bool(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ByItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ByItem(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ByItem(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ByItem(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ByItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ByItemList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ByItemList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ByItemList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for u8 {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Byte(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Byte(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Byte(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<CalibrateResourceStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CalibrateResourceStmt(x) => Some(x),
            Val::Stmt(Stmt::CalibrateResource(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CalibrateResourceStmt(x) => Some(x),
            Val::Stmt(Stmt::CalibrateResource(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CalibrateResourceStmt(x) => Some(x),
            Val::Stmt(Stmt::CalibrateResource(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for CalibrateResourceType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CalibrateResourceType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CalibrateResourceType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CalibrateResourceType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for CiStr {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CiStr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CiStr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CiStr(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<CiStr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CiStrList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CiStrList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CiStrList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ColumnChoice {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnChoice(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnChoice(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnChoice(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnDef> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnDef(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnDef(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnDef(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnName> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnName(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnName(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnName(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnNameExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnNameExpr(x) => Some(x),
            Val::Expr(Expr::ColumnName(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnNameExpr(x) => Some(x),
            Val::Expr(Expr::ColumnName(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnNameExpr(x) => Some(x),
            Val::Expr(Expr::ColumnName(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ColumnName> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnNameList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnNameList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnNameList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnNameOrUserVar> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnNameOrUserVar(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnNameOrUserVar(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnNameOrUserVar(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ColumnNameOrUserVar> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnNameOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnNameOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnNameOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ColumnOptionList {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnOptionList(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ColumnPosition> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ColumnPosition(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ColumnPosition(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ColumnPosition(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<CommentOrAttributeOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CommentOrAttributeOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CommentOrAttributeOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CommentOrAttributeOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<CommonTableExpression> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CommonTableExpression(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CommonTableExpression(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CommonTableExpression(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for CompletionType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CompletionType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CompletionType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CompletionType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<Constraint> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Constraint(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Constraint(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Constraint(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Constraint> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ConstraintList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ConstraintList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ConstraintList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<CreateTableStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::CreateTableStmt(x) => Some(x),
            Val::Stmt(Stmt::CreateTable(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::CreateTableStmt(x) => Some(x),
            Val::Stmt(Stmt::CreateTable(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::CreateTableStmt(x) => Some(x),
            Val::Stmt(Stmt::CreateTable(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<DatabaseOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DatabaseOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DatabaseOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DatabaseOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<DatabaseOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DatabaseOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DatabaseOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DatabaseOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for DeclNode {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DeclNode(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DeclNode(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DeclNode(x) => Some(x),
            Val::ProcedureCursor(x) => Some(x.into()),
            Val::ProcedureDecl(x) => Some(x.into()),
            Val::ProcedureErrorControl(x) => Some(x.into()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<DeclNode> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DeclNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DeclNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DeclNodeList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<DeleteStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DeleteStmt(x) => Some(x),
            Val::Stmt(Stmt::Delete(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DeleteStmt(x) => Some(x),
            Val::Stmt(Stmt::Delete(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DeleteStmt(x) => Some(x),
            Val::Stmt(Stmt::Delete(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<DynamicCalibrateResourceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DynamicCalibrateResourceOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DynamicCalibrateResourceOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DynamicCalibrateResourceOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<DynamicCalibrateResourceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::DynamicCalibrateResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::DynamicCalibrateResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::DynamicCalibrateResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ErrNode {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ErrNode(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ErrNode(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ErrNode(x) => Some(x),
            Val::Stmt(x) => x.try_into().ok(),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ErrNode> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ErrNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ErrNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ErrNodeList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ExistsSubqueryExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ExistsSubqueryExpr(x) => Some(x),
            Val::Expr(Expr::ExistsSubquery(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ExistsSubqueryExpr(x) => Some(x),
            Val::Expr(Expr::ExistsSubquery(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ExistsSubqueryExpr(x) => Some(x),
            Val::Expr(Expr::ExistsSubquery(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ExplainStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ExplainStmt(x) => Some(x),
            Val::Stmt(Stmt::Explain(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ExplainStmt(x) => Some(x),
            Val::Stmt(Stmt::Explain(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ExplainStmt(x) => Some(x),
            Val::Stmt(Stmt::Explain(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Expr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ExprList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ExprList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ExprList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Vec<Expr>> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ExprListList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ExprListList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ExprListList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FieldItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FieldItem(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FieldItem(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FieldItem(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<FieldItem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FieldItemList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FieldItemList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FieldItemList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FieldList> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FieldList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FieldList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FieldList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FieldType> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FieldType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FieldType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FieldType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FieldsClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FieldsClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FieldsClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FieldsClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FloatOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FloatOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FloatOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FloatOpt(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FlushStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FlushStmt(x) => Some(x),
            Val::Stmt(Stmt::Flush(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FlushStmt(x) => Some(x),
            Val::Stmt(Stmt::Flush(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FlushStmt(x) => Some(x),
            Val::Stmt(Stmt::Flush(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for FrameBound {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FrameBound(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FrameBound(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FrameBound(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FrameClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FrameClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FrameClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FrameClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for FrameExtent {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FrameExtent(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FrameExtent(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FrameExtent(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for FrameType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FrameType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FrameType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FrameType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FullTextIndexPartSpecification> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FullTextIndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FullTextIndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FullTextIndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<FullTextIndexPartSpecification> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FullTextIndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FullTextIndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FullTextIndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FullTextParserSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FullTextParserSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FullTextParserSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FullTextParserSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<FullTextParserSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FullTextParserSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FullTextParserSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FullTextParserSpecList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<FuncCallExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::FuncCallExpr(x) => Some(x),
            Val::Expr(Expr::FuncCall(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::FuncCallExpr(x) => Some(x),
            Val::Expr(Expr::FuncCall(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::FuncCallExpr(x) => Some(x),
            Val::Expr(Expr::FuncCall(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for GeometryType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::GeometryType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::GeometryType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::GeometryType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for GetFormatSelectorType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::GetFormatSelectorType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::GetFormatSelectorType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::GetFormatSelectorType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<GrantLevel> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::GrantLevel(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::GrantLevel(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::GrantLevel(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<GroupByClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::GroupByClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::GroupByClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::GroupByClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for HandleRange {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::HandleRange(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::HandleRange(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::HandleRange(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<HandleRange> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::HandleRangeList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::HandleRangeList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::HandleRangeList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<HavingClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::HavingClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::HavingClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::HavingClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<IndexHint> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexHint(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexHint(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexHint(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<IndexHint> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexHintList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexHintList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexHintList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for IndexHintScope {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexHintScope(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexHintScope(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexHintScope(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for IndexHintType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexHintType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexHintType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexHintType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for IndexKeyType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexKeyType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexKeyType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexKeyType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<IndexLockAndAlgorithm> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexLockAndAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexLockAndAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexLockAndAlgorithm(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<IndexOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<IndexPartSpecification> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexPartSpecification(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<IndexPartSpecification> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexPartSpecificationList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for IndexType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for IndexVisibility {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::IndexVisibility(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::IndexVisibility(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::IndexVisibility(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<InsertRowAlias> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::InsertRowAlias(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::InsertRowAlias(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::InsertRowAlias(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<InsertStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::InsertStmt(x) => Some(x),
            Val::Stmt(Stmt::Insert(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::InsertStmt(x) => Some(x),
            Val::Stmt(Stmt::Insert(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::InsertStmt(x) => Some(x),
            Val::Stmt(Stmt::Insert(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for i64 {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Int(x) => Some(x),
            Val::Int64(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Int(x) => Some(x),
            Val::Int64(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Int(x) => Some(x),
            Val::Int64(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<i64> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Int64List(x) => Some(x),
            Val::IntList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Int64List(x) => Some(x),
            Val::IntList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Int64List(x) => Some(x),
            Val::IntList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<Join> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Join(x) => Some(x),
            Val::ResultSet(ResultSet::Join(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Join(x) => Some(x),
            Val::ResultSet(ResultSet::Join(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Join(x) => Some(x),
            Val::ResultSet(ResultSet::Join(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for JoinType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::JoinType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::JoinType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::JoinType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<LikeEscapeSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LikeEscapeSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LikeEscapeSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LikeEscapeSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<Limit> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Limit(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Limit(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Limit(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<LimitSimple> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LimitSimple(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LimitSimple(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LimitSimple(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<LinesClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LinesClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LinesClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LinesClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<LoadDataOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LoadDataOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LoadDataOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LoadDataOpt(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<LoadDataOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LoadDataOptList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LoadDataOptList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LoadDataOptList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for LockType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LockType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LockType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LockType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for LogType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::LogType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::LogType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::LogType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MLogAccumulationAlertClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MLogAccumulationAlertClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MLogAccumulationAlertClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MLogAccumulationAlertClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MLogPurgeClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MLogPurgeClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MLogPurgeClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MLogPurgeClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MViewRefreshClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MViewRefreshClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MViewRefreshClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MViewRefreshClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for MaskingPolicyRestrictOps {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MaskingPolicyRestrictOps(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MaskingPolicyRestrictOps(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MaskingPolicyRestrictOps(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MaskingPolicyState> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MaskingPolicyState(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MaskingPolicyState(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MaskingPolicyState(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for MatchType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MatchType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MatchType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MatchType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MlogCreateOptions> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MlogCreateOptions(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MlogCreateOptions(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MlogCreateOptions(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<MviewCreateOptions> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::MviewCreateOptions(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::MviewCreateOptions(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::MviewCreateOptions(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<NullString> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::NullString(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::NullString(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::NullString(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ObjectTypeType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ObjectTypeType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ObjectTypeType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ObjectTypeType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<OnDeleteOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OnDeleteOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OnDeleteOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OnDeleteOpt(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for OnDuplicateKeyHandlingType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OnDuplicateKeyHandlingType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OnDuplicateKeyHandlingType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OnDuplicateKeyHandlingType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<OnUpdateOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OnUpdateOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OnUpdateOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OnUpdateOpt(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Op {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Op(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Op(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Op(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<OptBinary> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptBinary(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptBinary(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptBinary(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Option<i64> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptInt64(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptInt64(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptInt64(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Option<RefreshStatsMode> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptRefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptRefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptRefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Option<SetOprType> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptSetOprType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptSetOprType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptSetOprType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Option<Str> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptStr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptStr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptStr(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Option<u64> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OptUint64(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OptUint64(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OptUint64(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<OrderByClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::OrderByClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::OrderByClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::OrderByClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ParamMarkerExpr {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ParamMarkerExpr(x) => Some(x),
            Val::Expr(Expr::ParamMarker(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ParamMarkerExpr(x) => Some(x),
            Val::Expr(Expr::ParamMarker(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ParamMarkerExpr(x) => Some(x),
            Val::Expr(Expr::ParamMarker(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionByClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionByClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionByClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionByClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionDefinition> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PartitionDefinitionClause {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionClause(x) => Some(x),
            Val::PartitionDefinitionClauseHistory(x) => Some(x.into()),
            Val::PartitionDefinitionClauseIn(x) => Some(x.into()),
            Val::PartitionDefinitionClauseLessThan(x) => Some(x.into()),
            Val::PartitionDefinitionClauseNone(x) => Some(x.into()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionDefinitionClauseHistory> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionClauseHistory(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionClauseHistory(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionClauseHistory(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionDefinitionClauseIn> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionClauseIn(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionClauseIn(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionClauseIn(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionDefinitionClauseLessThan> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionClauseLessThan(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionClauseLessThan(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionClauseLessThan(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionDefinitionClauseNone> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionClauseNone(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionClauseNone(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionClauseNone(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<PartitionDefinition> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PartitionInterval {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionInterval(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionInterval(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionInterval(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PartitionIntervalExpr {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionIntervalExpr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionIntervalExpr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionIntervalExpr(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionInterval> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionIntervalPtr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionIntervalPtr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionIntervalPtr(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionKeyAlgorithm> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionKeyAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionKeyAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionKeyAlgorithm(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionMethod> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionMethod(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionMethod(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionMethod(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PartitionOptions> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PartitionOptions(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PartitionOptions(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PartitionOptions(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PasswordOrLockOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PasswordOrLockOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PasswordOrLockOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PasswordOrLockOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<PasswordOrLockOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PasswordOrLockOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PasswordOrLockOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PasswordOrLockOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PatternLikeOrIlikeExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PatternLikeOrIlikeExpr(x) => Some(x),
            Val::Expr(Expr::PatternLikeOrIlike(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PatternLikeOrIlikeExpr(x) => Some(x),
            Val::Expr(Expr::PatternLikeOrIlike(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PatternLikeOrIlikeExpr(x) => Some(x),
            Val::Expr(Expr::PatternLikeOrIlike(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PlacementOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PlacementOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PlacementOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PlacementOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<PlacementOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PlacementOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PlacementOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PlacementOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PrimaryKeyType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PrimaryKeyType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PrimaryKeyType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PrimaryKeyType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PriorityEnum {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PriorityEnum(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PriorityEnum(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PriorityEnum(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<PrivElem> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PrivElem(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PrivElem(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PrivElem(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for PrivilegeType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::PrivilegeType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::PrivilegeType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::PrivilegeType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ProcedureBlock> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ProcedureBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureBlock(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ProcedureBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureBlock(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ProcedureBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureBlock(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ProcedureCursor> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ProcedureCursor(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ProcedureCursor(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ProcedureCursor(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ProcedureDecl> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ProcedureDecl(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ProcedureDecl(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ProcedureDecl(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ProcedureErrorControl> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ProcedureErrorControl(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ProcedureErrorControl(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ProcedureErrorControl(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ProcedureIfBlock> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ProcedureIfBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureIfBlock(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ProcedureIfBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureIfBlock(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ProcedureIfBlock(x) => Some(x),
            Val::Stmt(Stmt::ProcedureIfBlock(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<QueryWatchOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::QueryWatchOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::QueryWatchOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::QueryWatchOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<QueryWatchOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::QueryWatchOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::QueryWatchOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::QueryWatchOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<QueryWatchTextOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::QueryWatchTextOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::QueryWatchTextOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::QueryWatchTextOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for RecommendIndexOption {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RecommendIndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RecommendIndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RecommendIndexOption(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<RecommendIndexOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RecommendIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RecommendIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RecommendIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ReferOptionType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ReferOptionType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ReferOptionType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ReferOptionType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ReferenceDef> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ReferenceDef(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ReferenceDef(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ReferenceDef(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for RefreshMaterializedViewCompleteType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RefreshMaterializedViewCompleteType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RefreshMaterializedViewCompleteType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RefreshMaterializedViewCompleteType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for RefreshMaterializedViewObserveType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RefreshMaterializedViewObserveType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RefreshMaterializedViewObserveType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RefreshMaterializedViewObserveType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for RefreshStatsMode {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RefreshStatsMode(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceGroupBackgroundOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupBackgroundOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupBackgroundOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupBackgroundOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ResourceGroupBackgroundOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupBackgroundOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupBackgroundOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupBackgroundOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceGroupNameOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupNameOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupNameOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupNameOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceGroupOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ResourceGroupOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceGroupRunawayActionOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupRunawayActionOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupRunawayActionOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupRunawayActionOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceGroupRunawayOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupRunawayOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupRunawayOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupRunawayOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ResourceGroupRunawayOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceGroupRunawayOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceGroupRunawayOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceGroupRunawayOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ResourceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<ResourceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResourceOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ResultSet {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ResultSet(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ResultSet(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ResultSet(x) => Some(x),
            Val::Join(x) => Some(x.into()),
            Val::SelectStmt(x) => Some(x.into()),
            Val::SetOprStmt(x) => Some(x.into()),
            Val::SubqueryExpr(x) => Some(x.into()),
            Val::TableName(x) => Some(x.into()),
            Val::TableSource(x) => Some(x.into()),
            Val::Expr(x) => x.try_into().ok(),
            Val::Stmt(x) => x.try_into().ok(),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<RoleIdentity> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RoleIdentity(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RoleIdentity(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RoleIdentity(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<RoleIdentity> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RoleIdentityList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RoleIdentityList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RoleIdentityList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<RoleOrPriv> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RoleOrPriv(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RoleOrPriv(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RoleOrPriv(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<RoleOrPriv> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RoleOrPrivList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RoleOrPrivList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RoleOrPrivList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<RowExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RowExpr(x) => Some(x),
            Val::Expr(Expr::Row(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RowExpr(x) => Some(x),
            Val::Expr(Expr::Row(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RowExpr(x) => Some(x),
            Val::Expr(Expr::Row(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<RowExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RowExprList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RowExprList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RowExprList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for RunawayWatchType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::RunawayWatchType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::RunawayWatchType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::RunawayWatchType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for SampleClauseUnitType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SampleClauseUnitType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SampleClauseUnitType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SampleClauseUnitType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for SampleMethodType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SampleMethodType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SampleMethodType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SampleMethodType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SearchWhenThenStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SearchWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SearchWhenThen(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SearchWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SearchWhenThen(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SearchWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SearchWhenThen(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SearchWhenThenStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SearchWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SearchWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SearchWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SelectField> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectField(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectField(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectField(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SelectField> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectFieldList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectFieldList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectFieldList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SelectIntoOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectIntoOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectIntoOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectIntoOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SelectLockInfo> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectLockInfo(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectLockInfo(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectLockInfo(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SelectStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectStmt(x) => Some(x),
            Val::Stmt(Stmt::Select(x)) => Some(x),
            Val::ResultSet(ResultSet::Select(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectStmt(x) => Some(x),
            Val::Stmt(Stmt::Select(x)) => Some(x),
            Val::ResultSet(ResultSet::Select(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectStmt(x) => Some(x),
            Val::Stmt(Stmt::Select(x)) => Some(x),
            Val::ResultSet(ResultSet::Select(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SelectStmtOpts> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SelectStmtOpts(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SelectStmtOpts(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SelectStmtOpts(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SequenceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SequenceOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SequenceOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SequenceOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SequenceOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SequenceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SequenceOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SequenceOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SetOprNode> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SetOprNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SetOprNodeList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SetOprNodeList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SetOprStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SetOprStmt(x) => Some(x),
            Val::Stmt(Stmt::SetOpr(x)) => Some(x),
            Val::ResultSet(ResultSet::SetOpr(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SetOprStmt(x) => Some(x),
            Val::Stmt(Stmt::SetOpr(x)) => Some(x),
            Val::ResultSet(ResultSet::SetOpr(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SetOprStmt(x) => Some(x),
            Val::Stmt(Stmt::SetOpr(x)) => Some(x),
            Val::ResultSet(ResultSet::SetOpr(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SetRoleStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SetRoleStmt(x) => Some(x),
            Val::Stmt(Stmt::SetRole(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SetRoleStmt(x) => Some(x),
            Val::Stmt(Stmt::SetRole(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SetRoleStmt(x) => Some(x),
            Val::Stmt(Stmt::SetRole(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ShowSlow> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ShowSlow(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ShowSlow(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ShowSlow(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<ShowStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ShowStmt(x) => Some(x),
            Val::Stmt(Stmt::Show(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ShowStmt(x) => Some(x),
            Val::Stmt(Stmt::Show(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ShowStmt(x) => Some(x),
            Val::Stmt(Stmt::Show(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SimpleWhenThenStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SimpleWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SimpleWhenThen(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SimpleWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SimpleWhenThen(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SimpleWhenThenStmt(x) => Some(x),
            Val::Stmt(Stmt::SimpleWhenThen(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SimpleWhenThenStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SimpleWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SimpleWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SimpleWhenThenStmtList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SplitIndexOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SplitIndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SplitIndexOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SplitIndexOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SplitIndexOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SplitIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SplitIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SplitIndexOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SplitOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SplitOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SplitOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SplitOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SplitSyntaxOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SplitSyntaxOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SplitSyntaxOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SplitSyntaxOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for StatementScope {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StatementScope(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StatementScope(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StatementScope(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<StatsObject> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StatsObject(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StatsObject(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StatsObject(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<StatsObject> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StatsObjectList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StatsObjectList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StatsObjectList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<StatsOptionsSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StatsOptionsSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StatsOptionsSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StatsOptionsSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Stmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StmtList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StmtList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StmtList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for StmtTexter {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StmtTexter(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StmtTexter(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StmtTexter(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<StoreParameter> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StoreParameter(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StoreParameter(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StoreParameter(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<StoreParameter> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StoreParameterList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StoreParameterList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StoreParameterList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Str> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StrList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StrList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StrList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<StringOrUserVar> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StringOrUserVar(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StringOrUserVar(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StringOrUserVar(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<StringOrUserVar> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::StringOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::StringOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::StringOrUserVarList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SubPartitionDefinition> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SubPartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SubPartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SubPartitionDefinition(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<SubPartitionDefinition> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SubPartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SubPartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SubPartitionDefinitionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<SubqueryExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::SubqueryExpr(x) => Some(x),
            Val::Expr(Expr::Subquery(x)) => Some(x),
            Val::ResultSet(ResultSet::Subquery(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::SubqueryExpr(x) => Some(x),
            Val::Expr(Expr::Subquery(x)) => Some(x),
            Val::ResultSet(ResultSet::Subquery(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::SubqueryExpr(x) => Some(x),
            Val::Expr(Expr::Subquery(x)) => Some(x),
            Val::ResultSet(ResultSet::Subquery(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for TableLock {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableLock(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableLock(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableLock(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TableLock> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableLockList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableLockList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableLockList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for TableLockType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableLockType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableLockType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableLockType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableName> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableName(x) => Some(x),
            Val::ResultSet(ResultSet::TableName(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableName(x) => Some(x),
            Val::ResultSet(ResultSet::TableName(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableName(x) => Some(x),
            Val::ResultSet(ResultSet::TableName(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TableName> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableNameList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableNameList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableNameList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TableOptimizerHint> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableOptimizerHintList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableOptimizerHintList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableOptimizerHintList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TableOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableRefsClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableRefsClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableRefsClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableRefsClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableSample> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableSample(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableSample(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableSample(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableSource> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableSource(x) => Some(x),
            Val::ResultSet(ResultSet::TableSource(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableSource(x) => Some(x),
            Val::ResultSet(ResultSet::TableSource(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableSource(x) => Some(x),
            Val::ResultSet(ResultSet::TableSource(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TableToTable> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableToTable(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableToTable(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableToTable(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TableToTable> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TableToTableList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TableToTableList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TableToTableList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for TemporaryKeyword {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TemporaryKeyword(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TemporaryKeyword(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TemporaryKeyword(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TextString> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TextString(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TextString(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TextString(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TextString> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TextStringList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TextStringList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TextStringList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for TimeUnitType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TimeUnitType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TimeUnitType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TimeUnitType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TrafficOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TrafficOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TrafficOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TrafficOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TrafficOption> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TrafficOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TrafficOptionList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TrafficOptionList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for TrimDirectionType {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TrimDirectionType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TrimDirectionType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TrimDirectionType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<TypeOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TypeOpt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TypeOpt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TypeOpt(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<TypeOpt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::TypeOptList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::TypeOptList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::TypeOptList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for u64 {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Uint64(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Uint64(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Uint64(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<UpdateStmt> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UpdateStmt(x) => Some(x),
            Val::Stmt(Stmt::Update(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UpdateStmt(x) => Some(x),
            Val::Stmt(Stmt::Update(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UpdateStmt(x) => Some(x),
            Val::Stmt(Stmt::Update(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<UserIdentity> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserIdentity(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserIdentity(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserIdentity(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<UserIdentity> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserIdentityList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserIdentityList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserIdentityList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<UserSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserSpec(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<UserSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserSpecList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<UserToUser> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserToUser(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserToUser(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserToUser(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<UserToUser> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::UserToUserList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::UserToUserList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::UserToUserList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ValueExpr {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ValueExpr(x) => Some(x),
            Val::Expr(Expr::Value(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ValueExpr(x) => Some(x),
            Val::Expr(Expr::Value(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ValueExpr(x) => Some(x),
            Val::Expr(Expr::Value(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<VariableAssignment> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::VariableAssignment(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::VariableAssignment(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::VariableAssignment(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<VariableAssignment> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::VariableAssignmentList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::VariableAssignmentList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::VariableAssignmentList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<VariableExpr> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::VariableExpr(x) => Some(x),
            Val::Expr(Expr::Variable(x)) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::VariableExpr(x) => Some(x),
            Val::Expr(Expr::Variable(x)) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::VariableExpr(x) => Some(x),
            Val::Expr(Expr::Variable(x)) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<VectorElementType> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::VectorElementType(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::VectorElementType(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::VectorElementType(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ViewAlgorithm {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ViewAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ViewAlgorithm(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ViewAlgorithm(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ViewCheckOption {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ViewCheckOption(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ViewCheckOption(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ViewCheckOption(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for ViewSecurity {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::ViewSecurity(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::ViewSecurity(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::ViewSecurity(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<WhenClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WhenClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WhenClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WhenClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<WhenClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WhenClauseList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WhenClauseList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WhenClauseList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for WindowSpec {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WindowSpec(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WindowSpec(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WindowSpec(x) => Some(x.into_inner()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<WindowSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WindowSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WindowSpecList(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WindowSpecList(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<WindowSpec> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WindowSpecPtr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WindowSpecPtr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WindowSpecPtr(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for P<WithClause> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::WithClause(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::WithClause(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::WithClause(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Expr {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Expr(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Expr(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Expr(x) => Some(x),
            Val::ColumnNameExpr(x) => Some(x.into()),
            Val::ExistsSubqueryExpr(x) => Some(x.into()),
            Val::FuncCallExpr(x) => Some(x.into()),
            Val::ParamMarkerExpr(x) => Some(x.into()),
            Val::PatternLikeOrIlikeExpr(x) => Some(x.into()),
            Val::RowExpr(x) => Some(x.into()),
            Val::SubqueryExpr(x) => Some(x.into()),
            Val::ValueExpr(x) => Some(x.into()),
            Val::VariableExpr(x) => Some(x.into()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Stmt {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Stmt(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Stmt(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Stmt(x) => Some(x),
            Val::AlterInstanceStmt(x) => Some(x.into()),
            Val::BRIEStmt(x) => Some(x.into()),
            Val::CalibrateResourceStmt(x) => Some(x.into()),
            Val::CreateTableStmt(x) => Some(x.into()),
            Val::DeleteStmt(x) => Some(x.into()),
            Val::ExplainStmt(x) => Some(x.into()),
            Val::FlushStmt(x) => Some(x.into()),
            Val::InsertStmt(x) => Some(x.into()),
            Val::ProcedureBlock(x) => Some(x.into()),
            Val::ProcedureIfBlock(x) => Some(x.into()),
            Val::SearchWhenThenStmt(x) => Some(x.into()),
            Val::SelectStmt(x) => Some(x.into()),
            Val::SetOprStmt(x) => Some(x.into()),
            Val::SetRoleStmt(x) => Some(x.into()),
            Val::ShowStmt(x) => Some(x.into()),
            Val::SimpleWhenThenStmt(x) => Some(x.into()),
            Val::UpdateStmt(x) => Some(x.into()),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Vec<Val<'a>> {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Any(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Any(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Any(x) => Some(x),
            _ => None,
        }
    }
}

impl<'a> FromVal<'a> for Value {
    fn peek<'b>(v: &'b Val<'a>) -> Option<&'b Self> {
        match v {
            Val::Lit(x) => Some(x),
            _ => None,
        }
    }
    fn peek_mut<'b>(v: &'b mut Val<'a>) -> Option<&'b mut Self> {
        match v {
            Val::Lit(x) => Some(x),
            _ => None,
        }
    }
    fn take(v: Val<'a>) -> Option<Self> {
        match v {
            Val::Lit(x) => Some(x),
            _ => None,
        }
    }
}
