//! Changes of definitions.
//!
//! A change is one transaction, which also writes the metadata version, so that every transaction
//! started afterwards sees it. Those that have used the old definition of a table and write
//! cannot commit any more.
//!
//! The changes of one server wait in line for each other. Those of several servers meet in
//! FoundationDB, where they conflict only if they use the same definitions.

use crate::Arena;
use crate::access::Access;
use crate::catalog::{self, Counting, Index, IndexState, LogCopy, Moment};
use crate::database::Database;
use crate::failure::{Duplicate, Failure, Result};
use crate::foreign;
use crate::key;
use crate::keys::{KeyRange, Keyspace};
use crate::row::READ_APART;
use crate::scan::ReadOptions;
use crate::schemas::{Catalog, METADATA_VERSION, Schema};
use crate::table::Table;
use crate::tuple::Pack;
use crate::txn::{LARGEST, Txn, weigh};
use crate::value::Value;
use fundb_fdb as fdb;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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
        let suffix = &key[self.keyspace().prefix().len()..];
        if !self.changed.iter().any(|k| k == suffix) {
            self.changed.push(suffix.to_vec());
        }
        self.t.set(key, value);
        Ok(())
    }

    /// Begins again if somebody changes a definition meanwhile.
    pub(crate) fn rely_on(&mut self, key: &[u8]) -> Result<()> {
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

    /// The table that has a name. The change relies on its definition.
    fn table(&mut self, (schema, name): TableName) -> Result<Arc<Table>> {
        let key = self.keyspace().table(schema, name);
        self.rely_on(&key)?;
        let found = self.catalog.table(schema, name);
        found.cloned().ok_or(Failure::NoTable)
    }

    /// Fails if there is no such schema, and begins again if it changes.
    fn schema(&mut self, name: &str) -> Result<Arc<Schema>> {
        let key = self.keyspace().schema(name);
        self.rely_on(&key)?;
        let found = self.catalog.schemas.get(name);
        found.cloned().ok_or(Failure::NoSchema)
    }

    /// Stores the definition of a table under its name.
    pub fn put_table(&mut self, (schema, name): TableName, def: &catalog::Table) -> Result<()> {
        // While the table is being rewritten, this has to wait here.
        // One that nobody can read would make the whole catalog unreadable.
        Table::new(Arc::new(def.clone()), self.keyspace(), schema, name)?;
        let key = self.keyspace().table(schema, name);
        self.put(&key, Some(&catalog::encode(def)?))
    }

    /// Gives a new table and its parts ids under which nothing is stored.
    async fn name_table(&mut self, def: &mut catalog::Table) -> Result<()> {
        if let Some(p) = &mut def.partitioning {
            p.anew();
        }
        let parts = def.partitioning.as_ref().map_or(0, |p| p.leaves().count());
        let first = self.t.db.new_ids(1 + parts as u64).await?;
        def.id = first;
        let leaves = def.partitioning.iter_mut().flat_map(|p| p.leaves_mut());
        for (x, id) in leaves.zip(first + 1..) {
            x.id = id;
        }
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
            ix.state = IndexState::Public; // no row is missing in it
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
    fn clear_id(&mut self, id: i64) {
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
/// name given. It may run several times. The value is a `Result`, which the block has too.
#[macro_export]
macro_rules! change {
    ($db:expr, $d:ident, $body:expr) => {{
        let _turn = $db.turn().await;
        $crate::update!($db, t, {
            let mut made = $crate::ddl::Ddl::new(t).await?;
            let $d = &mut made;
            let v: $crate::failure::Result<_> = async { $body }.await;
            let v = v?;
            made.announce()?;
            Ok(v)
        })
    }};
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
            for t in s.tables.values() {
                // A foreign key from elsewhere must not appear meanwhile.
                let key = d.keyspace().table(name, &t.name);
                d.rely_on(&key)?;
                d.drop_table(t)?;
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

    /// Changes a definition in a way that leaves the stored rows as they are.
    pub async fn alter_table(
        &self,
        name: TableName<'_>,
        mut f: impl FnMut(&mut catalog::Table) -> Result<()>,
    ) -> Result<()> {
        crate::change!(self, d, {
            let mut def = (*d.table(name)?.def).clone();
            f(&mut def)?;
            def.lay_out()?;
            d.put_table(name, &def)
        })
    }

    /// Adds an index, which `build` makes for the present definition of the table. The entries
    /// for the rows are part of the same transaction, so the table must not be large. An index
    /// that is built while others write the table will begin here with `IndexState::Building`.
    pub async fn create_index(
        &self,
        name: TableName<'_>,
        mut build: impl FnMut(&catalog::Table) -> Result<Index>,
    ) -> Result<()> {
        let done: Result<()> = crate::change!(self, d, {
            let old = d.table(name)?;
            if old.def.view.is_some() || old.def.sequence.is_some() {
                return Err(Failure::NotATable);
            }
            let mut ix = build(&old.def)?;
            if old.def.index(&ix.name).is_some() {
                return Err(Failure::IndexExists);
            }
            let mut def = (*old.def).clone();
            ix.id = 0;
            add_id(&mut def, &mut ix);
            def.choose_holds(&mut ix);
            ix.state = IndexState::Public;
            let id = ix.id;
            def.indexes.push(ix);
            def.sort_indexes();
            d.put_table(name, &def)?;
            let t = Table::new(Arc::new(def), d.keyspace(), name.0, name.1)?;
            d.fill_index(&old, &Arc::new(t), id).await
        });
        match done {
            // It did not fit, or was too slow.
            Err(Failure::TooLarge) => Err(Failure::TableTooBig),
            Err(e) if e.code() == Some(fdb::Error::TOO_OLD) => Err(Failure::TableTooBig),
            r => r,
        }
    }

    pub async fn drop_index(&self, name: TableName<'_>, index: &str) -> Result<()> {
        crate::change!(self, d, {
            let old = d.table(name)?;
            let id = match old.def.index(index) {
                Some(ix) if ix.is_ordinary() => ix.id,
                _ => return Err(Failure::NoIndex),
            };
            let mut def = (*old.def).clone();
            def.indexes.retain(|ix| ix.id != id);
            d.put_table(name, &def)?;
            for p in &old.parts {
                for (ix, _) in p
                    .indexes
                    .iter()
                    .zip(&old.def.indexes)
                    .filter(|(_, x)| x.id == id)
                {
                    d.clear_range(&KeyRange::below(&ix.prefix));
                }
            }
            Ok(())
        })
    }
}

/// Gives an index an id, unless it has one.
fn add_id(def: &mut catalog::Table, ix: &mut Index) {
    if ix.id == 0 {
        def.next_index_id = def.next_index_id.max(1);
        ix.id = def.next_index_id;
    }
    def.next_index_id = def.next_index_id.max(ix.id + 1);
}

impl Ddl<'_> {
    /// Writes the entries of an index for all rows. Whoever changes one meanwhile conflicts.
    async fn fill_index(&mut self, old: &Arc<Table>, t: &Arc<Table>, id: i64) -> Result<()> {
        let Some(n) = t.def.indexes.iter().position(|ix| ix.id == id) else {
            return Err(Failure::NoIndex);
        };
        let every: Vec<usize> = (0..t.def.columns.len()).collect();
        let packing = self.catalog.packing.clone();
        let access = Access::of_rows(old, &every, &packing);
        let o = ReadOptions {
            locking: true,
            once: true,
            ..ReadOptions::default()
        };
        let mut arena = Arena::new(4 * READ_APART);
        let (mut key, mut value) = (vec![], vec![]);
        for (part, p) in t.parts.iter().enumerate() {
            let ix = &p.indexes[n];
            let mut seen: HashSet<Vec<u8>> = HashSet::new();
            let ranges = [(part, access.all(part))];
            let mut scan = self.t.scan(&access, ranges, &o).await?;
            while let Some(batch) = scan.next_batch(self.t).await? {
                for i in 0..batch.len() {
                    arena.reset();
                    let mut row = vec![Value::NULL; every.len()];
                    batch.read(&access, i, &arena, &mut row)?;
                    let unique = ix
                        .shape
                        .encode(&p.shape, &ix.prefix, &row, &mut key, &mut value);
                    if unique && !seen.insert(key.clone()) {
                        let columns = t.def.indexes[n].columns.iter();
                        return Err(Failure::Duplicate(Box::new(Duplicate {
                            table: t.clone(),
                            index: Some(n),
                            values: columns.map(|&c| row[c].to_owned()).collect(),
                        })));
                    }
                    // Nobody knows the index yet, so nobody can be in the way.
                    self.t.tr.set_quietly(&key, &value);
                    self.t.written += key.len() + value.len();
                    self.t.weight += weigh(key.len(), value.len());
                }
                if self.t.weight > LARGEST {
                    return Err(Failure::TableTooBig);
                }
            }
        }
        self.t.keep_reads()
    }
}
