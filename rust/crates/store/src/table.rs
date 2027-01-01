//! Tables ready for use: definitions with what follows from them.

use crate::Error;
use crate::catalog::{self, RowTime, equal_names};
use crate::compress::{Dictionaries, Packing};
use crate::ids::Counter;
use crate::index::IndexShape;
use crate::keys::{Keyspace, joined, put_value};
use crate::row::Encoder;
use crate::shape::Shape;
use crate::statistics::Slot;
use crate::tuple::{Pack, Reader};
use crate::value::Value;
use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// A table, or the past rows of a versioned one. It never changes. A table without partitions
/// has one part.
pub struct Table {
    pub def: Arc<catalog::Table>,
    pub schema: String,
    pub name: String,
    /// In the order of the definition.
    pub parts: Vec<Part>,
    /// The numbers of the parts in the order of their keys.
    pub by_key: Vec<u32>,
    /// The ids of hidden columns and of AUTO_INCREMENT: the column that gets the next number,
    /// the key that has this number, and the same for a hidden key that the table has besides.
    pub auto: Option<(usize, Vec<u8>)>,
    pub row_ids: Option<(usize, Vec<u8>)>,
    /// The past rows, which have the same columns.
    pub past: Option<Box<Table>>,
    /// The columns for the times of versions.
    pub start: Option<usize>,
    pub end: Option<usize>,
    /// What the keys of all rows begin with.
    rows: Vec<u8>,
    pub(crate) statistics: Slot,
    /// What the front end has made of the query of a view.
    pub parsed: OnceLock<Arc<dyn Any + Send + Sync>>,
}

/// A part of a table with keys of its own.
#[derive(Debug)]
pub struct Part {
    pub id: i64,
    pub shape: Arc<Shape>,
    /// What the keys of its rows and of the parts of large rows begin with.
    pub rows: Vec<u8>,
    pub big: Vec<u8>,
    /// In the order of the definition.
    pub indexes: Vec<PartIndex>,
    pub uses: Arc<Uses>,
}

/// How often this server has used a part of a table or of an index since it started.
#[derive(Debug, Default)]
pub struct Uses {
    /// Rows.
    pub read: AtomicU64,
    pub inserted: AtomicU64,
    pub updated: AtomicU64,
    pub deleted: AtomicU64,
}

impl Uses {
    pub(crate) fn note_read(&self, rows: usize) {
        self.read.fetch_add(rows as u64, Relaxed);
    }
}

/// An index of a part.
#[derive(Debug)]
pub struct PartIndex {
    pub id: i64,
    /// See `catalog::Index::epoch`.
    pub epoch: i64,
    pub prefix: Vec<u8>,
    pub shape: Arc<IndexShape>,
    pub uses: Arc<Uses>,
}

/// Failures have tables, and nobody wants to read whole definitions then.
impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}", self.schema, self.name)
    }
}

impl Table {
    /// Makes a table of its definition.
    pub fn new(
        def: Arc<catalog::Table>,
        ks: &Keyspace,
        schema: &str,
        name: &str,
    ) -> Result<Table, Error> {
        let mut t = Self::of(def, ks, schema, name, false)?;
        if t.def.versioning.is_some() {
            t.past = Some(Box::new(Self::of(t.def.clone(), ks, schema, name, true)?));
        }
        Ok(t)
    }

    fn of(
        def: Arc<catalog::Table>,
        ks: &Keyspace,
        schema: &str,
        name: &str,
        past: bool,
    ) -> Result<Table, Error> {
        let bad = |c: &usize| *c >= def.columns.len();
        let lists = def
            .indexes
            .iter()
            .flat_map(|ix| [&ix.columns, &ix.holds, &ix.include]);
        if lists.flatten().any(bad) || def.primary_key.iter().any(bad) {
            return Err(Error::Corrupt("definition"));
        }
        let shape = Arc::new(Shape::new(&def, None, past)?);
        let index_shapes: Vec<Arc<IndexShape>> = def
            .indexes
            .iter()
            .map(|ix| {
                let ix = if past {
                    catalog::Index {
                        unique: false,
                        holds: vec![],
                        ..ix.clone()
                    }
                } else {
                    ix.clone()
                };
                Arc::new(IndexShape::new(&def, &ix, &shape.primary_key))
            })
            .collect();
        let part = |id: i64, layout: Option<&catalog::PartLayout>| -> Result<Part, Error> {
            let (rows, big) = match &def.versioning {
                Some(v) if past => (ks.index(id, v.id), ks.index(id, v.parts)),
                _ => (ks.rows(id), ks.parts(id)),
            };
            let indexes = def.indexes.iter().zip(&index_shapes).map(|(ix, shape)| {
                let other = layout.and_then(|l| l.indexes.get(&ix.id));
                let (own, epoch) = if past {
                    (ix.past, ix.epoch)
                } else {
                    other.map_or((ix.id, ix.epoch), |o| (o.id, o.epoch))
                };
                PartIndex {
                    id: own,
                    epoch,
                    prefix: ks.index(id, own),
                    shape: shape.clone(),
                    uses: Arc::default(),
                }
            });
            let shape = match layout {
                Some(l) => Arc::new(Shape::new(&def, Some(l), past)?),
                None => shape.clone(),
            };
            Ok(Part {
                id,
                shape,
                rows,
                big,
                indexes: indexes.collect(),
                uses: Arc::default(),
            })
        };
        let parts = match &def.partitioning {
            Some(p) if !past => p
                .leaves()
                .map(|x| part(x.id, x.layout.as_ref()))
                .collect::<Result<Vec<_>, _>>()?,
            _ => vec![part(def.id, None)?],
        };
        let mut by_key: Vec<u32> = (0..parts.len() as u32).collect();
        by_key.sort_by_key(|&i| parts[i as usize].id);
        let counter = |hidden: bool| {
            def.columns
                .iter()
                .rposition(|c| c.auto_increment && c.hidden == hidden)
        };
        let (mut auto, mut row_ids) = (counter(false), counter(true));
        if auto.is_none() {
            (auto, row_ids) = (row_ids, None);
        }
        let time = |t: RowTime| def.columns.iter().position(|c| c.row_time == t);
        Ok(Table {
            schema: schema.into(),
            name: name.into(),
            parts,
            by_key,
            auto: auto.map(|c| (c, ks.auto_increment(def.id))),
            row_ids: row_ids.map(|c| (c, ks.auto_increment(-def.id))),
            past: None,
            start: time(RowTime::Start),
            end: time(RowTime::End),
            rows: crate::key!(ks, "r"),
            statistics: Slot::default(),
            parsed: OnceLock::new(),
            def,
        })
    }

    /// Goes on counting the uses of a table that had the name before, as far as its parts are
    /// the same.
    pub(crate) fn take_uses(&mut self, old: &Table) {
        for p in &mut self.parts {
            let Some(before) = old.part_with(p.id) else {
                continue;
            };
            let before = &old.parts[before];
            p.uses = before.uses.clone();
            for ix in &mut p.indexes {
                if let Some(o) = before.indexes.iter().find(|o| o.id == ix.id) {
                    ix.uses = o.uses.clone();
                }
            }
        }
    }

    /// The position of a visible column by its name.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.def
            .columns
            .iter()
            .position(|c| !c.hidden && equal_names(&c.name, name))
    }

    /// The hidden column that is the primary key, if there is one, with its counter.
    pub fn hidden_key(&self) -> Option<(usize, Counter)> {
        let hidden =
            |c: &&usize| self.def.columns[**c].hidden && self.def.columns[**c].auto_increment;
        let c = *self.def.primary_key.iter().find(hidden)?;
        Some((
            c,
            if self.row_ids.is_some() {
                Counter::Hidden
            } else {
                Counter::Auto
            },
        ))
    }

    /// The number of the part that has the keys of a table with this id.
    pub fn part_with(&self, id: i64) -> Option<usize> {
        let found = self
            .by_key
            .binary_search_by_key(&id, |&i| self.parts[i as usize].id);
        found.ok().map(|i| self.by_key[i] as usize)
    }

    /// The part of the table and the key of a row that `row_part` has returned.
    pub(crate) fn place(&self, row: &[u8]) -> Option<(usize, Vec<u8>)> {
        if self.def.partitioning.is_none() {
            return Some((0, joined(&self.parts.first()?.rows, row)));
        }
        let (id, _) = Reader::new(row).integer().ok()??;
        Some((self.part_with(id as i64)?, joined(&self.rows, row)))
    }

    /// What identifies the row with a key within the table.
    pub fn row_part<'a>(&self, key: &'a [u8]) -> Option<&'a [u8]> {
        key.strip_prefix(if self.def.partitioning.is_some() {
            &self.rows[..]
        } else {
            &self.parts.first()?.rows[..]
        })
    }
}

impl Part {
    /// Writes the key of a row, or of one of which only the primary key is known, into `key`.
    pub fn row_key(&self, row: &[Value], key: &mut Vec<u8>) {
        key.clear();
        key.extend_from_slice(&self.rows);
        for &c in &self.shape.primary_key {
            put_value(key, &row[c], 0);
        }
    }

    /// Returns the key of the n-th part of a row.
    pub fn part_key(&self, row_key: &[u8], n: usize) -> Vec<u8> {
        let mut key = joined(
            &self.big,
            row_key.get(self.rows.len()..).unwrap_or_default(),
        );
        key.put_uint(n as u64);
        key
    }

    /// Encodes a row, see `Encoder::encode`.
    pub fn encode(
        &self,
        row: &[Value],
        p: &Packing,
        dictionaries: &Dictionaries,
        encoder: &mut Encoder,
    ) -> Result<(), Error> {
        encoder.encode(&self.shape, row, p, dictionaries)
    }
}
