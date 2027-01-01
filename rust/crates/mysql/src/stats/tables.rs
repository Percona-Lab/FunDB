//! Tables of `information_schema` and `performance_schema` about statements and sessions, and the
//! rows of SHOW STATUS and SHOW PROCESSLIST.

use super::waited::WORK;
use super::{Counter, Own, Pattern, Slot, Stats, Tally, resident, shown};
use crate::error::error;
use crate::listing::{Cell, Listing, row, tables_of};
use crate::variables::Vars;
use fundb_engine::Result;
use fundb_store::accounts::privilege;
use fundb_store::keys::place_of;
use fundb_store::table::{Table, Uses};
use fundb_store::waits::Wait;
use fundb_store::{Catalog, datetime, packing_counts};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// Among the parts of a time.
const LOCK: usize = Wait::Lock as usize;

/// How much of a statement is kept as a sample.
pub const SAMPLE: usize = 1024;

pub const DIGESTS: &str = "events_statements_summary_by_digest";

/// When something was, as a value of DATETIME(6).
fn when(t: Option<Instant>) -> Cell {
    let Some(t) = t else {
        return Cell::Null;
    };
    let ago = Instant::now().saturating_duration_since(t).as_micros() as i64;
    let at = datetime::from_micros(crate::variables::clock() - ago, 6);
    Cell::Value(at.to_owned())
}

fn millis(nanos: u64) -> Cell {
    Cell::Float(nanos as f64 / 1e6)
}

fn unless_empty(s: &str) -> Cell {
    match s.is_empty() {
        true => Cell::Null,
        false => s.into(),
    }
}

/// What others do is only for somebody with PROCESS.
fn may_watch(vars: &Vars) -> Result<()> {
    let rights = vars.access.rights();
    rights.need_global("PROCESS", privilege::PROCESS, None)
}

/// information_schema.FUNDB_STATEMENTS.
pub fn statements(vars: &Vars, _: &Catalog) -> Result<Listing> {
    may_watch(vars)?;
    let of = |(p, t): (Arc<Pattern>, Tally)| {
        let mut row = row![
            p.schema.as_deref(),
            unless_empty(&p.digest),
            unless_empty(&p.text)
        ];
        row.extend(row![t.count, t.errors, t.warnings, t.conflicts, t.retries]);
        row.extend([millis(t.time), millis(t.time / t.count), millis(t.min)]);
        row.extend([0.5, 0.95, 0.99].map(|q| millis(t.quantile(q))));
        row.extend([millis(t.max), millis(t.parts[LOCK]), millis(t.throttled)]);
        let parts = [WORK, Wait::Version as usize, Wait::Read as usize];
        row.extend(parts.map(|i| millis(t.parts[i])));
        row.push(millis(t.parts[Wait::Commit as usize]));
        row.extend(row![t.sent, t.affected, t.examined, t.requests, t.read]);
        row.push(t.written.into());
        row.extend([
            when(t.first),
            when(t.last),
            t.sample.into(),
            when(t.sampled),
        ]);
        row
    };
    let names = "SCHEMA_NAME DIGEST DIGEST_TEXT EXECUTIONS# ERRORS# WARNINGS# CONFLICTS# RETRIES# \
        TOTAL_MS~ AVG_MS~ MIN_MS~ P50_MS~ P95_MS~ P99_MS~ MAX_MS~ LOCK_WAIT_MS~ THROTTLED_MS~ \
        WORK_MS~ VERSION_WAIT_MS~ READ_WAIT_MS~ COMMIT_WAIT_MS~ ROWS_SENT# ROWS_AFFECTED# \
        ROWS_EXAMINED# READ_REQUESTS# BYTES_READ# BYTES_WRITTEN# FIRST_SEEN@ LAST_SEEN@ SAMPLE_TEXT SAMPLE_SEEN@";
    let all = vars.stats()?.patterns();
    Ok(Listing::new(names, all.into_iter().map(of).collect()))
}

/// performance_schema.events_statements_summary_by_digest. Its times are in picoseconds.
pub fn digests(vars: &Vars, _: &Catalog) -> Result<Listing> {
    may_watch(vars)?;
    let of = |(p, t): (Arc<Pattern>, Tally)| {
        let pico = |nanos: u64| nanos.saturating_mul(1000);
        let mut row = row![
            p.schema.as_deref(),
            unless_empty(&p.digest),
            unless_empty(&p.text)
        ];
        row.extend(row![
            t.count,
            pico(t.time),
            pico(t.min),
            pico(t.time / t.count)
        ]);
        row.extend(row![
            pico(t.max),
            pico(t.parts[LOCK]),
            t.errors,
            t.warnings,
            t.affected
        ]);
        row.extend(row![t.sent, t.examined]);
        let other = (0..17).map(|i| if i == 13 { pico(t.parts[WORK]) } else { 0 });
        row.extend(other.map(Cell::from));
        row.extend([when(t.first), when(t.last)]);
        row.extend([0.95, 0.99, 0.999].map(|q| Cell::from(pico(t.quantile(q)))));
        row.extend([t.sample.into(), when(t.sampled), pico(t.max).into()]);
        row
    };
    let names = "SCHEMA_NAME DIGEST DIGEST_TEXT COUNT_STAR# SUM_TIMER_WAIT# MIN_TIMER_WAIT# \
        AVG_TIMER_WAIT# MAX_TIMER_WAIT# SUM_LOCK_TIME# SUM_ERRORS# SUM_WARNINGS# \
        SUM_ROWS_AFFECTED# SUM_ROWS_SENT# SUM_ROWS_EXAMINED# SUM_CREATED_TMP_DISK_TABLES# \
        SUM_CREATED_TMP_TABLES# SUM_SELECT_FULL_JOIN# SUM_SELECT_FULL_RANGE_JOIN# \
        SUM_SELECT_RANGE# SUM_SELECT_RANGE_CHECK# SUM_SELECT_SCAN# SUM_SORT_MERGE_PASSES# \
        SUM_SORT_RANGE# SUM_SORT_ROWS# SUM_SORT_SCAN# SUM_NO_INDEX_USED# \
        SUM_NO_GOOD_INDEX_USED# SUM_CPU_TIME# MAX_CONTROLLED_MEMORY# MAX_TOTAL_MEMORY# \
        COUNT_SECONDARY# FIRST_SEEN@ LAST_SEEN@ QUANTILE_95# QUANTILE_99# QUANTILE_999# \
        QUERY_SAMPLE_TEXT QUERY_SAMPLE_SEEN@ QUERY_SAMPLE_TIMER_WAIT#";
    let all = vars.stats()?.patterns();
    Ok(Listing::new(names, all.into_iter().map(of).collect()))
}

/// information_schema.FUNDB_LOCK_WAITS.
pub fn lock_waits(vars: &Vars, c: &Catalog) -> Result<Listing> {
    may_watch(vars)?;
    let stats = vars.stats()?;
    let now = Instant::now();
    let since = |t: Instant| now.saturating_duration_since(t).as_nanos() as u64;
    let sessions: HashMap<u64, Arc<Slot>> =
        stats.sessions().into_iter().map(|s| (s.id, s)).collect();
    let about = |id: u64| {
        let Some(s) = sessions.get(&id) else {
            return [Cell::Null, Cell::Null, Cell::Null];
        };
        let d = s.doing();
        match d.busy {
            true => [id.into(), shown(&d.text, SAMPLE).into(), Cell::Null],
            false => [id.into(), Cell::Null, millis(since(d.since))],
        }
    };
    let mut rows = vec![];
    for w in stats.db.locks().waits() {
        let [id, statement, _] = about(w.waiting);
        let mut row = vec![id, statement, millis(since(w.since))];
        row.extend(about(w.blocking));
        let t = table_of(stats, &w.key, c);
        row.extend(row![t.map(|t| &t.schema[..]), t.map(|t| &t.name[..])]);
        rows.push(row);
    }
    let names = "WAITING_ID# WAITING_STATEMENT WAIT_MS~ BLOCKING_ID# BLOCKING_STATEMENT \
        BLOCKING_IDLE_MS~ TABLE_SCHEMA TABLE_NAME";
    Ok(Listing::new(names, rows))
}

/// The table that a row or an entry of an index belongs to.
fn table_of<'c>(stats: &Stats, key: &[u8], c: &'c Catalog) -> Option<&'c Table> {
    let place = place_of(key.strip_prefix(stats.db.keyspace().prefix())?)?;
    let all = c.schemas.values().flat_map(|s| s.tables.values());
    let mut all = all.map(|t| &**t);
    all.find(|t| t.part_with(place.table).is_some())
}

/// COUNT_STAR to COUNT_DELETE for some uses. MySQL also has the times, which nobody measures here.
const USES: &str = "COUNT_STAR# COUNT_READ# COUNT_WRITE# COUNT_FETCH# COUNT_INSERT# COUNT_UPDATE# \
    COUNT_DELETE#";

fn uses<'u>(all: impl Iterator<Item = &'u Uses>) -> [u64; 4] {
    all.fold([0; 4], |sum, u| {
        let now = [&u.read, &u.inserted, &u.updated, &u.deleted];
        std::array::from_fn(|i| sum[i] + now[i].load(Relaxed))
    })
}

fn use_cells([read, inserted, updated, deleted]: [u64; 4]) -> Vec<Cell> {
    let written = inserted + updated + deleted;
    let mut row = row![read + written, read, written, read];
    row.extend(row![inserted, updated, deleted]);
    row
}

/// performance_schema.table_io_waits_summary_by_table: what this server has done with each table.
pub fn table_uses(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        let parts = t.parts.iter();
        let all = parts.flat_map(|p| p.indexes.iter().map(|i| &*i.uses).chain([&*p.uses]));
        let mut row = row!["TABLE", &t.schema[..], &t.name[..]];
        row.extend(use_cells(uses(all)));
        rows.push(row);
    }
    let names = format!("OBJECT_TYPE OBJECT_SCHEMA OBJECT_NAME {USES}");
    Ok(Listing::new(&names, rows))
}

/// The same for each index.
pub fn index_uses(_: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for t in tables_of(c, None) {
        let mut add = |name: &str, n: [u64; 4]| {
            let mut row = row!["TABLE", &t.schema[..], &t.name[..], name];
            row.extend(use_cells(n));
            rows.push(row);
        };
        add("PRIMARY", uses(t.parts.iter().map(|p| &*p.uses)));
        for (i, ix) in t.def.indexes.iter().enumerate() {
            add(
                &ix.name,
                uses(
                    t.parts
                        .iter()
                        .filter_map(|p| Some(&*p.indexes.get(i)?.uses)),
                ),
            );
        }
    }
    let names = format!("OBJECT_TYPE OBJECT_SCHEMA OBJECT_NAME INDEX_NAME {USES}");
    Ok(Listing::new(&names, rows))
}

/// The connections to this server, or without PROCESS those of the same user. Without `full` only the start of a statement is told.
pub fn processes(vars: &Vars, names: &str, full: bool) -> Result<Listing> {
    let stats = vars.stats()?;
    let waiting: Vec<u64> = stats.db.locks().waits().iter().map(|w| w.waiting).collect();
    let mut rows = vec![];
    let (every, own) = (may_watch(vars).is_ok(), &vars.access.login.user);
    for s in stats.sessions() {
        if !every && *s.user != **own {
            continue;
        }
        let d = s.doing();
        let (mut command, mut state, mut info) = ("Sleep", "", Cell::Null);
        if d.busy {
            command = if d.prepared { "Execute" } else { "Query" };
            state = match s.sending.load(Relaxed) {
                true => "Sending to client",
                false if waiting.contains(&s.id) => "Waiting for row lock",
                false => "executing",
            };
            let text = shown(&d.text, super::SHOWN);
            info = match full {
                true => text.into(),
                false => text.chars().take(100).collect::<String>().into(),
            };
        }
        let mut row = row![
            s.id,
            &s.user[..],
            &s.address[..],
            d.schema.as_deref(),
            command
        ];
        row.extend([d.since.elapsed().as_secs().into(), state.into(), info]);
        rows.push(row);
    }
    Ok(Listing::new(names, rows))
}

pub const PROCESSES: &str = "ID# USER HOST DB COMMAND TIME# STATE INFO";

/// The status variables of the server or, as far as there are such, of the session.
pub fn status(vars: &Vars, global: bool) -> Result<Vec<(String, String)>> {
    let stats = vars.stats()?;
    let own: &Own = &vars.own;
    let mut all: Vec<(String, String)> = vec![];
    let mut add = |name: &str, n: u64| all.push((name.into(), n.to_string()));
    for (name, n) in stats.counters() {
        let c = Counter::NAMES.iter().position(|x| *x == name);
        let shared = global || c == Some(Counter::Connections as usize);
        add(name, if shared { n } else { own.named(name) });
    }
    let mut sum = Tally::default();
    for t in stats.groups() {
        sum.add(&t);
    }
    let (received, sent) = match global {
        true => (sum.received, sum.returned),
        false => (own.received, own.sent),
    };
    let rows = stats.rows();
    let locked = Duration::from_nanos(sum.parts[LOCK]).as_millis() as u64;
    let waiting = stats.db.locks().waits().len() as u64;
    for (name, n) in [
        ("Bytes_received", received),
        ("Bytes_sent", sent),
        ("Innodb_rows_read", sum.examined),
        ("Innodb_rows_inserted", rows.inserted),
        ("Innodb_rows_updated", rows.updated),
        ("Innodb_rows_deleted", rows.deleted),
        ("Innodb_row_lock_current_waits", waiting),
        ("Innodb_row_lock_waits", sum.waits),
        ("Innodb_row_lock_time", locked),
        ("Innodb_row_lock_time_avg", locked / sum.waits.max(1)),
        ("Fundb_read_requests", sum.requests),
        ("Fundb_bytes_read", sum.read),
        ("Fundb_throttled_milliseconds", sum.throttled / 1_000_000),
        ("Max_used_connections", stats.most_connections() as u64),
        ("Threads_connected", stats.connections() as u64),
        ("Threads_running", stats.running() as u64),
        ("Uptime", stats.uptime().as_secs()),
    ] {
        add(name, n);
    }
    if global {
        add("Fundb_memory_used", resident().unwrap_or_default());
        add(
            "Fundb_memory_statements",
            stats.account.used().max(0) as u64,
        );
        add("Fundb_memory_failures", stats.lacked_memory());
        let large = stats.db.large_state();
        add("Fundb_large_commits", large.commits);
        add("Fundb_large_failed", large.failed);
        add("Fundb_large_bytes", large.bytes);
        add("Fundb_large_moving", large.moving as u64);
        add("Fundb_large_moving_bytes", large.moving_bytes);
        let packed = packing_counts();
        add("Fundb_column_compressions", packed.packed);
        add("Fundb_column_decompressions", packed.unpacked);
    }
    let (cipher, version) = match &vars.cipher {
        Some(c) if !global => (c.0.clone(), c.1.clone()),
        _ => Default::default(),
    };
    all.push(("Ssl_cipher".into(), cipher));
    all.push(("Ssl_version".into(), version));
    all.sort();
    Ok(all)
}

pub fn global_status(vars: &Vars, _: &Catalog) -> Result<Listing> {
    status_rows(vars, true)
}

pub fn session_status(vars: &Vars, _: &Catalog) -> Result<Listing> {
    status_rows(vars, false)
}

pub fn status_rows(vars: &Vars, global: bool) -> Result<Listing> {
    let rows = status(vars, global)?.into_iter().map(|(n, v)| row![n, v]);
    Ok(Listing::new("VARIABLE_NAME VARIABLE_VALUE", rows.collect()))
}

pub fn process_rows(vars: &Vars, _: &Catalog) -> Result<Listing> {
    processes(vars, PROCESSES, true)
}

/// TRUNCATE of a table with statistics. Returns whether there is such a table.
pub fn forget(stats: &Stats, c: Option<&Catalog>, schema: &str, name: &str) -> Result<bool> {
    if !schema.eq_ignore_ascii_case("performance_schema") {
        return Ok(false);
    }
    let name = name.to_ascii_lowercase();
    if name == DIGESTS {
        stats.forget_patterns();
    } else if name.starts_with("table_io_waits_summary_by_") {
        let all = c.iter().flat_map(|c| c.schemas.values());
        let all = all.flat_map(|s| s.tables.values());
        for p in all.flat_map(|t| &t.parts) {
            for u in p.indexes.iter().map(|i| &i.uses).chain([&p.uses]) {
                for n in [&u.read, &u.inserted, &u.updated, &u.deleted] {
                    n.store(0, Relaxed);
                }
            }
        }
    } else {
        return Err(error(1683, "Invalid performance_schema usage."));
    }
    Ok(true)
}
