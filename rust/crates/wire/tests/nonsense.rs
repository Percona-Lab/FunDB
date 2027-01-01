#![allow(dead_code)] // of the client

//! Packets that make no sense. Whatever arrives, nothing panics and the memory stays bounded.
//! `ROUNDS` in the environment makes it longer.

mod raw;
mod toy;

use fundb_wire::Link;
use fundb_wire::protocol::{capability as cap, command};
use raw::{Client, USUAL, packet};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use toy::World;

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 20) as usize % n
    }

    /// Changes some bytes, or the length.
    fn spoil(&mut self, p: &mut Vec<u8>) {
        for _ in 0..self.below(4) {
            let b = [0, 1, 0x7f, 0xfb, 0xfc, 0xfd, 0xfe, 0xff, self.next() as u8][self.below(9)];
            match self.below(4) {
                _ if p.is_empty() => p.push(b),
                0 => p.truncate(self.below(p.len())),
                1 => p.extend(std::iter::repeat_n(b, self.below(20))),
                _ => {
                    let at = self.below(p.len());
                    p[at] = b;
                }
            }
        }
    }
}

/// How much memory this process has, in bytes.
fn memory() -> usize {
    let all = std::fs::read_to_string("/proc/self/statm").unwrap();
    all.split(' ').nth(1).unwrap().parse::<usize>().unwrap() * 4096
}

#[tokio::test]
async fn nonsense() {
    let rounds = std::env::var("ROUNDS").map_or(2000, |n| n.parse().unwrap());
    let worlds = [toy::config(), toy::mariadb()].map(|mut config| {
        config.max_packet = 1 << 20;
        config.max_kept = 1 << 20;
        config.timeouts.read = Duration::from_millis(50);
        World::new(config)
    });
    let mut random = Random(0x1234_5678_9abc_def1);
    let execute = [
        &[1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 8, 0, 0xfd, 0],
        &7u64.to_le_bytes()[..],
        b"\x03abc",
    ]
    .concat();
    let change = b"lean\0\0db\0\xff\0mysql_native_password\0\x08\x03abc\x03def";
    let dump = [
        1, 0, 7, 0, 0, 0, 1, 0, 0, 0, b'b', 4, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 2, 3,
    ];
    let bulk = b"\x01\0\0\0\x80\0\x03\0\xfe\0\0\x01\0\0\0\0\x02hi\x02\x03\x01\0\x01x";
    let samples: [(u8, &[u8]); 18] = [
        (command::QUERY, b"select c"),
        (command::QUERY, b"\x01\x01\0\x01\x08\0\x01aaaaaaaattributes"),
        (command::STMT_PREPARE, b"echo ? ?"),
        (command::STMT_PREPARE, b"rows 100"),
        (command::STMT_PREPARE, b"insert ? ?"),
        (command::STMT_BULK_EXECUTE, bulk),
        (command::STMT_EXECUTE, &execute),
        (command::STMT_EXECUTE, &[2, 0, 0, 0, 1, 1, 0, 0, 0]),
        (command::STMT_FETCH, &[2, 0, 0, 0, 10, 0, 0, 0]),
        (command::STMT_SEND_LONG_DATA, b"\x01\0\0\0\x01\0hello"),
        (command::STMT_RESET, &[1, 0, 0, 0]),
        (command::STMT_CLOSE, &[1, 0, 0, 0]),
        (command::SET_OPTION, &[0, 0]),
        (command::INIT_DB, b"db"),
        (command::FIELD_LIST, b"t\0%"),
        (command::CHANGE_USER, change),
        (command::BINLOG_DUMP_GTID, &dump),
        (command::QUERY, b"load data 'x'"),
    ];
    let many = [
        0,
        cap::QUERY_ATTRIBUTES,
        cap::CONNECT_ATTRS | cap::LOCAL_FILES,
        cap::COMPRESS,
        cap::ZSTD_COMPRESSION,
        cap::SSL,
    ];
    let mut before = 0;
    for round in 0..rounds {
        if round == rounds / 2 {
            before = memory();
        }
        let is_mariadb = random.below(3) == 0;
        let mut capabilities = USUAL | many[random.below(many.len())];
        if is_mariadb {
            capabilities &= !cap::LONG_PASSWORD;
        }
        let (link, stream) = Link::memory(None);
        let served = tokio::spawn(worlds[is_mariadb as usize].clone().serve(link));
        let mut c = Client::new(stream);
        c.read().await;
        // Some do not even get in.
        let mut login = raw::response(capabilities & !cap::SSL, "lean");
        if capabilities & cap::SSL != 0 {
            login = raw::response(capabilities, "lean");
            login.truncate(32);
        }
        login[28] = cap::extended::ALL as u8;
        if random.below(5) == 0 {
            random.spoil(&mut login);
        }
        let mut all = packet(1, &login);
        for _ in 0..random.below(30) {
            let (kind, data) = samples[random.below(samples.len())];
            let mut p = [&[kind], data].concat();
            random.spoil(&mut p);
            let mut p = packet(0, &p);
            if capabilities & (cap::COMPRESS | cap::ZSTD_COMPRESSION) != 0 {
                // A frame that says it is not compressed, or that it is.
                let n = (p.len() as u32).to_le_bytes();
                let size = if random.below(4) == 0 {
                    random.next() as u8
                } else {
                    0
                };
                p = [&[n[0], n[1], n[2], 0, size, size, 0], &p[..]].concat();
            }
            if random.below(20) == 0 {
                random.spoil(&mut p);
            }
            all.extend_from_slice(&p);
        }
        let (mut from, mut to) = tokio::io::split(c.stream);
        let reads = tokio::spawn(async move {
            let (mut waste, mut n) = (vec![0; 1 << 16], 0);
            while let Ok(got @ 1..) = from.read(&mut waste).await {
                n += got;
            }
            n
        });
        let _ = to.write_all(&all).await;
        let _ = to.shutdown().await;
        // An error is fine, and a panic is not.
        let _ = served.await.unwrap();
        assert!(reads.await.unwrap() > 0 || capabilities & cap::SSL != 0);
    }
    let after = memory();
    assert!(
        after < before + (64 << 20),
        "{before} bytes before, {after} after"
    );
}
