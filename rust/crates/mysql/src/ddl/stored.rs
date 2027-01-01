//! Expressions that definitions have: of generated columns, defaults, checks and indexes. They are
//! stored as the text that `print` makes, and read again when a statement needs them.

use super::print::{Printer, is_condition};
use crate::bind::bare;
use crate::describe::quote_name;
use crate::error::{error, unsupported};
use crate::functions;
use fundb_engine::Result;
use fundb_parser::{ColumnName, Expr as Ast, NodeRef, Op, Parser, SelectStmt, Stmt, Value, deep};
use fundb_store::catalog::Column;

/// What an expression is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Of {
    Check,
    Generated,
    Default,
    Index,
}

/// The text of an expression in which columns have the names of `columns`.
pub fn text_of(e: &Ast, columns: &[Column]) -> Result<String> {
    let name = |n: &ColumnName| {
        let n = n.name.o().as_str();
        let c = columns.iter().find(|c| c.name.eq_ignore_ascii_case(&n));
        quote_name(c.map_or(&*n, |c| &c.name))
    };
    let mut p = Printer {
        name: &name,
        marker: &|_| None,
        out: String::new(),
    };
    p.expr(e)?;
    Ok(p.out)
}

/// The expression of a stored text.
pub fn parsed(text: &str) -> Result<Ast> {
    let bad = || unsupported(format!("the expression {text} of a definition"));
    let sql = format!("SELECT {text}");
    let Ok(Stmt::Select(s)) = Parser::new().parse_one(sql.as_bytes()) else {
        return Err(bad());
    };
    let SelectStmt { fields, .. } = s.into_inner();
    let first = fields.into_inner().fields.into_iter().next();
    first.and_then(|f| f.expr).ok_or_else(bad)
}

fn walk(n: NodeRef, f: &mut dyn FnMut(NodeRef)) {
    f(n);
    n.children(&mut |c| deep(|| walk(c, f)));
}

/// The names of the columns that an expression reads, each once.
pub fn columns_in(e: &Ast) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    walk(e.into(), &mut |n| {
        if let NodeRef::ColumnName(c) = n {
            let name = c.name.o().as_str();
            if !out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
                out.push(name.into_owned());
            }
        }
    });
    out
}

/// The same for a stored text.
pub fn columns_of(text: &str) -> Vec<String> {
    parsed(text).map_or(vec![], |e| columns_in(&e))
}

pub fn uses(text: &str, column: &str) -> bool {
    columns_of(text)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(column))
}

/// Functions whose result does not depend on their arguments only. DEFAULT can use most of them.
const UNSTABLE: [&str; 17] = [
    "now",
    "curdate",
    "curtime",
    "unix_timestamp",
    "utc_date",
    "utc_time",
    "utc_timestamp",
    "connection_id",
    "current_user",
    "user",
    "rand",
    "uuid",
    "uuid_v4",
    "uuid_v7",
    "uuid_short",
    "database",
    "current_role",
];
const NEVER: [&str; 15] = [
    "version",
    "found_rows",
    "row_count",
    "last_insert_id",
    "sleep",
    "get_lock",
    "is_free_lock",
    "is_used_lock",
    "release_lock",
    "release_all_locks",
    "load_file",
    "benchmark",
    "values",
    "source_pos_wait",
    "master_pos_wait",
];
/// Nor can these be in the values of generated columns and indexes.
const NOT_GENERATED: [&str; 3] = ["sysdate", "random_bytes", "statement_digest"];
const OTHER_NAMES: [(&str, &str); 8] = [
    ("current_timestamp", "now"),
    ("localtime", "now"),
    ("localtimestamp", "now"),
    ("current_date", "curdate"),
    ("current_time", "curtime"),
    ("session_user", "user"),
    ("system_user", "user"),
    ("schema", "database"),
];

/// Checks that an expression has only what is allowed in it. `name` is what it belongs to.
pub fn check(of: Of, name: &str, e: &Ast) -> Result<()> {
    let (mut variable, mut query, mut function) = (false, false, String::new());
    let mut misplaced = None;
    walk(e.into(), &mut |n| match n {
        NodeRef::VariableExpr(_) => variable = true,
        NodeRef::SubqueryExpr(_) | NodeRef::ExistsSubqueryExpr(_) => query = true,
        NodeRef::ValuesExpr(_) if function.is_empty() => function = "values".into(),
        NodeRef::AggregateFuncExpr(_) => {
            misplaced.get_or_insert_with(|| error(1111, "Invalid use of group function"));
        }
        NodeRef::WindowFuncExpr(w) => {
            let name = w.name.as_str().to_lowercase();
            let text = format!("You cannot use the window function '{name}' in this context.'");
            misplaced.get_or_insert_with(|| error(3593, text));
        }
        NodeRef::FuncCallExpr(f) => {
            let name = f.fn_name.l().as_str();
            let name = OTHER_NAMES
                .iter()
                .find(|n| n.0 == name)
                .map_or(&*name, |n| n.1);
            let stored = of == Of::Generated || of == Of::Index;
            if name == "name_const" {
                query = true;
            } else if !function.is_empty() || name.starts_with('\'') {
            } else if NEVER.contains(&name)
                || of != Of::Default && UNSTABLE.contains(&name)
                || stored && NOT_GENERATED.contains(&name)
            {
                function = if name == "version" {
                    "version()".into()
                } else {
                    name.into()
                };
            } else if !f.schema.is_empty() || !functions::is_known(name) && !is_special(name) {
                function = quote_name(&f.fn_name.o().as_str());
            }
        }
        _ => {}
    });
    if let Some(e) = misplaced {
        return Err(e);
    }
    let (what, numbers) = match of {
        Of::Check => ("An expression of a check constraint", (3814, 3815)),
        Of::Generated => ("Expression of generated column", (3763, 3102)),
        Of::Default => ("Default value expression of column", (3770, 3769)),
        Of::Index => ("Expression of functional index", (3758, 3758)),
    };
    let what = format!("{what} '{name}'");
    let a = if of == Of::Check { "" } else { " a" };
    if variable && of == Of::Check {
        return Err(error(
            3816,
            format!("{what} cannot refer to a user or system variable."),
        ));
    } else if variable {
        let text = format!(
            "Default value expression of column '{name}' cannot refer user or system variables."
        );
        return Err(error(3772, text));
    } else if query || !function.is_empty() && of == Of::Index {
        return Err(error(
            numbers.1,
            format!("{what} contains{a} disallowed function."),
        ));
    } else if !function.is_empty() {
        let text = format!("{what} contains{a} disallowed function: {function}.");
        return Err(error(numbers.0, text));
    }
    Ok(())
}

/// Functions that the parser gives other names, or that have a form of their own.
fn is_special(name: &str) -> bool {
    UNSTABLE.contains(&name)
        || NOT_GENERATED.contains(&name)
        || matches!(
            name,
            "char_func"
                | "json_memberof"
                | "date_add"
                | "date_sub"
                | "adddate"
                | "subdate"
                | "timestampadd"
                | "timestampdiff"
                | "extract"
                | "trim"
                | "convert"
                | "position"
                | "get_format"
                | "weight_string"
                | "default"
                | "interval"
                | "regexp_like"
        )
}

/// Checks that the condition of a constraint is one.
pub fn check_condition(name: &str, e: &Ast) -> Result<()> {
    let plain = match bare(e) {
        Ast::ColumnName(_) | Ast::Value(_) => !is_condition(e),
        Ast::BinaryOperation(_) => !is_condition(e),
        _ => false,
    };
    if plain {
        let text =
            format!("An expression of non-boolean type specified to a check constraint '{name}'.");
        return Err(error(3812, text));
    }
    Ok(())
}

/// The constant that an expression is, for what has to be one.
pub fn is_literal(e: &Ast) -> bool {
    match e {
        Ast::Value(_) => true,
        Ast::UnaryOperation(x) => {
            matches!(x.op, Op::Minus | Op::Plus)
                && matches!(&x.v, Ast::Value(v) if *v.value() != Value::Null)
        }
        Ast::FuncCall(f) => f.fn_name.l().as_str().ends_with("literal"),
        _ => false,
    }
}
