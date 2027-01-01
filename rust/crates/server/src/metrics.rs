//! Metrics in the text format of Prometheus: `/metrics` is about this server, and
//! `/metrics/foundationdb` about the cluster, see `cluster`.

use crate::cluster;
use crate::http::{Answer, text};
use fundb_mysql::session::Server;
use fundb_mysql::stats::{GROUPS, Tally, bound};
use fundb_store::{Database, packing_counts};
use hyper::StatusCode;
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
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

    /// A metric with one value.
    fn one(&mut self, name: &str, kind: &str, help: &str, value: f64) {
        self.add(name, kind, help, &[(String::new(), value)]);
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
    version: &'static str,
    answers: Recent<()>,
    cluster: Recent<Arc<serde_json::Value>>,
}

impl Metrics {
    pub fn new(server: Arc<Server>, version: &'static str) -> Metrics {
        Metrics {
            server,
            version,
            answers: Recent::default(),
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
        vec![(label("tenant", ""), self.server.clone())]
    }

    async fn page(&self) -> Page {
        let mut p = Page::default();
        self.process(&mut p);
        let all = self.instances();
        serving(&mut p, &all);
        work(&mut p, &all);
        let db = &self.server.db;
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
        if let Some((cpu, memory)) = used() {
            let help = "Time of all processors.";
            p.one("process_cpu_seconds_total", "counter", help, cpu);
            let help = "Memory in use.";
            p.one("process_resident_memory_bytes", "gauge", help, memory);
        }
        let tasks = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        let help = "Tasks, which are light threads.";
        p.one("fundb_tasks", "gauge", help, tasks as f64);
        let (meter, packed) = (s.db.meter(), packing_counts());
        let other = meter.results() + meter.kept() + s.db.noted();
        let too_large = s.stats.too_large.load(Relaxed);
        for (name, kind, help, value) in [
            (
                "memory_limit_bytes",
                "gauge",
                "How much memory statements may use.",
                s.account.limit() as f64,
            ),
            (
                "memory_used_bytes",
                "gauge",
                "What counts for that limit.",
                s.account.used() as f64,
            ),
            (
                "memory_other_bytes",
                "gauge",
                "What transactions and FoundationDB's client have besides that.",
                other as f64,
            ),
            (
                "memory_failures_total",
                "counter",
                "Statements that failed because they needed too much memory.",
                too_large as f64,
            ),
            (
                "column_compressions_total",
                "counter",
                "Values of compressed columns that were stored.",
                packed.packed as f64,
            ),
            (
                "column_compression_input_bytes_total",
                "counter",
                "Their size before compression.",
                packed.packed_from as f64,
            ),
            (
                "column_compression_output_bytes_total",
                "counter",
                "Their size after it.",
                packed.packed_to as f64,
            ),
            (
                "column_decompressions_total",
                "counter",
                "Compressed values that were read.",
                packed.unpacked as f64,
            ),
            (
                "column_decompression_output_bytes_total",
                "counter",
                "Their size after decompression.",
                packed.unpacked_to as f64,
            ),
        ] {
            p.one(&format!("fundb_{name}"), kind, help, value);
        }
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
    let cpu = (next()? + next()?) / 100.0;
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let memory = line.split_whitespace().nth(1)?.parse::<f64>().ok()?;
    Some((cpu, memory * 1024.0))
}

/// Counters of a server, and what they are called here.
const COUNTERS: [(&str, &str, &str); 9] = [
    ("Connections", "connections", "Attempts to connect."),
    ("Questions", "statements", "Statements from clients."),
    (
        "Fundb_conflicts",
        "conflicts",
        "Statements that failed with a conflict, error 1213.",
    ),
    (
        "Fundb_fast_loads",
        "fast_loads",
        "Empty tables filled by a fast load.",
    ),
    (
        "Fundb_lock_timeouts",
        "lock_timeouts",
        "Statements that waited too long for a lock, error 1205.",
    ),
    (
        "Slow_queries",
        "slow_statements",
        "Statements that took longer than long_query_time.",
    ),
    (
        "Fundb_events",
        "events",
        "Executions of events on this server.",
    ),
    ("Fundb_event_errors", "event_errors", "Those that failed."),
    (
        "Fundb_retries",
        "retries",
        "Statements that ran again by themselves after a conflict.",
    ),
];

fn serving(p: &mut Page, all: &[Instance]) {
    let of = |value: &dyn Fn(&Server) -> usize| -> Vec<Sample> {
        let one = |(labels, s): &Instance| (labels.clone(), value(s) as f64);
        all.iter().map(one).collect()
    };
    let help = "Clients that are connected to this server.";
    let open = of(&|s| s.stats.connections());
    p.add("fundb_connections", "gauge", help, &open);
    let help = "Statements that run on this server.";
    let running = of(&|s| s.stats.running());
    p.add("fundb_statements_running", "gauge", help, &running);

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
}

/// A number of a tally, its name and what it is.
type Sum = (&'static str, &'static str, fn(&Tally) -> f64);

const SUMS: [Sum; 8] = [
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
        "lock_waits",
        "Times that statements waited for a row lock.",
        |t| t.waits as f64,
    ),
    ("lock_wait_seconds", "Time that they waited.", |t| {
        t.locked as f64 / 1e9
    }),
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
                let labels = format!("{labels},le=\"{}\"", b.as_secs_f64());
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
    let waits = |(l, s): &Instance| (l.clone(), s.db.locks().waits().len() as f64);
    let waiting: Vec<_> = all.iter().map(waits).collect();
    let help = "Statements that wait for a row lock now.";
    p.add("fundb_lock_waiting", "gauge", help, &waiting);
    let help = "Bytes from clients.";
    p.add("fundb_received_bytes_total", "counter", help, &received);
    let help = "Bytes to clients.";
    p.add("fundb_sent_bytes_total", "counter", help, &sent);
}
