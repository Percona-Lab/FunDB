//! Accounts: who can log in, and what they may do.

use crate::catalog::{self, Account, AccountName, TableGrant, TenantLimits};
use crate::database::Database;
use crate::ddl::Ddl;
use crate::failure::Result;
use crate::keys::KeyRange;
use crate::schemas::Catalog;
use crate::usage::forget_savings;
use fundb_collate::{Collation, Like};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

/// Sets of MySQL's static privileges. The bits are stored, and their order is that of SHOW
/// GRANTS.
pub mod privilege {
    pub const SELECT: u64 = 1;
    pub const INSERT: u64 = 1 << 1;
    pub const UPDATE: u64 = 1 << 2;
    pub const DELETE: u64 = 1 << 3;
    pub const CREATE: u64 = 1 << 4;
    pub const DROP: u64 = 1 << 5;
    pub const RELOAD: u64 = 1 << 6;
    pub const SHUTDOWN: u64 = 1 << 7;
    pub const PROCESS: u64 = 1 << 8;
    pub const FILE: u64 = 1 << 9;
    pub const REFERENCES: u64 = 1 << 10;
    pub const INDEX: u64 = 1 << 11;
    pub const ALTER: u64 = 1 << 12;
    pub const SHOW_DATABASES: u64 = 1 << 13;
    pub const SUPER: u64 = 1 << 14;
    pub const CREATE_TEMPORARY: u64 = 1 << 15;
    pub const LOCK_TABLES: u64 = 1 << 16;
    pub const EXECUTE: u64 = 1 << 17;
    pub const REPLICATION_SLAVE: u64 = 1 << 18;
    pub const REPLICATION_CLIENT: u64 = 1 << 19;
    pub const CREATE_VIEW: u64 = 1 << 20;
    pub const SHOW_VIEW: u64 = 1 << 21;
    pub const CREATE_ROUTINE: u64 = 1 << 22;
    pub const ALTER_ROUTINE: u64 = 1 << 23;
    pub const CREATE_USER: u64 = 1 << 24;
    pub const EVENT: u64 = 1 << 25;
    pub const TRIGGER: u64 = 1 << 26;
    pub const CREATE_TABLESPACE: u64 = 1 << 27;
    pub const CREATE_ROLE: u64 = 1 << 28;
    pub const DROP_ROLE: u64 = 1 << 29;
    pub const GRANT: u64 = 1 << 30;
    /// Of schemas and tables. There is a dynamic privilege for all of them.
    pub const DELETE_HISTORY: u64 = 1 << 31;

    /// What can be granted on each level, apart from `GRANT`.
    pub const GLOBAL: u64 = GRANT - 1;
    pub const ROW: u64 = SELECT | INSERT | UPDATE | DELETE;
    pub const TABLE: u64 =
        ROW | CREATE | DROP | REFERENCES | INDEX | ALTER | CREATE_VIEW | SHOW_VIEW | TRIGGER;
    pub const SCHEMA: u64 =
        TABLE | CREATE_TEMPORARY | LOCK_TABLES | ROUTINE | CREATE_ROUTINE | EVENT;
    pub const COLUMN: u64 = SELECT | INSERT | UPDATE | REFERENCES;
    pub const ROUTINE: u64 = EXECUTE | ALTER_ROUTINE;

    /// The names, in the order of the bits.
    pub const NAMES: [&str; 32] = [
        "SELECT",
        "INSERT",
        "UPDATE",
        "DELETE",
        "CREATE",
        "DROP",
        "RELOAD",
        "SHUTDOWN",
        "PROCESS",
        "FILE",
        "REFERENCES",
        "INDEX",
        "ALTER",
        "SHOW DATABASES",
        "SUPER",
        "CREATE TEMPORARY TABLES",
        "LOCK TABLES",
        "EXECUTE",
        "REPLICATION SLAVE",
        "REPLICATION CLIENT",
        "CREATE VIEW",
        "SHOW VIEW",
        "CREATE ROUTINE",
        "ALTER ROUTINE",
        "CREATE USER",
        "EVENT",
        "TRIGGER",
        "CREATE TABLESPACE",
        "CREATE ROLE",
        "DROP ROLE",
        "GRANT OPTION",
        "DELETE HISTORY",
    ];

    /// The single privileges of a set with their names.
    pub fn each(set: u64) -> impl Iterator<Item = (u64, &'static str)> {
        let all = NAMES.iter().enumerate().map(|(i, n)| (1 << i, *n));
        all.filter(move |(bit, _)| set & bit != 0)
    }

    /// The names with commas between them.
    pub fn listed(set: u64) -> String {
        each(set).map(|p| p.1).collect::<Vec<_>>().join(", ")
    }
}

/// All accounts of an instance.
#[derive(Clone, Debug, Default)]
pub struct Accounts(BTreeMap<AccountName, Arc<Account>>);

impl Accounts {
    pub fn get(&self, name: &AccountName) -> Option<&Arc<Account>> {
        self.0.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&AccountName, &Arc<Account>)> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn set(&mut self, name: AccountName, a: Option<Account>) {
        match a {
            Some(a) => _ = self.0.insert(name, Arc::new(a)),
            None => _ = self.0.remove(&name),
        }
    }

    /// The accounts of a user, from whatever host.
    fn of_user(&self, user: &str) -> impl Iterator<Item = (&AccountName, &Arc<Account>)> {
        let first = AccountName {
            user: user.into(),
            host: String::new(),
        };
        let of = user.to_string();
        self.0.range(first..).take_while(move |(n, _)| n.user == of)
    }

    pub fn has_user(&self, user: &str) -> bool {
        self.of_user(user).next().is_some()
    }

    /// The account for a user from a machine with these names and addresses: the one with the
    /// most specific host, and one without a user's name only if there is no other for that host.
    pub fn login(&self, user: &str, hosts: &[&str]) -> Option<(&AccountName, &Arc<Account>)> {
        let all = self.of_user(user).chain(self.of_user(""));
        let fitting = all.filter(|(n, _)| host_fits(&n.host, hosts));
        fitting.min_by_key(|(n, _)| (rank(&n.host), n.user.is_empty(), &n.host))
    }
}

/// Exact hosts come first, then networks, patterns by where their first wildcard is, and at last
/// any host.
fn rank(host: &str) -> (u8, Reverse<usize>) {
    match host {
        "%" | "" => (3, Reverse(0)),
        _ if host.contains('/') => (1, Reverse(0)),
        _ => match wildcard(host) {
            Some(at) => (2, Reverse(at)),
            None => (0, Reverse(0)),
        },
    }
}

/// Where the first `%` or `_` of a pattern is that is not escaped.
fn wildcard(name: &str) -> Option<usize> {
    let mut escaped = false;
    name.bytes().position(|b| {
        let is = !escaped && matches!(b, b'%' | b'_');
        escaped = !escaped && b == b'\\';
        is
    })
}

/// Whether a client from a machine with these names may use an account of a host.
fn host_fits(pattern: &str, hosts: &[&str]) -> bool {
    if matches!(pattern, "%" | "") {
        return true;
    }
    if let Some((base, mask)) = pattern.split_once('/') {
        return hosts
            .iter()
            .any(|h| in_network(base, mask, h).unwrap_or(false));
    }
    let like = like(&pattern.to_lowercase());
    hosts
        .iter()
        .any(|h| like.matches(h.to_lowercase().as_bytes()))
}

fn like(pattern: &str) -> Like {
    Like::new(pattern.as_bytes(), '\\', Collation::Binary)
}

/// Checks networks such as `10.0.0.0/8` and `10.0.0.0/255.0.0.0`.
fn in_network(base: &str, mask: &str, host: &str) -> Option<bool> {
    let (base, host) = (base.parse().ok()?, host.parse().ok()?);
    let bits = match mask.parse::<Ipv4Addr>() {
        Ok(m) => m.to_bits().leading_ones(),
        Err(_) => mask.parse().ok()?,
    };
    Some(match (base, host) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let m = u32::MAX.checked_shl(32 - bits.min(32)).unwrap_or(0);
            a.to_bits() & m == b.to_bits() & m
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let m = u128::MAX.checked_shl(128 - bits.min(128)).unwrap_or(0);
            a.to_bits() & m == b.to_bits() & m
        }
        _ => false,
    })
}

/// The key of a routine among the privileges of an account.
pub fn routine_key(kind: &str, name: &str) -> String {
    format!("{kind} {}", name.to_lowercase())
}

impl Account {
    /// Whether it was made by CREATE ROLE, as far as one can see: it has no password and is
    /// locked.
    pub fn is_role(&self) -> bool {
        self.locked && self.expired && self.hash.0.is_empty()
    }

    /// The privileges granted for a schema. If several patterns fit, only the most specific one
    /// counts, as in MySQL.
    pub fn on_schema(&self, name: &str) -> u64 {
        if let Some(p) = self.schemas.get(name)
            && wildcard(name).is_none()
        {
            return *p;
        }
        let fitting = self.schemas.iter().filter(|(pattern, _)| {
            let plain = || match pattern.contains('\\') {
                true => Cow::Owned(pattern.replace("\\_", "_").replace("\\%", "%")),
                false => Cow::Borrowed(&pattern[..]),
            };
            match wildcard(pattern) {
                Some(_) => like(pattern).matches(name.as_bytes()),
                None => plain() == name,
            }
        });
        let first = |pattern: &str| {
            let plain = pattern.replace("\\_", "xx").replace("\\%", "xx");
            wildcard(&plain).unwrap_or(pattern.len() + (1 << 16))
        };
        let best = fitting.max_by_key(|(pattern, _)| (first(pattern), pattern.len()));
        best.map_or(0, |(_, p)| *p)
    }

    /// Gives it a role, which it may pass on if `admin` is set.
    pub fn hold(&mut self, role: &AccountName, admin: bool) {
        *self.roles.entry(role.clone()).or_default() |= admin;
    }

    /// Adds all privileges of another account, but not its roles.
    pub fn add(&mut self, other: &Account) {
        fn sum(to: &mut BTreeMap<String, u64>, from: &BTreeMap<String, u64>) {
            for (name, p) in from {
                *to.entry(name.clone()).or_default() |= p;
            }
        }
        self.global |= other.global;
        for (name, option) in &other.dynamic {
            *self.dynamic.entry(name.clone()).or_default() |= option;
        }
        sum(&mut self.schemas, &other.schemas);
        for (schema, routines) in &other.routines {
            sum(self.routines.entry(schema.clone()).or_default(), routines);
        }
        for (schema, tables) in &other.tables {
            let own = self.tables.entry(schema.clone()).or_default();
            for (name, t) in tables {
                let TableGrant { all, columns } = own.entry(name.clone()).or_default();
                *all |= t.all;
                sum(columns, &t.columns);
            }
        }
    }
}

impl TenantLimits {
    /// For how many seconds units can be saved unless something else is said.
    pub const USUAL_BURST: i64 = 15 * 60;

    /// The most units in a second.
    pub fn burst(&self) -> i64 {
        match self.burst_units {
            0 => self.units * 4,
            n => n.max(self.units),
        }
    }
}

/// The accounts while they are being changed.
pub struct Changes {
    all: BTreeMap<AccountName, Arc<Account>>,
    changed: BTreeSet<AccountName>,
}

impl Changes {
    pub fn get(&self, name: &AccountName) -> Option<&Arc<Account>> {
        self.all.get(name)
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn names(&self) -> Vec<AccountName> {
        self.all.keys().cloned().collect()
    }

    /// An account to be changed.
    pub fn edit(&mut self, name: &AccountName) -> Option<&mut Account> {
        let a = self.all.get_mut(name)?;
        self.changed.insert(name.clone());
        Some(Arc::make_mut(a))
    }

    pub fn put(&mut self, name: AccountName, a: Account) {
        self.changed.insert(name.clone());
        self.all.insert(name, Arc::new(a));
    }

    /// Removes an account and, if it is a role, takes it from the others.
    pub fn drop(&mut self, name: &AccountName) {
        self.all.remove(name);
        self.changed.insert(name.clone());
        self.replace_role(name, None);
    }

    pub fn rename(&mut self, from: &AccountName, to: &AccountName) {
        let Some(a) = self.all.remove(from) else {
            return;
        };
        self.changed.extend([from.clone(), to.clone()]);
        self.all.insert(to.clone(), a);
        self.replace_role(from, Some(to));
    }

    fn replace_role(&mut self, from: &AccountName, to: Option<&AccountName>) {
        let with = self.all.iter().filter(|(_, a)| a.roles.contains_key(from));
        let names: Vec<_> = with.map(|(n, _)| n.clone()).collect();
        for a in names {
            let Some(a) = self.edit(&a) else { continue };
            let admin = a.roles.remove(from).unwrap_or_default();
            match to {
                Some(to) => {
                    a.roles.insert(to.clone(), admin);
                    let own = a.default_roles.iter_mut().filter(|r| *r == from);
                    own.for_each(|r| *r = to.clone());
                }
                None => a.default_roles.retain(|r| r != from),
            }
        }
    }
}

impl Database {
    /// Runs `f`, maybe several times, and stores what it changes in a single transaction, or
    /// nothing if it fails.
    pub async fn change_accounts<E>(
        &self,
        mut f: impl FnMut(&Arc<Catalog>, &mut Changes) -> Result<(), E>,
    ) -> Result<Result<(), E>> {
        crate::change!(self, d, d.change_accounts(&mut f))
    }
}

impl Ddl<'_> {
    /// Stores what `f` changes, or nothing if it fails.
    pub(crate) fn change_accounts<E>(
        &mut self,
        f: &mut impl FnMut(&Arc<Catalog>, &mut Changes) -> Result<(), E>,
    ) -> Result<Result<(), E>> {
        let ks = self.keyspace().clone();
        self.rely_on_all(&KeyRange::below(&ks.definitions("u")))?;
        let c = self.catalog().clone();
        let mut x = Changes {
            all: c.accounts.0.clone(),
            changed: BTreeSet::new(),
        };
        if let Err(e) = f(&c, &mut x) {
            return Ok(Err(e));
        }
        for name in &x.changed {
            let value = x.all.get(name).map(|a| catalog::encode(&**a));
            let value = value.transpose()?;
            self.put(&ks.account(name), value.as_deref())?;
            if value.is_none() {
                forget_savings(self.txn(), name);
            }
        }
        Ok(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(list: &[&str]) -> Accounts {
        let all = list.iter().map(|n| (AccountName::parse(n), Arc::default()));
        Accounts(all.collect())
    }

    #[test]
    fn finds_the_account_for_a_client() {
        let all = named(&[
            "a@%",
            "a@10.1.2.3",
            "a@10.1.%",
            "a@10.%",
            "a@192.168.0.0/16",
            "a@172.16.0.0/255.240.0.0",
            "a@*.Example.org",
            "@localhost",
            "b@%",
            "c@%.example.org",
            "d@2001:db8::/32",
        ]);
        for (user, hosts, want) in [
            ("a", &["10.1.2.3"][..], "a@10.1.2.3"),
            ("a", &["10.1.9.9"], "a@10.1.%"),
            ("a", &["10.9.9.9"], "a@10.%"),
            ("a", &["192.168.7.7"], "a@192.168.0.0/16"),
            ("a", &["172.20.1.1"], "a@172.16.0.0/255.240.0.0"),
            ("a", &["172.32.1.1"], "a@%"),
            ("a", &["127.0.0.1", "localhost"], "@localhost"),
            ("b", &["127.0.0.1", "localhost"], "@localhost"),
            ("b", &["1.1.1.1"], "b@%"),
            ("c", &["x.EXAMPLE.org"], "c@%.example.org"),
            ("c", &["1.1.1.1"], ""),
            ("d", &["2001:db8::7"], "d@2001:db8::/32"),
            ("nobody", &["1.1.1.1"], ""),
        ] {
            let found = all.login(user, hosts).map(|a| a.0.to_string());
            assert_eq!(found.unwrap_or_default(), want, "{user} from {hosts:?}");
        }
        assert!(all.has_user("b") && !all.has_user("bb"));
    }

    #[test]
    fn the_most_specific_schema_counts() {
        let mut a = Account::default();
        for (i, name) in ["app_%", "app\\_one", "%", "app_o%", "plain"]
            .iter()
            .enumerate()
        {
            a.schemas.insert(name.to_string(), 1 << i);
        }
        for (name, want) in [
            ("app_one", 2),
            ("appXone", 8),
            ("app_two", 1),
            ("plain", 16),
            ("other", 4),
        ] {
            assert_eq!(a.on_schema(name), want, "{name}");
        }
    }
}
