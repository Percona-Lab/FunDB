//! A server without a database, for tests. It knows a few statements:
//!
//! * `types`: a row for each of the edge values, in columns of all types
//! * `rows N`: N rows of a number and a text; `long N`: one text of N bytes
//! * `echo ? ?`: a row for each parameter, with its type, what was made of it and its length
//! * `attributes`: those of the query
//! * `fail`, `fail after N`: an error, at once or after N rows
//! * `track`: an OK with everything that it can have
//! * `sleep N`: milliseconds; `wait`: until the client has gone; `quit`: the server hangs up
//! * `load data local infile 'NAME'`: counts bytes, lines and packets; with `part` it stops early
//! * `insert ? ...`: for bulk operations, one row for each set
//! * `select @@name as x, ...`: variables that drivers ask for when they begin
//! * `select c ...`: a row as in sysbench
//!
//! * those that `recorded/record.py` has asked real servers, with the same answers
//!
//! Several can be separated by `;`. SET does nothing. Anything else gives one row.
//! Drivers that look at the first word can write `select` before it.
//! The users `sha` and `native` have the password `secret`, `old` too, which was `former`
//! before. `root` has none, and `gone` does not exist.

use fundb_store::value::{Kind, Value};
use fundb_store::{Arena, datetime, decimal};
use fundb_wire::protocol::{capability as cap, flag, status, typ};
use fundb_wire::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

/// What all connections share.
pub struct World {
    pub config: Arc<Config>,
    stored: HashMap<&'static str, (Plugin, Vec<u8>, Vec<u8>)>,
    digests: Mutex<HashMap<Vec<u8>, Digest>>,
    /// Logins that were fast, and statements that have noticed that their client has gone.
    pub fast: AtomicU32,
    pub gone: AtomicU32,
    ids: AtomicU32,
}

pub fn config() -> Config {
    Config {
        version: "9.7.4-toy".into(),
        capabilities: cap::MYSQL,
        extended: 0,
        collation: 255,
        plugin: Plugin::CachingSha2,
        tls: Some(TlsConfig::self_signed().unwrap()),
        key: Arc::new(LoginKey::generate().unwrap()),
        max_packet: 64 << 20,
        max_kept: 64 << 20,
        timeouts: Timeouts {
            read: Duration::from_secs(10),
            write: Duration::from_secs(10),
        },
    }
}

/// The same as a server like MariaDB.
pub fn mariadb() -> Config {
    Config {
        version: "12.3.4-MariaDB-toy".into(),
        capabilities: cap::MARIADB,
        extended: cap::extended::ALL,
        collation: 45,
        plugin: Plugin::Native,
        ..config()
    }
}

impl World {
    pub fn new(config: Config) -> Arc<World> {
        let hash = |p, s: &str| hash_password(p, s.as_bytes()).unwrap();
        let (sha, native) = (Plugin::CachingSha2, Plugin::Native);
        let stored = [
            ("sha", (sha, hash(sha, "secret"), vec![])),
            ("old", (sha, hash(sha, "secret"), hash(sha, "former"))),
            (
                "native",
                (native, hash(native, "secret"), hash(native, "former")),
            ),
            ("root", (sha, vec![], vec![])),
            ("plain", (sha, vec![], vec![])),
            ("lean", (native, vec![], vec![])),
        ];
        Arc::new(World {
            config: config.into(),
            stored: stored.into(),
            digests: Mutex::default(),
            fast: 0.into(),
            gone: 0.into(),
            ids: 1.into(),
        })
    }

    /// Serves a client to its end.
    pub async fn serve(self: Arc<World>, link: Link) -> Result<(), Error> {
        let link = Arc::new(link);
        let id = self.ids.fetch_add(1, SeqCst);
        let config = self.config.clone();
        let toy = Toy {
            world: self,
            status: status::AUTOCOMMIT,
            user: vec![],
            database: vec![],
            rows: 0,
            checksums: true,
        };
        serve(link, config, id, toy).await
    }
}

struct Toy {
    world: Arc<World>,
    status: u16,
    user: Vec<u8>,
    database: Vec<u8>,
    /// How many rows were inserted.
    rows: u64,
    /// Whether the client can take an event with a checksum before it knows the format of the log.
    checksums: bool,
}

/// A binary log of MySQL, in which a table is made, changed and dropped.
const LOG: (&[u8], &[u8]) = (
    b"binlog.000003",
    include_bytes!("../recorded/binlog.000003"),
);

/// The CRC-32 that is at the end of events.
fn checksum(event: &[u8]) -> [u8; 4] {
    let mut crc = !0u32;
    for &b in event {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = crc >> 1 ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    (!crc).to_le_bytes()
}

fn text_column(name: &str) -> Column<'_> {
    Column {
        name,
        collation: 255,
        length: 1 << 20,
        typ: typ::VAR_STRING,
        ..Column::default()
    }
}

fn number_column(name: &str) -> Column<'_> {
    Column {
        name,
        collation: 63,
        length: 21,
        typ: typ::LONGLONG,
        flags: flag::BINARY | flag::NOT_NULL,
        ..Column::default()
    }
}

/// The columns of `types`.
static TYPES: LazyLock<Columns> = LazyLock::new(|| {
    use flag::*;
    let column = |name, typ, length, flags, decimals, collation| Column {
        schema: "test",
        table: "t",
        org_table: "types",
        name,
        org_name: name,
        collation,
        length,
        typ,
        flags,
        decimals,
        default: None,
    };
    Columns::new([
        column("tiny", typ::TINY, 4, BINARY, 0, 63),
        column("utiny", typ::TINY, 3, BINARY | UNSIGNED, 0, 63),
        column("small", typ::SHORT, 6, BINARY, 0, 63),
        column("medium", typ::INT24, 9, BINARY, 0, 63),
        column("int", typ::LONG, 11, BINARY, 0, 63),
        column("uint", typ::LONG, 10, BINARY | UNSIGNED, 0, 63),
        column("big", typ::LONGLONG, 20, BINARY, 0, 63),
        column("ubig", typ::LONGLONG, 20, BINARY | UNSIGNED, 0, 63),
        column("filled", typ::LONG, 8, BINARY | UNSIGNED | ZEROFILL, 0, 63),
        column("float", typ::FLOAT, 12, BINARY, 31, 63),
        column("double", typ::DOUBLE, 22, BINARY, 31, 63),
        column("decimal", typ::NEWDECIMAL, 67, BINARY, 30, 63),
        column("date", typ::DATE, 10, BINARY, 0, 63),
        column("datetime", typ::DATETIME, 26, BINARY, 6, 63),
        column("timestamp", typ::TIMESTAMP, 19, BINARY, 0, 63),
        column("time", typ::TIME, 17, BINARY, 6, 63),
        column("year", typ::YEAR, 4, BINARY | UNSIGNED | ZEROFILL, 0, 63),
        column("bit", typ::BIT, 10, BINARY | UNSIGNED, 0, 63),
        column("char", typ::STRING, 400, 0, 0, 255),
        column("blob", typ::BLOB, 65535, BINARY | BLOB, 0, 63),
        column("json", typ::JSON, u32::MAX, BINARY, 0, 63),
        column("enum", typ::STRING, 20, ENUM, 0, 255),
    ])
});

/// Calls `take` with the rows of `types`: the lowest values, the highest ones and NULLs.
fn type_rows(mut take: impl FnMut(&[Value])) {
    let arena = Arena::new(1 << 20);
    let day = |s: &str, scale| datetime::parse_datetime(s.as_bytes(), scale).unwrap();
    let enum_of = |n, s| Value {
        n,
        ..Value::text_of(Kind::Enum, s)
    };
    let low = format!("-{}.{}", "9".repeat(35), "9".repeat(30));
    let high = format!("{}.{}", "9".repeat(35), "9".repeat(30));
    let number = |s: &str| {
        decimal::parse(s.as_bytes(), &arena)
            .unwrap()
            .copied_to(&arena)
            .unwrap()
    };
    take(&[
        Value::int(-128),
        Value::uint(0),
        Value::int(-32768),
        Value::int(-8388608),
        Value::int(i32::MIN.into()),
        Value::uint(0),
        Value::int(i64::MIN),
        Value::uint(0),
        Value::uint(7),
        Value::float_of_column(-1.25, true),
        Value::float(f64::MIN),
        number(&low),
        datetime::to_date(&day("0000-00-00", 0)),
        day("0000-00-00 00:00:00", 6),
        day("1970-01-01 00:00:01", 0),
        datetime::time_value(-datetime::MAX_TIME, 6),
        Value::int(0),
        Value::uint(0),
        Value::string(b""),
        Value::bytes(b"\0\xff\x01"),
        Value::text_of(Kind::Json, br#"{"a": [1, null]}"#),
        enum_of(1, b"one"),
    ]);
    take(&[
        Value::int(127),
        Value::uint(255),
        Value::int(32767),
        Value::int(8388607),
        Value::int(i32::MAX.into()),
        Value::uint(u32::MAX.into()),
        Value::int(i64::MAX),
        Value::uint(u64::MAX),
        Value::uint(123456789),
        Value::float_of_column(0.1, true),
        Value::float(5e-324),
        number(&high),
        datetime::to_date(&day("9999-12-31", 0)),
        day("9999-12-31 23:59:59.999999", 6),
        day("2038-01-19 03:14:07", 0),
        datetime::time_value(26 * 3_600_000_000 + 1, 6),
        Value::int(2155),
        Value::uint(0x3ff),
        Value::string("Grüße, 世界 🦀".as_bytes()),
        Value::bytes(b"\n"),
        Value::text_of(Kind::Json, b"null"),
        enum_of(2, b"two"),
    ]);
    take(&[Value::NULL; 22]);
}

/// The table `types` of `record.py`.
static RECORDED: LazyLock<Columns> = LazyLock::new(|| Columns::new(recorded()));
static TWO: LazyLock<Columns> = LazyLock::new(|| {
    Columns::new(
        recorded()
            .into_iter()
            .filter(|c| ["tiny", "small"].contains(&c.name)),
    )
});

fn recorded() -> Vec<Column<'static>> {
    use flag::*;
    let column = |name, typ, length, flags, decimals| Column {
        schema: "test",
        table: "types",
        org_table: "types",
        name,
        org_name: name,
        collation: 63,
        length,
        typ,
        flags,
        decimals,
        default: None,
    };
    let text = |name, typ, length, flags| Column {
        collation: 224, // utf8mb4_unicode_ci
        ..column(name, typ, length, flags, 0)
    };
    vec![
        column("tiny", typ::TINY, 4, 0, 0),
        column("utiny", typ::TINY, 3, UNSIGNED, 0),
        column("small", typ::SHORT, 6, 0, 0),
        column("medium", typ::INT24, 9, 0, 0),
        column("int", typ::LONG, 11, 0, 0),
        column("uint", typ::LONG, 10, UNSIGNED, 0),
        column("big", typ::LONGLONG, 20, 0, 0),
        column("ubig", typ::LONGLONG, 20, UNSIGNED, 0),
        column("filled", typ::LONG, 8, UNSIGNED | ZEROFILL, 0),
        column("float", typ::FLOAT, 12, 0, 31),
        column("double", typ::DOUBLE, 22, 0, 31),
        column("decimal", typ::NEWDECIMAL, 67, 0, 30),
        column("date", typ::DATE, 10, BINARY, 0),
        column("datetime", typ::DATETIME, 26, BINARY, 6),
        column("timestamp", typ::TIMESTAMP, 19, BINARY, 0),
        column("time", typ::TIME, 17, BINARY, 6),
        column("year", typ::YEAR, 4, UNSIGNED | ZEROFILL, 0),
        column("bit", typ::BIT, 10, UNSIGNED, 0),
        text("char", typ::VAR_STRING, 400, 0),
        column("blob", typ::BLOB, 65535, BLOB | BINARY, 0),
        text("enum", typ::STRING, 12, ENUM),
        column("ffilled", typ::FLOAT, 10, UNSIGNED | ZEROFILL, 3),
        column("dfilled", typ::NEWDECIMAL, 11, UNSIGNED | ZEROFILL, 3),
        text("set", typ::STRING, 12, SET),
        column("binary", typ::STRING, 3, BINARY, 0),
        text("long", typ::BLOB, u32::MAX, BLOB),
        text("c", typ::STRING, 20, NOT_NULL | PRI_KEY | (1 << 14)),
    ]
}

fn recorded_rows(mut take: impl FnMut(&[Value])) {
    let arena = Arena::new(1 << 20);
    let number = |s: &str| {
        let n = decimal::parse(s.as_bytes(), &arena).unwrap();
        n.copied_to(&arena).unwrap()
    };
    let word = |kind, n, s| Value {
        n,
        ..Value::text_of(kind, s)
    };
    // The first columns are those of `types`, without JSON.
    let more = [
        [
            Value::float_of_column(1.5, true),
            number("2.250"),
            word(Kind::Set, 3, b"a,b"),
            Value::bytes(b"a\0\0"),
            Value::string(b"x"),
            Value::string(b"a"),
        ],
        [
            Value::float_of_column(0.0, true),
            number("0.000"),
            word(Kind::Set, 0, b""),
            Value::bytes(b"\0\0\0"),
            Value::string(b""),
            Value::string(b"b"),
        ],
        [
            Value::NULL,
            Value::NULL,
            Value::NULL,
            Value::NULL,
            Value::NULL,
            Value::string(b"c"),
        ],
    ];
    let mut more = more.iter();
    type_rows(|row| take(&[&row[..20], &row[21..], more.next().unwrap()].concat()));
}

/// The column and the row of sysbench.
static POINT: LazyLock<Columns> = LazyLock::new(|| {
    Columns::new([Column {
        schema: "sbtest",
        table: "sbtest1",
        org_table: "sbtest1",
        name: "c",
        org_name: "c",
        collation: 255,
        length: 480,
        typ: typ::STRING,
        flags: flag::NOT_NULL,
        ..Column::default()
    }])
});
const ROW: &[u8] = b"08566691963-88624912351-16662227201-46648573979-64646226163-77505759394-75470094713-41097360717-15161106334-50535565977";

static ROWS: LazyLock<Columns> =
    LazyLock::new(|| Columns::new([number_column("n"), text_column("s")]));

/// What variables have for drivers, 1 if it does not matter.
fn variable(name: &str) -> &'static str {
    match name.rsplit(['@', '.']).next().unwrap_or_default() {
        "autocommit" | "auto_increment_increment" => "1",
        "init_connect" | "sql_mode" => "",
        "license" => "GPL",
        "lower_case_table_names" | "performance_schema" | "transaction_read_only" => "0",
        "max_allowed_packet" => "67108864",
        "system_time_zone" => "UTC",
        "time_zone" => "SYSTEM",
        "tx_isolation" | "transaction_isolation" => "REPEATABLE-READ",
        "interactive_timeout" | "wait_timeout" | "net_write_timeout" => "28800",
        "version" | "version_comment" => "toy",
        n if n.starts_with("character_set") => "utf8mb4",
        n if n.starts_with("collation") => "utf8mb4_unicode_ci",
        _ => "1",
    }
}

/// A statement without what drivers may need before it.
fn bare(text: &str) -> &str {
    let text = text.trim();
    let after = text
        .strip_prefix("/*")
        .and_then(|t| t.split_once("*/"))
        .map(|(_, rest)| rest.trim());
    let text = after.unwrap_or(text);
    let own = ["echo", "fail", "hello", "long", "quit", "rows"];
    let rest = text.strip_prefix("select ").unwrap_or_default();
    if own.iter().any(|w| rest.starts_with(w)) {
        rest
    } else {
        text
    }
}

fn shown(v: &Value) -> Vec<u8> {
    let mut out = vec![];
    v.write_text(&mut out);
    out
}

impl Toy {
    async fn run(&mut self, text: &[u8], more: bool, reply: &mut Reply<'_>) -> Result<(), Error> {
        reply.keep();
        let text = text.trim_ascii();
        let all = bare(str::from_utf8(text).unwrap_or_default());
        let words: Vec<&str> = all.split_ascii_whitespace().collect();
        let n = words
            .last()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0);
        let done = Done {
            more,
            ..Done::default()
        };
        reply.status = if more {
            self.status | status::MORE_RESULTS
        } else {
            self.status
        };
        match words[..] {
            ["select", "c", ..] => {
                let mut rows = reply.rows(&POINT);
                rows.push(&[Value::string(ROW)])?;
                rows.finish(&done);
            }
            ["types"] => {
                let mut rows = reply.rows(&TYPES);
                let mut result = Ok(());
                type_rows(|row| {
                    if result.is_ok() {
                        result = rows.push(row);
                    }
                });
                result?;
                rows.finish(&Done {
                    warnings: 3,
                    ..done
                });
            }
            ["select", "*", "from", "types"] => {
                reply.status |= status::NO_INDEX_USED;
                let mut rows = reply.rows(&RECORDED);
                let mut result = Ok(());
                recorded_rows(|row| {
                    if result.is_ok() {
                        result = rows.push(row);
                    }
                });
                result?;
                rows.finish(&done);
            }
            ["select", "tiny,", "small", "from", "types", ref rest @ ..] => {
                if rest.is_empty() {
                    reply.status |= status::NO_INDEX_USED;
                }
                let mut rows = reply.rows(&TWO);
                let all = [
                    [Value::int(-128), Value::int(-32768)],
                    [Value::int(127), Value::int(32767)],
                    [Value::NULL, Value::NULL],
                ];
                for row in all.iter().take(if rest.is_empty() { 3 } else { 0 }) {
                    rows.push(row)?;
                }
                rows.finish(&done);
            }
            ["select", "1"] => {
                let columns = Columns::new([Column {
                    length: 2,
                    ..number_column("1")
                }]);
                let mut rows = reply.rows(&columns);
                rows.push(&[Value::int(1)])?;
                rows.finish(&done);
            }
            ["set", "autocommit", "=", value] => {
                let on = value == "1";
                self.status = if on { status::AUTOCOMMIT } else { 0 };
                reply.status = self.status;
                let (name, value) = ("autocommit", if on { "ON" } else { "OFF" });
                reply.ok(&Done {
                    changes: &[Change::Variable { name, value }, Change::State],
                    ..done
                });
            }
            ["use" | "USE", name] => {
                let name = name.trim_matches('`');
                self.database = name.into();
                reply.ok(&Done {
                    changes: &[Change::Schema(name), Change::State],
                    ..done
                });
            }
            ["start", "transaction", "read", "only"] => {
                self.status |= status::IN_TRANS | status::IN_TRANS_READONLY;
                reply.status = self.status;
                reply.ok(&Done {
                    changes: &[
                        Change::TransactionState("T_______"),
                        Change::TransactionCharacteristics("START TRANSACTION READ ONLY;"),
                    ],
                    ..done
                });
            }
            ["begin"] | ["START", "TRANSACTION"] => {
                self.status |= status::IN_TRANS;
                reply.status |= status::IN_TRANS;
                reply.ok(&done);
            }
            ["commit" | "COMMIT" | "ROLLBACK"] if self.status & status::IN_TRANS != 0 => {
                self.status = status::AUTOCOMMIT;
                reply.status = self.status;
                reply.ok(&Done {
                    changes: &[
                        Change::TransactionState("________"),
                        Change::TransactionCharacteristics(""),
                    ],
                    ..done
                });
            }
            ["select" | "SELECT", first, ..] if first.starts_with("@@") => {
                let list = all[6..].trim_end_matches(" limit 1");
                let (names, row): (Vec<&str>, Vec<Value>) = list
                    .split(',')
                    .map(|part| {
                        let words: Vec<&str> = part.split_ascii_whitespace().collect();
                        let value = variable(words[0]).as_bytes();
                        (words[words.len() - 1], Value::string(value))
                    })
                    .unzip();
                let columns = Columns::new(names.iter().map(|name| text_column(name)));
                let mut rows = reply.rows(&columns);
                rows.push(&row)?;
                rows.finish(&done);
            }
            ["SELECT", "VERSION()"] => {
                let columns = Columns::new([text_column("VERSION()")]);
                let mut rows = reply.rows(&columns);
                rows.push(&[Value::string(self.world.config.version.as_bytes())])?;
                rows.finish(&done);
            }
            ["set" | "SET", name, "=", ..] if name.ends_with("_binlog_checksum") => {
                self.checksums = !all.ends_with("'NONE'");
                reply.ok(&done);
            }
            ["rows", _] => {
                let mut rows = reply.rows(&ROWS);
                for i in 0..n {
                    rows.send(&[Value::uint(i), Value::string(ROW)]).await?;
                }
                rows.finish(&done);
            }
            ["long", _] => {
                let columns = Columns::new([text_column("s")]);
                let s = vec![b'x'; n as usize];
                let mut rows = reply.rows(&columns);
                rows.send(&[Value::string(&s)]).await?;
                rows.finish(&done);
            }
            // With this the client `mysql` finds out something about the parser.
            ["select", "$$"] => {
                return Err(Error::sql(1054, "Unknown column '$$' in 'field list'"));
            }
            ["fail"] | ["select", "*", "from", "nothing"] => {
                return Err(Error::sql(1146, "Table 'test.nothing' doesn't exist"));
            }
            ["fail", "after", _] => {
                let mut rows = reply.rows(&ROWS);
                for i in 0..n {
                    rows.send(&[Value::uint(i), Value::NULL]).await?;
                }
                return Err(Error::sql(1317, "Query execution was interrupted"));
            }
            ["again", _] => {
                // As after a conflict: what was written is taken back if it was not sent.
                let mut rows = reply.rows(&ROWS);
                for i in 0..n {
                    rows.send(&[Value::uint(i), Value::NULL]).await?;
                }
                if !reply.take_back() {
                    return Err(Error::sql(1213, "Deadlock found when trying to get lock"));
                }
                reply.ok(&Done {
                    affected: n,
                    ..done
                });
            }
            ["track"] => {
                self.status ^= status::IN_TRANS;
                reply.status = self.status;
                reply.ok(&Done {
                    affected: 300,
                    insert_id: 1 << 40,
                    warnings: 2,
                    info: "Records: 3  Duplicates: 0  Warnings: 2",
                    changes: &[
                        Change::Variable {
                            name: "autocommit",
                            value: "ON",
                        },
                        Change::Schema("other"),
                        Change::State,
                        Change::Gtids("00000000-0000-0000-0000-000000000001:1-5"),
                        Change::TransactionCharacteristics("START TRANSACTION READ ONLY;"),
                        Change::TransactionState("T_______"),
                    ],
                    more,
                });
            }
            ["sleep", _] => {
                tokio::time::sleep(Duration::from_millis(n)).await;
                reply.ok(&done);
            }
            ["wait"] => {
                let link = reply.link().clone();
                tokio::select! {
                    () = link.gone() => {
                        self.world.gone.fetch_add(1, SeqCst);
                        return Err(Error::Io(std::io::ErrorKind::ConnectionAborted.into()));
                    }
                    () = tokio::time::sleep(Duration::from_secs(20)) => reply.ok(&done),
                }
            }
            ["quit"] => {
                let why = SqlError::new(
                    4031,
                    "The client was disconnected by the server because of inactivity.",
                );
                reply.link().hang_up(Some(why));
                reply.ok(&done);
            }
            ["load", ref rest @ ..] => {
                let name = text.split(|&c| c == b'\'').nth(1).unwrap_or_default();
                let part = rest.contains(&"part");
                let mut file = reply.local_file(name).await?;
                let (mut bytes, mut lines, mut packets) = (0, 0, 0);
                while let Some(s) = file.next().await? {
                    bytes += s.len() as u64;
                    lines += s.iter().filter(|&&c| c == b'\n').count() as u64;
                    packets += 1;
                    if part {
                        return Err(Error::sql(1062, "Duplicate entry"));
                    }
                }
                let mut info = format!("Packets: {packets}");
                if rest.contains(&"many") {
                    bytes = 0;
                    info = format!("Records: {lines}  Deleted: 0  Skipped: 0  Warnings: 0");
                }
                reply.ok(&Done {
                    affected: lines,
                    insert_id: bytes,
                    info: &info,
                    ..done
                });
            }
            [
                "set" | "SET" | "do" | "begin" | "commit" | "COMMIT" | "ROLLBACK",
                ..,
            ] => reply.ok(&done),
            _ => {
                let columns = Columns::new([text_column("database"), text_column("statement")]);
                let mut rows = reply.rows(&columns);
                rows.push(&[Value::string(&self.database), Value::string(text)])?;
                rows.finish(&done);
            }
        }
        Ok(())
    }
}

/// A prepared statement is its text.
pub struct Text(Vec<u8>);

impl Handler for Toy {
    type Statement = Text;

    fn status(&self) -> u16 {
        self.status
    }

    async fn account(&mut self, login: &Login<'_>) -> Result<Account, Error> {
        let name = str::from_utf8(login.user).unwrap_or_default();
        let Some((plugin, stored, older)) = self.world.stored.get(name) else {
            return Ok(Account {
                exists: false,
                plugin: self.world.config.plugin,
                stored: vec![],
                older: vec![],
                digest: None,
            });
        };
        let digest = self.world.digests.lock().unwrap().get(login.user).cloned();
        Ok(Account {
            exists: true,
            plugin: *plugin,
            stored: stored.clone(),
            older: older.clone(),
            digest,
        })
    }

    fn denied(&mut self, login: &Login<'_>, using: bool) -> SqlError {
        let user = String::from_utf8_lossy(login.user);
        let using = if using { "YES" } else { "NO" };
        SqlError::new(
            1045,
            format!("Access denied for user '{user}'@'localhost' (using password: {using})"),
        )
    }

    async fn sign_in(&mut self, login: &Login<'_>, digest: Option<Digest>) -> Result<(), Error> {
        let mut digests = self.world.digests.lock().unwrap();
        match digest {
            Some(d) => {
                digests.insert(login.user.to_vec(), d);
            }
            None => {
                self.world.fast.fetch_add(1, SeqCst);
            }
        }
        if login.database == b"nothing" {
            return Err(Error::sql(1049, "Unknown database 'nothing'"));
        }
        self.user = login.user.to_vec();
        self.database = login.database.to_vec();
        self.status = status::AUTOCOMMIT;
        Ok(())
    }

    async fn query(&mut self, query: Query<'_>, reply: &mut Reply<'_>) -> Result<(), Error> {
        if query.text == b"attributes" {
            let columns = Columns::new([text_column("name"), text_column("value")]);
            let mut rows = reply.rows(&columns);
            for (name, value) in query.attributes {
                rows.push(&[Value::string(name), Value::string(&shown(value))])?;
            }
            rows.finish(&Done::default());
            return Ok(());
        }
        if reply.capabilities() & cap::MULTI_STATEMENTS == 0 {
            return self.run(query.text, false, reply).await;
        }
        let mut parts = query.text.split(|&c| c == b';').peekable();
        while let Some(part) = parts.next() {
            let more = parts.peek().is_some_and(|p| !p.trim_ascii().is_empty());
            self.run(part, more, reply).await?;
            if !more {
                break;
            }
        }
        Ok(())
    }

    async fn prepare(&mut self, text: &[u8]) -> Result<Prepared<Text>, Error> {
        let text = str::from_utf8(text).map_or(text, |s| bare(s).as_bytes());
        if text == b"fail" {
            return Err(Error::sql(1146, "Table 'test.nothing' doesn't exist"));
        }
        let param = if self.world.config.capabilities & cap::LONG_PASSWORD == 0 {
            Column {
                name: "?",
                collation: 63,
                typ: typ::NULL,
                flags: flag::BINARY,
                ..Column::default()
            }
        } else {
            Column {
                name: "?",
                collation: 45,
                length: 65532,
                typ: typ::VAR_STRING,
                decimals: 31,
                ..Column::default()
            }
        };
        let params = text.iter().filter(|&&c| c == b'?').count();
        let columns = match text {
            b"types" => TYPES.clone(),
            b"select * from types" => RECORDED.clone(),
            _ if text.starts_with(b"select tiny") => TWO.clone(),
            _ if text.starts_with(b"select c ") => POINT.clone(),
            _ if text.starts_with(b"rows") => ROWS.clone(),
            _ => Columns::default(),
        };
        Ok(Prepared {
            statement: Text(text.to_vec()),
            params: Columns::new((0..params).map(|_| param)),
            columns,
            warnings: 0,
        })
    }

    async fn execute(
        &mut self,
        statement: &mut Text,
        params: Params<'_>,
        reply: &mut Reply<'_>,
    ) -> Result<(), Error> {
        if statement.0.starts_with(b"echo") {
            let columns = Columns::new([
                number_column("type"),
                text_column("kind"),
                text_column("value"),
                number_column("length"),
            ]);
            let mut rows = reply.rows(&columns);
            for (i, v) in params.values.iter().enumerate() {
                let (text, kind) = (shown(v), format!("{:?}", v.kind));
                let t = params.types.get(i).map_or(0, |t| t.typ);
                // Only the beginning of what is long.
                let start = Value::string(&text[..text.len().min(1000)]);
                rows.push(&[
                    Value::uint(t.into()),
                    Value::string(kind.as_bytes()),
                    if v.is_null() { Value::NULL } else { start },
                    Value::uint(text.len() as u64),
                ])?;
            }
            for (name, v) in params.attributes {
                let text = shown(v);
                rows.push(&[
                    Value::uint(0),
                    Value::string(name),
                    Value::string(&text),
                    Value::uint(0),
                ])?;
            }
            rows.finish(&Done::default());
            return Ok(());
        }
        if statement.0 == b"rows ?" {
            let text = format!("rows {}", params.values[0].as_float());
            return self.run(text.as_bytes(), false, reply).await;
        }
        self.run(&statement.0, false, reply).await
    }

    async fn execute_many(
        &mut self,
        statement: &mut Text,
        sets: &mut Sets<'_>,
        reply: &mut Reply<'_>,
    ) -> Result<(), Error> {
        if statement.0.starts_with(b"echo") {
            let columns = Columns::new([text_column("set"), text_column("given")]);
            let mut rows = reply.rows(&columns);
            while let Some(set) = sets.next_set()? {
                let all: Vec<Vec<u8>> = set.values.iter().map(shown).collect();
                let given = format!("{:?}", set.given);
                rows.push(&[
                    Value::string(&all.join(&b","[..])),
                    Value::string(given.as_bytes()),
                ])?;
            }
            rows.finish(&Done::default());
            return Ok(());
        }
        if !statement.0.starts_with(b"insert") {
            return Err(Error::sql(
                1295,
                "This command is not supported in the prepared statement protocol yet",
            ));
        }
        if sets.each() {
            let mut rows = reply.rows(&UNIT_RESULTS);
            while sets.next_set()?.is_some() {
                self.rows += 1;
                rows.push(&[Value::uint(self.rows), Value::uint(1)])?;
            }
            rows.finish(&Done::default());
            return Ok(());
        }
        let mut n = 0;
        while sets.next_set()?.is_some() {
            n += 1;
        }
        let first = self.rows + 1;
        self.rows += n;
        reply.ok(&Done {
            affected: n,
            insert_id: first,
            info: &format!("Records: {n}  Duplicates: 0  Warnings: 0"),
            ..Done::default()
        });
        Ok(())
    }

    async fn use_database(&mut self, name: &[u8], reply: &mut Reply<'_>) -> Result<(), Error> {
        if name.is_empty() {
            return Err(Error::sql(1046, "No database selected"));
        }
        if name == b"nothing" {
            return Err(Error::sql(1049, "Unknown database 'nothing'"));
        }
        self.database = name.to_vec();
        reply.ok(&Done {
            changes: &[
                Change::Schema(&String::from_utf8_lossy(name)),
                Change::State,
            ],
            ..Done::default()
        });
        Ok(())
    }

    async fn reset(&mut self) -> Result<(), Error> {
        self.status = status::AUTOCOMMIT;
        Ok(())
    }

    fn statistics(&mut self) -> String {
        "Uptime: 1  Threads: 1".into()
    }

    async fn fields(&mut self, table: &[u8], _wild: &[u8]) -> Result<Columns, Error> {
        if table == b"nothing" {
            return Err(Error::sql(1146, "Table 'test.nothing' doesn't exist"));
        }
        let with = |c: Column<'static>, default| Column {
            default: Some(default),
            ..c
        };
        Ok(Columns::new([
            with(number_column("n"), None),
            with(text_column("s"), Some(&b"hello"[..])),
        ]))
    }

    async fn dump(&mut self, dump: Dump<'_>, events: &mut Events<'_>) -> Result<(), Error> {
        if dump.file == LOG.0 {
            return self.play(events).await;
        }
        let of = format!(
            "{} {} {} {} {:?}",
            dump.server_id,
            dump.flags,
            String::from_utf8_lossy(dump.file),
            dump.position,
            dump.gtids
        );
        events.send(of.as_bytes()).await?;
        for n in [10, 20_000, 17_000_000] {
            events.send(&vec![b'e'; n]).await?;
            events.flush().await?;
        }
        Ok(())
    }
}

impl Toy {
    /// Sends the recorded log from its beginning.
    async fn play(&self, events: &mut Events<'_>) -> Result<(), Error> {
        let (name, mut log) = (LOG.0, &LOG.1[4..]);
        let sum = if self.checksums { 4 } else { 0 };
        // First comes an event that is not in the log and tells its name.
        let mut rotate = vec![0, 0, 0, 0, 4, 1, 0, 0, 0];
        rotate.extend_from_slice(&(19 + 8 + name.len() as u32 + sum).to_le_bytes());
        rotate.extend_from_slice(&[0, 0, 0, 0, 0x20, 0, 4, 0, 0, 0, 0, 0, 0, 0]);
        rotate.extend_from_slice(name);
        if self.checksums {
            rotate.extend_from_slice(&checksum(&rotate));
        }
        events.send(&rotate).await?;
        while let Some(size) = log.get(9..13) {
            let n = u32::from_le_bytes(size.try_into().unwrap()) as usize;
            let (event, rest) = log.split_at(n);
            log = rest;
            events.send(event).await?;
        }
        Ok(())
    }
}
