//! Changes of tables that have rows.
//!
//! A change says what the new definition is and, if the stored rows are not valid for it, how to
//! convert them. How that is done follows from the table: within one transaction if there are few
//! rows, else in many small ones while others read and write the table. See `build` for new
//! indexes and `rewrite` for rows.
//!
//! ```text
//! db.change_table(name, |catalog, old| {
//!     let mut def = (*old.def).clone();
//!     // New indexes and new partitions have the id 0. A partition with an id keeps its rows.
//!     Ok(Alteration::new(def))
//! }).await?;
//! ```

use crate::Arena;
use crate::build::{Build, Filler, sign_key};
use crate::catalog::{self, Counting, Index, IndexState};
use crate::database::Database;
use crate::ddl::{Ddl, TableName, add_id};
use crate::failure::{Failure, Result};
use crate::pieces::{Job, sign};
use crate::rewrite::{self, Converter, Rewriter};
use crate::schemas::Catalog;
use crate::table::Table;
use crate::value::{OwnedValue, Value};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Turns rows of a table into those of its new definition.
pub trait Convert: Send + Sync {
    /// Gets a value for each column of the old definition, and fills in those of the new one,
    /// which are NULL. It returns false if the row is to go. It can get the same row again.
    ///
    /// The values of AUTO_INCREMENT columns and of hidden keys that are NULL become the next
    /// numbers, in the order of the rows.
    fn convert<'a>(
        &'a self,
        old: &[Value<'a>],
        arena: &'a Arena,
        new: &mut [Value<'a>],
    ) -> Result<bool>;
}

/// Other changes of definitions that belong to one of a table.
pub type Also = Box<dyn Fn(&mut Ddl) -> Result<()> + Send + Sync>;

/// A change of a table.
pub struct Alteration {
    pub def: catalog::Table,
    /// Nothing if the stored rows remain valid, apart from those of partitions that are gone.
    /// Else it is for all rows of the table, or those of the partitions that are gone.
    pub convert: Option<Arc<dyn Convert>>,
    /// This runs in the transaction that replaces the definition, possibly several times.
    pub also: Option<Also>,
    /// The schema and the name that the table gets, if not the present ones.
    pub rename: Option<(String, String)>,
}

impl Alteration {
    pub fn new(def: catalog::Table) -> Alteration {
        Alteration {
            def,
            convert: None,
            also: None,
            rename: None,
        }
    }
}

/// Converts rows that only have other columns than before.
struct ByColumn {
    /// Where the old rows have a column, or the value of those that they lack.
    from: Vec<Result<usize, OwnedValue>>,
}

impl ByColumn {
    fn new(old: &catalog::Table, new: &catalog::Table) -> ByColumn {
        let place = |c: &catalog::Column| {
            let at = old.columns.iter().position(|o| o.id == c.id);
            at.ok_or_else(|| c.initial.clone().unwrap_or_default())
        };
        ByColumn {
            from: new.columns.iter().map(place).collect(),
        }
    }
}

impl Convert for ByColumn {
    fn convert<'a>(
        &'a self,
        old: &[Value<'a>],
        _: &'a Arena,
        new: &mut [Value<'a>],
    ) -> Result<bool> {
        for (v, from) in new.iter_mut().zip(&self.from) {
            *v = match from {
                Ok(c) => old[*c],
                Err(v) => v.get(),
            };
        }
        Ok(true)
    }
}

/// How often a change is tried in one transaction while others write the table.
const TRIES: usize = 3;

/// A change whose definition has ids for all that is new.
struct Planned {
    old: Arc<Table>,
    def: catalog::Table,
    /// The ids of new indexes.
    indexes: Vec<i64>,
    convert: Option<Arc<dyn Convert>>,
    also: Option<Also>,
    rename: Option<(String, String)>,
}

impl Planned {
    async fn new(d: &mut Ddl<'_>, old: Arc<Table>, a: Alteration) -> Result<Planned> {
        let Alteration {
            mut def,
            convert,
            also,
            rename,
        } = a;
        let mut indexes = vec![];
        for i in 0..def.indexes.len() {
            if old.def.indexes.iter().any(|o| o.id == def.indexes[i].id) {
                continue;
            }
            let mut ix = def.indexes[i].clone();
            add_id(&mut def, &mut ix);
            def.choose_holds(&mut ix);
            ix.state = IndexState::Public;
            indexes.push(ix.id);
            def.indexes[i] = ix;
        }
        if (!indexes.is_empty() || convert.is_some())
            && (def.view.is_some() || def.sequence.is_some())
        {
            return Err(Failure::NotATable);
        }
        def.sort_indexes();
        if convert.is_some() {
            d.rename_rows(&mut def).await?;
        } else {
            def.counting = old.def.counting;
            d.name_parts(&mut def).await?;
        }
        def.lay_out()?;
        Ok(Planned {
            old,
            def,
            indexes,
            convert,
            also,
            rename,
        })
    }

    /// The table with the new definition.
    fn table(&self, d: &Ddl) -> Result<Arc<Table>> {
        let (def, o) = (Arc::new(self.def.clone()), &self.old);
        Ok(Arc::new(Table::new(def, d.keyspace(), &o.schema, &o.name)?))
    }

    /// Stores the new definition.
    fn settle(&self, d: &mut Ddl) -> Result<()> {
        let mut name = (&*self.old.schema, &*self.old.name);
        if let Some((schema, to)) = &self.rename {
            d.schema(schema)?;
            d.free((schema, to))?;
            let key = d.keyspace().table(name.0, name.1);
            d.put(&key, None)?;
            name = (schema, to);
        }
        d.put_table(name, &self.def)?;
        self.also.as_ref().map_or(Ok(()), |also| also(d))
    }

    /// Removes the indexes and the partitions that are gone.
    fn clear_gone(&self, d: &mut Ddl) {
        let of = |t: &catalog::Table| -> HashSet<i64> {
            let leaves = t.partitioning.iter().flat_map(|p| p.leaves());
            leaves.map(|x| x.id).collect()
        };
        let left = of(&self.def);
        for &id in of(&self.old.def).difference(&left) {
            d.clear_id(id);
        }
        let now = &self.def.indexes;
        d.clear_indexes(&self.old, |id| !now.iter().any(|ix| ix.id == id));
    }

    /// Does everything in this transaction. It fails if that is too much.
    async fn at_once(&self, d: &mut Ddl<'_>) -> Result<()> {
        if let Some(convert) = &self.convert {
            let new = self.table(d)?;
            let c = Converter::new(&d.txn().db.clone(), &self.old, &new, convert.clone());
            let last = c.convert_all(d.txn(), &self.rewrite()).await?;
            c.replace(d, &self.old, &last).await?;
        } else {
            self.clear_gone(d);
            if !self.indexes.is_empty() {
                let filler = Filler::new(&d.txn().db.clone(), &self.table(d)?, &self.indexes);
                filler.fill_all(d.txn()).await?;
            }
        }
        self.settle(d)
    }

    /// Which rows are converted, and where to.
    fn rewrite(&self) -> catalog::Rewrite {
        let of = |t: &catalog::Table, other: &catalog::Table| -> Vec<(i64, i64)> {
            let leaves = |t: &catalog::Table| -> Vec<i64> {
                let leaves = t.partitioning.iter().flat_map(|p| p.leaves());
                leaves.map(|x| x.id).collect()
            };
            let others = leaves(other);
            let mut ids = leaves(t);
            ids.retain(|id| !others.contains(id));
            runs(ids)
        };
        catalog::Rewrite {
            id: self.def.id,
            closing: false,
            parts: of(&self.def, &self.old.def),
            from: of(&self.old.def, &self.def),
        }
    }

    /// The old definition with the new indexes, if it has all columns that they need.
    fn with_indexes(&self) -> Option<catalog::Table> {
        let mut def = (*self.old.def).clone();
        let place = |c: &usize| {
            let id = self.def.columns[*c].id;
            self.old.def.columns.iter().position(|o| o.id == id)
        };
        let places = |list: &[usize]| list.iter().map(place).collect::<Option<Vec<_>>>();
        for ix in &self.def.indexes {
            if self.indexes.contains(&ix.id) {
                def.indexes.push(Index {
                    columns: places(&ix.columns)?,
                    include: places(&ix.include)?,
                    holds: places(&ix.holds)?,
                    state: IndexState::Building,
                    ..ix.clone()
                });
            }
        }
        def.next_index_id = self.def.next_index_id;
        Some(def)
    }

    /// Whether nothing but the new indexes is new, so that any server can complete them.
    fn only_indexes(&self) -> bool {
        let mut def = self.def.clone();
        def.indexes.retain(|ix| !self.indexes.contains(&ix.id));
        def.next_index_id = self.old.def.next_index_id;
        self.also.is_none() && self.rename.is_none() && def == *self.old.def
    }

    /// Tells all servers of the work on a table, whose definition does not change otherwise.
    async fn begin(mut self, d: &mut Ddl<'_>) -> Result<Begun> {
        let old = self.old.clone();
        let name = (&old.schema[..], &old.name[..]);
        let ks = d.keyspace().clone();
        let (def, build) = match self.with_indexes() {
            Some(def) if self.convert.is_none() => {
                let alone = [!self.only_indexes() as u8];
                let key = sign_key(&ks, self.old.def.id);
                d.txn().set(&key, Some(&sign(&alone)));
                (def, true)
            }
            _ => {
                if self.convert.is_none() {
                    self.convert = Some(Arc::new(ByColumn::new(&self.old.def, &self.def)));
                    if let Some(x) = &mut self.def.partitioning {
                        x.anew();
                    }
                    d.rename_rows(&mut self.def).await?;
                    self.def.lay_out()?;
                }
                let mut def = (*self.old.def).clone();
                def.rewrite = Some(self.rewrite());
                let key = rewrite::sign_key(&ks, self.def.id);
                d.txn().set(&key, Some(&sign(&[])));
                (def, false)
            }
        };
        d.put_table(name, &def)?;
        let now = Arc::new(Table::new(Arc::new(def), &ks, name.0, name.1)?);
        Ok(match build {
            true => Begun::Build(self, now),
            false => Begun::Rewrite(self, now),
        })
    }
}

/// Numbers that follow each other, as the first and the last of them.
fn runs(mut ids: Vec<i64>) -> Vec<(i64, i64)> {
    ids.sort();
    let mut list: Vec<(i64, i64)> = vec![];
    for id in ids {
        match list.last_mut() {
            Some((_, last)) if *last + 1 == id => *last = id,
            _ => list.push((id, id)),
        }
    }
    list
}

/// Work that has begun and goes on in many transactions.
enum Begun {
    Build(Planned, Arc<Table>),
    Rewrite(Planned, Arc<Table>),
}

/// Tells the work that nobody waits for it any more.
struct Leave(Arc<AtomicBool>);

impl Drop for Leave {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

impl Ddl<'_> {
    /// Gives a table whose rows are converted another id, as well as its new partitions.
    async fn rename_rows(&mut self, def: &mut catalog::Table) -> Result<()> {
        def.id = self.txn().db.clone().new_ids(1).await?;
        self.name_parts(def).await?;
        def.layouts.clear();
        def.counting = Counting::Counted;
        def.rewrite = None;
        Ok(())
    }
}

impl Database {
    /// Changes a table. `plan` gets the present table and makes the new definition. It can be
    /// called several times, and the last result counts.
    ///
    /// Others can read and write the table all the time. Transactions that have used it before
    /// the change and write anything cannot commit. If the future is dropped, or the session is
    /// stopped, see `for_session`, before the change is complete, it is undone.
    pub async fn change_table(
        &self,
        name: TableName<'_>,
        mut plan: impl FnMut(&Catalog, &Arc<Table>) -> Result<Alteration>,
    ) -> Result<()> {
        let mut tries = 0;
        let done = crate::change!(self, d, {
            let old = d.table(name)?;
            let p = Planned::new(d, old.clone(), plan(&d.catalog().clone(), &old)?).await?;
            tries += 1;
            if tries > TRIES && (p.convert.is_some() || !p.indexes.is_empty()) {
                return Err(Failure::TableTooBig);
            }
            p.at_once(d).await
        });
        match done {
            Err(Failure::TableTooBig | Failure::TooLarge) => {}
            done => return done,
        }
        let begun = crate::change!(self, d, {
            let old = d.table(name)?;
            let p = Planned::new(d, old.clone(), plan(&d.catalog().clone(), &old)?).await?;
            p.begin(d).await
        })?;
        let left = Arc::new(AtomicBool::new(false));
        let _leave = Leave(left.clone());
        // It goes on to the end, or undoes everything, even if nobody waits any more.
        let task = tokio::spawn(begun.run(self.clone(), left));
        task.await.unwrap_or(Err(Failure::Interrupted))
    }

    /// Changes a definition in a way that leaves the stored rows as they are.
    pub async fn alter_table(
        &self,
        name: TableName<'_>,
        mut f: impl FnMut(&mut catalog::Table) -> Result<()>,
    ) -> Result<()> {
        self.change_table(name, |_, old| {
            let mut def = (*old.def).clone();
            f(&mut def)?;
            Ok(Alteration::new(def))
        })
        .await
    }

    /// Adds an index, which `build` makes for the present definition of the table.
    pub async fn create_index(
        &self,
        name: TableName<'_>,
        mut build: impl FnMut(&catalog::Table) -> Result<Index>,
    ) -> Result<()> {
        self.alter_table(name, |def| {
            let ix = build(def)?;
            if def.index(&ix.name).is_some() {
                return Err(Failure::IndexExists);
            }
            def.indexes.push(Index { id: 0, ..ix });
            Ok(())
        })
        .await
    }

    pub async fn drop_index(&self, name: TableName<'_>, index: &str) -> Result<()> {
        self.alter_table(name, |def| {
            let id = match def.index(index) {
                Some(ix) if ix.is_ordinary() => ix.id,
                _ => return Err(Failure::NoIndex),
            };
            def.indexes.retain(|ix| ix.id != id);
            Ok(())
        })
        .await
    }
}

impl Begun {
    async fn run(self, db: Database, left: Arc<AtomicBool>) -> Result<()> {
        let (Begun::Build(p, now) | Begun::Rewrite(p, now)) = &self;
        let job = |db: Database, left| Job {
            db,
            schema: p.old.schema.clone(),
            name: p.old.name.clone(),
            id: p.old.def.id,
            left,
        };
        // To undo something is always wanted.
        let free = job(Database(db.0.clone(), None), Arc::default());
        let job = job(db.clone(), left);
        match &self {
            Begun::Build(..) => {
                let done = async {
                    let b = Build::new(job, now, !p.only_indexes(), &[]).await?;
                    let b = Arc::new(b);
                    b.run().await?;
                    b.publish(|d| {
                        p.clear_gone(d);
                        p.settle(d).map(|()| true)
                    })
                    .await
                };
                let done = done.await;
                if done.is_err() {
                    db.undo_build(&free).await?;
                }
                done
            }
            Begun::Rewrite(p, now) => {
                let Some(convert) = p.convert.clone() else {
                    return Err(Failure::TableChanged);
                };
                let done = async {
                    let def = Arc::new(p.def.clone());
                    let new = Table::new(def, db.keyspace(), &now.schema, &now.name)?;
                    let c = Converter::new(&db, now, &Arc::new(new), convert);
                    let r = Arc::new(Rewriter::new(job, c, p.rewrite()));
                    r.run().await?;
                    r.finish(|d| p.settle(d)).await
                };
                let done = done.await;
                if done.is_err() {
                    db.undo_rewrite(&free, p.def.id).await?;
                }
                done
            }
        }
    }
}
