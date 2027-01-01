//! Reads statements about accounts. MySQL and MariaDB have more forms of them than the parser of
//! all other statements knows.

use super::DYNAMIC;
use crate::error::{error, unsupported};
use crate::tenants;
use fundb_engine::{Error, Result};
use fundb_store::accounts::privilege as p;
use fundb_store::catalog::{AccountName, Compat, TenantLimits};
use fundb_wire::Plugin;
use std::borrow::Cow;

/// What the meaning of a statement depends on.
#[derive(Clone)]
pub struct Surroundings {
    /// What CURRENT_USER() and USER() stand for.
    pub acting: AccountName,
    pub login: AccountName,
    pub schema: Option<String>,
    pub compat: Compat,
    pub ansi_quotes: bool,
    pub no_escapes: bool,
}

/// An account that a statement names, and whether it is that of whoever runs it.
#[derive(Debug)]
pub struct Who {
    pub name: AccountName,
    pub own: bool,
}

/// What follows IDENTIFIED.
#[derive(Debug, Default)]
pub struct Identified {
    pub given: bool,
    pub plugin: Option<Plugin>,
    pub secret: Option<Secret>,
    /// RETAIN CURRENT PASSWORD.
    pub retain: bool,
    /// DISCARD OLD PASSWORD.
    pub discard: bool,
}

pub enum Secret {
    Password(Vec<u8>),
    Hash(Vec<u8>),
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("<secret>")
    }
}

#[derive(Debug)]
pub struct User {
    pub who: Who,
    pub identified: Identified,
}

/// What follows the names in CREATE USER and ALTER USER.
#[derive(Debug, Default)]
pub struct Settings {
    pub roles: Option<Vec<AccountName>>,
    pub tls: Option<bool>,
    pub locked: Option<bool>,
    pub expired: bool,
    /// The new lifetime of the password, if there is one.
    pub lifetime: Option<Option<i64>>,
    pub attribute: Option<String>,
    pub limits: Vec<(Limit, i64)>,
}

#[derive(Clone, Copy, Debug)]
pub enum Limit {
    Connections,
    Storage,
    Units,
    BurstUnits,
    BurstSeconds,
}

impl Limit {
    pub fn set(self, l: &mut TenantLimits, n: i64) {
        *match self {
            Limit::Connections => &mut l.connections,
            Limit::Storage => &mut l.storage,
            Limit::Units => &mut l.units,
            Limit::BurstUnits => &mut l.burst_units,
            Limit::BurstSeconds => &mut l.burst_seconds,
        } = n;
    }
}

impl Settings {
    pub fn is_empty(&self) -> bool {
        self.roles.is_none()
            && self.tls.is_none()
            && self.locked.is_none()
            && !self.expired
            && self.lifetime.is_none()
            && self.attribute.is_none()
            && self.limits.is_empty()
    }
}

/// What GRANT and REVOKE are about.
#[derive(Clone, Debug, Default)]
pub struct Grant {
    pub all: bool,
    pub set: u64,
    pub columns: Vec<(u64, String)>,
    pub dynamic: Vec<String>,
    pub on: On,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum On {
    /// Without ON: everything.
    #[default]
    Nothing,
    Global,
    Schema(String),
    Table(String, String),
    Routine {
        kind: &'static str,
        schema: String,
        name: String,
    },
}

/// The roles of SET ROLE and the like.
#[derive(Debug)]
pub enum Roles {
    None,
    Default,
    All { except: Vec<AccountName> },
    These(Vec<AccountName>),
}

#[derive(Debug)]
pub enum Statement {
    Create {
        /// OR REPLACE.
        replace: bool,
        quiet: bool,
        users: Vec<User>,
        settings: Settings,
    },
    CreateRole {
        replace: bool,
        quiet: bool,
        names: Vec<AccountName>,
        admins: Vec<AccountName>,
    },
    Alter {
        quiet: bool,
        users: Vec<User>,
        settings: Settings,
    },
    Drop {
        quiet: bool,
        names: Vec<AccountName>,
        roles: bool,
    },
    Rename(Vec<(AccountName, AccountName)>),
    Grant {
        what: Grant,
        to: Vec<User>,
        settings: Settings,
        option: bool,
    },
    GrantRoles {
        roles: Vec<AccountName>,
        to: Vec<AccountName>,
        admin: bool,
    },
    Revoke {
        quiet: bool,
        what: Grant,
        from: Vec<AccountName>,
        lenient: bool,
    },
    RevokeRoles {
        roles: Vec<AccountName>,
        from: Vec<AccountName>,
        lenient: bool,
    },
    SetPassword {
        who: Who,
        identified: Identified,
    },
    SetRole(Roles),
    SetDefaultRole {
        roles: Roles,
        to: Vec<AccountName>,
    },
    Grants {
        of: Who,
        using: Option<Vec<AccountName>>,
    },
    CreateText(AccountName),
    Privileges,
    Tenant(tenants::Statement),
    Tenants,
}

/// The privileges that only MariaDB has or calls so, in the order of SHOW GRANTS. Those with the
/// same meaning are stored as in MySQL.
pub const MARIA: [(&str, u64, &str); 15] = [
    ("BINLOG MONITOR", p::REPLICATION_CLIENT, ""),
    ("DELETE HISTORY", 0, "DELETE_HISTORY"),
    ("SET USER", 0, "SET_ANY_DEFINER"),
    ("FEDERATED ADMIN", 0, "FEDERATED_ADMIN"),
    ("CONNECTION ADMIN", 0, "CONNECTION_ADMIN"),
    ("READ_ONLY ADMIN", 0, "READ_ONLY_ADMIN"),
    ("REPLICATION SLAVE ADMIN", 0, "REPLICATION_SLAVE_ADMIN"),
    ("REPLICATION MASTER ADMIN", 0, "REPLICATION_MASTER_ADMIN"),
    ("BINLOG ADMIN", 0, "BINLOG_ADMIN"),
    ("BINLOG REPLAY", 0, "REPLICATION_APPLIER"),
    ("SLAVE MONITOR", 0, "SLAVE_MONITOR"),
    ("SHOW CREATE ROUTINE", 0, "SHOW_ROUTINE"),
    // Other names of some of them.
    ("REPLICA MONITOR", 0, "SLAVE_MONITOR"),
    ("REPLICATION REPLICA ADMIN", 0, "REPLICATION_SLAVE_ADMIN"),
    ("REPLICATION REPLICA", p::REPLICATION_SLAVE, ""),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    End,
    Word,
    /// A name in backticks.
    Name,
    Text,
    Sign,
}

#[derive(Debug)]
struct Token<'t> {
    kind: Kind,
    from: usize,
    to: usize,
    text: Cow<'t, [u8]>,
}

impl Token<'_> {
    fn is(&self, word: &str) -> bool {
        matches!(self.kind, Kind::Word | Kind::Sign)
            && self.text.eq_ignore_ascii_case(word.as_bytes())
    }

    fn string(&self) -> String {
        String::from_utf8_lossy(&self.text).into_owned()
    }
}

pub struct Parser<'t> {
    text: &'t [u8],
    at: usize,
    of: &'t Surroundings,
}

/// The pieces of a text with several statements.
pub fn pieces<'t>(text: &'t [u8], of: &Surroundings) -> Vec<&'t [u8]> {
    let mut p = Parser { text, at: 0, of };
    let (mut out, mut from) = (vec![], 0);
    loop {
        let t = p.next();
        if t.kind == Kind::End || t.is(";") {
            if text[from..t.from].iter().any(|b| !b.is_ascii_whitespace()) {
                out.push(&text[from..t.from]);
            }
            if t.kind == Kind::End {
                return out;
            }
            from = t.to;
        }
    }
}

/// A statement of the same kind, if a text is about accounts. It is one that every parser reads.
pub fn like(text: &[u8], of: &Surroundings) -> Option<&'static str> {
    let p = &mut Parser { text, at: 0, of };
    if p.accept("CREATE OR REPLACE") || p.accept("CREATE") {
        return match () {
            _ if p.accept("USER") => Some("CREATE USER a"),
            _ if p.accept("ROLE") => Some("CREATE ROLE a"),
            _ if p.accept("TENANT") => Some("CREATE ROLE a"),
            _ => None,
        };
    }
    for (words, same) in [
        ("ALTER USER", "ALTER USER a IDENTIFIED BY ''"),
        ("DROP USER", "DROP USER a"),
        ("DROP ROLE", "DROP ROLE a"),
        ("RENAME USER", "RENAME USER a TO b"),
        ("REVOKE", "REVOKE SELECT ON *.* FROM a"),
        ("SET PASSWORD", "SET PASSWORD = ''"),
        ("SET ROLE", "SET ROLE NONE"),
        ("SET DEFAULT ROLE", "SET DEFAULT ROLE NONE TO a"),
        ("SHOW GRANTS", "SHOW GRANTS"),
        ("SHOW TENANTS", "SHOW PRIVILEGES"),
        ("ALTER TENANT", "DROP ROLE a"),
        ("DROP TENANT", "DROP ROLE a"),
        ("SHOW CREATE USER", "SHOW CREATE USER a"),
        ("SHOW PRIVILEGES", "SHOW PRIVILEGES"),
        ("GRANT", "GRANT SELECT ON *.* TO a"),
    ] {
        if p.accept(words) {
            return Some(same);
        }
    }
    None
}

/// Reads a statement.
pub fn read(text: &[u8], of: &Surroundings) -> Result<Statement> {
    let mut p = Parser { text, at: 0, of };
    let s = p.statement()?;
    p.accept(";");
    match p.peek().kind {
        Kind::End => Ok(s),
        _ => Err(p.syntax()),
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80
}

pub(crate) fn too_long(text: &str, what: &str, most: usize) -> Error {
    let text: String = text.chars().take(70).collect();
    let text = format!("String '{text}' is too long for {what} (should be no longer than {most})");
    error(1470, text)
}

fn wrong_usage(a: &str, b: &str) -> Error {
    error(1221, format!("Incorrect usage of {a} and {b}"))
}

fn illegal_grant() -> Error {
    let text = "Illegal GRANT/REVOKE command; please consult the manual to see which privileges \
        can be used";
    error(1144, text)
}

impl<'t> Parser<'t> {
    /// Where the next token begins.
    fn skipped(&self) -> usize {
        let t = self.text;
        let mut i = self.at;
        let find = |from: usize, what: &[u8]| {
            let at = t[from..].windows(what.len()).position(|w| w == what);
            at.map_or(t.len(), |at| from + at + what.len())
        };
        loop {
            i += t[i..]
                .iter()
                .take_while(|b| b.is_ascii_whitespace() || **b == 0)
                .count();
            i = match &t[i..] {
                [b'#', ..] => find(i, b"\n"),
                [b'-', b'-', b, ..] if b.is_ascii_whitespace() => find(i, b"\n"),
                // What only MySQL, MariaDB or FunDB reads is read here, too.
                [b'/', b'*', b'!', ..] | [b'/', b'*', b'M' | b'F', b'!', ..] => {
                    i += find(i, b"!") - i;
                    i + t[i..].iter().take_while(|b| b.is_ascii_digit()).count()
                }
                [b'/', b'*', ..] => find(i + 2, b"*/"),
                [b'*', b'/', ..] => i + 2,
                _ => return i,
            };
        }
    }

    fn peek(&self) -> Token<'t> {
        let (t, from) = (self.text, self.skipped());
        let token = |kind, to, text| Token {
            kind,
            from,
            to,
            text,
        };
        let Some(&b) = t.get(from) else {
            return token(Kind::End, from, Cow::Borrowed(&[][..]));
        };
        if matches!(b, b'\'' | b'"' | b'`') {
            let (text, to) = self.quoted(from);
            let name = b == b'`' || b == b'"' && self.of.ansi_quotes;
            return token(if name { Kind::Name } else { Kind::Text }, to, text.into());
        }
        let n = t[from..].iter().take_while(|b| is_word(**b)).count();
        if n > 0 {
            return token(Kind::Word, from + n, t[from..from + n].into());
        }
        token(Kind::Sign, from + 1, t[from..from + 1].into())
    }

    /// The text in quotes that begins here, and where it ends.
    fn quoted(&self, from: usize) -> (Vec<u8>, usize) {
        let (t, quote) = (self.text, self.text[from]);
        let escapes = quote != b'`' && !self.of.no_escapes;
        let (mut out, mut i) = (vec![], from + 1);
        while i < t.len() {
            match t[i] {
                b'\\' if escapes && i + 1 < t.len() => {
                    i += 1;
                    match t[i] {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'0' => out.push(0),
                        b'Z' => out.push(26),
                        b @ (b'%' | b'_') => out.extend([b'\\', b]),
                        b => out.push(b),
                    }
                }
                b if b == quote && t.get(i + 1) == Some(&quote) => {
                    out.push(b);
                    i += 1;
                }
                b if b == quote => return (out, i + 1),
                b => out.push(b),
            }
            i += 1;
        }
        (out, i)
    }

    fn next(&mut self) -> Token<'t> {
        let t = self.peek();
        self.at = t.to;
        t
    }

    /// Goes on if these words or signs are next.
    pub(crate) fn accept(&mut self, words: &str) -> bool {
        let before = self.at;
        let all = words.split(' ').all(|w| self.next().is(w));
        if !all {
            self.at = before;
        }
        all
    }

    pub(crate) fn expect(&mut self, words: &str) -> Result<()> {
        match self.accept(words) {
            true => Ok(()),
            false => Err(self.syntax()),
        }
    }

    /// The error for what comes next.
    pub(crate) fn syntax(&self) -> Error {
        let (near, line) = self.near();
        crate::error::syntax(self.of.compat, Some((&near, line)))
    }

    /// What comes next as errors have it, and its line.
    fn near(&self) -> (String, usize) {
        let from = self.skipped();
        let line = 1 + self.text[..from].iter().filter(|b| **b == b'\n').count();
        let near: String = String::from_utf8_lossy(&self.text[from..])
            .chars()
            .take(80)
            .collect();
        (near, line)
    }

    /// A text in quotes.
    pub(crate) fn string(&mut self) -> Result<Vec<u8>> {
        match self.peek() {
            t if t.kind == Kind::Text => {
                self.at = t.to;
                Ok(t.text.into_owned())
            }
            _ => Err(self.syntax()),
        }
    }

    /// A text or a hexadecimal number.
    fn binary(&mut self) -> Result<Vec<u8>> {
        let t = self.peek();
        let digits = match &*t.text {
            [b'0', b'x' | b'X', digits @ ..] if t.kind == Kind::Word => digits,
            _ => return self.string(),
        };
        let pair = |d: &[u8]| u8::from_str_radix(std::str::from_utf8(d).ok()?, 16).ok();
        let bytes: Option<Vec<u8>> = digits.chunks(2).map(pair).collect();
        match bytes.filter(|_| digits.len().is_multiple_of(2)) {
            Some(b) => {
                self.at = t.to;
                Ok(b)
            }
            None => Err(self.syntax()),
        }
    }

    /// Whether the statement ends here.
    pub(crate) fn is_done(&self) -> bool {
        let t = self.peek();
        t.kind == Kind::End || t.is(";")
    }

    /// A word, such as a number, or a text in quotes.
    pub(crate) fn word_or_string(&mut self) -> Result<String> {
        match self.peek().kind {
            Kind::Word | Kind::Text => Ok(self.next().string()),
            _ => Err(self.syntax()),
        }
    }

    pub(crate) fn name(&mut self) -> Result<String> {
        let t = self.peek();
        if !matches!(t.kind, Kind::Word | Kind::Name) {
            return Err(self.syntax());
        }
        self.at = t.to;
        Ok(t.string())
    }

    fn number(&mut self) -> Result<i64> {
        let t = self.peek();
        let n = std::str::from_utf8(&t.text)
            .ok()
            .and_then(|t| t.parse().ok());
        match n.filter(|_| t.kind == Kind::Word) {
            Some(n) => {
                self.at = t.to;
                Ok(n)
            }
            None => Err(self.syntax()),
        }
    }

    fn list<T>(&mut self, mut one: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let mut out = vec![one(self)?];
        while self.accept(",") {
            out.push(one(self)?);
        }
        Ok(out)
    }

    fn who(&mut self) -> Result<Who> {
        let own = |name: &AccountName| Who {
            name: name.clone(),
            own: true,
        };
        if self.accept("CURRENT_USER") {
            if self.accept("(") {
                self.expect(")")?;
            }
            return Ok(own(&self.of.acting));
        }
        if self.accept("USER ( )") {
            return Ok(own(&self.of.login));
        }
        let t = self.peek();
        if !matches!(t.kind, Kind::Word | Kind::Name | Kind::Text) {
            return Err(self.syntax());
        }
        self.at = t.to;
        let mut name = AccountName {
            user: t.string(),
            host: "%".into(),
        };
        if self.text.get(self.skipped()) == Some(&b'@') {
            self.expect("@")?;
            name.host = self.host()?.to_lowercase();
        }
        if name.host.is_empty() {
            name.host = "%".into();
        }
        if name.user.chars().count() > 32 {
            return Err(too_long(&name.user, "user name", 32));
        }
        if name.host.chars().count() > 255 {
            return Err(too_long(&name.host, "host name", 255));
        }
        let own = name == self.of.login;
        Ok(Who { name, own })
    }

    fn host(&mut self) -> Result<String> {
        let of = |b: &u8| is_word(*b) || matches!(b, b'.' | b'-');
        let n = self.text[self.at..].iter().take_while(|b| of(b)).count();
        if n > 0 {
            let host = &self.text[self.at..self.at + n];
            self.at += n;
            return Ok(String::from_utf8_lossy(host).into_owned());
        }
        match self.peek() {
            t if matches!(t.kind, Kind::Name | Kind::Text) => {
                self.at = t.to;
                Ok(t.string())
            }
            _ => Err(self.syntax()),
        }
    }

    fn account(&mut self) -> Result<AccountName> {
        Ok(self.who()?.name)
    }

    fn accounts(&mut self) -> Result<Vec<AccountName>> {
        self.list(Self::account)
    }

    fn is_maria(&self) -> bool {
        self.of.compat == Compat::MariaDb
    }

    fn plugin(&mut self) -> Result<Plugin> {
        let name = match self.peek().kind {
            Kind::Text => String::from_utf8_lossy(&self.string()?).into_owned(),
            _ => self.name()?,
        };
        let known = Plugin::from_name(&name.to_lowercase());
        known.ok_or_else(|| error(1524, format!("Plugin '{name}' is not loaded")))
    }

    fn identified(&mut self) -> Result<Identified> {
        let mut out = Identified::default();
        if !self.accept("IDENTIFIED") {
            out.discard = self.accept("DISCARD OLD PASSWORD");
            return Ok(out);
        }
        out.given = true;
        if self.accept("BY PASSWORD") {
            (out.plugin, out.secret) = (Some(Plugin::Native), Some(Secret::Hash(self.string()?)));
            return Ok(out);
        }
        if self.accept("VIA") {
            out.plugin = Some(self.plugin()?);
            if self.accept("USING") || self.accept("AS") {
                out.secret = Some(self.hash_or_password()?);
            }
            if self.accept("OR") {
                return Err(unsupported("several ways to log in"));
            }
            return Ok(out);
        }
        if self.accept("WITH") {
            out.plugin = Some(self.plugin()?);
            if self.accept("AS") {
                out.secret = Some(Secret::Hash(self.binary()?));
            }
        }
        if out.secret.is_none() {
            if self.accept("BY") {
                if self.accept("RANDOM PASSWORD") {
                    return Err(unsupported("IDENTIFIED BY RANDOM PASSWORD"));
                }
                out.secret = Some(Secret::Password(self.string()?));
            } else if out.plugin.is_none() {
                return Err(self.syntax());
            }
        }
        if self.accept("REPLACE") {
            return Err(unsupported("REPLACE in ALTER USER"));
        }
        if self.accept("AND") {
            return Err(unsupported("logging in with several factors"));
        }
        out.retain = self.accept("RETAIN CURRENT PASSWORD");
        Ok(out)
    }

    /// What follows USING in MariaDB: PASSWORD('password') or a hash.
    fn hash_or_password(&mut self) -> Result<Secret> {
        if !self.accept("PASSWORD (") {
            return Ok(Secret::Hash(self.string()?));
        }
        let password = self.string()?;
        self.expect(")")?;
        Ok(Secret::Password(password))
    }

    fn users(&mut self) -> Result<Vec<User>> {
        self.list(|p| {
            Ok(User {
                who: p.who()?,
                identified: p.identified()?,
            })
        })
    }

    /// REQUIRE NONE or SSL.
    fn require(&mut self) -> Result<Option<bool>> {
        if !self.accept("REQUIRE") {
            return Ok(None);
        }
        match () {
            _ if self.accept("NONE") => Ok(Some(false)),
            _ if self.accept("SSL") => Ok(Some(true)),
            _ => Err(unsupported("this kind of REQUIRE")),
        }
    }

    fn settings(&mut self) -> Result<Settings> {
        let mut o = Settings::default();
        if self.accept("DEFAULT ROLE") {
            o.roles = Some(self.accounts()?);
        }
        o.tls = self.require()?;
        self.accept("WITH");
        loop {
            if self.limit(&mut o)? {
                continue;
            }
            if self.accept("PASSWORD EXPIRE") {
                match () {
                    _ if self.accept("NEVER") => o.lifetime = Some(Some(0)),
                    _ if self.accept("DEFAULT") => o.lifetime = Some(None),
                    _ if self.accept("INTERVAL") => {
                        let n = self.number()?;
                        self.expect("DAY")?;
                        if !(1..=65535).contains(&n) {
                            return Err(error(1525, format!("Incorrect DAY value: '{n}'")));
                        }
                        o.lifetime = Some(Some(n));
                    }
                    _ => o.expired = true,
                }
            } else if self.accept("ACCOUNT LOCK") {
                o.locked = Some(true);
            } else if self.accept("ACCOUNT UNLOCK") {
                o.locked = Some(false);
            } else if self.accept("PASSWORD HISTORY") || self.accept("PASSWORD REUSE INTERVAL") {
                if !self.accept("DEFAULT") {
                    self.none("a history of passwords")?;
                    self.accept("DAY");
                }
            } else if self.accept("PASSWORD REQUIRE CURRENT") {
                if !self.accept("DEFAULT") && !self.accept("OPTIONAL") {
                    return Err(unsupported("PASSWORD REQUIRE CURRENT"));
                }
            } else if self.accept("FAILED_LOGIN_ATTEMPTS") || self.accept("PASSWORD_LOCK_TIME") {
                self.none("locking accounts after failed logins")?;
            } else if self.accept("COMMENT") {
                let text = String::from_utf8_lossy(&self.string()?).into_owned();
                o.attribute = Some(written(&serde_json::json!({ "comment": text })));
            } else if self.accept("ATTRIBUTE") {
                let v = serde_json::from_slice(&self.string()?);
                let v = v.ok().filter(serde_json::Value::is_object);
                let bad = || error(4066, "Invalid user attribute JSON");
                o.attribute = Some(written(&v.ok_or_else(bad)?));
            } else {
                return Ok(o);
            }
        }
    }

    /// Reads a number that has to be 0.
    fn none(&mut self, what: &str) -> Result<()> {
        match self.number()? {
            0 => Ok(()),
            _ => Err(unsupported(what)),
        }
    }

    /// Reads one limit of an account. Those for an hour have to be none.
    fn limit(&mut self, o: &mut Settings) -> Result<bool> {
        for name in [
            "MAX_QUERIES_PER_HOUR",
            "MAX_UPDATES_PER_HOUR",
            "MAX_CONNECTIONS_PER_HOUR",
            "MAX_STATEMENT_TIME",
        ] {
            if self.accept(name) {
                self.none(&format!("{name} for an account"))?;
                return Ok(true);
            }
        }
        let units = 0..=1_000_000_000;
        for (name, limit, range) in [
            ("MAX_USER_CONNECTIONS", Limit::Connections, 0..=i64::MAX),
            ("REQUEST_UNITS", Limit::Units, units.clone()),
            ("BURST_REQUEST_UNITS", Limit::BurstUnits, units),
            ("BURST_SECONDS", Limit::BurstSeconds, 1..=30 * 24 * 3600),
        ] {
            if self.accept(name) {
                let n = match limit {
                    Limit::Connections => self.number()?,
                    _ => self.amount()?,
                };
                o.limits
                    .push((limit, n.clamp(*range.start(), *range.end())));
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A number, which may be a text with one of the units K, M, G and T.
    fn amount(&mut self) -> Result<i64> {
        self.accept("=");
        let t = self.next();
        let text = t.string().trim().to_uppercase();
        let unit = text.chars().last().and_then(|c| "KMGT".find(c));
        let (digits, factor) = match unit {
            Some(i) if text.len() > 1 => (&text[..text.len() - 1], 1 << (10 * (i + 1))),
            _ => (&text[..], 1i64),
        };
        let n: Option<i64> = digits.parse().ok();
        let n = n.filter(|n| *n >= 0 && *n <= (1 << 62) / factor);
        n.map(|n| n * factor)
            .ok_or_else(|| error(1210, format!("Incorrect amount '{digits}'")))
    }

    /// Reads IF NOT EXISTS, which does not go together with OR REPLACE.
    fn unless_there(&mut self, replace: bool) -> Result<bool> {
        let quiet = self.accept("IF NOT EXISTS");
        match quiet && replace {
            true => Err(wrong_usage("OR REPLACE", "IF NOT EXISTS")),
            false => Ok(quiet),
        }
    }

    fn statement(&mut self) -> Result<Statement> {
        if self.accept("SHOW TENANTS") {
            return Ok(Statement::Tenants);
        }
        for command in ["CREATE", "ALTER", "DROP"] {
            if self.accept(&format!("{command} TENANT")) {
                return Ok(Statement::Tenant(tenants::read(self, command)?));
            }
        }
        let replace = self.accept("CREATE OR REPLACE");
        if replace && !self.of.compat.is_maria() {
            return Err(self.syntax());
        }
        let creates = replace || self.accept("CREATE");
        if creates && self.accept("USER") {
            let quiet = self.unless_there(replace)?;
            let users = self.list(|p| {
                let before = p.at;
                let t = p.peek();
                let named = t.is("CURRENT_USER") || t.is("USER") && p.accept("USER (");
                if named {
                    p.at = before;
                    return Err(p.syntax());
                }
                Ok(User {
                    who: p.who()?,
                    identified: p.identified()?,
                })
            })?;
            let settings = self.settings()?;
            return Ok(Statement::Create {
                replace,
                quiet,
                users,
                settings,
            });
        }
        if creates && self.accept("ROLE") {
            let quiet = self.unless_there(replace)?;
            let names = self.accounts()?;
            let admins = match self.accept("WITH ADMIN") {
                true => self.accounts()?,
                false => vec![],
            };
            return Ok(Statement::CreateRole {
                replace,
                quiet,
                names,
                admins,
            });
        }
        if creates {
            return Err(self.syntax());
        }
        if self.accept("ALTER USER") {
            let quiet = self.accept("IF EXISTS");
            let users = self.users()?;
            if users.len() == 1 && self.accept("DEFAULT ROLE") {
                let roles = self.default_roles()?;
                let to = users.into_iter().map(|u| u.who.name).collect();
                return Ok(Statement::SetDefaultRole { roles, to });
            }
            let settings = self.settings()?;
            return Ok(Statement::Alter {
                quiet,
                users,
                settings,
            });
        }
        let roles = self.accept("DROP ROLE");
        if roles || self.accept("DROP USER") {
            return Ok(Statement::Drop {
                quiet: self.accept("IF EXISTS"),
                names: self.accounts()?,
                roles,
            });
        }
        if self.accept("RENAME USER") {
            let pairs = self.list(|p| {
                let from = p.account()?;
                p.expect("TO")?;
                Ok((from, p.account()?))
            });
            return Ok(Statement::Rename(pairs?));
        }
        if self.accept("GRANT") {
            return self.grant();
        }
        if self.accept("REVOKE") {
            return self.revoke();
        }
        if self.accept("SET PASSWORD") {
            return self.set_password();
        }
        if self.accept("SET ROLE") {
            return Ok(Statement::SetRole(self.roles()?));
        }
        if self.accept("SET DEFAULT ROLE") {
            let roles = self.default_roles()?;
            let maria = self.is_maria();
            let named = self.accept(if maria { "FOR" } else { "TO" });
            if !named && !maria {
                return Err(self.syntax());
            }
            let to = match named {
                true => self.accounts()?,
                false => vec![self.of.acting.clone()],
            };
            return Ok(Statement::SetDefaultRole { roles, to });
        }
        if self.accept("SHOW GRANTS") {
            let mut of = Who {
                name: self.of.acting.clone(),
                own: true,
            };
            let mut using = None;
            if self.accept("FOR") {
                of = self.who()?;
                if self.accept("USING") {
                    using = Some(self.accounts()?);
                }
            }
            return Ok(Statement::Grants { of, using });
        }
        if self.accept("SHOW CREATE USER") {
            let name = match self.peek().kind {
                Kind::End => self.of.acting.clone(),
                _ => self.account()?,
            };
            return Ok(Statement::CreateText(name));
        }
        if self.accept("SHOW PRIVILEGES") {
            return Ok(Statement::Privileges);
        }
        Err(self.syntax())
    }

    fn roles(&mut self) -> Result<Roles> {
        Ok(match () {
            _ if self.accept("NONE") => Roles::None,
            _ if self.accept("DEFAULT") => Roles::Default,
            _ if self.accept("ALL EXCEPT") => Roles::All {
                except: self.accounts()?,
            },
            _ if self.accept("ALL") => Roles::All { except: vec![] },
            _ => Roles::These(self.accounts()?),
        })
    }

    /// The roles that can be default ones.
    fn default_roles(&mut self) -> Result<Roles> {
        let before = self.at;
        match self.roles()? {
            Roles::All { except } if !except.is_empty() => {}
            Roles::Default => {}
            roles => return Ok(roles),
        }
        self.at = before;
        Err(self.syntax())
    }

    fn set_password(&mut self) -> Result<Statement> {
        let who = match self.accept("FOR") {
            true => self.who()?,
            false => Who {
                name: self.of.login.clone(),
                own: true,
            },
        };
        if self.accept("TO") {
            return Err(unsupported("SET PASSWORD TO RANDOM"));
        }
        self.expect("=")?;
        let mut identified = Identified {
            given: true,
            ..Identified::default()
        };
        let secret = self.hash_or_password()?;
        identified.secret = Some(match secret {
            Secret::Hash(h) if self.is_maria() => {
                if !h.is_empty() && !is_native(&h) {
                    let text = "Password hash should be a 41-digit hexadecimal number";
                    return Err(error(1372, text));
                }
                identified.plugin = Some(Plugin::Native);
                Secret::Hash(h)
            }
            Secret::Hash(h) | Secret::Password(h) => Secret::Password(h),
        });
        if self.accept("REPLACE") {
            return Err(unsupported("REPLACE in SET PASSWORD"));
        }
        identified.retain = self.accept("RETAIN CURRENT PASSWORD");
        Ok(Statement::SetPassword { who, identified })
    }

    /// Reads a list of privileges or of roles; which of them it is shows when it ends with ON.
    fn privileges(&mut self) -> Result<(Grant, Option<Vec<AccountName>>)> {
        let mut g = Grant::default();
        let (mut fixed, mut roles, mut words) = (false, vec![], vec![]);
        self.list(|p| {
            if p.accept("ALL") {
                p.accept("PRIVILEGES");
                (g.all, fixed) = (true, true);
                return Ok(());
            }
            if p.accept("USAGE") {
                fixed = true;
                return Ok(());
            }
            let maria = p.is_maria();
            for (name, set, dynamic) in MARIA {
                if maria && p.accept(name) {
                    (g.set, fixed) = (g.set | set, true);
                    let more = Some(dynamic.to_string()).filter(|d| !d.is_empty());
                    g.dynamic.extend(more);
                    return Ok(());
                }
            }
            // The longer names first: one may begin with another.
            let mut names: Vec<_> = p::each(p::GLOBAL | p::GRANT).collect();
            names.sort_by_key(|n| std::cmp::Reverse(n.1.split(' ').count()));
            for (one, name) in names {
                if !p.accept(name) {
                    continue;
                }
                fixed = true;
                if one & p::COLUMN == 0 || !p.accept("(") {
                    g.set |= one;
                    return Ok(());
                }
                let columns = p.list(Self::name)?;
                g.columns.extend(columns.into_iter().map(|c| (one, c)));
                return p.expect(")");
            }
            let t = p.peek();
            if t.is("PROXY") {
                return Err(unsupported("proxy users"));
            }
            roles.push(p.account()?);
            words.push(t.string().to_uppercase());
            Ok(())
        })?;
        // Where MariaDB sees that a privilege is none.
        let on = self.of.compat.is_maria().then(|| self.near());
        if !self.accept("ON") {
            if !fixed {
                return Ok((g, Some(roles)));
            }
            // REVOKE ALL PRIVILEGES, GRANT OPTION FROM
            let everything = g.all && g.set == p::GRANT && self.peek().is("FROM");
            return match everything {
                true => Ok((g, None)),
                false => Err(self.syntax()),
            };
        }
        for w in words {
            if w == "SET_USER_ID" && self.of.compat == Compat::MySql80 {
                let both = ["SET_ANY_DEFINER", "ALLOW_NONEXISTENT_DEFINER"];
                g.dynamic.extend(both.map(str::to_string));
            } else if DYNAMIC.contains(&&w[..]) {
                g.dynamic.push(w);
            } else {
                let near = on.as_ref().map(|(near, line)| (&near[..], *line));
                return Err(crate::error::syntax(self.of.compat, near));
            }
        }
        self.level(&mut g)?;
        Ok((g, None))
    }

    /// Reads what follows ON.
    fn level(&mut self, g: &mut Grant) -> Result<()> {
        let routine = [
            "PROCEDURE",
            "FUNCTION",
            "LIBRARY",
            "PACKAGE BODY",
            "PACKAGE",
        ];
        let before = self.at;
        let mut kind = routine.into_iter().find(|k| self.accept(k));
        let t = self.peek();
        if t.is(".") || t.is("TO") || t.is("FROM") {
            (self.at, kind) = (before, None); // it is the name of a table
        }
        let current = |p: &Self| {
            let none = || error(1046, "No database selected");
            p.of.schema.clone().ok_or_else(none)
        };
        g.on = if self.accept("* . *") {
            On::Global
        } else if self.accept("*") {
            On::Schema(current(self)?)
        } else {
            self.accept("TABLE");
            let first = self.name()?;
            let (schema, name) = if !self.accept(".") {
                (current(self)?, Some(first))
            } else if self.accept("*") {
                (first, None)
            } else {
                (first, Some(self.name()?))
            };
            match (name, kind) {
                (None, _) => On::Schema(schema),
                (Some(name), Some(kind)) => On::Routine { kind, schema, name },
                (Some(name), None) => On::Table(schema, name),
            }
        };
        if matches!(g.on, On::Schema(_) | On::Table(..)) {
            let before = g.dynamic.len();
            g.dynamic.retain(|d| d != "DELETE_HISTORY");
            if g.dynamic.len() < before {
                g.set |= p::DELETE_HISTORY;
            }
        }
        if !g.dynamic.is_empty() && g.on != On::Global {
            let names = g.dynamic.join(",");
            let text = format!("Illegal privilege level specified for {names}");
            return Err(error(3619, text));
        }
        let own = p::GRANT | p::DELETE_HISTORY;
        let (most, columns) = match g.on {
            On::Global | On::Nothing => (p::GLOBAL, false),
            On::Schema(_) => (p::SCHEMA, false),
            On::Table(..) => (p::TABLE, true),
            On::Routine { .. } => (p::ROUTINE, false),
        };
        if !g.columns.is_empty() && !columns {
            return Err(illegal_grant());
        }
        if g.set & !(most | own) != 0 {
            return Err(match g.on {
                On::Schema(_) => wrong_usage("DB GRANT", "GLOBAL PRIVILEGES"),
                _ => illegal_grant(),
            });
        }
        if g.all {
            g.set |= most;
        }
        Ok(())
    }

    fn grant(&mut self) -> Result<Statement> {
        let (what, roles) = self.privileges()?;
        self.expect("TO")?;
        if let Some(roles) = roles {
            return Ok(Statement::GrantRoles {
                roles,
                to: self.accounts()?,
                admin: self.accept("WITH ADMIN OPTION"),
            });
        }
        let mut settings = Settings::default();
        let mut option = false;
        let to = if self.is_maria() {
            // It can create users and change them.
            let to = self.users()?;
            settings.tls = self.require()?;
            if self.accept("WITH") {
                while self.limit(&mut settings)?
                    || self.accept("GRANT OPTION") && {
                        option = true;
                        true
                    }
                {}
            }
            to
        } else {
            let to = self.list(|p| {
                Ok(User {
                    who: p.who()?,
                    identified: Identified::default(),
                })
            })?;
            option = self.accept("WITH GRANT OPTION");
            if self.accept("AS") {
                return Err(unsupported("GRANT ... AS"));
            }
            to
        };
        Ok(Statement::Grant {
            what,
            to,
            settings,
            option,
        })
    }

    fn revoke(&mut self) -> Result<Statement> {
        let quiet = self.accept("IF EXISTS");
        let (what, roles) = self.privileges()?;
        self.expect("FROM")?;
        let from = self.accounts()?;
        let lenient = self.accept("IGNORE UNKNOWN USER");
        Ok(match roles {
            Some(roles) => Statement::RevokeRoles {
                roles,
                from,
                lenient,
            },
            None => Statement::Revoke {
                quiet,
                what,
                from,
                lenient,
            },
        })
    }
}

/// Whether it looks like a hash of mysql_native_password.
pub fn is_native(hash: &[u8]) -> bool {
    hash.len() == 41 && hash[0] == b'*' && hash[1..].iter().all(u8::is_ascii_hexdigit)
}

/// JSON as MySQL writes it: short names come first, and there are spaces.
pub fn written(v: &serde_json::Value) -> String {
    use serde_json::Value as Json;
    match v {
        Json::Object(all) => {
            let mut names: Vec<_> = all.iter().collect();
            names.sort_by_key(|(n, _)| (n.len(), n.as_bytes()));
            let of = |(n, v): (&String, &Json)| format!("{}: {}", Json::from(&n[..]), written(v));
            let all: Vec<_> = names.into_iter().map(of).collect();
            format!("{{{}}}", all.join(", "))
        }
        Json::Array(all) => {
            let all: Vec<_> = all.iter().map(written).collect();
            format!("[{}]", all.join(", "))
        }
        v => v.to_string(),
    }
}
