//! What somebody may do. It is checked while a statement is planned, and plans are kept for
//! everybody with the same rights, so that running one again needs no check.

use crate::describe::quote_name;
use crate::error::error;
use fundb_engine::{Error, Result};
use fundb_store::accounts::{Accounts, privilege as p, routine_key};
use fundb_store::catalog::{Account, AccountName, Table as Definition};
use fundb_store::keys::Keyspace;
use fundb_store::table::Table;
use fundb_store::{Catalog, catalog};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, LazyLock};

/// Privileges as they are in error messages.
fn named(set: u64) -> String {
    p::listed(set)
}

/// A name as statements have it.
pub fn quoted(n: &AccountName) -> String {
    format!("{}@{}", quote_name(&n.user), quote_name(&n.host))
}

pub fn joined<'n>(names: impl IntoIterator<Item = &'n AccountName>) -> String {
    names.into_iter().map(quoted).collect::<Vec<_>>().join(",")
}

pub(super) type Part = (AccountName, Arc<Account>);

/// What an account with its active roles may do.
#[derive(Debug)]
pub struct Rights {
    pub name: AccountName,
    /// The host that the client comes from.
    from: Box<str>,
    /// Whether messages are like MariaDB's.
    maria: bool,
    /// Everything, though maybe not give it to others.
    pub all: bool,
    /// The account and its roles with those granted to them. Nothing if it was dropped.
    pub(super) parts: Vec<Part>,
    /// Is the same for everybody who may do the same, and 0 for those who may do everything.
    pub id: u64,
}

/// Plans with rights are kept under numbers that nobody can guess.
static SEED: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// The roles and those granted to them.
pub(super) fn roles_within<'r>(
    all: &Accounts,
    roles: impl IntoIterator<Item = &'r AccountName>,
) -> Vec<Part> {
    fn add(all: &Accounts, n: &AccountName, seen: &mut BTreeSet<AccountName>, out: &mut Vec<Part>) {
        let Some(r) = all.get(n) else { return };
        if seen.insert(n.clone()) {
            out.push((n.clone(), r.clone()));
            r.roles.keys().for_each(|n| add(all, n, seen, out));
        }
    }
    let (mut seen, mut out) = (BTreeSet::new(), vec![]);
    for n in roles {
        add(all, n, &mut seen, &mut out);
    }
    out
}

/// An account with its active roles, which are the default ones if `roles` does not say.
fn parts_of(all: &Accounts, name: &AccountName, roles: Option<&Vec<AccountName>>) -> Vec<Part> {
    let Some(own) = all.get(name) else {
        return vec![];
    };
    let active = roles.unwrap_or(&own.default_roles);
    let held = active.iter().filter(|r| own.roles.contains_key(r));
    let mut parts = vec![(name.clone(), own.clone())];
    parts.extend(roles_within(all, held));
    parts
}

/// The account of a definer, and whether there is one. Dumps of MySQL are full of root@localhost,
/// while the first account here is root@'%'. So a user at localhost without an account of that
/// name is the one at any host, as when that user logs in from there.
pub fn definer(all: &Accounts, name: &str) -> (AccountName, bool) {
    let name = AccountName::parse(name);
    let any = AccountName {
        user: name.user.clone(),
        host: "%".into(),
    };
    match all.get(&name) {
        None if name.host == "localhost" && all.get(&any).is_some() => (any, true),
        own => {
            let known = own.is_some();
            (name, known)
        }
    }
}

pub fn lacks_definer(name: &AccountName) -> String {
    let name = name.quoted();
    format!("The user specified as a definer ({name}) does not exist")
}

/// An account that may do everything.
pub fn administrator() -> Account {
    Account {
        global: p::GLOBAL | p::GRANT,
        dynamic: super::DYNAMIC
            .iter()
            .map(|d| (d.to_string(), true))
            .collect(),
        ..Account::default()
    }
}

impl Rights {
    fn new(name: AccountName, from: &str, parts: Vec<Part>, maria: bool) -> Rights {
        let mut r = Rights {
            name,
            from: from.into(),
            maria,
            all: false,
            parts,
            id: 0,
        };
        r.all = r.global() & p::GLOBAL == p::GLOBAL;
        if !r.all {
            let of = |a: &Part| {
                let Account {
                    global,
                    dynamic,
                    schemas,
                    tables,
                    routines,
                    ..
                } = &*a.1;
                let own = (global, dynamic, schemas, tables, routines);
                catalog::encode(&own).unwrap_or_default()
            };
            let parts: Vec<_> = r.parts.iter().map(of).collect();
            r.id = SEED.hash_one(parts).max(1);
        }
        r
    }

    pub(super) fn own(&self) -> Option<&Arc<Account>> {
        self.parts.first().map(|p| &p.1)
    }

    fn each(&self) -> impl Iterator<Item = &Account> {
        self.parts.iter().map(|p| &*p.1)
    }

    pub fn global(&self) -> u64 {
        self.each().fold(0, |all, a| all | a.global)
    }

    /// Whether there is a dynamic privilege.
    pub fn has(&self, name: &str) -> bool {
        self.each().any(|a| a.dynamic.contains_key(name))
    }

    pub(super) fn may_grant(&self, dynamic: &str) -> bool {
        // Those of MariaDB are not in the list of an administrator.
        let other = self.all && !super::DYNAMIC.contains(&dynamic);
        other && self.global() & p::GRANT != 0
            || self
                .each()
                .any(|a| a.dynamic.get(dynamic).copied().unwrap_or(false))
    }

    pub fn on_schema(&self, name: &str) -> u64 {
        self.each().fold(0, |all, a| {
            let set = a.global | a.on_schema(name);
            let history = a.global & p::TABLE == p::TABLE
                || a.dynamic.get("DELETE_HISTORY").copied().unwrap_or(false);
            all | set | if history { p::DELETE_HISTORY } else { 0 }
        })
    }

    /// The privileges for all of a table, without those for single columns.
    pub fn on_table(&self, schema: &str, name: &str) -> u64 {
        let of = |a: &Account| Some(a.tables.get(schema)?.get(name)?.all);
        let own = self.each().filter_map(of);
        own.fold(self.on_schema(schema), |all, p| all | p)
    }

    pub fn on_routine(&self, schema: &str, kind: &str, name: &str) -> u64 {
        let key = routine_key(kind, name);
        let of = |a: &Account| a.routines.get(schema)?.get(&key).copied();
        let own = self.each().filter_map(of);
        own.fold(self.on_schema(schema), |all, p| all | p) & (p::ROUTINE | p::GRANT)
    }

    /// Whether there is any privilege for a schema or a part of it.
    pub fn sees(&self, schema: &str) -> bool {
        self.all
            || schema.eq_ignore_ascii_case(crate::listing::SCHEMA)
            || self.on_schema(schema) & (p::SCHEMA | p::SHOW_DATABASES) != 0
            || self
                .each()
                .any(|a| a.tables.contains_key(schema) || a.routines.contains_key(schema))
    }

    /// Fails without one of these privileges, which the message calls `names`.
    pub fn need_global(&self, names: &str, set: u64, dynamic: Option<&str>) -> Result<()> {
        match self.global() & set != 0 || dynamic.is_some_and(|d| self.has(d)) {
            true => Ok(()),
            false => Err(need(names)),
        }
    }

    pub fn denied_schema(&self, schema: &str) -> Error {
        let text = format!(
            "Access denied for user {} to database '{schema}'",
            self.name.quoted()
        );
        error(1044, text)
    }

    /// The same with the host of the client, as SHOW CREATE DATABASE has it.
    pub fn denied_here(&self, schema: &str) -> Error {
        let client = self.client();
        let text = format!("Access denied for user {client} to database '{schema}'");
        error(1044, text)
    }

    pub fn need_schema(&self, set: u64, schema: &str) -> Result<()> {
        match self.on_schema(schema) & set == set {
            true => Ok(()),
            false => Err(self.denied_schema(schema)),
        }
    }

    /// Fails for somebody who may not know of a schema.
    pub fn need_any(&self, schema: &str) -> Result<()> {
        match self.sees(schema) {
            true => Ok(()),
            false => Err(self.denied_schema(schema)),
        }
    }

    pub fn need_table(&self, set: u64, schema: &str, name: &str) -> Result<()> {
        match set & !self.on_table(schema, name) {
            0 => Ok(()),
            lacks => Err(self.denied_table(&named(lacks), schema, name)),
        }
    }

    /// The client as messages about tables have it.
    fn client(&self) -> String {
        format!("'{}'@'{}'", self.name.user, self.from)
    }

    pub fn denied_table(&self, command: &str, schema: &str, table: &str) -> Error {
        let client = self.client();
        let table = match self.maria {
            true => format!("{}.{}", quote_name(schema), quote_name(table)),
            false => format!("'{table}'"),
        };
        let text = format!("{command} command denied to user {client} for table {table}");
        error(1142, text)
    }

    pub fn need_routine(&self, set: u64, schema: &str, kind: &str, name: &str) -> Result<()> {
        if self.all || self.on_routine(schema, kind, name) & set == set {
            return Ok(());
        }
        let (command, name_of) = (named(set).to_lowercase(), self.name.quoted());
        let text =
            format!("{command} command denied to user {name_of} for routine '{schema}.{name}'");
        Err(error(1370, text))
    }

    /// What is to be checked for a table and its columns, or nothing if all is allowed.
    pub fn guard(self: &Arc<Self>, schema: &str, name: &str) -> Option<Guard> {
        if self.all {
            return None;
        }
        let mut columns: BTreeMap<String, u64> = BTreeMap::new();
        let of = |a: &Account| Some(a.tables.get(schema)?.get(name)?.columns.clone());
        for (c, set) in self.each().filter_map(of).flatten() {
            *columns.entry(c).or_default() |= set;
        }
        Some(Guard {
            rights: self.clone(),
            schema: schema.into(),
            name: name.into(),
            all: self.on_table(schema, name),
            columns,
        })
    }

    /// The part of a catalog that SHOW and `information_schema` list: that for which there is
    /// any privilege.
    pub fn visible(self: &Arc<Self>, c: &Arc<Catalog>, ks: &Keyspace) -> Arc<Catalog> {
        if self.all {
            return c.clone();
        }
        let every = self.global() & p::SHOW_DATABASES != 0;
        let table = |t: &Arc<Table>| {
            let Some(g) = self.guard(&t.schema, &t.name) else {
                return Some(t.clone());
            };
            if g.all & p::TABLE != 0 && t.def.view.is_none() && t.def.triggers.is_empty() {
                return Some(t.clone());
            }
            let def = g.shown(&t.def)?;
            Some(Arc::new(
                Table::new(Arc::new(def), ks, &t.schema, &t.name).ok()?,
            ))
        };
        Arc::new(c.visible(|s| every || self.sees(s), table))
    }

    /// For SHOW COLUMNS.
    pub fn on_columns(self: &Arc<Self>, t: &Table) -> impl Fn(&str) -> String {
        let g = self.guard(&t.schema, &t.name);
        move |column| {
            let set = g.as_ref().map_or(p::COLUMN, |g| g.on_column(column));
            named(set & p::COLUMN).to_lowercase().replace(", ", ",")
        }
    }
}

/// The error for a missing global privilege.
pub(super) fn need(names: &str) -> Error {
    let text = format!(
        "Access denied; you need (at least one of) the {names} privilege(s) for this operation"
    );
    error(1227, text)
}

/// What somebody may do with a table and its columns.
#[derive(Clone, Debug)]
pub struct Guard {
    rights: Arc<Rights>,
    schema: Box<str>,
    name: Box<str>,
    all: u64,
    columns: BTreeMap<String, u64>,
}

impl Guard {
    fn on_column(&self, name: &str) -> u64 {
        self.all | self.columns.get(&name.to_lowercase()).copied().unwrap_or(0)
    }

    /// Whether one of a set is allowed for the whole table, or for a column of it.
    pub fn has(&self, set: u64, whole: bool) -> bool {
        let some = self.columns.values().filter(|_| !whole);
        some.fold(self.all, |all, p| all | p) & set != 0
    }

    /// Fails if none of a set is allowed for the table or one of its columns. If reading would do,
    /// it is what the message is about.
    pub fn need(&self, set: u64) -> Result<()> {
        match self.has(set, false) {
            true => Ok(()),
            false if set & p::SELECT != 0 => Err(self.denied(p::SELECT)),
            false => Err(self.denied(set)),
        }
    }

    pub fn denied(&self, set: u64) -> Error {
        self.rights
            .denied_table(&named(set), &self.schema, &self.name)
    }

    /// Whoever locks rows with FOR UPDATE must be allowed more than to read them.
    pub fn need_to_lock(&self) -> Result<()> {
        if self.has(p::UPDATE | p::DELETE | p::LOCK_TABLES, false) {
            return Ok(());
        }
        let what = "SELECT with locking clause";
        Err(self.rights.denied_table(what, &self.schema, &self.name))
    }

    pub fn need_column(&self, set: u64, column: &str) -> Result<()> {
        if self.on_column(column) & set == set {
            return Ok(());
        }
        let (client, table) = (self.rights.client(), &self.name);
        let text = format!(
            "{} command denied to user {client} for column '{column}' in table '{table}'",
            named(set)
        );
        Err(error(1143, text))
    }

    /// What may be known of the definition of the table.
    fn shown(&self, t: &Definition) -> Option<Definition> {
        let mut some = self.all & p::TABLE != 0;
        let mut out = t.clone();
        if !some {
            for c in out.columns.iter_mut().filter(|c| !c.hidden) {
                c.hidden = self.on_column(&c.name) & p::COLUMN == 0;
                some |= !c.hidden;
            }
        }
        if !some {
            return None;
        }
        if self.all & p::TRIGGER == 0 {
            out.triggers.clear();
        }
        if self.all & p::SHOW_VIEW == 0
            && let Some(v) = &mut out.view
        {
            v.query.clear();
        }
        Some(out)
    }
}

/// Who runs the statements of a session.
pub struct Access {
    /// Who has logged in, if it is not the server itself.
    pub login: AccountName,
    from: Box<str>,
    /// The roles that SET ROLE has chosen. Without it they are the default ones.
    pub(super) roles: Option<Vec<AccountName>>,
    rights: Arc<Rights>,
    /// The accounts from which they come.
    of: Option<Arc<Accounts>>,
}

impl Access {
    /// That of the server itself and of tests.
    pub fn everything(user: &str, from: &str) -> Access {
        let name = AccountName {
            user: user.into(),
            host: "%".into(),
        };
        static ALL: LazyLock<Arc<Account>> = LazyLock::new(|| Arc::new(administrator()));
        let parts = vec![(name.clone(), ALL.clone())];
        Access {
            login: name.clone(),
            from: from.into(),
            roles: None,
            rights: Arc::new(Rights::new(name, from, parts, false)),
            of: None,
        }
    }

    pub fn of(name: AccountName, from: &str, all: &Arc<Accounts>, maria: bool) -> Access {
        let mut a = Access::everything(&name.user, from);
        a.login = name.clone();
        a.rights = Arc::new(Rights::new(name, from, vec![], maria));
        a.of = Some(Arc::default());
        a.refresh(all);
        a
    }

    pub fn rights(&self) -> &Arc<Rights> {
        &self.rights
    }

    /// What the definer of a view may do.
    pub fn definer(&self, name: &str, all: &Accounts) -> Result<Arc<Rights>> {
        let (name, known) = definer(all, name);
        if !known && self.is_fixed() {
            return Ok(self.rights.clone());
        }
        if !known && self.rights.global() & p::SUPER != 0 {
            return Err(error(1449, lacks_definer(&name)));
        }
        if !known {
            // Who is no administrator does not learn which accounts there are.
            let own = self.rights.name.quoted();
            let text = format!("Access denied for user {own} (using password: YES)");
            return Err(error(1045, text));
        }
        let parts = parts_of(all, &name, None);
        let maria = self.rights.maria;
        Ok(Arc::new(Rights::new(name, &self.from, parts, maria)))
    }

    /// Whether they are not those of an account.
    pub fn is_fixed(&self) -> bool {
        self.of.is_none()
    }

    /// Has the rights follow the accounts. Returns whether anything has changed.
    pub fn refresh(&mut self, all: &Arc<Accounts>) -> bool {
        let Some(of) = &self.of else { return false };
        if Arc::ptr_eq(of, all) {
            return false;
        }
        self.of = Some(all.clone());
        let name = self.rights.name.clone();
        let parts = parts_of(all, &name, self.roles.as_ref());
        let same = |a: &Part, b: &Part| a.0 == b.0 && Arc::ptr_eq(&a.1, &b.1);
        let old = &self.rights.parts;
        if old.len() != parts.len() || !old.iter().zip(&parts).all(|(a, b)| same(a, b)) {
            self.rights = Arc::new(Rights::new(name, &self.from, parts, self.rights.maria));
        }
        true
    }

    pub(super) fn set_roles(&mut self, roles: Option<Vec<AccountName>>) {
        self.roles = roles;
        if let Some(all) = self.of.replace(Arc::default()) {
            self.refresh(&all);
        }
    }

    /// Goes back to the roles that somebody has after a login.
    pub fn reset(&mut self) {
        self.set_roles(None);
    }

    /// What CURRENT_ROLE() returns. In MariaDB it is NULL without a role.
    pub fn active(&self) -> Option<String> {
        let maria = self.rights.maria;
        let none = (!maria).then(|| "NONE".to_string());
        let Some(own) = self.rights.own() else {
            return none;
        };
        let list = self.roles.as_ref().unwrap_or(&own.default_roles);
        let held: BTreeSet<_> = list.iter().filter(|r| own.roles.contains_key(r)).collect();
        match held.first() {
            None => none,
            Some(r) if maria => Some(r.user.to_string()),
            Some(_) => Some(joined(held)),
        }
    }
}
