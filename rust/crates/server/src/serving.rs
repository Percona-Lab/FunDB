//! An instance as its clients meet it: who is connected, and what they are served with.

use crate::handler::Connection;
use crate::login::Logins;
use crate::tenants::Tenants;
use fundb_mysql::session::Server;
use fundb_mysql::stats::Counter;
use fundb_store::usage::Meter;
use fundb_wire::{Config, Link, SocketFile, serve};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long to wait after an error such as too many open files.
const PAUSE: Duration = Duration::from_millis(50);

/// Everybody who is connected to an instance.
struct Links {
    all: HashMap<u32, Weak<Link>>,
    /// Nobody can come any more.
    closed: bool,
    /// When the last one has left.
    left: Instant,
}

pub struct Service {
    pub server: Arc<Server>,
    pub logins: Logins,
    config: Mutex<Arc<Config>>,
    /// The next number of a connection, which all instances of the process share.
    next: Arc<AtomicU32>,
    links: Mutex<Links>,
    /// Those whose users log in here.
    pub tenants: OnceLock<Arc<Tenants>>,
    /// The operator's server, if this instance is that of a tenant.
    pub operator: Option<Arc<Server>>,
}

/// Forgets a connection when it ends, however it does.
pub struct Stay {
    pub service: Arc<Service>,
    id: u32,
}

impl Drop for Stay {
    fn drop(&mut self) {
        let mut links = lock(&self.service.links);
        links.all.remove(&self.id);
        links.left = Instant::now();
    }
}

impl Service {
    pub fn new(server: Arc<Server>, config: Config) -> Service {
        Service {
            server,
            logins: Logins::default(),
            config: Mutex::new(Arc::new(config)),
            next: Arc::new(AtomicU32::new(1)),
            links: Mutex::new(Links {
                all: HashMap::new(),
                closed: false,
                left: Instant::now(),
            }),
            tenants: OnceLock::new(),
            operator: None,
        }
    }

    /// One for the instance of a tenant.
    pub fn for_tenant(&self, server: Arc<Server>) -> Service {
        let config = Config::clone(&lock(&self.config));
        Service {
            next: self.next.clone(),
            operator: Some(self.server.clone()),
            ..Service::new(server, config)
        }
    }

    /// Who pays for everything here.
    pub fn meter(&self) -> Option<&Arc<Meter>> {
        self.server.db.payer()
    }

    /// What the next client is told, which depends on the mode.
    fn config(&self) -> Arc<Config> {
        let mut config = lock(&self.config);
        let compat = self.server.globals.compat();
        let version = fundb_mysql::version(compat);
        if config.version != version {
            *config = Arc::new(Config {
                version: version.into(),
                plugin: self.server.usual_plugin(compat.is_maria()),
                ..(**config).clone()
            });
        }
        config.clone()
    }

    /// Counts a connection as one of this instance, unless that is about to end.
    pub fn join(self: &Arc<Service>, id: u32, link: &Arc<Link>) -> Option<Stay> {
        let mut links = lock(&self.links);
        if links.closed {
            return None;
        }
        links.all.insert(id, Arc::downgrade(link));
        Some(Stay {
            service: self.clone(),
            id,
        })
    }

    pub fn welcome(self: &Arc<Service>, link: Link) {
        let link = Arc::new(link);
        let id = self.next.fetch_add(1, Relaxed);
        self.server.stats.count(Counter::Connections);
        let Some(stay) = self.join(id, &link) else {
            return;
        };
        let service = self.clone();
        tokio::spawn(async move {
            let _stay = stay;
            let config = service.config();
            let connection = Connection::new(service, link.clone(), id);
            // An error here is that of a client that has gone away.
            let _ = serve(link, config, id, connection).await;
        });
    }

    /// Lets nobody in any more if there has been nobody for so long.
    pub fn close_if_unused(&self, since: Duration) -> bool {
        let mut links = lock(&self.links);
        links.closed |= links.all.is_empty() && links.left.elapsed() > since;
        links.closed
    }

    /// Ends all connections. Clients learn that the server ends, and their transactions are
    /// rolled back.
    pub async fn close(&self) {
        let all: Vec<_> = {
            let mut links = lock(&self.links);
            links.closed = true;
            links.all.values().filter_map(Weak::upgrade).collect()
        };
        for l in all {
            l.hang_up(None);
        }
        for _ in 0..50 {
            if lock(&self.links).all.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Serves who comes over a network, for ever.
    pub async fn listen(self: Arc<Service>, listener: TcpListener) {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    // It may have left again.
                    if let Ok(link) = Link::tcp(stream) {
                        self.welcome(link);
                    }
                }
                Err(_) => tokio::time::sleep(PAUSE).await,
            }
        }
    }

    /// The same for a socket.
    pub async fn listen_at_socket(self: Arc<Service>, socket: SocketFile) {
        loop {
            match socket.accept().await {
                Ok(link) => self.welcome(link),
                Err(_) => tokio::time::sleep(PAUSE).await,
            }
        }
    }
}

/// Opens a port. An address without a host is one of all networks.
pub async fn bind(address: &str) -> io::Result<TcpListener> {
    match address.strip_prefix(':') {
        Some(port) => TcpListener::bind(format!("[::]:{port}")).await,
        None => TcpListener::bind(address).await,
    }
}
