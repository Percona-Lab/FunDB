//! Changes of definitions.
//!
//! A change is one transaction, which also writes the metadata version, so that every transaction
//! started afterwards sees it. Those that have used the old definition of a table and write
//! cannot commit any more.
//!
//! The changes of one server wait in line for each other. Those of several servers meet in
//! FoundationDB, where they conflict only if they use the same definitions. A change of a table
//! that somebody is at work on for longer, see `build` and `rewrite`, waits until that has ended.

use crate::catalog::{self, Counting, Index, LogCopy, Moment};
use crate::database::Database;
use crate::failure::{Failure, Result};
use crate::foreign;
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::locks::Stop;
use crate::schemas::{Catalog, METADATA_VERSION, Schema};
use crate::table::Table;
use crate::tuple::Pack;
use crate::txn::Txn;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How many bytes of names an entry of the list of changes has at most.
const ENTRY: usize = 50_000;

/// The list of changes is cut off once in so many of them. Servers that have missed more read all
/// definitions.
const CUT: u64 = 256;

/// A change that is being made.
pub struct Ddl<'t> {
    t: &'t mut Txn,
    catalog: Arc<Catalog>,
    /// The keys of definitions that it has written, without the prefix of the keyspace.
    changed: Vec<Vec<u8>>,
}

/// The setting that `Database::identify` makes.
pub const IDENTITY: &str = "server_uuid";

/// The schema and the name of a table.
pub type TableName<'a> = (&'a str, &'a str);

impl Ddl<'_> {
    pub fn catalog(&self) -> &Arc<Catalog> {
        &self.catalog
    }

    pub fn keyspace(&self) -> &Keyspace {
        &self.t.db.0.ks
    }

    pub fn txn(&mut self) -> &mut Txn {
        self.t
    }

    /// Stores a definition, or removes it.
    pub fn put(&mut self, key: &[u8], value: Option<&[u8]>) -> Result<()> {
        self.note(key);
        self.t.set(key, value);
        Ok(())
    }

    fn note(&mut self, key: &[u8]) {
        let suffix = &key[self.keyspace().prefix().len()..];
        if !self.changed.iter().any(|k| k == suffix) {
            self.changed.push(suffix.to_vec());
        }
    }

    /// Begins again if somebody changes a definition meanwhile.
    pub fn rely_on(&mut self, key: &[u8]) -> Result<()> {
        Ok(self.t.tr.add_read_conflict_key(key)?)
    }

    /// Begins again if somebody changes anything in a range meanwhile.
    pub(crate) fn rely_on_all(&mut self, r: &KeyRange) -> Result<()> {
        Ok(self.t.tr.add_read_conflict_range(&r.begin, &r.end)?)
    }

    /// Removes everything in a range, which the history does not get to know.
    pub(crate) fn clear_range(&mut self, r: &KeyRange) {
        self.t.tr.clear_range(&r.begin, &r.end);
        self.t.dirty = true;
    }

    /// Writes the version of the commit as a value.
    pub(crate) fn set_stamp(&mut self, key: &[u8]) {
        // Ten bytes for it, and at which one it begins.
        self.t.tr.set_versionstamped_value(key, &[0; 14]);
        self.t.dirty = true;
    }

    /// Writes what tells others about the change. Before that, others that are at work on the
    /// same tables for longer will have to be noticed: large and prepared transactions.
    #[doc(hidden)]
    pub fn announce(&mut self) -> Result<()> {
        if !self.t.dirty {
            return Ok(());
        }
        let ks = self.t.db.0.ks.clone();
        self.set_stamp(METADATA_VERSION);
        self.set_stamp(&ks.version());
        let list = ks.changes();
        let (mut n, mut names) = (0i64, vec![]);
        let changed = std::mem::take(&mut self.changed);
        for (i, name) in changed.iter().enumerate() {
            names.put_bytes(name);
            if names.len() < ENTRY && i + 1 < changed.len() {
                continue;
            }
            let mut key = list.clone();
            key.extend_from_slice(&[0; 10]);
            key.put_int(n);
            key.extend_from_slice(&(list.len() as u32).to_le_bytes());
            self.t.tr.set_versionstamped_key(&key, &names);
            names.clear();
            n += 1;
        }
        if crate::locks::random().is_multiple_of(CUT)
            && let Some(oldest) = self.t.db.0.catalogs.oldest()
        {
            let end = [&list[..], &oldest, &[0xff]].concat();
            self.clear_range(&KeyRange { begin: list, end });
            let value = Some(&oldest[..]);
            self.t.set(&key!(ks, "m", "y"), value);
        }
        Ok(())
    }

    /// The table that has a name. The change relies on its definition. If somebody is at work on
    /// the table or has locked it, the change begins again when that has ended.
    pub fn table(&mut self, name: TableName) -> Result<Arc<Table>> {
        let t = self.any_table(name)?;
        if t.def.is_kept_from(self.t.lock_owner()) {
            return Err(Failure::Locked(t, true));
        }
        if t.def.is_busy() {
            return Err(Failure::TableBusy);
        }
        Ok(t)
    }

    /// The same for a change that is part of that work.
    pub(crate) fn any_table(&mut self, (schema, name): TableName) -> Result<Arc<Table>> {
        let key = self.keyspace().table(schema, name);
        self.rely_on(&key)?;
        let found = self.catalog.table(schema, name);
        found.cloned().ok_or(Failure::NoTable)
    }

    /// Fails if there is no such schema, and begins again if it changes.
    pub fn schema(&mut self, name: &str) -> Result<Arc<Schema>> {
        let key = self.keyspace().schema(name);
        self.rely_on(&key)?;
        let found = self.catalog.schemas.get(name);
        found.cloned().ok_or(Failure::NoSchema)
    }

    /// Stores the definition of a table under its name.
    pub fn put_table(&mut self, (schema, name): TableName, def: &catalog::Table) -> Result<()> {
        // One that nobody can read would make the whole catalog unreadable.
        Table::new(Arc::new(def.clone()), self.keyspace(), schema, name)?;
        let key = self.keyspace().table(schema, name);
        let me = self.t.lock_owner();
        let waited = |l: &catalog::TableLock| l.waits && l.owner() == me;
        if def.locks.iter().any(waited) {
            let mut def = def.clone();
            def.locks.retain(|l| !waited(l));
            return self.put(&key, Some(&catalog::encode(&def)?));
        }
        self.put(&key, Some(&catalog::encode(def)?))
    }

    /// Does the same without a conflict with transactions that use the table.
    pub(crate) fn put_table_quietly(
        &mut self,
        (schema, name): TableName,
        def: &catalog::Table,
    ) -> Result<()> {
        let key = self.keyspace().table(schema, name);
        self.note(&key);
        self.t.tr.set_quietly(&key, &catalog::encode(def)?);
        self.t.dirty = true;
        Ok(())
    }

    /// Gives new parts of a table ids under which nothing is stored.
    pub(crate) async fn name_parts(&mut self, def: &mut catalog::Table) -> Result<()> {
        let leaves = def.partitioning.iter_mut().flat_map(|p| p.leaves_mut());
        let new: Vec<_> = leaves.filter(|x| x.id == 0).collect();
        if new.is_empty() {
            return Ok(());
        }
        let first = self.t.db.new_ids(new.len() as u64).await?;
        for (x, id) in new.into_iter().zip(first..) {
            x.id = id;
        }
        Ok(())
    }

    /// Gives a new table and its parts ids under which nothing is stored.
    async fn name_table(&mut self, def: &mut catalog::Table) -> Result<()> {
        if let Some(p) = &mut def.partitioning {
            p.anew();
        }
        def.id = self.t.db.new_ids(1).await?;
        self.name_parts(def).await?;
        // All of its rows will be in the last layout.
        def.layouts.clear();
        def.lay_out()?;
        def.counting = if def.sequence.is_some() || def.view.is_some() {
            Counting::No
        } else {
            Counting::Counted
        };
        def.log_copy = LogCopy::Complete;
        for ix in &mut def.indexes {
            ix.state = catalog::IndexState::Public; // no row is missing in it
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        def.created = Moment(now.map_or(0, |d| d.as_secs() as i64 * 1_000_000));
        Ok(())
    }

    /// Removes the definition of a table and all that is stored for it.
    fn drop_table(&mut self, t: &Table) -> Result<()> {
        let key = self.keyspace().table(&t.schema, &t.name);
        self.put(&key, None)?;
        self.clear_id(t.def.id);
        for p in &t.parts {
            self.clear_id(p.id);
        }
        Ok(())
    }

    /// Removes what is stored under an id. Snapshots that need it will have to be asked here.
    pub(crate) fn clear_id(&mut self, id: i64) {
        let ks = self.keyspace().clone();
        for key in [
            ks.auto_increment(id),
            ks.auto_increment(-id),
            ks.counted(id),
        ] {
            self.t.tr.clear(&key);
        }
        let prefixes = [
            ks.rows(id),
            ks.parts(id),
            ks.indexes(id),
            key!(ks, "c", id),
            key!(ks, "w", id),
        ];
        for prefix in prefixes {
            self.clear_range(&KeyRange::below(&prefix));
        }
    }
}

/// Runs a block as a change of definitions of a database, for which it gets a `Ddl` with the
/// name given. It may run several times. The value is a `Result`, which the block has too. If it
/// meets a table that somebody is at work on, it waits for the end of that, see
/// `Database::for_session`.
#[macro_export]
macro_rules! change {
    ($db:expr, $d:ident, $body:expr) => {
        async {
            let mut line = $db.line();
            loop {
                let done: $crate::failure::Result<_> = {
                    let _turn = $db.turn().await;
                    $crate::update!($db, t, {
                        let mut made = $crate::ddl::Ddl::new(t).await?;
                        let $d = &mut made;
                        let v: $crate::failure::Result<_> = async { $body }.await;
                        let v = v?;
                        made.announce()?;
                        Ok(v)
                    })
                };
                match done {
                    Err(
                        why @ ($crate::failure::Failure::TableBusy
                        | $crate::failure::Failure::Locked(..)),
                    ) => line.wait(&why).await?,
                    done => break done,
                }
            }
        }
        .await
    };
}

/// For whom definitions change.
#[derive(Clone, Debug, Default)]
pub struct Requester {
    /// The same as in `Settings`. The locks of its tables are not in its own way.
    pub session: u64,
    /// How long a change waits for a table, as `lock_wait_timeout` of MySQL tells.
    pub patience: Duration,
    /// Ends the wait, and also work that takes long.
    pub stop: Stop,
}

/// Waits for others.
#[doc(hidden)]
pub struct Patience {
    until: Option<Instant>,
    next: Duration,
    stop: Stop,
}

impl Patience {
    pub(crate) fn new(time: Option<Duration>, stop: Stop) -> Patience {
        Patience {
            until: time.and_then(|t| Instant::now().checked_add(t)),
            next: Duration::from_millis(5),
            stop,
        }
    }

    /// Waits a little, and longer each time. It fails if there was time enough.
    pub async fn wait(&mut self) -> Result<()> {
        let left = self
            .until
            .map(|u| u.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return Err(Failure::LockTimeout);
        }
        let time = self.next.min(left.unwrap_or(self.next));
        self.next = (self.next * 3 / 2).min(Duration::from_millis(50));
        match tokio::time::timeout(time, self.stop.stopped()).await {
            Ok(()) => Err(Failure::Interrupted),
            Err(_) => Ok(()),
        }
    }
}

impl<'t> Ddl<'t> {
    #[doc(hidden)]
    pub async fn new(t: &'t mut Txn) -> Result<Ddl<'t>> {
        let catalog = t.catalog().await?;
        // Here is the place to ask whether a tenant may do this.
        Ok(Ddl {
            t,
            catalog,
            changed: vec![],
        })
    }
}

impl Database {
    /// The same instance for the changes of a session. Without that they wait for as long as it
    /// takes.
    pub fn for_session(&self, r: Requester) -> Database {
        Database(self.0.clone(), Some(Arc::new(r)))
    }

    #[doc(hidden)]
    pub fn patience(&self) -> Patience {
        let r = self.1.as_ref();
        let stop = r.map(|r| r.stop.clone()).unwrap_or_default();
        Patience::new(r.map(|r| r.patience), stop)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.1.as_ref().is_some_and(|r| r.stop.is_stopped())
    }

    /// Waits until the other changes of this server are done.
    #[doc(hidden)]
    pub async fn turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.line.lock().await
    }

    /// Stores global values of system variables, or removes them.
    pub async fn change_settings(&self, all: &[(&str, Option<catalog::Setting>)]) -> Result<()> {
        crate::change!(self, d, {
            for (name, value) in all {
                let key = d.keyspace().setting(name);
                let value = value.as_ref().map(catalog::encode).transpose()?;
                d.put(&key, value.as_deref())?;
            }
            Ok(())
        })
    }

    /// Gives the instance what tells it from others, unless it has that already.
    pub async fn identify(&self) -> Result<()> {
        let (a, b) = (
            RandomState::new().hash_one(0),
            RandomState::new().hash_one(1),
        );
        let (a, b) = (a & !0xf000 | 0x4000, b >> 2 | 1 << 63);
        let id = format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            a >> 32,
            a >> 16 & 0xffff,
            a & 0xffff,
            b >> 48,
            b & 0xffff_ffff_ffff
        );
        crate::change!(self, d, {
            if !d.catalog().settings.contains_key(IDENTITY) {
                let key = d.keyspace().setting(IDENTITY);
                let set = catalog::Setting {
                    value: id.clone(),
                    ..Default::default()
                };
                d.put(&key, Some(&catalog::encode(&set)?))?;
            }
            Ok(())
        })
    }

    pub async fn create_schema(&self, name: &str, def: &catalog::Schema) -> Result<()> {
        crate::change!(self, d, {
            match d.schema(name) {
                Ok(_) => return Err(Failure::SchemaExists),
                Err(Failure::NoSchema) => {}
                Err(e) => return Err(e),
            }
            let key = d.keyspace().schema(name);
            d.put(&key, Some(&catalog::encode(def)?))
        })
    }

    pub async fn alter_schema(&self, name: &str, def: &catalog::Schema) -> Result<()> {
        crate::change!(self, d, {
            d.schema(name)?;
            let key = d.keyspace().schema(name);
            d.put(&key, Some(&catalog::encode(def)?))
        })
    }

    /// Drops a schema with its tables and returns how many there were.
    pub async fn drop_schema(&self, name: &str) -> Result<usize> {
        self.drop_schema_if(name, |_| Ok(())).await
    }

    /// The same if `may` does not object to it, which gets the present definitions.
    pub async fn drop_schema_if(
        &self,
        name: &str,
        mut may: impl FnMut(&Catalog) -> Result<()>,
    ) -> Result<usize> {
        crate::change!(self, d, {
            let s = d.schema(name)?;
            may(d.catalog())?;
            // Nobody may add a table meanwhile.
            let all = KeyRange::below(&key!(d.keyspace(), "m", "t", name));
            d.t.tr.add_read_conflict_range(&all.begin, &all.end)?;
            for table in s.tables.keys() {
                let t = d.table((name, table))?;
                d.drop_table(&t)?;
            }
            let all: Vec<TableName> = s.tables.keys().map(|t| (name, &**t)).collect();
            d.touch_parents(s.tables.values().map(|t| &*t.def), &all)?;
            // Its routines and events have to go here too.
            let key = d.keyspace().schema(name);
            d.put(&key, None)?;
            Ok(s.tables.len())
        })
    }

    /// Stores a new table. It gets its ids here, as do its indexes if they have none. `first` is
    /// the first number of AUTO_INCREMENT if that is more than 1.
    pub async fn create_table(
        &self,
        name: TableName<'_>,
        def: &catalog::Table,
        first: u64,
        replace: bool,
    ) -> Result<()> {
        let may = |_: &Catalog| Ok(());
        self.create_table_if(name, def, first, replace, may).await
    }

    /// The same if `may` does not object to it, which gets the present definitions.
    pub async fn create_table_if(
        &self,
        name: TableName<'_>,
        def: &catalog::Table,
        first: u64,
        replace: bool,
        mut may: impl FnMut(&Catalog) -> Result<()>,
    ) -> Result<()> {
        crate::change!(self, d, {
            d.schema(name.0)?;
            match d.table(name) {
                Ok(old) if replace && old.def.view.is_some() == def.view.is_some() => {
                    d.drop_table(&old)?;
                }
                Ok(_) if replace => return Err(Failure::NotATable),
                Ok(_) => return Err(Failure::TableExists),
                Err(Failure::NoTable) => {}
                Err(e) => return Err(e),
            }
            may(d.catalog())?;
            let mut def = def.clone();
            for i in 0..def.indexes.len() {
                let mut ix = def.indexes[i].clone();
                add_id(&mut def, &mut ix);
                def.choose_holds(&mut ix);
                def.indexes[i] = ix;
            }
            def.sort_indexes();
            def.locks.clear();
            d.name_table(&mut def).await?;
            if first > 1 {
                let key = d.keyspace().auto_increment(def.id);
                d.t.set(&key, Some(&first.to_be_bytes()));
            }
            d.put_table(name, &def)?;
            d.touch_parents([&def], &[name])
        })
    }

    /// Drops those of the tables that exist, and returns the others. Unless `if_exist`, it fails
    /// if there are any, and drops none.
    pub async fn drop_tables(&self, names: &[TableName<'_>], if_exist: bool) -> Result<Vec<usize>> {
        self.drop_tables_if(names, if_exist, |_| Ok(())).await
    }

    /// The same if `may` does not object to it, which gets the present definitions.
    pub async fn drop_tables_if(
        &self,
        names: &[TableName<'_>],
        if_exist: bool,
        mut may: impl FnMut(&Catalog) -> Result<()>,
    ) -> Result<Vec<usize>> {
        crate::change!(self, d, {
            let (mut found, mut missing) = (vec![], vec![]);
            for (i, &name) in names.iter().enumerate() {
                match d.table(name) {
                    Ok(t) if t.def.view.is_none() => found.push(t),
                    Ok(_) | Err(Failure::NoTable) => missing.push(i),
                    Err(e) => return Err(e),
                }
            }
            if !missing.is_empty() && !if_exist {
                return Err(Failure::NoTable);
            }
            may(d.catalog())?;
            for t in &found {
                d.drop_table(t)?;
            }
            d.touch_parents(found.iter().map(|t| &*t.def), names)?;
            Ok(missing)
        })
    }

    /// Drops those of the views that exist, and returns the others with whether they are tables.
    /// Unless `if_exist`, it drops none if there are any.
    pub async fn drop_views(
        &self,
        names: &[TableName<'_>],
        if_exist: bool,
    ) -> Result<Vec<(usize, bool)>> {
        crate::change!(self, d, {
            let (mut found, mut others) = (vec![], vec![]);
            for (i, &name) in names.iter().enumerate() {
                match d.table(name) {
                    Ok(t) if t.def.view.is_some() => found.push(t),
                    Ok(_) => others.push((i, true)),
                    Err(Failure::NoTable) => others.push((i, false)),
                    Err(e) => return Err(e),
                }
            }
            if !others.is_empty() && !if_exist {
                return Ok(others);
            }
            for t in found {
                d.drop_table(&t)?;
            }
            Ok(others)
        })
    }

    /// Replaces a table by an empty one with the same definition.
    pub async fn truncate_table(&self, name: TableName<'_>) -> Result<()> {
        self.truncate_table_if(name, |_| Ok(())).await
    }

    /// The same if `may` does not object to it, which gets the present definitions.
    pub async fn truncate_table_if(
        &self,
        name: TableName<'_>,
        mut may: impl FnMut(&Catalog) -> Result<()>,
    ) -> Result<()> {
        crate::change!(self, d, {
            let old = d.table(name)?;
            if old.def.view.is_some() || old.def.sequence.is_some() {
                return Err(Failure::NotATable);
            }
            may(d.catalog())?;
            let mut def = (*old.def).clone();
            d.drop_table(&old)?;
            d.name_table(&mut def).await?;
            d.put_table(name, &def)
        })
    }

    /// Renames tables in order, all or none: from the first name to the second. Foreign keys that
    /// refer to them follow.
    pub async fn rename_tables(&self, names: &[(TableName<'_>, TableName<'_>)]) -> Result<()> {
        crate::change!(self, d, {
            let all: Vec<TableName> = names.iter().flat_map(|(a, b)| [*a, *b]).collect();
            let mut now = d.children_of(&all)?;
            for &(from, to) in names {
                d.schema(to.0)?;
                let [old, new] = [from, to].map(|n| (n.0.to_string(), n.1.to_string()));
                for (name, n) in [(from, &old), (to, &new)] {
                    if now.contains_key(n) {
                        continue;
                    }
                    let t = match d.table(name) {
                        Ok(t) => Some((*t.def).clone()),
                        Err(Failure::NoTable) => None,
                        Err(e) => return Err(e),
                    };
                    now.insert(n.clone(), t);
                }
                let Some(def) = now.insert(old, None).flatten() else {
                    return Err(Failure::NoTable);
                };
                if now.insert(new, Some(def)).flatten().is_some() {
                    return Err(Failure::TableExists);
                }
                foreign::follow(&mut now, from, to);
            }
            // Triggers that have the names will follow here.
            let known: Vec<TableName> = now.keys().map(|(s, n)| (&s[..], &n[..])).collect();
            d.touch_parents(now.values().flatten(), &known)?;
            for ((schema, name), def) in &now {
                match def {
                    Some(def) => d.put_table((schema, name), def)?,
                    None => {
                        let key = d.keyspace().table(schema, name);
                        d.put(&key, None)?;
                    }
                }
            }
            Ok(())
        })
    }
}

/// Gives an index an id, unless it has one.
pub(crate) fn add_id(def: &mut catalog::Table, ix: &mut Index) {
    if ix.id == 0 {
        def.next_index_id = def.next_index_id.max(1);
        ix.id = def.next_index_id;
    }
    def.next_index_id = def.next_index_id.max(ix.id + 1);
}
