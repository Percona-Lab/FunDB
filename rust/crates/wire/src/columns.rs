//! The columns of results, and how their values are written.

use crate::codec::{begin, end, put_bytes, put_number, put_written};
use crate::protocol::{flag, typ};
use fundb_store::value::{Kind, Value};
use fundb_store::{datetime, decimal};
use std::io::Write;
use std::sync::{Arc, LazyLock};

/// What a client is told about a column.
#[derive(Clone, Copy, Debug, Default)]
pub struct Column<'a> {
    pub schema: &'a str,
    /// The name of the table in the statement, and its own.
    pub table: &'a str,
    pub org_table: &'a str,
    /// The name in the result, and that in the table.
    pub name: &'a str,
    pub org_name: &'a str,
    /// The number of the collation, 63 for what is no text.
    pub collation: u16,
    /// How many bytes a value takes at most as text.
    pub length: u32,
    /// See `protocol::typ` and `protocol::flag`.
    pub typ: u8,
    pub flags: u16,
    pub decimals: u8,
    /// Only the answer to COM_FIELD_LIST has the default value, `Some(None)` if that is NULL.
    pub default: Option<Option<&'a [u8]>>,
}

/// Descriptions of columns, ready to be sent. Results of the same plan can share them.
#[derive(Clone, Debug, Default)]
pub struct Columns {
    /// Packets that are not numbered yet.
    pub(crate) packets: Arc<[u8]>,
    formats: Arc<[Format]>,
}

/// The columns of what each set of parameters of a bulk operation has done: the number that an
/// INSERT has given to its row, and how many rows were changed.
pub static UNIT_RESULTS: LazyLock<Columns> = LazyLock::new(|| {
    Columns::new(["Id", "Affected_rows"].map(|name| Column {
        name,
        collation: 63,
        length: 21,
        typ: typ::LONGLONG,
        flags: flag::NOT_NULL | flag::BINARY,
        ..Column::default()
    }))
});

/// How values of a column are written.
#[derive(Clone, Copy, Debug)]
struct Format {
    typ: u8,
    show: Show,
}

/// Where numbers are not simply written out.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Show {
    Plain,
    /// BIT: so many bytes, the highest first.
    Bits(usize),
    /// So many digits at least. `both` protocols if it is a DECIMAL.
    Filled {
        width: usize,
        both: bool,
    },
    /// A FLOAT or DOUBLE with so many decimals, and at least so many characters.
    Fixed {
        decimals: usize,
        width: usize,
    },
}

/// A number with this many decimals has as many as it needs.
const ANY_DECIMALS: u8 = 31;

impl Columns {
    pub fn new<'a>(columns: impl IntoIterator<Item = Column<'a>>) -> Columns {
        let (mut packets, mut formats) = (vec![], vec![]);
        for c in columns {
            let at = begin(&mut packets);
            put_bytes(&mut packets, b"def");
            for name in [c.schema, c.table, c.org_table, c.name, c.org_name] {
                put_bytes(&mut packets, name.as_bytes());
            }
            packets.push(12); // the length of what follows
            packets.extend_from_slice(&c.collation.to_le_bytes());
            packets.extend_from_slice(&c.length.to_le_bytes());
            packets.push(c.typ);
            packets.extend_from_slice(&c.flags.to_le_bytes());
            packets.extend_from_slice(&[c.decimals, 0, 0]);
            match c.default {
                None => {}
                Some(None) => packets.push(0xfb),
                Some(Some(value)) => put_bytes(&mut packets, value),
            }
            end(&mut packets, at, &mut 0);
            formats.push(Format::of(&c));
        }
        Columns {
            packets: packets.into(),
            formats: formats.into(),
        }
    }

    pub fn len(&self) -> usize {
        self.formats.len()
    }

    pub fn is_empty(&self) -> bool {
        self.formats.is_empty()
    }

    /// Appends a row as queries get it: all values as text.
    pub(crate) fn put_text(&self, row: &[Value], out: &mut Vec<u8>) {
        debug_assert_eq!(row.len(), self.len());
        for (v, f) in row.iter().zip(self.formats.iter()) {
            match v.kind {
                Kind::Null => out.push(0xfb),
                Kind::String | Kind::Bytes | Kind::Enum | Kind::Set => put_bytes(out, v.s),
                Kind::Json => put_written(out, |out| v.write_text(out)),
                _ => f.put_shown(v, out, false),
            }
        }
    }

    /// Appends a row as prepared statements get it.
    pub(crate) fn put_binary(&self, row: &[Value], out: &mut Vec<u8>) {
        debug_assert_eq!(row.len(), self.len());
        let nulls = out.len() + 1;
        out.resize(nulls + (row.len() + 9) / 8, 0);
        for (i, (v, f)) in row.iter().zip(self.formats.iter()).enumerate() {
            if v.is_null() {
                out[nulls + (i + 2) / 8] |= 1 << ((i + 2) % 8);
                continue;
            }
            match f.typ {
                typ::TINY => out.push(integer(v) as u8),
                typ::SHORT | typ::YEAR => out.extend_from_slice(&(integer(v) as u16).to_le_bytes()),
                typ::INT24 | typ::LONG => out.extend_from_slice(&(integer(v) as u32).to_le_bytes()),
                typ::LONGLONG => out.extend_from_slice(&integer(v).to_le_bytes()),
                typ::FLOAT => out.extend_from_slice(&(v.as_float() as f32).to_le_bytes()),
                typ::DOUBLE => out.extend_from_slice(&v.as_float().to_le_bytes()),
                typ::DATE | typ::DATETIME | typ::TIMESTAMP => put_date(v, out),
                typ::TIME => put_clock(v, out),
                _ => match v.kind {
                    Kind::String | Kind::Bytes | Kind::Enum | Kind::Set => put_bytes(out, v.s),
                    Kind::Json => put_written(out, |out| v.write_text(out)),
                    _ => f.put_shown(v, out, true),
                },
            }
        }
    }
}

impl Format {
    fn of(c: &Column) -> Format {
        let filled = c.flags & flag::ZEROFILL != 0;
        let show = match c.typ {
            typ::FLOAT | typ::DOUBLE if (1..ANY_DECIMALS).contains(&c.decimals) => Show::Fixed {
                decimals: c.decimals.into(),
                width: if filled {
                    c.length.min(255) as usize
                } else {
                    0
                },
            },
            typ::BIT => Show::Bits(c.length.div_ceil(8).clamp(1, 8) as usize),
            // The function YEAR() gives 0, the column 0000.
            typ::YEAR if filled || !c.org_table.is_empty() => Show::Filled {
                width: 4,
                both: false,
            },
            typ::YEAR => Show::Plain,
            // No number has more characters than 255.
            _ if filled => Show::Filled {
                width: c.length.min(255) as usize,
                both: c.typ == typ::NEWDECIMAL,
            },
            _ => Show::Plain,
        };
        Format { typ: c.typ, show }
    }

    fn put_shown(&self, v: &Value, out: &mut Vec<u8>, binary: bool) {
        match self.show {
            Show::Bits(n) if v.is_integer() => put_bytes(out, &v.n.to_be_bytes()[8 - n..]),
            Show::Filled { width, both } if (both || !binary) && !v.is_time() => {
                put_written(out, |out| {
                    let at = out.len();
                    v.write_text(out);
                    let short = width.saturating_sub(out.len() - at);
                    if short > 0 {
                        out.extend_from_slice(&[b'0'; 255][..short]);
                        out[at..].rotate_right(short);
                    }
                })
            }
            Show::Fixed { decimals, width }
                if v.kind == Kind::Float && v.as_float().abs() < 1e15 =>
            {
                // Writing to a vector does not fail.
                put_written(out, |out| {
                    write!(out, "{:0width$.decimals$}", v.as_float()).unwrap_or_default();
                })
            }
            _ => put_written(out, |out| v.write_text(out)),
        }
    }
}

/// The number of a value in a column of integers.
fn integer(v: &Value) -> u64 {
    match v.kind {
        Kind::Int | Kind::Uint | Kind::Enum | Kind::Set => v.n,
        _ => v.as_float() as i64 as u64,
    }
}

/// Fields that are zero at the end are left out, as in MySQL.
fn put_date(v: &Value, out: &mut Vec<u8>) {
    let f = if v.is_time() {
        datetime::fields(v)
    } else {
        [0; 7]
    };
    let size = match f {
        [0, 0, 0, 0, 0, 0, 0] => 0,
        [_, _, _, 0, 0, 0, 0] => 4,
        [.., 0] => 7,
        _ => 11,
    };
    let [y1, y2] = (f[0] as u16).to_le_bytes();
    let [u1, u2, u3, u4] = (f[6] as u32).to_le_bytes();
    let (day, clock) = (
        (f[1] as u8, f[2] as u8),
        (f[3] as u8, f[4] as u8, f[5] as u8),
    );
    let all = [
        size, y1, y2, day.0, day.1, clock.0, clock.1, clock.2, u1, u2, u3, u4,
    ];
    out.extend_from_slice(&all[..1 + size as usize]);
}

fn put_clock(v: &Value, out: &mut Vec<u8>) {
    let us = if v.kind == Kind::Time { v.as_int() } else { 0 };
    let (negative, us) = (us < 0, us.unsigned_abs());
    let (s, part) = (us / 1_000_000, us % 1_000_000);
    let size = match (us, part) {
        (0, _) => 0,
        (_, 0) => 8,
        _ => 12,
    };
    let [d1, d2, d3, d4] = ((s / 86400) as u32).to_le_bytes();
    let [u1, u2, u3, u4] = (part as u32).to_le_bytes();
    let (h, m, s) = ((s / 3600 % 24) as u8, (s / 60 % 60) as u8, (s % 60) as u8);
    let all = [
        size,
        negative as u8,
        d1,
        d2,
        d3,
        d4,
        h,
        m,
        s,
        u1,
        u2,
        u3,
        u4,
    ];
    out.extend_from_slice(&all[..1 + size as usize]);
}

/// Appends how many columns follow.
pub(crate) fn put_count(out: &mut Vec<u8>, n: usize, optional: bool) {
    if optional {
        out.push(1); // their descriptions do follow
    }
    put_number(out, n as u64);
}

// Checks that a DECIMAL always fits what `Filled` can hold.
const _: () = assert!(decimal::MAX_DIGITS < 255);

#[cfg(test)]
mod tests {
    use super::*;
    use fundb_store::Arena;

    fn column(typ: u8, length: u32, flags: u16, decimals: u8) -> Column<'static> {
        Column {
            typ,
            length,
            flags,
            decimals,
            ..Column::default()
        }
    }

    fn text(c: Column, v: Value) -> Vec<u8> {
        let mut out = vec![];
        Columns::new([c]).put_text(&[v], &mut out);
        out
    }

    fn binary(c: Column, v: Value) -> Vec<u8> {
        let mut out = vec![];
        Columns::new([c]).put_binary(&[v], &mut out);
        assert_eq!(out[..2], [0, 0]);
        out.split_off(2)
    }

    #[test]
    fn numbers() {
        let arena = Arena::new(1 << 20);
        let bits = column(typ::BIT, 10, 0, 0);
        assert_eq!(text(bits, Value::uint(0x3ff)), [2, 3, 0xff]);
        assert_eq!(binary(bits, Value::uint(5)), [2, 0, 5]);
        let filled = column(typ::LONG, 6, flag::ZEROFILL, 0);
        assert_eq!(text(filled, Value::uint(42)), b"\x06000042");
        assert_eq!(text(filled, Value::uint(1234567)), b"\x071234567");
        assert_eq!(binary(filled, Value::uint(42)), [42, 0, 0, 0]);
        let d = decimal::parse(b"1.5", &arena).unwrap();
        let filled = column(typ::NEWDECIMAL, 6, flag::ZEROFILL, 1);
        assert_eq!(text(filled, d), b"\x060001.5");
        assert_eq!(binary(filled, d), b"\x060001.5");
        let fixed = column(typ::DOUBLE, 10, 0, 2);
        assert_eq!(text(fixed, Value::float(1.5)), b"\x041.50");
        assert_eq!(binary(fixed, Value::float(1.5)), 1.5f64.to_le_bytes());
        let year = column(typ::YEAR, 4, 0, 0);
        assert_eq!(text(year, Value::int(0)), b"\x010");
        let of_table = Column {
            org_table: "t",
            ..year
        };
        assert_eq!(text(of_table, Value::int(0)), b"\x040000");
        assert_eq!(binary(of_table, Value::int(1999)), [0xcf, 7]);
        assert_eq!(binary(column(typ::TINY, 4, 0, 0), Value::int(-1)), [255]);
        assert_eq!(text(year, Value::NULL), [0xfb]);
    }

    #[test]
    fn times() {
        let day = column(typ::DATETIME, 26, 0, 6);
        let v = |s: &str| datetime::parse_datetime(s.as_bytes(), 6).unwrap();
        assert_eq!(binary(day, v("0000-00-00 00:00:00")), [0]);
        assert_eq!(binary(day, v("2026-12-28")), [4, 0xea, 7, 12, 28]);
        assert_eq!(
            binary(day, v("2026-12-28 01:02:03")),
            [7, 0xea, 7, 12, 28, 1, 2, 3]
        );
        assert_eq!(
            binary(day, v("2026-12-28 00:00:00.000001")),
            [11, 0xea, 7, 12, 28, 0, 0, 0, 1, 0, 0, 0]
        );
        let clock = column(typ::TIME, 17, 0, 6);
        let t = |us| datetime::time_value(us, 6);
        assert_eq!(binary(clock, t(0)), [0]);
        assert_eq!(
            binary(clock, t(-datetime::MAX_TIME)),
            [8, 1, 34, 0, 0, 0, 22, 59, 59]
        );
        assert_eq!(
            binary(clock, t(1_500_000)),
            [12, 0, 0, 0, 0, 0, 0, 0, 1, 0x20, 0xa1, 7, 0]
        );
        assert_eq!(
            text(clock, t(-datetime::MAX_TIME)),
            b"\x11-838:59:59.000000"
        );
    }

    #[test]
    fn nulls() {
        let c = Columns::new((0..9).map(|_| column(typ::TINY, 4, 0, 0)));
        let mut row = [Value::int(1); 9];
        (row[0], row[5], row[6]) = (Value::NULL, Value::NULL, Value::NULL);
        let mut out = vec![];
        c.put_binary(&row, &mut out);
        assert_eq!(out, [0, 0b1000_0100, 1, 1, 1, 1, 1, 1, 1]);
    }
}
