//! How a statement gets at the rows of a table, and the batches in which they come.

use crate::compress::Dictionaries;
use crate::failure::Result;
use crate::index::EntryProjection;
use crate::isolation::decode;
use crate::keys::{Bound, KeyRange, put_value, scan_range};
use crate::row::{NoParts, PartsFrom, Projection, is_cut};
use crate::table::Table;
use crate::value::Value;
use crate::{Arena, Error};
use fundb_fdb as fdb;
use smallvec::SmallVec;
use std::sync::Arc;

/// A short key.
pub(crate) type Key = SmallVec<[u8; 56]>;

/// What is the same for parts of a table whose rows are stored alike.
#[derive(Debug)]
pub(crate) struct Plan {
    pub rows: Projection,
    /// If the entries of the index have all that is wanted.
    pub entries: Option<EntryProjection>,
}

/// A way to read some columns of a table: by its primary key or by an index. It is made once and
/// can be used by many statements, as long as the definition of the table is the same.
#[derive(Debug)]
pub struct Access {
    pub table: Arc<Table>,
    pub(crate) index: Option<usize>,
    plans: Vec<Plan>,
    /// The plan of each part.
    of_part: Vec<u32>,
    columns: usize,
}

impl Access {
    /// Reads rows by their primary key. The values of the columns `wanted`, which are positions,
    /// will be in this order.
    pub fn of_rows(table: &Arc<Table>, wanted: &[usize], packing: &Arc<Dictionaries>) -> Access {
        Self::new(table, None, wanted, packing)
    }

    /// Reads rows in the order of an index, which is a position in the definition. The rows
    /// themselves are not needed if the index has all that is wanted.
    pub fn of_index(
        table: &Arc<Table>,
        index: usize,
        wanted: &[usize],
        packing: &Arc<Dictionaries>,
    ) -> Access {
        Self::new(table, Some(index), wanted, packing)
    }

    fn new(
        table: &Arc<Table>,
        index: Option<usize>,
        wanted: &[usize],
        packing: &Arc<Dictionaries>,
    ) -> Access {
        let (mut plans, mut first, mut of_part) = (vec![], vec![], vec![]);
        for (i, p) in table.parts.iter().enumerate() {
            let same = |&o: &usize| {
                let o = &table.parts[o];
                let sizes =
                    index.map(|ix| (o.indexes[ix].prefix.len(), p.indexes[ix].prefix.len()));
                Arc::ptr_eq(&o.shape, &p.shape)
                    && o.rows.len() == p.rows.len()
                    && sizes.is_none_or(|(a, b)| a == b)
            };
            let at = first.iter().position(same).unwrap_or_else(|| {
                let entries = index.and_then(|ix| {
                    let ix = &p.indexes[ix];
                    EntryProjection::new(&p.shape, &ix.shape, ix.prefix.len(), wanted)
                });
                first.push(i);
                plans.push(Plan {
                    rows: Projection::new(&p.shape, p.rows.len(), wanted, packing),
                    entries,
                });
                plans.len() - 1
            });
            of_part.push(at as u32);
        }
        Access {
            table: table.clone(),
            index,
            plans,
            of_part,
            columns: wanted.len(),
        }
    }

    /// How many values each row has.
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// Whether only an index is read.
    pub fn is_covering(&self) -> bool {
        self.plans.iter().all(|p| p.entries.is_some())
    }

    #[inline]
    pub(crate) fn plan(&self, part: usize) -> &Plan {
        &self.plans[self.of_part[part] as usize]
    }

    /// All keys of a part.
    pub fn all(&self, part: usize) -> KeyRange {
        KeyRange::below(self.prefix(part))
    }

    fn prefix(&self, part: usize) -> &[u8] {
        let p = &self.table.parts[part];
        match self.index {
            Some(ix) => &p.indexes[ix].prefix,
            None => &p.rows,
        }
    }

    /// The keys of a part whose first columns have the values `equal`, and whose next column lies
    /// within the limits. The values have to be ones that their columns can have.
    pub fn range(
        &self,
        part: usize,
        equal: &[Value],
        low: Option<&Bound>,
        high: Option<&Bound>,
    ) -> KeyRange {
        let index = self.index.map(|ix| &self.table.def.indexes[ix]);
        let cut = |i: usize| index.map_or(0, |ix| ix.prefix(i));
        scan_range(self.prefix(part), cut, equal, low, high)
    }

    /// The key of the row with a complete primary key.
    pub(crate) fn key(&self, part: usize, primary: &[Value]) -> Key {
        thread_local! {
            static BUFFER: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(vec![]) };
        }
        BUFFER.with_borrow_mut(|key| {
            key.clear();
            key.extend_from_slice(&self.table.parts[part].rows);
            for v in primary {
                put_value(key, v, 0);
            }
            Key::from_slice(key)
        })
    }
}

/// Parts of a row that are stored apart, from some number on.
pub(crate) struct Apart {
    pub row: u32,
    pub parts: Vec<(u32, fdb::Value)>,
}

pub(crate) enum Rows {
    None,
    One(Key, fdb::Value),
    /// Some rows or entries of what came together.
    Range(Arc<fdb::Batch>, u32, u32),
    /// Rows that an index has led to.
    Found(Vec<(Key, fdb::Value)>),
}

/// Rows that came together. They stay as long as somebody wants them.
pub struct RowBatch {
    pub(crate) part: u32,
    pub(crate) rows: Rows,
    /// They are entries of an index.
    pub(crate) entries: bool,
    /// In the order of the rows.
    pub(crate) apart: Vec<Apart>,
}

impl RowBatch {
    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::None => 0,
            Rows::One(..) => 1,
            Rows::Range(_, from, to) => (to - from) as usize,
            Rows::Found(list) => list.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The part of the table that has the rows.
    pub fn part(&self) -> usize {
        self.part as usize
    }

    #[inline]
    pub(crate) fn stored(&self, i: usize) -> Option<(&[u8], &[u8])> {
        match &self.rows {
            Rows::Range(b, from, to) if i < (to - from) as usize => {
                b.get(*from as usize + i).map(|kv| (kv.key, kv.value))
            }
            Rows::Found(list) => list.get(i).map(|(k, v)| (&k[..], &v[..])),
            Rows::One(k, v) if i == 0 => Some((k, v)),
            _ => None,
        }
    }

    /// The bytes of the parts of its rows that are stored apart.
    pub(crate) fn size_apart(&self) -> usize {
        let parts = self.apart.iter().flat_map(|a| &a.parts);
        parts.map(|(_, p)| p.len()).sum()
    }

    /// The key of a row, or of its entry if only an index was read.
    pub fn key(&self, i: usize) -> Option<&[u8]> {
        self.stored(i).map(|(k, _)| k)
    }

    /// Reads row number `i` into `out`, one value for each wanted column. `access` is what the
    /// rows were read with.
    #[inline]
    pub fn read<'a>(
        &'a self,
        access: &'a Access,
        i: usize,
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let (key, value) = self.stored(i).ok_or(Error::Missing)?;
        let plan = access.plan(self.part as usize);
        if self.entries {
            let p = plan.entries.as_ref().ok_or(Error::Missing)?;
            return p.read(key, value, arena, out);
        }
        if self.apart.is_empty() {
            return plan.rows.read(key, value, &NoParts, arena, out);
        }
        self.read_apart(&plan.rows, i, (key, value), arena, out)
    }

    fn read_apart<'a>(
        &'a self,
        p: &'a Projection,
        i: usize,
        (key, value): (&'a [u8], &'a [u8]),
        arena: &'a Arena,
        out: &mut [Value<'a>],
    ) -> Result<(), Error> {
        let Ok(at) = self.apart.binary_search_by_key(&(i as u32), |a| a.row) else {
            return p.read(key, value, &NoParts, arena, out);
        };
        let parts = &self.apart[at].parts;
        if is_cut(value) {
            let list: SmallVec<[&[u8]; 16]> = parts.iter().map(|(_, p)| &p[..]).collect();
            return decode(p, key, value, &list, arena, out);
        }
        // Columns that are not wanted can have parts in between.
        let first = parts.first().map_or(0, |p| p.0);
        let last = parts.last().map_or(0, |p| p.0);
        let mut list: SmallVec<[&[u8]; 16]> =
            SmallVec::from_elem(&[][..], (last - first) as usize + 1);
        for (n, p) in parts {
            list[(n - first) as usize] = p;
        }
        let parts = PartsFrom {
            first: first as usize,
            list: &list,
        };
        p.read(key, value, &parts, arena, out)
    }
}
