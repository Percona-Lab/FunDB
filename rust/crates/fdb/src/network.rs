//! The connection to clusters, and the threads of the C library.

use std::{
    ffi::CString,
    path::{Path, PathBuf},
    ptr::NonNull,
    sync::{Arc, Mutex, OnceLock},
    thread::{self, JoinHandle},
};

use crate::{
    Transaction,
    error::{Error, Result, check},
    ffi::{self, FdbDatabase},
    lock,
    meter::Meter,
};

static NETWORK: OnceLock<Result<()>> = OnceLock::new();
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

fn network_option(option: i32, value: &[u8]) -> Result<()> {
    // SAFETY: the C library copies the value.
    check(unsafe { ffi::fdb_network_set_option(option, value.as_ptr(), ffi::length(value)) })
}

fn start(o: &Connect) -> Result<()> {
    // SAFETY: these are called once and in this order, which OnceLock sees to.
    unsafe {
        check(ffi::fdb_select_api_version_impl(
            ffi::API_VERSION,
            ffi::API_VERSION,
        ))?;
        if o.threads > 1 {
            let Some(library) = &o.library else {
                return Err(Error::other(std::io::Error::other(
                    "several FoundationDB client threads need the path of libfdb_c",
                )));
            };
            network_option(
                ffi::NET_EXTERNAL_CLIENT_LIBRARY,
                library.as_os_str().as_encoded_bytes(),
            )?;
            network_option(
                ffi::NET_CLIENT_THREADS_PER_VERSION,
                &(o.threads as i64).to_le_bytes(),
            )?;
            network_option(ffi::NET_DISABLE_LOCAL_CLIENT, &[])?;
            // Otherwise each answer takes a detour through one more thread.
            network_option(ffi::NET_CALLBACKS_ON_EXTERNAL_THREADS, &[])?;
        }
        if o.faults {
            network_option(ffi::NET_CLIENT_BUGGIFY_ENABLE, &[])?;
            network_option(
                ffi::NET_CLIENT_BUGGIFY_SECTION_ACTIVATED_PROBABILITY,
                &100_i64.to_le_bytes(),
            )?;
            network_option(
                ffi::NET_CLIENT_BUGGIFY_SECTION_FIRED_PROBABILITY,
                &2_i64.to_le_bytes(),
            )?;
        }
        check(ffi::fdb_setup_network())?;
    }
    let run = || {
        // SAFETY: the network was set up, and this is the only call.
        if let Err(e) = check(unsafe { ffi::fdb_run_network() }) {
            // Nothing would ever be answered again.
            eprintln!("FoundationDB's network thread: {e}");
            std::process::abort();
        }
    };
    *lock(&THREAD) = Some(
        thread::Builder::new()
            .name("fdb-network".into())
            .spawn(run)
            .map_err(Error::other)?,
    );
    // SAFETY: the function may be called at any time. It runs before the C library ends, which would
    // otherwise destroy what its thread still uses.
    unsafe { ffi::atexit(stop) };
    Ok(())
}

extern "C" fn stop() {
    let t = lock(&THREAD).take();
    if let Some(t) = t {
        // SAFETY: the network runs.
        unsafe { ffi::fdb_stop_network() };
        if t.thread().id() != thread::current().id() {
            _ = t.join();
        }
    }
}

/// How to connect.
#[derive(Clone, Debug, Default)]
pub struct Connect {
    /// `None` is what FDB_CLUSTER_FILE says, or the default one.
    pub cluster_file: Option<PathBuf>,
    /// How many threads of the C library to have. Each has its own copy of that, and a [`Database`]. It
    /// counts for the whole process as of the first call; 0 is the same as 1.
    pub threads: usize,
    /// Where libfdb_c is, for several threads.
    pub library: Option<PathBuf>,
    /// Has the C library make up errors at random, for tests.
    #[doc(hidden)]
    pub faults: bool,
}

impl Connect {
    /// Connects to a cluster. All databases that it returns have the same [`Meter`], without limits.
    pub fn connect(&self) -> Result<Vec<Database>> {
        NETWORK.get_or_init(|| start(self)).clone()?;
        let meter = Arc::new(Meter::default());
        // The C library has the same connection for the same file, and a new one for what is in it.
        (0..self.threads.max(1))
            .map(|i| match i {
                0 => Database::open(self.cluster_file.as_deref(), meter.clone()),
                _ => Database::with_connection_string(&self.connection_string()?, meter.clone()),
            })
            .collect()
    }

    fn connection_string(&self) -> Result<String> {
        let file = self
            .cluster_file
            .clone()
            .or_else(|| std::env::var_os("FDB_CLUSTER_FILE").map(PathBuf::from));
        let file = file.unwrap_or_else(|| "/etc/foundationdb/fdb.cluster".into());
        let text = std::fs::read_to_string(&file).map_err(Error::other)?;
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'));
        line.map(str::to_owned).ok_or_else(|| {
            Error::other(std::io::Error::other(format!(
                "no connection string in {}",
                file.display()
            )))
        })
    }
}

/// A connection to a cluster through one thread of the C library.
#[derive(Clone)]
pub struct Database {
    raw: Arc<Raw>,
    meter: Arc<Meter>,
}

struct Raw(NonNull<FdbDatabase>);

// SAFETY: the C library allows the use of a database by any thread.
unsafe impl Send for Raw {}
// SAFETY: likewise.
unsafe impl Sync for Raw {}

impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: nobody else has it. Its transactions have their own reference in the C library.
        unsafe { ffi::fdb_database_destroy(self.0.as_ptr()) }
    }
}

fn text(s: &[u8]) -> Result<CString> {
    CString::new(s).map_err(Error::other)
}

impl Database {
    fn open(file: Option<&Path>, meter: Arc<Meter>) -> Result<Database> {
        let name = file
            .map(|f| text(f.as_os_str().as_encoded_bytes()))
            .transpose()?;
        let mut d = std::ptr::null_mut();
        // SAFETY: the network was set up, and the name exists during the call.
        check(unsafe {
            ffi::fdb_create_database(
                name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                &mut d,
            )
        })?;
        Database::of(d, meter)
    }

    fn with_connection_string(s: &str, meter: Arc<Meter>) -> Result<Database> {
        let s = text(s.as_bytes())?;
        let mut d = std::ptr::null_mut();
        // SAFETY: as above.
        check(unsafe { ffi::fdb_create_database_from_connection_string(s.as_ptr(), &mut d) })?;
        Database::of(d, meter)
    }

    fn of(d: *mut FdbDatabase, meter: Arc<Meter>) -> Result<Database> {
        let d = NonNull::new(d).ok_or(Error::ENDED)?;
        Ok(Database {
            raw: Arc::new(Raw(d)),
            meter,
        })
    }

    /// Returns the same connection with another meter for the transactions that it begins.
    pub fn metered(&self, meter: Arc<Meter>) -> Database {
        Database {
            raw: self.raw.clone(),
            meter,
        }
    }

    pub fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Limits how long each transaction takes.
    pub fn set_transaction_timeout(&self, milliseconds: i64) -> Result<()> {
        let v = milliseconds.to_le_bytes();
        // SAFETY: the database exists, and the C library copies the value.
        check(unsafe {
            ffi::fdb_database_set_option(
                self.raw.0.as_ptr(),
                ffi::DB_TRANSACTION_TIMEOUT,
                v.as_ptr(),
                ffi::length(&v),
            )
        })
    }

    /// Waits until the cluster answers, however long that takes. With several threads, each connection
    /// first finds out which version the cluster has. All that was under way then fails, once, with an
    /// error after which one can try again, 1039. Who waits for this first does not see that.
    pub async fn reach(&self) -> Result<()> {
        let t = self.begin()?;
        while let Err(e) = t.read_version().await {
            t.on_error(&e).await?;
        }
        Ok(())
    }

    /// Begins a transaction.
    pub fn begin(&self) -> Result<Transaction> {
        Transaction::begin(self, false)
    }

    pub(crate) fn create(&self) -> Result<NonNull<ffi::FdbTransaction>> {
        let mut t = std::ptr::null_mut();
        // SAFETY: the database exists.
        check(unsafe { ffi::fdb_database_create_transaction(self.raw.0.as_ptr(), &mut t) })?;
        NonNull::new(t).ok_or(Error::ENDED)
    }
}
