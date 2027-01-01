
//@ ResourceGroupOptionList: ResourceGroupOptionList DirectResourceGroupOption
add_option::<ResourceGroupOption>(p, b, b + 1, |a, n| a.tp == n.tp, "Dupliated options specified")
//@ ResourceGroupOptionList: ResourceGroupOptionList ',' DirectResourceGroupOption
add_option::<ResourceGroupOption>(p, b, b + 2, |a, n| a.tp == n.tp, "Dupliated options specified")
//@ ResourceGroupRunawayOptionList: ResourceGroupRunawayOptionList DirectResourceGroupRunawayOption
// There can be several rules.
add_option::<ResourceGroupRunawayOption>(p, b, b + 1, |a, n| a.tp == n.tp && a.tp != RunawayOptionType::Rule, "Dupliated runaway options specified")
//@ ResourceGroupRunawayOptionList: ResourceGroupRunawayOptionList ',' DirectResourceGroupRunawayOption
add_option::<ResourceGroupRunawayOption>(p, b, b + 2, |a, n| a.tp == n.tp && a.tp != RunawayOptionType::Rule, "Dupliated runaway options specified")
//@ ResourceGroupBackgroundOptionList: ResourceGroupBackgroundOptionList DirectResourceGroupBackgroundOption
add_option::<ResourceGroupBackgroundOption>(p, b, b + 1, |a, n| a.type_ == n.type_, "Dupliated background options specified")
//@ ResourceGroupBackgroundOptionList: ResourceGroupBackgroundOptionList ',' DirectResourceGroupBackgroundOption
add_option::<ResourceGroupBackgroundOption>(p, b, b + 2, |a, n| a.type_ == n.type_, "Dupliated background options specified")
//@ QueryWatchOptionList: QueryWatchOptionList QueryWatchOption
add_option::<QueryWatchOption>(p, b, b + 1, |a, n| a.tp == n.tp, "Dupliated options specified")
//@ QueryWatchOptionList: QueryWatchOptionList ',' QueryWatchOption
add_option::<QueryWatchOption>(p, b, b + 2, |a, n| a.tp == n.tp, "Dupliated options specified")
//@ FlashbackToTimestampStmt: flashback cluster toTSO LengthNum
flashback_to_tso(p, b + 3, |flashback_tso, _| Ok(FlashBackToTimestampStmt { flashback_tso, ..Default::default() }))
//@ FlashbackToTimestampStmt: flashback tableKwd TableNameList toTSO LengthNum
flashback_to_tso(p, b + 4, |flashback_tso, p| Ok(FlashBackToTimestampStmt { flashback_tso, tables: p.get(b + 2)?, ..Default::default() }))
//@ FlashbackToTimestampStmt: flashback DatabaseSym DBName toTSO LengthNum
flashback_to_tso(p, b + 4, |flashback_tso, p| Ok(FlashBackToTimestampStmt { flashback_tso, db_name: p.ci(b + 2)?, ..Default::default() }))
//@ ColumnOption: srid hexLit
// Zeros before the number do not count.
let v = p.get::<Value>(b + 1)?;
let n = v.to_bytes().iter().skip_while(|b| **b == 0).try_fold(0u32, |n, b| n.checked_mul(256).map(|n| n | u32::from(*b)));
let Some(srid) = n else {
    p.append_error(errs::ERR_DATA_OUT_OF_RANGE.with(&[Arg::S(b"SRID"), Arg::S(b"SRID")]));
    return Err(Abort);
};
Ok(Val::ColumnOption(P::new(ColumnOption { tp: ColumnOptionType::SRID, srid, ..Default::default() })))
//@ ConstraintElem: fulltext KeyOrIndexOpt IndexName '(' FullTextIndexPartSpecificationList ')' IndexOptionList
let parts = p.get::<Vec<FullTextIndexPartSpecification>>(b + 4)?;
let name = p.get::<P<NullString>>(b + 2)?.into_inner();
Ok(Val::Constraint(P::new(Constraint {
    tp: ConstraintType::Fulltext,
    keys: full_text_parts(&parts),
    full_text_index_part_specifications: parts,
    name: name.string,
    is_empty_index: name.empty,
    option: Some(p.get_opt(b + 6)?.unwrap_or_default()),
    ..Default::default()
})))
//@ CreateIndexStmt: create fulltext index IfNotExists Identifier IndexTypeOpt on TableName '(' FullTextIndexPartSpecificationList ')' IndexOptionList IndexLockAndAlgorithmOpt
let parts = p.get::<Vec<FullTextIndexPartSpecification>>(b + 9)?;
let mut option = p.get_opt::<P<IndexOption>>(b + 11)?.unwrap_or_default();
if let Some(tp) = p.get_opt::<IndexType>(b + 5)?
    && option.tp == IndexType::Invalid
{
    option.tp = tp;
}
let lock = p.get_opt::<P<IndexLockAndAlgorithm>>(b + 12)?;
Ok(Val::Stmt(Stmt::from(P::new(CreateIndexStmt {
    if_not_exists: p.get(b + 3)?,
    index_name: p.ident(b + 4)?,
    table: p.get(b + 7)?,
    index_part_specifications: full_text_parts(&parts),
    full_text_index_part_specifications: parts,
    index_option: Some(option),
    key_type: IndexKeyType::Fulltext,
    lock_alg: lock.filter(|l| l.lock_tp != LockType::Default || l.algorithm_tp != AlgorithmType::Default),
    text: Text::default(),
}))))
//@ TraceStmt: trace TraceableStmt
traced(p, b + 1, |_| Ok(TraceStmt { format: Str::from_static("row"), ..Default::default() }))
//@ TraceStmt: trace format eq stringLit TraceableStmt
traced(p, b + 4, |p| Ok(TraceStmt { format: p.ident(b + 3)?, ..Default::default() }))
//@ TraceStmt: trace plan TraceableStmt
traced(p, b + 2, |_| Ok(TraceStmt { trace_plan: true, ..Default::default() }))
//@ TraceStmt: trace plan target eq stringLit TraceableStmt
traced(p, b + 5, |p| Ok(TraceStmt { trace_plan: true, trace_plan_target: p.ident(b + 4)?, ..Default::default() }))
//@ Expression: not Expression
match p.get::<Expr>(b + 1)? {
    Expr::ExistsSubquery(mut e) => {
        e.not = !e.not;
        Ok(Val::Expr(Expr::ExistsSubquery(e)))
    }
    v => Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr { op: Op::Not, v, pos: 0 })))),
}
//@ FullTextParserParamList: FullTextParserParamList ',' FullTextParserParam
let mut params = p.get::<P<FullTextParserSpec>>(b)?;
let more = p.get::<P<FullTextParserSpec>>(b + 2)?;
let twice = merge_full_text_parser_params(&mut params, more.into_inner());
if !twice.is_empty() {
    p.append_error(p.errorf("duplicate fulltext parser parameter %s", &[Arg::S(twice.as_bytes())]));
    return Err(Abort);
}
Ok(Val::FullTextParserSpec(params))
//@ ByItem: Expression
Ok(Val::ByItem(P::new(ByItem { expr: position(p.get(b)?), desc: false, null_order: true })))
//@ ByItem: Expression Order
Ok(Val::ByItem(P::new(ByItem { expr: position(p.get(b)?), desc: p.get(b + 1)?, null_order: false })))
//@ JoinTable: TableRef CrossOpt TableRef
let (left, right) = (p.get(b)?, p.get(b + 2)?);
Ok(Val::Join(cross_join(p, left, right)?))
//@ TableRefs: EscapedTableRef
Ok(Val::Join(table_refs(p.get(b)?)))
//@ TableOptimizerHints: hintComment
let at = p.lexer.line_col(p.lexer.last_hint);
let (hints, warnings) = crate::hint::parse(p.ident_ref(b)?, p.sql_mode(), at);
p.lexer.warns.extend(warnings);
Ok(Val::TableOptimizerHintList(hints))
//@ SetStmt: set transaction TransactionChars
let mut variables = p.get::<Vec<VariableAssignment>>(b + 2)?;
for v in &mut variables {
    if v.name == "tx_isolation" {
        // It is used for one transaction.
        v.name = Str::from_static("tx_isolation_one_shot");
    }
}
Ok(Val::Stmt(Stmt::from(P::new(SetStmt { variables, ..Default::default() }))))
//@ ShowStmt: show ShowTargetFilterable ShowLikeOrWhereOpt
let s = p.get::<P<ShowStmt>>(b + 1)?;
show_filter(p, b + 2, s)
//@ ShowStmt: show materialized views ShowDatabaseNameOpt ShowLikeOrWhereOpt
let s = ShowStmt { tp: ShowStmtType::MaterializedViews, db_name: p.ident(b + 3)?, ..Default::default() };
show_filter(p, b + 4, P::new(s))
//@ ShowStmt: show materialized view logs ShowDatabaseNameOpt ShowLikeOrWhereOpt
let s = ShowStmt { tp: ShowStmtType::MaterializedViewLogs, db_name: p.ident(b + 4)?, ..Default::default() };
show_filter(p, b + 5, P::new(s))
//@ StatementList: Statement
Ok(p.get_opt(b)?.map_or(Val::None, Val::Done))
//@ StatementList: StatementList ';' Statement
Ok(p.get_opt(b + 2)?.map_or(Val::None, Val::Done))
//@ MaskingPolicyRestrictOperation: Identifier
match masking_policy_restrict_op(p.ident_ref(b)?) {
    Some(op) => Ok(Val::MaskingPolicyRestrictOps(op)),
    None => {
        p.append_error(p.errorf("unsupported masking policy restrict operation: %s", &[Arg::S(p.ident_ref(b)?)]));
        Err(Abort)
    }
}
//@ CharsetName: StringName
match charset::supported_name(p.ident_ref(b)?) {
    Ok(s) => Ok(Val::Str(Str::from_static(s))),
    Err(_) => {
        p.append_error(errs::ERR_UNKNOWN_CHARACTER_SET.with(&[Arg::S(p.ident_ref(b)?)]));
        Err(Abort)
    }
}
//@ CollationName: StringName
match charset::collation_by_name(p.ident_ref(b)?) {
    Ok(s) => Ok(Val::Str(Str::from_static(s))),
    Err(e) => {
        p.append_error(e);
        Err(Abort)
    }
}
//@ OptCharsetWithOptBinary: unicodeSym
// The character set ucs2 is known, but not supported.
p.append_error(errs::ERR_UNKNOWN_CHARACTER_SET.with(&[Arg::S(b"ucs2")]));
Err(Abort)
//@ StringType: enum '(' TextStringList ')' OptCharsetWithOptBinary
elements(p, b, FieldType::new(mysql::TYPE_ENUM))
//@ StringType: set '(' TextStringList ')' OptCharsetWithOptBinary
elements(p, b, FieldType::new(mysql::TYPE_SET))
//@ SelectStmtBasic: selectKwd SelectStmtOpts SelectStmtFieldList HavingClause
let opts = p.get::<P<SelectStmtOpts>>(b + 1)?;
let mut s = P::new(select_stmt(p.get(b + 2)?, SelectStmtKind::Select));
s.distinct = opts.distinct;
s.table_hints.clone_from(&opts.table_hints);
s.select_stmt_opts = Some(opts);
s.having = p.get_opt(b + 3)?;
Ok(Val::SelectStmt(s))
//@ SelectStmtFromDualTable: SelectStmtBasic FromDual WhereClauseOptional
let mut s = p.get::<P<SelectStmt>>(b)?;
let end = p.start_offset(b + 1) - 1;
last_field_text(p, &mut s, end)?;
if let Some(w) = p.get_opt(b + 2)? {
    s.where_ = Some(w);
}
Ok(Val::SelectStmt(s))
//@ SelectStmtFromTable: SelectStmtBasic from TableRefsClause WhereClauseOptional SelectStmtGroup HavingClause WindowClauseOptional
let mut s = p.get::<P<SelectStmt>>(b)?;
s.from = Some(p.get(b + 2)?);
let end = p.end_offset(b + 1);
last_field_text(p, &mut s, end)?;
s.where_ = p.get_opt(b + 3)?;
s.group_by = p.get_opt(b + 4)?;
if let Some(h) = p.get_opt(b + 5)? {
    s.having = Some(h);
}
s.window_specs = p.get_opt(b + 6)?.unwrap_or_default();
Ok(Val::SelectStmt(s))
//@ TableFactor: '(' TableRefs ')'
let mut j = p.get::<P<Join>>(b + 1)?;
j.explicit_parens = true;
Ok(Val::Join(j))
//@ SubSelect: '(' SelectStmt ')'
subquery(p, b)
//@ SubSelect: '(' SetOprStmt ')'
subquery(p, b)
//@ SubSelect: '(' SelectStmtWithClause ')'
subquery(p, b)
//@ SubSelect: '(' SubSelect ')'
subquery(p, b)
//@ SetOprStmtWoutLimitOrderBy: SetOprClauseList SetOpr SelectStmt
let mut selects = p.get::<Vec<SetOprNode>>(b)?;
end_last_select(p, b + 1, &mut selects)?;
let mut s = p.get::<P<SelectStmt>>(b + 2)?;
let (limit, order_by) = (s.limit.take(), s.order_by.take());
s.after_set_operator = p.get(b + 1)?;
selects.push(SetOprNode::from(s));
Ok(Val::Stmt(set_operation(selects, order_by, limit)))
//@ SetOprStmtWoutLimitOrderBy: SetOprClauseList SetOpr SubSelect
let selects = with_last_subquery(p, b)?;
Ok(Val::Stmt(set_operation(selects, None, None)))
//@ SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect OrderBy
let selects = with_last_subquery(p, b)?;
Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 3)?), None)))
//@ SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect SelectStmtLimit
let selects = with_last_subquery(p, b)?;
Ok(Val::Stmt(set_operation(selects, None, Some(p.get(b + 3)?))))
//@ SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect OrderBy SelectStmtLimit
let selects = with_last_subquery(p, b)?;
Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 3)?), Some(p.get(b + 4)?))))
//@ SetOprStmtWithLimitOrderBy: SubSelect OrderBy
let selects = vec![operand(p.get(b)?, true)];
Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 1)?), None)))
//@ SetOprStmtWithLimitOrderBy: SubSelect SelectStmtLimit
let selects = vec![operand(p.get(b)?, true)];
Ok(Val::Stmt(set_operation(selects, None, Some(p.get(b + 1)?))))
//@ SetOprStmtWithLimitOrderBy: SubSelect OrderBy SelectStmtLimit
let selects = vec![operand(p.get(b)?, true)];
Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 1)?), Some(p.get(b + 2)?))))
//@ SetOprClauseList: SetOprClauseList SetOpr SetOprClause
let mut selects = p.get::<Vec<SetOprNode>>(b)?;
end_last_select(p, b + 1, &mut selects)?;
let mut more = p.get::<Vec<SetOprNode>>(b + 2)?;
let op = p.get::<Option<SetOprType>>(b + 1)?;
match more.first_mut() {
    Some(SetOprNode::Select(x)) => x.after_set_operator = op,
    Some(SetOprNode::SetOprSelectList(x)) => x.after_set_operator = op,
    _ => {}
}
selects.append(&mut more);
Ok(Val::SetOprNodeList(selects))
//@ SetOprClause: SubSelect
Ok(Val::SetOprNodeList(vec![operand(p.get(b)?, false)]))
//@ UpdateStmtNoWith: update TableOptimizerHintsOpt PriorityOpt IgnoreOptional TableRef set AssignmentList WhereClauseOptional OrderByOptional LimitClause ReturningClause
Ok(Val::Stmt(Stmt::from(P::new(UpdateStmt {
    priority: p.get(b + 2)?,
    table_refs: P::new(TableRefsClause { table_refs: Some(table_refs(p.get(b + 4)?)) }),
    list: p.get(b + 6)?,
    ignore_err: p.get(b + 3)?,
    table_hints: p.get_opt(b + 1)?.unwrap_or_default(),
    where_: p.get_opt(b + 7)?,
    order: p.get_opt(b + 8)?,
    limit: p.get_opt(b + 9)?,
    returning: p.get_opt(b + 10)?.unwrap_or_default(),
    multiple_table: false,
    with: None,
    text: Text::default(),
}))))
//@ CreateProcedureStmt: create procedure IfNotExists TableName '(' OptSpPdparams ')' ProcedureProcStmt
let mut body = p.get::<Stmt>(b + 7)?;
let s = p.src_at(p.start_offset(b + 7), p.look as i64)?.trim();
let text = p.text_of(s);
if let Some(t) = body.text_mut() {
    *t = text;
}
let params = p.src_at(p.start_offset(b + 4), p.start_offset(b + 6))?;
let params = params.strip_prefix(b"(").unwrap_or(params).trim();
Ok(Val::Stmt(Stmt::from(P::new(ProcedureInfo {
    if_not_exists: p.get(b + 2)?,
    procedure_name: p.get(b + 3)?,
    procedure_param: p.get(b + 5)?,
    procedure_body: Some(body),
    procedure_param_str: Str::new_from(params),
    text: Text::default(),
}))))
//@ ColumnDef.Validate
    pub(crate) fn validate(&self) -> Result<(), Error> {
        const NOT_ALLOWED: &[(ColumnOptionType, &str)] = &[
            (ColumnOptionType::AutoIncrement, "AUTO_INCREMENT"),
            (ColumnOptionType::OnUpdate, "ON UPDATE"),
            (ColumnOptionType::DefaultValue, "DEFAULT"),
        ];
        if self.options.iter().any(|o| o.tp == ColumnOptionType::Generated)
            && let Some(x) = self.options.iter().rev().find_map(|o| NOT_ALLOWED.iter().find(|x| x.0 == o.tp))
        {
            return Err(errs::AST_ERR_WRONG_USAGE.with(&[Arg::S(x.1.as_bytes()), Arg::S(b"generated column")]));
        }
        Ok(())
    }
//@ PartitionOptions.Validate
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
            PartitionType::Hash | PartitionType::Key if self.partition_method.num == 0 => self.partition_method.num = 1,
            PartitionType::Range | PartitionType::List if self.partition_method.interval.is_none() && n == 0 => {
                return Err(errs::AST_ERR_PARTITIONS_MUST_BE_DEFINED.with(&[Arg::S(self.partition_method.tp.as_text().as_bytes())]));
            }
            PartitionType::SystemTime if n < 2 => return Err(errs::AST_ERR_SYSTEM_VERSIONING_WRONG_PARTITIONS.plain()),
            _ => {}
        }
        let columns = self.partition_method.column_names.len() as i64;
        self.definitions.iter().try_for_each(|d| d.clause.validate(self.partition_method.tp, columns))
    }
//@ TimeUnitType.Duration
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
            Self::Month | Self::Quarter | Self::Year => "%s is not a constant time interval and cannot be used here",
            _ => "%s is a composite time unit and is not supported yet",
        };
        Err(Error::plain(format_go(why, &[Arg::S(self.as_text().as_bytes())])))
    }
//@ PrivElem.Restore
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
//@ Join.Restore
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let left = nn!(self.left.as_ref());
        let left_join = if let ResultSet::Join(j) = left { Some(j) } else { None };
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
        let Some(right) = &self.right else { return Ok(()) };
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
//@ FuncCallExpr.Restore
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
                return Err(Error::plain("Incorrect parameter count in the call to native function 'json_memberof'"));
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
        if name == b"trim" && self.args.len() == 3 && !matches!(self.args[2], Expr::TrimDirection(_)) {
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
//@ AlterTableStmt.Restore
    pub fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), Error> {
        let last = self.specs.last().map(|s| s.tp);
        if !ctx.flags.has_tidb_special_comment_flag() || !matches!(last, Some(AlterTableType::AffinityPolicy | AlterTableType::PartitionAffinityPolicy)) {
            return self.restore_inner(ctx);
        }
        let from = ctx.out.len();
        self.restore_inner(ctx)?;
        let body = ctx.out.split_off(from);
        // A server that skips the comment stops at the first end of a comment.
        if contains(&body, "*/") {
            return Err(Error::plain("cannot restore ALTER TABLE AFFINITY_POLICY as a TiDB special comment: statement contains a comment terminator"));
        }
        ctx.write_with_special_comments("affinity_policy", |ctx| {
            ctx.write_plain(&body);
            Ok(())
        })
    }
//@ PartitionDefinitionClauseIn.Validate
    pub(crate) fn validate(&self, pt: PartitionType, columns: i64) -> Result<(), Error> {
        if !matches!(pt, PartitionType::List | PartitionType::None) {
            return Err(errs::AST_ERR_PARTITION_WRONG_VALUES.with(&[Arg::S(b"LIST"), Arg::S(b"IN")]));
        }
        let only_default = |v: &[Expr]| matches!(v, [Expr::Default(_)]);
        let Some(first) = self.values.first() else { return Ok(()) };
        let (mut next, mut expected) = (1, first.len());
        // DEFAULT can stand alone beside lists of values.
        if only_default(first) && self.values.len() > 1 {
            expected = self.values[1].len();
            next = 2;
        }
        if self.values[next..].iter().any(|v| v.len() != expected && !only_default(v)) {
            return Err(errs::AST_ERR_PARTITION_COLUMN_LIST.plain());
        }
        if columns == 0 && expected != 1 {
            return Err(errs::AST_ERR_ROW_SINGLE_PARTITION_FIELD.plain());
        }
        if columns > 0 && expected as i64 != columns && !(self.values.len() == 1 && only_default(first)) {
            return Err(errs::AST_ERR_PARTITION_COLUMN_LIST.plain());
        }
        Ok(())
    }
//@ BinaryOperationExpr.Restore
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
//@ SimpleExpr: '{' Identifier Expression '}'
// The syntax of ODBC: dates and times.
let name = match p.ident_ref(b + 1)? {
    b"d" => "'tidb`.(dateliteral",
    b"t" => "'tidb`.(timeliteral",
    b"ts" => "'tidb`.(timestampliteral",
    _ => return Ok(p.take(b + 2)),
};
let mut e = p.get::<Expr>(b + 2)?;
if let Expr::Value(v) = &mut e {
    let tp = v.field_type_mut();
    tp.set_charset("");
    tp.set_collate("");
}
Ok(Val::Expr(Expr::from(P::new(FuncCallExpr { fn_name: CiStr::from_static(name), args: vec![e], ..Default::default() }))))
//@ AlterTableStmt.restore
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
                    changed = Some(AlterTableSpec { options, ..spec.clone() });
                }
            }
            let alone = matches!(
                spec.tp,
                T::Partition | T::RemovePartitioning | T::ImportTablespace | T::DiscardTablespace | T::AffinityPolicy | T::PartitionAffinityPolicy
            );
            ctx.write_plain(if first || alone { " " } else { ", " });
            first = false;
            changed.as_ref().unwrap_or(spec).restore(ctx)?;
        }
        Ok(())
    }

//@ FieldList: Field
let field = select_field(p, b)?;
Ok(Val::SelectFieldList(vec![field]))
//@ FieldList: FieldList ',' Field
let field = select_field(p, b + 2)?;
p.peek_mut::<Vec<SelectField>>(b)?.push(field);
Ok(p.take(b))
//@ PartDefValuesOpt: values in '(' DefaultOrExpressionList ')'
let values = p.get::<Vec<Expr>>(b + 3)?.into_iter().map(|e| match e {
    Expr::Row(r) => r.into_inner().values,
    e => vec![e],
}).collect();
Ok(Val::PartitionDefinitionClauseIn(P::new(PartitionDefinitionClauseIn { values })))
//@ FieldItemList: FieldItem
Ok(Val::FieldItemList(vec![p.get::<P<FieldItem>>(b)?.into_inner()]))
//@ CreateViewStmt: create OrReplace ViewAlgorithm ViewDefiner ViewSQLSecurity view ViewName ViewFieldList as CreateViewSelectOpt ViewCheckOption
// Without WITH CHECK OPTION the text goes up to the next token.
let (check_option, end) = match p.peek_opt::<ViewCheckOption>(b + 10)? {
    Some(o) => (*o, p.start_offset(b + 10)),
    None => (ViewCheckOption::Cascaded, p.look as i64),
};
let mut select = p.get::<Stmt>(b + 9)?;
let src = p.src_at(p.start_offset(b + 9), end)?.trim();
let text = p.text_of(src);
if let Some(t) = select.text_mut() {
    *t = text;
}
Ok(Val::Stmt(Stmt::from(P::new(CreateViewStmt {
    or_replace: *p.peek::<bool>(b + 1)?,
    view_name: p.get(b + 6)?,
    select,
    algorithm: *p.peek::<ViewAlgorithm>(b + 2)?,
    definer: p.get(b + 3)?,
    security: *p.peek::<ViewSecurity>(b + 4)?,
    cols: p.get_opt::<Vec<CiStr>>(b + 7)?.unwrap_or_default(),
    schema_cols: Vec::new(),
    check_option,
    text: Text::default(),
}))))
//@ CreateBindingStmt: create GlobalScope binding using BindableStmt
// Both nodes are the same in Go, so both have the text.
let mut hinted_stmt = p.get::<Stmt>(b + 4)?;
let src = p.src_at(p.start_offset(b + 4), p.src.len() as i64)?.trim();
let text = p.text_of(src);
if let Some(t) = hinted_stmt.text_mut() {
    *t = text;
}
Ok(Val::Stmt(Stmt::from(P::new(CreateBindingStmt { origin_node: Some(hinted_stmt.clone()), hinted_node: Some(hinted_stmt), global_scope: *p.peek::<bool>(b + 1)?, ..Default::default() }))))
//@ SelectStmtOptsList: SelectStmtOptsList SelectStmtOpt
let mut opt = p.get::<P<SelectStmtOpts>>(b + 1)?;
let opts = p.peek_mut::<P<SelectStmtOpts>>(b)?;
if opts.table_hints.is_empty() {
    opts.table_hints = std::mem::take(&mut opt.table_hints);
}
opts.distinct |= opt.distinct;
if opt.priority != PriorityEnum::NoPriority {
    opts.priority = opt.priority;
}
opts.sql_small_result |= opt.sql_small_result;
opts.sql_big_result |= opt.sql_big_result;
opts.sql_buffer_result |= opt.sql_buffer_result;
opts.sql_cache &= opt.sql_cache;
opts.calc_found_rows |= opt.calc_found_rows;
opts.straight_join |= opt.straight_join;
opts.explicit_all |= opt.explicit_all;
if opts.distinct && opts.explicit_all {
    p.append_error(errs::ERR_WRONG_USAGE.with(&[Arg::S(b"ALL"), Arg::S(b"DISTINCT")]));
    return Err(Abort);
}
Ok(p.take(b))
//@ TableSampleOpt: tableSample TableSampleMethodOpt '(' Expression TableSampleUnitOpt ')' RepeatableOpt
// TiDB makes a literal without a value of expressions that are not literals.
Ok(Val::TableSample(P::new(TableSample {
    sample_method: *p.peek(b + 1)?,
    expr: Some(p.get(b + 3)?),
    sample_clause_unit: *p.peek(b + 4)?,
    repeatable_seed: p.get_opt(b + 6)?,
})))
//@ LikeOrIlikeEscapeOpt: escape hexLit
escape_of(p, b + 1)
//@ LikeOrIlikeEscapeOpt: escape bitLit
escape_of(p, b + 1)
