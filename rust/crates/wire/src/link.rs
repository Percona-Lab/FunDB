//! The connection to a client, below encryption and packets.

use crate::error::SqlError;
use crate::pipe::{End, Stream};
use socket2::{SockRef, TcpKeepalive};
use std::future::poll_fn;
use std::io::{self, Read};
use std::net::{Shutdown, SocketAddr};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;
use tokio::io::Interest;
use tokio::net::{TcpStream, UnixStream};

/// A connection to a client. Others than its task can watch it and end it.
pub struct Link {
    socket: Socket,
    from: Option<SocketAddr>,
    /// Something has arrived of which tokio no longer tells.
    unread: AtomicBool,
    /// The task waits until the client takes more.
    blocked: AtomicBool,
    end: OnceLock<Option<SqlError>>,
}

enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
    Memory(End),
}

/// The same for both kinds of sockets, which have no trait in common.
macro_rules! either {
    ($socket:expr, $s:ident => $do:expr, $m:ident => $memory:expr) => {
        match $socket {
            Socket::Tcp($s) => $do,
            Socket::Unix($s) => $do,
            Socket::Memory($m) => $memory,
        }
    };
}

fn would_block<T>(r: &io::Result<T>) -> bool {
    matches!(r, Err(e) if e.kind() == io::ErrorKind::WouldBlock)
}

impl Link {
    fn new(socket: Socket, from: Option<SocketAddr>) -> Link {
        Link {
            socket,
            from,
            unread: AtomicBool::new(false),
            blocked: AtomicBool::new(false),
            end: OnceLock::new(),
        }
    }

    pub fn tcp(s: TcpStream) -> io::Result<Link> {
        s.set_nodelay(true)?;
        // Without this, a client whose machine is gone keeps its locks. As in Go's library.
        let often = Duration::from_secs(15);
        let alive = TcpKeepalive::new()
            .with_time(often)
            .with_interval(often)
            .with_retries(9);
        SockRef::from(&s).set_tcp_keepalive(&alive)?;
        let from = s.peer_addr()?;
        Ok(Link::new(Socket::Tcp(s), Some(from)))
    }

    pub fn unix(s: UnixStream) -> Link {
        Link::new(Socket::Unix(s), None)
    }

    /// A connection within the process and the client's end of it. `from` is where the one
    /// comes from for whom it is made.
    pub fn memory(from: Option<SocketAddr>) -> (Link, Stream) {
        let (ours, theirs) = End::pair();
        (Link::new(Socket::Memory(ours), from), Stream(theirs))
    }

    /// Where the client comes from. None for this machine.
    pub fn from(&self) -> Option<SocketAddr> {
        self.from
    }

    /// Whether nobody else can listen, even without encryption.
    pub fn is_private(&self) -> bool {
        !matches!(self.socket, Socket::Tcp(_))
    }

    pub fn is_unix(&self) -> bool {
        matches!(self.socket, Socket::Unix(_))
    }

    /// Waits until the client has closed the connection, or its side of it, or somebody has
    /// ended it. To be used while a statement runs, by one at a time.
    pub async fn gone(&self) {
        either!(&self.socket,
        s => loop {
            match s.ready(Interest::READABLE).await {
                Ok(r) if !r.is_read_closed() => {}
                _ => return,
            }
            // More commands have arrived. To be told of what comes next, tokio has to forget
            // them.
            self.unread.store(true, SeqCst);
            let _ = s.try_io(Interest::READABLE, || Err::<(), _>(io::ErrorKind::WouldBlock.into()));
        },
        m => poll_fn(|cx| m.poll_readable(cx, true)).await)
    }

    /// Ends the connection, whatever it does. The client is told `why` if it still listens.
    pub fn hang_up(&self, why: Option<SqlError>) {
        if self.end.set(why).is_err() {
            return;
        }
        // The task notices that there is nothing more to read, and can still write. If it
        // waits for a client that does not read, there is nothing to be told.
        let all = self.blocked.load(SeqCst);
        either!(&self.socket,
        s => {
            let how = if all { Shutdown::Both } else { Shutdown::Read };
            let _ = SockRef::from(s).shutdown(how); // fails if the client has gone
        },
        m => {
            m.shut_reading();
            if all {
                m.shut_writing();
            }
        })
    }

    /// Whether `hang_up` was called, and why.
    pub fn ended(&self) -> Option<&Option<SqlError>> {
        self.end.get()
    }

    /// Waits until there may be something to read.
    pub(crate) async fn readable(&self) -> io::Result<()> {
        if self.unread.load(SeqCst) {
            return Ok(());
        }
        either!(&self.socket,
        s => s.readable().await,
        m => { poll_fn(|cx| m.poll_readable(cx, false)).await; Ok(()) })
    }

    /// Reads what is there. 0 is the end.
    pub(crate) fn try_read(&self, to: &mut [u8]) -> io::Result<usize> {
        either!(&self.socket,
        s => {
            if self.unread.load(SeqCst) {
                let r = (&*SockRef::from(s)).read(to);
                if !matches!(r, Ok(n) if n == to.len()) {
                    self.unread.store(false, SeqCst);
                }
                if !would_block(&r) {
                    return r;
                }
            }
            // If there was less than what would fit, the next attempt would block. Tokio knows
            // that if it is told so now, which saves the attempt.
            let mut short = None;
            let r = s.try_io(Interest::READABLE, || {
                let n = (&*SockRef::from(s)).read(to)?;
                if n == 0 || n == to.len() {
                    return Ok(n);
                }
                short = Some(n);
                Err(io::ErrorKind::WouldBlock.into())
            });
            short.map_or(r, Ok)
        },
        m => m.try_read(to))
    }

    /// Writes all, and waits while the client takes nothing, but not longer than `patience`
    /// at a time. `done` tells how much was written, also if this is cancelled.
    pub(crate) async fn write(
        &self,
        from: &[u8],
        done: &mut usize,
        patience: Duration,
    ) -> io::Result<()> {
        while *done < from.len() {
            let r = either!(&self.socket,
                s => s.try_write(&from[*done..]),
                m => m.try_write(&from[*done..]));
            if !would_block(&r) {
                *done += r?;
                continue;
            }
            self.blocked.store(true, SeqCst);
            let _unblocked = Unblock(&self.blocked);
            if self.ended().is_some() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let writable = async {
                either!(&self.socket,
                s => s.writable().await,
                m => { poll_fn(|cx| m.poll_writable(cx)).await; Ok(()) })
            };
            tokio::time::timeout(patience, writable).await??;
        }
        Ok(())
    }

    /// Tells the client that nothing follows.
    pub(crate) fn shut_writing(&self) {
        either!(&self.socket,
        s => { let _ = SockRef::from(s).shutdown(Shutdown::Write); },
        m => m.shut_writing())
    }
}

struct Unblock<'a>(&'a AtomicBool);

impl Drop for Unblock<'_> {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}
