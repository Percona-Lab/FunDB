//! Values, decimals, dates, times, addresses and tuples compared with the Go version.

mod common;

use common::*;
use fundb_store::tuple::{self, Element};
use fundb_store::value::compare_int;
use fundb_store::{Arena, Kind, OwnedValue, Value, address, datetime, decimal};
use std::fmt::Write;

#[test]
fn values_are_like_in_go() {
    for r in records("values") {
        let v = value(&r[0]);
        let g = v.get();
        assert_eq!(show(&text(&g)), show(&r[1]), "text of {g:?}");
        assert_eq!(
            g.as_float().to_bits(),
            int(&r[2]) as u64,
            "{g:?} as a float: {}",
            g.as_float()
        );
        if v.kind != Kind::Decimal || v.s.is_empty() {
            let back: OwnedValue = serde_json::from_slice(&r[3]).unwrap();
            assert_eq!(back, v, "{}", show(&r[3]));
            let ours: serde_json::Value =
                serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
            assert_eq!(
                ours,
                serde_json::from_slice::<serde_json::Value>(&r[3]).unwrap()
            );
        } else {
            let back: OwnedValue =
                serde_json::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
            assert_eq!(back, v);
        }
        if v.kind == Kind::Float {
            assert_eq!(
                show(&g.float_text(int(&r[4]) as usize)),
                show(&r[5]),
                "{g:?} in {} characters",
                int(&r[4])
            );
        }
        let (a, b) = (value(&r[6]), value(&r[7]));
        assert_eq!(
            compare_int(&a.get(), &b.get()),
            int(&r[8]).cmp(&0),
            "{a:?} {b:?}"
        );
        if v.kind != Kind::Decimal {
            assert_eq!(g.as_number(), int(&r[9]) as u64, "{g:?}");
        }
    }
}

#[test]
fn decimals_are_like_in_go() {
    let arena = &Arena::new(1 << 30);
    for r in records("decimals") {
        let (a, b) = (value(&r[0]), value(&r[1]));
        let (a, b, scale) = (a.get(), b.get(), int(&r[2]) as u8);
        let same = |v: Value, i: usize, what: &str| {
            assert_eq!(
                v,
                value(&r[i]).get(),
                "{what} of {a:?} and {b:?}, scale {scale}"
            )
        };
        same(decimal::rescale(&a, scale, arena), 3, "rescale");
        assert_eq!(decimal::compare(&a, &b), int(&r[4]).cmp(&0), "{a:?} {b:?}");
        same(decimal::add(&a, &b, arena), 5, "sum");
        same(decimal::subtract(&a, &b, arena), 6, "difference");
        same(decimal::multiply(&a, &b, arena), 7, "product");
        same(
            decimal::divide(&a, &b, 4, arena).unwrap_or_default(),
            8,
            "quotient",
        );
        assert_eq!(decimal::digits(&a), int(&r[9]) as usize, "{a:?}");
        let parsed = decimal::parse(&r[10], arena);
        assert_eq!(parsed.is_some(), flag(&r[11]), "{}", show(&r[10]));
        assert_eq!(
            parsed.unwrap_or_default(),
            value(&r[12]).get(),
            "{}",
            show(&r[10])
        );
        let n = value(&r[13]);
        let d = decimal::from_number(&n.get(), arena);
        assert_eq!(d.is_some(), flag(&r[14]), "{n:?}");
        if let Some(d) = d {
            assert_eq!(d, value(&r[15]).get(), "{n:?}");
        }
    }
}

#[test]
fn dates_are_like_in_go() {
    for r in records("dates") {
        let (s, scale) = (&r[0][..], int(&r[1]) as u8);
        let what = || format!("{} with scale {scale}", show(s));
        let v = datetime::parse_datetime(s, scale);
        assert_eq!(
            (v.is_some(), v.unwrap_or_default()),
            (flag(&r[2]), value(&r[3]).get()),
            "{}",
            what()
        );
        let v = datetime::parse_exact_datetime(s, scale);
        assert_eq!(
            (v.is_some(), v.unwrap_or_default()),
            (flag(&r[4]), value(&r[5]).get()),
            "exact {}",
            what()
        );
        let v = datetime::parse_loose_datetime(s, scale, flag(&r[6]));
        assert_eq!(v.is_some(), flag(&r[7]), "loose {}", what());
        if let Some((v, rest)) = v {
            assert_eq!(
                (v, show(rest)),
                (value(&r[8]).get(), show(&r[9])),
                "loose {}",
                what()
            );
            assert_eq!(datetime::is_real_date(&v), flag(&r[15]), "{v:?}");
        }
        let m = value(&r[10]);
        let m = m.get();
        assert_eq!(datetime::to_date(&m), value(&r[11]).get());
        assert_eq!(datetime::time_of_day(&m), value(&r[12]).get());
        assert_eq!(datetime::to_micros(&m), int(&r[13]), "{m:?}");
        assert_eq!(
            datetime::from_micros(int(&r[13]), scale),
            value(&r[14]).get(),
            "{m:?}"
        );
    }
}

/// Texts that MySQL 9.7 reads otherwise than Go: as the number of the year, or not at all.
/// (The last second of the year 9999, rounded up, is 24:00:00 there and 00:00:00 here.)
const OTHER_IN_MYSQL: &[&str] = &[
    " 0364-01-23\n",
    " 1991-06-01\n",
    " 2023-01-04\n",
    " 2349-06-04\n",
    "1286-06-28T01:16:55.993",
    "1955-02-07T09:51:36.8054",
    "1956-09-24T05:49:17.4540",
    "1958-03-19T12:11:39.78357",
    "1969-01-18T19:06:19.079107",
    "198-05-20T19:18:48.6",
    "1992-05-16",
    "1994-01-01",
    "2006-13-3 3:14:18",
    "201-03-14T00:51:19.38",
    "2019-08-03 00:40:2269",
    "2023-01-24T22:56:12.708",
    "2023.04.07 09:16:48",
    "2034-04-04T07:38:02.168",
    "2334-8-32 1:29:49",
    "4504-09-30T19:11:28.681",
    "4808-12-18\\",
    "800501890820",
    "99450702901040.9999999",
    "9999-12-31 23:59:59.9999999",
];

#[test]
fn times_are_like_in_go() {
    for r in records("clocks") {
        let (s, scale) = (&r[0][..], int(&r[1]) as u8);
        let v = datetime::parse_clock(s, scale);
        let want = flag(&r[2]).then(|| (value(&r[4]), flag(&r[3])));
        let v = v.map(|v| (v.0.to_owned(), v.1));
        if !OTHER_IN_MYSQL.iter().any(|t| t.as_bytes() == s) {
            assert_eq!(v, want, "{} with scale {scale}", show(s));
        }
        let v = datetime::time_value(int(&r[5]), scale);
        assert_eq!(v, value(&r[6]).get());
        assert_eq!(datetime::clock_number(&v), value(&r[7]).get(), "{v:?}");
    }
}

#[test]
fn dates_as_times_are_like_in_mysql() {
    let cases = [
        ("1958-03-19 12:11:39", Some((121139, true))),
        ("1958-03-19T12:11:39", Some((1958, false))),
        ("58-3-19T1:1:3", Some((58, false))),
        ("2026-01-01", Some((2026, false))),
        ("2026-01-0112:00", Some((2026, false))),
        ("2026-01-01 12", Some((120000, true))),
        ("2026-01-01 abcdef", None),
        ("20260101121212", Some((121212, true))),
        ("590422225622.5", Some((225623, true))),
        ("19590422T225622", Some((225622, true))),
        ("1959042222562.5", None),
        ("12345678.1234567", None),
    ];
    for (text, want) in cases {
        let v = datetime::parse_clock(text.as_bytes(), 0);
        let v = v.map(|(v, exact)| (datetime::clock_number(&v).as_int(), exact));
        assert_eq!(v, want, "{text}");
    }
}

#[test]
fn addresses_are_like_in_go() {
    let arena = &Arena::new(1 << 30);
    for r in records("addresses") {
        let v = value(&r[0]);
        assert_eq!(show(&text(&v.get())), show(&r[1]));
        assert_eq!(address::bytes(&v.get()), r[2], "{v:?}");
        let p = address::parse(Kind::from_number(int(&r[3]) as u8).unwrap(), &r[4], arena);
        assert_eq!(p.is_some(), flag(&r[5]), "{}", show(&r[4]));
        assert_eq!(p.unwrap_or_default(), value(&r[6]).get(), "{}", show(&r[4]));
        let p = address::from_bytes(Kind::Uuid, &r[7], arena);
        assert_eq!(
            (p.is_some(), p.unwrap_or_default()),
            (flag(&r[8]), value(&r[9]).get()),
            "{:x?}",
            r[7]
        );
    }
}

fn describe(list: &[Element]) -> String {
    let mut out = String::new();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    for e in list {
        match e {
            Element::Nil => write!(out, "nil"),
            Element::Bytes(b) => write!(out, "b{}", hex(b)),
            Element::Text(b) => write!(out, "s{}", hex(b)),
            Element::Int(n) => write!(out, "{n}"),
            Element::Uint(n) => write!(out, "{n}"),
            Element::Num(n) => {
                let arena = Arena::new(1000);
                let v = decimal::decimal(n, 0, &arena);
                write!(out, "{}", String::from_utf8(text(&v)).unwrap())
            }
            Element::Float(f) => write!(out, "f{:x}", f.to_bits()),
            Element::Double(f) => write!(out, "d{:x}", f.to_bits()),
            Element::Bool(b) => write!(out, "{b}"),
            Element::Uuid(b) => write!(out, "u{}", hex(b)),
            Element::Versionstamp(b) => write!(out, "v{}", hex(b)),
            Element::Nested(list) => write!(out, "( {})", describe(list)),
        }
        .unwrap();
        out.push(' ');
    }
    out
}

#[test]
fn tuples_are_like_in_go() {
    let (mut taken, mut refused) = (0, 0);
    for r in records("tuples") {
        match tuple::unpack(&r[0]) {
            Ok(list) if flag(&r[1]) => assert_eq!(
                describe(&list),
                String::from_utf8_lossy(&r[2]),
                "{:x?}",
                r[0]
            ),
            Ok(list) => taken += (describe(&list) != String::from_utf8_lossy(&r[2])) as usize,
            Err(_) if flag(&r[3]) => refused += flag(&r[1]) as usize,
            Err(_) => panic!("{:x?} is {}", r[0], show(&r[2])),
        }
    }
    println!(
        "damaged tuples: {taken} that Go refuses are taken, {refused} that Go takes are refused"
    );
}
