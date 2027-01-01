//! Accounts and roles: the statements that change them, what they may do, and how that is shown.
//!
//! The definitions are in `fundb_store::accounts`. They are a part of the catalog, so a statement
//! goes by the privileges of its snapshot, and plans are made for the rights of whoever needs
//! them (`rights`).

mod errors;
mod may;
pub mod parse;
pub mod rights;
pub mod show;

use crate::error::{error, unknown_column};
use crate::session::Session;
use crate::statement::unread;
use crate::variables::Vars;
use errors::{
    circle, failed, no_such_grant, no_user, not_granted, not_held, noted, unknown, unknown_role,
};
use fundb_engine::{Error, Result};
use fundb_parser::{Parser, Stmt, Text};
use fundb_store::accounts::{Changes, privilege as p, routine_key};
use fundb_store::catalog::{Account, AccountName, Compat, Moment, TenantLimits};
use fundb_store::{Catalog, Failure};
use fundb_wire::{Plugin, hash_password};
use parse::{Grant, Identified, On, Roles, Secret, Settings, Statement, Surroundings, User};
use rights::{Access, Rights, need};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The dynamic privileges of MySQL 9.7 and FunDB's own. Most are about features that FunDB does
/// not have; they can be granted so that scripts work.
pub const DYNAMIC: [&str; 43] = [
    "ALLOW_NONEXISTENT_DEFINER",
    "APPLICATION_PASSWORD_ADMIN",
    "AUDIT_ABORT_EXEMPT",
    "AUDIT_ADMIN",
    "AUTHENTICATION_POLICY_ADMIN",
    "BACKUP_ADMIN",
    "BINLOG_ADMIN",
    "BINLOG_ENCRYPTION_ADMIN",
    "CLONE_ADMIN",
    "CONNECTION_ADMIN",
    "CREATE_JS_ROUTINE",
    "ENCRYPTION_KEY_ADMIN",
    "FIREWALL_EXEMPT",
    "FLUSH_OPTIMIZER_COSTS",
    "FLUSH_PRIVILEGES",
    "FLUSH_STATUS",
    "FLUSH_TABLES",
    "FLUSH_USER_RESOURCES",
    "GROUP_REPLICATION_ADMIN",
    "GROUP_REPLICATION_STREAM",
    "INNODB_REDO_LOG_ARCHIVE",
    "INNODB_REDO_LOG_ENABLE",
    "OPTIMIZE_LOCAL_TABLE",
    "PASSWORDLESS_USER_ADMIN",
    "PERSIST_RO_VARIABLES_ADMIN",
    "REPLICATION_APPLIER",
    "REPLICATION_SLAVE_ADMIN",
    "RESOURCE_GROUP_ADMIN",
    "RESOURCE_GROUP_USER",
    "ROLE_ADMIN",
    "S3_EXPORT",
    "CREATE_SPATIAL_REFERENCE_SYSTEM",
    "SENSITIVE_VARIABLES_OBSERVER",
    "SERVICE_CONNECTION_ADMIN",
    "SESSION_VARIABLES_ADMIN",
    "SET_ANY_DEFINER",
    "SHOW_ROUTINE",
    "SYSTEM_USER",
    "SYSTEM_VARIABLES_ADMIN",
    "TABLE_ENCRYPTION_ADMIN",
    "TELEMETRY_LOG_ADMIN",
    "TRANSACTION_GTID_TAG",
    "XA_RECOVER_ADMIN",
];

const SYSTEM_USER: &str = "SYSTEM_USER";

fn said(e: &Error) -> (u32, Box<str>) {
    let e = crate::error::sent(e);
    (e.code as u32, (&*e.message).into())
}

/// A JSON object with the members of another one added; null removes one.
fn merged(old: &str, added: &str) -> String {
    use serde_json::Value as Json;
    let read = |t: &str| serde_json::from_str::<Json>(t).ok();
    let (Some(Json::Object(mut all)), Some(Json::Object(more))) = (read(old), read(added)) else {
        return added.into();
    };
    for (name, v) in more {
        match v {
            Json::Null => _ = all.remove(&name),
            v => _ = all.insert(name, v),
        }
    }
    parse::written(&Json::Object(all))
}

impl Settings {
    fn apply(&self, a: &mut Account) {
        a.tls = self.tls.unwrap_or(a.tls);
        a.locked = self.locked.unwrap_or(a.locked);
        a.expired |= self.expired;
        a.lifetime = self.lifetime.unwrap_or(a.lifetime);
        if let Some(t) = &self.attribute {
            a.comment = merged(&a.comment, t);
        }
        for (limit, n) in &self.limits {
            limit.set(&mut a.limits, *n);
        }
        if a.limits.units > 0 && a.limits.burst_seconds == 0 {
            a.limits.burst_seconds = TenantLimits::USUAL_BURST;
        }
    }
}

impl Identified {
    /// Changes how an account logs in.
    fn apply(&self, name: &AccountName, a: &mut Account, usual: Plugin, now: Moment) -> Result<()> {
        if self.discard {
            a.retained.0.clear();
        }
        if !self.given {
            return Ok(());
        }
        let plugin = self.plugin.or_else(|| Plugin::from_name(&a.plugin));
        let plugin = plugin.unwrap_or(usual);
        let hash = match &self.secret {
            None => vec![],
            Some(Secret::Password(text)) => {
                let long = || {
                    error(
                        1819,
                        "Your password does not satisfy the current policy requirements",
                    )
                };
                hash_password(plugin, text).ok_or_else(long)?
            }
            Some(Secret::Hash(h)) => {
                let right = match plugin {
                    Plugin::Native => parse::is_native(h),
                    Plugin::CachingSha2 => h.len() == 70 && h.starts_with(b"$A$"),
                };
                if !right && !h.is_empty() {
                    let text = "The password hash doesn't have the expected format.";
                    return Err(error(1827, text));
                }
                h.clone()
            }
        };
        let changes = plugin.name() != a.plugin;
        let retained = if self.retain {
            let why = match (changes, hash.is_empty()) {
                (true, _) => Some((3894, "authentication plugin is being changed")),
                (_, true) => Some((3895, "new password is empty")),
                _ => None,
            };
            if let Some((code, why)) = why {
                let user = name.quoted();
                let text =
                    format!("Current password can not be retained for user {user} because {why}.");
                return Err(error(code, text));
            }
            std::mem::take(&mut a.hash)
        } else if changes {
            Default::default()
        } else {
            std::mem::take(&mut a.retained)
        };
        a.retained = retained;
        (a.plugin, a.hash.0) = (plugin.name().into(), hash);
        (a.changed, a.expired) = (now, false);
        Ok(())
    }
}

/// A change of accounts that is being made.
struct Work<'w> {
    vars: &'w mut Vars,
    rights: &'w Arc<Rights>,
    all: &'w mut Changes,
    catalog: &'w Catalog,
    usual: Plugin,
    now: Moment,
}

/// Whether an account has the privilege that protects it from those without.
fn is_system(a: &Account) -> bool {
    a.dynamic.contains_key(SYSTEM_USER)
}

impl Work<'_> {
    fn compat(&self) -> Compat {
        self.vars.modes.compat
    }

    /// Keeps accounts with SYSTEM_USER from those without.
    fn may_touch(&self, n: &AccountName) -> Result<()> {
        match self.all.get(n) {
            Some(a) if is_system(a) && *n != self.rights.name => {
                self.rights.need_global(SYSTEM_USER, 0, Some(SYSTEM_USER))
            }
            _ => Ok(()),
        }
    }

    fn need_admin(&self, role: &AccountName) -> Result<()> {
        let r = self.rights;
        let held = |p: &rights::Part| p.1.roles.get(role).copied().unwrap_or(false);
        match r.parts.iter().any(held) {
            true => Ok(()),
            false if self.compat().is_maria() => r
                .need_global("", p::SUPER, None)
                .map_err(|_| error(1698, format!("Access denied for user {}", r.name.quoted()))),
            false => r.need_global(
                "WITH ADMIN, ROLE_ADMIN, SUPER",
                p::SUPER,
                Some("ROLE_ADMIN"),
            ),
        }
    }

    /// Fails for names that do not fit, or only notes it.
    fn report(&mut self, what: &str, names: Vec<AccountName>, quiet: bool) -> Result<()> {
        let compat = self.compat();
        if !quiet && !names.is_empty() {
            return Err(failed(compat, what, &names));
        }
        for n in names {
            let (code, text) = noted(compat, what, &n);
            self.vars.note(code, text);
        }
        Ok(())
    }

    fn add(
        &mut self,
        what: &str,
        names: Vec<&AccountName>,
        quiet: bool,
        make: impl Fn(&Self, usize) -> Result<Account>,
    ) -> Result<()> {
        let mut there = vec![];
        for (i, n) in names.into_iter().enumerate() {
            if self.all.get(n).is_some() {
                there.push(n.clone());
                continue;
            }
            let mut a = make(self, i)?;
            a.changed = self.now;
            self.all.put(n.clone(), a);
        }
        self.report(what, there, quiet)
    }

    /// Drops the accounts that OR REPLACE is about.
    fn make_room<'n>(
        &mut self,
        replace: bool,
        names: impl IntoIterator<Item = &'n AccountName>,
    ) -> Result<()> {
        for n in names.into_iter().filter(|_| replace) {
            self.rights
                .need_global("CREATE USER", p::CREATE_USER, None)?;
            self.may_touch(n)?;
            self.all.drop(n);
        }
        Ok(())
    }

    fn create(&mut self, quiet: bool, users: &[User], settings: &Settings) -> Result<()> {
        self.rights
            .need_global("CREATE USER", p::CREATE_USER, None)?;
        let names = users.iter().map(|u| &u.who.name).collect();
        self.add("CREATE USER", names, quiet, |w, i| {
            let u = &users[i];
            let plugin = u.identified.plugin.unwrap_or(w.usual);
            let mut a = Account {
                plugin: plugin.name().into(),
                ..Account::default()
            };
            u.identified.apply(&u.who.name, &mut a, w.usual, w.now)?;
            settings.apply(&mut a);
            for r in settings.roles.iter().flatten() {
                if w.all.get(r).is_none() {
                    return Err(unknown_role(w.compat(), r));
                }
                w.need_admin(r)?;
                a.hold(r, false);
                a.default_roles.push(r.clone());
            }
            Ok(a)
        })
    }

    fn create_roles(
        &mut self,
        quiet: bool,
        names: &[AccountName],
        admins: &[AccountName],
    ) -> Result<()> {
        let set = p::CREATE_USER | p::CREATE_ROLE;
        let needs = match self.compat().is_maria() {
            true => "CREATE USER",
            false => "CREATE USER, CREATE ROLE",
        };
        self.rights.need_global(needs, set, None)?;
        self.add("CREATE ROLE", names.iter().collect(), quiet, |w, _| {
            Ok(Account {
                plugin: w.usual.name().into(),
                locked: true,
                expired: true,
                ..Account::default()
            })
        })?;
        let compat = self.compat();
        for n in admins {
            let a = self.all.edit(n).ok_or_else(|| unknown(compat, n))?;
            names
                .iter()
                .filter(|r| *r != n)
                .for_each(|r| a.hold(r, true));
        }
        Ok(())
    }

    fn alter(&mut self, quiet: bool, users: &[User], settings: &Settings, own: bool) -> Result<()> {
        if !own {
            self.rights
                .need_global("CREATE USER", p::CREATE_USER, None)?;
        }
        let mut missing = vec![];
        for u in users {
            let n = &u.who.name;
            self.may_touch(n)?;
            let Some(a) = self.all.edit(n) else {
                missing.push(n.clone());
                continue;
            };
            u.identified.apply(n, a, self.usual, self.now)?;
            settings.apply(a);
        }
        self.report("ALTER USER", missing, quiet)
    }

    fn remove(&mut self, quiet: bool, names: &[AccountName], roles: bool) -> Result<()> {
        let (what, needs, set) = match roles {
            true if self.compat().is_maria() => ("DROP ROLE", "CREATE USER", p::CREATE_USER),
            true => (
                "DROP ROLE",
                "CREATE USER, DROP ROLE",
                p::CREATE_USER | p::DROP_ROLE,
            ),
            false => ("DROP USER", "CREATE USER", p::CREATE_USER),
        };
        self.rights.need_global(needs, set, None)?;
        let mut missing = vec![];
        for n in names {
            self.may_touch(n)?;
            match self.all.get(n) {
                Some(_) => self.all.drop(n),
                None => missing.push(n.clone()),
            }
        }
        self.report(what, missing, quiet)
    }

    fn rename(&mut self, pairs: &[(AccountName, AccountName)]) -> Result<()> {
        self.rights
            .need_global("CREATE USER", p::CREATE_USER, None)?;
        let mut bad = vec![];
        for (from, to) in pairs {
            self.may_touch(from)?;
            if self.all.get(from).is_none() || self.all.get(to).is_some() {
                bad.push(from.clone());
            } else {
                self.all.rename(from, to);
            }
        }
        self.report("RENAME USER", bad, false)
    }

    /// Checks that whoever runs GRANT or REVOKE has the privileges and may give them to others.
    fn may_pass(&self, g: &Grant) -> Result<()> {
        let (r, want) = (self.rights, g.set | p::GRANT);
        match &g.on {
            On::Nothing => {}
            On::Global => {
                let plain = g.set != 0 || g.all || g.dynamic.is_empty();
                if plain && r.global() & want != want {
                    let name = r.name.quoted();
                    let text = format!("Access denied for user {name} (using password: YES)");
                    return Err(error(1045, text));
                }
                if !g.dynamic.iter().all(|d| r.may_grant(d)) {
                    return Err(need("GRANT OPTION"));
                }
            }
            On::Schema(schema) => {
                if r.on_schema(schema) & want != want {
                    return Err(r.denied_schema(schema));
                }
            }
            On::Table(schema, name) => {
                let Some(guard) = r.guard(schema, name) else {
                    return Ok(());
                };
                let have = r.on_table(schema, name);
                if have & p::GRANT == 0 {
                    let names = p::listed(g.set & !have & !p::GRANT);
                    let what = if names == "USAGE" {
                        ""
                    } else {
                        &format!("{names}, ")
                    };
                    return Err(r.denied_table(&format!("{what}GRANT"), schema, name));
                }
                let lacks =
                    |(set, column): &(u64, String)| guard.need_column(*set, column).is_err();
                let single = g.columns.iter().filter(|c| lacks(c));
                let lacks = single.fold(want & !have, |all, c| all | c.0);
                if lacks != 0 {
                    return Err(r.denied_table(&p::listed(lacks), schema, name));
                }
            }
            On::Routine { kind, schema, name } => {
                if r.on_routine(schema, kind, name) & want != want {
                    let user = r.name.quoted();
                    let text = format!(
                        "grant command denied to user {user} for routine '{schema}.{name}'"
                    );
                    return Err(error(1370, text));
                }
            }
        }
        Ok(())
    }

    /// Checks that what a GRANT is about is there.
    fn exists(&self, g: &Grant) -> Result<()> {
        match &g.on {
            On::Table(schema, name) => {
                let Some(t) = self.catalog.table(schema, name) else {
                    return match g.set & p::CREATE != 0 {
                        true => Ok(()),
                        false => Err(crate::error::no_such_table(schema, name)),
                    };
                };
                for (_, c) in &g.columns {
                    let is = |o: &fundb_store::catalog::Column| {
                        !o.hidden && o.name.eq_ignore_ascii_case(c)
                    };
                    if !t.def.columns.iter().any(is) {
                        return Err(unknown_column(c, name));
                    }
                }
                Ok(())
            }
            On::Routine { kind, name, .. } => {
                Err(error(1305, format!("{kind} {name} does not exist")))
            }
            _ => Ok(()),
        }
    }

    fn grant(
        &mut self,
        what: &Grant,
        to: &[User],
        settings: &Settings,
        option: bool,
    ) -> Result<()> {
        let mut g = what.clone();
        if option && (g.set != 0 || g.dynamic.is_empty()) {
            g.set |= p::GRANT;
        }
        self.may_pass(&g)?;
        if g.all && g.on == On::Global {
            let more = DYNAMIC.iter().filter(|d| self.rights.may_grant(d));
            g.dynamic.extend(more.map(|d| d.to_string()));
        }
        self.exists(&g)?;
        for u in to {
            let n = &u.who.name;
            self.ready(u, settings)?;
            if self.all.get(n).is_none() {
                let text = "You are not allowed to create a user with GRANT";
                return Err(error(1410, text));
            }
            self.may_touch(n)?;
            if let Some(a) = self.all.edit(n) {
                g.add(a, option);
            }
        }
        Ok(())
    }

    /// Creates or changes the user of a GRANT as MariaDB does.
    fn ready(&mut self, u: &User, settings: &Settings) -> Result<()> {
        let (n, maria) = (&u.who.name, self.vars.modes.is_maria());
        let there = self.all.get(n).is_some();
        if !maria || there && !u.identified.given && settings.is_empty() {
            return Ok(());
        }
        let refuses = {
            let mut modes = self.vars.modes.text.split(',');
            modes.any(|m| m == "NO_AUTO_CREATE_USER")
        };
        if !there && !u.identified.given && refuses {
            return Err(no_user());
        }
        self.rights
            .need_global("CREATE USER", p::CREATE_USER, None)?;
        self.may_touch(n)?;
        if !there {
            let a = Account {
                plugin: self.usual.name().into(),
                changed: self.now,
                ..Account::default()
            };
            self.all.put(n.clone(), a);
        }
        let Some(a) = self.all.edit(n) else {
            return Ok(());
        };
        settings.apply(a);
        if u.identified.given && u.identified.plugin.is_none() {
            a.plugin = self.usual.name().into(); // also for users that had another one
        }
        u.identified.apply(n, a, self.usual, self.now)
    }

    fn grant_roles(
        &mut self,
        roles: &[AccountName],
        to: &[AccountName],
        admin: bool,
    ) -> Result<()> {
        for r in roles {
            self.need_admin(r)?;
            if self.all.get(r).is_none() {
                return Err(unknown_role(self.compat(), r));
            }
            self.may_touch(r)?; // whoever has the role has its SYSTEM_USER, too
        }
        for n in to {
            if self.all.get(n).is_none() {
                return Err(unknown(self.compat(), n));
            }
            self.may_touch(n)?;
            for r in roles {
                if n == r || includes(self.all, r, n) {
                    return Err(circle(self.compat(), r, n));
                }
                if let Some(a) = self.all.edit(n) {
                    a.hold(r, admin);
                }
            }
        }
        Ok(())
    }

    /// Takes something from accounts. `f` returns what the error is for one that does not have it.
    fn each(
        &mut self,
        from: &[AccountName],
        lenient: bool,
        missing: impl Fn(&AccountName) -> Error,
        mut f: impl FnMut(&AccountName, &mut Account, &mut Vars) -> Result<()>,
    ) -> Result<()> {
        for n in from {
            self.may_touch(n)?;
            match self.all.edit(n) {
                Some(a) => f(n, a, self.vars)?,
                None if !lenient => return Err(missing(n)),
                None => {
                    let text = format!("Authorization ID {} does not exist.", n.user);
                    self.vars.note(3162, text);
                }
            }
        }
        Ok(())
    }

    fn revoke(
        &mut self,
        quiet: bool,
        g: &Grant,
        from: &[AccountName],
        lenient: bool,
    ) -> Result<()> {
        if g.on == On::Nothing {
            let r = self.rights;
            if r.global() & p::CREATE_USER == 0 && r.on_schema("mysql") & p::UPDATE == 0 {
                return Err(need("CREATE USER"));
            }
            let missing = |_: &AccountName| {
                let text = "Can't revoke all privileges for one or more of the requested users";
                error(1269, text)
            };
            return self.each(from, lenient, missing, |_, a, _| {
                a.global = 0;
                a.dynamic.clear();
                a.schemas.clear();
                a.tables.clear();
                a.routines.clear();
                Ok(())
            });
        }
        self.may_pass(g)?;
        self.each(from, lenient, no_such_grant, |n, a, vars| {
            match g.remove(n, a) {
                Err(e) if quiet => {
                    let (code, text) = said(&e);
                    vars.note(code, text);
                    Ok(())
                }
                done => done,
            }
        })
    }

    fn revoke_roles(
        &mut self,
        roles: &[AccountName],
        from: &[AccountName],
        lenient: bool,
    ) -> Result<()> {
        roles.iter().try_for_each(|r| self.need_admin(r))?;
        let compat = self.compat();
        let missing = |n: &AccountName| match (compat.is_maria(), roles.first()) {
            (true, Some(r)) => not_held(r, n),
            _ => unknown(compat, n),
        };
        self.each(from, lenient, missing, |n, a, _| {
            for r in roles {
                if a.roles.remove(r).is_none() && compat.is_maria() {
                    return Err(not_held(r, n));
                }
                a.default_roles.retain(|o| o != r);
            }
            Ok(())
        })
    }

    fn set_password(&mut self, n: &AccountName, of: &Identified, own: bool) -> Result<()> {
        if !own {
            if self.rights.global() & p::CREATE_USER == 0 {
                self.rights.need_schema(p::UPDATE, "mysql")?;
            }
            self.may_touch(n)?;
        }
        let a = self.all.edit(n).ok_or_else(no_user)?;
        of.apply(n, a, self.usual, self.now)
    }

    fn set_default_roles(&mut self, roles: &Roles, to: &[AccountName]) -> Result<()> {
        if *to != [self.rights.name.clone()] {
            self.rights
                .need_global("CREATE USER", p::CREATE_USER, None)?;
        }
        let compat = self.compat();
        for n in to {
            self.may_touch(n)?;
            let missing = || match roles {
                Roles::These(list) if !list.is_empty() => not_granted(compat, &list[0], n),
                _ => failed(compat, "SET DEFAULT ROLE", std::slice::from_ref(n)),
            };
            let a = self.all.edit(n).ok_or_else(missing)?;
            a.default_roles = chosen(compat, roles, a, n)?;
        }
        Ok(())
    }
}

/// Which of the roles of an account are meant.
fn chosen(c: Compat, roles: &Roles, a: &Account, n: &AccountName) -> Result<Vec<AccountName>> {
    Ok(match roles {
        Roles::None => vec![],
        Roles::Default => a.default_roles.clone(),
        Roles::All { except } => {
            let all = a.roles.keys().filter(|r| !except.contains(r));
            all.cloned().collect()
        }
        Roles::These(list) => {
            if let Some(r) = list.iter().find(|r| !a.roles.contains_key(r)) {
                return Err(not_granted(c, r, n));
            }
            list.clone()
        }
    })
}

/// Whether an account has a role, maybe through others.
fn includes(all: &Changes, account: &AccountName, role: &AccountName) -> bool {
    let roles = all.get(account).map(|a| a.roles.keys());
    roles
        .into_iter()
        .flatten()
        .any(|r| r == role || includes(all, r, role))
}

/// Takes privileges away, and the entry if nothing is left.
fn take<K: Ord>(from: &mut BTreeMap<K, u64>, key: &K, set: u64) -> u64 {
    let have = from.get(key).copied().unwrap_or(0);
    match have & !set {
        0 => _ = from.remove(key),
        left => {
            if let Some(p) = from.get_mut(key) {
                *p = left;
            }
        }
    }
    have
}

impl Grant {
    fn add(&self, a: &mut Account, option: bool) {
        match &self.on {
            On::Nothing => {}
            On::Global => {
                a.global |= self.set;
                for d in &self.dynamic {
                    *a.dynamic.entry(d.clone()).or_default() |= option;
                }
            }
            On::Schema(schema) if self.set != 0 => {
                *a.schemas.entry(schema.clone()).or_default() |= self.set;
            }
            On::Table(schema, name) if self.set != 0 || !self.columns.is_empty() => {
                let tables = a.tables.entry(schema.clone()).or_default();
                let t = tables.entry(name.clone()).or_default();
                t.all |= self.set;
                for (set, c) in &self.columns {
                    *t.columns.entry(c.to_lowercase()).or_default() |= set;
                }
            }
            On::Routine { kind, schema, name } if self.set != 0 => {
                let all = a.routines.entry(schema.clone()).or_default();
                *all.entry(routine_key(kind, name)).or_default() |= self.set;
            }
            _ => {}
        }
    }

    /// Takes it from an account, which should have all of it unless it is ALL.
    fn remove(&self, n: &AccountName, a: &mut Account) -> Result<()> {
        let mut set = self.set;
        if self.all {
            set |= p::DELETE_HISTORY;
        }
        let lacks = |have: u64| have == 0 || !self.all && set & !have != 0;
        match &self.on {
            On::Nothing => {}
            On::Global => {
                a.global &= !set;
                if self.all {
                    a.dynamic.clear();
                } else if set & p::GRANT != 0 {
                    a.dynamic.values_mut().for_each(|o| *o = false);
                }
                self.dynamic.iter().for_each(|d| _ = a.dynamic.remove(d));
            }
            On::Schema(schema) => {
                if lacks(take(&mut a.schemas, schema, set)) {
                    return Err(no_such_grant(n));
                }
            }
            On::Table(schema, name) => {
                let missing = || {
                    let text = format!(
                        "There is no such grant defined for user '{}' on host '{}' on table \
                         '{name}'",
                        n.user, n.host
                    );
                    error(1147, text)
                };
                let tables = a.tables.get_mut(schema).ok_or_else(missing)?;
                let t = tables.get_mut(name).ok_or_else(missing)?;
                let have = t.columns.values().fold(t.all, |all, p| all | p);
                let mut bad = set != 0 && lacks(have);
                t.all &= !set;
                for (one, c) in &self.columns {
                    bad |= take(&mut t.columns, &c.to_lowercase(), *one) & one == 0;
                }
                t.columns.values_mut().for_each(|p| *p &= !set);
                t.columns.retain(|_, p| *p != 0);
                if t.all == 0 && t.columns.is_empty() {
                    tables.remove(name);
                }
                if tables.is_empty() {
                    a.tables.remove(schema);
                }
                if bad {
                    return Err(missing());
                }
            }
            On::Routine { kind, schema, name } => {
                let key = routine_key(kind, name);
                let all = a.routines.entry(schema.clone()).or_default();
                let have = take(all, &key, set);
                if all.is_empty() {
                    a.routines.remove(schema);
                }
                if lacks(have) {
                    let text = format!(
                        "There is no such grant defined for user '{}' on host '{}' on routine \
                         '{name}'",
                        n.user, n.host
                    );
                    return Err(error(1403, text));
                }
            }
        }
        Ok(())
    }
}

/// Whether a statement only gives whoever runs it another password, which somebody whose password
/// has expired may do.
pub fn own_password(s: &Statement) -> bool {
    match s {
        Statement::Alter {
            users, settings, ..
        } => {
            let own = |u: &User| {
                u.who.own && u.identified.given && !u.identified.retain && !u.identified.discard
            };
            users.iter().all(own) && settings.is_empty()
        }
        Statement::SetPassword { who, identified } => who.own && !identified.retain,
        _ => false,
    }
}

/// The trees of a text with statements about accounts, if it has any. What the parser does not
/// know of them is checked here, and their trees only tell what kind of statement they are.
pub fn parsed(sql: &[u8], vars: &Vars, p: &mut Parser) -> Result<Option<Vec<Stmt>>> {
    let schema = crate::front::lock(&vars.shared).schema.clone();
    let of = vars.surroundings(schema.as_deref());
    let pieces = parse::pieces(sql, &of);
    if !pieces.iter().any(|t| parse::like(t, &of).is_some()) {
        return Ok(None);
    }
    let mut all = vec![];
    for piece in pieces {
        let same = parse::like(piece, &of);
        if same.is_some() {
            parse::read(piece, &of)?;
        }
        let text = same.map_or(piece, str::as_bytes);
        let mut trees = p.parse(text).map_err(|e| unread(piece, &e, vars))?;
        if let (Some(_), Some(s)) = (same, trees.first_mut())
            && let Some(t) = s.text_mut()
        {
            *t = Text::from_bytes(piece);
        }
        all.append(&mut trees);
    }
    Ok(Some(all))
}

impl Vars {
    pub fn surroundings(&self, schema: Option<&str>) -> Surroundings {
        Surroundings {
            acting: self.access.rights().name.clone(),
            login: self.access.login.clone(),
            schema: schema.map(str::to_string),
            compat: self.modes.compat,
            ansi_quotes: self.modes.ansi_quotes,
            no_escapes: self.modes.no_escapes,
        }
    }

    /// Goes by the accounts of a catalog.
    pub fn follow(&mut self, c: &Catalog) {
        if self.access.refresh(&c.accounts) {
            self.tell_access();
        }
    }

    /// Has functions know who runs the statements.
    pub fn tell_access(&mut self) {
        let mut s = crate::front::lock(&self.shared);
        s.account = self.access.rights().name.to_string();
        s.roles = self.access.active();
    }
}

impl Session {
    /// Makes the session one of an account. It fails if that has too many already.
    pub fn sign_in(&mut self, name: AccountName, c: &Catalog, expired: bool) -> Result<()> {
        if let Some(a) = c.accounts.get(&name) {
            let meter = self.server.meters.of(&name, &a.limits);
            let own = a.limits.connections;
            self.vars.limit_sessions(own);
            let usual = self.vars.number("max_user_connections") as i64;
            let Ok(client) = meter.connect(usual) else {
                let user = &name.user;
                let (code, text) = if own > 0 {
                    let text = format!(
                        "User '{user}' has exceeded the 'max_user_connections' resource (current \
                         value: {own})"
                    );
                    (1226, text)
                } else {
                    let text = format!(
                        "User {user} already has more than 'max_user_connections' active \
                         connections"
                    );
                    (1203, text)
                };
                return Err(error(code, text));
            };
            (self.payer, self.client) = (Some(meter), Some(client));
        }
        let from = crate::front::lock(&self.vars.shared).host.clone();
        self.vars.access = Access::of(name, &from, &c.accounts, self.vars.modes.is_maria());
        self.vars.tell_access();
        self.expired = expired;
        Ok(())
    }

    /// Whether a statement may run although the password has expired.
    pub(crate) fn changes_own_password(&self, s: &Stmt) -> bool {
        if !matches!(s, Stmt::AlterUser(_) | Stmt::SetPwd(_)) {
            return false;
        }
        let text = s.text().map_or(&[][..], |t| t.original());
        parse::read(text, &self.vars.surroundings(None)).is_ok_and(|s| own_password(&s))
    }

    /// Runs a statement about accounts that has no rows.
    pub(crate) async fn account_statement(&mut self, text: &[u8]) -> Result<()> {
        let s = parse::read(text, &self.vars.surroundings(self.schema.as_deref()))?;
        if let Statement::SetRole(roles) = &s {
            let c = self.server.db.catalog().await?;
            self.vars.follow(&c);
            let r = self.vars.access.rights();
            let compat = self.vars.modes.compat;
            let own = r.own().ok_or_else(|| unknown(compat, &r.name))?;
            if let (true, Roles::These(list)) = (compat.is_maria(), roles)
                && let Some(r) = list.iter().find(|r| c.accounts.get(r).is_none())
            {
                return Err(unknown_role(compat, r));
            }
            let list = match roles {
                Roles::Default => None,
                roles => Some(chosen(compat, roles, own, &r.name)?),
            };
            self.vars.access.set_roles(list);
            self.vars.tell_access();
            return Ok(());
        }
        self.may_write()?;
        self.commit().await?;
        let own = own_password(&s);
        let now = Moment(self.vars.now() / 1_000_000 * 1_000_000);
        let usual = self.server.usual_plugin(self.vars.modes.is_maria());
        let vars = &mut self.vars;
        let notes = vars.notes.len();
        let db = self.server.db.clone();
        let done = db.change_accounts(|catalog, all| {
            vars.notes.truncate(notes);
            vars.follow(catalog);
            let rights = vars.access.rights().clone();
            let mut w = Work {
                vars,
                rights: &rights,
                all,
                catalog,
                usual,
                now,
            };
            match &s {
                Statement::Create {
                    replace,
                    quiet,
                    users,
                    settings,
                } => {
                    let names = users.iter().map(|u| &u.who.name);
                    let done = w.make_room(*replace, names);
                    done.and_then(|()| w.create(*quiet, users, settings))
                }
                Statement::CreateRole {
                    replace,
                    quiet,
                    names,
                    admins,
                } => {
                    let done = w.make_room(*replace, names);
                    done.and_then(|()| w.create_roles(*quiet, names, admins))
                }
                Statement::Alter {
                    quiet,
                    users,
                    settings,
                } => w.alter(*quiet, users, settings, own),
                Statement::Drop {
                    quiet,
                    names,
                    roles,
                } => w.remove(*quiet, names, *roles),
                Statement::Rename(pairs) => w.rename(pairs),
                Statement::Grant {
                    what,
                    to,
                    settings,
                    option,
                } => w.grant(what, to, settings, *option),
                Statement::GrantRoles { roles, to, admin } => w.grant_roles(roles, to, *admin),
                Statement::Revoke {
                    quiet,
                    what,
                    from,
                    lenient,
                } => w.revoke(*quiet, what, from, *lenient),
                Statement::RevokeRoles {
                    roles,
                    from,
                    lenient,
                } => w.revoke_roles(roles, from, *lenient),
                Statement::SetPassword { who, identified } => {
                    w.set_password(&who.name, identified, own)
                }
                Statement::SetDefaultRole { roles, to } => w.set_default_roles(roles, to),
                Statement::SetRole(_)
                | Statement::Grants { .. }
                | Statement::CreateText(_)
                | Statement::Privileges => Err(Error::Plan("a statement that changes no account")),
            }
        });
        let done = done.await.map_err(|e| match e {
            Failure::Stored(fundb_store::Error::Definition) => error(
                1105,
                "FunDB: an account cannot have that many privileges on single tables and routines",
            ),
            e => e.into(),
        })?;
        done?;
        if own {
            self.expired = false;
        }
        let c = self.server.db.catalog().await?;
        self.vars.follow(&c);
        Ok(())
    }
}
