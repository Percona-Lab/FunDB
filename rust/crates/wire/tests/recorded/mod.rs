//! What real servers have answered, see `record.py`. The server of the tests, which
//! knows the same statements, has to answer with the same bytes.

use crate::raw::{Client, packet};
use crate::toy::{self, World};
use fundb_wire::protocol::capability::extended;
use fundb_wire::{Config, Link, Stream};

fn bytes(hex: &str) -> Vec<u8> {
    let digits = |i| &hex[i..i + 2];
    let all = (0..hex.len()).step_by(2);
    all.map(|i| u8::from_str_radix(digits(i), 16).unwrap())
        .collect()
}

/// Sends what the client has sent, and checks the answers.
async fn replay(config: Config, recording: &str) {
    let version = config.version.len();
    let world = World::new(config);
    let connect = || -> Stream {
        let (link, stream) = Link::memory(None);
        tokio::spawn(world.clone().serve(link));
        stream
    };
    let mut client = Client::new(connect());
    for (n, line) in recording.lines().enumerate() {
        let words: Vec<&str> = line.split(' ').collect();
        match words[..] {
            ["greeting", hex] => {
                let (_, mut ours) = client.read().await;
                let mut real = bytes(hex);
                let end = real.iter().position(|&b| b == 0).unwrap();
                // Our version is another, and the connection's number and the salt always are.
                ours.splice(..version + 1, real[..end].iter().copied());
                ours[end + 1..][..12].fill(0);
                ours[end + 32..][..12].fill(0);
                real[end + 28] &= extended::ALL as u8; // MariaDB has more
                assert_eq!(ours, real);
            }
            ["==", .., capabilities, extended] => {
                let [capabilities, extended] =
                    [capabilities, extended].map(|n| u32::from_str_radix(n, 16).unwrap());
                client = Client::log_in_with(connect(), capabilities, extended).await;
            }
            [">", seq, hex] => {
                let seq = seq.parse().unwrap();
                client.write(&packet(seq, &bytes(hex))).await;
            }
            ["<", "end", ""] => assert!(client.next().await.is_none(), "line {}", n + 1),
            ["<", seq, hex] => {
                let (got, p) = client.read().await;
                let same = (got, &p) == (seq.parse().unwrap(), &bytes(hex));
                assert!(same, "line {}: {}", n + 1, p.escape_ascii());
            }
            _ => assert!(line.is_empty() || line.starts_with('#'), "{line}"),
        }
    }
}

#[tokio::test]
async fn as_mysql() {
    replay(toy::config(), include_str!("mysql-9.7.txt")).await;
}

#[tokio::test]
async fn as_mariadb() {
    let recording = include_str!("mariadb-12.3.txt");
    replay(toy::mariadb(), recording).await;
}
