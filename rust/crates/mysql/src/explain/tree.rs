//! Plans as trees: the formats TREE, and JSON in its second version.

use super::json::Json;
use super::{Explained, Line};
use fundb_engine::Node;
use fundb_engine::steps::Measure;
use std::fmt::Write;
use std::time::Duration;

/// What a statement has needed as a whole.
#[derive(Default)]
pub struct Total {
    pub time: Duration,
    pub requests: u64,
    pub rows: u64,
    pub read: u64,
    /// The most bytes that it had in memory.
    pub memory: u64,
    /// More than one if it had to run again after a conflict.
    pub attempts: u64,
}

impl Total {
    pub fn facts(&self) -> [(&'static str, u64); 5] {
        [
            ("requests", self.requests),
            ("rows_read", self.rows),
            ("bytes_read", self.read),
            ("memory", self.memory),
            ("attempts", self.attempts),
        ]
    }
}

/// A step with those that it gets its rows from.
struct Tree<'x> {
    line: &'x Line,
    heading: Option<&'x Line>,
    inputs: Vec<Tree<'x>>,
    /// Subqueries of its values.
    nested: Vec<Tree<'x>>,
    measure: Option<Measure>,
    /// It was shown before.
    again: bool,
}

/// What is to be shown.
pub struct Plan<'x> {
    pub about: &'x Explained,
    pub node: &'x dyn Node,
    pub measures: &'x [Measure],
    pub total: Option<&'x Total>,
    /// The text of the statement, and what it does.
    pub text: &'x str,
    pub kind: &'static str,
}

pub fn millis(t: Duration) -> f64 {
    t.as_secs_f64() * 1e3
}

impl<'x> Plan<'x> {
    pub fn measure(&self, step: u32) -> Option<Measure> {
        self.total?;
        Some(
            self.measures
                .get(step as usize)
                .copied()
                .unwrap_or_default(),
        )
    }

    /// The steps that have lines, from a node on.
    fn trees(&self, node: &'x dyn Node, seen: &mut Vec<u32>) -> Vec<Tree<'x>> {
        let again = node.step().is_some_and(|s| seen.contains(&s));
        seen.extend(node.step());
        let below = if again { vec![] } else { node.below() };
        let mut inputs: Vec<Tree> = vec![];
        for n in below {
            inputs.extend(fundb_parser::deep(|| self.trees(n, seen)));
        }
        let Some(step) = node.step() else {
            return inputs;
        };
        let line = &self.about.lines[step as usize];
        if line.heading {
            if let Some(first) = inputs.first_mut() {
                first.heading = Some(line);
            }
            return inputs;
        }
        if line.alone
            && inputs
                .iter()
                .all(|i| i.measure.is_none_or(|m| m.loops == 0))
        {
            inputs.clear();
        }
        vec![Tree {
            line,
            heading: None,
            inputs,
            nested: vec![],
            measure: self.measure(step),
            again,
        }]
    }

    fn tree(&self) -> Option<Tree<'x>> {
        let mut all = self.trees(self.node, &mut vec![]).into_iter();
        let mut top = all.next()?;
        top.nested = all.collect();
        Some(top)
    }

    pub fn tree_text(&self) -> String {
        let mut out = String::new();
        if let Some(t) = self.tree() {
            t.write(&mut out, 0);
        }
        if let Some(t) = self.total {
            let _ = write!(out, "Statement: time={}", digits(millis(t.time)));
            for (name, n) in t.facts() {
                let _ = write!(out, " {name}={n}");
            }
            out.push('\n');
        }
        out
    }

    pub fn json_text(&self) -> String {
        let mut all = Json::object();
        all.set("query", self.text);
        if let Some(t) = self.tree() {
            all.set("query_plan", t.json());
        }
        all.set("query_type", self.kind);
        all.set("json_schema_version", "2.0");
        if let Some(t) = self.total {
            let mut own = Json::object();
            own.set("time_ms", millis(t.time));
            for (name, n) in t.facts() {
                own.set(name, n);
            }
            all.set("fundb", own);
        }
        all.sorted().text()
    }
}

const AGAIN: &str = " (query plan printed elsewhere)";

impl Tree<'_> {
    fn text(&self) -> String {
        let again = if self.again { AGAIN } else { "" };
        format!("{}{again}", self.line.text)
    }

    /// What it has read.
    fn facts(&self) -> Vec<(&'static str, u64)> {
        let m = self.measure.filter(|_| self.line.reads && !self.again);
        let all = m.map(|m| [("requests", m.requests), ("bytes", m.bytes)]);
        all.into_iter().flatten().filter(|f| f.1 > 0).collect()
    }

    fn write(&self, out: &mut String, mut depth: usize) {
        if let Some(h) = self.heading {
            let _ = writeln!(out, "{:1$}-> {2}", "", 4 * depth, h.text);
            depth += 1;
        }
        let _ = write!(out, "{:1$}-> {2}", "", 4 * depth, self.text());
        if let Some(rows) = self.line.rows.filter(|r| self.line.cost > 0.0 || *r > 0.0) {
            out.push_str("  (");
            if self.line.cost > 0.0 {
                let _ = write!(out, "cost={} ", digits(self.line.cost));
            }
            let _ = write!(out, "rows={})", digits(rows));
        }
        match self.measure.filter(|_| !self.again) {
            Some(m) if m.loops == 0 => out.push_str(" (never executed)"),
            Some(m) => {
                let n = m.loops as f64;
                let _ = write!(
                    out,
                    " (actual time={}..{} rows={} loops={})",
                    digits(millis(m.first) / n),
                    digits(millis(m.time) / n),
                    digits(m.rows as f64 / n),
                    m.loops
                );
            }
            None => {}
        }
        let facts: Vec<String> = self
            .facts()
            .iter()
            .map(|(k, n)| format!("{k}={n}"))
            .collect();
        if !facts.is_empty() {
            let _ = write!(out, " ({})", facts.join(" "));
        }
        out.push('\n');
        self.inputs.iter().for_each(|t| t.write(out, depth + 1));
        self.nested.iter().for_each(|t| t.write(out, depth));
    }

    fn json(&self) -> Json {
        let mut all = Json::object();
        all.set("operation", self.text());
        if let Some(h) = self.heading {
            all.set("heading", &*h.text);
        }
        let heading = self.heading.iter().flat_map(|h| &h.keys);
        for (k, v) in heading.chain(&self.line.keys) {
            match v {
                Json::List(l) if l.is_empty() => {}
                v => all.set(k, v.clone()),
            }
        }
        if let Some(rows) = self.line.rows {
            all.set("estimated_rows", rows);
            if self.line.cost > 0.0 {
                all.set("estimated_total_cost", self.line.cost);
            }
        }
        if let Some(m) = self.measure.filter(|_| !self.again) {
            all.set("actual_loops", m.loops);
            if m.loops > 0 {
                let n = m.loops as f64;
                all.set("actual_rows", m.rows as f64 / n);
                all.set("actual_first_row_ms", millis(m.first) / n);
                all.set("actual_last_row_ms", millis(m.time) / n);
            }
        }
        let mut own = Json::object();
        for (k, n) in self.facts() {
            own.set(k, n);
        }
        all.some("fundb", own);
        let list = |l: &[Tree]| Json::List(l.iter().map(Tree::json).collect());
        all.some("inputs", list(&self.inputs));
        all.some("inputs_from_select_list", list(&self.nested));
        all.sorted()
    }
}

/// A number with three digits, as MySQL writes it.
fn digits(f: f64) -> String {
    if !f.is_finite() || f <= 0.0 {
        return "0".into();
    }
    if (0.001..999_999.5).contains(&f) {
        let decimals = (2 - f.log10().floor() as i32).clamp(0, 6) as usize;
        let text = format!("{f:.decimals$}");
        return match text.contains('.') {
            true => text.trim_end_matches('0').trim_end_matches('.').into(),
            false => text,
        };
    }
    let text = format!("{f:.2e}");
    let (mantissa, power) = text.split_once('e').unwrap_or((&text, "0"));
    if f >= 1.0 {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{mantissa}e+{power}");
    }
    // In powers of a thousand.
    let (power, mantissa) = (
        power.parse::<i32>().unwrap_or(0),
        mantissa.parse::<f64>().unwrap_or(0.0),
    );
    let shift = power.rem_euclid(3);
    let whole = (mantissa * 10f64.powi(shift) * 100.0).round() / 100.0;
    format!("{whole}e{}", power - shift)
}

#[cfg(test)]
mod tests {
    use super::digits;

    #[test]
    fn three_digits() {
        for (f, text) in [
            (0.0, "0"),
            (1.0, "1"),
            (12.345, "12.3"),
            (0.05, "0.05"),
            (1234.5, "1234"),
            (0.99999, "1"),
            (2_500_000.0, "2.5e+6"),
            (0.00012, "120e-6"),
        ] {
            assert_eq!(digits(f), text);
        }
    }
}
