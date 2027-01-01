//! The life of a connection.

use crate::auth::{self, Digest, LoginKey, Plugin, Salt};
use crate::channel::{Channel, Timeouts};
use crate::codec::Reader;
use crate::columns::Columns;
use crate::error::{Error, SqlError};
use crate::input::Input;
use crate::link::Link;
use crate::login::{self, Account, Login, Request};
use crate::params::{self, ParamType, Params, Sets};
use crate::protocol::capability::{self as cap, extended};
use crate::protocol::command;
use crate::reply::{self, Events, Held, Known, Reply};
use crate::tls::TlsConfig;
use fundb_store::{Arena, Value};
use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::sync::Arc;

/// What a server tells all its clients, and what it allows them.
#[derive(Clone)]
pub struct Config {
    /// The version in the greeting.
    pub version: String,
    /// What the server can do, see `protocol::capability`. Without `tls`, SSL is left out.
    pub capabilities: u32,
    /// What else a server like MariaDB can do, see `protocol::capability::extended`.
    pub extended: u32,
    /// The number of the collation in the greeting, of which it has one byte.
    pub collation: u8,
    /// How accounts log in unless they say something else.
    pub plugin: Plugin,
    pub tls: Option<TlsConfig>,
    pub key: Arc<LoginKey>,
    /// `max_allowed_packet`: commands must be shorter.
    pub max_packet: usize,
    /// How many bytes of parameters and of rows for cursors a connection may keep between
    /// commands.
    pub max_kept: usize,
    /// What applies until the handler changes it. `read` also limits how long a login takes.
    pub timeouts: Timeouts,
}

/// A statement to run at once.
pub struct Query<'a> {
    pub text: &'a [u8],
    /// Names and values that the client has sent along.
    pub attributes: &'a [(&'a [u8], Value<'a>)],
}

/// A prepared statement, and what the client is told about it.
pub struct Prepared<S> {
    pub statement: S,
    /// One for each parameter.
    pub params: Columns,
    /// None for statements without rows.
    pub columns: Columns,
    pub warnings: u16,
}

/// What a replica asks for.
pub struct Dump<'a> {
    pub server_id: u32,
    /// 1: end when everything was sent, do not wait for more.
    pub flags: u16,
    pub file: &'a [u8],
    pub position: u64,
    /// What the replica has, in the binary form of MySQL. None if it goes by the position.
    pub gtids: Option<&'a [u8]>,
}

/// Does what the client of one connection asks for. Errors of the kind `Error::Sql` go to the
/// client. Those of the kind `Error::Io` end the connection, as does dropping the connection's
/// future.
pub trait Handler: Send {
    /// A prepared statement. It is dropped when the client closes it.
    type Statement: Send;

    /// The state of the session, see `protocol::status`, for answers that the handler does not
    /// give itself.
    fn status(&self) -> u16;

    /// Looks up who wants to log in. An error refuses the client before it tells a password.
    fn account(&mut self, login: &Login<'_>)
    -> impl Future<Output = Result<Account, Error>> + Send;

    /// The error for a wrong password or an account that there is not. `using` tells whether
    /// there was a password.
    fn denied(&mut self, login: &Login<'_>, using: bool) -> SqlError;

    /// Begins a session for somebody who has proved who they are, in the database that they
    /// want. `digest` is to be kept with the account, for `Account::digest`.
    fn sign_in(
        &mut self,
        login: &Login<'_>,
        digest: Option<Digest>,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    /// Runs a query, which may have several statements if the client has MULTI_STATEMENTS.
    fn query(
        &mut self,
        query: Query<'_>,
        reply: &mut Reply<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    fn prepare(
        &mut self,
        text: &[u8],
    ) -> impl Future<Output = Result<Prepared<Self::Statement>, Error>> + Send;

    fn execute(
        &mut self,
        statement: &mut Self::Statement,
        params: Params<'_>,
        reply: &mut Reply<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    /// Runs a statement with each of `sets`, as clients of MariaDB ask for with
    /// COM_STMT_BULK_EXECUTE. The answer is one for all: an OK with the sums, or a result with
    /// `UNIT_RESULTS` if `Sets::each`.
    fn execute_many(
        &mut self,
        _statement: &mut Self::Statement,
        _sets: &mut Sets<'_>,
        _reply: &mut Reply<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        async { Err(not_prepared().into()) }
    }

    /// COM_INIT_DB. The answer can tell that the schema has changed.
    fn use_database(
        &mut self,
        name: &[u8],
        reply: &mut Reply<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    /// COM_RESET_CONNECTION: the session starts anew, with the same user and database.
    fn reset(&mut self) -> impl Future<Output = Result<(), Error>> + Send;

    /// COM_STATISTICS.
    fn statistics(&mut self) -> String {
        String::new()
    }

    /// COM_FIELD_LIST: the columns of a table with their defaults. Names may be like `wild`.
    fn fields(
        &mut self,
        _table: &[u8],
        _wild: &[u8],
    ) -> impl Future<Output = Result<Columns, Error>> + Send {
        async { Err(SqlError::unknown_command().into()) }
    }

    /// COM_BINLOG_DUMP and COM_BINLOG_DUMP_GTID. Afterwards the connection ends.
    fn dump(
        &mut self,
        _dump: Dump<'_>,
        _events: &mut Events<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        async { Err(SqlError::unknown_command().into()) }
    }

    /// Any other command, such as COM_REGISTER_SLAVE.
    fn other(
        &mut self,
        _command: u8,
        _data: &[u8],
        _reply: &mut Reply<'_>,
    ) -> impl Future<Output = Result<(), Error>> + Send {
        async { Err(SqlError::unknown_command().into()) }
    }

    /// Called before each command.
    fn begins(&mut self, _command: u8) {}

    /// Called before the client is waited for, with how many bytes came and went.
    fn rests(&mut self, _received: u64, _sent: u64) {}
}

/// A statement as the protocol needs it.
struct Statement<S> {
    inner: S,
    params: usize,
    /// Of the parameters as they were sent last.
    types: Vec<ParamType>,
    /// Parameters that came in pieces for the next execution.
    long: Vec<Option<Vec<u8>>>,
    /// Too many of them came. The next executions fail until the statement is reset.
    too_long: bool,
    cursor: Option<Held>,
    /// See `Reply::known`.
    known: Known,
}

fn not_prepared() -> SqlError {
    SqlError::new(
        1295,
        "This command is not supported in the prepared statement protocol yet",
    )
}

/// The prepared statements of a connection.
struct Statements<S> {
    all: BTreeMap<u32, Statement<S>>,
    last_id: u32,
    /// The one that clients of MariaDB mean with `LATEST`, if it is still there.
    latest: Option<u32>,
    is_mariadb: bool,
}

/// Instead of a number that the client does not know yet.
const LATEST: u32 = u32::MAX;

impl<S> Statement<S> {
    fn kept(&self) -> usize {
        let long: usize = self.long.iter().flatten().map(Vec::len).sum();
        long + self.cursor.as_ref().map_or(0, Held::size)
    }
}

struct Conn<H: Handler> {
    channel: Channel,
    config: Arc<Config>,
    handler: H,
    statements: Statements<H::Statement>,
    salt: Salt,
}

/// What to do after a command.
#[derive(PartialEq)]
enum Next {
    More,
    End,
}

/// Serves a client until it leaves. `id` is the number of the connection.
pub async fn serve<H: Handler>(
    link: Arc<Link>,
    config: Arc<Config>,
    id: u32,
    handler: H,
) -> Result<(), Error> {
    let mut c = Conn {
        channel: Channel::new(link, config.max_packet, config.timeouts),
        statements: Statements {
            all: BTreeMap::new(),
            last_id: 0,
            latest: None,
            is_mariadb: config.capabilities & cap::LONG_PASSWORD == 0,
        },
        config,
        handler,
        salt: auth::salt(),
    };
    // What a login and commands need is in boxes of their own, so that it is not there while the
    // client is idle.
    let mut result = Box::pin(c.log_in(id)).await;
    while let Ok(Next::More) = result {
        result = match c.channel.rest().await {
            Ok(()) => Box::pin(c.commands()).await,
            Err(e) => Err(e.into()),
        };
    }
    Box::pin(c.leave(result)).await
}

/// Tells a client why it cannot be served, without a login.
pub async fn refuse(link: Arc<Link>, timeouts: Timeouts, why: &SqlError) {
    let mut c = Channel::new(link, 0, timeouts);
    c.put_error(why);
    c.part().await;
}

impl<H: Handler> Conn<H> {
    async fn log_in(&mut self, id: u32) -> Result<Next, Error> {
        let c = &mut self.channel;
        let work = login::greet(c, &self.config, id, &mut self.salt, &mut self.handler);
        match tokio::time::timeout(self.config.timeouts.read, work).await {
            Ok(done) => done.map(|()| Next::More),
            Err(e) => Err(io::Error::from(e).into()),
        }
    }

    /// Ends the connection, and tells the client why if it does not know.
    async fn leave(&mut self, result: Result<Next, Error>) -> Result<(), Error> {
        let c = &mut self.channel;
        if let Some(Some(why)) = c.link.ended() {
            let why = why.clone();
            c.put_error(&why);
            c.part().await;
            return Err(why.into());
        }
        match result {
            Ok(_) => Ok(c.flush().await?),
            Err(Error::Sql(e)) => {
                c.put_error(&e);
                c.part().await;
                Err(e.into())
            }
            Err(e) => Err(e),
        }
    }

    /// Runs the commands that have arrived. The answers to those that came together go back
    /// together.
    async fn commands(&mut self) -> Result<Next, Error> {
        if self.channel.nothing_unread() {
            match self.channel.receive() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(Next::More),
                done => done?,
            }
        } else {
            self.channel.fill().await?;
        }
        loop {
            let Some(place) = self.channel.packet()? else {
                self.channel.flush().await?;
                if self.channel.nothing_unread() {
                    let (received, sent) = std::mem::take(&mut self.channel.traffic);
                    self.handler.rests(received, sent);
                    return Ok(Next::More);
                }
                self.channel.fill().await?;
                continue;
            };
            // The command has its buffer for itself, so that another can be filled meanwhile.
            let mut packet = std::mem::take(&mut self.channel.input);
            if self.command(&packet, place).await? == Next::End {
                return Ok(Next::End);
            }
            if self.channel.input.is_untouched() {
                std::mem::swap(&mut self.channel.input, &mut packet);
            }
            self.begin_next().await?;
            if self.channel.link.ended().is_some() {
                return Ok(Next::End);
            }
        }
    }

    /// Prepares for a command, whose packets are numbered from 0.
    async fn begin_next(&mut self) -> io::Result<()> {
        let c = &mut self.channel;
        c.seq = 0;
        if c.compression.is_some() || c.is_full() {
            // The frames of each answer have their own numbers.
            c.flush().await?;
        }
        if let Some(compression) = &mut c.compression {
            compression.seq = 0;
        }
        Ok(())
    }

    /// Runs one command. Errors that it returns end the connection.
    async fn command(&mut self, packet: &Input, place: Range<usize>) -> Result<Next, Error> {
        let Some((&kind, data)) = packet.slice(place).split_first() else {
            self.channel.put_error(&SqlError::unknown_command());
            return Ok(Next::More);
        };
        self.handler.begins(kind);
        let status = self.handler.status();
        match kind {
            command::QUIT => return Ok(Next::End),
            command::STMT_SEND_LONG_DATA => {
                self.keep_long_data(data);
                return Ok(Next::More);
            }
            command::STMT_CLOSE => {
                if let Some(id) = Reader(data).u32() {
                    self.statements.close(id);
                }
                return Ok(Next::More);
            }
            command::CHANGE_USER => {
                self.channel.input.extend(packet.unread());
                self.change_user(data).await?;
                return Ok(Next::More);
            }
            command::BINLOG_DUMP | command::BINLOG_DUMP_GTID => {
                let dump = reply::read_dump(data, kind == command::BINLOG_DUMP_GTID)
                    .ok_or_else(SqlError::malformed)?;
                let channel = &mut self.channel;
                self.handler.dump(dump, &mut Events { channel }).await?;
                Reply::new(&mut self.channel, status, &[]).end_rows(&reply::Done::default());
                return Ok(Next::End);
            }
            command::STATISTICS => {
                let text = self.handler.statistics();
                self.channel
                    .put(|out| out.extend_from_slice(text.as_bytes()));
                return Ok(Next::More);
            }
            _ => {}
        }
        let (handler, statements) = (&mut self.handler, &mut self.statements);
        let mut reply = Reply::new(&mut self.channel, status, packet.unread());
        let result = match kind {
            command::PING => Ok(()),
            command::QUERY => {
                let (mut text, mut types) = (Reader(data), vec![]);
                let arena = Arena::new(data.len());
                let found = if reply.channel.has(cap::QUERY_ATTRIBUTES) {
                    read_attributes(&mut text, &mut types, &arena)
                } else {
                    Ok(params::Found::default())
                };
                match found {
                    Ok(found) => {
                        let query = Query {
                            text: text.0,
                            attributes: &found.attributes,
                        };
                        handler.query(query, &mut reply).await
                    }
                    Err(e) => Err(e.into()),
                }
            }
            command::INIT_DB => {
                let result = handler.use_database(data, &mut reply).await;
                reply.status = handler.status();
                result
            }
            command::FIELD_LIST => {
                let mut r = Reader(data);
                match r.text() {
                    Some(table) => {
                        let columns = handler.fields(table, r.0).await;
                        columns.map(|c| reply.fields(&c))
                    }
                    None => Err(SqlError::malformed().into()),
                }
            }
            command::STMT_PREPARE => {
                statements.latest = None;
                match handler.prepare(data).await {
                    Ok(p) => {
                        put_prepared(&mut reply, statements.next_id(), &p);
                        statements.add(p);
                        return Ok(Next::More);
                    }
                    Err(e) => Err(e),
                }
            }
            command::STMT_EXECUTE => {
                let most = self.config.max_kept;
                execute(handler, statements, data, most, &mut reply).await
            }
            command::STMT_BULK_EXECUTE if statements.is_mariadb => {
                execute_many(handler, statements, data, &mut reply).await
            }
            command::STMT_FETCH => fetch(statements, data, &mut reply).await,
            command::STMT_RESET => match statements.find(&mut Reader(data), "reset") {
                Ok((_, s)) => {
                    (s.long, s.too_long, s.cursor) = (vec![], false, None);
                    Ok(())
                }
                Err(e) => Err(e.into()),
            },
            command::SET_OPTION => {
                let option = Reader(data).u16();
                let capabilities = &mut reply.channel.capabilities;
                match option {
                    Some(0) => *capabilities |= cap::MULTI_STATEMENTS,
                    Some(1) => *capabilities &= !cap::MULTI_STATEMENTS,
                    _ => {}
                }
                match option {
                    Some(0 | 1) => {
                        reply.end_rows(&reply::Done::default());
                        Ok(())
                    }
                    Some(_) => Err(SqlError::unknown_command().into()),
                    None => Err(SqlError::malformed().into()),
                }
            }
            command::RESET_CONNECTION => {
                statements.clear();
                let result = handler.reset().await;
                reply.status = handler.status();
                result
            }
            _ => handler.other(kind, data, &mut reply).await,
        };
        reply.finish(result).await?;
        Ok(Next::More)
    }

    async fn change_user(&mut self, data: &[u8]) -> Result<(), Error> {
        let c = &mut self.channel;
        let request =
            Request::read_change(data, c.capabilities).ok_or_else(SqlError::unknown_command)?;
        let (config, salt) = (&self.config, &mut self.salt);
        let proof = login::authenticate(c, config, salt, &request, true, &mut self.handler).await?;
        c.input.forget();
        c.tls.iter_mut().for_each(|t| t.input.forget());
        self.statements.clear();
        login::put_ok(&mut self.channel, self.handler.status(), &proof);
        Ok(())
    }

    /// Keeps a piece of a parameter. Nothing is answered, also if something is wrong.
    fn keep_long_data(&mut self, data: &[u8]) {
        let (r, limit) = (&mut Reader(data), self.channel.limit);
        let (Some(id), Some(param)) = (r.u32(), r.u16()) else {
            return;
        };
        let room = self.config.max_kept.saturating_sub(self.statements.kept());
        let Some(s) = self.statements.get(id) else {
            return;
        };
        if usize::from(param) >= s.params || s.too_long {
            return;
        }
        s.long.resize(s.params, None);
        let value = s.long[usize::from(param)].get_or_insert_default();
        if r.0.len() > limit.saturating_sub(value.len()).min(room) {
            (s.long, s.too_long) = (vec![], true);
            return;
        }
        value.extend_from_slice(r.0);
    }
}

impl<S> Statement<S> {
    fn new(inner: S, params: usize) -> Statement<S> {
        Statement {
            inner,
            params,
            types: vec![],
            long: vec![],
            too_long: false,
            cursor: None,
            known: None,
        }
    }
}

impl<S> Statements<S> {
    fn next_id(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if !matches!(self.last_id, 0 | LATEST) && !self.all.contains_key(&self.last_id) {
                return self.last_id;
            }
        }
    }

    /// Keeps a statement under the last number.
    fn add(&mut self, p: Prepared<S>) {
        let mut s = Statement::new(p.statement, p.params.len());
        s.known = self.is_mariadb.then_some(p.columns.packets);
        self.all.insert(self.last_id, s);
        self.latest = self.is_mariadb.then_some(self.last_id);
    }

    fn clear(&mut self) {
        self.all.clear();
        self.latest = None;
    }

    /// The bytes that are kept for all of them.
    fn kept(&self) -> usize {
        self.all.values().map(Statement::kept).sum()
    }

    fn resolve(&self, id: u32) -> u32 {
        match self.latest {
            Some(latest) if id == LATEST => latest,
            _ => id,
        }
    }

    fn get(&mut self, id: u32) -> Option<&mut Statement<S>> {
        let id = self.resolve(id);
        self.all.get_mut(&id)
    }

    fn close(&mut self, id: u32) {
        let id = self.resolve(id);
        self.all.remove(&id);
        if self.latest == Some(id) {
            self.latest = None;
        }
    }

    /// The statement whose number comes next.
    fn find(&mut self, r: &mut Reader, what: &str) -> Result<(u32, &mut Statement<S>), SqlError> {
        let id = r.u32().ok_or_else(SqlError::malformed)?;
        let is_mariadb = self.is_mariadb;
        let s = self.get(id).ok_or_else(|| {
            let whom = if is_mariadb {
                &format!("mysqld_stmt_{what}")
            } else {
                "mysql_stmt_precheck"
            };
            let text = format!("Unknown prepared statement handler ({id}) given to {whom}");
            SqlError::new(1243, text)
        })?;
        Ok((id, s))
    }
}

/// The attributes of a query, which stand before its text.
fn read_attributes<'a>(
    r: &mut Reader<'a>,
    types: &mut Vec<ParamType>,
    arena: &'a Arena,
) -> Result<params::Found<'a>, SqlError> {
    let n = r.number().ok_or_else(SqlError::malformed)?;
    let n = u16::try_from(n).map_err(|_| SqlError::malformed())?;
    if r.number() != Some(1) {
        return Err(SqlError::malformed()); // there are more sets of them than one, or none
    }
    params::read(r, (0, n.into()), true, types, &[], arena)
}

fn put_prepared<S>(reply: &mut Reply, id: u32, p: &Prepared<S>) {
    let c = &mut *reply.channel;
    let optional = c.has(cap::OPTIONAL_RESULTSET_METADATA);
    c.put(|out| {
        out.push(0);
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(p.columns.len() as u16).to_le_bytes());
        out.extend_from_slice(&(p.params.len() as u16).to_le_bytes());
        out.push(0);
        out.extend_from_slice(&p.warnings.to_le_bytes());
        if optional {
            out.push(1); // the descriptions follow
        }
    });
    for columns in [&p.params, &p.columns] {
        if !columns.is_empty() {
            reply.definitions(columns);
        }
    }
}

/// Flags of COM_STMT_EXECUTE.
const READ_ONLY_CURSOR: u8 = 1;
const COUNT_AVAILABLE: u8 = 8;

async fn execute<'a, H: Handler>(
    handler: &mut H,
    statements: &'a mut Statements<H::Statement>,
    data: &[u8],
    most: usize,
    reply: &mut Reply<'a>,
) -> Result<(), Error> {
    let r = &mut Reader(data);
    statements.find(r, "execute")?.1.cursor = None;
    let kept = statements.kept();
    let s = statements.find(&mut Reader(data), "execute")?.1;
    if s.too_long {
        return Err(Error::sql(
            1105,
            "Parameter of prepared statement which is set through mysql_send_long_data() is longer than 'max_allowed_packet' bytes",
        ));
    }
    // What came in pieces is for this execution, however it ends.
    let long = std::mem::take(&mut s.long);
    let flags = r.u8().ok_or_else(SqlError::malformed)?;
    r.u32().ok_or_else(SqlError::malformed)?; // how often, which nobody looks at
    let named = reply.channel.has(cap::QUERY_ATTRIBUTES);
    let mut total = s.params;
    if named && (total > 0 || flags & COUNT_AVAILABLE != 0) {
        let n = r.number().and_then(|n| u16::try_from(n).ok());
        total = n.ok_or_else(SqlError::malformed)?.into();
        if total < s.params {
            return Err(SqlError::arguments("COM_STMT_EXECUTE").into());
        }
    }
    let arena = Arena::new(data.len());
    let found = params::read(r, (s.params, total), named, &mut s.types, &long, &arena)?;
    reply.binary = true;
    reply.known = Some(&mut s.known);
    if flags & READ_ONLY_CURSOR != 0 {
        reply.cursor = Some((&mut s.cursor, most.saturating_sub(kept)));
    }
    let params = Params {
        values: &found.values,
        types: s.types.get(..s.params).unwrap_or_default(),
        attributes: &found.attributes,
    };
    handler.execute(&mut s.inner, params, reply).await
}

/// Flags of COM_STMT_BULK_EXECUTE.
const UNIT_RESULTS: u16 = 64;
const TYPES_FOLLOW: u16 = 128;

async fn execute_many<'a, H: Handler>(
    handler: &mut H,
    statements: &'a mut Statements<H::Statement>,
    data: &[u8],
    reply: &mut Reply<'a>,
) -> Result<(), Error> {
    let can = |what| reply.channel.extended & what != 0;
    let mut r = Reader(data);
    r.u32().ok_or_else(SqlError::malformed)?;
    let flags = r.u16().ok_or_else(SqlError::malformed)?;
    if !can(extended::BULK_OPERATIONS)
        || flags & !(UNIT_RESULTS | TYPES_FOLLOW) != 0
        || flags & UNIT_RESULTS != 0 && !can(extended::BULK_UNIT_RESULTS)
    {
        return Err(not_prepared().into());
    }
    let s = statements.find(&mut Reader(data), "execute")?.1;
    if s.params == 0 {
        return Err(not_prepared().into());
    }
    s.cursor = None;
    let long = !std::mem::take(&mut s.long).is_empty() || s.too_long;
    if flags & TYPES_FOLLOW != 0 {
        let types = r.take(2 * s.params).ok_or_else(SqlError::malformed)?;
        s.types = types.as_chunks().0.iter().map(ParamType::read).collect();
    }
    if long || r.0.is_empty() || s.types.len() != s.params {
        return Err(params::bad_sets().into());
    }
    reply.binary = true;
    let each = flags & UNIT_RESULTS != 0;
    if each {
        s.known = None; // those results are always described
    } else {
        reply.known = Some(&mut s.known);
    }
    let mut sets = Sets::new(r.0, &s.types, each);
    handler.execute_many(&mut s.inner, &mut sets, reply).await
}

async fn fetch<S>(
    statements: &mut Statements<S>,
    data: &[u8],
    reply: &mut Reply<'_>,
) -> Result<(), Error> {
    let r = &mut Reader(data);
    let (id, s) = statements.find(r, "fetch")?;
    let count = r.u32().ok_or_else(SqlError::malformed)?;
    let Some(held) = &mut s.cursor else {
        return Err(Error::sql(
            1421,
            format!("The statement ({id}) has no open cursor."),
        ));
    };
    if reply.fetch(held, count).await? {
        s.cursor = None;
    }
    Ok(())
}
