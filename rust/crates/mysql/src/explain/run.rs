//! The statements EXPLAIN and ANALYZE.

use super::tree::{Plan, Total};
use super::{Explain, Explained};
use crate::answer::{Answer, Outcome};
use crate::error::{error, syntax};
use crate::fields::of_type;
use crate::front::lock;
use crate::scope::Variables;
use crate::session::{Session, Tools};
use crate::statement::{Planned, Shape, Task};
use crate::stats::Slot;
use crate::types::Type;
use fundb_engine::Result;
use fundb_engine::steps::Measure;
use fundb_parser::{ExplainForStmt, ExplainStmt, Stmt};
use fundb_store::accounts::privilege;
use fundb_store::{Kind, OwnedValue, Value};
use fundb_wire::Columns;
use std::sync::Arc;

/// How a plan is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Listing,
    Tree,
    Json,
    OldJson,
    MariaJson,
}

/// A statement that was planned, and perhaps run, to be explained.
pub struct Traced {
    pub plan: Arc<Planned>,
    pub measures: Vec<Measure>,
    pub total: Total,
}

/// What a statement says about how a plan is shown.
struct Wish<'x> {
    format: &'x str,
    into: &'x str,
    column: &'x str,
    how: Explain,
}

const IMPLICIT: &str = "EXPLAIN INTO does not support implicit FORMAT.";

fn not_yet(what: &str) -> fundb_engine::Error {
    let text = format!("This version of MySQL doesn't yet support '{what}'");
    error(1235, text)
}

/// What `ExplainStmt::column` has for MariaDB's ANALYZE.
pub const RUNS: &str = "runs";

/// MariaDB's `ANALYZE ...` and `SHOW EXPLAIN FOR ...` in the words of MySQL.
pub fn reworded(sql: &[u8]) -> Result<Option<String>> {
    let Ok(sql) = std::str::from_utf8(sql) else {
        return Ok(None);
    };
    let sql = sql.trim_start();
    let word = |s: &str| {
        let end = s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        s[..end.unwrap_or(s.len())].to_ascii_uppercase()
    };
    let first = word(sql);
    let rest = sql[first.len()..].trim_start();
    Ok(match (&*first, &*word(rest)) {
        ("EXPLAIN", "INTO") => return Err(error(6006, IMPLICIT)),
        ("ANALYZE", "TABLE" | "TABLES" | "LOCAL" | "NO_WRITE_TO_BINLOG") => None,
        ("ANALYZE", _) => Some(format!("EXPLAIN {sql}")),
        ("SHOW", "EXPLAIN") => {
            let at = rest.to_ascii_uppercase().rfind("FOR ");
            at.map(|at| format!("{}FOR CONNECTION {}", &rest[..at], &rest[at + 4..]))
        }
        _ => None,
    })
}

/// Whether a statement has a plan.
pub fn is_planned(s: &Stmt) -> bool {
    matches!(
        s,
        Stmt::Select(_) | Stmt::SetOpr(_) | Stmt::Insert(_) | Stmt::Update(_) | Stmt::Delete(_)
    )
}

impl Session {
    /// Decides about the format, and refuses what MySQL refuses.
    fn format(&self, w: &Wish) -> Result<Format> {
        let maria = self.vars.modes.is_maria();
        let analyze = w.how != Explain::Plan;
        let mut format = w.format.to_ascii_lowercase();
        if !matches!(&*format, "" | "traditional" | "json" | "tree") {
            let what = if maria { "EXPLAIN/ANALYZE" } else { "EXPLAIN" };
            let text = format!("Unknown {what} format name: '{}'", w.format);
            return Err(error(1791, text));
        }
        if !w.into.is_empty() && format.is_empty() {
            return Err(error(6006, IMPLICIT));
        }
        if !w.into.is_empty() && format != "json" {
            let text = format!(
                "EXPLAIN INTO does not support FORMAT={}.",
                format.to_uppercase()
            );
            return Err(error(6007, text));
        }
        if format.is_empty() && !maria {
            let set = self.vars.system("explain_format", false)?;
            format = String::from_utf8_lossy(set.get().s).to_ascii_lowercase();
            if analyze && format.starts_with("traditional") {
                format = "tree".into();
            }
        }
        let old = || self.vars.number("explain_json_format_version") == 1;
        Ok(match &*format {
            "tree" => Format::Tree,
            "json" if maria => Format::MariaJson,
            "json" if old() && analyze => {
                let text = "EXPLAIN ANALYZE does not support FORMAT=JSON with \
                    explain_json_format_version=1.";
                return Err(error(6412, text));
            }
            "json" if old() => Format::OldJson,
            "json" => Format::Json,
            _ if analyze && !maria => {
                return Err(not_yet("EXPLAIN ANALYZE with TRADITIONAL format"));
            }
            _ => Format::Listing,
        })
    }

    /// EXPLAIN of a statement, and ANALYZE, which in MariaDB makes the changes too.
    pub(crate) async fn explain(
        &mut self,
        shape: &Shape,
        x: &ExplainStmt,
        values: &mut Vec<OwnedValue>,
        (answer, more): (&mut Answer<'_, '_>, bool),
        tools: &mut Tools,
    ) -> Result<()> {
        let Some(s) = x.stmt.as_ref().filter(|s| is_planned(s)) else {
            return Err(syntax(self.vars.modes.compat, Some(("", 1))));
        };
        let (format, into) = (x.format.as_str(), x.into.as_str());
        let column = x.column.as_str();
        if !matches!(&*column, "" | RUNS) && !self.vars.modes.is_maria() {
            let text = String::from_utf8_lossy(x.text.original()).into_owned();
            let mut words = text.trim_start().splitn(3, char::is_whitespace);
            let rest = words.nth(2).unwrap_or_default().trim_start();
            return Err(syntax(self.vars.modes.compat, Some((rest, 1))));
        }
        let wish = Wish {
            format: &format,
            into: &into,
            column: &column,
            how: match x.analyze {
                true if column == RUNS => Explain::Run,
                true => Explain::Analyze,
                false => Explain::Plan,
            },
        };
        let how = self.format(&wish)?;
        let schema = match x.schema.as_str() {
            name if name.is_empty() => self.schema.clone(),
            name => {
                self.learn_rights().await?;
                self.vars.access.rights().need_any(&name)?;
                let catalog = self.server.db.catalog().await?;
                if !catalog.schemas.contains_key(&*name) {
                    return Err(error(1049, format!("Unknown database '{name}'")));
                }
                Some((&*name).into())
            }
        };
        let before = std::mem::replace(&mut self.schema, schema);
        let task = Task::Explain(s, wish.how);
        let traced = self.trace(shape, task, values, tools).await;
        self.schema = before;
        self.show_plan(&traced?, s, (&wish, how), (answer, more))
    }

    /// Writes a plan.
    fn show_plan(
        &mut self,
        t: &Traced,
        s: &Stmt,
        (w, format): (&Wish, Format),
        (answer, more): (&mut Answer<'_, '_>, bool),
    ) -> Result<()> {
        let none = Explained::default();
        let text = s.text().map_or(&[][..], |t| t.original());
        let text = String::from_utf8_lossy(text);
        let plan = Plan {
            about: t.plan.explained.as_ref().unwrap_or(&none),
            node: &*t.plan.node,
            measures: &t.measures,
            total: (w.how != Explain::Plan).then_some(&t.total),
            text: text.trim().trim_end_matches(';'),
            kind: match s {
                Stmt::Insert(x) if x.is_replace => "replace",
                Stmt::Insert(_) => "insert",
                Stmt::Update(_) => "update",
                Stmt::Delete(_) => "delete",
                _ => "select",
            },
        };
        let maria = self.vars.modes.is_maria();
        let text = match format {
            Format::Listing => String::new(),
            Format::Tree => plan.tree_text(),
            Format::Json => plan.json_text(),
            Format::OldJson => plan.old_json_text(),
            Format::MariaJson => plan.maria_json_text(),
        };
        let mut o = Outcome {
            warnings: self.vars.warned.min(u16::MAX as u64) as u16,
            ..Outcome::default()
        };
        if !w.into.is_empty() {
            let name = w.into.to_lowercase();
            let value = Value::string(text.as_bytes()).to_owned();
            lock(&self.vars.shared)
                .user_variables
                .insert(name.into(), value);
            o.affected = 1;
            answer.ok(o, more);
            return Ok(());
        }
        let (columns, rows) = if format == Format::Listing {
            let l = plan.listing(maria, w.column);
            (l.columns, l.rows)
        } else {
            let title = if w.how == Explain::Run {
                "ANALYZE"
            } else {
                "EXPLAIN"
            };
            let value = Value::string(text.as_bytes()).to_owned();
            let length = text.chars().count() as u32;
            let column = (title, Type::of(Kind::String).length(length));
            (vec![column], vec![vec![value]])
        };
        let columns = Columns::new(columns.iter().map(|(n, t)| of_type(n, t)));
        let mut sink = answer.rows(&columns);
        for r in &rows {
            let r: Vec<Value> = r.iter().map(OwnedValue::get).collect();
            sink.push(&r)?;
        }
        sink.finish(o, more);
        Ok(())
    }

    /// Explains what another connection runs. Its plan is made once more.
    pub(crate) async fn explain_other(
        &mut self,
        x: &ExplainForStmt,
        (answer, more): (&mut Answer<'_, '_>, bool),
        tools: &mut Tools,
    ) -> Result<()> {
        if x.analyze {
            return Err(not_yet("EXPLAIN ANALYZE FOR CONNECTION"));
        }
        if !x.into.as_str().is_empty() {
            let text = "EXPLAIN FOR CONNECTION does not support the INTO clause.";
            return Err(error(6009, text));
        }
        let format = x.format.as_str();
        let wish = Wish {
            format: &format,
            into: "",
            column: "",
            how: Explain::Plan,
        };
        let how = self.format(&wish)?;
        self.learn_rights().await?;
        let id = x.connection_id;
        let Some(other) = self.server.stats.session(id) else {
            return Err(error(1094, format!("Unknown thread id: {id}")));
        };
        self.may_see(&other)?;
        let doing = other.doing();
        let server = self.server.clone();
        let read = || {
            // It is between two statements if this is none.
            let shape = server
                .statements
                .shape(&doing.text, &self.vars, &mut tools.scratch);
            shape.ok().filter(|s| doing.busy && s.statements.len() == 1)
        };
        let shape = { read }();
        let maria = self.vars.modes.is_maria();
        let shape = match shape {
            Some(s) if is_planned(&s.statements[0]) => s,
            _ if maria => {
                let text = "Target is not executing an operation with a query plan";
                return Err(error(1933, text));
            }
            Some(_) => {
                let text = "EXPLAIN FOR CONNECTION command is supported only for \
                    SELECT/UPDATE/INSERT/DELETE/REPLACE";
                return Err(error(3012, text));
            }
            None => {
                answer.ok(Outcome::default(), more);
                return Ok(());
            }
        };
        let s = &shape.statements[0];
        let before = std::mem::replace(&mut self.schema, doing.schema.clone());
        // Nobody else knows the values of a prepared statement.
        let mut values = vec![OwnedValue::default(); shape.markers.len()];
        let task = Task::Explain(s, Explain::Plan);
        let traced = self.trace(&shape, task, &mut values, tools).await;
        self.schema = before;
        self.show_plan(&traced?, s, (&wish, how), (answer, more))
    }

    /// Fails if a session is somebody else's, unless there is the privilege to see those.
    fn may_see(&self, other: &Slot) -> Result<()> {
        let access = &self.vars.access;
        let all = access
            .rights()
            .need_global("PROCESS", privilege::PROCESS, None);
        if *other.user == *access.login.user || all.is_ok() {
            return Ok(());
        }
        let text = format!(
            "Access denied for user '{}'@'{}' (using password: YES)",
            self.slot.user, self.slot.host
        );
        Err(error(1045, text))
    }
}
