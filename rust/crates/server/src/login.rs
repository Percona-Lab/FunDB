//! Who may log in: the account of a client, and the first one of a new instance.

use fundb_mysql::accounts::rights::administrator;
use fundb_mysql::session::Server;
use fundb_store::catalog::{Account, AccountName, Base64, Moment};
use fundb_store::{Database, Failure};
use fundb_wire::{Digest, Link, Plugin, hash_password, matches_password};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// What logins have left, so that the next one with the same password is checked quickly. It is
/// kept with the hash for which it is right.
#[derive(Default)]
pub struct Logins(Mutex<HashMap<AccountName, (Vec<u8>, Digest)>>);

impl Logins {
    pub fn digest(&self, name: &AccountName, hash: &[u8]) -> Option<Digest> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (of, digest) = all.get(name)?;
        (of == hash).then(|| digest.clone())
    }

    /// `all` are the accounts that there are. What is known of others is forgotten.
    pub fn keep(&self, name: &AccountName, digest: Digest, all: &fundb_store::accounts::Accounts) {
        let Some(a) = all.get(name) else { return };
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|n, _| all.get(n).is_some());
        kept.insert(name.clone(), (a.hash.0.clone(), digest));
    }
}

/// The names of the machine of a client: that for messages, and all that accounts may have.
pub fn hosts(link: &Link) -> (String, Vec<String>) {
    let Some(from) = link.from() else {
        return ("localhost".into(), vec!["localhost".into()]);
    };
    let ip = from.ip().to_canonical();
    match ip.is_loopback() {
        true => ("localhost".into(), vec![ip.to_string(), "localhost".into()]),
        false => (ip.to_string(), vec![ip.to_string()]),
    }
}

/// Seconds since 1970, in microseconds.
fn now() -> Moment {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    Moment(now.map_or(0, |d| d.as_secs() as i64) * 1_000_000)
}

/// Whether the password has to be changed.
pub fn is_expired(a: &Account) -> bool {
    const DAY: i64 = 86_400_000_000;
    let old = |days: i64| days > 0 && now().0 - a.changed.0 > days.saturating_mul(DAY);
    a.expired || a.lifetime.is_some_and(old)
}

pub struct First<'a> {
    pub user: &'a str,
    pub password: &'a [u8],
    pub plugin: Plugin,
    /// It gets the password also if it exists.
    pub reset: bool,
}

/// Makes sure that somebody can log in: without any accounts it creates user@'%' with all
/// privileges. Returns that account, if there is one.
pub async fn prepare(server: &Server, x: First<'_>) -> Result<Option<Arc<Account>>, String> {
    let text = |e: Failure| format!("{e:?}");
    let db: &Database = &server.db;
    let name = AccountName {
        user: x.user.into(),
        host: "%".into(),
    };
    let c = db.catalog().await.map_err(text)?;
    if !x.reset && !c.accounts.is_empty() {
        let a = c.accounts.get(&name).cloned();
        let plugin = a.as_ref().and_then(|a| Plugin::from_name(&a.plugin));
        if let (Some(a), Some(plugin)) = (&a, plugin)
            && !x.password.is_empty()
            && !matches_password(plugin, &a.hash.0, x.password)
        {
            eprintln!(
                "the password in FUNDB_PASSWORD is not that of {name}; use ALTER USER or \
                 -reset-password to change that"
            );
        }
        return Ok(a);
    }
    let hash = hash_password(x.plugin, x.password).ok_or("the password is too long")?;
    let changed = db.change_accounts(|_, all| {
        if !x.reset && !all.is_empty() {
            return Ok::<_, std::convert::Infallible>(()); // another server was faster
        }
        let old = all.get(&name);
        let old = old.map_or_else(administrator, |a| Account::clone(a));
        let a = Account {
            plugin: x.plugin.name().into(),
            hash: Base64(hash.clone()),
            retained: Base64::default(),
            locked: false,
            expired: false,
            changed: now(),
            ..old
        };
        all.put(name.clone(), a);
        Ok(())
    });
    let _ = changed.await.map_err(text)?;
    let c = db.catalog().await.map_err(text)?;
    Ok(c.accounts.get(&name).cloned())
}
