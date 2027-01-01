//! Statements and tables about tenants, which are FunDB's own.
//!
//! ```text
//! CREATE TENANT [IF NOT EXISTS] name {ADMIN | USER} 'user' IDENTIFIED BY 'password' [option] ...
//! ALTER TENANT name {RENAME TO name | SUSPEND | RESUME | {ADMIN | USER} .. | option} ...
//! DROP TENANT [IF EXISTS] name
//! SHOW TENANTS
//!
//! option: {PORT | COMPATIBILITY | MAX_CONNECTIONS | MAX_STORAGE | REQUEST_UNITS
//!          | BURST_REQUEST_UNITS | BURST_SECONDS} [=] value
//! ```
//!
//! A tenant with an ADMIN has a port of its own and can create accounts. One with a USER has only
//! that, who logs in at the port of the operator's instance.

use crate::accounts::parse::{Limit, Parser, too_long};
use crate::accounts::rights::administrator;
use crate::convert::NOTE;
use crate::error::error;
use crate::listing::{Cell, Listing, row};
use crate::session::{Server, Session};
use crate::usage::{Reports, TENANT_HOURS, TENANTS, USE, hour, limit, of_units, of_use};
use crate::variables::{COMPATIBILITY, Vars};
use fundb_engine::{Error, Result};
use fundb_parser::Stmt;
use fundb_store::accounts::{Changes, privilege as p};
use fundb_store::catalog::{
    Account, AccountName, Base64, Compat, Moment, Setting, Tenant, TenantLimits,
};
use fundb_store::tenants::{Refusal, state};
use fundb_store::usage::{Hour, Report, Use};
use fundb_store::{Catalog, Database, datetime};
use fundb_wire::hash_password;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Where the ports of tenants begin that do not say one.
const FIRST_PORT: u16 = 3310;

/// More units than any cluster has, and the longest time for which they are saved.
const MOST_UNITS: i64 = 1_000_000_000;
const MOST_SECONDS: i64 = 30 * 24 * 3600;

/// What the only account of a tenant may not do: it owns the data and not the instance.
const NOT_FOR_USERS: u64 = p::CREATE_USER
    | p::CREATE_ROLE
    | p::DROP_ROLE
    | p::SUPER
    | p::SHUTDOWN
    | p::FILE
    | p::CREATE_TABLESPACE
    | p::REPLICATION_SLAVE
    | p::REPLICATION_CLIENT
    | p::GRANT;

/// Who can log in.
#[derive(Debug)]
struct Login {
    user: String,
    password: Vec<u8>,
    /// Nobody else can.
    single: bool,
}

/// What CREATE TENANT and ALTER TENANT ask for.
#[derive(Debug, Default)]
pub struct Options {
    login: Option<Login>,
    rename: Option<String>,
    state: Option<&'static str>,
    port: Option<u16>,
    compat: Option<Compat>,
    limits: Vec<(Limit, i64)>,
}

#[derive(Debug)]
pub enum Statement {
    Create {
        quiet: bool,
        name: String,
        options: Options,
    },
    Alter {
        name: String,
        options: Options,
    },
    Drop {
        quiet: bool,
        name: String,
    },
}

fn wrong(text: impl Into<String>) -> Error {
    error(1210, text.into())
}

/// Why a statement fails.
enum Fault {
    List(Refusal),
    Other(Error),
}

impl From<Refusal> for Fault {
    fn from(r: Refusal) -> Fault {
        Fault::List(r)
    }
}

impl Fault {
    /// `name` is that of the statement, and `new` the one that the tenant would get.
    fn told(self, name: &str, new: &str) -> Error {
        let r = match self {
            Fault::Other(e) => return e,
            Fault::List(r) => r,
        };
        wrong(match r {
            Refusal::Exists => format!("Tenant '{new}' exists already"),
            Refusal::Unknown => unknown(name),
            Refusal::Dropped => format!("Tenant '{name}' has been dropped"),
            Refusal::PortTaken => "Another tenant has this port".into(),
            Refusal::UserTaken => "Another tenant has this user".into(),
            Refusal::NoPort => "All ports are taken".into(),
        })
    }
}

fn unknown(name: &str) -> String {
    format!("Unknown tenant '{name}'")
}

/// Reads what follows CREATE, ALTER or DROP TENANT.
pub(crate) fn read(p: &mut Parser, command: &str) -> Result<Statement> {
    if command == "DROP" {
        return Ok(Statement::Drop {
            quiet: p.accept("IF EXISTS"),
            name: p.name()?,
        });
    }
    let create = command == "CREATE";
    let quiet = create && p.accept("IF NOT EXISTS");
    let (name, mut o) = (p.name()?, Options::default());
    let mut some = false;
    while !p.is_done() {
        if p.accept(",") {
            continue;
        }
        some = true;
        match create {
            false if p.accept("RENAME TO") => o.rename = Some(p.name()?),
            false if p.accept("SUSPEND") => o.state = Some(state::SUSPENDED),
            false if p.accept("RESUME") => o.state = Some(state::ACTIVE),
            _ => option(p, &mut o)?,
        }
    }
    if create && o.login.is_none() {
        return Err(wrong(
            "CREATE TENANT needs ADMIN or USER 'user' IDENTIFIED BY 'password'",
        ));
    }
    if o.port.is_some() && o.login.as_ref().is_some_and(|l| l.single) {
        return Err(wrong("A tenant with a USER has no port of its own"));
    }
    match create {
        true => Ok(Statement::Create {
            quiet,
            name,
            options: o,
        }),
        false if some => Ok(Statement::Alter { name, options: o }),
        false => Err(p.syntax()),
    }
}

fn option(p: &mut Parser, o: &mut Options) -> Result<()> {
    let admin = p.accept("ADMIN");
    if admin || p.accept("USER") {
        if o.login.is_some() {
            return Err(p.syntax());
        }
        let user = String::from_utf8_lossy(&p.string()?).into_owned();
        if user.is_empty() {
            return Err(p.syntax());
        }
        if user.chars().count() > 32 {
            return Err(too_long(&user, "user name", 32));
        }
        p.expect("IDENTIFIED BY")?;
        let password = p.string()?;
        if password.is_empty() {
            return Err(wrong("The user of a tenant needs a password"));
        }
        o.login = Some(Login {
            user,
            password,
            single: !admin,
        });
        return Ok(());
    }
    if p.accept("PORT") {
        let port = u16::try_from(amount(p)?).ok().filter(|p| *p > 0);
        o.port = Some(port.ok_or_else(|| wrong("Incorrect arguments to PORT"))?);
        return Ok(());
    }
    if p.accept("COMPATIBILITY") {
        p.accept("=");
        let name = String::from_utf8_lossy(&p.string()?).into_owned();
        let text = || {
            let name = &name;
            format!("Variable '{COMPATIBILITY}' can't be set to the value of '{name}'")
        };
        o.compat = Some(Compat::named(&name).ok_or_else(|| error(1231, text()))?);
        return Ok(());
    }
    for (word, limit, most) in [
        ("MAX_CONNECTIONS", Limit::Connections, i64::MAX),
        ("MAX_STORAGE", Limit::Storage, i64::MAX),
        ("REQUEST_UNITS", Limit::Units, MOST_UNITS),
        ("BURST_REQUEST_UNITS", Limit::BurstUnits, MOST_UNITS),
        ("BURST_SECONDS", Limit::BurstSeconds, MOST_SECONDS),
    ] {
        if p.accept(word) {
            o.limits.push((limit, amount(p)?.min(most)));
            return Ok(());
        }
    }
    Err(p.syntax())
}

/// A number, or a text with one of the units K, M, G and T.
fn amount(p: &mut Parser) -> Result<i64> {
    p.accept("=");
    let text = p.word_or_string()?.trim().to_uppercase();
    let unit = text.chars().last().and_then(|c| "KMGT".find(c));
    let (digits, factor) = match unit {
        Some(i) if text.len() > 1 => (&text[..text.len() - 1], 1 << (10 * (i + 1))),
        _ => (&text[..], 1),
    };
    let n = digits.parse::<i64>().ok().filter(|n| *n >= 0);
    let n = n.and_then(|n| n.checked_mul(factor));
    n.ok_or_else(|| wrong(format!("Incorrect amount '{digits}'")))
}

impl Options {
    /// Changes the tenant's entry in the list.
    fn apply(&self, x: &mut Tenant) -> Result<(), Fault> {
        let fault = |text: &str| Err(Fault::Other(wrong(format!("Tenant '{}' {text}", x.name))));
        let admin = self.login.as_ref().is_some_and(|l| !l.single);
        match &self.login {
            _ if !x.user.is_empty() && (admin || self.port.is_some()) => {
                return fault("has a USER, and no ADMIN or port");
            }
            Some(l) if x.user.is_empty() && l.single => {
                return fault("has an ADMIN, and not a USER");
            }
            Some(l) if l.single => x.user = l.user.clone(),
            _ => {}
        }
        if let Some(n) = &self.rename {
            x.name = n.clone();
        }
        if let Some(s) = self.state {
            x.state = s.into();
        }
        x.port = self.port.unwrap_or(x.port);
        self.limit(&mut x.limits);
        Ok(())
    }

    fn limit(&self, l: &mut TenantLimits) {
        for (limit, n) in &self.limits {
            limit.set(l, *n);
        }
    }

    /// Lets whoever the statement names log in to the tenant's own instance.
    fn let_in(&self, server: &Server, c: &Catalog, all: &mut Changes) -> Result<(), Fault> {
        let Some(l) = &self.login else { return Ok(()) };
        let stored = c.settings.get(COMPATIBILITY);
        let compat = stored.and_then(|s| Compat::named(&s.value));
        let compat = self.compat.or(compat).unwrap_or_default();
        let plugin = server.usual_plugin(compat.is_maria());
        let long = || Fault::Other(wrong("The password is too long"));
        let hash = hash_password(plugin, &l.password).ok_or_else(long)?;
        let mut a = Account {
            plugin: plugin.name().into(),
            hash: Base64(hash),
            changed: Moment::now(),
            ..administrator()
        };
        if l.single {
            for n in all.names() {
                all.drop(&n);
            }
            a.global &= !NOT_FOR_USERS;
            a.dynamic.clear();
        }
        let name = AccountName {
            user: l.user.clone(),
            host: "%".into(),
        };
        all.put(name, a);
        Ok(())
    }

    fn settings(&self) -> Vec<(&'static str, Option<Setting>)> {
        let of = |c: Compat| Setting {
            value: c.name().into(),
            time: Moment::now(),
            ..Setting::default()
        };
        let all = self.compat.map(|c| (COMPATIBILITY, Some(of(c))));
        all.into_iter().collect()
    }
}

impl Session {
    /// Fails if a statement may need more storage and the tenant has no more.
    pub(crate) fn may_grow(&self, s: &Stmt) -> Result<()> {
        let Some(owner) = self.server.db.owner() else {
            return Ok(());
        };
        let grows = matches!(
            s,
            Stmt::Insert(_)
                | Stmt::Update(_)
                | Stmt::CreateTable(_)
                | Stmt::CreateIndex(_)
                | Stmt::AlterTable(_)
                | Stmt::LoadData(_)
        );
        if grows && owner.is_full() {
            let text = "The limit of this tenant's storage is reached. DELETE, DROP and TRUNCATE \
                make space";
            return Err(error(1114, text));
        }
        Ok(())
    }

    pub(crate) async fn tenant_statement(&mut self, s: Statement) -> Result<()> {
        let db = self.server.db.clone();
        if db.owner().is_some() {
            let text = "Tenants are managed in the operator's instance";
            return Err(error(1290, text));
        }
        self.may_write()?;
        self.learn_rights().await?;
        self.vars
            .access
            .rights()
            .need_global("SUPER", p::SUPER, None)?;
        self.commit().await?;
        let c = db.catalog().await?;
        let mut s = s;
        if let Statement::Create { options: o, .. } = &mut s {
            o.compat = o.compat.or(Some(self.server.globals.compat()));
        }
        if let Statement::Create { options: o, .. } | Statement::Alter { options: o, .. } = &s
            && let Some(l) = o.login.as_ref().filter(|l| l.single)
            && c.accounts.has_user(&l.user)
        {
            // Both would log in at the same port.
            return Err(wrong(
                "The operator's instance has an account for this user",
            ));
        }
        let server = &*self.server;
        let (name, done) = match &s {
            Statement::Create { name, options, .. } => {
                let mut x = Tenant {
                    name: name.clone(),
                    port: options.port.unwrap_or(0),
                    limits: TenantLimits::of_new(),
                    ..Tenant::default()
                };
                if let Some(l) = options.login.as_ref().filter(|l| l.single) {
                    x.user = l.user.clone();
                }
                options.limit(&mut x.limits);
                let accounts = |c: &Arc<Catalog>, all: &mut Changes| options.let_in(server, c, all);
                let settings = options.settings();
                let made = db.create_tenant(x, FIRST_PORT, &settings, accounts);
                (name, made.await?)
            }
            Statement::Alter { name, options } => {
                let accounts = |c: &Arc<Catalog>, all: &mut Changes| options.let_in(server, c, all);
                let edit = |x: &mut Tenant| options.apply(x);
                let settings = options.settings();
                let changed = db.change_tenant(name, edit, &settings, accounts);
                (name, changed.await?)
            }
            Statement::Drop { name, .. } => {
                let edit = |x: &mut Tenant| {
                    x.state = state::DROPPING.into();
                    Ok(())
                };
                let none = fundb_store::tenants::no_accounts;
                (name, db.change_tenant(name, edit, &[], none).await?)
            }
        };
        let (fault, name) = match done {
            Ok(_) => return Ok(()),
            Err(f) => (f, name.clone()),
        };
        match (&s, &fault) {
            (Statement::Drop { quiet: true, .. }, Fault::List(Refusal::Unknown)) => {
                self.vars.note(1105 | NOTE, unknown(&name));
                Ok(())
            }
            (Statement::Create { quiet: true, .. }, Fault::List(Refusal::Exists)) => {
                let text = format!("Tenant '{name}' exists already");
                self.vars.note(1210 | NOTE, text);
                Ok(())
            }
            (Statement::Alter { options: o, .. }, _) => {
                Err(fault.told(&name, o.rename.as_deref().unwrap_or(&name)))
            }
            _ => Err(fault.told(&name, &name)),
        }
    }
}

/// What the tables show of a tenant.
pub struct Known {
    pub tenant: Tenant,
    pub report: Report,
    /// Bytes.
    pub size: i64,
    compat: Compat,
}

/// An hour of a tenant, which has no name any more once it is dropped.
pub struct KnownHour {
    of: Hour<i64>,
    name: Option<String>,
    size: i64,
}

/// Where the list of tenants is, and whose entries the session may see: a tenant its own, the
/// operator all, and others none.
fn seen<'d>(db: &'d Database, vars: &Vars) -> Option<(&'d Database, Option<i64>)> {
    match db.owner() {
        Some(o) => Some((&o.operator, Some(o.id))),
        None => (vars.access.rights().global() & p::SUPER != 0).then_some((db, None)),
    }
}

async fn listed(db: &Database, only: Option<i64>) -> Result<Vec<Tenant>> {
    let mut all = db.tenants().await?;
    all.retain(|x| only.is_none_or(|o| o == x.id));
    Ok(all)
}

pub(crate) async fn read_tenants(db: &Database, vars: &Vars) -> Result<Vec<Known>> {
    match seen(db, vars) {
        Some((db, only)) => known(db, only).await,
        None => Ok(vec![]),
    }
}

/// What there is to know about one tenant or all of an operator.
pub async fn known(db: &Database, only: Option<i64>) -> Result<Vec<Known>> {
    let all = listed(db, only).await?;
    let limits: Vec<_> = all.iter().map(|x| (x.id, x.limits.clone())).collect();
    let ids: Vec<_> = all.iter().map(|x| x.id).collect();
    let reports = db.reports(&limits).await?;
    let sizes = db.sizes(only).await?;
    let compats = db.settings_of_tenants(&ids, COMPATIBILITY).await?;
    let all = all.into_iter().zip(reports).zip(compats);
    let known = |((tenant, report), compat): ((Tenant, Report), Option<String>)| Known {
        size: sizes.get(&tenant.id).copied().unwrap_or(0),
        compat: compat.and_then(|c| Compat::named(&c)).unwrap_or_default(),
        tenant,
        report,
    };
    Ok(all.map(known).collect())
}

pub(crate) async fn read_hours(db: &Database, vars: &Vars) -> Result<Vec<KnownHour>> {
    let Some((db, only)) = seen(db, vars) else {
        return Ok(vec![]);
    };
    let names = listed(db, only).await?.into_iter().map(|x| (x.id, x.name));
    let names: BTreeMap<i64, String> = names.collect();
    let sizes = db.hourly_sizes(only).await?;
    let mut all: BTreeMap<(i64, i64), (Use, i64)> = BTreeMap::new();
    for h in db.hours(only.as_ref()).await? {
        all.entry((h.who, h.hour)).or_default().0 = h.used;
    }
    for (k, n) in sizes {
        all.entry(k).or_default().1 = n;
    }
    let known = |((who, hour), (used, size))| KnownHour {
        name: names.get(&who).cloned(),
        of: Hour { who, hour, used },
        size,
    };
    Ok(all.into_iter().map(known).collect())
}

/// information_schema.FUNDB_TENANTS.
pub fn tenants(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let known = vars.reports.want(TENANTS);
    let row = |k: &Known| {
        let (x, r) = (&k.tenant, &k.report);
        let text = |s: &str| match s {
            "" => Cell::Null,
            s => s.into(),
        };
        let mut row = row![
            &x.name[..],
            Cell::Number(x.id),
            limit(x.port as i64),
            text(&x.user)
        ];
        row.extend(row![&x.state[..], k.compat.name()]);
        row.extend([limit(x.limits.connections), limit(x.limits.storage)]);
        row.extend(of_units(&x.limits, r.saved));
        let created = datetime::from_micros(x.created.0, 0).to_owned();
        row.extend([r.clients, r.servers, k.size].map(Cell::Number));
        row.push(Cell::Value(created));
        let snapshot = x.branch.as_ref().map_or("", |b| &b.snapshot);
        row.push(text(snapshot));
        row
    };
    let rows = known.tenants.iter().map(row).collect();
    let names = "TENANT_NAME TENANT_ID# PORT# USER STATE COMPATIBILITY MAX_CONNECTIONS# \
        MAX_STORAGE# REQUEST_UNITS# BURST_REQUEST_UNITS# BURST_SECONDS# SAVED_REQUEST_UNITS# \
        CONNECTIONS# SERVERS# STORAGE_BYTES# CREATED@ SNAPSHOT_NAME";
    Ok(Listing::new(names, rows))
}

/// information_schema.FUNDB_TENANT_USAGE.
pub fn tenant_hours(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let known = vars.reports.want(TENANT_HOURS);
    let row = |k: &KnownHour| {
        let mut row = row![Cell::Number(k.of.who), k.name.clone(), hour(k.of.hour)];
        row.extend(of_use(&k.of.used));
        row.push(Cell::Number(k.size));
        row
    };
    let rows = known.tenant_hours.iter().map(row).collect();
    let names = format!("TENANT_ID# TENANT_NAME HOUR@ {USE} STORAGE_BYTES#");
    Ok(Listing::new(&names, rows))
}

/// Calls `add` with the status variables about the tenant that the session belongs to. They are
/// about all servers together.
pub fn status(reports: &Reports, mut add: impl FnMut(&str, u64)) {
    let known = reports.want(TENANTS);
    let Some(k) = known.tenants.first() else {
        return;
    };
    let (u, l) = (&k.report.used, &k.tenant.limits);
    let all = [
        ("request_units", u.units() / 1000),
        ("statements", u.statements),
        ("read_requests", u.requests),
        ("rows_read", u.rows),
        ("bytes_read", u.read),
        ("write_transactions", u.commits),
        ("bytes_written", u.written),
        ("throttled_milliseconds", u.waited / 1000),
        ("storage_bytes", k.size as u64),
        ("connections", k.report.clients as u64),
        ("max_connections", l.connections as u64),
        ("max_storage", l.storage as u64),
        ("max_request_units", l.units as u64),
        ("saved_request_units", k.report.saved as u64),
    ];
    for (name, n) in all {
        add(&format!("Fundb_tenant_{name}"), n);
    }
}
