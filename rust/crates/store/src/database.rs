//! An instance of FunDB on a cluster, as one server uses it.

use crate::catalog::Method;
use crate::compress::Packing;
use crate::failure::{Failure, Result};
use crate::ids::Blocks;
use crate::keys::Keyspace;
use crate::locks::{Locks, SharedLocks};
use crate::long::Leases;
use crate::measures::{Commits, REASONS};
use crate::namelocks::NameLocks;
use crate::schemas::{Catalog, Catalogs, METADATA_VERSION, stamp};
use crate::speed::Speeds;
use crate::spread::Spread;
use crate::statistics::Sampled;
use crate::table::Table;
use crate::tenants::Owner;
use crate::txn::Txn;
use crate::usage::Meter;
use crate::value::Value;
use crate::versions::Versions;
use fundb_fdb as fdb;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Finds the part of a partitioned table for a row. Expressions decide that, which this crate
/// does not know.
pub trait Locate: Send + Sync {
    /// Returns the position in `Table::parts`, or nothing if no part can have the row.
    fn part(&self, table: &Table, row: &[Value]) -> Option<usize>;
}

/// How to open an instance.
pub struct Options {
    pub connect: fdb::Connect,
    /// What all keys begin with.
    pub keyspace: String,
    /// The most row locks that the server has at a time.
    pub most_locks: usize,
    /// The most bytes that all transactions together note about what they have read and written.
    /// What FoundationDB's client has is not part of it, see `fdb::Meter`.
    pub most_noted: i64,
    /// The most bytes that the samples of all tables take together.
    pub most_sampled: usize,
    pub locate: Option<Arc<dyn Locate>>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            connect: fdb::Connect::default(),
            keyspace: "fundb".into(),
            most_locks: 1 << 24,
            most_noted: i64::MAX,
            most_sampled: 64 << 20,
            locate: None,
        }
    }
}

/// An open instance. Copies are the same one, possibly for different sessions.
#[derive(Clone)]
pub struct Database(
    pub(crate) Arc<Engine>,
    pub(crate) Option<Arc<crate::ddl::Requester>>,
);

type Shared = Arc<OnceLock<Arc<dyn SharedLocks>>>;

pub(crate) struct Engine {
    /// Of this server, which no other one has.
    pub id: u64,
    /// It gives signs of life for its locks of tables.
    pub signs: AtomicBool,
    pub names: NameLocks,
    pub handles: Vec<fdb::Database>,
    next: AtomicU64,
    pub ks: Keyspace,
    pub catalogs: Catalogs,
    pub locks: Arc<Locks>,
    /// Set when the server joins others, also for instances that were made from this one before.
    pub shared_locks: Shared,
    pub locate: Option<Arc<dyn Locate>>,
    pub versions: Versions,
    pub blocks: Blocks,
    pub leases: Leases,
    /// Statements that change definitions wait here for each other.
    pub line: tokio::sync::Mutex<()>,
    pub packing: Mutex<Arc<Packing>>,
    /// Bytes that transactions note, those of tenants included, and how many there may be.
    pub noted: Arc<AtomicI64>,
    pub most_noted: i64,
    most_locks: usize,
    /// What work in the background may cost others.
    pub slowdown: crate::pace::Slowdown,
    pub sampled: Mutex<Sampled>,
    pub speeds: Speeds,
    pub commits: Spread<Commits>,
    /// How often something began again, for each of `REASONS`.
    pub again: [AtomicU64; REASONS.len()],
    pub most_sampled: usize,
    /// The tenant to which the instance belongs.
    pub owner: Option<Owner>,
}

/// How long a transaction may take, in milliseconds.
const TRANSACTION_TIMEOUT: i64 = 30_000;

impl Database {
    /// Connects to a cluster and waits until it answers.
    pub async fn open(o: Options) -> Result<Database> {
        let handles = o.connect.connect()?;
        for h in &handles {
            h.set_transaction_timeout(TRANSACTION_TIMEOUT)?;
            h.reach().await?;
        }
        let locks = Locks::new(o.most_locks);
        Ok(Self::of(handles, o, locks, Shared::default(), None))
    }

    fn of(
        handles: Vec<fdb::Database>,
        o: Options,
        locks: Locks,
        shared: Shared,
        owner: Option<Owner>,
    ) -> Database {
        let engine = Engine {
            id: crate::locks::random(),
            signs: AtomicBool::new(false),
            names: NameLocks::default(),
            handles,
            next: AtomicU64::new(0),
            ks: Keyspace::new(&o.keyspace),
            catalogs: Catalogs::default(),
            locks: Arc::new(locks),
            shared_locks: shared,
            locate: o.locate,
            versions: Versions::default(),
            blocks: Blocks::default(),
            leases: Leases::default(),
            line: tokio::sync::Mutex::default(),
            packing: Mutex::default(),
            noted: owner
                .as_ref()
                .map(|x| x.operator.0.noted.clone())
                .unwrap_or_default(),
            most_noted: o.most_noted,
            most_locks: o.most_locks,
            slowdown: Default::default(),
            sampled: Mutex::default(),
            speeds: Speeds::default(),
            commits: Spread::default(),
            again: Default::default(),
            most_sampled: o.most_sampled,
            owner,
        };
        Database(Arc::new(engine), None)
    }

    /// Returns another server for an instance with other keys, which shares little more than the
    /// connections.
    pub fn other(&self, keyspace: &str) -> Database {
        self.owned(keyspace, None)
    }

    /// The same for the instance of a tenant.
    pub(crate) fn owned(&self, keyspace: &str, owner: Option<Owner>) -> Database {
        // There can be many tenants.
        let share = if owner.is_some() { 16 } else { 1 };
        Self::of(
            self.0.handles.clone(),
            Options {
                keyspace: keyspace.into(),
                most_locks: self.0.most_locks,
                most_noted: self.0.most_noted,
                most_sampled: self.0.most_sampled / share,
                locate: self.0.locate.clone(),
                ..Options::default()
            },
            self.0.locks.for_others(),
            self.0.shared_locks.clone(),
            owner,
        )
    }

    /// Returns another server for the same instance, in the same process, which is for tests.
    pub fn beside(&self, shared_locks: Option<Arc<dyn SharedLocks>>) -> Database {
        Self::of(
            self.0.handles.clone(),
            Options {
                keyspace: self.0.ks.name().into(),
                most_locks: self.0.most_locks,
                most_noted: self.0.most_noted,
                most_sampled: self.0.most_sampled,
                locate: self.0.locate.clone(),
                ..Options::default()
            },
            Locks::new(self.0.most_locks),
            Arc::new(shared_locks.map_or_else(OnceLock::new, OnceLock::from)),
            None,
        )
    }

    pub fn keyspace(&self) -> &Keyspace {
        &self.0.ks
    }

    /// Who pays for everything that is done in this instance, if it belongs to a tenant.
    pub fn payer(&self) -> Option<&Arc<Meter>> {
        self.0.owner.as_ref().map(|o| &o.meter)
    }

    /// The tenant to which the instance belongs.
    pub fn owner(&self) -> Option<&Owner> {
        self.0.owner.as_ref()
    }

    pub fn locks(&self) -> &Locks {
        &self.0.locks
    }

    /// One of its connections, for other uses of the cluster.
    pub fn connection(&self) -> &fdb::Database {
        &self.0.handles[0]
    }

    /// What counts and limits the memory of FoundationDB's client.
    pub fn meter(&self) -> &Arc<fdb::Meter> {
        self.0.handles[0].meter()
    }

    /// The bytes that transactions note about what they have read and written.
    pub fn noted(&self) -> i64 {
        self.0.noted.load(Relaxed)
    }

    /// The last definitions that the server has seen. They can be out of date.
    pub fn cached_catalog(&self) -> Option<Arc<Catalog>> {
        self.0.catalogs.last()
    }

    /// The present definitions.
    pub async fn catalog(&self) -> Result<Arc<Catalog>> {
        crate::update!(self, t, t.catalog().await)
    }

    /// How new values of compressed columns are compressed.
    pub fn packing(&self) -> Arc<Packing> {
        let p = self.0.packing.lock();
        p.unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn set_packing(&self, threshold: usize, level: impl Fn(Method) -> u8) {
        *self
            .0
            .packing
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::new(Packing {
            threshold,
            zlib: level(Method::Zlib),
            zstd: level(Method::Zstd),
        });
    }

    /// Has the server believe that FoundationDB takes that long for a read version, for tests.
    #[doc(hidden)]
    pub fn assume_time_for_versions(&self, time: std::time::Duration) {
        self.0.versions.assume(time);
    }

    /// Begins a transaction.
    pub async fn begin(&self) -> Result<Txn> {
        Txn::begin(self).await
    }

    /// The number of a connection for the next transaction.
    pub(crate) fn pick(&self) -> usize {
        match self.0.handles.len() {
            1 => 0,
            n => self.0.next.fetch_add(1, Relaxed) as usize % n,
        }
    }

    pub(crate) fn part_of(&self, t: &Table, row: &[Value]) -> Result<usize> {
        match &self.0.locate {
            _ if t.parts.len() == 1 && t.def.partitioning.is_none() => Ok(0),
            Some(l) => l.part(t, row).ok_or(Failure::NoPartition),
            None => Err(Failure::NoPartition),
        }
    }

    /// Asks for a read version, and for what comes with it.
    pub(crate) async fn version(&self, handle: usize) -> Result<(i64, crate::schemas::Stamp)> {
        let t = self.0.handles[handle].begin()?;
        let metadata = t.snapshot().get(METADATA_VERSION);
        let version = t.read_version().await?;
        Ok((version, stamp(metadata.await?.as_deref())))
    }
}

/// Runs a block in a transaction of a database, for which it gets a `&mut Txn` with the name
/// given, and commits. It begins again after a conflict or another error that passes. The value
/// is a `Result`, which the block has too.
///
/// This is not a function that takes a closure because the compiler cannot tell of those whether
/// a task may run them.
#[macro_export]
macro_rules! update {
    ($db:expr, $t:ident, $body:expr) => {
        async {
            let mut own = $db.begin().await?;
            let mut tries = 0;
            loop {
                let $t = &mut own;
                let done: $crate::failure::Result<_> = async { $body }.await;
                if let Some(v) = own.finish(done, &mut tries).await? {
                    break $crate::failure::Result::<_>::Ok(v);
                }
            }
        }
        .await
    };
}

/// How often a change is tried. Each time waits longer, so that means about a minute.
pub(crate) const TRIES: usize = 30;
