//! Exchanges byte by byte.

mod raw;
mod recorded;
mod toy;

use fundb_wire::protocol::{capability as cap, command, status};
use fundb_wire::{Config, Error, Link, Stream, Timeouts};
use raw::{Client, USUAL, error, packet};
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::task::JoinHandle;
use toy::World;

type Served = JoinHandle<Result<(), Error>>;

fn connect(world: &Arc<World>) -> (Stream, Served) {
    let (link, stream) = Link::memory(None);
    (stream, tokio::spawn(world.clone().serve(link)))
}

fn world(change: impl FnOnce(&mut Config)) -> Arc<World> {
    let mut config = toy::config();
    change(&mut config);
    World::new(config)
}

async fn client(capabilities: u32) -> Client<Stream> {
    Client::log_in(connect(&world(|_| {})).0, capabilities).await
}

const OK: &[u8] = &[0, 0, 0, 2, 0, 0, 0];

fn eof(status: u16) -> Vec<u8> {
    let [a, b] = status.to_le_bytes();
    vec![0xfe, 0, 0, a, b]
}

#[tokio::test]
async fn simple_commands() {
    let mut c = client(USUAL).await;
    for kind in [command::PING, command::RESET_CONNECTION] {
        assert_eq!(c.ask(kind, b"", 1).await, [OK]);
    }
    for (name, number) in [(&b""[..], 1046), (b"nothing", 1049)] {
        assert_eq!(error(&c.ask(command::INIT_DB, name, 1).await[0]), number);
    }
    assert_eq!(c.ask(command::INIT_DB, b"two", 1).await, [OK]);
    assert_eq!(
        c.ask(command::STATISTICS, b"", 1).await,
        [b"Uptime: 1  Threads: 1"]
    );
    for kind in [0, 5, 7, 0x0f, 0x1d, 0x20, 0xff] {
        assert_eq!(error(&c.ask(kind, b"", 1).await[0]), 1047);
    }
    c.write(&packet(0, b"")).await; // a packet without a command
    assert_eq!(error(&c.answer(1).await[0]), 1047);
    c.write(&raw::command(command::QUIT, b"")).await;
    assert!(c.next().await.is_none());
}

#[tokio::test]
async fn results_with_and_without_eof() {
    let mut c = client(USUAL).await;
    let all = c.ask(command::QUERY, b"select c", 4).await;
    assert_eq!(all[0], [1]);
    let definition =
        b"\x03def\x06sbtest\x07sbtest1\x07sbtest1\x01c\x01c\x0c\xff\0\xe0\x01\0\0\xfe\x01\0\0\0\0";
    assert_eq!(all[1], definition);
    assert_eq!((all[2].len(), all[2][0]), (120, 119));
    assert_eq!(all[3], [0xfe, 0, 0, 2, 0, 0, 0]);
    let mut c = client(USUAL & !cap::DEPRECATE_EOF).await;
    let all = c.ask(command::QUERY, b"select c", 5).await;
    assert_eq!((&all[2], &all[4]), (&eof(2), &eof(2)));
    // Two parameters, then an EOF, then one column, then an EOF.
    let all = c.ask(command::STMT_PREPARE, b"select c ? ?", 6).await;
    assert_eq!(all[0], [0, 1, 0, 0, 0, 1, 0, 2, 0, 0, 0, 0]);
    assert_eq!(
        (&all[3], &all[4][..], &all[5]),
        (&eof(2), &definition[..], &eof(2))
    );
}

#[tokio::test]
async fn several_statements() {
    let mut c = client(USUAL).await;
    // Without the capability, this is one statement.
    assert_eq!(c.ask(command::QUERY, b"set a; set b", 1).await, [OK]);
    assert_eq!(
        c.ask(command::SET_OPTION, &[0, 0], 1).await,
        [[0xfe, 0, 0, 2, 0, 0, 0]]
    );
    let all = c
        .ask(command::QUERY, b"set a; set b; select c; fail; set c", 7)
        .await;
    assert_eq!(
        (&all[0][..], &all[1][..]),
        (&[0, 0, 0, 10, 0, 0, 0][..], &[0, 0, 0, 10, 0, 0, 0][..])
    );
    assert_eq!((all[5][0], all[5][3], error(&all[6])), (0xfe, 10, 1146));
    c.ask(command::SET_OPTION, &[1, 0], 1).await;
    assert_eq!(c.ask(command::QUERY, b"set a; set b", 1).await, [OK]);
    assert_eq!(
        error(&c.ask(command::SET_OPTION, &[2, 0], 1).await[0]),
        1047
    );
    assert_eq!(error(&c.ask(command::SET_OPTION, &[0], 1).await[0]), 1835);
    assert_eq!(c.ask(command::PING, b"", 1).await, [OK]);
}

#[tokio::test]
async fn session_tracking() {
    let mut c = client(USUAL).await;
    let plain = c.ask(command::QUERY, b"track", 1).await.remove(0);
    let info = b"Records: 3  Duplicates: 0  Warnings: 2";
    let head = b"\0\xfc\x2c\x01\xfe\0\0\0\0\0\x01\0\0";
    assert_eq!(plain, [&head[..], &[3, 0, 2, 0], &[38], info].concat());
    let mut c = client(USUAL | cap::SESSION_TRACK).await;
    let all = c.ask(command::QUERY, b"track", 1).await.remove(0);
    let changes = [
        &b"\0\x0e\x0aautocommit\x02ON"[..],
        b"\x01\x06\x05other",
        b"\x02\x011",
        b"\x03\x2a\0\x2800000000-0000-0000-0000-000000000001:1-5",
        b"\x04\x1d\x1cSTART TRANSACTION READ ONLY;",
        b"\x05\x09\x08T_______",
    ]
    .concat();
    let want = [
        &head[..],
        &[3, 0x40, 2, 0],
        &[38],
        info,
        &[changes.len() as u8],
        &changes,
    ]
    .concat();
    assert_eq!(all, want);
}

#[tokio::test]
async fn field_list() {
    let mut c = client(USUAL).await;
    let all = c.ask(command::FIELD_LIST, b"t\0%", 3).await;
    assert_eq!(all[0].last(), Some(&0xfb)); // no default
    assert!(all[1].ends_with(b"\x05hello"));
    assert_eq!(all[2][0], 0xfe);
    assert_eq!(
        error(&c.ask(command::FIELD_LIST, b"nothing\0", 1).await[0]),
        1146
    );
}

/// COM_STMT_EXECUTE of a statement with a number as its only parameter.
fn execute(id: u8, flags: u8, n: u64) -> Vec<u8> {
    [
        &[id, 0, 0, 0, flags, 1, 0, 0, 0, 0, 1, 8, 0],
        &n.to_le_bytes()[..],
    ]
    .concat()
}

#[tokio::test]
async fn cursors() {
    for deprecated in [cap::DEPRECATE_EOF, 0] {
        let mut c = client(USUAL & !cap::DEPRECATE_EOF | deprecated).await;
        let end = |s| match deprecated {
            0 => eof(s),
            _ => vec![0xfe, 0, 0, s as u8, 0, 0, 0],
        };
        let prepared = if deprecated == 0 { 6 } else { 4 };
        c.ask(command::STMT_PREPARE, b"rows ?", prepared).await;
        assert_eq!(
            error(
                &c.ask(command::STMT_FETCH, &[1, 0, 0, 0, 1, 0, 0, 0], 1)
                    .await[0]
            ),
            1421
        );
        let all = c.ask(command::STMT_EXECUTE, &execute(1, 1, 5), 4).await;
        assert_eq!(all[3], end(2 | status::CURSOR_EXISTS));
        let fetch = |n| [1, 0, 0, 0, n, 0, 0, 0];
        let all = c.ask(command::STMT_FETCH, &fetch(3), 4).await;
        assert_eq!(all[2][..11], [0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 119]);
        assert_eq!(all[3], end(2 | status::CURSOR_EXISTS));
        // The end is found by asking for more than there is.
        let all = c.ask(command::STMT_FETCH, &fetch(2), 3).await;
        assert_eq!(all[2], end(2 | status::CURSOR_EXISTS));
        assert_eq!(
            c.ask(command::STMT_FETCH, &fetch(2), 1).await,
            [end(2 | status::LAST_ROW_SENT)]
        );
        assert_eq!(
            error(&c.ask(command::STMT_FETCH, &fetch(2), 1).await[0]),
            1421
        );
        // Resetting closes it, and so does executing again.
        c.ask(command::STMT_EXECUTE, &execute(1, 1, 5), 4).await;
        assert_eq!(c.ask(command::STMT_RESET, &[1, 0, 0, 0], 1).await, [OK]);
        assert_eq!(
            error(&c.ask(command::STMT_FETCH, &fetch(2), 1).await[0]),
            1421
        );
        // Unknown statements.
        for (kind, data) in [
            (command::STMT_FETCH, &fetch(2)[..]),
            (command::STMT_RESET, &[1, 0, 0, 0]),
            (command::STMT_EXECUTE, &execute(1, 0, 1)),
        ] {
            c.write(&raw::command(command::STMT_CLOSE, &[1, 0, 0, 0]))
                .await;
            assert_eq!(error(&c.ask(kind, data, 1).await[0]), 1243);
        }
    }
}

#[tokio::test]
async fn what_cursors_keep_is_limited() {
    let w = world(|c| c.max_kept = 100_000);
    let mut c = Client::log_in(connect(&w).0, USUAL).await;
    for _ in 0..2 {
        c.ask(command::STMT_PREPARE, b"rows ?", 4).await;
    }
    c.ask(command::STMT_EXECUTE, &execute(1, 1, 700), 4).await;
    let all = c.ask(command::STMT_EXECUTE, &execute(2, 1, 700), 4).await;
    assert_eq!(error(&all[3]), 1041);
    c.write(&raw::command(command::STMT_CLOSE, &[1, 0, 0, 0]))
        .await;
    let all = c.ask(command::STMT_EXECUTE, &execute(2, 1, 700), 4).await;
    assert_eq!(all[3][0], 0xfe);
}

#[tokio::test]
async fn long_data() {
    let w = world(|c| c.max_packet = 1000);
    let mut c = Client::log_in(connect(&w).0, USUAL).await;
    c.ask(command::STMT_PREPARE, b"echo ? ?", 3).await;
    let piece = |n: usize| {
        raw::command(
            command::STMT_SEND_LONG_DATA,
            &[&[1, 0, 0, 0, 0, 0][..], &vec![b'a'; n]].concat(),
        )
    };
    // The first parameter comes in pieces, the second is NULL.
    let run = [1, 0, 0, 0, 0, 1, 0, 0, 0, 2, 1, 0xfc, 0, 8, 0];
    for _ in 0..3 {
        c.write(&piece(300)).await;
    }
    let all = c.ask(command::STMT_EXECUTE, &run, 8).await;
    assert_eq!(all[5].last_chunk(), Some(&900u64.to_le_bytes()));
    for _ in 0..4 {
        c.write(&piece(300)).await;
    }
    for _ in 0..2 {
        assert_eq!(error(&c.ask(command::STMT_EXECUTE, &run, 1).await[0]), 1105);
    }
    assert_eq!(c.ask(command::STMT_RESET, &[1, 0, 0, 0], 1).await, [OK]);
    c.write(&piece(0)).await;
    let all = c.ask(command::STMT_EXECUTE, &run, 8).await;
    assert_eq!(all[5].last_chunk(), Some(&[0; 8]));
    // Nothing answers pieces that are for nobody.
    c.write(&raw::command(
        command::STMT_SEND_LONG_DATA,
        &[9, 0, 0, 0, 0, 0, 1],
    ))
    .await;
    c.write(&raw::command(
        command::STMT_SEND_LONG_DATA,
        &[1, 0, 0, 0, 9, 0, 1],
    ))
    .await;
    c.write(&raw::command(command::STMT_SEND_LONG_DATA, &[1]))
        .await;
    assert_eq!(c.ask(command::PING, b"", 1).await, [OK]);
}

#[tokio::test]
async fn changing_the_user() {
    let mut c = client(USUAL).await;
    c.ask(command::STMT_PREPARE, b"rows ?", 4).await;
    let ask = |user: &str| [user.as_bytes(), b"\0\0two\0\xff\0mysql_native_password\0"].concat();
    let all = c.ask(command::CHANGE_USER, &ask("lean"), 1).await;
    assert!(all[0].starts_with(b"\xfemysql_native_password\0"));
    c.write(&packet(2, b"")).await;
    assert_eq!(c.read().await, (3, OK.to_vec()));
    let all = c.ask(command::QUERY, b"x", 5).await;
    assert_eq!(all[3], b"\x03two\x01x");
    // Its statements are gone.
    assert_eq!(
        error(&c.ask(command::STMT_EXECUTE, &execute(1, 0, 1), 1).await[0]),
        1243
    );
    // Who fails has to go.
    c.ask(command::CHANGE_USER, &ask("gone"), 1).await;
    c.write(&packet(2, b"")).await;
    assert_eq!(error(&c.read().await.1), 1045);
    assert!(c.next().await.is_none());
}

#[tokio::test]
async fn binary_log() {
    let mut c = client(USUAL).await;
    let by_position = [&[4, 0, 0, 0, 1, 0, 7, 0, 0, 0][..], b"binlog.000001"].concat();
    let gtids = [
        1, 0, 7, 0, 0, 0, 1, 0, 0, 0, b'b', 4, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1, 2, 3,
    ];
    for (kind, data, of) in [
        (
            command::BINLOG_DUMP,
            &by_position[..],
            "\x007 1 binlog.000001 4 None",
        ),
        (
            command::BINLOG_DUMP_GTID,
            &gtids,
            "\x007 1 b 4 Some([1, 2, 3])",
        ),
    ] {
        let all = c.ask(kind, data, 6).await;
        assert_eq!(all[0], of.as_bytes());
        assert_eq!((all[1].len(), all[2].len()), (11, 20_001));
        assert_eq!(
            (all[3].len(), all[4].len()),
            (0xff_ffff, 17_000_001 - 0xff_ffff)
        );
        assert_eq!(all[5][0], 0xfe);
        assert!(c.next().await.is_none());
        c = client(USUAL).await;
    }
    // A packet that lacks something ends the connection.
    assert_eq!(
        error(&c.ask(command::BINLOG_DUMP_GTID, &gtids[..20], 1).await[0]),
        1835
    );
    assert!(c.next().await.is_none());
}

#[tokio::test]
async fn commands_that_come_together() {
    let mut c = client(USUAL).await;
    let one = raw::command(command::QUERY, b"select c");
    let close = raw::command(command::STMT_CLOSE, &[1, 0, 0, 0]);
    let ping = raw::command(command::PING, b"");
    c.write(&[&one[..], &close, &ping, &one].concat()).await;
    let mut bytes = vec![0; 10_000];
    let n = c.stream.read(&mut bytes).await.unwrap();
    // All answers arrive at once.
    let answer = 4 + 1 + 4 + 44 + 4 + 120 + 4 + 7;
    assert_eq!(n, 2 * answer + 4 + OK.len());
    assert_eq!(bytes[answer..][..4], [7, 0, 0, 1]);
    // And so does the answer to a command that arrives byte by byte.
    for b in &one {
        c.write(&[*b]).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(c.stream.read(&mut bytes).await.unwrap(), answer);
}

#[tokio::test]
async fn taking_back() {
    let mut c = client(USUAL).await;
    assert_eq!(
        c.ask(command::QUERY, b"again 10", 1).await,
        [[0, 10, 0, 2, 0, 0, 0]]
    );
    let all = c.ask(command::QUERY, b"again 10000", 10_004).await;
    assert_eq!(error(&all[10_003]), 1213);
    // The answers to the statements before it stay.
    c.ask(command::SET_OPTION, &[0, 0], 1).await;
    let all = c.ask(command::QUERY, b"set a; again 10; set b", 3).await;
    assert_eq!(all[1], [0, 10, 0, 10, 0, 0, 0]);
    assert_eq!((all[0][3], all[2][3]), (10, 2));
}

#[tokio::test]
async fn files() {
    let mut c = client(USUAL).await;
    assert_eq!(
        error(&c.ask(command::QUERY, b"load data 'x'", 1).await[0]),
        3948
    );
    let mut c = client(USUAL | cap::LOCAL_FILES).await;
    for (text, want) in [("load data 'x'", 0), ("load data 'x' part", 0xff)] {
        // The file comes together with the command, and with the next command.
        let all = [
            raw::command(command::QUERY, text.as_bytes()),
            packet(2, b"a\nb\n"),
            packet(3, b"c\n"),
            packet(4, b""),
            raw::command(command::PING, b""),
        ];
        c.write(&all.concat()).await;
        assert_eq!(c.read().await, (1, b"\xfbx".to_vec()));
        let (seq, end) = c.read().await;
        assert_eq!((seq, end[0]), (5, want));
        assert_eq!(c.answer(1).await, [OK]);
    }
}

#[tokio::test]
async fn clients_that_vanish() {
    let w = world(|_| {});
    for pipelined in [&b""[..], &raw::command(command::PING, b"")] {
        let before = w.gone.load(SeqCst);
        let (stream, served) = connect(&w);
        let mut c = Client::log_in(stream, USUAL).await;
        c.write(&[&raw::command(command::QUERY, b"wait")[..], pipelined].concat())
            .await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(w.gone.load(SeqCst), before);
        drop(c);
        assert!(served.await.unwrap().is_err());
        assert_eq!(w.gone.load(SeqCst), before + 1);
    }
}

/// The same with TCP, where the system tells what happens.
#[tokio::test]
async fn clients_that_vanish_over_tcp() {
    let w = world(|_| {});
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for pipelined in [&b""[..], &raw::command(command::PING, b"")] {
        let stream = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let link = Link::tcp(listener.accept().await.unwrap().0).unwrap();
        let served = tokio::spawn(w.clone().serve(link));
        let mut c = Client::log_in(stream, USUAL).await;
        let wait = raw::command(command::QUERY, b"wait");
        // Commands that arrive while one watches for the end are not lost.
        c.write(&raw::command(command::QUERY, b"sleep 50")).await;
        c.write(&[pipelined, &wait].concat()).await;
        c.answer(1).await;
        if !pipelined.is_empty() {
            c.answer(1).await;
        }
        let before = w.gone.load(SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        c.write(&wait).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(w.gone.load(SeqCst), before);
        drop(c);
        assert!(served.await.unwrap().is_err());
        assert_eq!(w.gone.load(SeqCst), before + 1);
    }
}

#[tokio::test]
async fn hanging_up() {
    let w = world(|_| {});
    let mut c = Client::log_in(connect(&w).0, USUAL).await;
    let all = c.ask(command::QUERY, b"quit", 1).await;
    assert_eq!(all, [OK]);
    let (seq, last) = c.read().await;
    assert_eq!((seq, error(&last)), (0, 4031)); // it answers nothing
    assert!(c.next().await.is_none());
}

#[tokio::test]
async fn slow_clients() {
    let w = world(|c| {
        c.timeouts = Timeouts {
            read: Duration::from_millis(200),
            write: Duration::from_millis(200),
        }
    });
    // One that reads slowly gets everything.
    let (stream, _) = connect(&w);
    let mut c = Client::log_in(stream, USUAL).await;
    c.write(&raw::command(command::QUERY, b"rows 20000")).await;
    for i in 0..20_004 {
        if i % 2000 == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        c.read().await;
    }
    // One that does not read is not waited for.
    let (stream, served) = connect(&w);
    let mut c = Client::log_in(stream, USUAL).await;
    c.write(&raw::command(command::QUERY, b"rows 100000000"))
        .await;
    assert!(
        matches!(served.await.unwrap(), Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::TimedOut)
    );
    // Nor is one that does not log in, or sends only a part of a command.
    let (stream, served) = connect(&w);
    assert!(served.await.unwrap().is_err());
    drop(stream);
    let (stream, served) = connect(&w);
    let mut c = Client::log_in(stream, USUAL).await;
    tokio::time::sleep(Duration::from_millis(400)).await; // idle clients are
    c.write(&[10, 0, 0, 0, 3]).await;
    assert!(served.await.unwrap().is_err());
}

#[tokio::test]
async fn wrong_packets() {
    let w = world(|c| c.max_packet = 1000);
    // The number of an error follows that of its packet, or is the one that was expected.
    for (bytes, answer) in [
        (packet(0, &[3; 1000]), (1, 1153)),
        (vec![0xff, 0xff, 0xff, 0], (1, 1153)),
        (packet(1, &[command::PING]), (0, 1156)),
    ] {
        let mut c = Client::log_in(connect(&w).0, USUAL).await;
        c.write(&bytes).await;
        let (seq, p) = c.read().await;
        assert_eq!((seq, error(&p)), answer);
        assert!(c.next().await.is_none());
    }
    let mut c = Client::log_in(connect(&w).0, USUAL).await;
    assert_eq!(c.ask(command::QUERY, &[b'x'; 998], 5).await.len(), 5);
}

#[tokio::test]
async fn logins_that_fail() {
    let w = world(|_| {});
    let old = raw::response(USUAL & !cap::PLUGIN_AUTH, "sha");
    for (bytes, number) in [
        // A user without the password gets the error at once.
        (packet(1, &raw::response(USUAL, "gone")), None),
        (packet(1, &old), Some(1251)),
        (packet(1, &[1, 2, 3]), Some(1043)),
        (
            packet(1, &raw::response(USUAL & !cap::PROTOCOL_41, "lean")),
            Some(1251),
        ),
        (packet(1, &raw::response(USUAL, "lean")[..40]), Some(1043)),
        (packet(2, &raw::response(USUAL, "lean")), Some(1156)),
        // Nobody can make the server keep much before it is known who it is.
        (vec![0, 0, 0xff, 1], Some(1153)),
    ] {
        let mut c = Client::new(connect(&w).0);
        c.read().await;
        c.write(&bytes).await;
        let (_, p) = c.read().await;
        match number {
            Some(n) => assert_eq!(error(&p), n),
            None => {
                assert!(p.starts_with(b"\xfecaching_sha2_password\0"));
                c.write(&packet(3, b"")).await;
                assert_eq!(error(&c.read().await.1), 1045);
            }
        }
        assert!(c.next().await.is_none());
    }
}

/// What somebody has put between the request for TLS and its beginning is not taken for a part of
/// what was encrypted.
#[tokio::test]
async fn nothing_slips_in_before_tls() {
    let w = world(|_| {});
    let (stream, served) = connect(&w);
    let mut c = Client::new(stream);
    c.read().await;
    let login = raw::response(USUAL | cap::SSL, "lean");
    c.write(&[packet(1, &login[..32]), packet(2, &login)].concat())
        .await;
    assert!(served.await.unwrap().is_err());
}

#[tokio::test]
async fn bulk_operations() {
    let w = World::new(toy::mariadb());
    let capabilities = USUAL & !cap::LONG_PASSWORD;
    let bulk = cap::extended::BULK_OPERATIONS;
    let sets = [
        &[1, 0, 0, 0, 128, 0, 8, 0, 0xf6, 0][..],
        &[&[0][..], &7u64.to_le_bytes(), b"\0\x041.50"].concat(),
        &[1, 2],
        &[3, 0, 2, b'1', b'0'],
    ]
    .concat();
    let mut c = Client::log_in_with(connect(&w).0, capabilities, bulk).await;
    c.ask(command::STMT_PREPARE, b"echo ? ?", 3).await;
    let all = c.ask(command::STMT_BULK_EXECUTE, &sets, 7).await;
    let rows = all[3..6].iter().map(|row| {
        let row = String::from_utf8(row[2..].to_vec()).unwrap();
        row.replace(|c: char| c.is_control(), " ")
    });
    assert_eq!(
        rows.collect::<Vec<_>>(),
        [
            " 7,1.50 [Value, Value]",
            " NULL,NULL [Value, Default]",
            " NULL,10 [Ignored, Value]"
        ]
    );
    // Results for each set need another capability, and everything needs the first one.
    let mut each = sets.clone();
    each[4] |= 64;
    let all = c.ask(command::STMT_BULK_EXECUTE, &each, 1).await;
    assert_eq!(error(&all[0]), 1295);
    let mut c = Client::log_in_with(connect(&w).0, capabilities, 0).await;
    c.ask(command::STMT_PREPARE, b"echo ? ?", 3).await;
    let all = c.ask(command::STMT_BULK_EXECUTE, &sets, 1).await;
    assert_eq!(error(&all[0]), 1295);
    // A server like MySQL does not know the command.
    let mut c = client(USUAL).await;
    let all = c.ask(command::STMT_BULK_EXECUTE, &sets, 1).await;
    assert_eq!(error(&all[0]), 1047);
}
