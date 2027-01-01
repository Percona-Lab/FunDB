//! Accounts as SHOW and the tables of `mysql` and `information_schema` tell them.

use super::DYNAMIC;
use super::errors::{failed, no_such_grant, no_user, not_granted};
use super::parse::{self, MARIA, Statement, is_native};
use super::rights::{Part, joined, quoted, roles_within};
use crate::describe::{quote_name, quote_text};
use crate::listing::{Cell, Listing, row};
use crate::variables::Vars;
use fundb_engine::Result;
use fundb_store::accounts::{Accounts, privilege as p};
use fundb_store::catalog::{Account, AccountName, Moment};
use fundb_store::{Catalog, datetime};
use fundb_wire::Plugin;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// SHOW GRANTS, SHOW CREATE USER and SHOW PRIVILEGES.
pub fn show(vars: &Vars, c: &Catalog, schema: Option<&str>, text: &[u8]) -> Result<Listing> {
    let rights = vars.access.rights();
    let may_see = |own: bool| match own {
        true => Ok(()),
        false if vars.modes.is_maria() => rights.need_schema(p::SELECT, "mysql"),
        false => rights.need_table(p::SELECT, "mysql", "user"),
    };
    let compat = vars.modes.compat;
    let maria = compat.is_maria();
    match parse::read(text, &vars.surroundings(schema))? {
        Statement::Tenants => crate::tenants::tenants(vars, c),
        Statement::Grants { of, using } => {
            let n = &of.name;
            may_see(of.own || *n == rights.name)?;
            let a = c.accounts.get(n).ok_or_else(|| no_such_grant(n))?;
            let given = using.iter().flatten();
            if let Some(r) = given.clone().find(|r| !a.roles.contains_key(r)) {
                return Err(not_granted(compat, r, n));
            }
            let title = format!(
                "Grants for {}",
                if maria && a.is_role() {
                    n.user.to_string()
                } else {
                    n.to_string()
                }
            );
            if maria {
                let more = match *n == rights.name {
                    true => rights.parts.iter().skip(1).cloned().collect(),
                    false if a.is_role() => roles_within(&c.accounts, a.roles.keys()),
                    false => vec![],
                };
                let own = (n.clone(), a.clone());
                let all = std::iter::once(&own).chain(&more);
                let rows = all.flat_map(|(n, a)| grants(true, n, a, a));
                let rows = rows.map(|g| row![g]).collect();
                return Ok(Listing::new("Grants", rows).rename(0, title));
            }
            let mut all = Account::clone(a);
            if *n == rights.name && using.is_none() {
                rights.parts.iter().for_each(|p| all.add(&p.1));
            }
            for (_, r) in roles_within(&c.accounts, given) {
                all.add(&r);
            }
            let rows = grants(false, n, a, &all);
            let rows = rows.into_iter().map(|g| row![g]).collect();
            Ok(Listing::new("Grants", rows).rename(0, title))
        }
        Statement::CreateText(n) => {
            may_see(n == rights.name)?;
            let missing = || match maria {
                true => no_user(),
                false => failed(compat, "SHOW CREATE USER", std::slice::from_ref(&n)),
            };
            let a = c.accounts.get(&n).ok_or_else(missing)?;
            let hex = vars.is_on("print_identified_with_as_hex");
            let text = if maria {
                maria_user(&n, a)
            } else {
                create_user(&n, a, hex)
            };
            let title = format!("CREATE USER for {n}");
            Ok(Listing::new("Create", vec![row![text]]).rename(0, title))
        }
        _ => {
            let fixed = PRIVILEGES.lines().map(|l| {
                let mut of = l.split('|');
                (0..3).map(|_| of.next().unwrap_or("").into()).collect()
            });
            let more = DYNAMIC.iter().map(|d| row![*d, "Server Admin", ""]);
            Ok(Listing::new(
                "Privilege Context Comment",
                fixed.chain(more).collect(),
            ))
        }
    }
}

const PRIVILEGES: &str = "\
Alter|Tables|To alter the table
Alter routine|Functions,Procedures|To alter or drop stored functions/procedures
Create|Databases,Tables,Indexes|To create new databases and tables
Create routine|Databases|To use CREATE FUNCTION/PROCEDURE
Create role|Server Admin|To create new roles
Create temporary tables|Databases|To use CREATE TEMPORARY TABLE
Create view|Tables|To create new views
Create user|Server Admin|To create new users
Delete|Tables|To delete existing rows
Drop|Databases,Tables|To drop databases, tables, and views
Drop role|Server Admin|To drop roles
Event|Server Admin|To create, alter, drop and execute events
Execute|Functions,Procedures|To execute stored routines
File|File access on server|To read and write files on the server
Grant option|Databases,Tables,Functions,Procedures|To give to other users those privileges you possess
Index|Tables|To create or drop indexes
Insert|Tables|To insert data into tables
Lock tables|Databases|To use LOCK TABLES (together with SELECT privilege)
Process|Server Admin|To view the plain text of currently executing queries
References|Databases,Tables|To have references on tables
Reload|Server Admin|To reload or refresh tables, logs and privileges
Replication client|Server Admin|To ask where the slave or master servers are
Replication slave|Server Admin|To read binary log events from the master
Select|Tables|To retrieve rows from table
Show databases|Server Admin|To see all databases with SHOW DATABASES
Show view|Tables|To see views with SHOW CREATE VIEW
Shutdown|Server Admin|To shut down the server
Super|Server Admin|To use KILL thread, SET GLOBAL, CHANGE REPLICATION SOURCE, etc.
Trigger|Tables|To use triggers
Create tablespace|Server Admin|To create/alter/drop tablespaces
Update|Tables|To update existing rows
Usage|Server Admin|No privileges - allow connect only";

/// The limits that MySQL has too.
fn limits(a: &Account) -> String {
    match a.limits.connections {
        0 => String::new(),
        n => format!(" WITH MAX_USER_CONNECTIONS {n}"),
    }
}

/// Those that only FunDB has. Other servers take them for a comment.
fn quotas(a: &Account) -> String {
    let l = &a.limits;
    if l.units == 0 {
        return String::new();
    }
    format!(
        " /*F! REQUEST_UNITS {} BURST_REQUEST_UNITS {} BURST_SECONDS {} */",
        l.units,
        l.burst(),
        l.burst_seconds
    )
}

/// A hash as a text that can be used in a statement again.
fn hash_text(hash: &[u8], hex: bool) -> String {
    if hex {
        let digits = hash.iter().map(|b| format!("{b:02X}"));
        return format!("0x{}", digits.collect::<String>());
    }
    let mut out = String::from("'");
    for c in String::from_utf8_lossy(hash).chars() {
        match c {
            '\\' | '\'' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\x1a' => out.push_str("\\Z"),
            c => out.push(c),
        }
    }
    out + "'"
}

fn create_user(n: &AccountName, a: &Account, hex: bool) -> String {
    let mut out = format!("CREATE USER {} IDENTIFIED WITH '{}'", quoted(n), a.plugin);
    if !a.hash.0.is_empty() {
        out += &format!(" AS {}", hash_text(&a.hash.0, hex));
    }
    if !a.default_roles.is_empty() {
        out += &format!(" DEFAULT ROLE {}", joined(&a.default_roles));
    }
    out += if a.tls {
        " REQUIRE SSL"
    } else {
        " REQUIRE NONE"
    };
    out += &limits(a);
    out += " PASSWORD EXPIRE";
    match a.lifetime {
        _ if a.expired => {}
        None => out += " DEFAULT",
        Some(0) => out += " NEVER",
        Some(n) => out += &format!(" INTERVAL {n} DAY"),
    }
    out += if a.locked {
        " ACCOUNT LOCK"
    } else {
        " ACCOUNT UNLOCK"
    };
    out += " PASSWORD HISTORY DEFAULT PASSWORD REUSE INTERVAL DEFAULT PASSWORD REQUIRE CURRENT \
        DEFAULT";
    if !a.comment.is_empty() {
        out += &format!(" ATTRIBUTE {}", quote_text(&a.comment));
    }
    out + &quotas(a)
}

fn maria_user(n: &AccountName, a: &Account) -> String {
    let mut out = format!("CREATE USER {}{}", quoted(n), maria_identified(a));
    if a.tls {
        out += " REQUIRE SSL";
    }
    out += &limits(a);
    if a.locked {
        out += " ACCOUNT LOCK";
    }
    match a.lifetime {
        _ if a.expired => out += " PASSWORD EXPIRE",
        None => {}
        Some(0) => out += " PASSWORD EXPIRE NEVER",
        Some(n) => out += &format!(" PASSWORD EXPIRE INTERVAL {n} DAY"),
    }
    out + &quotas(a)
}

/// How an account logs in.
fn maria_identified(a: &Account) -> String {
    let native = a.plugin == Plugin::Native.name();
    match a.hash.0.is_empty() {
        true if native || a.is_role() => String::new(),
        true => format!(" IDENTIFIED VIA {}", a.plugin),
        false if native && is_native(&a.hash.0) => {
            format!(" IDENTIFIED BY PASSWORD {}", hash_text(&a.hash.0, false))
        }
        false => {
            let hash = hash_text(&a.hash.0, false);
            format!(" IDENTIFIED VIA {} USING {hash}", a.plugin)
        }
    }
}

/// A set as GRANT has it. `all` is what ALL PRIVILEGES stands for.
fn names(set: u64, all: u64) -> String {
    match set & !p::GRANT {
        0 => "USAGE".into(),
        set if all != 0 && set & all == all => "ALL PRIVILEGES".into(),
        set => p::listed(set),
    }
}

/// The name of an account in statements. Roles have no host in MariaDB.
fn name_in(maria: bool, n: &AccountName, a: &Account) -> String {
    match maria && a.is_role() {
        true => quote_name(&n.user),
        false => quoted(n),
    }
}

/// The statements that SHOW GRANTS lists. `x` has the privileges of the account `a` and of roles.
fn grants(maria: bool, n: &AccountName, a: &Account, x: &Account) -> Vec<String> {
    let to = name_in(maria, n, a);
    let mut out = vec![];
    let mut add = |what: &str, on: &str, option: bool| {
        let option = if option { " WITH GRANT OPTION" } else { "" };
        out.push(format!("GRANT {what} ON {on} TO {to}{option}"));
    };
    if !maria {
        add(&names(x.global, 0), "*.*", x.global & p::GRANT != 0);
        for option in [false, true] {
            let some = x.dynamic.iter().filter(|d| *d.1 == option);
            let some: Vec<_> = some.map(|d| &d.0[..]).collect();
            if !some.is_empty() {
                add(&some.join(","), "*.*", option);
            }
        }
    }
    for (schema, set) in &x.schemas {
        let on = format!("{}.*", quote_name(schema));
        add(&names(*set, p::SCHEMA), &on, set & p::GRANT != 0);
    }
    for (schema, tables) in &x.tables {
        for (table, t) in tables {
            let mut what = names(t.all, p::TABLE);
            if !t.columns.is_empty() && what != "ALL PRIVILEGES" {
                let of = |(one, name): (u64, &str)| {
                    if t.all & one != 0 {
                        return Some(name.to_string());
                    }
                    let some = t.columns.iter().filter(|c| c.1 & one != 0);
                    let some: Vec<_> = some.map(|c| quote_name(c.0)).collect();
                    (!some.is_empty()).then(|| format!("{name} ({})", some.join(", ")))
                };
                let all = p::each(p::TABLE | p::DELETE_HISTORY).filter_map(of);
                what = all.collect::<Vec<_>>().join(", ");
            }
            let on = format!("{}.{}", quote_name(schema), quote_name(table));
            add(&what, &on, t.all & p::GRANT != 0);
        }
    }
    for kind in [
        "PROCEDURE",
        "FUNCTION",
        "LIBRARY",
        "PACKAGE BODY",
        "PACKAGE",
    ] {
        for (schema, all) in &x.routines {
            for (key, set) in all {
                let (of, name) = kind_of(key);
                if of == kind {
                    let on = format!("{kind} {}.{}", quote_name(schema), quote_name(name));
                    add(&names(*set, 0), &on, set & p::GRANT != 0);
                }
            }
        }
    }
    if maria {
        let mut first = maria_grants(&to, a, x);
        first.append(&mut out);
        return first;
    }
    for admin in [false, true] {
        let some: Vec<_> = x.roles.iter().filter(|r| *r.1 == admin).collect();
        if !some.is_empty() {
            let option = if admin { " WITH ADMIN OPTION" } else { "" };
            let roles = joined(some.into_iter().map(|r| r.0));
            out.push(format!("GRANT {roles} TO {}{option}", quoted(n)));
        }
    }
    out
}

/// The kind and the name of a routine in a key of `Account::routines`.
fn kind_of(key: &str) -> (&str, &str) {
    let at = match key.starts_with("PACKAGE BODY ") {
        true => "PACKAGE BODY".len(),
        false => key.find(' ').unwrap_or(0),
    };
    (&key[..at], key[at..].trim_start())
}

/// The first lines of SHOW GRANTS in MariaDB: the roles, and in one line all that is global.
fn maria_grants(to: &str, a: &Account, x: &Account) -> Vec<String> {
    let mut out = vec![];
    for (r, admin) in &x.roles {
        let option = if *admin { " WITH ADMIN OPTION" } else { "" };
        out.push(format!("GRANT {} TO {to}{option}", quote_name(&r.user)));
    }
    let other = p::GRANT | p::CREATE_ROLE | p::DROP_ROLE; // it does not have these
    let have = x.global & !other;
    let what = if have == p::GLOBAL & !other {
        "ALL PRIVILEGES".into()
    } else {
        let set = have & !p::REPLICATION_CLIENT;
        let mut list: Vec<&str> = p::each(set).map(|p| p.1).collect();
        let mut seen = BTreeSet::new();
        for (name, set, dynamic) in MARIA {
            let given = x.dynamic.contains_key(dynamic) || set & have & p::REPLICATION_CLIENT != 0;
            if given && seen.insert(dynamic) {
                list.push(name);
            }
        }
        match list.is_empty() {
            true => "USAGE".into(),
            false => list.join(", "),
        }
    };
    let mut text = format!("GRANT {what} ON *.* TO {to}{}", maria_identified(a));
    if a.tls {
        text += " REQUIRE SSL";
    }
    if x.global & p::GRANT != 0 {
        text += " WITH GRANT OPTION";
    }
    out.push(text);
    out
}

fn yes(b: bool) -> &'static str {
    if b { "YES" } else { "NO" }
}

fn y(b: bool) -> &'static str {
    if b { "Y" } else { "N" }
}

/// The names of privileges as columns of `mysql.user` and `mysql.db`.
const COLUMNS: [(u64, &str); 29] = [
    (p::SELECT, "Select"),
    (p::INSERT, "Insert"),
    (p::UPDATE, "Update"),
    (p::DELETE, "Delete"),
    (p::CREATE, "Create"),
    (p::DROP, "Drop"),
    (p::RELOAD, "Reload"),
    (p::SHUTDOWN, "Shutdown"),
    (p::PROCESS, "Process"),
    (p::FILE, "File"),
    (p::GRANT, "Grant"),
    (p::REFERENCES, "References"),
    (p::INDEX, "Index"),
    (p::ALTER, "Alter"),
    (p::SHOW_DATABASES, "Show_db"),
    (p::SUPER, "Super"),
    (p::CREATE_TEMPORARY, "Create_tmp_table"),
    (p::LOCK_TABLES, "Lock_tables"),
    (p::EXECUTE, "Execute"),
    (p::REPLICATION_SLAVE, "Repl_slave"),
    (p::REPLICATION_CLIENT, "Repl_client"),
    (p::CREATE_VIEW, "Create_view"),
    (p::SHOW_VIEW, "Show_view"),
    (p::CREATE_ROUTINE, "Create_routine"),
    (p::ALTER_ROUTINE, "Alter_routine"),
    (p::CREATE_USER, "Create_user"),
    (p::EVENT, "Event"),
    (p::TRIGGER, "Trigger"),
    (p::CREATE_TABLESPACE, "Create_tablespace"),
];

fn flag_names(of: u64) -> String {
    let some = COLUMNS.iter().filter(|c| of & c.0 != 0);
    let some: Vec<_> = some.map(|c| format!("{}_priv", c.1)).collect();
    some.join(" ")
}

fn flags(have: u64, of: u64) -> impl Iterator<Item = Cell> {
    let some = COLUMNS.iter().filter(move |c| of & c.0 != 0);
    some.map(move |c| y(have & c.0 != 0).into())
}

/// Privileges as in the SET columns of MySQL's tables.
fn set_text(set: u64) -> String {
    let word = |w: &str| format!("{}{}", &w[..1], w[1..].to_lowercase());
    let of = |(one, name): (u64, &str)| match one {
        p::GRANT => "Grant".to_string(),
        _ => name.split(' ').map(word).collect::<Vec<_>>().join(" "),
    };
    p::each(set).map(of).collect::<Vec<_>>().join(",")
}

fn time(m: Moment) -> Cell {
    Cell::Value(datetime::from_micros(m.0, 0).to_owned())
}

/// The names of the tables of `mysql` about accounts.
pub const TABLES: [&str; 8] = [
    "user",
    "db",
    "tables_priv",
    "columns_priv",
    "procs_priv",
    "global_grants",
    "role_edges",
    "default_roles",
];

/// A table of `mysql` about accounts, which can only be read.
pub fn table(vars: &Vars, c: &Catalog, name: &str) -> Option<Listing> {
    let maria = vars.modes.is_maria();
    let all = c.accounts.iter();
    let mut rows = vec![];
    let names: String = match name {
        "user" => {
            let of = p::GLOBAL | p::GRANT;
            for (n, a) in all {
                let mut r = row![&n.host[..], &n.user[..]];
                r.extend(flags(a.global, of));
                let hash = || String::from_utf8_lossy(&a.hash.0).into_owned();
                let more = match a.comment.is_empty() {
                    true => None,
                    false => Some(format!("{{\"metadata\": {}}}", a.comment)),
                };
                let none = || Cell::Null;
                r.extend(row![if a.tls { "ANY" } else { "" }, "", "", ""]);
                r.extend(row![0_u32, 0_u32, 0_u32]);
                r.push(Cell::Number(a.limits.connections));
                r.extend(row![&a.plugin[..], hash(), y(a.expired)]);
                r.push(time(a.changed));
                r.push(a.lifetime.map_or(Cell::Null, Cell::Number));
                r.extend(row![
                    y(a.locked),
                    y(a.global & p::CREATE_ROLE != 0),
                    y(a.global & p::DROP_ROLE != 0)
                ]);
                r.extend([none(), none(), none(), more.into()]);
                if maria {
                    let roles: Vec<_> = a.default_roles.iter().map(|r| &r.user[..]).collect();
                    r.extend(row![hash(), y(a.is_role()), roles.join(","), "0.000000"]);
                }
                rows.push(r);
            }
            let more = match maria {
                true => " Password is_role default_role max_statement_time",
                false => "",
            };
            format!(
                "Host User {} ssl_type ssl_cipher x509_issuer x509_subject max_questions# \
                 max_updates# max_connections# max_user_connections# plugin \
                 authentication_string password_expired password_last_changed@ \
                 password_lifetime# account_locked Create_role_priv Drop_role_priv \
                 Password_reuse_history# Password_reuse_time# Password_require_current \
                 User_attributes{more}",
                flag_names(of)
            )
        }
        "db" => {
            let of = p::SCHEMA | p::GRANT;
            for (n, a) in all {
                for (schema, set) in &a.schemas {
                    let mut r = row![&n.host[..], &schema[..], &n.user[..]];
                    r.extend(flags(*set, of));
                    rows.push(r);
                }
            }
            format!("Host Db User {}", flag_names(of))
        }
        "tables_priv" => {
            for (n, a, schema, table, t) in on_tables(all) {
                let some = t.columns.values().fold(0, |all, p| all | p);
                let mut r = row![&n.host[..], schema, &n.user[..], table, ""];
                r.push(time(a.changed));
                r.extend(row![set_text(t.all), set_text(some)]);
                rows.push(r);
            }
            "Host Db User Table_name Grantor Timestamp@ Table_priv Column_priv".into()
        }
        "columns_priv" => {
            for (n, a, schema, table, t) in on_tables(all) {
                for (c, set) in &t.columns {
                    let mut r = row![&n.host[..], schema, &n.user[..], table, &c[..]];
                    r.extend([time(a.changed), set_text(*set).into()]);
                    rows.push(r);
                }
            }
            "Host Db User Table_name Column_name Timestamp@ Column_priv".into()
        }
        "procs_priv" => {
            for (n, a) in all {
                for (schema, routines) in &a.routines {
                    for (key, set) in routines {
                        let (kind, name) = kind_of(key);
                        let mut r = row![&n.host[..], &schema[..], &n.user[..], name, kind, ""];
                        r.extend([set_text(*set).into(), time(a.changed)]);
                        rows.push(r);
                    }
                }
            }
            "Host Db User Routine_name Routine_type Grantor Proc_priv Timestamp@".into()
        }
        "global_grants" => {
            for (n, a) in all {
                for (d, option) in &a.dynamic {
                    rows.push(row![&n.user[..], &n.host[..], &d[..], y(*option)]);
                }
            }
            "USER HOST PRIV WITH_GRANT_OPTION".into()
        }
        "role_edges" => {
            for (n, a) in all {
                for (r, admin) in &a.roles {
                    rows.push(row![
                        &r.host[..],
                        &r.user[..],
                        &n.host[..],
                        &n.user[..],
                        y(*admin)
                    ]);
                }
            }
            "FROM_HOST FROM_USER TO_HOST TO_USER WITH_ADMIN_OPTION".into()
        }
        "default_roles" => {
            for (n, a) in all {
                for r in &a.default_roles {
                    rows.push(row![&n.host[..], &n.user[..], &r.host[..], &r.user[..]]);
                }
            }
            "HOST USER DEFAULT_ROLE_HOST DEFAULT_ROLE_USER".into()
        }
        _ => return None,
    };
    Some(Listing::new(&names, rows))
}

type OnTable<'a> = (
    &'a AccountName,
    &'a Account,
    &'a str,
    &'a str,
    &'a fundb_store::catalog::TableGrant,
);

/// The privileges for single tables.
fn on_tables<'a>(
    all: impl Iterator<Item = (&'a AccountName, &'a Arc<Account>)>,
) -> impl Iterator<Item = OnTable<'a>> {
    all.flat_map(|(n, a)| {
        a.tables.iter().flat_map(move |(schema, tables)| {
            let of = move |(table, t)| (n, &**a, &schema[..], String::as_str(table), t);
            tables.iter().map(of)
        })
    })
}

/// A row for each privilege of a set.
fn each(set: u64, before: impl Fn() -> Vec<Cell>, rows: &mut Vec<Vec<Cell>>) {
    let option = yes(set & p::GRANT != 0);
    let names: Vec<_> = match set & !p::GRANT {
        0 => vec!["USAGE"],
        set => p::each(set).map(|p| p.1).collect(),
    };
    for name in names {
        let mut r = before();
        r.extend(row![name, option]);
        rows.push(r);
    }
}

/// The accounts about which the session may know: all, or only its own.
fn known(vars: &Vars, c: &Catalog) -> BTreeMap<AccountName, Arc<Account>> {
    let r = vars.access.rights();
    let every = r.on_schema("mysql") & p::SELECT != 0;
    let all = c.accounts.iter().filter(|(n, _)| every || **n == r.name);
    all.map(|(n, a)| (n.clone(), a.clone())).collect()
}

pub fn user_privileges(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for (n, a) in known(vars, c) {
        each(a.global, || row![n.quoted(), "def"], &mut rows);
        for (d, option) in &a.dynamic {
            rows.push(row![n.quoted(), "def", &d[..], yes(*option)]);
        }
    }
    let names = "GRANTEE TABLE_CATALOG PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn schema_privileges(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for (n, a) in known(vars, c) {
        for (schema, set) in &a.schemas {
            each(*set, || row![n.quoted(), "def", &schema[..]], &mut rows);
        }
    }
    let names = "GRANTEE TABLE_CATALOG TABLE_SCHEMA PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn table_privileges(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let (all, mut rows) = (known(vars, c), vec![]);
    for (n, _, schema, table, t) in on_tables(all.iter()).filter(|t| t.4.all != 0) {
        each(t.all, || row![n.quoted(), "def", schema, table], &mut rows);
    }
    let names = "GRANTEE TABLE_CATALOG TABLE_SCHEMA TABLE_NAME PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn column_privileges(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let (all, mut rows) = (known(vars, c), vec![]);
    for (n, _, schema, table, t) in on_tables(all.iter()) {
        for (column, set) in &t.columns {
            let before = || row![n.quoted(), "def", schema, table, &column[..]];
            each(set | t.all & p::GRANT, before, &mut rows);
        }
    }
    let names = "GRANTEE TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME PRIVILEGE_TYPE \
        IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn user_attributes(vars: &Vars, c: &Catalog) -> Result<Listing> {
    let all = known(vars, c);
    let of = |(n, a): (&AccountName, &Arc<Account>)| {
        let text = Some(&a.comment[..]).filter(|t| !t.is_empty());
        row![&n.user[..], &n.host[..], text]
    };
    let names = "USER HOST ATTRIBUTE";
    Ok(Listing::new(names, all.iter().map(of).collect()))
}

pub fn enabled_roles(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let r = vars.access.rights();
    let (own, active) = (r.own(), r.parts.iter().skip(1));
    if vars.modes.is_maria() {
        let mut rows: Vec<_> = active.map(|r| row![&r.0.user[..]]).collect();
        if rows.is_empty() {
            rows.push(vec![Cell::Null]);
        }
        return Ok(Listing::new("ROLE_NAME", rows));
    }
    let mut rows = vec![];
    for (n, _) in active {
        if let Some(a) = own.filter(|a| a.roles.contains_key(n)) {
            let usual = a.default_roles.contains(n);
            rows.push(row![&n.user[..], &n.host[..], yes(usual), "NO"]);
        }
    }
    Ok(Listing::new(
        "ROLE_NAME ROLE_HOST IS_DEFAULT IS_MANDATORY",
        rows,
    ))
}

/// The roles that the account has, also through others, or only those that it may pass on.
fn held_roles(vars: &Vars, all: &Accounts, passed: bool) -> Listing {
    let maria = vars.modes.is_maria();
    let mut rows = vec![];
    if let Some((name, own)) = vars.access.rights().parts.first() {
        let mut from: Vec<Part> = vec![(name.clone(), own.clone())];
        from.extend(roles_within(all, own.roles.keys()));
        for (i, (n, a)) in from.iter().enumerate() {
            for (r, admin) in a.roles.iter().filter(|r| !passed || *r.1) {
                let usual = yes(own.default_roles.contains(r));
                rows.push(match (maria, i) {
                    (true, 0) => row![n.to_string(), &r.user[..], yes(*admin), usual],
                    (true, _) => row![&n.user[..], &r.user[..], yes(*admin), None::<&str>],
                    _ => row![
                        &name.user[..],
                        &name.host[..],
                        &n.user[..],
                        &n.host[..],
                        &r.user[..],
                        &r.host[..],
                        yes(*admin),
                        usual,
                        "NO"
                    ],
                });
            }
        }
    }
    let names = match maria {
        true => "GRANTEE ROLE_NAME IS_GRANTABLE IS_DEFAULT",
        false => {
            "USER HOST GRANTEE GRANTEE_HOST ROLE_NAME ROLE_HOST IS_GRANTABLE IS_DEFAULT \
             IS_MANDATORY"
        }
    };
    Listing::new(names, rows)
}

pub fn applicable_roles(vars: &Vars, c: &Catalog) -> Result<Listing> {
    Ok(held_roles(vars, &c.accounts, false))
}

pub fn administrable_roles(vars: &Vars, c: &Catalog) -> Result<Listing> {
    Ok(held_roles(vars, &c.accounts, true))
}

/// The active roles.
fn active(vars: &Vars) -> impl Iterator<Item = (&AccountName, &Arc<Account>)> {
    let parts = &vars.access.rights().parts;
    parts.iter().skip(1).map(|p| (&p.0, &p.1))
}

/// Who has granted something is not known.
fn by_nobody(n: &AccountName) -> Vec<Cell> {
    row![None::<&str>, None::<&str>, &n.user[..], &n.host[..], "def"]
}

fn option(set: u64) -> &'static str {
    yes(set & p::GRANT != 0)
}

pub fn role_table_grants(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for (n, _, schema, table, t) in on_tables(active(vars)).filter(|t| t.4.all != 0) {
        let mut r = by_nobody(n);
        r.extend(row![schema, table, set_text(t.all), option(t.all)]);
        rows.push(r);
    }
    let names = "GRANTOR GRANTOR_HOST GRANTEE GRANTEE_HOST TABLE_CATALOG TABLE_SCHEMA TABLE_NAME \
        PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn role_column_grants(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for (n, _, schema, table, t) in on_tables(active(vars)) {
        for (c, set) in &t.columns {
            let mut r = by_nobody(n);
            r.extend(row![schema, table, &c[..], set_text(*set), option(t.all)]);
            rows.push(r);
        }
    }
    let names = "GRANTOR GRANTOR_HOST GRANTEE GRANTEE_HOST TABLE_CATALOG TABLE_SCHEMA TABLE_NAME \
        COLUMN_NAME PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}

pub fn role_routine_grants(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let mut rows = vec![];
    for (n, a) in active(vars) {
        for (schema, all) in &a.routines {
            for (key, set) in all {
                let name = kind_of(key).1;
                let mut r = by_nobody(n);
                r.extend(row![&schema[..], name, "def", &schema[..], name]);
                r.extend(row![set_text(*set), option(*set)]);
                rows.push(r);
            }
        }
    }
    let names = "GRANTOR GRANTOR_HOST GRANTEE GRANTEE_HOST SPECIFIC_CATALOG SPECIFIC_SCHEMA \
        SPECIFIC_NAME ROUTINE_CATALOG ROUTINE_SCHEMA ROUTINE_NAME PRIVILEGE_TYPE IS_GRANTABLE";
    Ok(Listing::new(names, rows))
}
