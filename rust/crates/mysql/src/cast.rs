//! CAST, CONVERT, BINARY and COLLATE.

use crate::convert::{assign, nearest};
use crate::error::{error, unsupported};
use crate::expr::{Build, Expr, Node, Origin, same};
use crate::front::{Cx, Front, conversion, truncated};
use crate::types::{Document, Firm, MAX_PACKET, Type};
use crate::value::{
    self, bits, check_as, check_number, entire, leading, number_in, of_whole, printable, to_number,
    trim,
};
use fundb_collate::Collation;
use fundb_engine::Result;
use fundb_parser::{FieldType, mysql};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::{Arena, Kind, Value, datetime, decimal};

impl Build {
    pub fn collate(&mut self, e: Expr, name: &str) -> Result<Expr> {
        let lower = name.to_ascii_lowercase();
        let mismatch = |set: &str| {
            error(
                1253,
                format!("COLLATION '{name}' is not valid for CHARACTER SET '{set}'"),
            )
        };
        match Collation::named(&lower) {
            _ if lower == "binary" && e.t.kind == Kind::Bytes => Ok(e),
            _ if lower == "binary" => Err(mismatch("utf8mb4")),
            _ if e.t.kind == Kind::Bytes => Err(mismatch("binary")),
            None => Err(unsupported(format!("the collation {name}"))),
            Some(c) => {
                let e = self.as_text(e);
                let mut e = self.recollated(e, c);
                e.t.firm = Firm::Explicit;
                Ok(e)
            }
        }
    }

    pub fn as_text(&self, e: Expr) -> Expr {
        if e.t.kind == Kind::String {
            return e;
        }
        let t = Type {
            not_null: e.t.not_null,
            collation: match e.t.kind {
                Kind::Json => Collation::BinaryPad,
                _ if e.t.compares_as_text() => e.t.collation,
                _ => self.text,
            },
            ..Type::of(Kind::String).length(e.t.chars())
        };
        if e.t.is_year() && e.column().is_some() {
            return self.strict(t, four_digits, vec![e]);
        }
        self.strict(
            t,
            |_, arena, a| Ok(Value::string(a[0].text(arena))),
            vec![e],
        )
    }

    pub fn as_bytes(&self, e: Expr) -> Expr {
        if e.t.kind == Kind::Bytes {
            return e;
        }
        let mut length = e.t.chars();
        if e.t.kind == Kind::String && !matches!(e.node, Node::Const(_)) {
            length = length.saturating_mul(4); // characters have up to four bytes
        }
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Bytes).length(length)
        };
        self.strict(t, |_, arena, a| Ok(Value::bytes(a[0].text(arena))), vec![e])
    }

    /// A text that is used as an integer: the one at its start, with a warning about the rest.
    pub fn as_whole(&self, e: Expr) -> Expr {
        let e = match e.t.kind {
            Kind::Json => self.from_json(e, ColumnType::BigInt),
            _ => self.in_range(self.counted(self.unwritten(self.chosen(e)))),
        };
        if !e.t.is_text() && e.t.kind != Kind::Json {
            return e;
        }
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Int)
        };
        let f = match e.origin {
            Origin::Silent => whole_silently,
            _ => whole_of,
        };
        self.strict(t, f, vec![e])
    }

    /// The bits of one of several integers.
    pub fn chosen(&self, e: Expr) -> Expr {
        if e.origin != Origin::Choice {
            return e;
        }
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Int)
        };
        let f: fundb_engine::Function = |_, _, a| {
            let n = of_whole(&decimal::unscaled(&a[0]));
            Ok(n.map_or(Value::NULL, |n| Value::int(n.n as i64)))
        };
        self.strict(t, f, vec![e])
    }

    /// A date or time that a function wrote as text counts as the number of its digits.
    pub fn unwritten(&self, e: Expr) -> Expr {
        let text = crate::functions::text_of_time(self);
        let is_time = (e.t.kind, e.t.width, e.t.length) == (text.kind, text.width, text.length);
        if !is_time || e.column().is_some() {
            return e;
        }
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Float)
        };
        let f: fundb_engine::Function = |_, arena, a| {
            let s = a[0].text(arena);
            let time = match s.contains(&b'-') && !s.starts_with(b"-") {
                true => datetime::parse_loose_datetime(s, 6, true).map(|p| match s.len() {
                    ..=10 => datetime::to_date(&p.0),
                    _ => p.0,
                }),
                false => datetime::parse_clock(s, 6).map(|p| p.0),
            };
            let n = time.map_or(0.0, |v| to_number(&v, arena).as_float());
            Ok(Value::float(n))
        };
        self.strict(t, f, vec![e])
    }

    /// A DOUBLE that was computed has to fit where an integer is needed.
    pub fn in_range(&self, e: Expr) -> Expr {
        let read = e.column().is_some() || e.known().is_some() || matches!(e.node, Node::Case(..));
        if e.t.kind != Kind::Float || read {
            return e;
        }
        let f: fundb_engine::Function = |_, _, a| match a[0].as_float() {
            f if f.abs() > i64::MAX as f64 => Err(crate::error::out_of_range("BIGINT")),
            _ => Ok(a[0]),
        };
        self.strict(e.t, f, vec![e])
    }

    /// A text that is used as a number, with a warning if it is none. With `exact` it counts as
    /// a DECIMAL.
    pub fn as_number(&self, e: Expr, exact: bool) -> Expr {
        if e.t.kind == Kind::Json {
            let to = match exact {
                true => ColumnType::Decimal,
                false => ColumnType::Double,
            };
            return self.from_json(e, to);
        }
        let e = self.counted(self.unwritten(e));
        if !e.t.is_text() {
            return e;
        }
        if e.origin == Origin::Silent && !exact {
            return self.plain_number(e);
        }
        let f = if exact {
            checked::<true>
        } else {
            checked::<false>
        };
        self.strict(e.t, f, vec![e])
    }

    /// `text` is the expression in the statement, for errors.
    /// Bytes as the text that they are in utf8mb4, or NULL if they are none.
    pub fn valid_text(&self, e: Expr) -> Expr {
        let t = Type {
            kind: Kind::String,
            collation: self.text,
            ..e.t.nullable()
        };
        self.strict(t, characters, vec![e])
    }

    /// Bytes as the text that they are in utf8mb4, which is an error if they are none.
    pub fn must_be_text(&self, e: Expr) -> Expr {
        let t = Type {
            kind: Kind::String,
            collation: self.text,
            ..e.t
        };
        self.strict(t, must_be_text, vec![e])
    }

    /// The first bytes of a value, with zeros after them if there are not so many.
    pub fn fixed_bytes(&self, e: Expr, n: u32) -> Expr {
        let e = if e.t.is_year() { self.as_text(e) } else { e };
        let t = Type {
            not_null: e.t.not_null && n as usize <= MAX_PACKET,
            ..Type::of(Kind::Bytes).length(n)
        };
        self.strict(t, fixed_bytes, vec![e, Expr::info(n as i64)])
    }

    pub fn cast(&mut self, e: Expr, to: &FieldType, text: &str) -> Result<Expr> {
        let e = match to.get_type() {
            mysql::TYPE_JSON if self.modes.is_maria() => {
                return crate::functions::maria_cast(self, e);
            }
            mysql::TYPE_JSON => return Ok(crate::functions::to_json(self, e)),
            mysql::TYPE_NEW_DECIMAL | mysql::TYPE_DOUBLE => self.extracted(e),
            _ if e.t.kind == Kind::Json => self.part_for(e, to),
            mysql::TYPE_LONGLONG => self.in_range(self.unwritten(self.chosen(e))),
            _ => e,
        };
        let (length, scale) = (to.get_flen().max(0), to.get_decimal().max(0));
        let unsigned = to.has_flag(mysql::UNSIGNED_FLAG);
        let precise = || {
            error(
                1426,
                format!("Too-big precision {scale} specified for 'CAST'. Maximum is 6."),
            )
        };
        let mut c = Column {
            length: length as u32,
            scale: scale.min(255) as u8,
            ..Column::default()
        };
        match to.get_type() {
            mysql::TYPE_LONGLONG => (c.kind, c.unsigned) = (ColumnType::BigInt, unsigned),
            mysql::TYPE_NEW_DECIMAL => {
                c.kind = ColumnType::Decimal;
                if c.length == 0 {
                    c.length = 10;
                }
                let (most, digits) = (decimal::MAX_SCALE as i64, decimal::MAX_DIGITS as i64);
                if scale > most {
                    return Err(error(
                        1425,
                        format!(
                            "Too big scale {scale} specified for column '{text}'. Maximum is {most}."
                        ),
                    ));
                }
                if length > digits {
                    return Err(error(
                        1426,
                        format!(
                            "Too-big precision {length} specified for '{text}'. Maximum is {digits}."
                        ),
                    ));
                }
                if scale > c.length as i64 {
                    return Err(error(
                        1427,
                        "For float(M,D), double(M,D) or decimal(M,D), M must be >= D (column '').",
                    ));
                }
            }
            mysql::TYPE_DATE => (c.kind, c.scale) = (ColumnType::Date, 0),
            mysql::TYPE_DATETIME | mysql::TYPE_DURATION if scale > 6 => return Err(precise()),
            mysql::TYPE_DATETIME => c.kind = ColumnType::Datetime,
            mysql::TYPE_DURATION => c.kind = ColumnType::Time,
            mysql::TYPE_VAR_STRING | mysql::TYPE_STRING => {
                let mut e = self.cast_text(e, to, text)?;
                e.t.document = Document::No;
                return Ok(e);
            }
            mysql::TYPE_YEAR => (c.kind, c.unsigned) = (ColumnType::Year, true),
            mysql::TYPE_FLOAT | mysql::TYPE_DOUBLE => {
                let t = Type {
                    not_null: e.t.not_null,
                    short: to.get_type() == mysql::TYPE_FLOAT,
                    ..Type::of(Kind::Float)
                };
                let f = if t.short {
                    float::<true>
                } else {
                    float::<false>
                };
                return Ok(match e.origin {
                    Origin::Silent => self.given(e, t),
                    _ => self.strict(t, f, vec![e]),
                });
            }
            _ => return Err(unsupported("CAST to this type")),
        }
        let mut t = Type::of_column(&c);
        t.not_null = e.t.not_null && matches!(c.kind, ColumnType::BigInt | ColumnType::Decimal);
        if c.kind != ColumnType::Year {
            t.width = None;
        }
        let args = vec![
            e,
            Expr::info(c.kind as i64 | (c.unsigned as i64) << 8 | (c.scale as i64) << 16),
            Expr::info(c.length as i64),
            Expr::constant(&Value::string(text.as_bytes())),
        ];
        Ok(self.strict(t, converted, args))
    }

    /// A document as what can be cast to another type.
    fn part_for(&self, e: Expr, to: &FieldType) -> Expr {
        let to = match to.get_type() {
            mysql::TYPE_LONGLONG | mysql::TYPE_YEAR => ColumnType::BigInt,
            mysql::TYPE_NEW_DECIMAL => ColumnType::Decimal,
            mysql::TYPE_DATE => ColumnType::Date,
            mysql::TYPE_DATETIME => ColumnType::Datetime,
            mysql::TYPE_DURATION => ColumnType::Time,
            mysql::TYPE_FLOAT | mysql::TYPE_DOUBLE => ColumnType::Double,
            _ => return self.as_text(e),
        };
        self.from_json(e, to)
    }

    fn cast_text(&mut self, e: Expr, to: &FieldType, text: &str) -> Result<Expr> {
        let set = to.get_charset().as_str().to_ascii_lowercase();
        let is_binary = set == "binary";
        let by_code = to.get_type() == mysql::TYPE_VAR_STRING
            && to.has_flag(mysql::BINARY_FLAG)
            && to.get_flen() >= 0;
        let binary = is_binary && !by_code;
        let mut e = e;
        if !is_binary && e.t.kind == Kind::Bytes {
            e = self.strict(e.t.nullable(), characters, vec![e]);
        }
        let n = to.get_flen();
        if n > u32::MAX as i64 {
            return Err(error(
                1439,
                format!("Display width out of range for column '{text}' (max = 4294967295)"),
            ));
        }
        if n >= 0 && binary {
            e = self.fixed_bytes(e, n as u32);
        } else if n >= 0 {
            let t = Type {
                not_null: e.t.not_null && n as usize <= MAX_PACKET,
                ..Type::of(Kind::String).length(n as u32)
            };
            e = self.strict(t, fixed_text, vec![e, Expr::info(n)]);
        }
        if binary {
            return Ok(self.as_bytes(e));
        }
        if !matches!(&set[..], "" | "binary" | "utf8mb4" | "utf8" | "utf8mb3") {
            let set = Expr::constant(&Value::string(set.as_bytes()));
            return crate::functions::using(self, e, set);
        }
        let e = self.as_text(e);
        let c = if by_code {
            Collation::BinaryPad
        } else {
            self.text
        };
        let mut e = self.recollated(e, c);
        e.t.firm = Firm::Implicit;
        if e.column().is_some() {
            e = self.call(e.t, same, vec![e]);
        }
        Ok(e)
    }
}

/// The text of a year, also of 0.
fn four_digits<'a>(_: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let text = format!("{:04}", a[0].n);
    Ok(Value::string(arena.copy(text.as_bytes())?))
}

fn float<'a, const SHORT: bool>(
    cx: &mut Cx,
    arena: &'a Arena,
    a: &[Value<'a>],
) -> Result<Value<'a>> {
    check_number(cx, &a[0])?;
    let f = to_number(&a[0], arena).as_float();
    let v = Value::float_of_column(f, SHORT);
    if f.is_finite() && !v.as_float().is_finite() {
        return Err(crate::error::out_of_range("DOUBLE"));
    }
    Ok(v)
}

/// Bytes that are to be text, unless they are none.
fn characters<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let s = a[0].text(arena);
    let Err(e) = std::str::from_utf8(s) else {
        return Ok(Value::string(s));
    };
    let bad: String = s[e.valid_up_to()..]
        .iter()
        .take(3)
        .map(|b| format!("{b:02X}"))
        .collect();
    cx.warn(1300, format!("Invalid utf8mb4 character string: '{bad}'"));
    Ok(Value::NULL)
}

fn must_be_text<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    if std::str::from_utf8(a[0].s).is_ok() {
        return Ok(Value::string(a[0].s));
    }
    let bytes = value::in_warning(&a[0]);
    let text = format!("Cannot convert string '{bytes}' from binary to utf8mb4");
    Err(error(3854, text))
}

fn fixed_text<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (s, n) = (a[0].text(arena), a[1].n as usize);
    let end = (0..s.len()).filter(|&i| s[i] & 0xc0 != 0x80).nth(n);
    if let Some(end) = end {
        truncated(cx, &format!("CHAR({n})"), &Value::string(s))?;
        return Ok(Value::string(&s[..end]));
    }
    Ok(Value::string(s))
}

fn fixed_bytes<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let (s, n) = (a[0].text(arena), a[1].n as usize);
    if s.len() > n {
        truncated(cx, &format!("BINARY({n})"), &a[0])?;
        return Ok(Value::bytes(&s[..n]));
    }
    if n > MAX_PACKET {
        cx.warn(1301, format!("Result of cast_as_binary() was larger than max_allowed_packet ({MAX_PACKET}) - truncated"));
        return Ok(Value::NULL);
    }
    let out = arena.zeroed(n)?;
    out[..s.len()].copy_from_slice(s);
    Ok(Value::bytes(out))
}

const KINDS: [ColumnType; 6] = [
    ColumnType::BigInt,
    ColumnType::Decimal,
    ColumnType::Date,
    ColumnType::Datetime,
    ColumnType::Time,
    ColumnType::Year,
];

/// Casts to what a column of some type can have. The arguments after the value are the type.
fn converted<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let kind = a[1].n as u8;
    let kind = KINDS.into_iter().find(|&k| k as u8 == kind);
    let c = Column {
        kind: kind.unwrap_or_default(),
        unsigned: a[1].n >> 8 & 1 != 0,
        scale: (a[1].n >> 16) as u8,
        length: a[2].n as u32,
        ..Column::default()
    };
    let f = cx.front::<Front>()?;
    let mut v = a[0];
    let is_date = matches!(c.kind, ColumnType::Date | ColumnType::Datetime);
    if v.kind == Kind::Time && is_date {
        v = value::today(&v, f.now, 6);
    }
    if f.modes.truncate && matches!(c.kind, ColumnType::Time | ColumnType::Datetime) {
        v = crate::convert::cut_fraction(&v, c.scale, arena);
    }
    match c.kind {
        ColumnType::Time if v.is_text() => {
            let parsed = datetime::parse_clock(v.s, c.scale);
            if !parsed.is_some_and(|p| p.1) {
                truncated(cx, "time", &v)?;
            }
            return Ok(parsed.map_or(Value::NULL, |p| p.0));
        }
        ColumnType::Year => return year(cx, &c, v, arena),
        ColumnType::BigInt => match integer(cx, &c, v, arena)? {
            Whole::Done(v) => return Ok(v),
            Whole::Rest(rest) => v = rest,
        },
        ColumnType::Decimal if v.is_text() && !entire(v.s, true) => {
            truncated(cx, "DECIMAL", &v)?;
            v = number_in(&v, arena);
        }
        _ if is_date && v.is_text() => return date(cx, &c, &v),
        _ if is_date && v.is_time() && f.modes.refuse(&v) => return Ok(Value::NULL),
        // The time of the day is cut off. An assignment would round it.
        ColumnType::Date if v.kind == Kind::Datetime => return Ok(datetime::to_date(&v)),
        _ => {}
    }
    let is_number = v.is_integer() || matches!(v.kind, Kind::Decimal | Kind::Float);
    let zero = is_date && f.modes.no_zero_date && is_number && !value::truth(&v);
    if !zero && let Ok(v) = assign(&c, &v, 1, arena) {
        return Ok(v);
    }
    if is_date && is_number {
        let text = format!("Incorrect datetime value: '{}'", value::in_warning(&v));
        conversion(cx, text)?;
    }
    if is_date || c.kind == ColumnType::Time {
        return Ok(Value::NULL);
    }
    if c.kind == ColumnType::Decimal {
        out_of_range(cx, a[3].s)?;
    }
    nearest(&c, &v, arena)
}

fn out_of_range(cx: &mut Cx, name: &[u8]) -> Result<()> {
    let name = String::from_utf8_lossy(name);
    let text = format!("Out of range value for column '{name}' at row 1");
    let f = cx.front::<Front>()?;
    if f.changing && f.modes.strict {
        return Err(error(1264, text));
    }
    cx.warn(1264, text);
    Ok(())
}

fn date<'a>(cx: &mut Cx, c: &Column, v: &Value<'a>) -> Result<Value<'a>> {
    let m = &cx.front::<Front>()?.modes;
    let parsed =
        datetime::parse_loose_datetime(v.s, c.scale, m.invalid_dates).filter(|(d, _)| !m.refuse(d));
    let Some((d, rest)) = parsed else {
        if c.kind == ColumnType::Date {
            truncated(cx, "date", v)?;
        } else {
            let text = format!("Incorrect datetime value: '{}'", printable(v.s));
            conversion(cx, text)?;
        }
        return Ok(Value::NULL);
    };
    let only_date = c.kind == ColumnType::Date;
    if !trim(rest).is_empty() {
        truncated(cx, if only_date { "date" } else { "datetime" }, v)?;
    }
    Ok(if only_date { datetime::to_date(&d) } else { d })
}

fn year<'a>(cx: &mut Cx, c: &Column, v: Value<'a>, arena: &'a Arena) -> Result<Value<'a>> {
    let whole = v;
    let mut v = v;
    if v.is_text() {
        let s = trim(v.s);
        let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits < s.len() || s.is_empty() {
            truncated(cx, "YEAR", &whole)?;
        }
        if digits == 0 {
            return Ok(Value::NULL);
        }
        v = Value::string(&s[..digits]);
    } else if v.kind == Kind::Float {
        v = Value::float(v.as_float().round_ties_even());
    } else if matches!(v.kind, Kind::Date | Kind::Datetime) {
        v = Value::int(datetime::fields(&v)[0]);
        if (1..1901).contains(&v.as_int()) {
            truncated(cx, "YEAR", &whole)?;
            return Ok(Value::NULL);
        }
    }
    match assign(c, &v, 1, arena) {
        Ok(v) => Ok(v),
        Err(_) => {
            truncated(cx, "YEAR", &whole)?;
            Ok(Value::NULL)
        }
    }
}

fn whole_of<'a>(cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(match integer(cx, &Column::default(), a[0], arena)? {
        Whole::Done(v) => v,
        Whole::Rest(v) => Value::int(bits(&v, arena) as i64),
    })
}

fn whole_silently<'a>(_: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::int(leading(a[0].s).0 as i64))
}

fn checked<'a, const EXACT: bool>(cx: &mut Cx, _: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
    let kind = if EXACT { "DECIMAL" } else { "DOUBLE" };
    check_as(cx, kind, &a[0])?;
    Ok(a[0])
}

enum Whole<'a> {
    Done(Value<'a>),
    /// What is to be stored in a BIGINT.
    Rest(Value<'a>),
}

fn integer<'a>(cx: &mut Cx, c: &Column, v: Value<'a>, arena: &'a Arena) -> Result<Whole<'a>> {
    let mut v = v;
    if v.kind == Kind::Bytes && v.scale == 1 {
        v = Value::uint(bits(&v, arena)); // a hexadecimal number
    }
    if v.kind == Kind::Uint && !c.unsigned {
        return Ok(Whole::Done(Value::int(v.n as i64)));
    }
    if v.is_text() {
        let (n, all) = leading(v.s);
        if !all {
            truncated(cx, "INTEGER", &v)?;
        }
        return Ok(Whole::Done(match c.unsigned {
            true => Value::uint(n),
            false => Value::int(n as i64),
        }));
    }
    if v.kind == Kind::Float {
        let n = crate::functions::integer(cx, &v, arena)?;
        return Ok(Whole::Done(match c.unsigned {
            true => Value::uint(n),
            false => Value::int(n as i64),
        }));
    }
    if c.unsigned && to_number(&v, arena).as_float() < 0.0 {
        return Ok(Whole::Done(Value::uint(bits(&v, arena))));
    }
    Ok(Whole::Rest(v))
}
