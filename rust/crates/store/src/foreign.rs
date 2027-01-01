//! Foreign keys in definitions: which tables they connect, and what follows from that for changes
//! of definitions. What they demand of rows is up to the front end.

use crate::catalog::{self, ForeignKey};
use crate::ddl::{Ddl, TableName};
use crate::failure::Result;
use crate::schemas::Catalog;
use crate::table::Table;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// A foreign key that refers to a table, and the table it belongs to.
#[derive(Clone, Debug)]
pub struct Child {
    pub table: Arc<Table>,
    /// Its place in the definition.
    pub key: usize,
}

impl Child {
    pub fn key(&self) -> &ForeignKey {
        &self.table.def.foreign_keys[self.key]
    }

    fn order(&self) -> (&str, &str, &str) {
        (&self.table.schema, &self.table.name, &self.key().name)
    }
}

impl Catalog {
    /// The foreign keys that refer to a table, in the order of the names of their tables and of
    /// their own.
    pub fn children(&self, schema: &str, name: &str) -> &[Child] {
        let all = self.children.get_or_init(|| {
            let mut all: HashMap<(String, String), Vec<Child>> = HashMap::new();
            for table in self.schemas.values().flat_map(|s| s.tables.values()) {
                for (key, k) in table.def.foreign_keys.iter().enumerate() {
                    let list = all.entry((k.schema.clone(), k.table.clone())).or_default();
                    let table = table.clone();
                    list.push(Child { table, key });
                }
            }
            for list in all.values_mut() {
                list.sort_by(|a, b| a.order().cmp(&b.order()));
            }
            all
        });
        if all.is_empty() {
            return &[];
        }
        let list = all.get(&(schema.to_string(), name.to_string()));
        list.map_or(&[], |l| l)
    }
}

/// Definitions by the names that they are to get, nothing for names that become free.
pub(crate) type Renamed = HashMap<(String, String), Option<catalog::Table>>;

fn owned((schema, name): TableName) -> (String, String) {
    (schema.to_string(), name.to_string())
}

impl Ddl<'_> {
    /// Writes the definitions of the tables to which the foreign keys of some others refer, other
    /// than `except`. So whoever has used one of them notices that the foreign keys have changed.
    pub(crate) fn touch_parents<'d>(
        &mut self,
        of: impl IntoIterator<Item = &'d catalog::Table>,
        except: &[TableName],
    ) -> Result<()> {
        let keys = of.into_iter().flat_map(|t| &t.foreign_keys);
        let names: BTreeSet<TableName> = keys.map(|k| (&*k.schema, &*k.table)).collect();
        for name in names.into_iter().filter(|n| !except.contains(n)) {
            // It must not appear or go meanwhile either.
            let key = self.keyspace().table(name.0, name.1);
            self.rely_on(&key)?;
            let Some(t) = self.catalog().table(name.0, name.1) else {
                continue;
            };
            let mut def = (*t.def).clone();
            def.kin += 1;
            self.put_table(name, &def)?;
        }
        Ok(())
    }

    /// The definitions of all tables whose foreign keys refer to these.
    pub(crate) fn children_of(&mut self, names: &[TableName]) -> Result<Renamed> {
        let mut out = Renamed::new();
        for (schema, name) in names {
            for c in self.catalog().clone().children(schema, name) {
                let t = &c.table;
                let key = self.keyspace().table(&t.schema, &t.name);
                self.rely_on(&key)?;
                let name = (t.schema.clone(), t.name.clone());
                out.insert(name, Some((*t.def).clone()));
            }
        }
        Ok(out)
    }
}

/// Has the foreign keys in some definitions follow a table to its new name. The names that were
/// made up for constraints of the table itself follow too.
pub(crate) fn follow(all: &mut Renamed, from: TableName, to: TableName) {
    for t in all.values_mut().flatten() {
        for k in &mut t.foreign_keys {
            if (&*k.schema, &*k.table) == from {
                (k.schema, k.table) = owned(to);
            }
        }
        t.kin += 1;
    }
    if let Some(Some(t)) = all.get_mut(&owned(to)) {
        let names = t.foreign_keys.iter_mut().map(|k| (&mut k.name, "_ibfk_"));
        let checks = t.checks.iter_mut().map(|k| (&mut k.name, "_chk_"));
        for (name, kind) in names.chain(checks) {
            let number = name
                .strip_prefix(from.1)
                .and_then(|n| n.strip_prefix(kind))
                .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
            if let Some(n) = number {
                *name = format!("{}{kind}{n}", to.1);
            }
        }
    }
}
