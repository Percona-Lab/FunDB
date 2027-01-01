//! Tenants: instances of their own, with databases, accounts and settings, in the same cluster
//! and maybe the same process as others.
//!
//! A tenant is a keyspace that is listed in that of the operator's instance:
//!
//! ```text
//! (.., "z", "id")           the next number of a tenant
//! (.., "z", "v")            changes with every change of the list
//! (.., "z", "t", id)        a `Tenant`
//! (.., "z", "m", id)        how many bytes it has
//! (.., "z", "g", id, hour)  the most that it had in an hour since 1970
//! ```
//!
//! `usage` has the other keys. The name of the keyspace has the number of the tenant, which is
//! never used again. So a new name costs nothing, and nobody finds the data of a dropped tenant.

use crate::accounts::Changes;
use crate::catalog::{Moment, Setting, Tenant, TenantLimits, decode, encode};
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::schemas::Catalog;
use crate::tuple::Reader;
use crate::txn::Txn;
use crate::usage::{Meter, hour, lock};
use fundb_fdb::{self as fdb, RangeOptions};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What servers do with a tenant.
pub mod state {
    pub const ACTIVE: &str = "ACTIVE";
    /// It has no connections, and its data stays.
    pub const SUSPENDED: &str = "SUSPENDED";
    /// Its data is about to be removed.
    pub const DROPPING: &str = "DROPPING";
}

/// How long after DROP TENANT its data is removed. By then no server works for it any more.
const DROP_WAIT: i64 = 20_000_000;

/// How often a server looks how much a tenant has, if it does something.
const SIZE_EVERY: Duration = Duration::from_secs(30);

/// Why the list of tenants cannot be changed in some way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Exists,
    Unknown,
    Dropped,
    PortTaken,
    UserTaken,
    /// All ports from the first one on are taken.
    NoPort,
}

/// What the instance of a tenant knows about it.
pub struct Owner {
    pub operator: Database,
    pub id: i64,
    pub meter: Arc<Meter>,
    /// An estimate of how many bytes it has.
    size: AtomicI64,
    /// When that was, and the units that it had used then.
    sized: Mutex<Option<(Instant, u64)>>,
}

impl Owner {
    /// Fails if the tenant was dropped. The transaction relies on that.
    pub(crate) async fn is_active(&self, tr: &fdb::Transaction) -> Result<()> {
        let b = tr.get(&definition(self.operator.keyspace(), self.id));
        match b.await? {
            Some(b) if !read(&b)?.is_dropped() => Ok(()),
            _ => Err(Failure::TenantGone),
        }
    }

    /// Whether the tenant has more than it may.
    pub fn is_full(&self) -> bool {
        let size = self.size.load(Relaxed);
        size > 0 && {
            let most = self.meter.limits().storage;
            most > 0 && size > most
        }
    }

    /// Whether it is time to look how much there is.
    fn is_due(&self, units: u64) -> bool {
        let sized = *lock(&self.sized);
        sized.is_none_or(|(at, before)| {
            at.elapsed() > SIZE_EVERY && (units != before || self.is_full())
        })
    }
}

impl Tenant {
    pub fn is_active(&self) -> bool {
        self.state == state::ACTIVE
    }

    pub fn is_dropped(&self) -> bool {
        self.state == state::DROPPING
    }

    fn is_named(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.to_lowercase()
    }

    /// Whether it can be in the list with the others.
    fn fits(&self, list: &[Tenant]) -> Result<(), Refusal> {
        let others = || list.iter().filter(|o| o.id != self.id);
        if others().any(|o| o.is_named(&self.name)) {
            return Err(Refusal::Exists);
        }
        if !self.user.is_empty() && others().any(|o| o.user == self.user) {
            return Err(Refusal::UserTaken);
        }
        if self.port > 0 && others().any(|o| o.port == self.port) {
            return Err(Refusal::PortTaken);
        }
        Ok(())
    }

    /// Gives it a port if it needs one: the first that is free.
    fn settle(mut self, list: &[Tenant], first: u16) -> Result<Tenant, Refusal> {
        if self.user.is_empty() && self.port == 0 {
            let taken: HashSet<_> = list.iter().map(|o| o.port).collect();
            let free = (first..=u16::MAX).find(|p| !taken.contains(p));
            self.port = free.ok_or(Refusal::NoPort)?;
        }
        self.fits(list)?;
        Ok(self)
    }
}

fn definition(ks: &Keyspace, id: i64) -> Vec<u8> {
    key!(ks, "z", "t", id)
}

fn version(ks: &Keyspace) -> Vec<u8> {
    key!(ks, "z", "v")
}

fn read(b: &[u8]) -> Result<Tenant> {
    decode(b).map_err(|e| Failure::Definition(format!("of a tenant: {e}").into()))
}

/// The list in the keyspace of an operator, ordered by numbers.
async fn list(t: &Txn, ks: &Keyspace) -> Result<Vec<Tenant>> {
    let all = KeyRange::below(&key!(ks, "z", "t"));
    let all = t.tr.get_range(&all.begin, &all.end, RangeOptions::all());
    all.collect()
        .await?
        .iter()
        .map(|kv| read(kv.value))
        .collect()
}

fn put(t: &mut Txn, ks: &Keyspace, x: &Tenant) -> Result<()> {
    let b = encode(x)?;
    let tr = t.writes();
    tr.set(&definition(ks, x.id), &b);
    // Ten bytes for it, and at which one it begins.
    tr.set_versionstamped_value(&version(ks), &[0; 14]);
    Ok(())
}

/// Nothing to change in the accounts of a tenant.
pub fn no_accounts<E>(_: &Arc<Catalog>, _: &mut Changes) -> Result<(), E> {
    Ok(())
}

/// Changes of settings.
type Settings<'a> = &'a [(&'a str, Option<Setting>)];

impl Database {
    /// Changes whenever the list of tenants does.
    pub async fn tenants_version(&self) -> Result<Vec<u8>> {
        let key = version(self.keyspace());
        crate::update!(self, t, {
            let v = t.tr.snapshot().get(&key).await?;
            Ok(v.map_or_else(Vec::new, |v| v.to_vec()))
        })
    }

    /// All tenants, ordered by numbers.
    pub async fn tenants(&self) -> Result<Vec<Tenant>> {
        crate::update!(self, t, list(t, self.keyspace()).await)
    }

    /// The instance of a tenant, which pays with this meter.
    pub fn tenant(&self, id: i64, meter: Arc<Meter>) -> Database {
        let owner = Owner {
            operator: self.clone(),
            id,
            meter,
            size: AtomicI64::new(0),
            sized: Mutex::default(),
        };
        self.owned(self.keyspace().of_tenant(id).name(), Some(owner))
    }

    /// Changes the list of tenants, and what the tenant itself has: all in one transaction, so
    /// that nobody finds a tenant without accounts.
    async fn store_tenant<E>(
        &self,
        id: i64,
        mut edit: impl FnMut(&[Tenant]) -> Result<Tenant, E>,
        settings: Settings<'_>,
        mut accounts: impl FnMut(&Arc<Catalog>, &mut Changes) -> Result<(), E>,
    ) -> Result<Result<Tenant, E>> {
        let ks = self.keyspace();
        let own = self.other(ks.of_tenant(id).name());
        crate::change!(own, d, {
            let x = match edit(&list(d.txn(), ks).await?) {
                Ok(x) => x,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = d.change_accounts(&mut accounts)? {
                return Ok(Err(e));
            }
            d.change_settings(settings)?;
            put(d.txn(), ks, &x)?;
            Ok(Ok(x))
        })
    }

    /// Adds a tenant, which gets a number. If it has neither a user nor a port, it gets the
    /// first free port from `first_port` on.
    pub async fn create_tenant<E: From<Refusal>>(
        &self,
        x: Tenant,
        first_port: u16,
        settings: Settings<'_>,
        accounts: impl FnMut(&Arc<Catalog>, &mut Changes) -> Result<(), E>,
    ) -> Result<Result<Tenant, E>> {
        let key = key!(self.keyspace(), "z", "id");
        let id = crate::update!(self, t, {
            if let Err(e) = x
                .clone()
                .settle(&list(t, self.keyspace()).await?, first_port)
            {
                return Ok(Err(e));
            }
            let b = t.tr.get(&key).await?;
            let b = b.as_deref().and_then(|b| b.try_into().ok());
            let id = b.map_or(1, i64::from_be_bytes);
            t.writes().set(&key, &(id + 1).to_be_bytes());
            Ok(Ok(id))
        })?;
        let id = match id {
            Ok(id) => id,
            Err(e) => return Ok(Err(e.into())),
        };
        let now = Moment::now();
        let new = Tenant {
            id,
            state: state::ACTIVE.into(),
            created: now,
            changed: now,
            ..x
        };
        let edit = |list: &[Tenant]| Ok(new.clone().settle(list, first_port)?);
        self.store_tenant(id, edit, settings, accounts).await
    }

    /// Lets `edit` change a tenant.
    pub async fn change_tenant<E: From<Refusal>>(
        &self,
        name: &str,
        mut edit: impl FnMut(&mut Tenant) -> Result<(), E>,
        settings: Settings<'_>,
        accounts: impl FnMut(&Arc<Catalog>, &mut Changes) -> Result<(), E>,
    ) -> Result<Result<Tenant, E>> {
        let all = self.tenants().await?;
        let Some(id) = all.iter().find(|x| x.is_named(name)).map(|x| x.id) else {
            return Ok(Err(Refusal::Unknown.into()));
        };
        let edit = |list: &[Tenant]| {
            let found = list.iter().find(|x| x.id == id && x.is_named(name));
            let old = found.ok_or(Refusal::Unknown)?;
            if old.is_dropped() {
                return Err(Refusal::Dropped.into());
            }
            let mut x = old.clone();
            edit(&mut x)?;
            x.fits(list)?;
            if x.state != old.state {
                x.changed = Moment::now();
            }
            if x.is_dropped() {
                // Others can have these at once.
                x.name = format!("{} (dropped, {id})", x.name);
                (x.port, x.user) = (0, String::new());
            }
            Ok(x)
        };
        self.store_tenant(id, edit, settings, accounts).await
    }

    /// Removes the data of dropped tenants after a while. What they have used in each hour is
    /// kept. Every server may call it.
    pub async fn remove_dropped(&self) -> Result<()> {
        let now = Moment::now().0;
        let ks = self.keyspace();
        for x in self.tenants().await? {
            if !x.is_dropped() || now - x.changed.0 < DROP_WAIT {
                continue;
            }
            let data = KeyRange::below(ks.of_tenant(x.id).prefix());
            crate::update!(self, t, {
                let tr = t.writes();
                tr.clear_range(&data.begin, &data.end);
                for part in ["t", "a", "b", "m"] {
                    tr.clear(&key!(ks, "z", part, x.id));
                }
                tr.set_versionstamped_value(&version(ks), &[0; 14]);
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The values that tenants have for a setting.
    pub async fn settings_of_tenants(
        &self,
        ids: &[i64],
        name: &str,
    ) -> Result<Vec<Option<String>>> {
        crate::update!(self, t, {
            let view = t.tr.snapshot();
            let asked = |id: &i64| view.get(&self.keyspace().of_tenant(*id).setting(name));
            let asked: Vec<_> = ids.iter().map(asked).collect();
            let mut out = Vec::with_capacity(ids.len());
            for b in asked {
                let b = b.await?;
                let set = b.as_deref().map(decode::<Setting>).transpose();
                let set = set.map_err(|e| Failure::Definition(e.into()))?;
                out.push(set.map(|s| s.value));
            }
            Ok(out)
        })
    }

    /// Looks now and then how much the tenant has to whom the instance belongs.
    pub async fn measure_tenant(&self) -> Result<()> {
        let Some(o) = self.owner() else { return Ok(()) };
        let units = o.meter.used().units();
        if !o.is_due(units) {
            return Ok(());
        }
        let all = KeyRange::below(self.keyspace().prefix());
        let past = self.past_keys();
        let size = crate::update!(self, t, {
            let view = t.tr.snapshot();
            let all = view.estimated_size(&all.begin, &all.end);
            // It is there for others who read, and nobody can remove it.
            let past = view.estimated_size(&past.begin, &past.end).await?;
            Ok((all.await? - past).max(0))
        })?;
        o.size.store(size, Relaxed);
        *lock(&o.sized) = Some((Instant::now(), units));
        if size == 0 {
            return Ok(());
        }
        let (ks, size) = (o.operator.keyspace(), size.to_le_bytes());
        let hour = key!(ks, "z", "g", o.id, hour());
        crate::update!(o.operator, t, {
            let tr = t.writes();
            tr.max(&hour, &size);
            tr.set(&key!(ks, "z", "m", o.id), &size);
            Ok(())
        })
    }

    /// How many bytes one tenant or all have.
    pub async fn sizes(&self, only: Option<i64>) -> Result<BTreeMap<i64, i64>> {
        let all = self.sizes_below("m", only).await?;
        Ok(all.into_iter().map(|((id, _), n)| (id, n)).collect())
    }

    /// The most that they had in each hour since 1970.
    pub async fn hourly_sizes(&self, only: Option<i64>) -> Result<BTreeMap<(i64, i64), i64>> {
        self.sizes_below("g", only).await
    }

    async fn sizes_below(
        &self,
        part: &str,
        only: Option<i64>,
    ) -> Result<BTreeMap<(i64, i64), i64>> {
        let prefix = key!(self.keyspace(), "z", part);
        let r = match only {
            None => KeyRange::below(&prefix),
            Some(id) => {
                let key = key!(self.keyspace(), "z", part, id);
                let end = KeyRange::below(&key).end;
                KeyRange { begin: key, end }
            }
        };
        crate::update!(self, t, {
            let all = t.tr.snapshot();
            let all = all.get_range(&r.begin, &r.end, RangeOptions::all());
            let all = all.collect().await?;
            let of = |kv: fdb::KeyValue<'_>| {
                let mut key = Reader::new(&kv.key[prefix.len()..]);
                let mut number = || key.element().ok()?.as_int();
                let id = number()?;
                let n = i64::from_le_bytes(kv.value.try_into().ok()?);
                Some(((id, number().unwrap_or(0)), n))
            };
            Ok(all.iter().filter_map(of).collect())
        })
    }
}

impl TenantLimits {
    /// Those of a new tenant: none, and what it saves of units lasts for a quarter of an hour.
    pub fn of_new() -> TenantLimits {
        TenantLimits {
            burst_seconds: TenantLimits::USUAL_BURST,
            ..TenantLimits::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenant(id: i64, name: &str, port: u16, user: &str) -> Tenant {
        Tenant {
            id,
            name: name.into(),
            port,
            user: user.into(),
            ..Tenant::default()
        }
    }

    #[test]
    fn names_ports_and_users_are_of_one() {
        let all = [
            tenant(1, "Shop", 3310, ""),
            tenant(2, "blog", 0, "blog"),
            tenant(3, "x (dropped, 3)", 0, ""),
        ];
        let of = |x: Tenant| x.settle(&all, 3310).map(|x| x.port);
        assert_eq!(of(tenant(0, "new", 0, "")), Ok(3311));
        assert_eq!(of(tenant(0, "new", 0, "Blog")), Ok(0));
        assert_eq!(of(tenant(0, "SHOP", 0, "")), Err(Refusal::Exists));
        assert_eq!(of(tenant(0, "new", 3310, "")), Err(Refusal::PortTaken));
        assert_eq!(of(tenant(0, "new", 0, "blog")), Err(Refusal::UserTaken));
        assert_eq!(of(tenant(1, "SHOP", 3310, "")), Ok(3310));
    }
}
