//! The definitions that a transaction goes by, and how servers keep them.
//!
//! Every change of definitions is in a list at (ks, "m", "x", version of commit, n), whose
//! values name the keys that have changed. So whoever has the definitions of some version needs to
//! read only those that have changed since then. The list is cut off from time to time; where it
//! begins is at (ks, "m", "y").

use crate::accounts::Accounts;
use crate::catalog::{self, AccountName, Long, Pending};
use crate::compress::Dictionaries;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::table::Table;
use crate::tuple::{self, Element};
use fundb_fdb as fdb;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

/// What FoundationDB tells every transaction along with its read version.
pub(crate) const METADATA_VERSION: &[u8] = b"\xff/metadataVersion";

/// The version of a commit as FoundationDB writes it into keys and values. All 0 if there was
/// none.
pub(crate) type Stamp = [u8; 10];

pub(crate) fn stamp(b: Option<&[u8]>) -> Stamp {
    b.and_then(|b| b.try_into().ok()).unwrap_or_default()
}

/// A database of MySQL with its tables.
#[derive(Clone, Debug, Default)]
pub struct Schema {
    pub def: catalog::Schema,
    pub tables: HashMap<Arc<str>, Arc<Table>>,
}

/// All definitions as of some version. It never changes.
#[derive(Debug, Default)]
pub struct Catalog {
    pub schemas: BTreeMap<Arc<str>, Arc<Schema>>,
    /// By their keys without the prefix of the keyspace.
    dictionaries: BTreeMap<Vec<u8>, catalog::Dictionary>,
    pub packing: Arc<Dictionaries>,
    pub long: Long,
    /// Large transactions that have not ended, and what has to be seen of them, see `large.rs`.
    pub(crate) pending: Arc<[Pending]>,
    pub(crate) over: Arc<[Arc<fdb::Over>]>,
    /// The global values of system variables that were set.
    pub settings: Arc<BTreeMap<Arc<str>, catalog::Setting>>,
    pub accounts: Arc<Accounts>,
    /// The version of the last change.
    pub(crate) own: Stamp,
    /// The tables and indexes that exist, see `has`.
    stored: OnceLock<HashSet<(i64, i64)>>,
}

impl Catalog {
    pub fn table(&self, schema: &str, name: &str) -> Option<&Arc<Table>> {
        self.schemas.get(schema)?.tables.get(name)
    }

    /// The part of it that somebody may know. `table` returns what there is to know of a table,
    /// and nothing if that is not even its name.
    pub fn visible(
        &self,
        schema: impl Fn(&str) -> bool,
        table: impl Fn(&Arc<Table>) -> Option<Arc<Table>>,
    ) -> Catalog {
        let shown = self.schemas.iter().filter(|(name, _)| schema(name));
        let schemas = shown.map(|(name, s)| {
            let tables = s.tables.values().filter_map(&table);
            let tables = tables.map(|t| (Arc::from(&t.name[..]), t)).collect();
            let def = s.def.clone();
            (name.clone(), Arc::new(Schema { def, tables }))
        });
        Catalog {
            schemas: schemas.collect(),
            packing: self.packing.clone(),
            settings: self.settings.clone(),
            accounts: self.accounts.clone(),
            own: self.own,
            ..Catalog::default()
        }
    }

    /// How many tables there are.
    pub fn tables(&self) -> usize {
        self.schemas.values().map(|s| s.tables.len()).sum()
    }

    /// Whether a part of a table exists, and its index if that is not 0, so that every change of
    /// it gets into the history.
    pub(crate) fn has(&self, table: i64, index: i64) -> bool {
        let list = || {
            let mut all = HashSet::new();
            for t in self.schemas.values().flat_map(|s| s.tables.values()) {
                all.insert((t.def.id, 0));
                for p in &t.parts {
                    all.insert((p.id, 0));
                    let open = p.indexes.iter().zip(&t.def.indexes);
                    let open = open.filter(|(_, ix)| ix.state == catalog::IndexState::Public);
                    all.extend(open.map(|(own, _)| (p.id, own.id)));
                }
            }
            all
        };
        self.stored.get_or_init(list).contains(&(table, index))
    }

    /// Takes a definition over, or its absence. `suffix` is its key without the prefix of the
    /// keyspace. Keys of other kinds are ignored.
    fn apply(
        &mut self,
        ks: &Keyspace,
        suffix: &[u8],
        value: Option<&[u8]>,
        before: Option<&Catalog>,
    ) -> Result<()> {
        let bad = |e: String| Failure::Definition(format!("{}: {e}", suffix.escape_ascii()).into());
        let elements = tuple::unpack(suffix)?;
        let texts: Option<Vec<&str>> = elements.iter().map(Element::as_text).collect();
        match texts.as_deref() {
            Some(&["m", "s", name]) => match value {
                Some(b) => {
                    let s = Arc::make_mut(self.schemas.entry(name.into()).or_default());
                    s.def = catalog::decode(b).map_err(bad)?;
                }
                None => _ = self.schemas.remove(name),
            },
            Some(&["m", "t", schema, name]) => {
                let Some(b) = value else {
                    if let Some(s) = self.schemas.get_mut(schema) {
                        Arc::make_mut(s).tables.remove(name);
                    }
                    return Ok(());
                };
                let def: catalog::Table = catalog::decode(b).map_err(bad)?;
                let old = before.and_then(|c| c.table(schema, name));
                let table = match old {
                    Some(old) if *old.def == def => old.clone(),
                    _ => {
                        let mut t = Table::new(Arc::new(def), ks, schema, name)?;
                        if let Some(old) = old {
                            t.take_uses(old);
                        }
                        Arc::new(t)
                    }
                };
                let s = self.schemas.entry(schema.into()).or_default();
                Arc::make_mut(s).tables.insert(name.into(), table);
            }
            Some(["m", "d", _]) => {
                match value {
                    Some(b) => {
                        let def = catalog::decode(b).map_err(bad)?;
                        self.dictionaries.insert(suffix.to_vec(), def);
                    }
                    None => _ = self.dictionaries.remove(suffix),
                }
                self.packing =
                    Arc::new(Dictionaries::new(self.dictionaries.values(), &self.packing));
            }
            Some(&["m", "o", name]) => {
                let all = Arc::make_mut(&mut self.settings);
                match value {
                    Some(b) => _ = all.insert(name.into(), catalog::decode(b).map_err(bad)?),
                    None => _ = all.remove(name),
                }
            }
            Some(&["m", "u", user, host]) => {
                let name = AccountName {
                    user: user.into(),
                    host: host.into(),
                };
                let a = value.map(catalog::decode).transpose().map_err(bad)?;
                Arc::make_mut(&mut self.accounts).set(name, a);
            }
            Some(["o", "l"]) => self.long = Long::read(value).map_err(bad)?,
            Some(["u", "p"]) => {
                let list: Vec<Pending> = value.map_or(Ok(vec![]), catalog::decode).map_err(bad)?;
                self.over = list.iter().filter(|p| p.open).map(|p| p.over(ks)).collect();
                self.pending = list.into();
            }
            _ => {}
        }
        Ok(())
    }

    /// Reads all definitions. What is the same as before is shared with that.
    pub(crate) async fn load(
        ks: &Keyspace,
        view: &fdb::Snapshot,
        before: Option<&Catalog>,
    ) -> Result<Catalog> {
        let own = view.get(&ks.version());
        let others = [ks.long(), ks.pending()].map(|key| {
            let read = view.get(&key);
            (key, read)
        });
        let ranges = ["s", "t", "d", "o", "u"].map(|kind| {
            let r = KeyRange::below(&ks.definitions(kind));
            view.get_range(&r.begin, &r.end, fdb::RangeOptions::all())
        });
        let mut c = Catalog {
            packing: before.map(|b| b.packing.clone()).unwrap_or_default(),
            ..Catalog::default()
        };
        for mut range in ranges {
            while let Some(batch) = range.next_batch().await? {
                for kv in batch.iter() {
                    c.apply(ks, &kv.key[ks.prefix().len()..], Some(kv.value), before)?;
                }
            }
        }
        for (key, read) in others {
            c.apply(
                ks,
                &key[ks.prefix().len()..],
                read.await?.as_deref(),
                before,
            )?;
        }
        c.own = stamp(own.await?.as_deref());
        Ok(c)
    }

    /// Reads what has changed since this catalog. It returns nothing if the list does not go
    /// back that far.
    async fn updated(
        &self,
        ks: &Keyspace,
        view: &fdb::Snapshot,
        own: Stamp,
    ) -> Result<Option<Catalog>> {
        let list = ks.changes();
        let begins = view.get(&key!(ks, "m", "y"));
        let (mut from, to) = (list.clone(), KeyRange::below(&list).end);
        from.extend_from_slice(&self.own);
        from.push(0xff);
        let changes = view.get_range(&from, &to, fdb::RangeOptions::all());
        if stamp(begins.await?.as_deref()) > self.own {
            return Ok(None);
        }
        let mut keys: Vec<Vec<u8>> = vec![];
        for kv in changes.collect().await?.iter() {
            let mut r = tuple::Reader::new(kv.value);
            while !r.is_empty() {
                if let Element::Bytes(b) = r.element()? {
                    keys.push(b.into_owned());
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        let mut c = Catalog {
            schemas: self.schemas.clone(),
            dictionaries: self.dictionaries.clone(),
            packing: self.packing.clone(),
            long: self.long.clone(),
            pending: self.pending.clone(),
            over: self.over.clone(),
            settings: self.settings.clone(),
            accounts: self.accounts.clone(),
            own,
            stored: OnceLock::new(),
        };
        // Schemas come before the tables in them.
        for some in keys.chunks(1000) {
            let reads: Vec<_> = some
                .iter()
                .map(|k| view.get(&[ks.prefix(), k].concat()))
                .collect();
            for (k, read) in some.iter().zip(reads) {
                c.apply(ks, k, read.await?.as_deref(), Some(self))?;
            }
        }
        Ok(Some(c))
    }
}

/// How many catalogs of different versions a server keeps, for transactions that are not at the
/// last one. They share what is the same.
const KEPT: usize = 8;

/// The catalogs that a server has.
#[derive(Default)]
pub(crate) struct Catalogs {
    last: RwLock<Last>,
    /// The last ones, ordered by version.
    recent: Mutex<VecDeque<Arc<Catalog>>>,
    /// Whoever reads definitions.
    loading: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Last {
    catalog: Option<Arc<Catalog>>,
    /// The newest metadata version with which it is known to be right.
    seen: Option<Stamp>,
}

impl Catalogs {
    /// The newest one.
    pub fn last(&self) -> Option<Arc<Catalog>> {
        let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
        last.catalog.clone()
    }

    /// The oldest one that the server still has.
    pub fn oldest(&self) -> Option<Stamp> {
        let list = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        list.front().map(|c| c.own)
    }

    fn find(&self, own: Stamp) -> Option<Arc<Catalog>> {
        let list = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        list.iter().rev().find(|c| c.own == own).cloned()
    }

    fn add(&self, c: &Arc<Catalog>) {
        let mut list = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        let at = list.partition_point(|o| o.own < c.own);
        if list.get(at).is_some_and(|o| o.own == c.own) {
            return;
        }
        list.insert(at, c.clone());
        if at + 1 == list.len() {
            *self.last.write().unwrap_or_else(PoisonError::into_inner) = Last {
                catalog: Some(c.clone()),
                seen: None,
            };
        }
        if list.len() > KEPT {
            list.pop_front();
        }
    }

    /// Returns the catalog for a transaction with this metadata version.
    pub async fn get(
        &self,
        ks: &Keyspace,
        t: &fdb::Transaction,
        metadata: Stamp,
    ) -> Result<Arc<Catalog>> {
        {
            let last = self.last.read().unwrap_or_else(PoisonError::into_inner);
            if last.seen == Some(metadata)
                && let Some(c) = &last.catalog
            {
                return Ok(c.clone());
            }
        }
        let view = t.snapshot();
        if t.is_turned() {
            // It needs the definitions of its time, of which there is no list any more.
            return Ok(Arc::new(
                Catalog::load(ks, &view, self.last().as_deref()).await?,
            ));
        }
        let own = stamp(view.get(&ks.version()).await?.as_deref());
        let found = match self.find(own) {
            Some(c) => c,
            None => self.load(ks, t, &view, own).await?,
        };
        let mut last = self.last.write().unwrap_or_else(PoisonError::into_inner);
        if last.catalog.as_ref().is_some_and(|c| c.own == found.own) {
            // Somebody else's definitions have changed, or ours were not known yet.
            last.seen = last.seen.max(Some(metadata));
        }
        Ok(found)
    }

    async fn load(
        &self,
        ks: &Keyspace,
        t: &fdb::Transaction,
        view: &fdb::Snapshot,
        own: Stamp,
    ) -> Result<Arc<Catalog>> {
        let _turn = self.loading.lock().await;
        if let Some(c) = self.find(own) {
            return Ok(c);
        }
        let last = self.last();
        let mut found = None;
        if let Some(last) = &last
            && last.own < own
        {
            found = last.updated(ks, view, own).await?;
        }
        let c = match found {
            Some(c) => c,
            None => Catalog::load(ks, view, last.as_deref()).await?,
        };
        let c = Arc::new(c);
        if !t.is_turned() {
            self.add(&c);
        }
        Ok(c)
    }
}
