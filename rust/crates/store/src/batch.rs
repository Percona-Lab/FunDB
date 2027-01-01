//! The writes of a statement.
//!
//! Nothing reaches the transaction of FoundationDB until `Batch::apply`, so a statement that
//! fails halfway has no effect. What a batch has counts for itself: a key that it has removed is
//! free.

use crate::access::{Access, Key};
use crate::build::duplicate_key;
use crate::catalog::IndexState;
use crate::failure::{Duplicate, Failure, Result};
use crate::index::IndexShape;
use crate::isolation::decode;
use crate::keys::put_value;
use crate::locks::Hold;
use crate::locks::LockMode;
use crate::log::Overlay;
use crate::pieces::row_of_job;
use crate::rewrite::mark;
use crate::row::{Encoder, LONG_ROW, PART_SIZE, parts_of};
use crate::shape::Shape;
use crate::table::{Part, Table};
use crate::txn::{Alone, Change, Txn, weigh};
use crate::value::{OwnedValue, Value};
use crate::{Arena, Error};
use fundb_fdb as fdb;
use smallvec::SmallVec;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

/// How many checks for unique keys are under way at once. If there were more with very many rows,
/// the last ones would be too old when it is their turn.
const AHEAD: usize = 1000;

/// A key that has to be unique.
struct Check {
    /// The number of the row in the statement.
    row: usize,
    part: u32,
    /// Nothing for the primary key.
    index: Option<usize>,
    /// Where `Batch::keys` has the key.
    key: Range<usize>,
}

/// A check whose answer is awaited later.
struct Later {
    table: Arc<Table>,
    part: u32,
    index: Option<usize>,
    /// What an error needs: the values of the key.
    values: Vec<OwnedValue>,
    reply: fdb::Reply<Option<fdb::Value>>,
}

/// A row that keeps another one from being inserted.
pub struct Conflict {
    pub part: usize,
    key: Key,
    value: fdb::Value,
    parts: Vec<fdb::Value>,
}

impl Conflict {
    /// Reads its columns that `access` wants, which has to be one of rows.
    pub fn read<'a>(
        &'a self,
        access: &'a Access,
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let parts: Vec<&[u8]> = self.parts.iter().map(|p| &p[..]).collect();
        let plan = access.plan(self.part);
        decode(&plan.rows, &self.key, &self.value, &parts, arena, out)
    }
}

impl Conflict {
    /// The key of the row.
    pub(crate) fn key(&self) -> &[u8] {
        &self.key
    }

    /// The bytes that it takes as it is stored.
    pub(crate) fn size(&self) -> usize {
        self.key.len() + self.value.len() + self.parts.iter().map(|p| p.len()).sum::<usize>()
    }
}

type Ahead = HashMap<Key, Option<fdb::Value>>;

/// Collects the writes of one statement.
#[derive(Default)]
pub struct Batch {
    overlay: Overlay,
    changes: Vec<Change>,
    /// Bytes of keys and values that were added.
    size: usize,
    weight: usize,
    /// Has `update` not wait for the read of each key that has to be unique. `checked` tells
    /// whether one is taken.
    pub later: bool,
    waiting: Alone<VecDeque<Later>>,
    /// Nobody else can have the primary keys of rows that `insert` gets.
    pub(crate) owned: bool,
    /// What `expect` has read for `conflicts`, until it is used.
    ahead: Ahead,
    /// The keys in indexes that are not complete which `conflicts` has found in use, and the
    /// indexes. They do not matter if the row is not added, or the other one is removed before.
    doubts: Vec<(usize, Key)>,

    // Memory that is used again.
    encoder: Encoder,
    keys: Vec<u8>,
    checks: Vec<Check>,
    replies: Alone<VecDeque<fdb::Reply<Option<fdb::Value>>>>,
    entry: (Vec<u8>, Vec<u8>),
    other: (Vec<u8>, Vec<u8>),
}

impl Txn {
    /// Reads rows by their keys as they are in the snapshot, without what the transaction has
    /// written.
    pub(crate) async fn stored_rows(
        &self,
        table: &Arc<Table>,
        at: Vec<(usize, Vec<u8>)>,
    ) -> Result<Vec<Option<Conflict>>> {
        let view = self.tr.snapshot();
        let replies: Vec<_> = at.iter().map(|(_, key)| view.get(key)).collect();
        let mut rows = vec![];
        for ((part, key), reply) in at.into_iter().zip(replies) {
            let Some(value) = reply.await? else {
                rows.push(None);
                continue;
            };
            let p = &table.parts[part];
            let mut parts = vec![];
            for i in 0..parts_of(&value)? {
                parts.push(view.get(&p.part_key(&key, i)));
            }
            let mut row = Conflict {
                part,
                key: Key::from_vec(key),
                value,
                parts: vec![],
            };
            for p in parts {
                row.parts.push(p.await?.ok_or(Error::Missing)?);
            }
            rows.push(Some(row));
        }
        Ok(rows)
    }

    /// Returns an empty batch for a statement.
    pub fn batch(&mut self) -> Box<Batch> {
        self.spare.take().unwrap_or_default()
    }
}

/// How many parts a stored row can have besides its value, without looking at what is stored.
fn most_parts(shape: &Shape, row: &[Value]) -> usize {
    let size = row.iter().map(|v| v.s.len() + 16).sum::<usize>();
    if size <= LONG_ROW && !shape.external {
        return 0;
    }
    // Values that fit into one part are not divided, so parts can be half empty.
    2 * size / PART_SIZE + 1
}

/// Whether an entry of an index can be different for two versions of a row.
fn touches(ix: &IndexShape, old: &[Value], row: &[Value]) -> bool {
    ix.columns().any(|c| old[c] != row[c])
}

impl Batch {
    /// Empties it, for a statement that begins again.
    pub fn clear(&mut self) {
        self.overlay.clear();
        self.changes.clear();
        (self.size, self.weight) = (0, 0);
        (self.later, self.owned) = (false, false);
        self.waiting.get().clear();
        self.ahead.clear();
        self.doubts.clear();
        self.replies.get().clear();
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// What it is for the limit of FoundationDB.
    pub(crate) fn weight(&self) -> usize {
        self.weight
    }

    /// How many rows it has written or removed.
    pub fn rows(&self) -> usize {
        self.changes.len()
    }

    pub(crate) fn put(&mut self, key: &[u8], value: Option<&[u8]>) -> u32 {
        let size = value.map_or(0, <[u8]>::len);
        self.size += key.len() + size;
        self.weight += weigh(key.len(), size);
        self.overlay.put(key, value)
    }

    /// Fails if the transaction is larger than it may be with what the batch has.
    fn check_size(&self, t: &mut Txn) -> Result<()> {
        // Nobody knows before the commit whether one that is a little smaller is too large for
        // FoundationDB.
        t.check_size(self.size)?;
        t.batched = self.overlay.memory();
        t.note_memory()
    }

    /// Writes a row, or removes it if there is no new one.
    fn put_row(
        &mut self,
        t: &mut Txn,
        (table, part): (&Arc<Table>, usize),
        key: &[u8],
        old: Option<&[Value]>,
        row: Option<&[Value]>,
    ) -> Result<()> {
        if table.def.is_locked_for(t.lock_owner(), true) {
            return Err(Failure::Locked(table.clone(), true));
        }
        let p = &table.parts[part];
        let mut parts = 0;
        let write;
        if let Some(row) = row {
            let c = match &t.catalog {
                Some(c) => Some(c.clone()),
                None => t.db.cached_catalog(),
            };
            let dictionaries = c.map(|c| c.packing.clone()).unwrap_or_default();
            let packing = match &t.settings.packing {
                Some(p) => p.clone(),
                None => t.db.packing(),
            };
            let mut encoder = std::mem::take(&mut self.encoder);
            p.encode(row, &packing, &dictionaries, &mut encoder)?;
            write = self.put(key, Some(&encoder.value));
            for (i, b) in encoder.parts.iter().enumerate() {
                self.put(&p.part_key(key, i), Some(b));
            }
            parts = encoder.parts.len();
            self.encoder = encoder;
        } else {
            write = self.put(key, None);
        }
        if let Some(old) = old {
            for i in parts..most_parts(&p.shape, old) {
                self.put(&p.part_key(key, i), None);
            }
        }
        if let Some(r) = table.def.rewrite.as_ref().filter(|r| r.covers(p.id)) {
            if r.closing {
                return Err(Failure::Closing(table.clone()));
            }
            let row = table.row_part(key).ok_or(Error::Corrupt("key"))?;
            let key = row_of_job(&t.db.0.ks, r.id, "t", row);
            self.put(&key, Some(&mark()));
        }
        self.changes.push(Change {
            table: table.clone(),
            part: part as u32,
            write,
            added: row.is_some() as i8 - old.is_some() as i8,
        });
        self.check_size(t)
    }

    /// The failure for a key that exists. It waits first for whoever is at work on the row that
    /// has it, and who may remove that.
    async fn duplicate(
        t: &mut Txn,
        (table, part): (&Arc<Table>, usize),
        index: Option<usize>,
        stored: Option<&[u8]>,
        row: &[Value<'_>],
    ) -> Failure {
        if let (Some(i), Some(stored)) = (index, stored) {
            let p = &table.parts[part];
            let mut owner = p.rows.clone();
            let found = p.indexes[i].shape.primary_key(&[], stored, &mut owner);
            if let Err(e) = found {
                return e.into();
            }
            if let Err(e) = t.lock_key(&owner, Hold::Alone, true).await {
                return e;
            }
        }
        duplicate(table, index, row)
    }

    /// Notes that an index which is not complete cannot be completed, as two rows have the same
    /// key. The statement does not know of the index, so it does not fail.
    fn spoil(&mut self, t: &Txn, table: &Table, index: usize, values: &[OwnedValue]) -> Result<()> {
        let key = duplicate_key(&t.db.0.ks, table.def.id, table.def.indexes[index].id);
        let values = serde_json::to_vec(values).map_err(|_| Error::Definition)?;
        self.put(&key, Some(&values));
        Ok(())
    }

    /// Notes which keys a row needs for itself: its own one and those in unique indexes.
    fn list_keys(&mut self, table: &Arc<Table>, part: usize, n: usize, row: &[Value]) {
        let p = &table.parts[part];
        let from = self.keys.len();
        self.keys.extend_from_slice(&p.rows);
        for &c in &p.shape.primary_key {
            put_value(&mut self.keys, &row[c], 0);
        }
        self.checks.push(Check {
            row: n,
            part: part as u32,
            index: None,
            key: from..self.keys.len(),
        });
        for (i, ix) in p.indexes.iter().enumerate() {
            let (key, value) = &mut self.entry;
            if ix.shape.unique && ix.shape.encode(&p.shape, &ix.prefix, row, key, value) {
                let from = self.keys.len();
                self.keys.extend_from_slice(key);
                self.checks.push(Check {
                    row: n,
                    part: part as u32,
                    index: Some(i),
                    key: from..self.keys.len(),
                });
            }
        }
    }

    /// Lists the keys of all rows and locks them: whoever has just written one of them decides
    /// whether it is a duplicate.
    async fn prepare(&mut self, t: &mut Txn, table: &Arc<Table>, rows: &[Value<'_>]) -> Result<()> {
        t.depend_on(table);
        self.keys.clear();
        self.checks.clear();
        for (n, row) in rows.chunks_exact(table.def.columns.len()).enumerate() {
            let part = t.db.part_of(table, row)?;
            self.list_keys(table, part, n, row);
        }
        if t.settings.lock_mode != LockMode::Optimistic {
            let keys = self.checks.iter().map(|c| &self.keys[c.key.clone()]);
            t.lock_keys(keys, Hold::Alone, true).await?;
        }
        Ok(())
    }

    /// Adds rows, which follow each other in `rows` with a value for each column. It fails with
    /// the first duplicate key.
    pub async fn insert(
        &mut self,
        t: &mut Txn,
        table: &Arc<Table>,
        rows: &[Value<'_>],
    ) -> Result<()> {
        self.prepare(t, table, rows).await?;
        let width = table.def.columns.len();
        let checks = std::mem::take(&mut self.checks);
        let keys = std::mem::take(&mut self.keys);
        self.replies.get().clear();
        let owned = self.owned;
        let asks = |c: &Check| !(owned && c.index.is_none());
        let mut sent = 0;
        let mut own = 0; // where the key of the row is
        for (i, c) in checks.iter().enumerate() {
            while sent < checks.len() && sent < i + AHEAD {
                if !asks(&checks[sent]) {
                    sent += 1;
                    continue;
                }
                let key = &keys[checks[sent].key.clone()];
                t.statement.spans.add_key(key, true);
                self.replies.get().push_back(t.tr.get(key));
                t.work.requests += 1;
                sent += 1;
            }
            let row = &rows[c.row * width..][..width];
            let at = (table, c.part as usize);
            let reply = match asks(c) {
                true => self.replies.get().pop_front(),
                false => None,
            };
            let taken = match (self.overlay.get(&keys[c.key.clone()]), reply) {
                (Some(Some(_)), _) => Some(None),
                (None, Some(reply)) => reply.await?.map(Some),
                _ => None,
            };
            match (taken, unfinished(table, c.index)) {
                (None, _) => {}
                (Some(_), Some(index)) => {
                    self.spoil(t, table, index, &key_values(table, c.index, row))?;
                }
                (Some(None), None) => return Err(duplicate(table, c.index, row)),
                (Some(Some(v)), None) => {
                    return Err(Self::duplicate(t, at, c.index, Some(&v), row).await);
                }
            }
            if c.index.is_none() {
                own = i;
            }
            if checks.get(i + 1).is_none_or(|next| next.row != c.row) {
                self.add(t, at, &keys[checks[own].key.clone()], row)?;
            }
        }
        (self.checks, self.keys) = (checks, keys);
        Ok(())
    }

    /// Adds a row for which `conflicts` has just found nothing.
    pub fn insert_new(&mut self, t: &mut Txn, table: &Arc<Table>, row: &[Value]) -> Result<()> {
        for (i, key) in std::mem::take(&mut self.doubts) {
            if self.overlay.get(&key).is_none_or(|v| v.is_some()) {
                self.spoil(t, table, i, &key_values(table, Some(i), row))?;
            }
        }
        let part = t.db.part_of(table, row)?;
        let mut key = std::mem::take(&mut self.keys);
        table.parts[part].row_key(row, &mut key);
        let done = self.add(t, (table, part), &key, row);
        self.keys = key;
        done
    }

    fn add(
        &mut self,
        t: &mut Txn,
        (table, part): (&Arc<Table>, usize),
        key: &[u8],
        row: &[Value],
    ) -> Result<()> {
        self.put_row(t, (table, part), key, None, Some(row))?;
        let p = &table.parts[part];
        for i in 0..p.indexes.len() {
            self.put_entry(p, i, row);
        }
        // Here is the place for FULLTEXT, VECTOR and SPATIAL indexes, as in `update` and
        // `delete`.
        p.uses.inserted.fetch_add(1, Relaxed);
        Ok(())
    }

    fn put_entry(&mut self, p: &Part, i: usize, row: &[Value]) {
        let (mut key, mut value) = std::mem::take(&mut self.entry);
        let ix = &p.indexes[i];
        ix.shape
            .encode(&p.shape, &ix.prefix, row, &mut key, &mut value);
        self.put(&key, Some(&value));
        self.entry = (key, value);
    }

    /// Fails if somebody has a key that a changed row is to get.
    async fn claim(
        &mut self,
        t: &mut Txn,
        at: (&Arc<Table>, usize),
        index: Option<usize>,
        key: &[u8],
        row: &[Value<'_>],
    ) -> Result<()> {
        t.lock_key(key, Hold::Alone, true).await?;
        let unfinished = unfinished(at.0, index);
        match (self.overlay.get(key).map(|v| v.is_some()), unfinished) {
            (Some(true), Some(i)) => {
                return self.spoil(t, at.0, i, &key_values(at.0, index, row));
            }
            (Some(true), None) => return Err(duplicate(at.0, index, row)),
            (Some(false), _) => return Ok(()),
            (None, _) => {}
        }
        t.statement.spans.add_key(key, true);
        t.work.requests += 1;
        let reply = t.tr.get(key);
        if self.later {
            self.waiting.get().push_back(Later {
                table: at.0.clone(),
                part: at.1 as u32,
                index,
                values: key_values(at.0, index, row),
                reply,
            });
            return self.check_waiting(t, AHEAD).await;
        }
        match (reply.await?, unfinished) {
            (None, _) => Ok(()),
            (Some(_), Some(i)) => self.spoil(t, at.0, i, &key_values(at.0, index, row)),
            (Some(v), None) => Err(Self::duplicate(t, at, index, Some(&v), row).await),
        }
    }

    /// Waits for the keys that `update` has looked for.
    pub async fn checked(&mut self, t: &mut Txn) -> Result<()> {
        self.check_waiting(t, 0).await
    }

    async fn check_waiting(&mut self, t: &mut Txn, left: usize) -> Result<()> {
        while self.waiting.get().len() > left {
            let Some(w) = self.waiting.get().pop_front() else {
                break;
            };
            if let Some(v) = w.reply.await? {
                if let Some(i) = unfinished(&w.table, w.index) {
                    self.spoil(t, &w.table, i, &w.values)?;
                    continue;
                }
                let at = (&w.table, w.part as usize);
                let mut e = Self::duplicate(t, at, w.index, Some(&v), &[]).await;
                if let Failure::Duplicate(d) = &mut e {
                    d.values = w.values;
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// Replaces a row that was read. Both have a value for each column.
    pub async fn update(
        &mut self,
        t: &mut Txn,
        table: &Arc<Table>,
        old: &[Value<'_>],
        row: &[Value<'_>],
    ) -> Result<()> {
        t.depend_on(table);
        let from = t.db.part_of(table, old)?;
        let to = t.db.part_of(table, row)?;
        let mut anew: Vec<Value<'_>>;
        let mut row = row;
        if from != to
            && let Some((c, counter)) = table.hidden_key()
        {
            // The hidden key may be in use in the other part.
            let id = t.db.take_numbers(table, counter, 1).await?;
            anew = row.to_vec();
            anew[c].n = id;
            row = &anew;
        }
        let (p, q) = (&table.parts[from], &table.parts[to]);
        let (mut old_key, mut key) = (Key::new(), Key::new());
        let mut buffer = std::mem::take(&mut self.keys);
        p.row_key(old, &mut buffer);
        old_key.extend_from_slice(&buffer);
        q.row_key(row, &mut buffer);
        key.extend_from_slice(&buffer);
        self.keys = buffer;
        let moved = old_key != key;
        if moved {
            self.claim(t, (table, to), None, &key, row).await?;
            self.put_row(t, (table, from), &old_key, Some(old), None)?;
            self.put_row(t, (table, to), &key, None, Some(row))?;
        } else {
            self.put_row(t, (table, from), &key, Some(old), Some(row))?;
        }
        for (i, (a, b)) in p.indexes.iter().zip(&q.indexes).enumerate() {
            if !moved && !touches(&a.shape, old, row) {
                continue;
            }
            let (mut before, mut after) = (
                std::mem::take(&mut self.other),
                std::mem::take(&mut self.entry),
            );
            let (k, v) = &mut before;
            a.shape.encode(&p.shape, &a.prefix, old, k, v);
            let (k, v) = &mut after;
            let unique = b.shape.encode(&q.shape, &b.prefix, row, k, v);
            if before.0 != after.0 {
                if unique {
                    self.claim(t, (table, to), Some(i), &after.0, row).await?;
                }
                self.put(&before.0, None);
                self.put(&after.0, Some(&after.1));
            } else if before.1 != after.1 {
                self.put(&after.0, Some(&after.1));
            }
            (self.other, self.entry) = (before, after);
        }
        p.uses.updated.fetch_add(1, Relaxed);
        Ok(())
    }

    /// Removes a row that was read, with its entries in indexes.
    pub fn delete(&mut self, t: &mut Txn, table: &Arc<Table>, row: &[Value]) -> Result<()> {
        t.depend_on(table);
        let part = t.db.part_of(table, row)?;
        let p = &table.parts[part];
        let mut key = std::mem::take(&mut self.keys);
        p.row_key(row, &mut key);
        let done = self.put_row(t, (table, part), &key, Some(row), None);
        self.keys = key;
        done?;
        for ix in &p.indexes {
            let (mut key, mut value) = std::mem::take(&mut self.entry);
            ix.shape
                .encode(&p.shape, &ix.prefix, row, &mut key, &mut value);
            self.put(&key, None);
            self.entry = (key, value);
        }
        p.uses.deleted.fetch_add(1, Relaxed);
        Ok(())
    }

    /// Reads and locks ahead what `conflicts` needs for some rows, so that it does not have to
    /// wait for each of them. There should not be more than some hundreds.
    pub async fn expect(
        &mut self,
        t: &mut Txn,
        table: &Arc<Table>,
        rows: &[Value<'_>],
    ) -> Result<()> {
        self.prepare(t, table, rows).await?;
        self.ahead.clear();
        let view = t.tr.snapshot();
        for checks in self.checks.chunks(AHEAD) {
            let keys = checks.iter().map(|c| &self.keys[c.key.clone()]);
            let replies: Vec<_> = keys.clone().map(|k| view.get(k)).collect();
            t.work.requests += replies.len() as u64;
            for (key, reply) in keys.zip(replies) {
                self.ahead.insert(Key::from_slice(key), reply.await?);
            }
        }
        Ok(())
    }

    /// Returns what a key has, as the statement sees it.
    async fn look(
        overlay: &Overlay,
        ahead: &mut Ahead,
        t: &mut Txn,
        key: &[u8],
    ) -> Result<Option<fdb::Value>> {
        if let Some(v) = overlay.get(key) {
            return Ok(v.map(|v| v.to_vec().into()));
        }
        t.statement.spans.add_key(key, false);
        if let Some(v) = ahead.remove(key) {
            return Ok(v);
        }
        t.work.requests += 1;
        Ok(t.tr.snapshot().get(key).await?)
    }

    /// Returns the rows that keep a row from being inserted because they have the same primary or
    /// unique key, in the order of the keys. They are locked.
    pub async fn conflicts(
        &mut self,
        t: &mut Txn,
        table: &Arc<Table>,
        row: &[Value<'_>],
    ) -> Result<Vec<Conflict>> {
        let part = t.db.part_of(table, row)?;
        self.prepare(t, table, row).await?;
        let p = &table.parts[part];
        let mut owners: SmallVec<[Key; 4]> = SmallVec::new();
        self.doubts.clear();
        for c in &self.checks {
            let key = &self.keys[c.key.clone()];
            let Some(i) = c.index else {
                owners.push(Key::from_slice(key));
                continue;
            };
            if let Some(v) = Self::look(&self.overlay, &mut self.ahead, t, key).await? {
                if unfinished(table, c.index).is_some() {
                    self.doubts.push((i, Key::from_slice(key)));
                    continue;
                }
                let mut owner = p.rows.clone();
                p.indexes[i].shape.primary_key(&[], &v, &mut owner)?;
                if !owners.iter().any(|o| o[..] == owner[..]) {
                    owners.push(Key::from_vec(owner));
                }
            }
        }
        let mut list = vec![];
        for key in owners {
            t.lock_key(&key, Hold::Alone, true).await?;
            let Some(value) = Self::look(&self.overlay, &mut self.ahead, t, &key).await? else {
                continue;
            };
            let mut parts = vec![];
            for i in 0..parts_of(&value)? {
                let part =
                    Self::look(&self.overlay, &mut self.ahead, t, &p.part_key(&key, i)).await?;
                parts.push(part.ok_or(Error::Missing)?);
            }
            list.push(Conflict {
                part,
                key,
                value,
                parts,
            });
        }
        Ok(list)
    }

    /// Moves the writes into the transaction. The batch is empty then.
    pub fn apply(mut self: Box<Self>, t: &mut Txn) -> Result<()> {
        self.flush(t)?;
        t.spare = Some(self);
        Ok(())
    }

    /// Does the same in the middle of a statement, so that its later reads see the changes.
    /// Whoever uses it has to go back to an earlier point if the statement fails, for which the
    /// transaction has to be one of several statements.
    pub fn flush(&mut self, t: &mut Txn) -> Result<()> {
        if !self.waiting.get().is_empty() {
            return Err(Error::Missing.into()); // `checked` was forgotten
        }
        if self.changes.is_empty() {
            self.clear();
            return Ok(());
        }
        let changes = std::mem::take(&mut self.changes);
        for c in &changes {
            t.tally(c, 1);
            if let Some(s) = &mut t.split {
                s.note_behind(&c.table, c.part, self.overlay.chunk.key_of(c.write));
            }
        }
        t.write(self.overlay.take(), changes);
        self.clear();
        t.batched = 0;
        t.note_memory()
    }
}

/// The index if it is not complete yet.
fn unfinished(table: &Table, index: Option<usize>) -> Option<usize> {
    index.filter(|&i| table.def.indexes[i].state == IndexState::Building)
}

/// The values of a key that exists already.
fn key_values(table: &Table, index: Option<usize>, row: &[Value]) -> Vec<OwnedValue> {
    let columns = match index {
        Some(i) => &table.def.indexes[i].columns,
        None => &table.def.primary_key,
    };
    let values = columns.iter().filter_map(|&c| row.get(c));
    values.map(Value::to_owned).collect()
}

fn duplicate(table: &Arc<Table>, index: Option<usize>, row: &[Value]) -> Failure {
    Failure::Duplicate(Box::new(Duplicate {
        table: table.clone(),
        index,
        values: key_values(table, index, row),
    }))
}

/// Returns the failure for a row that cannot be stored because of another one that `conflicts`
/// has found.
pub fn duplicate_of(table: &Arc<Table>, part: usize, other: &[Value], row: &[Value]) -> Failure {
    let p = &table.parts[part];
    let (mut a, mut b) = (vec![], vec![]);
    p.row_key(other, &mut a);
    p.row_key(row, &mut b);
    if a == b {
        return duplicate(table, None, row);
    }
    let (mut value, mut index) = (vec![], None);
    for (i, ix) in p.indexes.iter().enumerate() {
        let unique = ix
            .shape
            .encode(&p.shape, &ix.prefix, other, &mut a, &mut value)
            && ix
                .shape
                .encode(&p.shape, &ix.prefix, row, &mut b, &mut value);
        if unique && a == b {
            index = Some(i);
            break;
        }
    }
    duplicate(table, index, row)
}
