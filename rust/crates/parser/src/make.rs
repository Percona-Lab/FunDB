//! Parts of actions that several rules share.

use crate::base::{Arg, Str, Text, Value};
use crate::help::Trim;
use crate::parse::{Abort, Action, FromVal, Missing, Run, too_deep};
use crate::vals::Val;
use crate::*;

/// Adds an option to a list. An option of the same kind may not be there.
pub(crate) fn add_option<'a, T>(
    p: &mut Run<'a>,
    b: usize,
    i: usize,
    twice: impl Fn(&T, &T) -> bool,
    message: &str,
) -> Action<'a>
where
    T: 'static,
    P<T>: FromVal<'a>,
    Vec<T>: FromVal<'a>,
{
    let new = p.get::<P<T>>(i)?.into_inner();
    let list = p.peek_mut::<Vec<T>>(b)?;
    if list.iter().any(|x| twice(x, &new)) {
        p.append_error(p.errorf(message, &[]));
        return Err(Abort);
    }
    list.push(new);
    Ok(p.take(b))
}

pub(crate) fn flashback_to_tso<'a>(
    p: &mut Run<'a>,
    i: usize,
    f: impl FnOnce(u64, &mut Run<'a>) -> Result<FlashBackToTimestampStmt, Missing>,
) -> Action<'a> {
    let v = p.take(i);
    match v {
        Val::Uint64(n) if n > 0 => Ok(Val::Stmt(Stmt::from(P::new(f(n, p)?)))),
        v => {
            let n = help::get_uint64_from_num(&v);
            p.append_error(p.errorf("Invalid TSO value provided: %d", &[Arg::U(n)]));
            Err(Abort)
        }
    }
}

pub(crate) fn full_text_parts(
    parts: &[FullTextIndexPartSpecification],
) -> Vec<IndexPartSpecification> {
    parts
        .iter()
        .map(|p| IndexPartSpecification {
            column: Some(p.column.clone()),
            length: UNSPECIFIED_LENGTH,
            desc: false,
            expr: None,
        })
        .collect()
}

/// TRACE: the text of the traced statement goes to the end of what was sent.
pub(crate) fn traced<'a>(
    p: &mut Run<'a>,
    i: usize,
    f: impl FnOnce(&mut Run<'a>) -> Result<TraceStmt, Missing>,
) -> Action<'a> {
    let mut t = f(p)?;
    let mut s = p.get::<Stmt>(i)?;
    let text = p.text_of(p.src_at(p.start_offset(i), p.src.len() as i64)?);
    if let Some(x) = s.text_mut() {
        *x = text;
    }
    t.stmt = Some(s);
    Ok(Val::Stmt(Stmt::from(P::new(t))))
}

/// A whole number in GROUP BY and ORDER BY is the place of a field.
pub(crate) fn position(e: Expr) -> Expr {
    match &e {
        Expr::Value(v) => match v.value() {
            Value::Int(n) => Expr::from(P::new(PositionExpr {
                n: *n,
                p: None,
                pos: 0,
            })),
            _ => e,
        },
        _ => e,
    }
}

/// `a JOIN b`: when b is itself a join, a goes to its leftmost place, so that joins are done from left to right.
/// Each join walks over all the ones after it, as in Go. So it stops when they are more than the depth allows.
pub(crate) fn cross_join(
    p: &mut Run<'_>,
    left: ResultSet,
    right: ResultSet,
) -> Result<P<Join>, Abort> {
    let cross = |left, right| {
        P::new(Join {
            left: Some(left),
            right,
            tp: JoinType::CrossJoin,
            ..Default::default()
        })
    };
    let root = match right {
        ResultSet::Join(j) if j.right.is_some() && !j.explicit_parens => j,
        r => return Ok(cross(left, Some(r))),
    };
    // The joins on the way to the leftmost place are taken apart and put together again.
    let mut way = vec![root];
    loop {
        if way.len() > p.options.max_depth {
            p.append_error(too_deep(p.options.max_depth));
            return Err(Abort);
        }
        let Some(at) = way.last_mut() else { break };
        if at.tp == JoinType::RightJoin && at.explicit_parens {
            let x = &mut **at;
            std::mem::swap(&mut x.left, &mut x.right);
            x.tp = JoinType::LeftJoin;
        }
        match at.left.take() {
            Some(ResultSet::Join(j)) if j.right.is_some() => way.push(j),
            old => {
                at.left = old;
                break;
            }
        }
    }
    let Some(mut out) = way.pop() else {
        return Ok(cross(left, None));
    };
    let old = out.left.take();
    out.left = Some(ResultSet::Join(cross(left, old)));
    while let Some(mut j) = way.pop() {
        j.left = Some(ResultSet::Join(out));
        out = j;
    }
    Ok(out)
}

pub(crate) fn table_refs(r: ResultSet) -> P<Join> {
    match r {
        ResultSet::Join(j) => j,
        r => P::new(Join {
            left: Some(r),
            ..Default::default()
        }),
    }
}

/// LIKE or WHERE of SHOW.
pub(crate) fn show_filter<'a>(p: &mut Run<'a>, i: usize, mut s: P<ShowStmt>) -> Action<'a> {
    match p.get_opt::<Expr>(i)? {
        Some(Expr::PatternLikeOrIlike(x)) if x.expr.is_none() => s.pattern = Some(x),
        x => s.where_ = x,
    }
    Ok(Val::Stmt(Stmt::from(s)))
}

/// The values of ENUM and SET.
pub(crate) fn elements<'a>(p: &mut Run<'a>, b: usize, mut tp: FieldType) -> Action<'a> {
    let values = p.get::<Vec<TextString>>(b + 2)?;
    let opt = p.get::<P<OptBinary>>(b + 4)?;
    let (mut longest, mut sum) = (-1, values.len() as i64 - 1);
    for v in values {
        let s = v.value.as_bytes();
        let n = s.iter().rposition(|&c| c != b' ').map_or(0, |n| n + 1);
        longest = longest.max(n as i64);
        sum += n as i64;
        let s = if n == s.len() {
            v.value
        } else {
            Str::new_from(&s[..n])
        };
        tp.push_elem(s, v.is_binary_literal);
    }
    tp.finish_elems();
    tp.set_flen(if tp.get_type() == mysql::TYPE_ENUM {
        longest
    } else {
        sum
    });
    tp.set_charset(&opt.charset);
    if opt.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(P::new(tp)))
}

/// A SELECT with fields and nothing else.
pub(crate) fn select_stmt(fields: P<FieldList>, kind: SelectStmtKind) -> SelectStmt {
    SelectStmt {
        select_stmt_opts: None,
        distinct: false,
        from: None,
        where_: None,
        fields,
        group_by: None,
        having: None,
        window_specs: Vec::new(),
        order_by: None,
        limit: None,
        lock_info: None,
        table_hints: Vec::new(),
        is_in_braces: false,
        with_before_braces: false,
        query_block_offset: 0,
        select_into_opt: None,
        after_set_operator: None,
        kind,
        lists: Vec::new(),
        with: None,
        as_view_schema: false,
        text: Text::default(),
    }
}

/// The last field without a name ends where the next clause begins.
pub(crate) fn last_field_text(
    p: &mut Run<'_>,
    s: &mut SelectStmt,
    end: i64,
) -> Result<(), Missing> {
    if let Some(f) = s.fields.fields.last_mut()
        && f.expr.is_some()
        && f.as_name.is_empty()
    {
        f.text = p.text_of(p.src_at(f.offset, end)?);
    }
    Ok(())
}

/// A query in parentheses. Parentheses around parentheses are left out.
pub(crate) fn subquery<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut query = match p.take(b + 1) {
        Val::SelectStmt(s) => ResultSet::Select(s),
        Val::Stmt(Stmt::Select(s)) => ResultSet::Select(s),
        Val::Stmt(Stmt::SetOpr(s)) => ResultSet::SetOpr(s),
        Val::Expr(Expr::Subquery(s)) => s.into_inner().query,
        Val::SubqueryExpr(s) => s.into_inner().query,
        _ => return Err(Missing.into()),
    };
    while let ResultSet::Subquery(s) = query {
        query = s.into_inner().query;
    }
    if let ResultSet::Select(s) = &mut query {
        p.set_last_select_field_text(s, p.end_offset(b + 2))?;
    }
    let text = p.text_of(p.src_at(p.start_offset(b + 1), p.start_offset(b + 2))?);
    match &mut query {
        ResultSet::Select(s) => s.text = text,
        ResultSet::SetOpr(s) => s.text = text,
        _ => {}
    }
    Ok(Val::Expr(Expr::from(P::new(SubqueryExpr {
        query,
        evaluated: false,
        correlated: false,
        multi_rows: false,
        exists: false,
        pos: 0,
    }))))
}

/// The SELECT before a UNION ends at the UNION.
pub(crate) fn end_last_select(
    p: &mut Run<'_>,
    i: usize,
    list: &mut [SetOprNode],
) -> Result<(), Missing> {
    if let Some(SetOprNode::Select(s)) = list.last_mut()
        && !s.is_in_braces
    {
        p.set_last_select_field_text(s, p.end_offset(i))?;
    }
    Ok(())
}

pub(crate) fn set_operation(
    selects: Vec<SetOprNode>,
    order_by: Option<P<OrderByClause>>,
    limit: Option<P<Limit>>,
) -> Stmt {
    Stmt::from(P::new(SetOprStmt {
        is_in_braces: false,
        select_list: P::new(SetOprSelectList {
            selects,
            ..Default::default()
        }),
        order_by,
        limit,
        with: None,
        text: Text::default(),
    }))
}

/// A query in parentheses as a part of a UNION. Its own ORDER BY and LIMIT stay with it.
pub(crate) fn operand(q: P<SubqueryExpr>, with: bool) -> SetOprNode {
    let list = match q.into_inner().query {
        ResultSet::Select(s) => SetOprSelectList {
            with: if with { s.with.clone() } else { None },
            selects: vec![SetOprNode::Select(s)],
            ..Default::default()
        },
        ResultSet::SetOpr(s) => {
            let s = s.into_inner();
            SetOprSelectList {
                with: s.with,
                selects: s.select_list.into_inner().selects,
                limit: s.limit,
                order_by: s.order_by,
                after_set_operator: None,
            }
        }
        _ => SetOprSelectList::default(),
    };
    SetOprNode::from(P::new(list))
}

/// `a UNION (b)`: the list with b added.
pub(crate) fn with_last_subquery(p: &mut Run<'_>, b: usize) -> Result<Vec<SetOprNode>, Missing> {
    let mut selects = p.get::<Vec<SetOprNode>>(b)?;
    end_last_select(p, b + 1, &mut selects)?;
    let mut last = operand(p.get(b + 2)?, true);
    if let SetOprNode::SetOprSelectList(l) = &mut last {
        l.after_set_operator = p.get(b + 1)?;
    }
    selects.push(last);
    Ok(selects)
}

/// For rules whose value is that of their first symbol. It is not called for them.
pub(crate) fn pass<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b))
}

pub(crate) fn nothing<'a>(_: &mut Run<'a>, _: usize) -> Action<'a> {
    Ok(Val::None)
}

/// A field of a query with its text, which goes up to the next token.
pub(crate) fn select_field(p: &mut Run<'_>, i: usize) -> Result<SelectField, Missing> {
    let mut f = p.get::<P<SelectField>>(i)?.into_inner();
    f.offset = p.start_offset(i);
    if f.expr.is_some() {
        let src = p.src_at(f.offset, p.look as i64)?.trim();
        f.text = p.text_of(src);
    }
    Ok(f)
}

/// LIKE ... ESCAPE with a number in hexadecimal or binary digits.
pub(crate) fn escape_of<'a>(p: &mut Run<'a>, at: usize) -> Action<'a> {
    let escape = Str::from(p.get::<Value>(at)?.to_bytes());
    Ok(Val::LikeEscapeSpec(P::new(LikeEscapeSpec {
        escape,
        explicit: true,
    })))
}
