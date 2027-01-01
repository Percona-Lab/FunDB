//! Who pays for statements, and the tables about that.
//!
//! A statement needs request units of the account that has logged in and of the tenant that the
//! server works for. If either has none left, it waits before it begins. Stored programs and
//! views use those of the account that called them, whoever their DEFINER is.

use crate::accounts::rights::Rights;
use crate::front::lock;
use crate::listing::{Cell, Listing, row};
use crate::session::{Server, Session};
use crate::variables::Vars;
use fundb_engine::{Error, Result};
use fundb_store::accounts::privilege as p;
use fundb_store::catalog::{AccountName, TenantLimits};
use fundb_store::usage::{Hour, Report, Use};
use fundb_store::{Catalog, Database, datetime};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often the server looks after its meters.
const EVERY: Duration = Duration::from_millis(200);

/// How often it looks for other limits while statements wait, as nobody else may read the
/// catalog then.
const LOOK_EVERY: Duration = Duration::from_secs(1);

impl Server {
    /// Looks after what accounts use until `end` is there.
    pub async fn keep_books(&self, end: impl Future<Output = ()>) {
        let mut end = std::pin::pin!(end);
        let mut known: Option<Arc<Catalog>> = None;
        let mut looked = Instant::now();
        loop {
            let last = tokio::select! {
                _ = &mut end => true,
                _ = self.meters.hungry.notified() => false,
                _ = tokio::time::sleep(EVERY) => false,
            };
            if looked.elapsed() > LOOK_EVERY {
                looked = Instant::now();
                if self.meters.were_short() {
                    // The next time will do if it fails.
                    let _ = self.db.catalog().await;
                }
            }
            if let Some(c) = self.db.cached_catalog()
                && known.as_ref().is_none_or(|k| !Arc::ptr_eq(k, &c))
            {
                let limits = |n: &AccountName| Some(c.accounts.get(n)?.limits.clone());
                self.meters.follow(limits);
                known = Some(c);
            }
            if let Err(e) = self.db.measure_tenant().await {
                eprintln!("cannot tell how much a tenant has: {e}");
            }
            if let Err(e) = self.meters.tick(last).await {
                eprintln!("cannot account for what accounts use: {e:?}");
            }
            if last {
                return;
            }
        }
    }
}

impl Session {
    /// Waits until there are units for a statement, unless a transaction is open, which has locks
    /// and little time.
    pub(crate) async fn wait_for_units(&mut self) -> Result<()> {
        if self.open || std::mem::replace(&mut self.facts.admitted, true) {
            return Ok(());
        }
        let payers = self.payer.iter().chain(self.server.db.payer());
        let begin = Instant::now();
        let mut waited = false;
        for m in payers {
            tokio::select! {
                biased;
                w = m.wait(true) => waited |= w,
                _ = self.stop.stopped() => return Err(Error::Stopped),
            }
        }
        if waited {
            self.facts.throttled = begin.elapsed();
        }
        Ok(())
    }
}

/// What tables show that has to be read first. A table whose report is not there asks for it, and
/// the statement is planned again once it is.
#[derive(Default)]
pub struct Reports {
    wanted: AtomicU8,
    known: Mutex<Known>,
}

#[derive(Default)]
pub(crate) struct Known {
    accounts: Vec<(AccountName, TenantLimits, Report)>,
    account_hours: Vec<Hour<AccountName>>,
    pub tenants: Vec<crate::tenants::Known>,
    pub tenant_hours: Vec<crate::tenants::KnownHour>,
}

/// Bits of `Reports::wanted`, and that all of these were read.
const ACCOUNTS: u8 = 1;
const ACCOUNT_HOURS: u8 = 2;
pub const TENANTS: u8 = 4;
pub const TENANT_HOURS: u8 = 8;
const READ: u8 = 1 << 7;

impl Reports {
    pub(crate) fn want(&self, which: u8) -> MutexGuard<'_, Known> {
        self.wanted.fetch_or(which, Relaxed);
        lock(&self.known)
    }

    pub fn are_wanted(&self) -> bool {
        matches!(self.wanted.load(Relaxed), 1..READ)
    }

    /// Lets the next statement read them anew.
    pub fn forget(&self) {
        if self.wanted.load(Relaxed) != 0 {
            self.wanted.store(0, Relaxed);
            *lock(&self.known) = Known::default();
        }
    }
}

/// Whose use the session may see: nothing stands for that of all.
fn seen(r: &Rights) -> Option<&AccountName> {
    let all = r.global() & (p::CREATE_USER | p::PROCESS) != 0;
    (!all).then_some(&r.name)
}

/// Reads the reports that the last plan has asked for.
pub(crate) async fn read_reports(db: &Database, vars: &Vars, c: &Catalog) -> Result<()> {
    let wanted = vars.reports.wanted.fetch_or(READ, Relaxed);
    let only = seen(vars.access.rights());
    let mut known = Known::default();
    if wanted & ACCOUNTS != 0 {
        let all = c.accounts.iter();
        let all = all.filter(|(n, a)| !a.is_role() && only.is_none_or(|o| o == *n));
        let all: Vec<_> = all.map(|(n, a)| (n.clone(), a.limits.clone())).collect();
        let reports = db.reports(&all).await?;
        let all = all.into_iter().zip(reports);
        known.accounts = all.map(|((n, l), r)| (n, l, r)).collect();
    }
    if wanted & ACCOUNT_HOURS != 0 {
        known.account_hours = db.hours(only).await?;
    }
    if wanted & TENANTS != 0 {
        known.tenants = crate::tenants::read_tenants(db, vars).await?;
    }
    if wanted & TENANT_HOURS != 0 {
        known.tenant_hours = crate::tenants::read_hours(db, vars).await?;
    }
    *lock(&vars.reports.known) = known;
    Ok(())
}

pub const USE: &str = "REQUEST_UNITS# STATEMENTS# READ_REQUESTS# ROWS_READ# BYTES_READ# \
    WRITE_TRANSACTIONS# BYTES_WRITTEN# THROTTLED_MILLISECONDS#";

pub(crate) fn of_use(u: &Use) -> Vec<Cell> {
    let units = (u.units() + 500) / 1000;
    let mut row = row![units, u.statements, u.requests, u.rows, u.read, u.commits];
    row.extend(row![u.written, u.waited / 1000]);
    row
}

pub(crate) fn limit(n: i64) -> Cell {
    match n {
        0 => Cell::Null,
        n => Cell::Number(n),
    }
}

/// The limits of units and what is saved.
pub(crate) fn of_units(l: &TenantLimits, saved: i64) -> Vec<Cell> {
    match l.units {
        0 => (0..4).map(|_| Cell::Null).collect(),
        n => [n, l.burst(), l.burst_seconds, saved]
            .map(Cell::Number)
            .into(),
    }
}

/// information_schema.FUNDB_ACCOUNTS.
pub fn accounts(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let known = vars.reports.want(ACCOUNTS);
    let row = |(n, l, r): &(AccountName, TenantLimits, Report)| {
        let mut row = row![&n.user[..], &n.host[..], limit(l.connections)];
        row.push(Cell::Number(r.clients));
        row.extend(of_units(l, r.saved));
        row.extend(of_use(&r.used));
        row
    };
    let rows = known.accounts.iter().map(row).collect();
    let names = "USER HOST MAX_USER_CONNECTIONS# CONNECTIONS# MAX_REQUEST_UNITS# \
        BURST_REQUEST_UNITS# BURST_SECONDS# SAVED_REQUEST_UNITS#";
    Ok(Listing::new(&format!("{names} {USE}"), rows))
}

/// The time at which an hour since 1970 begins.
pub(crate) fn hour(n: i64) -> Cell {
    Cell::Value(datetime::from_micros(n * 3_600_000_000, 0).to_owned())
}

/// information_schema.FUNDB_ACCOUNT_USAGE.
pub fn account_hours(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let known = vars.reports.want(ACCOUNT_HOURS);
    let row = |h: &Hour<AccountName>| {
        let mut row = row![&h.who.user[..], &h.who.host[..], hour(h.hour)];
        row.extend(of_use(&h.used));
        row
    };
    let rows = known.account_hours.iter().map(row).collect();
    Ok(Listing::new(&format!("USER HOST HOUR@ {USE}"), rows))
}
