//! Packets in both directions, over whatever the connection uses below them.

use crate::codec;
use crate::compress::Compression;
use crate::error::{Error, SqlError};
use crate::input::{Fault, Input};
use crate::link::Link;
use crate::protocol::capability as cap;
use crate::tls::Tls;
use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

/// How long to wait for a client in the middle of something.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// For the rest of a command or of a file, as `net_read_timeout`.
    pub read: Duration,
    /// Until the client takes more, as `net_write_timeout`.
    pub write: Duration,
}

/// How much is written at once, which is `net_buffer_length` of MySQL.
pub const FULL: usize = 16 << 10;
/// The smallest buffer for what arrives. Most commands fit.
const SMALL: usize = 512;

pub struct Channel {
    pub link: Arc<Link>,
    pub capabilities: u32,
    /// See `protocol::capability::extended`.
    pub extended: u32,
    /// Packets must be shorter.
    pub limit: usize,
    pub timeouts: Timeouts,
    /// The number of the next packet.
    pub seq: u8,
    pub input: Input,
    /// Packets that are not sent yet. Without `tls` and `compression`, `sent` bytes already are.
    pub output: Vec<u8>,
    /// What is made of them for the link, of which `sent` bytes are sent.
    sealed: Vec<u8>,
    sent: usize,
    pub tls: Option<Box<Tls>>,
    pub compression: Option<Box<Compression>>,
    /// How much came and went since somebody asked.
    pub traffic: (u64, u64),
    /// Sizes of the buffers that the last commands needed.
    usual: (u32, u32),
    /// How often something was sent.
    pub flushes: u64,
}

impl From<Fault> for SqlError {
    fn from(f: Fault) -> SqlError {
        match f {
            Fault::TooLarge => SqlError::too_large(),
            Fault::OutOfOrder => SqlError::out_of_order(),
        }
    }
}

impl Channel {
    pub fn new(link: Arc<Link>, limit: usize, timeouts: Timeouts) -> Channel {
        Channel {
            link,
            capabilities: 0,
            extended: 0,
            limit,
            timeouts,
            seq: 0,
            input: Input::default(),
            output: vec![],
            sealed: vec![],
            sent: 0,
            tls: None,
            compression: None,
            traffic: (0, 0),
            usual: (0, 0),
            flushes: 0,
        }
    }

    pub fn has(&self, capability: u32) -> bool {
        self.capabilities & capability != 0
    }

    /// Waits until something arrives. Until then there are no buffers.
    pub async fn rest(&mut self) -> io::Result<()> {
        if self.nothing_unread() {
            self.input.release();
            if let Some(t) = &mut self.tls {
                t.input.release();
                t.own = vec![];
            }
            if let Some(c) = &mut self.compression {
                c.input.release();
            }
            self.output = vec![];
            self.sealed = vec![];
        }
        self.link.readable().await
    }

    /// Whether nothing has arrived that waits for more.
    pub fn nothing_unread(&self) -> bool {
        self.input.is_empty()
            && self.tls.as_ref().is_none_or(|t| t.input.is_empty())
            && self.compression.as_ref().is_none_or(|c| c.input.is_empty())
    }

    /// Takes what has arrived. Fails with `WouldBlock` if that is nothing.
    pub fn receive(&mut self) -> io::Result<()> {
        let first = SMALL.max(self.usual.0 as usize + 1).next_power_of_two();
        let raw = match (&mut self.tls, &mut self.compression) {
            (Some(t), _) => &mut t.input,
            (_, Some(c)) => &mut c.input,
            _ => &mut self.input,
        };
        let n = self.link.try_read(raw.space(first))?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        raw.filled(n);
        self.traffic.0 += n as u64;
        self.usual.0 = (n as u32).max(self.usual.0 / 2).min(FULL as u32 - 1);
        self.decrypt()?;
        Ok(())
    }

    /// Returns whether the handshake of TLS is over, if there is one.
    pub fn decrypt(&mut self) -> io::Result<bool> {
        let Some(t) = &mut self.tls else {
            return Ok(true);
        };
        let plain = match &mut self.compression {
            Some(c) => &mut c.input,
            None => &mut self.input,
        };
        t.decrypt(plain)
    }

    /// Takes more, and waits for it if needed. It can be cancelled.
    pub async fn fill(&mut self) -> io::Result<()> {
        loop {
            match self.receive() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    tokio::time::timeout(self.timeouts.read, self.link.readable()).await??
                }
                done => return done,
            }
        }
    }

    /// The next packet if it has arrived. Its place is in `input`.
    pub fn packet(&mut self) -> Result<Option<Range<usize>>, Error> {
        loop {
            // In frames, which have their own numbers, those of packets are not looked at.
            let ordered = self.compression.is_none();
            match self.input.packet(&mut self.seq, ordered, self.limit) {
                Ok(Some(r)) => return Ok(Some(r)),
                Ok(None) => {}
                Err(fault) => {
                    if matches!(fault, Fault::TooLarge) {
                        self.seq = self.seq.wrapping_add(1); // the error answers this packet
                    }
                    return Err(SqlError::from(fault).into());
                }
            }
            let Some(c) = &mut self.compression else {
                return Ok(None);
            };
            if !c.open(&mut self.input)?.map_err(SqlError::from)? {
                return Ok(None);
            }
        }
    }

    /// Waits for the next packet, after sending what the client may wait for.
    pub async fn read(&mut self) -> Result<Range<usize>, Error> {
        loop {
            if let Some(r) = self.packet()? {
                return Ok(r);
            }
            self.flush().await?;
            self.fill().await?;
        }
    }

    /// Writes a packet.
    #[inline]
    pub fn put(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        if self.output.capacity() == 0 {
            self.output.reserve(self.usual.1 as usize);
        }
        let at = codec::begin(&mut self.output);
        write(&mut self.output);
        codec::end(&mut self.output, at, &mut self.seq);
    }

    /// Whether enough has been written to be sent.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.output.len() >= FULL
    }

    /// Sends what was written. If this is cancelled, the next call goes on.
    pub async fn flush(&mut self) -> io::Result<()> {
        if self.output.is_empty()
            && self.sealed.is_empty()
            && self.tls.as_ref().is_none_or(|t| t.own.is_empty())
        {
            return Ok(());
        }
        self.flushes += 1;
        self.usual.1 = (self.output.len().min(FULL) as u32).max(self.usual.1 / 2);
        self.seal()?;
        let bytes = if self.sealed.is_empty() {
            &mut self.output
        } else {
            &mut self.sealed
        };
        let before = self.sent;
        let r = self
            .link
            .write(bytes, &mut self.sent, self.timeouts.write)
            .await;
        self.traffic.1 += (self.sent - before) as u64;
        r?;
        self.sent = 0;
        // One long row does not make the buffer large for all that follow.
        if bytes.capacity() > 4 * FULL {
            *bytes = vec![];
        }
        bytes.clear();
        Ok(())
    }

    /// Compresses and encrypts what was written.
    fn seal(&mut self) -> io::Result<()> {
        match (&mut self.tls, &mut self.compression) {
            (None, None) => return Ok(()),
            (Some(t), None) => t.encrypt(Some(&self.output), &mut self.sealed)?,
            (None, Some(c)) => c.wrap(&self.output, &mut self.sealed),
            (Some(t), Some(c)) => {
                let mut frames = vec![];
                c.wrap(&self.output, &mut frames);
                t.encrypt(Some(&frames), &mut self.sealed)?;
            }
        }
        self.output.clear();
        if self.output.capacity() > 4 * FULL {
            self.output = vec![];
        }
        Ok(())
    }

    /// Writes an error.
    pub fn put_error(&mut self, e: &SqlError) {
        let with_state = self.has(cap::PROTOCOL_41);
        self.put(|out| {
            out.push(0xff);
            out.extend_from_slice(&e.code.to_le_bytes());
            if with_state {
                out.push(b'#');
                out.extend_from_slice(&e.state);
            }
            out.extend_from_slice(e.message.as_bytes());
        });
    }

    /// Ends the connection in an orderly way. What the client still sends is read for a while,
    /// as otherwise it might not get the last message.
    pub async fn part(&mut self) {
        let talk = async {
            self.flush().await?;
            if let Some(t) = &mut self.tls {
                t.encrypt(None, &mut self.sealed)?;
                self.link
                    .write(&self.sealed, &mut self.sent, self.timeouts.write)
                    .await?;
            }
            self.link.shut_writing();
            let mut waste = vec![0; FULL];
            loop {
                match self.link.try_read(&mut waste) {
                    Ok(0) => return Ok(()),
                    Ok(_) => tokio::task::yield_now().await,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => self.link.readable().await?,
                    Err(e) => return Err(e),
                }
            }
        };
        let _: Result<io::Result<()>, _> = tokio::time::timeout(PARTING, talk).await;
    }
}

/// How long a client has to take the last message.
const PARTING: Duration = Duration::from_secs(5);
