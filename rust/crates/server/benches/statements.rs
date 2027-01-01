//! What statements cost: CPU, allocations and memory, for clients that speak the protocol.
//!
//! * `statements` with FDB_CLUSTER_FILE runs the server in this process, without sockets, and
//!   counts what it allocates.
//! * `statements ADDRESS PID` measures a server that runs already, this one or the one in Go. It
//!   needs the user `lean` without a password.
//!
//! CASES chooses by parts of names, CLIENTS says how many there are (8,64 for one after the
//! other), SECONDS for how long each case runs, ROWS how many rows the tables have, and REPEAT
//! how often all is done.
//! With SIZES=1 it compares what trees and plans take with the estimates of their caches.
//! With EACH=1 it says which sizes the allocations of a statement have.
//! With COUNTING=n it says what the statistics of a statement cost, with n threads at once.
//! With TELL=1 it says where a statement of each case allocates memory.
//! With IDLE=n,... it opens n sessions instead, and says what memory they take and leave behind.

mod counting;
#[path = "../../wire/tests/raw/mod.rs"]
#[expect(dead_code)]
mod raw;

use counting::{ALL, ALL_BYTES, Counting, LIVE, SIZES, TELL};
use fundb_mysql::session::{Limits, Server};
use fundb_mysql::stats::waited::Waited;
use fundb_mysql::stats::{About, Counter, One, Own, Slot};
use fundb_server::handler::Connection;
use fundb_server::login::{First, Logins, prepare};
use fundb_store::waits::Wait;
use fundb_wire::protocol::{capability, command};
use fundb_wire::{Config, Link, LoginKey, Plugin, Timeouts, serve};
use raw::{Client, USUAL};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |s| s.parse().unwrap())
}

/// Nanoseconds of CPU of the threads of a process: those of FoundationDB's library, the clients
/// of this program, and all others.
fn cpu(pid: &str) -> [u64; 3] {
    let mut all = [0; 3];
    for d in std::fs::read_dir(format!("/proc/{pid}/task")).unwrap() {
        let p = d.unwrap().path();
        let Ok(s) = std::fs::read_to_string(p.join("schedstat")) else {
            continue;
        };
        let name = std::fs::read_to_string(p.join("comm")).unwrap_or_default();
        let which = match &name {
            n if n.starts_with("fdb-network") => 0,
            n if n.starts_with("client") => 1,
            _ => 2,
        };
        all[which] += s.split(' ').next().unwrap().parse::<u64>().unwrap();
    }
    all
}

/// Resident memory in MB, now and at most so far.
fn memory(pid: &str) -> (f64, f64) {
    let all = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let of = |name| {
        let line = all.lines().find(|l: &&str| l.starts_with(name)).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<f64>()
            .unwrap()
            / 1024.0
    };
    (of("VmRSS"), of("VmHWM"))
}

/// A client that keeps its memory, so that it costs little.
struct Player {
    stream: Box<dyn Stream>,
    out: Vec<u8>,
    got: Vec<u8>,
    seed: u64,
    rows: u64,
    prepared: [u32; 2],
    /// The transaction met another one and has to begin again.
    conflict: bool,
    /// Its error.
    told: String,
}

impl Player {
    async fn new(way: &Way, seed: u64) -> Player {
        let stream = way.connect().await;
        Player {
            stream: Client::log_in(stream, USUAL).await.stream,
            out: vec![],
            got: vec![],
            seed: seed * 0x9e37_79b9_7f4a_7c15 + 1,
            rows: number("ROWS", 100_000),
            prepared: [0; 2],
            conflict: false,
            told: String::new(),
        }
    }

    fn random(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed >> 8
    }

    fn id(&mut self) -> u64 {
        self.random() % self.rows + 1
    }

    fn digits(&mut self, n: usize) -> String {
        let digit = |i| match i % 12 {
            11 => '-',
            _ => (b'0' + (self.random() % 10) as u8) as char,
        };
        (0..n).map(digit).collect()
    }

    /// Sends a command and reads its answer. Returns how many rows it has.
    async fn ask(&mut self, kind: u8, data: &[u8]) -> u64 {
        self.out.clear();
        self.out
            .extend_from_slice(&(data.len() as u32 + 1).to_le_bytes()[..3]);
        self.out.extend_from_slice(&[0, kind]);
        self.out.extend_from_slice(data);
        self.stream.write_all(&self.out).await.unwrap();
        self.got.clear();
        let (mut at, mut packets, mut columns) = (0, 0, 0);
        loop {
            while let Some(&[a, b, c, _]) = self.got[at..].first_chunk() {
                let n = u32::from_le_bytes([a, b, c, 0]) as usize;
                let Some(p) = self.got[at..].get(4..n + 4) else {
                    break;
                };
                at += n + 4;
                packets += 1;
                if p[0] == 0xff && matches!(u16::from_le_bytes([p[1], p[2]]), 1205 | 1213) {
                    self.conflict = true;
                    self.told = String::from_utf8_lossy(&p[3..]).into_owned();
                    return 0;
                }
                if p[0] == 0xff {
                    let sent = String::from_utf8_lossy(&data[..data.len().min(200)]);
                    panic!("{sent}: {}", String::from_utf8_lossy(&p[3..]));
                }
                if kind == command::STMT_PREPARE {
                    if packets == 1 {
                        self.prepared[1] = u32::from_le_bytes(*p[1..].first_chunk().unwrap());
                        columns = 1 + p[5] as u64 + p[7] as u64;
                    }
                    if packets == columns {
                        return 0;
                    }
                    continue;
                }
                match packets {
                    1 if p[0] == 0 => return 0,
                    1 => columns = p[0] as u64,
                    _ if p[0] == 0xfe && n < 1 << 16 => return packets - columns - 2,
                    _ => {}
                }
            }
            self.got.drain(..at);
            at = 0;
            if self.stream.read_buf(&mut self.got).await.unwrap() == 0 {
                panic!("the server has gone away");
            }
        }
    }

    async fn sql(&mut self, sql: &str) -> u64 {
        self.ask(command::QUERY, sql.as_bytes()).await
    }

    async fn prepare(&mut self, sql: &str) {
        self.ask(command::STMT_PREPARE, sql.as_bytes()).await;
    }

    async fn execute(&mut self, n: u64) -> u64 {
        let id = self.prepared[1].to_le_bytes();
        let data = [&id, &[0, 1, 0, 0, 0, 0, 1, 8, 0][..], &n.to_le_bytes()].concat();
        self.ask(command::STMT_EXECUTE, &data).await
    }

    /// The transaction of sysbench's oltp_read_write. As there, one that meets another is given up,
    /// and the next one begins. Returns whether it was done.
    async fn read_write(&mut self) -> bool {
        self.sql("BEGIN").await;
        for _ in 0..10 {
            let id = self.id();
            self.sql(&format!("SELECT c FROM sbtest1 WHERE id={id}"))
                .await;
        }
        for (what, rest) in [
            ("c", ""),
            ("SUM(k)", ""),
            ("c", " ORDER BY c"),
            ("DISTINCT c", " ORDER BY c"),
        ] {
            let id = self.id();
            let end = id + 99;
            self.sql(&format!(
                "SELECT {what} FROM sbtest1 WHERE id BETWEEN {id} AND {end}{rest}"
            ))
            .await;
        }
        let (a, b, c, k) = (self.id(), self.id(), self.id(), self.id());
        let (text, pad) = (self.digits(119), self.digits(59));
        self.sql(&format!("UPDATE sbtest1 SET k=k+1 WHERE id={a}"))
            .await;
        self.sql(&format!("UPDATE sbtest1 SET c='{text}' WHERE id={b}"))
            .await;
        self.sql(&format!("DELETE FROM sbtest1 WHERE id={c}")).await;
        self.sql(&format!(
            "INSERT INTO sbtest1 (id, k, c, pad) VALUES ({c}, {k}, '{text}', '{pad}')"
        ))
        .await;
        self.sql("COMMIT").await;
        if !self.conflict {
            return true;
        }
        self.conflict = false;
        self.sql("ROLLBACK").await;
        false
    }
}

/// How clients reach the server.
enum Way {
    Memory(Arc<Inside>),
    Network(String),
}

/// A server in this process.
struct Inside {
    runtime: tokio::runtime::Runtime,
    server: Arc<Server>,
    logins: Arc<Logins>,
    config: Arc<Config>,
    next: AtomicU32,
}

impl Way {
    async fn connect(&self) -> Box<dyn Stream> {
        let inside = match self {
            Way::Network(address) => {
                let s = TcpStream::connect(address).await.unwrap();
                s.set_nodelay(true).unwrap();
                return Box::new(s);
            }
            Way::Memory(i) => i,
        };
        let (link, stream) = Link::memory(None);
        let (link, id) = (Arc::new(link), inside.next.fetch_add(1, Relaxed));
        let (server, logins) = (inside.server.clone(), inside.logins.clone());
        let connection = Connection::new(server, logins, link.clone(), id);
        let config = inside.config.clone();
        inside.runtime.spawn(async move {
            let _ = serve(link, config, id, connection).await;
        });
        Box::new(stream)
    }
}

fn inside() -> Inside {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(number("WORKERS", 4) as usize)
        .thread_name("server")
        .enable_all()
        .build()
        .unwrap();
    let options = fundb_store::Options {
        keyspace: "statements".into(),
        ..Default::default()
    };
    let db = runtime
        .block_on(fundb_store::Database::open(options))
        .unwrap();
    let limits = Limits {
        plugin: None,
        memory: 4 << 30,
        session_memory: 2 << 30,
        trees: 32 << 20,
        plans: 64 << 20,
    };
    let server = Arc::new(Server::new(db, limits));
    let first = First {
        user: "lean",
        password: b"",
        plugin: Plugin::Native,
        reset: false,
    };
    runtime.block_on(prepare(&server, first)).unwrap();
    Inside {
        server,
        logins: Arc::default(),
        config: Arc::new(Config {
            version: fundb_mysql::version(Default::default()).into(),
            capabilities: capability::MYSQL,
            collation: 255,
            plugin: Plugin::Native,
            tls: None,
            key: Arc::new(LoginKey::generate().unwrap()),
            extended: 0,
            max_packet: fundb_mysql::types::MAX_PACKET,
            max_kept: fundb_mysql::types::MAX_PACKET,
            timeouts: Timeouts {
                read: Duration::from_secs(30),
                write: Duration::from_secs(60),
            },
        }),
        next: AtomicU32::new(1),
        runtime,
    }
}

/// Makes the tables unless they are there.
async fn load(way: &Way) {
    let mut c = Player::new(way, 1).await;
    let (rows, large) = (c.rows, number("LARGE", 1_000_000));
    c.sql("CREATE DATABASE IF NOT EXISTS bench").await;
    c.sql("USE bench").await;
    let have = c.sql("SELECT table_name FROM information_schema.tables WHERE table_schema='bench'");
    if have.await == 3 {
        return;
    }
    c.sql("CREATE TABLE sbtest1 (id INT PRIMARY KEY, k INT NOT NULL, c CHAR(120) NOT NULL, pad CHAR(60) NOT NULL, KEY k_1 (k))").await;
    c.sql("CREATE TABLE g (id INT PRIMARY KEY, a INT, b INT, s VARCHAR(20), d DECIMAL(10,2))")
        .await;
    c.sql("CREATE TABLE i (id INT AUTO_INCREMENT PRIMARY KEY, k INT NOT NULL, c CHAR(120) NOT NULL, pad CHAR(60) NOT NULL, KEY k (k))").await;
    for from in (1..=rows).step_by(1000) {
        let mut sql = String::from("INSERT INTO sbtest1 VALUES ");
        for id in from..from + 1000 {
            let (k, text, pad) = (c.id(), c.digits(119), c.digits(59));
            sql += &format!("({id},{k},'{text}','{pad}'),");
        }
        c.sql(sql.trim_end_matches(',')).await;
    }
    for from in (1..=large).step_by(5000) {
        let mut sql = String::from("INSERT INTO g VALUES ");
        for id in from..from + 5000 {
            let (a, b) = (c.random() % 1_000_000, c.random() % 1000);
            sql += &format!("({id},{a},{b},'name {}',{}.25),", b % 100, a % 1000);
        }
        c.sql(sql.trim_end_matches(',')).await;
    }
}

const CASES: [&str; 16] = [
    "point text",
    "point unseen text",
    "point prepared",
    "range 100 text",
    "sum of 100 text",
    "read-write",
    "update key",
    "update text",
    "insert",
    "scan filter count",
    "scan group by int",
    "scan group by text",
    "scan group by runs",
    "scan group by runs of text",
    "scan sort first 10",
    "ping",
];

async fn step(c: &mut Player, case: &str) {
    let id = c.id();
    match case {
        "point text" => {
            let sql = format!("SELECT c FROM sbtest1 WHERE id={id}");
            assert_eq!(c.sql(&sql).await, 1, "{}", c.told);
        }
        // No other statement has this name for the column, so nothing is known of it.
        "point unseen text" => {
            let name = c.random();
            let sql = format!("SELECT c AS c{name} FROM sbtest1 WHERE id={id}");
            assert_eq!(c.sql(&sql).await, 1, "{}", c.told);
        }
        "point prepared" => assert_eq!(c.execute(id).await, 1, "{}", c.told),
        "range 100 text" => {
            c.sql(&format!(
                "SELECT c FROM sbtest1 WHERE id BETWEEN {id} AND {}",
                id + 99
            ))
            .await;
        }
        "sum of 100 text" => {
            c.sql(&format!(
                "SELECT SUM(k) FROM sbtest1 WHERE id BETWEEN {id} AND {}",
                id + 99
            ))
            .await;
        }
        "read-write" => while !c.read_write().await {},
        "update key" => {
            c.sql(&format!("UPDATE sbtest1 SET k=k+1 WHERE id={id}"))
                .await;
        }
        "update text" => {
            let text = c.digits(119);
            c.sql(&format!("UPDATE sbtest1 SET c='{text}' WHERE id={id}"))
                .await;
        }
        "insert" => {
            let (text, pad) = (c.digits(119), c.digits(59));
            c.sql(&format!(
                "INSERT INTO i (k, c, pad) VALUES ({id}, '{text}', '{pad}')"
            ))
            .await;
        }
        "scan filter count" => {
            c.sql("SELECT COUNT(*) FROM g WHERE a > 500000 AND b < 500")
                .await;
        }
        "scan group by int" => {
            c.sql("SELECT b, COUNT(*), SUM(a), MAX(d) FROM g WHERE a > 100000 GROUP BY b")
                .await;
        }
        "scan group by text" => {
            c.sql("SELECT s, COUNT(*), AVG(d) FROM g GROUP BY s").await;
        }
        "scan group by runs" => {
            c.sql("SELECT id DIV 1000, COUNT(*), SUM(a) FROM g GROUP BY id DIV 1000")
                .await;
        }
        "scan group by runs of text" => {
            let sql = "SELECT LEFT(LPAD(id, 8, '0'), 5), COUNT(*), SUM(a) FROM g GROUP BY 1";
            c.sql(sql).await;
        }
        "scan sort first 10" => {
            c.sql("SELECT id, a FROM g ORDER BY a DESC LIMIT 10").await;
        }
        _ => {
            c.ask(command::PING, b"").await;
        }
    }
    assert!(!c.conflict, "{case}: {}", c.told);
}

async fn run(way: &Arc<Way>, pid: &str, case: &'static str, clients: u64, seconds: u64) {
    let (done, stop) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let mut tasks = vec![];
    for n in 0..if case.starts_with("scan") { 1 } else { clients } {
        let (way, done, stop) = (way.clone(), done.clone(), stop.clone());
        tasks.push(tokio::spawn(async move {
            let mut c = Player::new(&way, n + 7).await;
            c.sql("USE bench").await;
            c.prepare("SELECT c FROM sbtest1 WHERE id=?").await;
            let mut times = Vec::with_capacity(1 << 16);
            while !stop.load(Relaxed) {
                let start = Instant::now();
                step(&mut c, case).await;
                times.push(start.elapsed().as_micros() as u32);
                done.fetch_add(1, Relaxed);
            }
            times
        }));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let counts = || [ALL.load(Relaxed), ALL_BYTES.load(Relaxed)];
    let (mut before, mut used, mut start) = (done.load(Relaxed), cpu(pid), Instant::now());
    if case.starts_with("scan") {
        // Whole statements only.
        while done.load(Relaxed) == before {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        (before, used, start) = (done.load(Relaxed), cpu(pid), Instant::now());
    }
    let count = counts();
    SIZES.iter().for_each(|s| s.store(0, Relaxed));
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    let now = done.load(Relaxed);
    if case.starts_with("scan") {
        while done.load(Relaxed) == now {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let (time, now, all, n) = (
        start.elapsed(),
        cpu(pid),
        counts(),
        done.load(Relaxed) - before,
    );
    let each = |i: usize| (now[i] - used[i]) as f64 / 1e3 / n as f64;
    let (rss, peak) = memory(pid);
    print!(
        "{case:20} {:9.1}/s {:9.1} µs own {:9.1} µs fdb",
        n as f64 / time.as_secs_f64(),
        each(2),
        each(0),
    );
    if let Way::Memory(_) = **way {
        let each = |i: usize| (all[i] - count[i]) as f64 / n as f64;
        print!(" {:8.1} allocations {:10.0} bytes", each(0), each(1));
        for (i, s) in SIZES.iter().enumerate() {
            let share = s.load(Relaxed) as f64 / n as f64;
            if number("EACH", 0) > 0 && share > 0.05 {
                print!("\n  {share:6.2} of {} bytes", i * 16);
            }
        }
    }
    stop.store(true, Relaxed);
    let mut times = vec![];
    for t in tasks {
        times.extend(t.await.unwrap());
    }
    times.sort_unstable();
    let at = |part: usize| times[(times.len() * part / 100).min(times.len() - 1)] as f64 / 1e3;
    println!(
        " | {:.2} ms, 99% {:.2} ms | {rss:.0} MB, {peak:.0} MB peak",
        at(50),
        at(99)
    );
}

/// Where a statement allocates, after the same one has run a few times.
async fn tell(way: &Way, case: &str) {
    let mut c = Player::new(way, 7).await;
    c.sql("USE bench").await;
    c.prepare("SELECT c FROM sbtest1 WHERE id=?").await;
    for _ in 0..50 {
        step(&mut c, case).await;
    }
    println!("== {case}");
    TELL.store(true, Relaxed);
    step(&mut c, case).await;
    TELL.store(false, Relaxed);
}

/// What sessions cost that have asked once and then wait.
async fn idle(way: &Arc<Way>, pid: &str, count: u64) {
    let (before, _) = memory(pid);
    let mut all = vec![];
    for from in (0..count).step_by(100) {
        let some = (from..count.min(from + 100)).map(|seed| {
            let way = way.clone();
            tokio::spawn(async move {
                let mut c = Player::new(&way, seed + 1).await;
                c.sql("USE bench").await;
                step(&mut c, "point text").await;
                c
            })
        });
        for t in some.collect::<Vec<_>>() {
            all.push(t.await.unwrap());
        }
    }
    let (now, _) = memory(pid);
    let each = (now - before) * 1024.0 / count as f64;
    drop(all);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (after, _) = memory(pid);
    println!(
        "{count} idle sessions: {before:.0} MB before, {now:.0} MB now, {each:.1} KB each; {after:.0} MB after they left"
    );
}

/// Statements whose trees and plans are measured. @ is another name each time.
const KINDS: [&str; 8] = [
    "SELECT c AS @ FROM sbtest1 WHERE id=1",
    "SELECT SUM(k) AS @ FROM sbtest1 WHERE id BETWEEN 1 AND 100",
    "SELECT DISTINCT c AS @ FROM sbtest1 WHERE id BETWEEN 1 AND 100 ORDER BY c",
    "SELECT b AS @, COUNT(*), SUM(d), AVG(a), MIN(s) FROM g WHERE a > 500 AND s LIKE 'name%' GROUP BY b HAVING COUNT(*) > 1 ORDER BY 2 DESC LIMIT 10",
    "SELECT @.id, h.s, IF(@.a > h.b, UPPER(@.s), CONCAT(h.s, '-', @.s)) FROM g @ JOIN g h ON h.id = @.b LEFT JOIN sbtest1 t ON t.id = h.a WHERE @.d BETWEEN 1 AND 2 AND @.id IN (1, 2, 3, 4, 5)",
    "SELECT id AS @ FROM g q WHERE a = (SELECT MAX(a) FROM g r WHERE r.b = q.b) AND EXISTS (SELECT 1 FROM sbtest1 t WHERE t.id = q.id) AND id < 2",
    "UPDATE sbtest1 @ SET k = k + 1 WHERE id = 0",
    "DELETE @ FROM sbtest1 @ WHERE id = 0",
];

/// What trees and plans take, beside what the caches think that they do.
async fn sizes(way: &Arc<Way>) {
    let Way::Memory(inside) = &**way else {
        return;
    };
    let statements = &inside.server.statements;
    let mut c = Player::new(way, 1).await;
    c.sql("USE bench").await;
    for kind in KINDS {
        let n = 200;
        let mut runs = vec![];
        for run in 0..2 {
            let ((trees, plans), live) = (statements.size(), LIVE.load(Relaxed));
            for i in 0..n {
                let name = format!("x{run}{i:05}");
                c.sql(&kind.replace('@', &name)).await;
            }
            let (now, used) = (statements.size(), LIVE.load(Relaxed) - live);
            runs.push((
                used / n,
                (now.0 - trees) / n as usize,
                (now.1 - plans) / n as usize,
            ));
        }
        let (used, trees, plans) = runs[1];
        println!(
            "{used:7} bytes each, estimated {trees:6} + {plans:6} = {:.2}, {} of text: {}",
            (trees + plans) as f64 / used as f64,
            kind.len() + 6,
            &kind[..40.min(kind.len())],
        );
    }
}

/// What it costs to count a statement that waits twice, apart from running it.
fn counting_costs(way: &Way, threads: u64) {
    let Way::Memory(inside) = way else {
        return;
    };
    let stats = &inside.server.stats;
    let known = std::sync::OnceLock::new();
    let text = b"SELECT c FROM sbtest1 WHERE id=?";
    let n = 1_000_000;
    let one = || {
        let slot = Slot::new(
            0,
            "",
            "",
            String::new(),
            Default::default(),
            Arc::new(|| {}),
        );
        let mut own = Own::default();
        let waited = Waited::new(stats.clone());
        let start = Instant::now();
        for _ in 0..n {
            let begin = Instant::now();
            for w in [Wait::Version, Wait::Read] {
                let since = Instant::now();
                waited.add(w, Instant::now() - since);
            }
            slot.begins(text, true, begin);
            own.count(Counter::Questions);
            own.count(Counter::Queries);
            own.count(Counter::Com_select);
            own.count(Counter::Com_stmt_execute);
            let about = About {
                known: Some(&known),
                schema: Some("bench"),
                text,
                reading: Default::default(),
                statement: None,
            };
            let mut one = One {
                begin,
                end: Instant::now(),
                failed: false,
                conflict: false,
                retries: 0,
                warnings: 0,
                sent: 1,
                affected: 0,
                work: Default::default(),
                parts: waited.take(),
                throttled: Duration::ZERO,
                received: 0,
                returned: 0,
            };
            stats.add(&mut own, about, &mut one, &Default::default());
            slot.ends(one.end, false);
        }
        start.elapsed().as_nanos() as u64 / n
    };
    let all: Vec<u64> = std::thread::scope(|s| {
        let running: Vec<_> = (0..threads).map(|_| s.spawn(one)).collect();
        running.into_iter().map(|t| t.join().unwrap()).collect()
    });
    println!("{threads} threads: {all:?} ns for each statement");
}

fn main() {
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("--"))
        .collect();
    let clients = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("client")
        .on_thread_start(|| counting::SKIP.set(true))
        .enable_all()
        .build()
        .unwrap();
    counting::SKIP.set(true);
    let (way, pid) = match &args[..] {
        [address, pid, ..] => (Way::Network(address.clone()), pid.clone()),
        _ => (Way::Memory(Arc::new(inside())), "self".into()),
    };
    let way = Arc::new(way);
    let chosen = std::env::var("CASES").unwrap_or_default();
    clients.block_on(async {
        load(&way).await;
        let (rss, _) = memory(&pid);
        println!("{rss:.0} MB at the start");
        if let Ok(all) = std::env::var("IDLE") {
            for n in all.split(',') {
                idle(&way, &pid, n.parse().unwrap()).await;
            }
            return;
        }
        if number("COUNTING", 0) > 0 {
            return counting_costs(&way, number("COUNTING", 0));
        }
        if number("SIZES", 0) > 0 {
            return sizes(&way).await;
        }
        let clients = std::env::var("CLIENTS").unwrap_or("8".into());
        for _ in 0..number("REPEAT", 1) {
            for n in clients.split(',').map(|n| n.parse().unwrap()) {
                for case in CASES {
                    if !chosen.is_empty() && !chosen.split(',').any(|c| case.contains(c)) {
                        continue;
                    }
                    if number("TELL", 0) > 0 {
                        tell(&way, case).await;
                    } else {
                        run(&way, &pid, case, n, number("SECONDS", 4)).await;
                    }
                }
            }
        }
    });
}
