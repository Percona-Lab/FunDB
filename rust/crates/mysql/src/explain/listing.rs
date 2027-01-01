//! The older formats: a table, and JSON in its first version and as MariaDB has it.

use super::json::Json;
use super::tree::{Plan, millis};
use super::{Query, Read};
use crate::types::Type;
use fundb_store::{Kind, OwnedValue, Value};

/// A row of the table.
struct Row<'x> {
    number: u32,
    kind: String,
    table: String,
    read: Option<&'x Read>,
    access: &'static str,
    extra: String,
}

/// A table with its columns.
pub struct Listing {
    pub columns: Vec<(&'static str, Type)>,
    pub rows: Vec<Vec<OwnedValue>>,
}

const CHANGES: [&str; 4] = ["UPDATE", "DELETE", "INSERT", "REPLACE"];

/// Two digits behind the point.
fn hundredths(f: f64) -> f64 {
    (f * 100.0).round() / 100.0
}

fn money(f: f64) -> String {
    format!("{f:.2}")
}

fn whole(f: f64) -> u64 {
    f.round().max(1.0) as u64
}

/// Without the parentheses around it, as MariaDB writes a condition.
fn bare(text: &str) -> &str {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        depth += (c == '(') as i32 - (c == ')') as i32;
        if depth == 0 && i + 1 < text.len() {
            return text;
        }
    }
    let inner = text.strip_prefix('(').and_then(|t| t.strip_suffix(')'));
    inner.unwrap_or(text)
}

impl Read {
    /// The part of the rows that is left, in percent.
    fn share(&self) -> f64 {
        hundredths(self.filtered.clamp(0.01, 100.0))
    }
}

impl Query {
    /// Why it reads nothing, if it does not.
    fn why(&self) -> Option<&'static str> {
        match self.message {
            "" if self.tables.is_empty() => Some("No tables used"),
            "" => None,
            message => Some(message),
        }
    }

    fn changes(&self) -> bool {
        CHANGES.contains(&self.kind)
    }
}

impl<'x> Plan<'x> {
    fn query(&self, n: usize) -> &'x Query {
        &self.about.queries[n]
    }

    /// The name of what combines queries, like `<union1,2>`.
    fn combined(&self, q: &Query) -> String {
        let id = |p: &usize| match self.query(*p) {
            q if q.word.is_empty() => q.number.to_string(),
            q => self.last_number(q).to_string(),
        };
        let ids: Vec<String> = q.parts.iter().map(id).collect();
        format!("<{}{}>", q.word, ids.join(","))
    }

    /// What combines queries has the number after those of all that is in them.
    fn last_number(&self, q: &Query) -> u32 {
        let sources = q.tables.iter().filter_map(|t| t.query);
        let inside = sources
            .chain(q.inner.iter().copied())
            .chain(q.parts.iter().copied());
        let last = inside.map(|n| self.last_number(self.query(n))).max();
        let own = self.about.number(q);
        let last = last.map_or(own, |l| l.max(own));
        last + u32::from(!q.word.is_empty())
    }

    fn rows(&self, n: usize, part: bool, rows: &mut Vec<Row<'x>>) {
        let q = self.query(n);
        for p in &q.parts {
            self.rows(*p, true, rows);
        }
        if q.word.is_empty() {
            self.own_rows(q, part, rows);
        } else if q.keeps {
            let sort = if q.sorted.is_empty() {
                ""
            } else {
                "; Using filesort"
            };
            rows.push(Row {
                number: self.last_number(q),
                kind: format!("{} RESULT", q.word.to_uppercase()),
                table: self.combined(q),
                read: None,
                access: "ALL",
                extra: format!("Using temporary{sort}"),
            });
        }
        let sources = q.tables.iter().filter_map(|t| t.query);
        for n in sources.chain(q.inner.iter().copied()) {
            self.rows(n, false, rows);
        }
    }

    fn own_rows(&self, q: &'x Query, part: bool, rows: &mut Vec<Row<'x>>) {
        let several = !q.inner.is_empty() || q.tables.iter().any(|t| t.query.is_some());
        let mut kind = match q.kind {
            "SIMPLE" if several || part => "PRIMARY".to_string(),
            kind => kind.to_string(),
        };
        if q.dependent {
            kind = format!("DEPENDENT {kind}");
        }
        let number = self.about.number(q);
        if let Some(why) = q.why() {
            return rows.push(Row {
                number,
                kind,
                table: String::new(),
                read: None,
                access: "",
                extra: why.into(),
            });
        }
        for (i, t) in q.tables.iter().enumerate() {
            let keeps = q.grouped || q.distinct || !q.windows.is_empty();
            let extra = [
                (!t.union.is_empty(), &*t.union),
                (t.checked, "Using where"),
                (t.covering, "Using index"),
                (i == 0 && keeps, "Using temporary"),
                (i == 0 && !q.sorted.is_empty(), "Using filesort"),
                (t.hashed, "Using join buffer (hash join)"),
            ];
            let extra: Vec<&str> = extra.iter().filter(|e| e.0).map(|e| e.1).collect();
            rows.push(Row {
                number,
                kind: kind.clone(),
                table: self.table_name(t),
                read: Some(t),
                access: t.access,
                extra: extra.join("; "),
            });
        }
    }

    fn table_name(&self, t: &Read) -> String {
        match t.query {
            Some(n) => format!("<derived{}>", self.about.number(self.query(n))),
            None => t.name.clone(),
        }
    }

    /// The rows that came each time, and the percentage that was left.
    fn measured(&self, t: &Read) -> Option<(f64, f64)> {
        let m = self.measure(t.line?).filter(|m| m.loops > 0)?;
        let left = t
            .filter
            .and_then(|f| self.measure(f))
            .map_or(m.rows, |f| f.rows);
        let share = match m.rows {
            0 => 100.0,
            n => 100.0 * left as f64 / n as f64,
        };
        Some((m.rows as f64 / m.loops as f64, share.min(100.0)))
    }

    /// The format TRADITIONAL. `maria` has the columns of MariaDB, and `column` is one that it
    /// has only if that was asked for.
    pub fn listing(&self, maria: bool, column: &str) -> Listing {
        let mut all = vec![];
        for n in &self.about.tops {
            self.rows(*n, false, &mut all);
        }
        let analyzed = maria && self.total.is_some();
        let partitions = !maria || column == "partitions";
        let filtered = !maria || analyzed || column == "filtered";
        let text = |n: u32| Type::of(Kind::String).length(n);
        let number = |n: u32| Type::of(Kind::Uint).length(n);
        let share = Type::of(Kind::Float).length(5).scale(2);
        let columns = [
            (true, "id", number(3)),
            (true, "select_type", text(19)),
            (true, "table", text(64)),
            (partitions, "partitions", text(1024)),
            (true, "type", text(10)),
            (true, "possible_keys", text(4096)),
            (true, "key", text(64)),
            (true, "key_len", text(4096)),
            (true, "ref", text(2048)),
            (true, "rows", number(10)),
            (analyzed, "r_rows", share),
            (filtered, "filtered", share),
            (analyzed, "r_filtered", share),
            (true, "Extra", text(255)),
        ];
        let values = |r: &Row| {
            let text = |s: &str| match s {
                "" => OwnedValue::default(),
                s => Value::string(s.as_bytes()).to_owned(),
            };
            let count = |n: Option<u64>| {
                n.map_or_else(OwnedValue::default, |n| Value::int(n as i64).to_owned())
            };
            let share = |n: Option<f64>| {
                n.map_or_else(OwnedValue::default, |n| {
                    Value::float(hundredths(n)).to_owned()
                })
            };
            let of = |f: &dyn Fn(&Read) -> String| text(&r.read.map_or_else(String::new, f));
            let measured = r.read.and_then(|t| self.measured(t));
            let known = r.read.filter(|t| t.rows.is_some());
            [
                count((!maria || !r.kind.ends_with("RESULT")).then_some(r.number.into())),
                text(&r.kind),
                text(&r.table),
                OwnedValue::default(),
                text(r.access),
                of(&|t| t.possible.join(",")),
                of(&|t| t.key.clone()),
                of(&|t| t.key_length.clone()),
                of(&|t| t.refs.join(",")),
                count(r.read.and_then(|t| t.rows).map(whole)),
                share(measured.map(|m| m.0)),
                share(known.map(Read::share)),
                share(measured.map(|m| m.1)),
                match r.read {
                    // MariaDB has no NULL here.
                    Some(_) if maria && r.extra.is_empty() => Value::string(b"").to_owned(),
                    _ => text(&r.extra),
                },
            ]
        };
        let shown = |r: &Row| {
            let values = values(r).into_iter().zip(&columns);
            values.filter(|(_, c)| c.0).map(|(v, _)| v).collect()
        };
        Listing {
            rows: all.iter().map(shown).collect(),
            columns: columns.iter().filter(|c| c.0).map(|c| (c.1, c.2)).collect(),
        }
    }

    /// The first version of JSON.
    pub fn old_json_text(&self) -> String {
        let mut top = Json::object();
        if let [first, rest @ ..] = &self.about.tops[..] {
            let mut block = self.old_query(*first);
            for n in rest {
                block.set("insert_from", self.old_query(*n));
            }
            top.set("query_block", block);
        }
        top.text()
    }

    fn nested(&self, of: impl Iterator<Item = usize>) -> Vec<Json> {
        let one = |n: usize| {
            let mut o = Json::object();
            let dependent = self.query(n).dependent;
            o.set("dependent", dependent);
            o.set("cacheable", !dependent);
            o.set("query_block", self.old_query(n));
            o
        };
        of.map(one).collect()
    }

    fn old_query(&self, n: usize) -> Json {
        let q = self.query(n);
        let mut o = Json::object();
        o.some("select_id", q.number as u64);
        if q.cost > 0.0 {
            let mut cost = Json::object();
            cost.set("query_cost", money(q.cost));
            o.set("cost_info", cost);
        }
        if !q.word.is_empty() {
            let mut result = Json::object();
            result.set("using_temporary_table", q.keeps);
            result.set("query_specifications", self.nested(q.parts.iter().copied()));
            o.set(&format!("{}_result", q.word), result);
            return o;
        }
        let inner = |place: &str| {
            let of = q.inner.iter().copied();
            self.nested(of.filter(|n| self.query(*n).place == place))
        };
        if let Some(why) = q.why() {
            o.set("message", why);
            o.some("optimized_away_subqueries", inner("condition"));
        } else {
            let mut tables = self.old_tables(q, inner("condition"));
            let keys = |list: &[(&str, bool)]| {
                let mut o = Json::object();
                list.iter().for_each(|(k, v)| o.set(k, *v));
                o
            };
            let keeps = [("using_temporary_table", true), ("using_filesort", false)];
            if q.grouped {
                tables.wrap("grouping_operation", keys(&keeps));
            }
            if !q.windows.is_empty() {
                let window = |f: &String| {
                    let mut o = Json::object();
                    o.set("name", "<unnamed window>");
                    o.set("functions", vec![f.split('(').next().unwrap_or("")]);
                    o
                };
                let mut first = Json::object();
                first.set("windows", q.windows.iter().map(window).collect::<Vec<_>>());
                tables.wrap("windowing", first);
            }
            if q.distinct {
                tables.wrap("duplicates_removal", keys(&keeps));
            }
            if q.ordered {
                let sorts = !q.sorted.is_empty();
                tables.wrap("ordering_operation", keys(&[("using_filesort", sorts)]));
            }
            o.extend(tables);
        }
        o.some("select_list_subqueries", inner("projection"));
        o
    }

    fn old_tables(&self, q: &Query, attached: Vec<Json>) -> Json {
        let mut tables: Vec<Json> = vec![];
        let mut attached = Some(attached);
        for (i, r) in q.tables.iter().enumerate() {
            let mut t = Json::object();
            if q.changes() {
                t.set(&q.kind.to_lowercase(), true);
            }
            t.set("table_name", self.table_name(r));
            t.set("access_type", r.access);
            t.some("possible_keys", r.possible.clone());
            t.some("key", &*r.key);
            t.some("used_key_parts", r.parts.clone());
            t.some("key_length", &*r.key_length);
            t.some("ref", r.refs.clone());
            if let Some(rows) = r.rows {
                t.set("rows_examined_per_scan", whole(rows));
                t.set("rows_produced_per_join", r.joined.round() as u64);
                t.set("filtered", money(r.share()));
                t.some("using_index", r.covering);
                t.some("using_join_buffer", if r.hashed { "hash join" } else { "" });
                let mut cost = Json::object();
                cost.set("read_cost", money(r.cost));
                cost.set("prefix_cost", money(r.total));
                t.set("cost_info", cost);
            }
            t.some("used_columns", r.used.clone());
            t.some("attached_condition", &*r.condition);
            if i + 1 == q.tables.len() {
                t.some("attached_subqueries", attached.take().unwrap_or_default());
            }
            if let Some(n) = r.query {
                let mut from = Json::object();
                let dependent = self.query(n).dependent;
                from.set("using_temporary_table", false);
                from.set("dependent", dependent);
                from.set("cacheable", !dependent);
                from.set("query_block", self.old_query(n));
                t.set("materialized_from_subquery", from);
            }
            let mut o = Json::object();
            o.set("table", t);
            tables.push(o);
        }
        if tables.len() == 1 {
            return tables.remove(0);
        }
        let mut o = Json::object();
        o.set("nested_loop", tables);
        o
    }

    /// The JSON of MariaDB.
    pub fn maria_json_text(&self) -> String {
        let mut top = Json::object();
        if let Some(n) = self.about.tops.last() {
            top.set("query_block", self.maria_query(*n, true));
        }
        if let Some(t) = self.total {
            let mut own = Json::object();
            for (k, n) in t.facts() {
                own.set(&format!("r_{k}"), n);
            }
            top.set("fundb", own);
        }
        top.text()
    }

    fn maria_query(&self, n: usize, top: bool) -> Json {
        let q = self.query(n);
        let mut o = Json::object();
        let block = |of: Json| {
            let mut o = Json::object();
            o.set("query_block", of);
            o
        };
        if q.word.is_empty() {
            o.set("select_id", self.about.number(q) as u64);
            if q.cost > 0.0 {
                o.set("cost", q.cost);
            }
        }
        if let (Some(t), true) = (self.total, top) {
            o.set("r_loops", 1u64);
            o.set("r_total_time_ms", millis(t.time));
        }
        if !q.word.is_empty() {
            let part = |(i, p): (usize, &usize)| {
                let mut of = self.maria_query(*p, false);
                if i > 0 {
                    of.set("operation", q.word.to_uppercase());
                }
                block(of)
            };
            let mut result = Json::object();
            result.set("table_name", self.combined(q));
            result.set("access_type", "ALL");
            let parts = q.parts.iter().enumerate().map(part);
            result.set("query_specifications", parts.collect::<Vec<_>>());
            o.set(&format!("{}_result", q.word), result);
            return o;
        }
        o.some("having_condition", bare(&q.having));
        if let Some(why) = q.why() {
            let mut t = Json::object();
            t.set("message", why);
            o.set("table", t);
        } else {
            let mut tables: Vec<Json> = q.tables.iter().map(|t| self.maria_table(q, t)).collect();
            let mut inside = match tables.len() {
                1 if q.changes() => tables.remove(0),
                _ => {
                    let mut o = Json::object();
                    o.set("nested_loop", tables);
                    o
                }
            };
            if q.grouped || q.distinct || !q.windows.is_empty() {
                inside.wrap("temporary_table", Json::object());
            }
            if !q.windows.is_empty() {
                inside.wrap("window_functions_computation", Json::object());
            }
            if !q.sorted.is_empty() {
                let mut key = Json::object();
                key.set("sort_key", q.sorted.join(", ").replace(" DESC", " desc"));
                inside.wrap("filesort", key);
            }
            o.extend(inside);
        }
        let inner = q.inner.iter().map(|n| block(self.maria_query(*n, false)));
        o.some("subqueries", inner.collect::<Vec<_>>());
        o
    }

    fn maria_table(&self, q: &Query, r: &Read) -> Json {
        let mut t = Json::object();
        if q.changes() {
            t.set(&q.kind.to_lowercase(), 1u64);
        }
        t.set("table_name", self.table_name(r));
        t.set("access_type", r.access);
        t.some("possible_keys", r.possible.clone());
        t.some("key", &*r.key);
        t.some("key_length", &*r.key_length);
        t.some("used_key_parts", r.parts.clone());
        t.some("ref", r.refs.clone());
        if let Some(m) = r.line.and_then(|l| self.measure(l)) {
            t.set("r_loops", m.loops);
            if let Some((rows, share)) = self.measured(r) {
                t.set("r_rows", rows);
                t.set("r_table_time_ms", millis(m.time));
                t.set("r_filtered", share);
            }
            t.set("r_requests", m.requests);
            t.set("r_bytes_read", m.bytes);
        }
        if let Some(rows) = r.rows {
            t.set("rows", whole(rows));
            t.set("cost", r.total);
            t.set("filtered", r.share());
        }
        if !r.hashed {
            t.some("attached_condition", bare(&r.condition));
        }
        t.some("using_index", r.covering);
        if let Some(n) = r.query {
            let mut of = Json::object();
            of.set("query_block", self.maria_query(n, false));
            t.set("materialized", of);
        }
        let mut o = Json::object();
        o.set("table", t);
        if r.hashed {
            o.set("buffer_type", "flat");
            o.set("join_type", "BNLH");
            o.some("attached_condition", bare(&r.condition));
            o.wrap("block-nl-join", Json::object());
        }
        o
    }
}
