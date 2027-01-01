//! Whether the indexes of a table have what its rows have.

use crate::access::Access;
use crate::catalog::{Counting, IndexState};
use crate::database::Database;
use crate::ddl::TableName;
use crate::failure::{Failure, Result};
use crate::key;
use crate::keys::KeyRange;
use crate::row::{READ_APART, parts_of};
use crate::scan::ReadOptions;
use crate::table::Table;
use crate::txn::Txn;
use crate::value::Value;
use crate::{Arena, Error, tuple};
use foldhash::quality::FixedState;
use fundb_fdb as fdb;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Arc;

/// What a table has.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub rows: u64,
    /// The table keeps the number of its rows.
    pub counted: bool,
    /// Each thing that is wrong, but not more than `MANY` of a kind.
    pub wrong: Vec<String>,
}

const MANY: usize = 20;

/// So many different entries are compared one by one at a time.
const DETAILS: usize = 1 << 20;

/// Entries of an index without an order: how many there are, and the sum of their hashes.
#[derive(Clone, Copy, Default, PartialEq)]
struct Sum(u64, [u64; 2]);

impl Sum {
    fn add(&mut self, key: &[u8], value: &[u8]) {
        self.0 += 1;
        for (seed, sum) in self.1.iter_mut().enumerate() {
            let h = FixedState::with_seed(seed as u64).hash_one((key, value));
            *sum = sum.wrapping_add(h);
        }
    }
}

/// Entries of rows that the index does not have, or the other way round.
type Odd = HashMap<Vec<u8>, i64>;

/// Notes an entry of a row, or takes one of the index away from them.
fn note(odd: &mut Odd, key: &[u8], value: &[u8], by: i64) {
    let whole = [&(key.len() as u32).to_be_bytes(), key, value].concat();
    if let Some(n) = odd.get_mut(&whole) {
        *n += by;
        if *n == 0 {
            odd.remove(&whole);
        }
    } else if odd.len() < DETAILS {
        odd.insert(whole, by);
    }
}

fn describe(key: &[u8]) -> String {
    match tuple::unpack(key) {
        Ok(e) => format!("{e:?}"),
        Err(_) => key.escape_ascii().to_string(),
    }
}

impl Database {
    /// Compares all indexes of a table with its rows, as of one version.
    pub async fn check_table(&self, (schema, name): TableName<'_>) -> Result<Checked> {
        crate::update!(self, t, {
            t.settings.long = true;
            t.several();
            let c = t.catalog().await?;
            let table = c.table(schema, name).ok_or(Failure::NoTable)?.clone();
            t.check(&table, &c.packing).await
        })
    }

    /// Counts the keys of tables and indexes that do not exist, for tests.
    pub async fn orphans(&self) -> Result<usize> {
        crate::update!(self, t, {
            let c = t.catalog().await?;
            let mut known = HashSet::new();
            for table in c.schemas.values().flat_map(|s| s.tables.values()) {
                known.insert((table.def.id, 0));
                for p in &table.parts {
                    known.insert((p.id, 0));
                    known.extend(p.indexes.iter().map(|ix| (p.id, ix.id)));
                }
                if let Some(r) = &table.def.rewrite {
                    known.insert((r.id, 0));
                    let parts = r.parts.iter().flat_map(|&(a, b)| a..=b);
                    known.extend(parts.map(|id| (id, 0)));
                }
            }
            let rewritten: Vec<i64> = known.iter().map(|k| k.0).collect();
            let mut n = 0;
            for kind in ["r", "b", "i", "c", "w"] {
                let mut r = KeyRange::below(&key!(self.keyspace(), kind));
                loop {
                    let view = t.tr.snapshot();
                    let first = view.get_range(&r.begin, &r.end, fdb::RangeOptions::first(1));
                    let first = first.collect().await?;
                    let Some(at) = first.iter().next() else { break };
                    let suffix = &at.key[self.keyspace().prefix().len()..];
                    let list = tuple::unpack(suffix)?;
                    let id = |i: usize| list.get(i).and_then(|e| e.as_int()).unwrap_or(0);
                    let (table, index) = (id(1), if kind == "i" { id(2) } else { 0 });
                    let mut prefix = key!(self.keyspace(), kind, table);
                    // A table that is being written has the entries of indexes that come.
                    let mine = known.contains(&(table, index))
                        || kind == "i" && !c.has(table, 0) && rewritten.contains(&table);
                    if kind == "i" {
                        prefix = key!(self.keyspace(), kind, table, index);
                    }
                    let all = KeyRange::below(&prefix);
                    if !mine {
                        t.below(&prefix, |_, _| n += 1).await?;
                    }
                    r.begin = all.end;
                }
            }
            Ok(n)
        })
    }
}

impl Txn {
    async fn check(
        &mut self,
        table: &Arc<Table>,
        packing: &Arc<crate::compress::Dictionaries>,
    ) -> Result<Checked> {
        let every: Vec<usize> = (0..table.def.columns.len()).collect();
        let access = Access::of_rows(table, &every, packing);
        let mut done = Checked {
            counted: table.def.counting == Counting::Counted,
            ..Checked::default()
        };
        let db = self.db.clone();
        let leaves = table.def.partitioning.iter().flat_map(|p| p.leaves());
        let unchecked: Vec<i64> = leaves.filter(|x| x.unchecked).map(|x| x.id).collect();
        for part in 0..table.parts.len() {
            let p = &table.parts[part];
            let mut sums = vec![Sum::default(); p.indexes.len()];
            let (mut rows, mut pieces, mut strangers) = (0, 0, 0);
            self.entries(&access, part, |row, entries, n| {
                (rows, pieces) = (rows + 1, pieces + n);
                let belongs = table.parts.len() == 1 || db.part_of(table, row).ok() == Some(part);
                strangers += !belongs as u64;
                for (i, key, value) in entries {
                    sums[*i].add(key, value);
                }
            })
            .await?;
            done.rows += rows;
            if strangers > 0 && !unchecked.contains(&p.id) {
                let text = format!("{strangers} rows are in a partition where they do not belong");
                done.wrong.push(text);
            }
            let mut there = 0;
            self.below(&p.big, |_, _| there += 1).await?;
            if there != pieces {
                let text = format!("{there} parts of large rows instead of {pieces}");
                done.wrong.push(text);
            }
            if let Some(n) = self.count(table, Some(&[part])).await?
                && n != rows as i64
            {
                done.wrong.push(format!("{rows} rows, but counted {n}"));
            }
            for (i, ix) in p.indexes.iter().enumerate() {
                if table.def.indexes[i].state != IndexState::Public {
                    continue;
                }
                let mut sum = Sum::default();
                self.below(&ix.prefix, |k, v| sum.add(k, v)).await?;
                if sum == sums[i] {
                    continue;
                }
                let mut odd = Odd::new();
                self.below(&ix.prefix, |k, v| note(&mut odd, k, v, -1))
                    .await?;
                self.entries(&access, part, |_, entries, _| {
                    for (_, k, v) in entries.iter().filter(|e| e.0 == i) {
                        note(&mut odd, k, v, 1);
                    }
                })
                .await?;
                for (whole, n) in odd.iter().take(MANY) {
                    let size = whole.first_chunk().map_or(0, |b| u32::from_be_bytes(*b));
                    let key = describe(whole.get(4..4 + size as usize).unwrap_or_default());
                    done.wrong.push(match *n > 0 {
                        true => format!("missing index entry {key}"),
                        false => format!("index entry {key} without matching row"),
                    });
                }
            }
        }
        Ok(done)
    }

    /// Calls `each` for the rows of a part with their index entries, each with the number of the
    /// index, and in how many keys the row has parts of its own.
    async fn entries(
        &mut self,
        access: &Access,
        part: usize,
        mut each: impl FnMut(&[Value], &[(usize, Vec<u8>, Vec<u8>)], usize),
    ) -> Result<()> {
        let table = &access.table;
        let p = &table.parts[part];
        let mut arena = Arena::new(4 * READ_APART);
        let mut entries: Vec<(usize, Vec<u8>, Vec<u8>)> =
            (0..p.indexes.len()).map(|i| (i, vec![], vec![])).collect();
        let ranges = [(part, access.all(part))];
        let mut scan = self.scan(access, ranges, &ReadOptions::default()).await?;
        while let Some(batch) = scan.next_batch(self).await? {
            for i in 0..batch.len() {
                arena.reset();
                let mut row = vec![Value::NULL; table.def.columns.len()];
                batch.read(access, i, &arena, &mut row)?;
                for (n, key, value) in &mut entries {
                    let ix = &p.indexes[*n];
                    ix.shape.encode(&p.shape, &ix.prefix, &row, key, value);
                }
                let (_, stored) = batch.stored(i).ok_or(Error::Missing)?;
                each(&row, &entries, parts_of(stored)?);
            }
        }
        Ok(())
    }

    /// Calls `each` for all keys below a prefix and their values.
    async fn below(&mut self, prefix: &[u8], mut each: impl FnMut(&[u8], &[u8])) -> Result<()> {
        let r = KeyRange::below(prefix);
        let view = self.tr.snapshot();
        let mut all = view.get_range(&r.begin, &r.end, fdb::RangeOptions::all());
        while let Some(batch) = all.next_batch().await? {
            batch.iter().for_each(|kv| each(kv.key, kv.value));
        }
        Ok(())
    }
}
