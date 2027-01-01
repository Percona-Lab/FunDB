//! Servers that share their locks of rows.
//!
//! Each lock belongs to one server, which the hash of its key and the list of servers tell, and
//! the others ask that one for it. So a lock costs a round trip between servers, or none if it
//! belongs to the server itself. The list is in FoundationDB. Servers renew their entry, whose
//! age is measured in versions, as these are the clock that all have:
//!
//! ```text
//! (ks, "v", id)     until which version the server is there, its token, its address
//! ```
//!
//! Nothing here has to be reliable, see `locks.rs`. If a server cannot be reached, transactions go
//! on without its locks, and the next ones get them from the server that would have them if the
//! first one was not there. If two servers disagree about the list, a lock can be had twice. Some
//! transactions fail then that could have waited.
//!
//! A server finds most deadlocks by itself, in its own locks. For others, whoever waits follows
//! from server to server who waits for whom, soon after it began to wait and then from time to
//! time. In a circle the last transaction gives up, by its number. Who finds the circle tells
//! the server of that one to look too, so that all come to the same conclusion.

use crate::database::{Database, Engine};
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::KeyRange;
use crate::locks::{Hold, Holder, Latest, Locks, SharedLocks, Stop, Who, random};
use crate::peering::{Conn, Kind, serve};
use fundb_fdb as fdb;
use std::collections::{HashMap, HashSet};
use std::future::{Future, poll_fn};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

/// How often a server renews its entry, and for how many versions it counts.
const RENEWAL: Duration = Duration::from_secs(1);
const LEASE: i64 = 10_000_000;
/// The longest time to connect, and for answers that need no waiting.
pub(crate) const PATIENCE: Duration = Duration::from_secs(2);
/// The time between two searches for a deadlock.
const LOOKS: Duration = Duration::from_secs(1);
/// How many transactions one of them looks at.
const MANY: usize = 10_000;
/// How many locks one message asks for.
const NAMES: usize = 10_000;
/// What the entries look like and what servers tell each other. Those with another one are not
/// seen.
const PROTOCOL: u8 = 1;

pub(crate) type Token = [u64; 4];

/// A transaction among those of all servers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Id {
    pub number: u64,
    pub server: u64,
}

pub(crate) fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Another server, to which this one connects when it has to.
struct Member {
    id: u64,
    /// None for this server.
    way: Option<Way>,
}

struct Way {
    address: String,
    token: Token,
    conn: Mutex<Option<Arc<Conn>>>,
    /// Held by whoever connects.
    line: tokio::sync::Mutex<()>,
    /// It could not be reached. This is tried again from time to time.
    down: AtomicBool,
    /// See `Peers::lost`.
    lost: Arc<AtomicU64>,
}

impl Way {
    fn open(&self) -> Option<Arc<Conn>> {
        locked(&self.conn).clone().filter(|c| !c.has_ended())
    }

    async fn connect(&self, own: u64) -> Option<Arc<Conn>> {
        if let Some(c) = self.open() {
            return Some(c);
        }
        let _line = self.line.lock().await;
        if let Some(c) = self.open() {
            return Some(c);
        }
        if self.down.load(Relaxed) {
            return None;
        }
        if locked(&self.conn).is_some() {
            self.lost.fetch_add(1, Relaxed); // it has ended
        }
        self.try_to_connect(own).await
    }

    async fn try_to_connect(&self, own: u64) -> Option<Arc<Conn>> {
        let way = Conn::connect(&self.address, &self.token, own);
        let conn = timeout(PATIENCE, way).await.ok().and_then(|c| c.ok());
        if conn.is_none() && !self.down.swap(true, Relaxed) {
            self.lost.fetch_add(1, Relaxed);
        }
        self.down.store(conn.is_none(), Relaxed);
        locked(&self.conn).clone_from(&conn);
        conn
    }

    fn close(&self) {
        if let Some(c) = locked(&self.conn).take() {
            c.end();
        }
    }
}

/// A transaction of this server.
struct Own {
    /// What it has among the locks of this server.
    here: tokio::sync::Mutex<Holder>,
    asked: Mutex<Asked>,
    /// Somebody has found it in a circle.
    look: Notify,
}

#[derive(Default)]
struct Asked {
    /// The servers that can have given it locks.
    conns: Vec<Arc<Conn>>,
    /// Those whose answer it waits for, which can be this one.
    now: Vec<u64>,
}

/// The locks of all servers of an instance.
pub struct Peers {
    engine: Weak<Engine>,
    pub(crate) id: u64,
    pub(crate) token: Token,
    address: String,
    pub(crate) locks: Arc<Locks>,
    members: Mutex<Arc<Vec<Member>>>,
    own: Mutex<HashMap<u64, Arc<Own>>>,
    /// The transactions of other servers by the number that they have among the locks here.
    pub(crate) guests: Mutex<HashMap<u64, Id>>,
    /// The connections of other servers.
    pub(crate) visitors: Mutex<Vec<(u64, Stop)>>,
    /// How long it takes to look for a circle, in microseconds on average.
    looks: AtomicU64,
    lost: Arc<AtomicU64>,
    left: Stop,
}

impl Database {
    /// Shares the locks of this server with the others of the instance from now on. They reach it
    /// at `address`, where it listens.
    pub async fn join(&self, listener: TcpListener, address: &str) -> Result<Arc<Peers>> {
        let peers = Arc::new(Peers {
            engine: Arc::downgrade(&self.0),
            id: random() | 1,
            token: std::array::from_fn(|_| random()),
            address: address.into(),
            locks: self.0.locks.clone(),
            members: Mutex::default(),
            own: Mutex::default(),
            guests: Mutex::default(),
            visitors: Mutex::default(),
            looks: AtomicU64::new(0),
            lost: Arc::default(),
            left: Stop::default(),
        });
        peers.renew().await?;
        if self.0.shared_locks.set(peers.clone()).is_err() {
            return Err(Failure::Other(Arc::from(Box::<
                dyn std::error::Error + Send + Sync,
            >::from(
                "this server shares its locks already",
            ))));
        }
        let (weak, left) = (Arc::downgrade(&peers), peers.left.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = accept(&weak, listener) => {}
                () = keep(&weak) => {}
                () = left.stopped() => {}
            }
        });
        Ok(peers)
    }
}

async fn keep(peers: &Weak<Peers>) {
    loop {
        sleep(RENEWAL).await;
        let Some(p) = peers.upgrade() else { return };
        // If that fails for long, others take the server for gone, and nothing else happens.
        let _ = p.renew().await;
        tokio::spawn(async move {
            let members = p.members();
            let ways = members.iter().filter_map(|m| m.way.as_ref());
            for way in ways.filter(|w| w.down.load(Relaxed)) {
                if let Ok(_line) = way.line.try_lock() {
                    way.try_to_connect(p.id).await;
                }
            }
        });
    }
}

async fn accept(peers: &Weak<Peers>, listener: TcpListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            sleep(Duration::from_millis(50)).await;
            continue;
        };
        let Some(p) = peers.upgrade() else { return };
        tokio::spawn(serve(p, stream));
    }
}

impl Peers {
    fn members(&self) -> Arc<Vec<Member>> {
        locked(&self.members).clone()
    }

    /// How many servers share their locks.
    pub fn count(&self) -> usize {
        self.members().len()
    }

    /// How often this server has lost another one. For a moment the two can disagree about who has
    /// a lock then, so that somebody fails without need.
    pub fn lost(&self) -> u64 {
        self.lost.load(Relaxed)
    }

    /// Stops at once without a word to the others, as if the server was gone.
    pub fn vanish(&self) {
        self.left.stop();
        for m in self.members().iter() {
            m.way.iter().for_each(Way::close);
        }
        for (_, stop) in locked(&self.visitors).drain(..) {
            stop.stop();
        }
        *locked(&self.members) = Arc::new(vec![Member {
            id: self.id,
            way: None,
        }]);
    }

    /// Tells the others that this server ends.
    pub async fn leave(&self) -> Result<()> {
        self.vanish();
        let Some(engine) = self.engine.upgrade() else {
            return Ok(());
        };
        let db = Database(engine, None);
        crate::update!(db, t, {
            t.set(&key!(db.0.ks, "v", self.id as i64), None);
            Ok(())
        })
    }

    /// Renews the entry of this server and reads those of all.
    async fn renew(&self) -> Result<()> {
        let Some(engine) = self.engine.upgrade() else {
            return Ok(());
        };
        let db = Database(engine, None);
        let all = key!(db.0.ks, "v");
        let found = crate::update!(db, t, {
            let now = t.tr.read_version().await?;
            let r = KeyRange::below(&all);
            let rows =
                t.tr.snapshot()
                    .get_range(&r.begin, &r.end, fdb::RangeOptions::all());
            let mut found: HashMap<u64, (Token, String)> = HashMap::new();
            for kv in rows.collect().await?.iter() {
                match read_entry(&all, kv.key, kv.value) {
                    Some((id, until, token, address)) if until >= now => {
                        found.insert(id, (token, address));
                    }
                    Some(_) => t.set(kv.key, None),
                    None => {}
                }
            }
            let mut entry = vec![PROTOCOL];
            entry.extend((now + LEASE).to_be_bytes());
            entry.extend(self.token.iter().flat_map(|n| n.to_be_bytes()));
            entry.extend(self.address.as_bytes());
            t.set(&key!(db.0.ks, "v", self.id as i64), Some(&entry));
            Ok(found)
        })?;
        self.meet(found);
        Ok(())
    }

    /// Takes the list of the servers that are there.
    fn meet(&self, mut found: HashMap<u64, (Token, String)>) {
        let mut members = locked(&self.members);
        if self.left.is_stopped() {
            return;
        }
        found.remove(&self.id);
        let known = |id: u64| members.iter().any(|m| m.id == id);
        if !members.is_empty()
            && members.len() == found.len() + 1
            && found.keys().all(|&id| known(id))
        {
            return;
        }
        for m in members.iter().filter(|m| !found.contains_key(&m.id)) {
            m.way.iter().for_each(Way::close);
            // It could also be that only the other way is cut.
            let mut visitors = locked(&self.visitors);
            for (_, stop) in visitors.iter().filter(|v| v.0 == m.id) {
                stop.stop();
            }
            visitors.retain(|v| v.0 != m.id);
        }
        let gone = |m: &&Member| m.id != self.id && !found.contains_key(&m.id);
        let gone = members.iter().filter(gone).count();
        self.lost.fetch_add(gone as u64, Relaxed);
        let mut list = vec![Member {
            id: self.id,
            way: None,
        }];
        for (id, (token, address)) in found {
            let old = members.iter().find(|m| m.id == id);
            let old = old.and_then(|m| m.way.as_ref());
            let conn = old.and_then(Way::open);
            let down = old.is_some_and(|w| w.down.load(Relaxed));
            list.push(Member {
                id,
                way: Some(Way {
                    address,
                    token,
                    conn: Mutex::new(conn),
                    line: tokio::sync::Mutex::default(),
                    down: AtomicBool::new(down),
                    lost: self.lost.clone(),
                }),
            });
        }
        *members = Arc::new(list);
    }

    fn own(&self, who: Who) -> Arc<Own> {
        let new = || {
            let mut h = Holder::new(who.id);
            h.session = who.session;
            Arc::new(Own {
                here: tokio::sync::Mutex::new(h),
                asked: Mutex::default(),
                look: Notify::new(),
            })
        };
        locked(&self.own).entry(who.id).or_insert_with(new).clone()
    }

    async fn get(
        &self,
        who: Who,
        names: &[u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &Stop,
    ) -> Result<Latest> {
        let (own, members) = (self.own(who), self.members());
        if members.len() == 1 {
            return self.get_here(&own, names, how, wait, stop).await;
        }
        let mut of: Vec<(usize, Vec<u64>)> = vec![];
        for &name in names {
            let m = owner(&members, name);
            match of.iter_mut().find(|(i, _)| *i == m) {
                Some((_, list)) => list.push(name),
                None => of.push((m, vec![name])),
            }
        }
        let servers = of.iter().map(|(i, _)| members[*i].id);
        let _waiting = wait.map(|_| Waiting::new(&own, servers));
        let mut parts: Vec<Part> = vec![];
        for (i, names) in &of {
            let (own, member) = (&own, &members[*i]);
            parts.push(Box::pin(async move {
                let got = match &member.way {
                    None => self.get_here(own, names, how, wait, stop).await?,
                    Some(way) => self.get_there(who, own, way, names, how, wait).await?,
                };
                locked(&own.asked).now.retain(|&s| s != member.id);
                Ok(got)
            }));
        }
        let mut latest = Latest::default();
        let mut all = std::pin::pin!(poll_fn(|cx| {
            let mut i = 0;
            while i < parts.len() {
                match parts[i].as_mut().poll(cx) {
                    Poll::Pending => i += 1,
                    Poll::Ready(Ok(l)) => {
                        latest.alone = latest.alone.max(l.alone);
                        latest.shared = latest.shared.max(l.shared);
                        drop(parts.swap_remove(i));
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                }
            }
            match parts.is_empty() {
                true => Poll::Ready(Ok(latest)),
                false => Poll::Pending,
            }
        }));
        let Some(until) = wait else {
            return all.await;
        };
        // Most get the lock before that, so that the search costs little.
        let usual = Duration::from_micros(self.looks.load(Relaxed));
        let mut next = (4 * usual).clamp(Duration::from_millis(1), LOOKS);
        loop {
            tokio::select! {
                biased;
                done = &mut all => return done,
                () = stop.stopped() => return Err(Failure::Interrupted),
                () = tokio::time::sleep_until(until.into()) => return Err(Failure::LockTimeout),
                () = own.look.notified() => {}
                () = sleep(next) => next = (4 * next).min(LOOKS),
            }
            let me = Id {
                number: who.id,
                server: self.id,
            };
            if self.is_victim(me).await {
                return Err(Failure::Deadlock);
            }
        }
    }

    async fn get_here(
        &self,
        own: &Own,
        names: &[u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &Stop,
    ) -> Result<Latest> {
        let mut h = own.here.lock().await;
        take(&self.locks, &mut h, names, how, wait, stop).await
    }

    async fn get_there(
        &self,
        who: Who,
        own: &Own,
        way: &Way,
        names: &[u64],
        how: Hold,
        wait: Option<Instant>,
    ) -> Result<Latest> {
        let mut latest = Latest::default();
        let Some(conn) = way.connect(self.id).await else {
            return Ok(latest);
        };
        {
            let conns = &mut locked(&own.asked).conns;
            if !conns.iter().any(|c| Arc::ptr_eq(c, &conn)) {
                conns.push(conn.clone());
            }
        }
        for names in names.chunks(NAMES) {
            let mut ask = vec![who.id, (how == Hold::Shared) as u64, wait.is_some() as u64];
            ask.extend(names);
            let answer = conn.ask(Kind::Lock, &ask);
            let answer = match wait {
                Some(_) => answer.await,
                None => timeout(PATIENCE, answer).await.unwrap_or_default(),
            };
            match answer.as_deref() {
                Some(&[GRANTED, alone, shared]) => {
                    latest.alone = latest.alone.max(alone as i64);
                    latest.shared = latest.shared.max(shared as i64);
                }
                Some([TAKEN, ..]) => return Err(Failure::NoWait),
                Some([CIRCLE, ..]) => return Err(Failure::Deadlock),
                // It goes on without the lock.
                _ => return Ok(latest),
            }
        }
        Ok(latest)
    }

    /// Whether a transaction of this server waits for itself and is the one to give up.
    async fn is_victim(&self, id: Id) -> bool {
        let begin = Instant::now();
        let mut victim = None;
        // Locks change hands meanwhile. What is there twice is real.
        for _ in 0..2 {
            let found = timeout(PATIENCE, self.circle(id)).await.ok().flatten();
            if found.is_none() || victim.is_some() && victim != found {
                victim = None;
                break;
            }
            victim = found;
        }
        let took = begin.elapsed().as_micros() as u64;
        let usual = self.looks.load(Relaxed);
        self.looks.store((7 * usual + took).div_ceil(8), Relaxed);
        match victim {
            None => false,
            Some(v) if v == id => true,
            Some(v) => {
                self.look(v).await;
                false
            }
        }
    }

    /// Has a transaction look whether it is in a circle.
    pub(crate) async fn look(&self, id: Id) {
        if id.server == self.id {
            if let Some(own) = locked(&self.own).get(&id.number) {
                own.look.notify_one();
            }
        } else if let Some(conn) = self.connection(id.server).await {
            conn.tell(Kind::Look, &[id.number]);
        }
    }

    async fn connection(&self, server: u64) -> Option<Arc<Conn>> {
        let members = self.members();
        let m = members.iter().find(|m| m.id == server)?;
        m.way.as_ref()?.connect(self.id).await
    }

    /// Looks for the shortest circle that a transaction is in, and returns the last of those in
    /// it.
    async fn circle(&self, id: Id) -> Option<Id> {
        let mut before: HashMap<Id, Id> = HashMap::new();
        let mut level = vec![id];
        while !level.is_empty() && before.len() < MANY {
            let asks = level.iter().map(|&x| self.blockers(x));
            let found = together(asks.map(Box::pin).collect()).await;
            let mut next = vec![];
            for (from, list) in level.iter().zip(found) {
                for to in list {
                    if to == id {
                        let (mut last, mut at) = (id, *from);
                        while at != id {
                            last = last.max(at);
                            at = *before.get(&at)?;
                        }
                        return Some(last);
                    }
                    if let std::collections::hash_map::Entry::Vacant(e) = before.entry(to) {
                        e.insert(*from);
                        next.push(to);
                    }
                }
            }
            level = next;
        }
        None
    }

    /// The transactions that another one waits for.
    async fn blockers(&self, id: Id) -> HashSet<Id> {
        let servers = match id.server == self.id {
            true => self.waits_at(id.number),
            false => match self.connection(id.server).await {
                Some(c) => c.ask(Kind::Waits, &[id.number]).await.unwrap_or_default(),
                None => vec![],
            },
        };
        let mut out = HashSet::new();
        for s in servers {
            if s == self.id {
                out.extend(self.blockers_here(id));
            } else if let Some(c) = self.connection(s).await {
                let list = c.ask(Kind::Blockers, &[id.number, id.server]).await;
                let list = list.unwrap_or_default();
                out.extend(
                    list.as_chunks()
                        .0
                        .iter()
                        .map(|&[number, server]| Id { number, server }),
                );
            }
        }
        out.remove(&id);
        out
    }

    /// At which servers a transaction of this one waits.
    pub(crate) fn waits_at(&self, number: u64) -> Vec<u64> {
        let own = locked(&self.own).get(&number).cloned();
        own.map_or(vec![], |o| locked(&o.asked).now.clone())
    }

    /// Whom a transaction waits for among the locks of this server.
    pub(crate) fn blockers_here(&self, id: Id) -> Vec<Id> {
        let here = match id.server == self.id {
            true => Some(id.number),
            false => {
                let guests = locked(&self.guests);
                // There are few that wait, but many that do not.
                let waiting = self.locks.waiting();
                let mut mine = waiting.into_iter();
                mine.find(|n| guests.get(n) == Some(&id))
            }
        };
        let list = here.map_or(vec![], |n| self.locks.blockers(n));
        let guests = locked(&self.guests);
        let known = |number| {
            guests.get(&number).copied().unwrap_or(Id {
                number,
                server: self.id,
            })
        };
        list.into_iter().map(known).collect()
    }
}

type Part<'a> = Pin<Box<dyn Future<Output = Result<Latest>> + Send + 'a>>;

/// The states of the answer to `Kind::Lock`.
pub(crate) const GRANTED: u64 = 0;
pub(crate) const TAKEN: u64 = 1;
pub(crate) const CIRCLE: u64 = 2;

/// Notes at which servers a transaction waits, until it is dropped.
struct Waiting<'a>(&'a Own);

impl Waiting<'_> {
    fn new(own: &Own, servers: impl Iterator<Item = u64>) -> Waiting<'_> {
        locked(&own.asked).now = servers.collect();
        Waiting(own)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        locked(&self.0.asked).now.clear();
    }
}

/// Waits for all of them.
async fn together<F: Future + Unpin>(mut all: Vec<F>) -> Vec<F::Output> {
    let mut out: Vec<Option<F::Output>> = all.iter().map(|_| None).collect();
    poll_fn(|cx| {
        let mut ready = true;
        for (f, out) in all.iter_mut().zip(&mut out) {
            if out.is_none() {
                match Pin::new(f).poll(cx) {
                    Poll::Ready(v) => *out = Some(v),
                    Poll::Pending => ready = false,
                }
            }
        }
        match ready {
            true => Poll::Ready(()),
            false => Poll::Pending,
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

/// Gets some locks of this server.
pub(crate) async fn take(
    locks: &Locks,
    h: &mut Holder,
    names: &[u64],
    how: Hold,
    wait: Option<Instant>,
    stop: &Stop,
) -> Result<Latest> {
    let mut latest = Latest::default();
    for &name in names {
        if !locks.take(h, name, how) {
            let until = wait.ok_or(Failure::NoWait)?;
            locks.wait(h, &[], name, how, until, stop).await?;
        }
        latest.alone = latest.alone.max(locks.latest(name, Hold::Alone));
        latest.shared = latest.shared.max(locks.latest(name, Hold::Shared));
    }
    Ok(latest)
}

/// The server that a lock belongs to: of those that can be reached, the one whose id has the highest hash together with the
/// name. So only the locks of a server that comes or goes change their owner.
fn owner(members: &[Member], name: u64) -> usize {
    let hash = |m: &Member| {
        let mut h = (name ^ m.id).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^= h >> 32;
        h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
        h ^ h >> 32
    };
    let is_up = |w: &Way| !w.down.load(Relaxed);
    (0..members.len())
        .filter(|&i| members[i].way.as_ref().is_none_or(is_up))
        .max_by_key(|&i| hash(&members[i]))
        .unwrap_or(0)
}

/// What an entry of the list tells: the server, until when it counts, its token and its address.
fn read_entry(all: &[u8], key: &[u8], value: &[u8]) -> Option<(u64, i64, Token, String)> {
    let id = crate::tuple::unpack(key.get(all.len()..)?).ok()?;
    let id = id.first()?.as_int()? as u64;
    let (&protocol, rest) = value.split_first()?;
    if protocol != PROTOCOL || rest.len() < 40 {
        return None;
    }
    let word = |i: usize| rest[8 * i..8 * i + 8].try_into().map(u64::from_be_bytes);
    let mut token = Token::default();
    for (i, t) in token.iter_mut().enumerate() {
        *t = word(i + 1).ok()?;
    }
    let address = String::from_utf8(rest[40..].to_vec()).ok()?;
    Some((id, word(0).ok()? as i64, token, address))
}

/// The address that others can use for a server which listens there. They need one of a certain
/// interface.
pub fn reachable(listener: SocketAddr) -> Option<String> {
    (!listener.ip().is_unspecified()).then(|| listener.to_string())
}

impl Drop for Peers {
    fn drop(&mut self) {
        self.vanish();
    }
}

impl SharedLocks for Peers {
    fn acquire<'a>(
        &'a self,
        who: Who,
        names: &'a [u64],
        how: Hold,
        wait: Option<Instant>,
        stop: &'a Stop,
    ) -> Pin<Box<dyn Future<Output = Result<Latest>> + Send + 'a>> {
        Box::pin(self.get(who, names, how, wait, stop))
    }

    fn release(&self, holder: u64, version: i64) {
        let Some(own) = locked(&self.own).remove(&holder) else {
            return;
        };
        for c in &locked(&own.asked).conns {
            c.tell(Kind::Release, &[holder, version as u64]);
        }
        // Nobody is at work with it any more.
        if let Ok(mut h) = own.here.try_lock() {
            self.locks.release(&mut h, version);
        }
    }
}
