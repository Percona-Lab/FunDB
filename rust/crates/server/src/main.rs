//! The program `fundb`.

mod options;

use fundb_mysql::session::{Limits, Server, Session};
use fundb_mysql::variables::{COMPATIBILITY, SECURE};
use fundb_server::login::{First, prepare};
use fundb_server::metrics::Metrics;
use fundb_server::probe::{self, Probe};
use fundb_server::serving::{Service, bind};
use fundb_server::tenants::{self, Tenants};
use fundb_server::{http, memory};
use fundb_store::peers::Peers;
use fundb_store::{Database, Options as StoreOptions, Value};
use fundb_wire::protocol::capability;
use fundb_wire::{Config, LoginKey, Plugin, SocketFile, Timeouts, TlsConfig};
use options::{Options, usage};
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};

/// For how long a tenant without a port stays when nobody is connected.
const KEEP: Duration = Duration::from_secs(60);

type Failure = Box<dyn Error + Send + Sync>;

fn main() -> ExitCode {
    let options = match Options::read(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n{}", usage());
            return ExitCode::from(2);
        }
    };
    if options.is_on("help") || options.is_on("h") {
        eprint!("{}", usage());
        return ExitCode::SUCCESS;
    }
    if options.is_on("version") {
        println!("FunDB {} (Rust)", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        // Whoever waits in GET_LOCK has one.
        .max_blocking_threads(4600)
        .build();
    let done = match runtime {
        Ok(r) => r.block_on(run(&options)),
        Err(e) => Err(e.into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fundb stopped: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The bytes that statements may use: 60% of the machine's memory, or 80% of what is available
/// if that is less.
fn memory() -> i64 {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let of = |name: &str| {
        let line = text.lines().find(|l| l.starts_with(name))?;
        line.split_whitespace().nth(1)?.parse::<i64>().ok()
    };
    let (total, available) = (of("MemTotal:"), of("MemAvailable:"));
    let most = total.unwrap_or(0) * 1024 / 10 * 6;
    most.min(available.unwrap_or(i64::MAX / 1024) * 1024 / 10 * 8)
}

fn is_local(address: &str) -> bool {
    let host = address.rsplit_once(':').map_or(address, |a| a.0);
    let host = host.trim_matches(['[', ']']);
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Shares the locks of rows with other servers, which find this one at an address.
async fn join(db: &Database, listen: &str, address: &str) -> Result<Arc<Peers>, Failure> {
    let listener = bind(listen).await?;
    let own = listener.local_addr()?;
    if address.is_empty() && own.ip().is_unspecified() {
        return Err("without -peer-address it needs the address of one interface".into());
    }
    let address = match address {
        "" => own.to_string(),
        a => a.into(),
    };
    let peers = db.join(listener, &address).await;
    Ok(peers.map_err(|e| format!("{e:?}"))?)
}

async fn run(o: &Options) -> Result<(), Failure> {
    let listen = o.get("listen").unwrap_or("127.0.0.1:3306");
    let socket = o.get("socket").filter(|s| !s.is_empty());
    if listen.is_empty() && socket.is_none() {
        return Err(
            "there is nothing to listen on; -listen is empty and -socket is not given".into(),
        );
    }
    let mode = u32::from_str_radix(o.get("socket-mode").unwrap_or("0777"), 8);
    let mode = mode.ok().filter(|m| *m <= 0o777);
    let mode = mode.ok_or("-socket-mode: not an octal number up to 0777")?;
    let password = std::env::var("FUNDB_PASSWORD").unwrap_or_default();
    let public = !listen.is_empty() && !is_local(listen);
    let plugin = match o.get("auth-plugin").filter(|p| !p.is_empty()) {
        None => None,
        Some(p) => Some(Plugin::from_name(p).ok_or("-auth-plugin: unknown")?),
    };
    let tls = match o.get("tls-cert").filter(|c| !c.is_empty()) {
        Some("none") => None,
        Some(cert) => {
            let key = std::fs::read(o.get("tls-key").unwrap_or_default())?;
            Some(TlsConfig::from_pem(&std::fs::read(cert)?, &key)?)
        }
        None => Some(TlsConfig::self_signed()?),
    };
    let given = o.number("memory")?.filter(|n| *n > 0);
    let most = given.unwrap_or_else(memory);
    let session_memory = o.number("session-memory")?.filter(|n| *n > 0);

    let at_work = probe::prepare();
    let path = |name: &str| o.get(name).filter(|p| !p.is_empty()).map(PathBuf::from);
    let db = Database::open(StoreOptions {
        connect: fundb_fdb::Connect {
            cluster_file: path("cluster-file"),
            threads: o.number("fdb-client-threads")?.unwrap_or(1).max(1) as usize,
            library: path("fdb-client-library"),
            ..Default::default()
        },
        keyspace: o.get("keyspace").unwrap_or("fundb").into(),
        most_noted: most / 4,
        ..StoreOptions::default()
    });
    let db = db.await.map_err(|e| format!("{e:?}"))?;
    if at_work {
        let house = db.clone();
        tokio::spawn(async move { house.keep_house().await });
    }
    let peers = match o.get("peer-listen").filter(|a| !a.is_empty()) {
        Some(listen) => {
            let peers = join(&db, listen, o.get("peer-address").unwrap_or_default()).await;
            Some(peers.map_err(|e| format!("-peer-listen: {e}"))?)
        }
        None => None,
    };
    if let Ok(address) = std::env::var("FUNDB_TEST_LISTEN") {
        let listener = bind(&address).await;
        let listener = listener.map_err(|e| format!("FUNDB_TEST_LISTEN: {e}"))?;
        let probe = Arc::new(Probe {
            db: db.clone(),
            peers: peers.clone(),
        });
        tokio::spawn(http::serve(listener, move |r| {
            let probe = probe.clone();
            async move {
                let (method, uri) = (r.method(), r.uri());
                let query = uri.query().unwrap_or_default();
                probe.answer(method, uri.path(), query).await
            }
        }));
    }
    let limits = Limits {
        memory: most,
        session_memory: session_memory.unwrap_or(most / 2),
        // Small parts of the memory: a plan takes some KB, so 1 GB is enough for a thousand of them.
        trees: (most / 512) as usize,
        plans: (most / 256) as usize,
        plugin,
    };
    let server = Arc::new(Server::new(db, limits));
    let (address, port) = listen.rsplit_once(':').unwrap_or((listen, ""));
    let address = match address {
        "" if !listen.is_empty() => "*",
        a => a,
    };
    let port = port.parse().unwrap_or(0);
    let path = socket.unwrap_or_default();
    server
        .globals
        .reached_at(port, address, path, tls.is_some());
    server.db.identify().await.map_err(|e| format!("{e:?}"))?;
    server.refresh().await.map_err(|e| format!("{e:?}"))?;
    let user = o.get("user").unwrap_or("root");
    let compat = o.get("compatibility");
    let compat = compat.filter(|m| *m != server.globals.compat().name());
    let secure = o.is_on("require-secure-transport") && !server.globals.is_on(SECURE);
    for (name, v) in [(COMPATIBILITY, compat), (SECURE, secure.then_some("ON"))] {
        if let Some(v) = v {
            let mut session = Session::new(&server, 0, user, "localhost", Arc::new(|| ()))?;
            session.set_global(name, v).await?;
        }
    }
    let plugin = server.usual_plugin(server.globals.compat().is_maria());
    let known = server.db.catalog().await.map_err(|e| format!("{e:?}"))?;
    if public && password.is_empty() && known.accounts.is_empty() {
        let text = format!("refusing to listen on {listen} without a password; set FUNDB_PASSWORD");
        return Err(text.into());
    }
    let first = First {
        user,
        password: password.as_bytes(),
        plugin,
        reset: o.is_on("reset-password"),
    };
    let first = prepare(&server, first).await?;
    if public && first.is_some_and(|a| a.hash.0.is_empty()) {
        let text = format!(
            "refusing to listen on {listen} while {user} has no password; set FUNDB_PASSWORD and \
             use -reset-password"
        );
        return Err(text.into());
    }
    let config = Config {
        version: fundb_mysql::version(server.globals.compat()).into(),
        capabilities: capability::MYSQL,
        collation: 255,
        plugin,
        tls,
        key: Arc::new(LoginKey::generate()?),
        extended: 0,
        max_packet: fundb_mysql::types::MAX_PACKET,
        max_kept: fundb_mysql::types::MAX_PACKET,
        timeouts: Timeouts {
            read: Duration::from_secs(30),
            write: Duration::from_secs(60),
        },
    };
    let mut globals = vec![];
    if let Some(limit) = o.time("slow-log")?.filter(|t| !t.is_zero()) {
        let limit = Value::float(limit.as_secs_f64()).to_owned();
        globals.push(("slow_query_log", Value::int(1).to_owned()));
        globals.push(("long_query_time", limit));
    }
    for (name, v) in &globals {
        server.globals.begin_with(name, v.clone());
    }
    // The tests do not wait for a minute.
    let keep = match std::env::var_os("FUNDB_TEST_SMALL") {
        Some(_) => Duration::from_secs(2),
        None => KEEP,
    };
    let has_tls = config.tls.is_some();
    let service = Arc::new(Service::new(server.clone(), config));
    let tenants = o.get("tenants").filter(|t| !t.is_empty()).map(|names| {
        let options = tenants::Options {
            only: (names != "all").then(|| names.split(',').map(String::from).collect()),
            host: (!listen.is_empty())
                .then(|| listen.rsplit_once(':').map_or(listen, |l| l.0).into()),
            port,
            socket: socket.map(|s| (s.into(), mode)),
            tls: has_tls,
            keep,
            house: at_work,
            globals,
        };
        Arc::new(Tenants::new(service.clone(), options))
    });
    if let Some(t) = &tenants {
        let _ = service.tenants.set(t.clone());
    }
    if let Some(address) = o.get("metrics-listen").filter(|a| !a.is_empty()) {
        let listener = bind(address).await;
        let listener = listener.map_err(|e| format!("-metrics-listen: {e}"))?;
        eprintln!("metrics at http://{}/metrics", listener.local_addr()?);
        let metrics = Arc::new(Metrics::new(
            server.clone(),
            tenants.clone(),
            env!("CARGO_PKG_VERSION"),
        ));
        tokio::spawn(http::serve(listener, move |r| {
            let metrics = metrics.clone();
            async move { metrics.answer(r.uri().path()).await }
        }));
    }

    if let Some(path) = socket {
        let socket = SocketFile::listen(path.as_ref(), mode)?;
        tokio::spawn(service.clone().listen_at_socket(socket));
    }
    if !listen.is_empty() {
        let listener = bind(listen).await?;
        eprintln!("ready for connections on {}", listener.local_addr()?);
        tokio::spawn(service.clone().listen(listener));
    }
    tokio::spawn({
        let server = server.clone();
        async move { memory::give_back(&server).await }
    });
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let books = tokio::spawn({
        let server = server.clone();
        async move { server.keep_books(async { _ = stopped.await }).await }
    });
    let (stop_tenants, stopped) = tokio::sync::oneshot::channel::<()>();
    let tenants_done = tenants.map(|t| tokio::spawn(t.run(async { _ = stopped.await })));
    let (mut interrupt, mut end) = (
        signal(SignalKind::interrupt())?,
        signal(SignalKind::terminate())?,
    );
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = end.recv() => {}
    }
    drop(stop_tenants);
    if let Some(t) = tenants_done {
        let _ = t.await;
    }
    service.close().await;
    drop(stop);
    // FoundationDB may be away.
    let _ = tokio::time::timeout(Duration::from_secs(5), books).await;
    if let Some(peers) = peers {
        let _ = tokio::time::timeout(Duration::from_secs(1), peers.leave()).await;
    }
    Ok(())
}
