//! Metrics in the text format of Prometheus: `/metrics` is about this server, and
//! `/metrics/foundationdb` about the cluster, see `cluster`.

use crate::cluster;
use crate::http::{Answer, text};
use crate::tenants::Tenants;
use fundb_mysql::session::Server;
use fundb_mysql::stats::waited::{PARTS, SHORTEST};
use fundb_mysql::stats::{FAILURES, GROUPS, STATES, Tally, bound, resident};
use fundb_mysql::tenants::{Known, known};
use fundb_store::measures::{REASONS, Sizes};
use fundb_store::{Database, packing_counts};
use hyper::StatusCode;
use std::fmt::Write;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

/// A value and its labels, as in name{labels}.
pub type Sample = (String, f64);

/// Text of metrics, all samples of one name together as the format wants it.
#[derive(Default)]
pub struct Page(pub String);

impl Page {
    pub fn add(&mut self, name: &str, kind: &str, help: &str, samples: &[Sample]) {
        if samples.is_empty() {
            return;
        }
        self.head(name, kind, help);
        for (labels, value) in samples {
            self.line(name, labels, *value);
        }
    }

    fn head(&mut self, name: &str, kind: &str, help: &str) {
        let _ = writeln!(self.0, "# HELP {name} {help}\n# TYPE {name} {kind}");
    }

    fn line(&mut self, name: &str, labels: &str, value: f64) {
        let _ = match labels {
            "" => writeln!(self.0, "{name} {value}"),
            _ => writeln!(self.0, "{name}{{{labels}}} {value}"),
        };
    }

    /// The lines of a histogram. `first` is the bound of its first slot and `unit` what its
    /// numbers are divided by.
    fn sizes<const N: usize>(
        &mut self,
        name: &str,
        labels: &str,
        s: &Sizes<N>,
        first: f64,
        unit: f64,
    ) {
        let (bucket, mut n) = (format!("{name}_bucket"), 0);
        let mut bound = first;
        for more in &s.counts[..N - 1] {
            n += more;
            let labels = format!("{labels},le=\"{}\"", decimal(bound / unit));
            self.line(&bucket, &labels, n as f64);
            bound *= 2.0;
        }
        n += s.counts[N - 1];
        self.line(&bucket, &format!("{labels},le=\"+Inf\""), n as f64);
        self.line(&format!("{name}_sum"), labels, s.sum as f64 / unit);
        self.line(&format!("{name}_count"), labels, n as f64);
    }

    /// A metric with one value.
    fn one(&mut self, name: &str, kind: &str, help: &str, value: f64) {
        self.add(name, kind, help, &[(String::new(), value)]);
    }
}

/// A number as Prometheus 3 writes it in the label `le`. Version 2 takes it as it is, so queries
/// are the same for both.
fn decimal(v: f64) -> String {
    let text = format!("{v:e}");
    match text.split_once('e') {
        Some((digits, e)) => match e.parse::<i32>() {
            Ok(n) if n < -4 => format!("{digits}e-{:02}", -n),
            Ok(n) if n > 5 => format!("{digits}e+{n:02}"),
            _ => format!("{v:?}"),
        },
        None => text,
    }
}

pub fn label(name: &str, value: &str) -> String {
    let value = value.replace('\\', r"\\").replace('"', "\\\"");
    format!("{name}=\"{}\"", value.replace('\n', r"\n"))
}

/// A value and how long it took to read it, or nothing if there was no answer.
type Read<T> = Option<(T, Duration)>;

/// What the database said a moment ago, so that nobody who asks often, or while it does not
/// answer, makes much work.
pub struct Recent<T> {
    /// With the time when it was asked for.
    last: Mutex<Option<(Instant, Read<T>)>>,
}

/// As often as the processes of FoundationDB measure.
const EVERY: Duration = Duration::from_secs(5);
/// For the database.
const WAIT: Duration = Duration::from_secs(4);

impl<T> Default for Recent<T> {
    fn default() -> Recent<T> {
        Recent {
            last: Mutex::new(None),
        }
    }
}

impl<T: Clone> Recent<T> {
    pub async fn get(&self, read: impl Future<Output = Option<T>>) -> Read<T> {
        let mut last = self.last.lock().await;
        if let Some((at, v)) = &*last
            && at.elapsed() < EVERY
        {
            return v.clone();
        }
        let begin = Instant::now();
        let v = tokio::time::timeout(WAIT, read).await.ok().flatten();
        let v = v.map(|v| (v, begin.elapsed()));
        *last = Some((Instant::now(), v.clone()));
        v
    }
}

/// An instance that this process serves, and the label for it.
pub type Instance = (String, Arc<Server>);

pub struct Metrics {
    /// The operator's instance.
    server: Arc<Server>,
    tenants: Option<Arc<Tenants>>,
    version: &'static str,
    answers: Recent<()>,
    known: Recent<Arc<Vec<Known>>>,
    cluster: Recent<Arc<serde_json::Value>>,
}

impl Metrics {
    pub fn new(
        server: Arc<Server>,
        tenants: Option<Arc<Tenants>>,
        version: &'static str,
    ) -> Metrics {
        Metrics {
            server,
            tenants,
            version,
            answers: Recent::default(),
            known: Recent::default(),
            cluster: Recent::default(),
        }
    }

    pub async fn answer(&self, path: &str) -> Answer {
        let page = match path {
            "/metrics" => self.page().await,
            "/metrics/foundationdb" => {
                let status = self.cluster.get(status(&self.server.db)).await;
                cluster::page(status.as_ref().map(|s| &*s.0))
            }
            _ => {
                let kind = "text/plain; charset=utf-8";
                return text(StatusCode::NOT_FOUND, kind, "404 page not found\n".into());
            }
        };
        let kind = "text/plain; version=0.0.4; charset=utf-8";
        text(StatusCode::OK, kind, page.0)
    }

    fn instances(&self) -> Vec<Instance> {
        let mut all = vec![(label("tenant", ""), self.server.clone())];
        all.extend(self.tenants.iter().flat_map(|t| t.instances()));
        all
    }

    async fn page(&self) -> Page {
        let mut p = Page::default();
        self.process(&mut p);
        let all = self.instances();
        serving(&mut p, &all);
        work(&mut p, &all);
        database(&mut p, &all);
        crate::usage::accounts(&mut p, &all);
        let db = &self.server.db;
        if self.tenants.is_some() {
            let read = async { known(db, None).await.ok().map(Arc::new) };
            if let Some((all, _)) = self.known.get(read).await {
                crate::usage::tenants(&mut p, &all);
            }
        }
        let asked = async { db.begin().await.ok()?.version().await.ok().map(|_| ()) };
        let answer = self.answers.get(asked).await;
        let help = "Whether FoundationDB answers.";
        let there = answer.is_some() as u8 as f64;
        p.one("fundb_database_available", "gauge", help, there);
        if let Some(((), took)) = answer {
            let help = "How long the last transaction that only asked for its version took.";
            let took = took.as_secs_f64();
            p.one("fundb_database_answer_seconds", "gauge", help, took);
        }
        p
    }

    /// Tells about this process, with the names that are usual.
    fn process(&self, p: &mut Page) {
        let s = &self.server;
        let version = (label("version", self.version), 1.0);
        let help = "The version of the server.";
        p.add("fundb_info", "gauge", help, &[version]);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let start = now.unwrap_or_default().saturating_sub(s.stats.uptime());
        let help = "When the process started, in seconds since 1970.";
        let start = start.as_millis() as f64 / 1e3;
        p.one("process_start_time_seconds", "gauge", help, start);
        let (cpu, all) = used().unwrap_or_default();
        let help = "Time of all processors.";
        p.one("process_cpu_seconds_total", "counter", help, cpu);
        let help = "Memory in use.";
        p.one("process_resident_memory_bytes", "gauge", help, all);
        self.memory(p, all);

        let m = tokio::runtime::Handle::current().metrics();
        let threads = m.num_workers();
        let busy = (0..threads).map(|i| m.worker_total_busy_duration(i));
        let busy = busy.sum::<Duration>().as_secs_f64();
        let help = "Threads that run statements.";
        p.one("fundb_workers", "gauge", help, threads as f64);
        let help = "Time that they had something to do.";
        p.one("fundb_workers_busy_seconds_total", "counter", help, busy);

        let packed = packing_counts();
        for (name, help, value) in [
            (
                "compressions",
                "Values of compressed columns that were stored.",
                packed.packed,
            ),
            (
                "compression_input_bytes",
                "Their size before compression.",
                packed.packed_from,
            ),
            (
                "compression_output_bytes",
                "Their size after it.",
                packed.packed_to,
            ),
            (
                "decompressions",
                "Compressed values that were read.",
                packed.unpacked,
            ),
            (
                "decompression_output_bytes",
                "Their size after decompression.",
                packed.unpacked_to,
            ),
        ] {
            let name = format!("fundb_column_{name}_total");
            p.one(&name, "counter", help, value as f64);
        }
    }

    /// Tells who has the memory of the process, which is `all`.
    fn memory(&self, p: &mut Page, all: f64) {
        let s = &self.server;
        let help = "How much memory statements may use.";
        let limit = s.account.limit() as f64;
        p.one("fundb_memory_limit_bytes", "gauge", help, limit);
        let (trees, plans) = s.statements.size();
        let meter = s.db.meter();
        let mut parts = vec![
            ("statements", s.account.used()),
            ("plans", (trees + plans) as i64),
            ("transactions", s.db.noted()),
            ("read_results", meter.results()),
            ("fdb_client", meter.kept()),
        ];
        let sum: i64 = parts.iter().map(|p| p.1).sum();
        parts.push(("other", (all as i64 - sum).max(0)));
        let one = |(part, n): (&str, i64)| (label("part", part), n as f64);
        let parts: Vec<_> = parts.into_iter().map(one).collect();
        let help =
            "Who has the memory of the process. Only that of statements counts for the limit.";
        p.add("fundb_memory_bytes", "gauge", help, &parts);
        let (hits, misses) = s.statements.uses();
        let uses = [("hit", hits), ("miss", misses)];
        let uses = uses.map(|(r, n)| (label("result", r), n as f64));
        let help = "Looks for the plan of a statement in the cache.";
        p.add("fundb_plan_cache_total", "counter", help, &uses);
    }
}

/// The status document of FoundationDB.
async fn status(db: &Database) -> Option<Arc<serde_json::Value>> {
    let t = db.connection().begin().ok()?;
    let text = t.get(b"\xff\xff/status/json").await.ok()??;
    serde_json::from_slice(&text).ok().map(Arc::new)
}

/// Seconds of CPU and bytes of memory of this process.
fn used() -> Option<(f64, f64)> {
    // Of all threads, also of those that have ended, in hundredths of a second.
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
    let mut next = || fields.next()?.parse::<f64>().ok();
    Some(((next()? + next()?) / 100.0, resident()? as f64))
}

/// Counters of a server, and what they are called here.
const COUNTERS: [(&str, &str, &str); 3] = [
    ("Connections", "connections", "Attempts to connect."),
    ("Questions", "statements", "Statements from clients."),
    (
        "Slow_queries",
        "slow_statements",
        "Statements that took longer than long_query_time.",
    ),
];

/// The samples of all instances where each has one for each name.
fn named<const N: usize>(
    all: &[Instance],
    (of, names): (&str, [&str; N]),
    values: impl Fn(&Server) -> [f64; N],
) -> Vec<Sample> {
    let mut out = vec![];
    for (labels, s) in all {
        for (name, v) in names.iter().zip(values(s)) {
            out.push((format!("{labels},{}", label(of, name)), v));
        }
    }
    out
}

/// Tells about clients and their statements, and what keeps these from success.
fn serving(p: &mut Page, all: &[Instance]) {
    let states: Vec<_> = all.iter().map(|(l, s)| (l, s.stats.states())).collect();
    let (mut sessions, mut oldest) = (vec![], [vec![], vec![]]);
    for (labels, (counts, since)) in &states {
        for (state, n) in STATES.iter().zip(counts) {
            sessions.push((format!("{labels},{}", label("state", state)), *n as f64));
        }
        for (to, t) in oldest.iter_mut().zip(since) {
            let age = t.map_or(0.0, |t| t.elapsed().as_secs_f64());
            to.push(((*labels).clone(), age));
        }
    }
    let help = "Clients that are connected to this server, by what they do.";
    p.add("fundb_sessions", "gauge", help, &sessions);
    let help = "How long the statement has been running that began first, 0 if none runs.";
    p.add("fundb_oldest_statement_seconds", "gauge", help, &oldest[0]);
    let help = "How long the transaction has been open that began first, 0 if there is none.";
    let name = "fundb_oldest_transaction_seconds";
    p.add(name, "gauge", help, &oldest[1]);

    let counters: Vec<_> = all.iter().map(|(l, s)| (l, s.stats.counters())).collect();
    for (counter, name, help) in COUNTERS {
        let one = |(labels, list): &(&String, Vec<(&str, u64)>)| {
            let n = list.iter().find(|x| x.0 == counter)?.1;
            Some(((*labels).clone(), n as f64))
        };
        let samples: Vec<_> = counters.iter().filter_map(one).collect();
        p.add(&format!("fundb_{name}_total"), "counter", help, &samples);
    }
    let mut commands = vec![];
    for (labels, list) in &counters {
        for (name, n) in list {
            if let Some(command) = name.strip_prefix("Com_")
                && *n > 0
            {
                let labels = format!("{labels},{}", label("command", command));
                commands.push((labels, *n as f64));
            }
        }
    }
    let help = "Statements by kind, like Com_... of SHOW STATUS.";
    p.add("fundb_commands_total", "counter", help, &commands);

    let float = |n: u64| n as f64;
    let failed = named(all, ("reason", FAILURES), |s| s.stats.failures().map(float));
    let help = "Statements that failed. What is wrong with a statement or its rows is \"other\".";
    p.add("fundb_failures_total", "counter", help, &failed);
    let again = named(all, ("reason", REASONS), |s| s.db.retries().map(float));
    let help = "Statements and transactions that began again by themselves.";
    p.add("fundb_retries_total", "counter", help, &again);
}

/// Tells how close transactions are to what FoundationDB allows, and how long it takes.
fn database(p: &mut Page, all: &[Instance]) {
    const WAITS: &str = "fundb_wait_seconds";
    p.head(
        WAITS,
        "histogram",
        "How long statements waited each time for FoundationDB or a lock.",
    );
    for (labels, s) in all {
        for (part, t) in PARTS.iter().zip(s.stats.waits()) {
            let labels = format!("{labels},{}", label("for", part));
            p.sizes(WAITS, &labels, &t, SHORTEST.as_nanos() as f64, 1e9);
        }
    }
    let commits: Vec<_> = all.iter().map(|(l, s)| (l, s.db.commits())).collect();
    let name = "fundb_transaction_bytes";
    p.head(
        name,
        "histogram",
        "Keys and values that transactions have written. FoundationDB takes up to 10 MB.",
    );
    for (labels, c) in &commits {
        p.sizes(name, labels, &c.bytes, 1024.0, 1.0);
    }
    let name = "fundb_transaction_seconds";
    p.head(
        name,
        "histogram",
        "How long transactions took that have written. FoundationDB allows 5 seconds.",
    );
    for (labels, c) in &commits {
        p.sizes(name, labels, &c.millis, 1.0, 1e3);
    }
}

/// A number of a tally, its name and what it is.
type Sum = (&'static str, &'static str, fn(&Tally) -> f64);

const SUMS: [Sum; 7] = [
    ("statement_errors", "Statements that failed.", |t| {
        t.errors as f64
    }),
    ("rows_examined", "Rows and index entries read.", |t| {
        t.examined as f64
    }),
    ("rows_sent", "Rows sent to clients.", |t| t.sent as f64),
    ("rows_affected", "Rows changed.", |t| t.affected as f64),
    (
        "read_requests",
        "Requests to FoundationDB for reading.",
        |t| t.requests as f64,
    ),
    ("read_bytes", "Bytes read from FoundationDB.", |t| {
        t.read as f64
    }),
    (
        "written_bytes",
        "Bytes written to FoundationDB, with keys and indexes.",
        |t| t.written as f64,
    ),
];

/// Tells what the statements took and did on this server.
fn work(p: &mut Page, all: &[Instance]) {
    const TIMES: &str = "fundb_statement_seconds";
    let (mut groups, mut received, mut sent) = (vec![], vec![], vec![]);
    for (labels, s) in all {
        let list = s.stats.groups();
        let sum = |of: fn(&Tally) -> u64| list.iter().map(of).sum::<u64>() as f64;
        received.push((labels.clone(), sum(|t| t.received)));
        sent.push((labels.clone(), sum(|t| t.returned)));
        for (kind, t) in GROUPS.into_iter().zip(list).filter(|(_, t)| t.count > 0) {
            groups.push((format!("{labels},{}", label("kind", kind)), t));
        }
    }
    let help = "How long statements took, without sending the result.";
    p.head(TIMES, "histogram", help);
    for (labels, t) in &groups {
        let mut n = 0;
        // From 128 us to 67 s, each bound twice the one before.
        for (i, more) in t.times.iter().enumerate() {
            n += more;
            let b = bound(i);
            if i % 4 == 3 && b >= Duration::from_micros(128) && b <= Duration::from_secs(70) {
                let labels = format!("{labels},le=\"{}\"", decimal(b.as_secs_f64()));
                p.line(&format!("{TIMES}_bucket"), &labels, n as f64);
            }
        }
        let count = t.count as f64;
        let every = format!("{labels},le=\"+Inf\"");
        p.line(&format!("{TIMES}_bucket"), &every, count);
        p.line(&format!("{TIMES}_sum"), labels, t.time as f64 / 1e9);
        p.line(&format!("{TIMES}_count"), labels, count);
    }
    for (name, help, value) in SUMS {
        let samples: Vec<_> = groups.iter().map(|(l, t)| (l.clone(), value(t))).collect();
        p.add(&format!("fundb_{name}_total"), "counter", help, &samples);
    }
    let mut parts = vec![];
    for (labels, t) in &groups {
        for (part, n) in PARTS.iter().zip(t.parts) {
            let labels = format!("{labels},{}", label("part", part));
            parts.push((labels, n as f64 / 1e9));
        }
    }
    let help =
        "Where the time of statements went: what they waited for, and the work of this server.";
    let name = "fundb_statement_time_seconds_total";
    p.add(name, "counter", help, &parts);
    let help = "Bytes from clients.";
    p.add("fundb_received_bytes_total", "counter", help, &received);
    let help = "Bytes to clients.";
    p.add("fundb_sent_bytes_total", "counter", help, &sent);
}

#[cfg(test)]
mod tests {
    use super::decimal;

    #[test]
    fn writes_bounds() {
        let all = [
            64e-6, 0.000128, 2.048, 1.0, 65536.0, 262144.0, 1048576.0, 4194304.0,
        ];
        let texts = [
            "6.4e-05",
            "0.000128",
            "2.048",
            "1.0",
            "65536.0",
            "262144.0",
            "1.048576e+06",
            "4.194304e+06",
        ];
        assert_eq!(all.map(decimal), texts);
    }
}
