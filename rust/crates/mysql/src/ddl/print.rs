//! Expressions as MySQL writes them in the definitions that it shows: with parentheses around every
//! operator, the usual names of functions, and conditions in place of numbers.

use super::spell::Around;
use crate::bind::{bare, restored, time_of};
use crate::clause::marked;
use crate::describe::quote_name;
use crate::error::unsupported;
use crate::functions::{Otherwise, clauses};
use crate::origins::Origins;
use fundb_engine::Result;
use fundb_parser::{
    ColumnName, Expr as Ast, FieldType, FuncCallExpr, Op, PatternInExpr, Value, ValueExpr, deep,
    mysql,
};
use fundb_store::Kind;

/// Functions that MySQL calls by another name.
const NAMES: [(&str, &str); 21] = [
    ("ucase", "upper"),
    ("lcase", "lower"),
    ("substring", "substr"),
    ("mid", "substr"),
    ("octet_length", "length"),
    ("character_length", "char_length"),
    ("day", "dayofmonth"),
    ("power", "pow"),
    ("ceil", "ceiling"),
    ("atan2", "atan"),
    ("sha1", "sha"),
    ("current_timestamp", "now"),
    ("localtime", "now"),
    ("localtimestamp", "now"),
    ("current_date", "curdate"),
    ("current_time", "curtime"),
    ("session_user", "user"),
    ("system_user", "user"),
    ("schema", "database"),
    ("position", "locate"),
    ("char_func", "char"),
];

/// Functions whose value is a condition.
const CONDITIONS: [&str; 9] = [
    "json_contains",
    "json_contains_path",
    "json_memberof",
    "json_overlaps",
    "json_schema_valid",
    "json_valid",
    "is_uuid",
    "regexp_like",
    "isnull",
];

/// Whether the value of an expression can only be true, false or NULL.
pub fn is_condition(e: &Ast) -> bool {
    match bare(e) {
        Ast::BinaryOperation(x) => {
            negated(x.op).is_some() || matches!(x.op, Op::NullEQ) || is_logic(x.op)
        }
        Ast::UnaryOperation(x) => matches!(x.op, Op::Not | Op::Not2),
        Ast::Between(_)
        | Ast::IsNull(_)
        | Ast::IsTruth(_)
        | Ast::PatternIn(_)
        | Ast::PatternLikeOrIlike(_)
        | Ast::PatternRegexp(_)
        | Ast::ExistsSubquery(_)
        | Ast::CompareSubquery(_) => true,
        Ast::Value(v) => matches!(v.value(), Value::Bool(_)),
        Ast::FuncCall(f) => {
            let name = f.fn_name.l().as_str();
            CONDITIONS.contains(&&*name)
                || name.starts_with("st_") && name != "st_srid" && is_relation(&name)
        }
        _ => false,
    }
}

fn is_relation(name: &str) -> bool {
    [
        "contains",
        "crosses",
        "disjoint",
        "equals",
        "intersects",
        "overlaps",
        "touches",
        "within",
        "isvalid",
        "issimple",
        "isempty",
        "isclosed",
    ]
    .contains(&&name[3..])
}

fn is_logic(op: Op) -> bool {
    matches!(op, Op::LogicAnd | Op::LogicOr | Op::LogicXor)
}

pub fn negated(op: Op) -> Option<Op> {
    Some(match op {
        Op::EQ => Op::NE,
        Op::NE => Op::EQ,
        Op::LT => Op::GE,
        Op::GE => Op::LT,
        Op::GT => Op::LE,
        Op::LE => Op::GT,
        _ => return None,
    })
}

pub fn sign(op: Op) -> &'static str {
    match op {
        Op::LogicAnd => "and",
        Op::LogicOr => "or",
        Op::LogicXor => "xor",
        Op::LeftShift => "<<",
        Op::RightShift => ">>",
        Op::GE => ">=",
        Op::LE => "<=",
        Op::EQ => "=",
        Op::NE => "<>",
        Op::LT => "<",
        Op::GT => ">",
        Op::Plus => "+",
        Op::Minus => "-",
        Op::And => "&",
        Op::Or => "|",
        Op::Mod => "%",
        Op::Xor => "^",
        Op::Div => "/",
        Op::Mul => "*",
        Op::IntDiv => "DIV",
        Op::NullEQ => "<=>",
        _ => "?",
    }
}

/// A string with the escapes that MySQL uses in definitions.
fn escaped(out: &mut String, s: &str) {
    out.push('\'');
    for c in s.chars() {
        match c {
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{1a}' => out.push_str("\\Z"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
}

/// `plain` strings do not tell their character set.
fn literal(out: &mut String, v: &ValueExpr, plain: bool) {
    use std::fmt::Write;
    let _ = match v.value() {
        Value::Null => out.write_str("NULL"),
        Value::Bool(b) => write!(out, "{b}"),
        Value::Int(n) => write!(out, "{n}"),
        Value::Uint(n) => write!(out, "{n}"),
        // 1e+00 is shown as 1e0
        Value::Float(_) => {
            let text = restored(&Ast::Value(v.clone()));
            let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
            write!(out, "{digits}e{}", power.parse::<i32>().unwrap_or(0))
        }
        Value::Decimal(d) => out.write_str(d),
        Value::Str(s) => {
            let charset = v.field_type().get_charset().as_str().into_owned();
            let charset = match &charset[..] {
                "" => "utf8mb4",
                "utf8" => "utf8mb3",
                c => c,
            };
            match std::str::from_utf8(s.as_bytes()) {
                Ok(s) => {
                    if !plain || v.field_type().has_flag(mysql::UNDER_SCORE_CHARSET_FLAG) {
                        let _ = write!(out, "_{charset}");
                    }
                    escaped(out, s);
                    Ok(())
                }
                Err(_) => hex(out, s.as_bytes()),
            }
        }
        Value::Hex(b) | Value::Bit(b) if plain => {
            let _ = out.write_str("0x");
            b.iter().try_for_each(|b| write!(out, "{b:02x}"))
        }
        Value::Hex(b) | Value::Bit(b) => hex(out, b),
    };
}

/// A literal that is no longer in the syntax tree.
pub fn constant(v: &fundb_store::Value) -> Option<String> {
    let mut out = String::new();
    match v.kind {
        Kind::Int | Kind::Uint | Kind::Decimal => out = crate::describe::text_of(v),
        Kind::String => {
            out.push_str("_utf8mb4");
            escaped(&mut out, std::str::from_utf8(v.s).ok()?);
        }
        _ => return None,
    }
    Some(out)
}

fn hex(out: &mut String, b: &[u8]) -> std::fmt::Result {
    use std::fmt::Write;
    out.push_str("0x");
    b.iter().try_for_each(|b| write!(out, "{b:02X}"))
}

/// The type behind AS of a CAST.
fn cast_type(t: &FieldType) -> String {
    let (length, scale) = (t.get_flen(), t.get_decimal());
    let with = |name: &str, n: i64| match n > 0 {
        true => format!("{name}({n})"),
        false => name.to_string(),
    };
    let charset = t.get_charset().as_str().into_owned();
    let name = match t.get_type() {
        mysql::TYPE_VAR_STRING | mysql::TYPE_STRING => {
            let charset = match &charset[..] {
                "" => "utf8mb4",
                "utf8" => "utf8mb3",
                c => c,
            };
            let name = if length >= 0 {
                format!("char({length})")
            } else {
                "char".into()
            };
            format!("{name} charset {charset}")
        }
        mysql::TYPE_DATETIME => with("datetime", scale),
        mysql::TYPE_DURATION => with("time", scale),
        mysql::TYPE_NEW_DECIMAL => {
            format!(
                "decimal({},{})",
                if length > 0 { length } else { 10 },
                scale.max(0)
            )
        }
        mysql::TYPE_LONGLONG if t.has_flag(mysql::UNSIGNED_FLAG) => "unsigned".into(),
        mysql::TYPE_LONGLONG => "signed".into(),
        mysql::TYPE_DATE => "date".into(),
        mysql::TYPE_JSON => "json".into(),
        mysql::TYPE_DOUBLE => "double".into(),
        mysql::TYPE_FLOAT => "float".into(),
        mysql::TYPE_YEAR => "year".into(),
        mysql::TYPE_GEOMETRY => format!("{:?}", t.get_geometry_type()).to_lowercase(),
        _ => with("vector", length),
    };
    if t.is_array() { name + " array" } else { name }
}

/// Writes expressions. `name` tells how a column is called.
pub struct Printer<'n> {
    pub name: &'n dyn Fn(&ColumnName) -> String,
    /// The literal at the place of a parameter, if it is known.
    pub marker: &'n dyn Fn(u32) -> Option<String>,
    pub out: String,
    /// What the names in the query of a view are, and the database of tables without one.
    pub view: Option<&'n Origins>,
    pub schema: &'n str,
    pub around: Around,
    /// The next expression is a condition for which FALSE and NULL are the same.
    pub wanted: bool,
}

impl<'n> Printer<'n> {
    pub fn new(
        name: &'n dyn Fn(&ColumnName) -> String,
        marker: &'n dyn Fn(u32) -> Option<String>,
    ) -> Self {
        Printer {
            name,
            marker,
            out: String::new(),
            view: None,
            schema: "",
            around: Around::default(),
            wanted: false,
        }
    }

    fn column(&mut self, c: &ColumnName, pos: u32) -> Result<()> {
        match self.view {
            Some(v) => self.column_of_view(v, pos, &c.name.o().as_str()),
            None => {
                let name = (self.name)(c);
                self.put(&name);
                Ok(())
            }
        }
    }

    pub fn put(&mut self, text: &str) {
        self.out.push_str(text);
    }

    /// Writes expressions with something between them.
    pub fn list<'e>(
        &mut self,
        list: impl IntoIterator<Item = &'e Ast>,
        between: &str,
    ) -> Result<()> {
        for (i, e) in list.into_iter().enumerate() {
            if i > 0 {
                self.put(between);
            }
            self.expr(e)?;
        }
        Ok(())
    }

    /// (left operator right)
    fn pair(&mut self, l: &Ast, op: &str, r: &Ast) -> Result<()> {
        if let (Ast::Row(l), Ast::Row(r), "=") = (bare(l), bare(r), op)
            && l.values.len() == r.values.len()
        {
            for (i, (l, r)) in l.values.iter().zip(&r.values).enumerate() {
                self.put(if i > 0 { " and " } else { "(" });
                self.pair(l, op, r)?;
            }
            self.put(")");
            return Ok(());
        }
        self.put("(");
        self.expr(l)?;
        self.put(&format!(" {op} "));
        self.expr(r)?;
        self.put(")");
        Ok(())
    }

    /// An operand of AND and the like, for which a number is a comparison with 0.
    pub fn truth(&mut self, e: &Ast, not: bool) -> Result<()> {
        if not {
            return self.not(e);
        }
        if is_condition(e) {
            return self.expr(e);
        }
        self.put("(0 <> ");
        self.expr(e)?;
        self.put(")");
        Ok(())
    }

    /// The negation of a condition, without NOT where there is another way to say it.
    fn not(&mut self, e: &Ast) -> Result<()> {
        let (e, wanted) = (bare(e), std::mem::take(&mut self.wanted));
        match e {
            Ast::BinaryOperation(x) => match x.op {
                Op::LogicAnd => return self.logic(e, Op::LogicAnd, true, wanted),
                Op::LogicOr => return self.logic(e, Op::LogicOr, true, wanted),
                Op::LogicXor => {
                    self.put("(");
                    self.truth(&x.l, true)?;
                    self.put(" xor ");
                    self.truth(&x.r, false)?;
                    self.put(")");
                    return Ok(());
                }
                op => {
                    if let Some(op) = negated(op) {
                        return self.pair(&x.l, sign(op), &x.r);
                    }
                }
            },
            Ast::UnaryOperation(x) if matches!(x.op, Op::Not | Op::Not2) => {
                self.wanted = wanted;
                return self.truth(&x.v, false);
            }
            Ast::IsNull(x) => return self.is(&x.expr, "null", !x.not),
            Ast::IsTruth(x) => {
                let what = if x.true_ != 0 { "true" } else { "false" };
                return self.is(e, what, !x.not);
            }
            Ast::Between(x) => return self.between([&x.expr, &x.left, &x.right], !x.not),
            Ast::PatternIn(x) if x.sel.is_none() && x.list.len() > 1 => {
                return self.among(&x.expr, &x.list, !x.not);
            }
            Ast::PatternIn(x) if x.sel.is_some() => {
                return self.among_rows(x, !x.not, wanted);
            }
            Ast::CompareSubquery(x) if negated(x.op).is_some() => {
                return self.compared(x, true, wanted);
            }
            Ast::ExistsSubquery(x) if x.not => return self.exists(&x.sel),
            Ast::ExistsSubquery(_) => {
                self.put("(not ");
                self.expr(e)?;
                self.put(")");
                return Ok(());
            }
            _ => {}
        }
        if !is_condition(e) {
            self.put("(0 = ");
            self.expr(e)?;
            self.put(")");
            return Ok(());
        }
        self.put("(not(");
        self.expr(e)?;
        self.put("))");
        Ok(())
    }

    /// AND and OR of any number of conditions.
    fn logic(&mut self, e: &Ast, op: Op, not: bool, wanted: bool) -> Result<()> {
        fn flat<'e>(e: &'e Ast, op: Op, out: &mut Vec<&'e Ast>) {
            match bare(e) {
                Ast::BinaryOperation(x) if x.op == op => {
                    deep(|| flat(&x.l, op, out));
                    deep(|| flat(&x.r, op, out));
                }
                e => out.push(e),
            }
        }
        let mut list = vec![];
        flat(e, op, &mut list);
        let word = if (op == Op::LogicAnd) != not {
            " and "
        } else {
            " or "
        };
        self.put("(");
        for (i, e) in list.into_iter().enumerate() {
            if i > 0 {
                self.put(word);
            }
            self.wanted = wanted;
            self.truth(e, not)?;
        }
        self.put(")");
        Ok(())
    }

    /// expression IS [NOT] what. `e` of TRUE and FALSE is the whole condition.
    fn is(&mut self, e: &Ast, what: &str, not: bool) -> Result<()> {
        self.put("(");
        match e {
            Ast::IsTruth(x) if what != "null" => self.truth(&x.expr, false)?,
            e => self.expr(e)?,
        }
        self.put(if not { " is not " } else { " is " });
        self.put(what);
        self.put(")");
        Ok(())
    }

    fn between(&mut self, [e, low, high]: [&Ast; 3], not: bool) -> Result<()> {
        self.put("(");
        self.expr(e)?;
        self.put(if not { " not between " } else { " between " });
        self.list([low, high], " and ")?;
        self.put(")");
        Ok(())
    }

    fn among(&mut self, e: &Ast, list: &[Ast], not: bool) -> Result<()> {
        if let [one] = list
            && !matches!(bare(one), Ast::Row(_))
        {
            return self.pair(e, if not { "<>" } else { "=" }, one);
        }
        self.put("(");
        self.expr(e)?;
        self.put(if not { " not in (" } else { " in (" });
        self.list(list, ",")?;
        self.put("))");
        Ok(())
    }

    /// IN with a query.
    fn among_rows(&mut self, x: &PatternInExpr, not: bool, wanted: bool) -> Result<()> {
        let Some(q) = &x.sel else {
            return Err(unsupported("IN without a query"));
        };
        self.is_in(&x.expr, q, not, wanted)
    }

    pub fn is_in(&mut self, e: &Ast, query: &Ast, not: bool, wanted: bool) -> Result<()> {
        self.expr(e)?;
        self.put(if not && !wanted { " not in " } else { " in " });
        self.expr(query)?;
        self.put(if not && wanted { " is false" } else { "" });
        Ok(())
    }

    pub fn expr(&mut self, e: &Ast) -> Result<()> {
        deep(|| self.write(e))
    }

    fn write(&mut self, e: &Ast) -> Result<()> {
        let wanted = std::mem::take(&mut self.wanted);
        match e {
            Ast::Parentheses(x) => {
                self.wanted = wanted;
                self.expr(&x.expr)?;
            }
            Ast::Value(v) => literal(&mut self.out, v, self.view.is_some()),
            Ast::ParamMarker(x) => match (self.marker)(x.offset) {
                Some(text) => self.put(&text),
                None => return Err(unsupported("parameters at this place")),
            },
            Ast::ColumnName(c) => self.column(&c.name, c.pos)?,
            Ast::BinaryOperation(x) => match x.op {
                Op::LogicAnd | Op::LogicOr => self.logic(e, x.op, false, wanted)?,
                Op::LogicXor => {
                    self.put("(");
                    self.truth(&x.l, false)?;
                    self.put(" xor ");
                    self.truth(&x.r, false)?;
                    self.put(")");
                }
                op => self.pair(&x.l, sign(op), &x.r)?,
            },
            Ast::UnaryOperation(x) => match x.op {
                Op::Not | Op::Not2 => {
                    self.wanted = wanted;
                    self.not(&x.v)?;
                }
                Op::Plus => self.expr(&x.v)?,
                op => {
                    self.put(if op == Op::BitNeg { "~" } else { "-" });
                    // An operator in parentheses of its own has two pairs of them.
                    self.put("(");
                    self.expr(&x.v)?;
                    self.put(")");
                }
            },
            Ast::Between(x) => self.between([&x.expr, &x.left, &x.right], x.not)?,
            Ast::IsNull(x) => self.is(&x.expr, "null", x.not)?,
            Ast::IsTruth(x) => {
                let what = if x.true_ != 0 { "true" } else { "false" };
                self.is(e, what, x.not)?;
            }
            Ast::PatternIn(x) if x.sel.is_none() => self.among(&x.expr, &x.list, x.not)?,
            Ast::PatternLikeOrIlike(x) => {
                let (Some(of), true) = (&x.expr, x.is_like) else {
                    return Err(unsupported("this form of LIKE"));
                };
                self.put(if x.not { "(not((" } else { "(" });
                self.expr(of)?;
                self.put(" like ");
                self.expr(&x.pattern)?;
                if x.escape_explicit {
                    self.put(match self.view {
                        Some(_) => " escape ",
                        None => " escape _utf8mb4",
                    });
                    escaped(&mut self.out, &char::from(x.escape).to_string());
                }
                self.put(if x.not { ")))" } else { ")" });
            }
            Ast::PatternRegexp(x) => {
                self.put(if x.not { "(not(" } else { "" });
                self.put("regexp_like(");
                self.list([&x.expr, &x.pattern], ",")?;
                self.put(if x.not { ")))" } else { ")" });
            }
            Ast::Case(x) => {
                self.put("(case ");
                if let Some(v) = &x.value {
                    self.expr(v)?;
                    self.put(" ");
                }
                for w in &x.when_clauses {
                    self.put("when ");
                    self.expr(&w.expr)?;
                    self.put(" then ");
                    self.expr(&w.result)?;
                    self.put(" ");
                }
                if let Some(e) = &x.else_clause {
                    self.put("else ");
                    self.expr(e)?;
                    self.put(" ");
                }
                self.put("end)");
            }
            Ast::Row(x) => {
                self.put("(");
                self.list(&x.values, ",")?;
                self.put(")");
            }
            Ast::SetCollation(x) => {
                self.put("(");
                self.expr(&x.expr)?;
                self.put(&format!(" collate {})", x.collate.as_str().to_lowercase()));
            }
            Ast::FuncCast(x) => {
                let Some(t) = &x.tp else {
                    return Err(unsupported("this CAST"));
                };
                self.put("cast(");
                self.expr(&x.expr)?;
                let binary = matches!(
                    x.function_type,
                    fundb_parser::CastFunctionType::BinaryOperator
                );
                let to = if binary {
                    "char charset binary".into()
                } else {
                    cast_type(t)
                };
                self.put(&format!(" as {to})"));
            }
            Ast::Default(x) => {
                let Some(n) = &x.name else {
                    return Err(unsupported("DEFAULT in an expression"));
                };
                self.put("default(");
                self.column(n, x.pos)?;
                self.put(")");
            }
            Ast::FuncCall(f) => self.call(f)?,
            Ast::AggregateFunc(x) => self.aggregate(x)?,
            Ast::WindowFunc(x) => self.window_function(x)?,
            Ast::Subquery(x) => self.subquery(x)?,
            Ast::ExistsSubquery(x) => {
                self.put(if x.not { "(not " } else { "" });
                self.exists(&x.sel)?;
                self.put(if x.not { ")" } else { "" });
            }
            Ast::CompareSubquery(x) => self.compared(x, false, wanted)?,
            Ast::PatternIn(x) => self.among_rows(x, x.not, wanted)?,
            Ast::Position(x) => self.put(&x.n.to_string()),
            Ast::TimeUnit(_) | Ast::TrimDirection(_) => {
                let text = restored(e).to_lowercase();
                self.put(&text);
            }
            _ => return Err(unsupported("this expression in a definition")),
        }
        Ok(())
    }

    fn call(&mut self, f: &FuncCallExpr) -> Result<()> {
        let name = f.fn_name.l().as_str();
        let args = &f.args[..];
        match (&*name, args) {
            (n, [v]) if n.ends_with("literal") && n.starts_with('\'') => {
                let what = match n {
                    "'tidb`.(dateliteral" => "DATE",
                    "'tidb`.(timeliteral" => "TIME",
                    _ => "TIMESTAMP",
                };
                let Ast::Value(v) = v else {
                    return Err(unsupported("this literal"));
                };
                self.put(what);
                let text = v.get_string();
                let mut shown = vec![];
                match time_of(n.trim_start_matches("'tidb`.("), text).1 {
                    Some(v) => v.write_text(&mut shown),
                    None => shown.extend_from_slice(text),
                }
                escaped(&mut self.out, &String::from_utf8_lossy(&shown));
            }
            ("date_add" | "adddate" | "date_sub" | "subdate" | "timestampadd", _)
                if args.len() > 1 =>
            {
                let (of, n, unit) = match args {
                    [unit, n, of] if name == "timestampadd" => (of, n, Some(unit)),
                    [of, n, rest @ ..] => (of, n, rest.first()),
                    _ => return Err(unsupported("this form of a function")),
                };
                let sign = if name.contains("sub") { "-" } else { "+" };
                self.put("(");
                self.expr(of)?;
                self.put(&format!(" {sign} interval "));
                self.expr(n)?;
                match unit {
                    Some(u) => {
                        self.put(" ");
                        self.expr(u)?;
                    }
                    None => self.put(" day"),
                }
                self.put(")");
            }
            ("extract", [unit, of]) => {
                self.put("extract(");
                self.list([unit, of], " from ")?;
                self.put(")");
            }
            ("timestampdiff", [unit, from, to]) => {
                let unit = restored(unit).to_uppercase();
                self.put(&format!("timestampdiff({unit},"));
                self.list([from, to], ",")?;
                self.put(")");
            }
            ("get_format", [what, how]) => {
                self.put(&format!("get_format({}, ", restored(what).to_uppercase()));
                self.expr(how)?;
                self.put(")");
            }
            ("trim", [of, rest @ ..]) => {
                self.put("trim(");
                if let Some(d @ Ast::TrimDirection(_)) = rest.get(1) {
                    self.expr(d)?;
                    self.put(" ");
                }
                if let Some(what) = rest.first() {
                    if !matches!(what, Ast::Value(v) if *v.value() == Value::Null) {
                        self.expr(what)?;
                        self.put(" ");
                    }
                    self.put("from ");
                }
                self.expr(of)?;
                self.put(")");
            }
            ("json_value", [of, path, rest @ ..]) => {
                let c = clauses(rest.first().and_then(marked).unwrap_or(""))?;
                self.put("json_value(");
                self.list([of, path], ",")?;
                let to = c.to.map_or("char(512)".into(), |t| cast_type(&t));
                self.put(&format!(
                    " returning {}",
                    to.replace(" charset utf8mb4", "")
                ));
                for (o, word) in [(&c.empty, "empty"), (&c.wrong, "error")] {
                    match o {
                        Otherwise::Unsaid => continue,
                        Otherwise::Null => self.put(" null"),
                        Otherwise::Error => self.put(" error"),
                        Otherwise::Default(e) => {
                            self.put(" default ");
                            self.expr(e)?;
                        }
                    }
                    self.put(&format!(" on {word}"));
                }
                self.put(")");
            }
            ("convert", [of, Ast::Value(charset)]) => {
                self.put("convert(");
                self.expr(of)?;
                let to = String::from_utf8_lossy(charset.get_string()).to_lowercase();
                self.put(&format!(" using {to})"));
            }
            ("json_memberof", [a, b]) => {
                self.expr(a)?;
                self.put(" member of (");
                self.expr(b)?;
                self.put(")");
            }
            ("mod", [l, r]) => self.pair(l, "%", r)?,
            ("isnull", [of]) => self.is(of, "null", false)?,
            ("instr", [of, what]) => {
                self.put("locate(");
                self.list([what, of], ",")?;
                self.put(")");
            }
            ("bin" | "oct", [of]) => {
                self.put("conv(");
                self.expr(of)?;
                self.put(if *name == *"bin" { ",10,2)" } else { ",10,8)" });
            }
            ("round" | "week" | "yearweek", [of]) => {
                self.put(&format!("{name}("));
                self.expr(of)?;
                self.put(",0)");
            }
            ("weekofyear", [of]) => {
                self.put("week(");
                self.expr(of)?;
                self.put(",3)");
            }
            ("date" | "time" | "timestamp", [of]) => {
                self.put("cast(");
                self.expr(of)?;
                let to = if name == "timestamp" {
                    "datetime"
                } else {
                    &name
                };
                self.put(&format!(" as {to})"));
            }
            ("datediff", [l, r]) => {
                self.put("(to_days(");
                self.expr(l)?;
                self.put(") - to_days(");
                self.expr(r)?;
                self.put("))");
            }
            _ => {
                let shown = NAMES.iter().find(|n| n.0 == name).map_or(&*name, |n| n.1);
                if !f.schema.is_empty() {
                    let schema = quote_name(&f.schema.o().as_str());
                    self.put(&format!(
                        "{schema}.{}(",
                        quote_name(&f.fn_name.o().as_str())
                    ));
                } else {
                    self.put(shown);
                    self.put("(");
                }
                let null = |e: &Ast| matches!(e, Ast::Value(v) if *v.value() == Value::Null);
                match args {
                    // The last one is the character set.
                    [rest @ .., last] if name == "char_func" => {
                        self.list(rest, ",")?;
                        if let (false, Ast::Value(v)) = (null(last), last) {
                            let to = String::from_utf8_lossy(v.get_string()).to_lowercase();
                            self.put(&format!(" using {to}"));
                        }
                    }
                    args => {
                        self.wanted = name == "if";
                        self.list(args, ",")?;
                    }
                }
                self.put(")");
            }
        }
        Ok(())
    }
}
