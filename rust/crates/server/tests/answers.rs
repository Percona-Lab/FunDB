//! Checks every answer of a server that is stopped and continued all the time, as is its
//! FoundationDB, on a machine that has more to do than it can. Some statements have a time limit,
//! and others are killed: they have to fail or to answer as without that.
//!
//! It needs FDB_CLUSTER_FILE, for a cluster with a process on this machine. ANSWERS_SECONDS says
//! for how long it runs, ANSWERS_PAUSE how many milliseconds a pause has at most, ANSWERS_BINARY
//! which server it checks if it is not the one built with it, and ANSWERS_BUSY how many threads
//! take the processors away from it.

#[path = "../../wire/tests/raw/mod.rs"]
mod raw;

use fundb_wire::protocol::command;
use raw::{Client, USUAL};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

const ROWS: u64 = 20_000;
const CLIENTS: u64 = 24;

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |s| s.parse().unwrap())
}

/// Numbers that look random.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % n
    }
}

/// What the row with this id has.
fn text(id: u64) -> String {
    format!("{id}-{}", id.wrapping_mul(0x9e37_79b9_7f4a_7c15)).repeat(3)
}

/// An answer: its rows, or the number and the text of an error.
type Answer = Result<Vec<Vec<String>>, (u16, String)>;

struct Session {
    client: Client<TcpStream>,
    statement: [u8; 4],
}

impl Session {
    async fn new(address: &str) -> Session {
        let stream = TcpStream::connect(address).await.unwrap();
        stream.set_nodelay(true).unwrap();
        let mut s = Session {
            client: Client::log_in(stream, USUAL).await,
            statement: [0; 4],
        };
        s.run("CREATE DATABASE IF NOT EXISTS answers").await;
        s.run("USE answers").await;
        s
    }

    async fn prepare(&mut self) {
        let sql = b"SELECT id, c FROM t WHERE id = ?";
        // The statement, its parameter and its two columns.
        let p = self.client.ask(command::STMT_PREPARE, sql, 4).await;
        self.statement = *p[0][1..].first_chunk().unwrap();
    }

    async fn sql(&mut self, sql: &str) -> Answer {
        let data = raw::command(command::QUERY, sql.as_bytes());
        self.client.write(&data).await;
        self.answer(|row| {
            let (mut at, mut out) = (0, vec![]);
            while at < row.len() {
                let n = row[at] as usize;
                out.push(String::from_utf8(row[at + 1..][..n].into()).unwrap());
                at += n + 1;
            }
            out
        })
        .await
    }

    /// Runs a statement that has to succeed.
    async fn run(&mut self, sql: &str) {
        let done = self.sql(sql).await;
        done.unwrap_or_else(|e| panic!("{}: {e:?}", &sql[..sql.len().min(80)]));
    }

    async fn execute(&mut self, id: u64) -> Answer {
        let given = [
            &self.statement,
            &[0, 1, 0, 0, 0, 0, 1, 8, 0][..],
            &id.to_le_bytes(),
        ];
        let data = raw::command(command::STMT_EXECUTE, &given.concat());
        self.client.write(&data).await;
        self.answer(|row| {
            let id = u32::from_le_bytes(*row[2..].first_chunk().unwrap());
            vec![id.to_string(), String::from_utf8(row[7..].into()).unwrap()]
        })
        .await
    }

    async fn answer(&mut self, read: impl Fn(&[u8]) -> Vec<String>) -> Answer {
        let failed = |p: &[u8]| (raw::error(p), String::from_utf8_lossy(&p[3..]).into());
        let first = self.client.read().await.1;
        match first[0] {
            0xff => return Err(failed(&first)),
            0 => return Ok(vec![]),
            n => {
                for _ in 0..n {
                    self.client.read().await;
                }
            }
        }
        let mut rows = vec![];
        loop {
            let p = self.client.read().await.1;
            match p[0] {
                0xff => return Err(failed(&p)),
                0xfe if p.len() < 100 => return Ok(rows),
                _ => rows.push(read(&p)),
            }
        }
    }
}

/// A server, which ends with this.
struct Server(Child, String);

impl Server {
    fn new() -> Server {
        let usual = env!("CARGO_BIN_EXE_fundb").to_string();
        let keyspace = format!("answers-{}", std::process::id());
        let mut child = Command::new(std::env::var("ANSWERS_BINARY").unwrap_or(usual))
            .args(["-listen", "127.0.0.1:0", "-user", "lean"])
            .args(["-keyspace", &keyspace])
            .env_remove("FUNDB_PASSWORD")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = loop {
            let line = lines.next().expect("the server has ended").unwrap();
            if let Some((_, a)) = line.split_once("ready for connections on ") {
                break a.to_string();
            }
        };
        std::thread::spawn(move || lines.for_each(|l| eprintln!("server: {}", l.unwrap())));
        Server(child, address)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn signal(what: &str, pid: u32) {
    let done = Command::new("kill").args([what, &pid.to_string()]).status();
    assert!(done.unwrap().success(), "{what} {pid}");
}

/// The process of FoundationDB with this cluster file.
fn foundationdb(file: &str) -> Option<u32> {
    std::fs::read_dir("/proc").unwrap().find_map(|d| {
        let d = d.ok()?;
        let line = std::fs::read(d.path().join("cmdline")).ok()?;
        let mut words = line.split(|b| *b == 0);
        let is = words.next()?.ends_with(b"fdbserver") && words.any(|w| w == file.as_bytes());
        is.then(|| d.file_name().to_str()?.parse().ok())?
    })
}

/// What all clients share.
#[derive(Default)]
struct Found {
    done: AtomicU64,
    wrong: AtomicU64,
    /// Statements that were killed or had no time left.
    stopped: AtomicU64,
    /// Errors, and how many there were of each.
    errors: Mutex<BTreeMap<String, u64>>,
    /// How many milliseconds the slowest answer took.
    slowest: AtomicU64,
    stop: AtomicBool,
}

impl Found {
    fn check(&self, what: &str, got: Answer, want: &[Vec<String>]) {
        self.done.fetch_add(1, Relaxed);
        match got {
            Ok(rows) if rows == want => {}
            Ok(rows) => {
                if self.wrong.fetch_add(1, Relaxed) < 20 {
                    eprintln!("WRONG: {what}: {rows:?} and not {want:?}");
                }
            }
            Err((1317 | 3024, _)) => {
                self.stopped.fetch_add(1, Relaxed);
            }
            Err((code, text)) => {
                let mut all = self.errors.lock().unwrap();
                *all.entry(format!("{code} {text}")).or_default() += 1;
            }
        }
    }
}

async fn client(address: String, me: u64, found: Arc<Found>) {
    let mut s = Session::new(&address).await;
    s.prepare().await;
    let mut random = Random(me * 7919 + 1);
    let row = |id: u64| vec![id.to_string(), text(id)];
    let mut mine = 0;
    let mut begin = Instant::now();
    while !found.stop.load(Relaxed) {
        let took = std::mem::replace(&mut begin, Instant::now()).elapsed();
        found.slowest.fetch_max(took.as_millis() as u64, Relaxed);
        let id = random.below(ROWS) + 1;
        match random.below(20) {
            0 => {
                // What it has written itself before.
                let sql = format!("UPDATE own SET n = {} WHERE id = {me}", mine + 1);
                match s.sql(&sql).await {
                    Ok(_) => mine += 1,
                    Err(e) => {
                        found.check(&sql, Err(e), &[]);
                        let sql = format!("SELECT n FROM own WHERE id = {me}");
                        mine = loop {
                            match s.sql(&sql).await {
                                Ok(all) => break all[0][0].parse().unwrap(),
                                Err(e) => found.check(&sql, Err(e), &[]),
                            }
                        };
                    }
                }
            }
            1 | 2 => {
                let sql = format!("SELECT n FROM own WHERE id = {me}");
                let got = s.sql(&sql).await;
                found.check(&sql, got, &[vec![mine.to_string()]]);
            }
            3 => {
                let to = (id + 99).min(ROWS);
                let sql = format!(
                    "SELECT COUNT(*), MIN(id), MAX(id) FROM t WHERE id BETWEEN {id} AND {to}"
                );
                let got = s.sql(&sql).await;
                let want = [to - id + 1, id, to].map(|n| n.to_string()).to_vec();
                found.check(&sql, got, &[want]);
            }
            4 => {
                let hint = "/*+ MAX_EXECUTION_TIME(2) */";
                let sql = format!("SELECT {hint} id, c FROM t WHERE id = {id}");
                let got = s.sql(&sql).await;
                found.check(&sql, got, &[row(id)]);
            }
            5..10 => {
                let sql = format!("SELECT id, c FROM t WHERE id = {id}");
                let got = s.sql(&sql).await;
                found.check(&sql, got, &[row(id)]);
            }
            _ => {
                let got = s.execute(id).await;
                found.check(&format!("prepared, {id}"), got, &[row(id)]);
            }
        }
    }
}

/// Kills statements of all others.
async fn killer(address: String, found: Arc<Found>) {
    let mut s = Session::new(&address).await;
    let all = s.sql("SELECT id FROM performance_schema.processlist WHERE id <> CONNECTION_ID()");
    let all = all.await.unwrap();
    let mut random = Random(99);
    while !found.stop.load(Relaxed) {
        let id = &all[random.below(all.len() as u64) as usize][0];
        let done = s.sql(&format!("KILL QUERY {id}")).await;
        // The session that made the table has ended.
        assert!(
            !matches!(&done, Err((code, _)) if *code != 1094),
            "{done:?}"
        );
        tokio::time::sleep(Duration::from_millis(random.below(10) + 1)).await;
    }
}

#[test]
fn right_while_paused() {
    let Ok(file) = std::env::var("FDB_CLUSTER_FILE") else {
        return eprintln!("skipped, as FDB_CLUSTER_FILE is not set");
    };
    let server = Server::new();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut s = Session::new(&server.1).await;
        s.run("CREATE TABLE t (id INT PRIMARY KEY, c VARCHAR(200) NOT NULL)")
            .await;
        s.run("CREATE TABLE own (id INT PRIMARY KEY, n INT NOT NULL)")
            .await;
        for from in (1..=ROWS).step_by(1000) {
            let rows = (from..from + 1000).map(|id| format!("({id},'{}')", text(id)));
            let rows = rows.collect::<Vec<_>>().join(",");
            s.run(&format!("INSERT INTO t VALUES {rows}")).await;
        }
        let rows = (0..CLIENTS).map(|n| format!("({n},0)"));
        let rows = rows.collect::<Vec<_>>().join(",");
        s.run(&format!("INSERT INTO own VALUES {rows}")).await;
    });

    let found = Arc::new(Found::default());
    let clients: Vec<_> = (0..CLIENTS)
        .map(|n| runtime.spawn(client(server.1.clone(), n, found.clone())))
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    let killer = runtime.spawn(killer(server.1.clone(), found.clone()));
    let cores = std::thread::available_parallelism().unwrap().get() as u64;
    for _ in 0..number("ANSWERS_BUSY", 2 * cores) {
        let found = found.clone();
        std::thread::spawn(move || {
            while !found.stop.load(Relaxed) {
                std::hint::spin_loop();
            }
        });
    }
    let processes: Vec<u32> = foundationdb(&file)
        .into_iter()
        .chain([server.0.id()])
        .collect();
    let most = number("ANSWERS_PAUSE", 1500);
    let end = Instant::now() + Duration::from_secs(number("ANSWERS_SECONDS", 15));
    let (mut random, mut pauses) = (Random(4711), 0);
    let mut sleep = |most: u64| {
        // Short ones are as likely as long ones.
        let most = random.below(most) + 1;
        std::thread::sleep(Duration::from_millis(random.below(most) + 1));
        random.below(1 << 20) as usize
    };
    while Instant::now() < end && !clients.iter().any(|c| c.is_finished()) {
        let pid = processes[sleep(500) % processes.len()];
        if most > 0 {
            signal("-STOP", pid);
            sleep(most);
            signal("-CONT", pid);
            pauses += 1;
        }
    }
    found.stop.store(true, Relaxed);
    runtime.block_on(async {
        for c in clients {
            c.await.unwrap();
        }
        killer.await.unwrap();
    });
    let (done, wrong) = (found.done.load(Relaxed), found.wrong.load(Relaxed));
    let errors = found.errors.lock().unwrap();
    let stopped = found.stopped.load(Relaxed);
    let slowest = found.slowest.load(Relaxed);
    eprintln!(
        "{done} answers, {wrong} of them wrong, {stopped} stopped, {pauses} pauses, slowest {slowest} ms, \
         errors: {errors:?}"
    );
    assert!(done > stopped && stopped > 0 && wrong == 0 && errors.is_empty());
}
