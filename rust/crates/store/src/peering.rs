//! What servers that share their locks tell each other, see `peers.rs`.
//!
//! A server connects to each other one whose locks it needs, and that one answers. A message is
//! its length in 4 bytes, its kind in one, and numbers of 8 bytes. An answer has the number of
//! the question and more numbers. Answers can come in any order.

use crate::failure::Failure;
use crate::locks::{Hold, Holder, Stop, new_holder};
use crate::peers::{CIRCLE, GRANTED, Id, PATIENCE, Peers, TAKEN, Token, locked, take};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{OwnedMutexGuard, mpsc, oneshot};
use tokio::time::timeout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// The token of the server that is asked, and who asks.
    Hello,
    /// Question, transaction, whether it shares the locks and whether it waits, names of locks.
    /// The answer is a state and the versions of `Latest`.
    Lock,
    /// Transaction, version of its commit.
    Release,
    /// A question that is not of interest any more.
    Cancel,
    /// Question, transaction of the server that is asked: at which servers does it wait?
    Waits,
    /// Question, transaction, its server: for whom does it wait here? An answer has pairs.
    Blockers,
    /// A transaction that is to look whether it is in a circle.
    Look,
    Answer,
}

impl Kind {
    fn of(b: u8) -> Option<Kind> {
        use Kind::*;
        let all = [Hello, Lock, Release, Cancel, Waits, Blockers, Look, Answer];
        all.get(b as usize).copied()
    }
}

/// The most numbers of a message.
const LONGEST: usize = 1 << 17;
/// Messages on their way out. Whoever does not take them is treated as gone.
const QUEUE: usize = 1 << 16;
/// As good as no limit: who asks has a limit of its own.
const LONG: Duration = Duration::from_secs(365 * 86_400);

fn message(kind: Kind, first: Option<u64>, numbers: &[u64]) -> Vec<u8> {
    let n = numbers.len() + first.iter().len();
    let mut b = Vec::with_capacity(5 + 8 * n);
    b.extend((n as u32).to_be_bytes());
    b.push(kind as u8);
    for n in first.iter().chain(numbers) {
        b.extend(n.to_be_bytes());
    }
    b
}

async fn read(r: &mut BufReader<OwnedReadHalf>) -> io::Result<(Kind, Vec<u64>)> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let mut head = [0; 5];
    r.read_exact(&mut head).await?;
    let [len @ .., kind] = head;
    let n = u32::from_be_bytes(len) as usize;
    let kind = Kind::of(kind).filter(|_| n <= LONGEST).ok_or_else(bad)?;
    let mut numbers = vec![0; n];
    for n in &mut numbers {
        *n = r.read_u64().await?;
    }
    Ok((kind, numbers))
}

/// Sends what comes together as one packet.
async fn write(mut w: OwnedWriteHalf, mut out: mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
    let (mut list, mut b) = (vec![], vec![]);
    while out.recv_many(&mut list, 256).await > 0 {
        b.clear();
        list.drain(..).for_each(|m| b.extend(m));
        w.write_all(&b).await?;
    }
    Ok(())
}

/// A connection that asks.
pub(crate) struct Conn {
    out: mpsc::Sender<Vec<u8>>,
    next: AtomicU64,
    /// Nothing once the connection has ended.
    answers: Mutex<Option<HashMap<u64, oneshot::Sender<Vec<u64>>>>>,
    over: Stop,
}

impl Conn {
    pub async fn connect(address: &str, token: &Token, own: u64) -> io::Result<Arc<Conn>> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let (r, mut w) = stream.into_split();
        w.write_all(&message(Kind::Hello, Some(own), token)).await?;
        let (out, rest) = mpsc::channel(QUEUE);
        let conn = Arc::new(Conn {
            out,
            next: AtomicU64::new(0),
            answers: Mutex::new(Some(HashMap::new())),
            over: Stop::default(),
        });
        let c = conn.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = write(w, rest) => {}
                _ = c.listen(r) => {}
                () = c.over.stopped() => {}
            }
            c.end();
        });
        Ok(conn)
    }

    async fn listen(&self, r: OwnedReadHalf) -> io::Result<()> {
        let mut r = BufReader::new(r);
        loop {
            let (_, mut numbers) = read(&mut r).await?;
            if numbers.is_empty() {
                continue;
            }
            let question = numbers.remove(0);
            let asked = locked(&self.answers)
                .as_mut()
                .and_then(|a| a.remove(&question));
            if let Some(a) = asked {
                let _ = a.send(numbers);
            }
        }
    }

    pub fn has_ended(&self) -> bool {
        self.over.is_stopped()
    }

    /// Ends the connection. Nobody gets an answer any more.
    pub fn end(&self) {
        self.over.stop();
        locked(&self.answers).take();
    }

    pub fn tell(&self, kind: Kind, numbers: &[u64]) {
        self.send(message(kind, None, numbers));
    }

    fn send(&self, m: Vec<u8>) {
        if self.out.try_send(m).is_err() {
            self.end();
        }
    }

    /// Asks something, and returns nothing if there is no connection any more. If the future is
    /// dropped, the other server learns that nobody waits for the answer.
    pub async fn ask(&self, kind: Kind, numbers: &[u64]) -> Option<Vec<u64>> {
        let number = self.next.fetch_add(1, Relaxed);
        let (tell, answer) = oneshot::channel();
        locked(&self.answers).as_mut()?.insert(number, tell);
        self.send(message(kind, Some(number), numbers));
        let asked = Asked(self, number);
        let answer = answer.await.ok();
        std::mem::forget(asked);
        answer
    }
}

struct Asked<'a>(&'a Conn, u64);

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if let Some(a) = locked(&self.0.answers).as_mut() {
            a.remove(&self.1);
        }
        self.0.tell(Kind::Cancel, &[self.1]);
    }
}

/// A server at the other end of a connection that was accepted.
struct Guest {
    peers: Arc<Peers>,
    server: u64,
    out: mpsc::Sender<Vec<u8>>,
    holders: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<Holder>>>>,
    /// The questions for which somebody waits.
    questions: Mutex<HashMap<u64, Stop>>,
    over: Stop,
}

/// Serves another server until it goes away. It loses its locks then.
pub(crate) async fn serve(peers: Arc<Peers>, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let (r, w) = stream.into_split();
    let mut r = BufReader::new(r);
    let Ok(Ok((Kind::Hello, hello))) = timeout(PATIENCE, read(&mut r)).await else {
        return;
    };
    let Some((&server, token)) = hello.split_first() else {
        return;
    };
    // This takes the same time wherever they differ.
    let differ = token.iter().zip(&peers.token).map(|(a, b)| a ^ b);
    if token.len() != peers.token.len() || differ.fold(0, |a, b| a | b) != 0 {
        return;
    }
    let (out, rest) = mpsc::channel(QUEUE);
    let guest = Arc::new(Guest {
        peers,
        server,
        out,
        holders: Mutex::default(),
        questions: Mutex::default(),
        over: Stop::default(),
    });
    locked(&guest.peers.visitors).push((server, guest.over.clone()));
    tokio::select! {
        _ = write(w, rest) => {}
        _ = guest.listen(&mut r) => {}
        () = guest.over.stopped() => {}
    }
    guest.over.stop();
    let same = |v: &(u64, Stop)| v.1.is(&guest.over);
    locked(&guest.peers.visitors).retain(|v| !same(v));
    for (_, stop) in locked(&guest.questions).drain() {
        stop.stop();
    }
    let all: Vec<u64> = locked(&guest.holders).keys().copied().collect();
    for number in all {
        guest.release(number, 0);
    }
}

impl Guest {
    async fn listen(self: &Arc<Self>, r: &mut BufReader<OwnedReadHalf>) -> io::Result<()> {
        loop {
            let (kind, numbers) = read(r).await?;
            match (kind, &numbers[..]) {
                (Kind::Lock, &[question, number, shared, wait, ref names @ ..]) => {
                    let how = match shared {
                        0 => Hold::Alone,
                        _ => Hold::Shared,
                    };
                    self.lock(question, number, how, wait != 0, names);
                }
                (Kind::Release, &[number, version]) => self.release(number, version as i64),
                (Kind::Cancel, [question]) => {
                    if let Some(stop) = locked(&self.questions).remove(question) {
                        stop.stop();
                    }
                }
                (Kind::Waits, &[question, number]) => {
                    self.answer(question, &self.peers.waits_at(number));
                }
                (Kind::Blockers, &[question, number, server]) => {
                    let list = self.peers.blockers_here(Id { number, server });
                    let list: Vec<u64> = list.iter().flat_map(|i| [i.number, i.server]).collect();
                    self.answer(question, &list);
                }
                (Kind::Look, &[number]) => {
                    let server = self.peers.id;
                    self.peers.look(Id { number, server }).await;
                }
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    }

    fn answer(&self, question: u64, numbers: &[u64]) {
        let m = message(Kind::Answer, Some(question), numbers);
        if self.out.try_send(m).is_err() {
            self.over.stop();
        }
    }

    fn lock(self: &Arc<Self>, question: u64, number: u64, how: Hold, wait: bool, names: &[u64]) {
        let new = || {
            let h = Holder::new(new_holder());
            let id = Id {
                number,
                server: self.server,
            };
            locked(&self.peers.guests).insert(h.id, id);
            Arc::new(tokio::sync::Mutex::new(h))
        };
        let holder = (locked(&self.holders).entry(number))
            .or_insert_with(new)
            .clone();
        // Most are free.
        let mut done = 0;
        let mut latest = [GRANTED, 0, 0];
        if let Ok(mut h) = holder.clone().try_lock_owned() {
            let locks = &self.peers.locks;
            for &name in names {
                if !locks.take(&mut h, name, how) {
                    break;
                }
                done += 1;
                latest[1] = latest[1].max(locks.latest(name, Hold::Alone) as u64);
                latest[2] = latest[2].max(locks.latest(name, Hold::Shared) as u64);
            }
            if done == names.len() || !wait {
                let taken = [TAKEN, 0, 0];
                let all = done == names.len();
                return self.answer(question, if all { &latest } else { &taken });
            }
        }
        let stop = Stop::default();
        locked(&self.questions).insert(question, stop.clone());
        let (own, names) = (self.clone(), names[done..].to_vec());
        tokio::spawn(async move {
            let until = Some(Instant::now() + LONG);
            let mut h = holder.lock_owned().await;
            let got = match stop.is_stopped() {
                // What it took now would never be given up.
                true => Err(Failure::Interrupted),
                false => take(&own.peers.locks, &mut h, &names, how, until, &stop).await,
            };
            drop(h);
            locked(&own.questions).remove(&question);
            match got {
                Ok(l) => {
                    latest[1] = latest[1].max(l.alone as u64);
                    latest[2] = latest[2].max(l.shared as u64);
                    own.answer(question, &latest);
                }
                Err(Failure::Deadlock) => own.answer(question, &[CIRCLE, 0, 0]),
                // Nobody waits for the answer.
                Err(_) => {}
            }
        });
    }

    fn release(&self, number: u64, version: i64) {
        let Some(holder) = locked(&self.holders).remove(&number) else {
            return;
        };
        let peers = self.peers.clone();
        let end = move |mut h: OwnedMutexGuard<Holder>| {
            peers.locks.release(&mut h, version);
            locked(&peers.guests).remove(&h.id);
        };
        match holder.clone().try_lock_owned() {
            Ok(h) => end(h),
            // A question was withdrawn a moment ago.
            Err(_) => {
                tokio::spawn(async move { end(holder.lock_owned().await) });
            }
        }
    }
}
