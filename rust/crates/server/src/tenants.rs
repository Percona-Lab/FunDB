//! Serves the tenants of an operator's instance, each at a port of its own or for one user of
//! the instance's port, and follows what CREATE, ALTER and DROP TENANT change.

use crate::metrics::{Instance, label};
use crate::serving::{Service, Stay, bind, lock};
use fundb_mysql::session::Server;
use fundb_store::catalog::{Tenant, TenantLimits};
use fundb_store::usage::Meters;
use fundb_store::{Database, OwnedValue};
use fundb_wire::{Link, SocketFile};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OnceCell, oneshot};
use tokio::task::{AbortHandle, JoinHandle};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// How often the list is read again if it has changed.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// How often the units of tenants are looked after.
const METERS_EVERY: Duration = Duration::from_millis(200);

/// How often the server looks for data of dropped tenants.
const CLEAN_EVERY: Duration = Duration::from_secs(10);

/// How tenants are served.
#[derive(Default)]
pub struct Options {
    /// Nothing for all of them.
    pub only: Option<Vec<String>>,
    /// The operator's address: tenants listen at the same host. None: only at sockets.
    pub host: Option<String>,
    pub port: u16,
    /// The operator's socket and who may use it. That of a tenant has its port behind the name.
    pub socket: Option<(String, u32)>,
    pub tls: bool,
    /// For how long a tenant without a port stays in memory when nobody is connected. There can
    /// be many of them.
    pub keep: Duration,
    /// Whether servers do something in the background, see `probe::prepare`.
    pub house: bool,
    /// Global values that every server of this process has.
    pub globals: Vec<(&'static str, OwnedValue)>,
}

/// A tenant that is being served.
struct Running {
    /// As it was at the start.
    tenant: Tenant,
    /// The present name.
    name: Mutex<String>,
    service: OnceCell<Arc<Service>>,
    work: Mutex<Work>,
}

/// What goes on for a tenant.
#[derive(Default)]
struct Work {
    tasks: Vec<AbortHandle>,
    books: Option<(oneshot::Sender<()>, JoinHandle<()>)>,
}

#[derive(Default)]
struct State {
    /// The users of tenants without a port.
    users: HashMap<String, Tenant>,
    running: BTreeMap<i64, Arc<Running>>,
    limits: BTreeMap<i64, TenantLimits>,
}

pub struct Tenants {
    operator: Arc<Service>,
    options: Options,
    meters: Meters<i64>,
    state: Mutex<State>,
}

impl Running {
    fn new(t: &Tenant) -> Arc<Running> {
        Arc::new(Running {
            tenant: t.clone(),
            name: Mutex::new(t.name.clone()),
            service: OnceCell::new(),
            work: Mutex::default(),
        })
    }

    /// Ends the connections. Statements under way fail.
    async fn end(&self) {
        let (tasks, books) = {
            let mut work = lock(&self.work);
            (std::mem::take(&mut work.tasks), work.books.take())
        };
        tasks.iter().for_each(AbortHandle::abort);
        if let Some(s) = self.service.get() {
            s.close().await;
        }
        if let Some((stop, books)) = books {
            drop(stop);
            // FoundationDB may be away.
            let _ = tokio::time::timeout(Duration::from_secs(5), books).await;
        }
    }
}

impl Tenants {
    pub fn new(operator: Arc<Service>, options: Options) -> Tenants {
        Tenants {
            meters: Meters::new(operator.server.db.clone()),
            operator,
            options,
            state: Mutex::default(),
        }
    }

    fn db(&self) -> &Database {
        &self.operator.server.db
    }

    /// Serves until `end` is there.
    pub async fn run(self: Arc<Tenants>, end: impl Future<Output = ()>) {
        let mut end = std::pin::pin!(end);
        let units = tokio::spawn({
            let all = self.clone();
            async move { all.look_after_units().await }
        });
        let (mut version, mut list) = (None, vec![]);
        let mut cleaned = Instant::now();
        loop {
            if let Err(e) = self.look(&mut version, &mut list).await {
                eprintln!("cannot look for tenants: {e}");
            }
            if cleaned.elapsed() > CLEAN_EVERY {
                cleaned = Instant::now();
                if let Err(e) = self.db().remove_dropped().await {
                    eprintln!("cannot remove dropped tenants: {e}");
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(LOOK_EVERY) => {}
                _ = &mut end => break,
            }
        }
        let all = {
            let mut state = lock(&self.state);
            state.users.clear();
            std::mem::take(&mut state.running)
        };
        end_all(all.into_values()).await;
        units.abort();
        let _ = tokio::time::timeout(Duration::from_secs(5), self.meters.tick(true)).await;
    }

    async fn look_after_units(&self) {
        loop {
            tokio::select! {
                _ = self.meters.hungry.notified() => {}
                _ = tokio::time::sleep(METERS_EVERY) => {}
            }
            if let Err(e) = self.meters.tick(false).await {
                eprintln!("cannot account for what tenants use: {e}");
            }
        }
    }

    fn wants(&self, t: &Tenant) -> bool {
        let named = |all: &Vec<String>| {
            let name = t.name.to_lowercase();
            all.iter().any(|n| n.to_lowercase() == name)
        };
        t.is_active() && self.options.only.as_ref().is_none_or(named)
    }

    /// Starts and ends what the list says.
    async fn look(
        self: &Arc<Tenants>,
        version: &mut Option<Vec<u8>>,
        list: &mut Vec<Tenant>,
    ) -> Result<(), Failure> {
        let now = Some(self.db().tenants_version().await?);
        if now != *version {
            *list = self.db().tenants().await?;
            *version = now;
        }
        let wanted: BTreeMap<i64, &Tenant> = list
            .iter()
            .filter(|t| self.wants(t))
            .map(|t| (t.id, t))
            .collect();
        let (mut ends, mut starts) = (vec![], vec![]);
        {
            let mut state = lock(&self.state);
            let single = wanted.values().filter(|t| !t.user.is_empty());
            state.users = single.map(|t| (t.user.clone(), (*t).clone())).collect();
            state.limits = list.iter().map(|t| (t.id, t.limits.clone())).collect();
            let keep = self.options.keep;
            state.running.retain(|id, r| {
                let t = wanted.get(id).filter(|t| t.port == r.tenant.port);
                let Some(t) = t else {
                    ends.push(r.clone());
                    return false;
                };
                *lock(&r.name) = t.name.clone();
                let used = |s: &Arc<Service>| t.user.is_empty() || !s.close_if_unused(keep);
                let stays = r.service.get().is_none_or(used);
                if !stays {
                    ends.push(r.clone());
                }
                stays
            });
            for (id, t) in &wanted {
                if t.user.is_empty() && !state.running.contains_key(id) {
                    let r = Running::new(t);
                    state.running.insert(*id, r.clone());
                    starts.push(r);
                }
            }
            self.meters.follow(|id| state.limits.get(id).cloned());
        }
        end_all(ends).await;
        for r in starts {
            if let Err(e) = self.service(&r).await {
                eprintln!("cannot serve the tenant {}: {e}", r.tenant.name);
                // The next look tries it again.
                r.end().await;
                lock(&self.state).running.remove(&r.tenant.id);
            }
        }
        Ok(())
    }

    /// Counts a connection as one of the tenant to which a user of the operator's port belongs,
    /// and starts its server if need be. Returns nothing for other users.
    pub async fn enter(
        &self,
        user: &str,
        id: u32,
        link: &Arc<Link>,
    ) -> Option<Result<Stay, Failure>> {
        loop {
            let running = {
                let mut state = lock(&self.state);
                let t = state.users.get(user)?.clone();
                let r = state.running.entry(t.id);
                r.or_insert_with(|| Running::new(&t)).clone()
            };
            match self.service(&running).await {
                Ok(s) => {
                    if let Some(stay) = s.join(id, link) {
                        return Some(Ok(stay));
                    }
                }
                Err(e) => return Some(Err(e)),
            }
            // It is about to end, and can start again after that.
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn service(&self, r: &Running) -> Result<Arc<Service>, Failure> {
        let s = r.service.get_or_try_init(|| self.start(r)).await?;
        Ok(s.clone())
    }

    async fn start(&self, r: &Running) -> Result<Arc<Service>, Failure> {
        let (t, o) = (&r.tenant, &self.options);
        let limits = {
            let state = lock(&self.state);
            state.limits.get(&t.id).unwrap_or(&t.limits).clone()
        };
        let db = self.db().tenant(t.id, self.meters.of(&t.id, &limits));
        let server = Arc::new(self.operator.server.for_tenant(db));
        for (name, v) in &o.globals {
            server.globals.begin_with(name, v.clone());
        }
        let path = o.socket.as_ref().map(|(path, mode)| match t.port {
            0 => (path.clone(), *mode),
            n => (format!("{path}.{n}"), *mode),
        });
        let port = match (&o.host, t.port) {
            (None, _) => 0,
            (_, 0) => o.port,
            (_, n) => n,
        };
        let host = match o.host.as_deref() {
            Some("") => "*",
            h => h.unwrap_or_default(),
        };
        let socket = path.as_ref().map_or("", |p| &p.0);
        server.globals.reached_at(port, host, socket, o.tls);
        server.db.identify().await?;
        server.refresh().await.map_err(|e| format!("{e:?}"))?;
        let service = Arc::new(self.operator.for_tenant(server.clone()));
        if t.port > 0 {
            // All of it has to work before anybody is let in.
            let tcp = match &o.host {
                Some(h) => Some(bind(&format!("{h}:{}", t.port)).await?),
                None => None,
            };
            let file = match &path {
                Some((path, mode)) => Some(SocketFile::listen(path.as_ref(), *mode)?),
                None => None,
            };
            let mut work = lock(&r.work);
            let tcp = tcp.map(|l| tokio::spawn(service.clone().listen(l)));
            let file = file.map(|f| tokio::spawn(service.clone().listen_at_socket(f)));
            let all = tcp.into_iter().chain(file);
            work.tasks.extend(all.map(|t| t.abort_handle()));
        }
        if o.house {
            let db = server.db.clone();
            let house = tokio::spawn(async move { db.keep_house().await });
            lock(&r.work).tasks.push(house.abort_handle());
        }
        let (stop, stopped) = oneshot::channel::<()>();
        let books = tokio::spawn(async move {
            server.keep_books(async { _ = stopped.await }).await;
        });
        lock(&r.work).books = Some((stop, books));
        Ok(service)
    }

    /// Those that are being served, with their labels for metrics.
    pub fn instances(&self) -> Vec<Instance> {
        let state = lock(&self.state);
        let one = |r: &Arc<Running>| {
            let s: Arc<Server> = r.service.get()?.server.clone();
            Some((label("tenant", &lock(&r.name)), s))
        };
        state.running.values().filter_map(one).collect()
    }
}

async fn end_all(all: impl IntoIterator<Item = Arc<Running>>) {
    let all = all
        .into_iter()
        .map(|r| tokio::spawn(async move { r.end().await }));
    for end in all.collect::<Vec<_>>() {
        let _ = end.await;
    }
}
