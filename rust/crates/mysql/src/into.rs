//! SELECT ... INTO @a, @b.

use crate::answer::{Answer, Kept, Outcome};
use crate::error::{error, unsupported};
use crate::front::lock;
use crate::query::Block;
use crate::scope::Binder;
use crate::session::{Session, Tools};
use crate::statement::{Shape, Task};
use fundb_engine::{Raised, Result};
use fundb_parser::{SelectIntoOption, SelectIntoType, SetOprNode, Stmt};
use fundb_store::OwnedValue;

/// INTO of a whole statement, which stands in the last query of a UNION.
pub fn of(s: &Stmt) -> Option<&SelectIntoOption> {
    match s {
        Stmt::Select(x) => x.select_into_opt.as_deref(),
        Stmt::SetOpr(x) => match x.select_list.selects.last()? {
            SetOprNode::Select(x) if !x.is_in_braces => x.select_into_opt.as_deref(),
            _ => None,
        },
        _ => None,
    }
}

/// The names of the user variables.
fn names(into: &SelectIntoOption) -> impl Iterator<Item = String> {
    let names = into.vars.iter().filter_map(|v| v.user_var.as_ref());
    names.map(|v| v.name.as_str().to_lowercase())
}

impl Binder<'_> {
    /// Checks INTO in a statement that has been bound.
    pub fn check_into(&self, s: &Stmt, block: Option<&Block>) -> Result<()> {
        let into = of(s);
        if self.intos > into.is_some() as usize {
            let text = "Misplaced INTO clause, INTO is not allowed inside subqueries, and must \
                be placed at end of UNION clauses.";
            return Err(error(3954, text));
        }
        let Some(into) = into else { return Ok(()) };
        if into.twice {
            let text = "Multiple INTO clauses in one query block.";
            return Err(error(3953, text));
        }
        if into.tp != SelectIntoType::Vars {
            return Err(unsupported("SELECT ... INTO OUTFILE"));
        }
        if let Some(n) = into.vars.iter().find_map(|v| v.column_name.as_ref()) {
            let text = format!("Undeclared variable: {}", n.name.o().as_str());
            return Err(error(1327, text));
        }
        if block.is_some_and(|b| b.out.len() != into.vars.len()) {
            let text = "The used SELECT statements have a different number of columns";
            return Err(error(1222, text));
        }
        Ok(())
    }
}

impl Session {
    /// Runs a query and gives the values of its only row to user variables.
    pub(crate) async fn select_into(
        &mut self,
        shape: &Shape,
        (s, into): (&Stmt, &SelectIntoOption),
        (values, literals): (&mut Vec<OwnedValue>, bool),
        (answer, more): (&mut Answer<'_, '_>, bool),
        tools: &mut Tools,
    ) -> Result<()> {
        let mut kept = Kept {
            one: true,
            ..Kept::default()
        };
        let mut own = Answer::Kept(&mut kept);
        let task = Task::Query(s);
        self.run(shape, task, values, literals, &mut own, more, tools)
            .await?;
        let found = kept.rows.len() as u64;
        let mut shared = lock(&self.vars.shared);
        for (name, value) in names(into).zip(kept.rows.pop().unwrap_or_default()) {
            shared.user_variables.insert(name.into(), value);
        }
        shared.row_count = found as i64;
        drop(shared);
        if found == 0 {
            self.vars.warned += 1;
            self.vars.warnings.push(Raised {
                code: 1329,
                text: "No data - zero rows fetched, selected, or processed".into(),
            });
        }
        let outcome = Outcome {
            affected: found,
            warnings: self.vars.warned.min(u16::MAX as u64) as u16,
            ..kept.outcome
        };
        answer.ok(outcome, more);
        Ok(())
    }
}
