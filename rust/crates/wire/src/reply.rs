//! Answers to commands.

use crate::channel::{Channel, Timeouts};
use crate::codec::{self, Reader, put_bytes, put_number};
use crate::columns::{Columns, put_count};
use crate::error::Error;
use crate::link::Link;
use crate::protocol::capability::{self as cap, extended};
use crate::protocol::status;
use fundb_store::Value;
use std::io;
use std::sync::Arc;

/// Rows that wait for COM_STMT_FETCH.
#[derive(Default)]
pub struct Held {
    /// Packets that are not numbered yet.
    rows: Vec<u8>,
    at: usize,
    warnings: u16,
}

impl Held {
    /// The bytes that are kept.
    pub fn size(&self) -> usize {
        self.rows.len()
    }
}

/// How one result ends.
#[derive(Clone, Copy, Default)]
pub struct Done<'a> {
    pub affected: u64,
    pub insert_id: u64,
    pub warnings: u16,
    /// A message such as `Records: 3  Duplicates: 0  Warnings: 0`.
    pub info: &'a str,
    /// What has changed in the session, for clients that want to know. MySQL tells variables
    /// first, then the schema, the state, GTIDs, the state of the transaction and its
    /// characteristics.
    pub changes: &'a [Change<'a>],
    /// Another result follows.
    pub more: bool,
}

/// A change of a session that clients can track.
#[derive(Clone, Copy, Debug)]
pub enum Change<'a> {
    Variable {
        name: &'a str,
        value: &'a str,
    },
    Schema(&'a str),
    /// Something has changed for which there is no other kind.
    State,
    Gtids(&'a str),
    /// The statements that begin a transaction like the present one.
    TransactionCharacteristics(&'a str),
    /// Eight characters that describe the transaction.
    TransactionState(&'a str),
}

/// The answer to one command. Everything is written to a buffer, which is sent when the command
/// has ended, or when `flush` is called.
///
/// A handler that returns without having answered, or after a result that said that more follow,
/// gives an OK without anything.
pub struct Reply<'a> {
    pub(crate) channel: &'a mut Channel,
    /// The state of the session, see `protocol::status`. At first this is what `Handler::status`
    /// tells. Commands that change it set it before they answer.
    pub status: u16,
    /// The binary form of rows, for prepared statements.
    pub(crate) binary: bool,
    /// Where rows are kept if the client wants a cursor, and how many bytes at most.
    pub(crate) cursor: Option<(&'a mut Option<Held>, usize)>,
    /// The columns of a prepared statement that the client was told last.
    pub(crate) known: Option<&'a mut Known>,
    /// A result with rows has begun.
    has_rows: bool,
    /// What the client sent after this command.
    pub(crate) rest: &'a [u8],
    /// Whether `rest` was moved to the channel.
    pub(crate) rest_taken: bool,
    /// The client sends a file.
    receiving: bool,
    /// Nothing more is to be said.
    complete: bool,
    /// Where the answer began, and after how many flushes.
    begin: (usize, u8, u64),
}

impl<'a> Reply<'a> {
    pub(crate) fn new(channel: &'a mut Channel, status: u16, rest: &'a [u8]) -> Reply<'a> {
        let begin = (channel.output.len(), channel.seq, channel.flushes);
        Reply {
            channel,
            status,
            binary: false,
            cursor: None,
            known: None,
            has_rows: false,
            rest,
            rest_taken: false,
            receiving: false,
            complete: false,
            begin,
        }
    }

    pub fn link(&self) -> &Arc<Link> {
        &self.channel.link
    }

    /// What both the client and the server can do. COM_SET_OPTION changes it.
    pub fn capabilities(&self) -> u32 {
        self.channel.capabilities
    }

    /// How long this connection waits, from now on.
    pub fn timeouts(&mut self) -> &mut Timeouts {
        &mut self.channel.timeouts
    }

    /// Bytes that are written but not sent.
    pub fn waiting(&self) -> usize {
        self.channel.output.len()
    }

    /// Sends what was written. It waits while the client does not take it. If that is cancelled,
    /// nothing is lost.
    pub async fn flush(&mut self) -> Result<(), Error> {
        Ok(self.channel.flush().await?)
    }

    /// What was written so far stays: `take_back` goes back to here. For the next statement of a
    /// command with several.
    pub fn keep(&mut self) {
        self.begin = (
            self.channel.output.len(),
            self.channel.seq,
            self.channel.flushes,
        );
    }

    /// Takes the answer to this command back, or what was added since `keep`, so that it can start
    /// over. Returns false if the client already has a part of it.
    pub fn take_back(&mut self) -> bool {
        let (at, seq, flushes) = self.begin;
        if self.channel.flushes != flushes {
            return false;
        }
        self.channel.output.truncate(at);
        self.channel.seq = seq;
        self.complete = false;
        if let Some((held, _)) = &mut self.cursor {
            **held = None;
        }
        if let Some(known) = &mut self.known {
            **known = None;
        }
        self.has_rows = false;
        true
    }

    /// Answers without rows.
    pub fn ok(&mut self, done: &Done) {
        self.put_done(0, done);
    }

    fn put_done(&mut self, first: u8, done: &Done) {
        let status = self.status | if done.more { status::MORE_RESULTS } else { 0 };
        put_ok(self.channel, first, status, done);
        self.complete = !done.more;
    }

    /// Begins a result with rows. Clients that want an EOF after the columns get `status` with it:
    /// MySQL has MORE_RESULTS there already if another result follows.
    pub fn rows<'r>(&'r mut self, columns: &'r Columns) -> Rows<'r, 'a> {
        let optional = self.channel.has(cap::OPTIONAL_RESULTSET_METADATA);
        let caches = self.channel.extended & extended::CACHE_METADATA != 0;
        let is_known = caches && !self.learn(columns);
        self.channel.put(|out| {
            put_count(out, columns.len(), optional);
            if caches {
                out.push(!is_known as u8);
            }
        });
        if !is_known {
            put_definitions(self.channel, columns);
        }
        let held = self.cursor.is_some();
        if let Some((held, _)) = &mut self.cursor {
            **held = Some(Held::default());
        } else if !self.channel.has(cap::DEPRECATE_EOF) {
            put_eof(self.channel, self.status, 0);
        }
        Rows {
            reply: self,
            columns,
            held,
        }
    }

    /// Remembers what the client knows now. Returns whether that is new to it.
    fn learn(&mut self, columns: &Columns) -> bool {
        let first = !std::mem::replace(&mut self.has_rows, true);
        let Some(known) = &mut self.known else {
            return true;
        };
        let same = |k: &Arc<[u8]>| Arc::ptr_eq(k, &columns.packets) || *k == columns.packets;
        if first && known.as_ref().is_some_and(same) {
            return false;
        }
        // After several results, clients do not agree on which of them they know.
        **known = first.then(|| columns.packets.clone());
        true
    }

    /// Asks the client for a file, as LOAD DATA LOCAL does. This needs the capability
    /// LOCAL_FILES. What the handler does not read is skipped.
    pub async fn local_file(&mut self, name: &[u8]) -> Result<LocalFile<'_>, Error> {
        if !self.channel.has(cap::LOCAL_FILES) {
            return Err(Error::sql(
                3948,
                "Loading local data is disabled; this must be enabled on both the client and server sides",
            ));
        }
        self.channel.put(|out| {
            out.push(0xfb);
            out.extend_from_slice(name);
        });
        if !self.rest_taken {
            self.channel.input.extend(self.rest);
            self.rest_taken = true;
        }
        self.receiving = true;
        self.channel.flush().await?;
        Ok(LocalFile {
            channel: self.channel,
            receiving: &mut self.receiving,
        })
    }

    /// Describes columns or parameters of a prepared statement.
    pub(crate) fn definitions(&mut self, columns: &Columns) {
        put_definitions(self.channel, columns);
        if !self.channel.has(cap::DEPRECATE_EOF) {
            put_eof(self.channel, self.status, 0);
        }
    }

    /// Answers to COM_FIELD_LIST.
    pub(crate) fn fields(&mut self, columns: &Columns) {
        put_definitions(self.channel, columns);
        self.end_rows(&Done::default());
    }

    /// Sends `count` of the rows that wait.
    pub(crate) async fn fetch(&mut self, held: &mut Held, count: u32) -> Result<bool, Error> {
        let mut left = count;
        while left > 0 && held.at < held.rows.len() {
            let n = codec::whole(&held.rows[held.at..]);
            let row = &held.rows[held.at..held.at + n];
            codec::put_packets(&mut self.channel.output, row, &mut self.channel.seq);
            held.at += n;
            left -= 1;
            if self.channel.is_full() {
                self.channel.flush().await?;
            }
        }
        // As in MySQL, the end is found by looking for one row more than there are.
        let over = left > 0;
        self.status |= if over {
            status::LAST_ROW_SENT
        } else {
            status::CURSOR_EXISTS
        };
        self.end_rows(&Done {
            warnings: held.warnings,
            ..Done::default()
        });
        Ok(over)
    }

    /// Answers in the place of an EOF packet.
    pub(crate) fn end_rows(&mut self, done: &Done) {
        if self.channel.has(cap::DEPRECATE_EOF) {
            return self.put_done(0xfe, done);
        }
        let more = if done.more { status::MORE_RESULTS } else { 0 };
        put_eof(self.channel, self.status | more, done.warnings);
        self.complete = !done.more;
    }

    /// Ends the answer, whatever the handler has written of it.
    pub(crate) async fn finish(&mut self, result: Result<(), Error>) -> io::Result<()> {
        if self.receiving {
            let mut file = LocalFile {
                channel: self.channel,
                receiving: &mut self.receiving,
            };
            while file.next().await.map_err(lost)?.is_some() {}
        }
        match result {
            Ok(()) if !self.complete => self.ok(&Done::default()),
            Ok(()) => {}
            Err(Error::Sql(e)) => {
                if let Some((held, _)) = &mut self.cursor {
                    **held = None;
                }
                self.channel.put_error(&e);
            }
            Err(Error::Io(e)) => return Err(e),
        }
        Ok(())
    }
}

/// After an error in the middle of a file there is no way to go on.
fn lost(e: Error) -> io::Error {
    match e {
        Error::Io(e) => e,
        Error::Sql(e) => io::Error::new(io::ErrorKind::InvalidData, e.to_string()),
    }
}

/// Packets with descriptions of columns, None if the client does not have them.
pub(crate) type Known = Option<Arc<[u8]>>;

fn put_definitions(c: &mut Channel, columns: &Columns) {
    codec::put_packets(&mut c.output, &columns.packets, &mut c.seq);
}

fn put_eof(c: &mut Channel, status: u16, warnings: u16) {
    c.put(|out| {
        out.push(0xfe);
        out.extend_from_slice(&warnings.to_le_bytes());
        out.extend_from_slice(&status.to_le_bytes());
    });
}

fn put_ok(c: &mut Channel, first: u8, mut status: u16, done: &Done) {
    let tracks = c.has(cap::SESSION_TRACK);
    let changed = tracks && !done.changes.is_empty();
    if changed {
        status |= status::SESSION_STATE_CHANGED;
    }
    c.put(|out| {
        out.push(first);
        put_number(out, done.affected);
        put_number(out, done.insert_id);
        out.extend_from_slice(&status.to_le_bytes());
        out.extend_from_slice(&done.warnings.to_le_bytes());
        if changed || !done.info.is_empty() {
            put_bytes(out, done.info.as_bytes());
        }
        if changed {
            codec::put_written(out, |out| done.changes.iter().for_each(|c| c.put(out)));
        }
    });
}

impl Change<'_> {
    fn put(&self, out: &mut Vec<u8>) {
        let (kind, parts): (u8, &[&str]) = match self {
            Change::Variable { name, value } => (0, &[name, value]),
            Change::Schema(name) => (1, &[name]),
            Change::State => return out.extend_from_slice(&[2, 1, b'1']),
            Change::Gtids(set) => {
                out.push(3);
                // The first byte tells how they are encoded: as text.
                return codec::put_written(out, |out| {
                    out.push(0);
                    put_bytes(out, set.as_bytes());
                });
            }
            Change::TransactionCharacteristics(s) => (4, &[s]),
            Change::TransactionState(s) => (5, &[s]),
        };
        out.push(kind);
        codec::put_written(out, |out| {
            parts.iter().for_each(|p| put_bytes(out, p.as_bytes()))
        });
    }
}

/// Writes the rows of a result.
pub struct Rows<'r, 'a> {
    reply: &'r mut Reply<'a>,
    columns: &'r Columns,
    held: bool,
}

impl Rows<'_, '_> {
    /// Writes a row to the buffer, whatever its size is. Whoever uses only this keeps the whole
    /// result in memory, and can still take it back.
    #[inline]
    pub fn push(&mut self, row: &[Value]) -> Result<(), Error> {
        let (reply, columns) = (&mut *self.reply, self.columns);
        if self.held {
            // Rows of a cursor are always binary.
            if let Some((Some(held), most)) = &mut reply.cursor {
                let at = codec::begin(&mut held.rows);
                columns.put_binary(row, &mut held.rows);
                codec::end(&mut held.rows, at, &mut 0);
                if held.rows.len() > *most {
                    return Err(Error::sql(
                        1041,
                        "Out of memory: the rows of the cursor need more than a connection may keep",
                    ));
                }
            }
        } else if reply.binary {
            reply.channel.put(|out| columns.put_binary(row, out));
        } else {
            reply.channel.put(|out| columns.put_text(row, out));
        }
        Ok(())
    }

    /// Writes a row, and sends what is there if that is enough.
    #[inline]
    pub async fn send(&mut self, row: &[Value<'_>]) -> Result<(), Error> {
        self.push(row)?;
        if self.reply.channel.is_full() {
            self.flush().await?;
        }
        Ok(())
    }

    /// Bytes that are written but not sent.
    pub fn waiting(&self) -> usize {
        self.reply.waiting()
    }

    /// Sends what was written. It waits while the client does not take it.
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.reply.flush().await
    }

    /// Ends the result.
    pub fn finish(self, done: &Done) {
        if self.held {
            // The client gets only the columns now.
            if let Some((Some(held), _)) = &mut self.reply.cursor {
                held.warnings = done.warnings;
            }
            let before = self.reply.status;
            self.reply.status |= status::CURSOR_EXISTS;
            self.reply.end_rows(done);
            self.reply.status = before;
        } else {
            self.reply.end_rows(done);
        }
    }
}

/// A file that the client sends.
pub struct LocalFile<'r> {
    channel: &'r mut Channel,
    receiving: &'r mut bool,
}

impl LocalFile<'_> {
    /// The next part, None at the end. This can be cancelled and called again.
    pub async fn next(&mut self) -> Result<Option<&[u8]>, Error> {
        if !*self.receiving {
            return Ok(None);
        }
        let place = self.channel.read().await?;
        if place.is_empty() {
            *self.receiving = false;
            return Ok(None);
        }
        Ok(Some(self.channel.input.slice(place)))
    }
}

/// The binary log on its way to a replica.
pub struct Events<'a> {
    pub(crate) channel: &'a mut Channel,
}

impl Events<'_> {
    pub fn link(&self) -> &Arc<Link> {
        &self.channel.link
    }

    /// Writes an event, and sends what is there if that is enough.
    pub async fn send(&mut self, event: &[u8]) -> Result<(), Error> {
        self.channel.put(|out| {
            out.push(0);
            out.extend_from_slice(event);
        });
        if self.channel.is_full() {
            self.flush().await?;
        }
        Ok(())
    }

    /// Sends what was written. It waits while the replica does not take it.
    pub async fn flush(&mut self) -> Result<(), Error> {
        Ok(self.channel.flush().await?)
    }
}

/// What a replica asks for.
pub(crate) fn read_dump(packet: &[u8], gtids: bool) -> Option<crate::Dump<'_>> {
    let mut r = Reader(packet);
    if !gtids {
        let (position, flags, server_id) = (r.u32()?.into(), r.u16()?, r.u32()?);
        let end = r.0.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        return Some(crate::Dump {
            server_id,
            flags,
            file: &r.0[..end],
            position,
            gtids: None,
        });
    }
    let (flags, server_id) = (r.u16()?, r.u32()?);
    let n = r.u32()? as usize;
    let (file, position) = (r.take(n)?, r.u64()?);
    let n = r.u32()? as usize;
    Some(crate::Dump {
        server_id,
        flags,
        file,
        position,
        gtids: Some(r.take(n)?),
    })
}
