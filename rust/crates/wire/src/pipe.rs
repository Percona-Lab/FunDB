//! Connections within the process.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker, ready};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// How many bytes wait in one direction before the writer has to.
const MOST: usize = 64 << 10;

/// One direction.
#[derive(Default)]
struct Lane {
    bytes: VecDeque<u8>,
    closed: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

/// One end of a connection.
pub struct End {
    incoming: Arc<Mutex<Lane>>,
    outgoing: Arc<Mutex<Lane>>,
}

fn lock(lane: &Mutex<Lane>) -> MutexGuard<'_, Lane> {
    // Nothing panics while it has the lock.
    lane.lock().unwrap_or_else(PoisonError::into_inner)
}

fn close(lane: &Mutex<Lane>) {
    let mut lane = lock(lane);
    lane.closed = true;
    let wakers = [lane.reader.take(), lane.writer.take()];
    drop(lane);
    wakers.into_iter().flatten().for_each(Waker::wake);
}

impl End {
    pub fn pair() -> (End, End) {
        let (a, b) = <(Arc<Mutex<Lane>>, Arc<Mutex<Lane>>)>::default();
        let other = End {
            incoming: b.clone(),
            outgoing: a.clone(),
        };
        let one = End {
            incoming: a,
            outgoing: b,
        };
        (one, other)
    }

    pub fn try_read(&self, to: &mut [u8]) -> io::Result<usize> {
        let mut lane = lock(&self.incoming);
        if lane.bytes.is_empty() && !lane.closed {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = lane.bytes.read(to)?;
        if lane.bytes.is_empty() {
            lane.bytes = VecDeque::new(); // idle connections have no buffers
        }
        let writer = lane.writer.take();
        drop(lane);
        if let Some(w) = writer {
            w.wake();
        }
        Ok(n)
    }

    pub fn try_write(&self, from: &[u8]) -> io::Result<usize> {
        let mut lane = lock(&self.outgoing);
        if lane.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = from.len().min(MOST - lane.bytes.len());
        if n == 0 && !from.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        lane.bytes.extend(&from[..n]);
        let reader = lane.reader.take();
        drop(lane);
        if let Some(r) = reader {
            r.wake();
        }
        Ok(n)
    }

    /// Waits until there is something to read, or only for the end with `closed`.
    pub fn poll_readable(&self, cx: &mut Context, closed: bool) -> Poll<()> {
        let mut lane = lock(&self.incoming);
        if lane.closed || !closed && !lane.bytes.is_empty() {
            return Poll::Ready(());
        }
        lane.reader = Some(cx.waker().clone());
        Poll::Pending
    }

    pub fn poll_writable(&self, cx: &mut Context) -> Poll<()> {
        let mut lane = lock(&self.outgoing);
        if lane.closed || lane.bytes.len() < MOST {
            return Poll::Ready(());
        }
        lane.writer = Some(cx.waker().clone());
        Poll::Pending
    }

    pub fn shut_reading(&self) {
        close(&self.incoming);
    }

    pub fn shut_writing(&self) {
        close(&self.outgoing);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.shut_reading();
        self.shut_writing();
    }
}

/// The client's end of a connection within the process.
pub struct Stream(pub(crate) End);

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        to: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            ready!(self.0.poll_readable(cx, false));
            match self.0.try_read(to.initialize_unfilled()) {
                Ok(n) => to.advance(n),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Poll::Ready(Err(e)),
            }
            return Poll::Ready(Ok(()));
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        from: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            ready!(self.0.poll_writable(cx));
            match self.0.try_write(from) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                done => return Poll::Ready(done),
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.shut_writing();
        Poll::Ready(Ok(()))
    }
}
