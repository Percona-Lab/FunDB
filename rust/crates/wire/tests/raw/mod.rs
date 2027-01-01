//! A client that sends whatever a test wants.

use fundb_wire::protocol::capability as cap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// What most clients ask for.
pub const USUAL: u32 = cap::LONG_PASSWORD
    | cap::PROTOCOL_41
    | cap::SECURE_CONNECTION
    | cap::PLUGIN_AUTH
    | cap::TRANSACTIONS
    | cap::MULTI_RESULTS
    | cap::DEPRECATE_EOF;

pub struct Client<S> {
    pub stream: S,
    early: Vec<u8>,
}

/// A packet, which must be shorter than 16 MB.
pub fn packet(seq: u8, payload: &[u8]) -> Vec<u8> {
    let n = (payload.len() as u32).to_le_bytes();
    [&[n[0], n[1], n[2], seq], payload].concat()
}

pub fn command(kind: u8, data: &[u8]) -> Vec<u8> {
    packet(0, &[&[kind], data].concat())
}

/// The response of a user without a password.
pub fn response(capabilities: u32, user: &str) -> Vec<u8> {
    let mut p = capabilities.to_le_bytes().to_vec();
    p.extend_from_slice(&(1u32 << 24).to_le_bytes());
    p.push(255);
    p.extend_from_slice(&[0; 23]);
    p.extend_from_slice(user.as_bytes());
    p.extend_from_slice(&[0, 0]);
    if capabilities & cap::PLUGIN_AUTH != 0 {
        p.extend_from_slice(b"mysql_native_password\0");
    }
    p
}

impl<S: AsyncReadExt + AsyncWriteExt + Unpin> Client<S> {
    pub fn new(stream: S) -> Client<S> {
        Client {
            stream,
            early: vec![],
        }
    }

    pub async fn log_in(stream: S, capabilities: u32) -> Client<S> {
        Client::log_in_with(stream, capabilities, 0).await
    }

    /// The same with the additional capabilities of MariaDB.
    pub async fn log_in_with(stream: S, capabilities: u32, extended: u32) -> Client<S> {
        let mut c = Client::new(stream);
        assert_eq!(c.read().await.1[0], 10);
        let mut login = response(capabilities, "lean");
        login[28..32].copy_from_slice(&extended.to_le_bytes());
        c.write(&packet(1, &login)).await;
        let (mut seq, mut answer) = c.read().await;
        if answer[0] == 0xfe {
            c.write(&packet(seq + 1, b"")).await; // there is no password for another plugin either
            (seq, answer) = c.read().await;
        }
        assert!(seq % 2 == 0 && answer[0] == 0, "{answer:x?}");
        c
    }

    pub async fn write(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    /// The next packet and its number. None at the end of the connection.
    pub async fn next(&mut self) -> Option<(u8, Vec<u8>)> {
        loop {
            if let Some(&[a, b, c, seq]) = self.early.first_chunk() {
                let n = u32::from_le_bytes([a, b, c, 0]) as usize;
                if self.early.len() >= n + 4 {
                    let payload = self.early[4..n + 4].to_vec();
                    self.early.drain(..n + 4);
                    return Some((seq, payload));
                }
            }
            if self.stream.read_buf(&mut self.early).await.unwrap_or(0) == 0 {
                return None;
            }
        }
    }

    pub async fn read(&mut self) -> (u8, Vec<u8>) {
        self.next().await.expect("the connection has ended")
    }

    /// Sends a command and returns `n` packets, which must be numbered from 1.
    pub async fn ask(&mut self, kind: u8, data: &[u8], n: usize) -> Vec<Vec<u8>> {
        self.write(&command(kind, data)).await;
        self.answer(n).await
    }

    pub async fn answer(&mut self, n: usize) -> Vec<Vec<u8>> {
        let mut all = vec![];
        for i in 0..n {
            let (seq, p) = self.read().await;
            assert_eq!(seq, (i + 1) as u8);
            all.push(p);
        }
        all
    }
}

/// The number of an error.
pub fn error(p: &[u8]) -> u16 {
    assert_eq!(p[0], 0xff, "{p:x?}");
    u16::from_le_bytes([p[1], p[2]])
}
