//! The life of a connection.

use crate::auth::{self, Digest, LoginKey, Plugin, Salt};
use crate::channel::{Channel, Timeouts};
use crate::codec::Reader;
use crate::columns::Columns;
use crate::error::{Error, SqlError};
use crate::input::Input;
use crate::link::Link;
use crate::login::{self, Account, Login, Request};
use crate::params::{self, ParamType, Params};
use crate::protocol::{capability as cap, command};
use crate::reply::{self, Events, Held, Reply};
use crate::tls::TlsConfig;
use fundb_store::{Arena, Value};
use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::sync::Arc;

/// What a server tells all its clients, and what it allows them.
pub struct Config {
    /// The version in the greeting.
    pub version: String,
    /// What the server can do, see `protocol::capability`. Without `tls`, SSL is left out.
    pub capabilities: u32,
    /// The number of the collation in the greeting, of which it has one byte.
    pub collation: u8,
    /// How accounts log in unless they say something else.
    pub plugin: Plugin,
    pub tls: Option<TlsConfig>,
    pub key: Arc<LoginKey>,
    /// The longest command, `max_allowed_packet`.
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

    /// COM_INIT_DB.
    fn use_database(&mut self, name: &[u8]) -> impl Future<Output = Result<(), Error>> + Send;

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
}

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
    statements: BTreeMap<u32, Statement<H::Statement>>,
    last_id: u32,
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
        config,
        handler,
        statements: BTreeMap::new(),
        last_id: 0,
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
            // Between commands, the client takes this for the answer to its next one.
            c.seq = c.seq.max(1);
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
                    self.statements.remove(&id);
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
            command::INIT_DB => match handler.use_database(data).await {
                Ok(()) => {
                    reply.status = handler.status();
                    Ok(())
                }
                failed => failed,
            },
            command::FIELD_LIST => {
                let mut r = Reader(data);
                let table = r.text().unwrap_or(data);
                let columns = handler.fields(table, r.0).await;
                columns.map(|c| reply.fields(&c))
            }
            command::STMT_PREPARE => match handler.prepare(data).await {
                Ok(p) => {
                    self.last_id = next_id(self.last_id, statements);
                    put_prepared(&mut reply, self.last_id, &p);
                    let s = Statement::new(p.statement, p.params.len());
                    statements.insert(self.last_id, s);
                    return Ok(Next::More);
                }
                Err(e) => Err(e),
            },
            command::STMT_EXECUTE => {
                let most = self.config.max_kept;
                execute(handler, statements, data, most, &mut reply).await
            }
            command::STMT_FETCH => fetch(statements, data, &mut reply).await,
            command::STMT_RESET => match find(statements, &mut Reader(data), "reset") {
                Ok((_, s)) => {
                    (s.long, s.too_long, s.cursor) = (vec![], false, None);
                    Ok(())
                }
                Err(e) => Err(e.into()),
            },
            command::SET_OPTION => {
                let capabilities = &mut reply.channel.capabilities;
                match Reader(data).u16() {
                    Some(0) => *capabilities |= cap::MULTI_STATEMENTS,
                    Some(1) => *capabilities &= !cap::MULTI_STATEMENTS,
                    _ => {
                        reply
                            .finish(Err(SqlError::unknown_command().into()))
                            .await?;
                        return Ok(Next::More);
                    }
                }
                reply.end_rows(&reply::Done::default());
                Ok(())
            }
            command::RESET_CONNECTION => {
                statements.clear();
                match handler.reset().await {
                    Ok(()) => {
                        reply.status = handler.status();
                        Ok(())
                    }
                    failed => failed,
                }
            }
            _ => handler.other(kind, data, &mut reply).await,
        };
        reply.finish(result).await?;
        Ok(Next::More)
    }

    async fn change_user(&mut self, data: &[u8]) -> Result<(), Error> {
        let c = &mut self.channel;
        let request = Request::read_change(data, c.capabilities).ok_or_else(SqlError::malformed)?;
        let (config, salt) = (&self.config, &mut self.salt);
        login::authenticate(c, config, salt, &request, true, &mut self.handler).await?;
        c.input.forget();
        c.tls.iter_mut().for_each(|t| t.input.forget());
        self.statements.clear();
        login::put_ok(&mut self.channel, self.handler.status());
        Ok(())
    }

    /// Keeps a piece of a parameter. Nothing is answered, also if something is wrong.
    fn keep_long_data(&mut self, data: &[u8]) {
        let (r, limit) = (&mut Reader(data), self.channel.limit);
        let (Some(id), Some(param)) = (r.u32(), r.u16()) else {
            return;
        };
        let kept: usize = self.statements.values().map(Statement::kept).sum();
        let room = self.config.max_kept.saturating_sub(kept);
        let Some(s) = self.statements.get_mut(&id) else {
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
        }
    }
}

fn next_id<S>(last: u32, statements: &BTreeMap<u32, S>) -> u32 {
    let mut id = last;
    loop {
        id = id.wrapping_add(1);
        if id != 0 && !statements.contains_key(&id) {
            return id;
        }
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
    r.number().ok_or_else(SqlError::malformed)?; // how many sets of them there are: 1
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

/// The statement whose number comes next.
fn find<'s, S>(
    statements: &'s mut BTreeMap<u32, Statement<S>>,
    r: &mut Reader,
    what: &str,
) -> Result<(u32, &'s mut Statement<S>), SqlError> {
    let id = r.u32().ok_or_else(SqlError::malformed)?;
    let s = statements.get_mut(&id).ok_or_else(|| {
        let text = format!("Unknown prepared statement handler ({id}) given to mysqld_stmt_{what}");
        SqlError::new(1243, text)
    })?;
    Ok((id, s))
}

/// Flags of COM_STMT_EXECUTE.
const READ_ONLY_CURSOR: u8 = 1;
const COUNT_AVAILABLE: u8 = 8;

async fn execute<'a, H: Handler>(
    handler: &mut H,
    statements: &'a mut BTreeMap<u32, Statement<H::Statement>>,
    data: &[u8],
    most: usize,
    reply: &mut Reply<'a>,
) -> Result<(), Error> {
    let r = &mut Reader(data);
    find(statements, r, "execute")?.1.cursor = None;
    let kept: usize = statements.values().map(Statement::kept).sum();
    let s = find(statements, &mut Reader(data), "execute")?.1;
    if s.too_long {
        return Err(Error::sql(
            1105,
            "Parameter of prepared statement which is set through mysql_send_long_data() is longer than 'max_allowed_packet' bytes",
        ));
    }
    // What came in pieces is for this execution, however it ends.
    let long = std::mem::take(&mut s.long);
    let flags = r.u8().ok_or_else(SqlError::malformed)?;
    r.u32().ok_or_else(SqlError::malformed)?; // how often: 1
    if flags & !(READ_ONLY_CURSOR | COUNT_AVAILABLE) != 0 {
        return Err(Error::sql(1105, format!("unsupported flags 0x{flags:x}")));
    }
    let named = reply.channel.has(cap::QUERY_ATTRIBUTES);
    let mut total = s.params;
    if named && (total > 0 || flags & COUNT_AVAILABLE != 0) {
        let n = r.number().and_then(|n| u16::try_from(n).ok());
        total = n.ok_or_else(SqlError::malformed)?.into();
        if total < s.params {
            return Err(SqlError::malformed().into());
        }
    }
    let arena = Arena::new(data.len());
    let found = params::read(r, (s.params, total), named, &mut s.types, &long, &arena)?;
    reply.binary = true;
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

async fn fetch<S>(
    statements: &mut BTreeMap<u32, Statement<S>>,
    data: &[u8],
    reply: &mut Reply<'_>,
) -> Result<(), Error> {
    let r = &mut Reader(data);
    let (id, s) = find(statements, r, "fetch")?;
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
