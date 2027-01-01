//! Connects sessions with the protocol.

use crate::login::{Logins, hosts, is_expired};
use fundb_mysql::answer::Answer;
use fundb_mysql::error::sent;
use fundb_mysql::session::{self, Server, Session};
use fundb_mysql::stats::Counter;
use fundb_mysql::variables::SECURE;
use fundb_store::catalog::{self as store, AccountName};
use fundb_store::{OwnedValue, Value};
use fundb_wire::protocol::{capability, typ};
use fundb_wire::{
    Account, Columns, Digest, Error, Handler, Link, Login, Params, Plugin, Prepared, Query, Reply,
    SqlError,
};
use std::borrow::Cow;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;

/// A connection.
pub struct Connection {
    pub server: Arc<Server>,
    pub logins: Arc<Logins>,
    pub link: Arc<Link>,
    pub id: u32,
    /// Of whoever logs in.
    account: Option<(AccountName, Arc<store::Account>)>,
    session: Option<Session>,
    /// The values of the last prepared statement, to use their memory again.
    values: Vec<OwnedValue>,
}

fn told(e: fundb_engine::Error) -> Error {
    Error::Sql(sent(&e))
}

/// Parameters as the session wants them.
fn taken(params: &Params, out: &mut Vec<OwnedValue>) {
    out.clear();
    for (i, v) in params.values.iter().enumerate() {
        // A client whose values are all NULL may send no types.
        let blob = params.types.get(i).is_some_and(|t| {
            matches!(
                t.typ,
                typ::TINY_BLOB | typ::MEDIUM_BLOB | typ::LONG_BLOB | typ::BLOB
            )
        });
        out.push(match v.kind {
            fundb_store::Kind::String if blob => Value::bytes(v.s).to_owned(),
            _ => v.to_owned(),
        });
    }
}

impl Connection {
    pub fn new(server: Arc<Server>, logins: Arc<Logins>, link: Arc<Link>, id: u32) -> Connection {
        Connection {
            server,
            logins,
            link,
            id,
            account: None,
            session: None,
            values: vec![],
        }
    }

    /// An error that refuses a client.
    fn refused(&self, code: u16, text: impl Into<Cow<'static, str>>) -> SqlError {
        self.server.stats.failed(code);
        SqlError::new(code, text)
    }

    fn session(&mut self) -> Result<&mut Session, Error> {
        let none = || Error::sql(1045, "Nobody has signed in");
        self.session.as_mut().ok_or_else(none)
    }
}

/// Runs something for a client, and stops it if the client goes away. It is pinned by the caller,
/// as a future that is given away takes its place twice.
async fn while_there<T>(
    link: &Link,
    stop: &fundb_store::Stop,
    mut work: Pin<&mut impl Future<Output = T>>,
) -> T {
    tokio::select! {
        biased;
        done = &mut work => return done,
        _ = link.gone() => {}
    }
    stop.stop();
    work.await
}

impl Handler for Connection {
    type Statement = session::Prepared;

    fn status(&self) -> u16 {
        match &self.session {
            Some(s) => s.status(),
            None => self.server.status(),
        }
    }

    async fn account(&mut self, login: &Login<'_>) -> Result<Account, Error> {
        if !login.is_secure() && self.server.globals.is_on(SECURE) {
            let text = "Connections using insecure transport are prohibited while \
                --require_secure_transport=ON.";
            return Err(self.refused(3159, text).into());
        }
        let c = self.server.db.catalog().await;
        let c = c.map_err(|e| told(e.into()))?;
        let (_, hosts) = hosts(&self.link);
        let hosts: Vec<_> = hosts.iter().map(|h| &h[..]).collect();
        let user = String::from_utf8_lossy(login.user);
        let found = c.accounts.login(&user, &hosts);
        self.account = found.map(|(n, a)| (n.clone(), a.clone()));
        let usual = || {
            self.server
                .usual_plugin(self.server.globals.compat().is_maria())
        };
        let Some((name, a)) = &self.account else {
            return Ok(Account {
                exists: false,
                plugin: usual(),
                stored: vec![],
                older: vec![],
                digest: None,
            });
        };
        Ok(Account {
            exists: true,
            plugin: Plugin::from_name(&a.plugin).unwrap_or_else(usual),
            stored: a.hash.0.clone(),
            older: a.retained.0.clone(),
            digest: self.logins.digest(name, &a.hash.0),
        })
    }

    fn denied(&mut self, login: &Login<'_>, using: bool) -> SqlError {
        let user = String::from_utf8_lossy(login.user);
        let using = if using { "YES" } else { "NO" };
        let host = hosts(&self.link).0;
        let text = format!("Access denied for user '{user}'@'{host}' (using password: {using})");
        self.refused(1045, text)
    }

    async fn sign_in(&mut self, login: &Login<'_>, digest: Option<Digest>) -> Result<(), Error> {
        let c = self.server.db.catalog().await;
        let c = c.map_err(|e| told(e.into()))?;
        let Some((name, a)) = self.account.take() else {
            return Err(self.denied(login, true).into());
        };
        if a.tls && login.tls.is_none() {
            return Err(self.denied(login, !a.hash.0.is_empty()).into());
        }
        if let Some(d) = digest {
            self.logins.keep(&name, d, &c.accounts);
        }
        self.session = None;
        let user = String::from_utf8_lossy(login.user);
        let link = self.link.clone();
        let end = Arc::new(move || link.hang_up(None));
        self.server.refresh().await.map_err(told)?;
        let host = hosts(&self.link).0;
        if a.locked && self.server.globals.compat().is_maria() {
            let text = "Access denied, this account is locked";
            return Err(self.refused(4151, text).into());
        }
        if a.locked {
            let text = format!("Access denied for user '{user}'@'{host}'. Account is locked.");
            return Err(self.refused(3118, text).into());
        }
        let expired = is_expired(&a);
        if expired && login.capabilities & capability::CAN_HANDLE_EXPIRED_PASSWORDS == 0 {
            let text = "Your password has expired. To log in you must change it using a client \
                that supports expired passwords.";
            return Err(self.refused(1862, text).into());
        }
        let mut address = host.clone();
        if let Some(a) = self.link.from() {
            address += &format!(":{}", a.port());
        }
        let session = Session::at(&self.server, self.id as u64, &user, &host, address, end);
        let mut session = session.map_err(told)?;
        session.take_place(&name, &a.limits).map_err(|e| {
            let e = told(e);
            if let Error::Sql(e) = &e {
                self.server.stats.failed(e.code);
            }
            e
        })?;
        session.sign_in(name, &c, expired);
        session.vars.cipher = login.tls.map(|(v, c)| (c.into(), v.into()));
        if !login.database.is_empty() {
            let name = String::from_utf8_lossy(login.database);
            session.use_database(&name).await.map_err(told)?;
        }
        self.session = Some(session);
        Ok(())
    }

    async fn query(&mut self, query: Query<'_>, reply: &mut Reply<'_>) -> Result<(), Error> {
        let several = reply.capabilities() & capability::MULTI_STATEMENTS != 0;
        let link = self.link.clone();
        let session = self.session()?;
        let stop = session.stop.clone();
        let answer = Answer::Client(reply);
        while_there(
            &link,
            &stop,
            pin!(session.query(query.text, several, answer)),
        )
        .await
        .map_err(told)
    }

    async fn prepare(&mut self, text: &[u8]) -> Result<Prepared<session::Prepared>, Error> {
        let session = self.session()?;
        session.vars.own.count(Counter::Com_stmt_prepare);
        let mut statement = session.prepare(text).await.map_err(told)?;
        Ok(Prepared {
            params: statement.fields(),
            columns: statement.columns.take().unwrap_or_else(|| Columns::new([])),
            warnings: 0,
            statement,
        })
    }

    async fn execute(
        &mut self,
        statement: &mut session::Prepared,
        params: Params<'_>,
        reply: &mut Reply<'_>,
    ) -> Result<(), Error> {
        let mut values = std::mem::take(&mut self.values);
        taken(&params, &mut values);
        let link = self.link.clone();
        let session = self.session()?;
        let stop = session.stop.clone();
        let answer = Answer::Client(reply);
        let done = while_there(
            &link,
            &stop,
            pin!(session.execute(statement, &mut values, answer)),
        )
        .await;
        values.clear();
        self.values = values;
        done.map_err(told)
    }

    async fn use_database(&mut self, name: &[u8], _: &mut Reply<'_>) -> Result<(), Error> {
        let name = String::from_utf8_lossy(name);
        self.session()?.use_database(&name).await.map_err(told)
    }

    fn rests(&mut self, received: u64, sent: u64) {
        if let Some(s) = &mut self.session {
            s.vars.own.traffic(received, sent);
        }
    }

    async fn reset(&mut self) -> Result<(), Error> {
        self.session()?.reset().await.map_err(told)
    }

    fn statistics(&mut self) -> String {
        let s = &self.server.stats;
        let of = |name| {
            let all = s.counters();
            all.iter().find(|c| c.0 == name).map_or(0, |c| c.1)
        };
        let (time, asked, slow) = (s.uptime().as_secs(), of("Questions"), of("Slow_queries"));
        format!(
            "Uptime: {time}  Threads: {}  Questions: {asked}  Slow queries: {slow}  Queries per \
             second avg: {:.3}",
            s.connections(),
            asked as f64 / time.max(1) as f64
        )
    }
}
