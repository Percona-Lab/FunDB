//! Measures a server by the CPU and the memory of its process:
//!
//! * `load ADDRESS PID text|prepared CONNECTIONS SECONDS`: each connection asks for one row after
//!   the other
//! * `load ADDRESS PID idle CONNECTIONS`: connections that have asked once and then wait. They
//!   come from 127.0.0.2 and the following addresses, as one address has not enough ports. Both
//!   processes need a high limit of open files.
//!
//! It works with `examples/server.rs` and with `reference/wire`.

#![allow(dead_code)] // of the client

#[path = "../tests/raw/mod.rs"]
mod raw;

use fundb_wire::protocol::command;
use raw::{Client, USUAL};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// Seconds of CPU that a process has used, by itself and in the system.
fn cpu(pid: &str) -> [f64; 2] {
    let all = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let parts: Vec<&str> = all.rsplit(')').next().unwrap().split(' ').collect();
    [12, 13].map(|i: usize| parts[i].parse::<f64>().unwrap() / 100.0)
}

/// A line of its status, in KB.
fn memory(pid: &str) -> u64 {
    let all = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = all.lines().find(|l| l.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Connects, and returns a command for a row and how long its answer is.
async fn begin(stream: TcpStream, prepared: bool) -> (TcpStream, Vec<u8>, usize) {
    stream.set_nodelay(true).unwrap();
    let mut c = Client::log_in(stream, USUAL).await;
    let (kind, data) = if prepared {
        let p = c
            .ask(
                command::STMT_PREPARE,
                b"select c from sbtest1 where id = ?",
                3,
            )
            .await;
        let id = &p[0][1..5];
        let n = 4_999_999u64.to_le_bytes();
        (
            command::STMT_EXECUTE,
            [id, &[0, 1, 0, 0, 0, 0, 1, 8, 0], &n[..]].concat(),
        )
    } else {
        (
            command::QUERY,
            b"select c from sbtest1 where id = 4999999".to_vec(),
        )
    };
    let answer = c.ask(kind, &data, 4).await;
    let size = answer.iter().map(|p| p.len() + 4).sum();
    (c.stream, raw::command(kind, &data), size)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (address, pid, what) = (&args[0], &args[1], &args[2][..]);
    let connections: usize = args[3].parse().unwrap();
    let before = memory(pid);
    if what == "idle" {
        let address = address.parse().unwrap();
        let tasks: Vec<_> = (0..16)
            .map(|n| {
                tokio::spawn(async move {
                    let mut all = vec![];
                    for i in (n..connections).step_by(16) {
                        let socket = TcpSocket::new_v4().unwrap();
                        let source = [127, 0, 0, 2 + (i / 10_000) as u8];
                        socket.bind((source, 0).into()).unwrap();
                        let stream = socket.connect(address).await.unwrap();
                        all.push(begin(stream, false).await.0);
                    }
                    all
                })
            })
            .collect();
        let mut all = vec![];
        for t in tasks {
            all.push(t.await.unwrap());
        }
        for wait in [0, 5] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let now = memory(pid);
            let each = (now - before) as f64 * 1024.0 / connections as f64;
            println!("{connections} idle: {before} KB before, {now} KB now, {each:.0} bytes each");
        }
        return;
    }
    let (count, stop) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let mut tasks = vec![];
    for _ in 0..connections {
        let stream = TcpStream::connect(address).await.unwrap();
        let (mut stream, command, size) = begin(stream, what == "prepared").await;
        let (count, stop) = (count.clone(), stop.clone());
        tasks.push(tokio::spawn(async move {
            let mut answer = vec![0; size];
            while !stop.load(Relaxed) {
                stream.write_all(&command).await.unwrap();
                stream.read_exact(&mut answer).await.unwrap();
                count.fetch_add(1, Relaxed);
            }
        }));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (start, used, done) = (Instant::now(), cpu(pid), count.load(Relaxed));
    tokio::time::sleep(Duration::from_secs(args[4].parse().unwrap())).await;
    let (time, now, done) = (start.elapsed(), cpu(pid), count.load(Relaxed) - done);
    let [own, system] = [0, 1].map(|i| (now[i] - used[i]) * 1e6 / done as f64);
    println!(
        "{what:8} {connections:4} connections: {:6.0} per second, {:5.2} µs of CPU each ({own:.2} own), {} KB",
        done as f64 / time.as_secs_f64(),
        own + system,
        memory(pid)
    );
    stop.store(true, Relaxed);
    for t in tasks {
        t.await.unwrap();
    }
}
