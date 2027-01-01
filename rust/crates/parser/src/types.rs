//! The type of a column, a cast or a literal.

use crate::base::{Arg, Str, Value, float_g, format_go, join};
use crate::mysql::{self, *};
use crate::{GeometryType, RestoreCtx, RestoreFlags};

/// A length that is not given.
pub const UNSPECIFIED_LENGTH: i64 = -1;

/// The type of a column, a cast or a literal.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FieldType {
    tp: u8,
    subtype: u8,
    array: bool,
    flag: u64,
    flen: i64,
    decimal: i64,
    charset: Str,
    collate: Str,
    elems: Vec<Str>,
    elems_binary: Vec<bool>,
}

impl FieldType {
    pub fn new(tp: u8) -> Self {
        Self {
            tp,
            flen: UNSPECIFIED_LENGTH,
            decimal: UNSPECIFIED_LENGTH,
            ..Self::default()
        }
    }

    /// The type that a literal has when nothing else is given.
    pub fn of_value(v: &Value, charset: &str, collate: &str) -> Self {
        let (tp, flag, flen, decimal) = match v {
            Value::Null => (TYPE_NULL, 0, 0, 0),
            Value::Bool(_) => (TYPE_LONGLONG, IS_BOOLEAN_FLAG, 1, 0),
            Value::Int(n) => (
                TYPE_LONGLONG,
                0,
                digits(n.unsigned_abs()) + i64::from(*n < 0),
                0,
            ),
            Value::Uint(n) => (TYPE_LONGLONG, UNSIGNED_FLAG, digits(*n), 0),
            Value::Float(x) => (TYPE_DOUBLE, 0, format!("{x}").len() as i64, -1),
            Value::Decimal(s) => (
                TYPE_NEW_DECIMAL,
                0,
                s.len() as i64,
                s.split_once('.').map_or(0, |(_, f)| f.len() as i64),
            ),
            Value::Str(s) => {
                return Self {
                    tp: TYPE_VAR_STRING,
                    flen: s.len() as i64,
                    decimal: -1,
                    charset: charset.into(),
                    collate: collate.into(),
                    ..Self::default()
                };
            }
            Value::Hex(b) => (TYPE_VAR_STRING, UNSIGNED_FLAG, b.len() as i64 * 3, 0),
            Value::Bit(b) => (TYPE_VAR_STRING, 0, b.len() as i64, 0),
        };
        let binary = Str::from_static("binary");
        Self {
            tp,
            flag: flag | BINARY_FLAG,
            flen,
            decimal,
            charset: binary.clone(),
            collate: binary,
            ..Self::default()
        }
    }

    /// An array has the type JSON.
    pub fn get_type(&self) -> u8 {
        if self.array {
            return TYPE_JSON;
        }
        self.tp
    }

    pub fn set_type(&mut self, tp: u8) {
        self.tp = tp;
        self.array = false;
        self.subtype = 0;
    }

    pub fn get_flag(&self) -> u64 {
        self.flag
    }

    pub fn has_flag(&self, flag: u64) -> bool {
        self.flag & flag != 0
    }

    pub fn set_flag(&mut self, flag: u64) {
        self.flag = flag;
    }

    pub fn add_flag(&mut self, flag: u64) {
        self.flag |= flag;
    }

    pub fn del_flag(&mut self, flag: u64) {
        self.flag &= !flag;
    }

    /// The length, or -1.
    pub fn get_flen(&self) -> i64 {
        self.flen
    }

    pub fn set_flen(&mut self, n: i64) {
        self.flen = n;
    }

    /// Digits behind the point, or -1.
    pub fn get_decimal(&self) -> i64 {
        self.decimal
    }

    pub fn set_decimal(&mut self, n: i64) {
        self.decimal = n;
    }

    pub fn get_charset(&self) -> &Str {
        &self.charset
    }

    pub fn set_charset(&mut self, s: impl crate::base::Bytes) {
        self.charset = Str::new_from(s);
    }

    pub fn get_collate(&self) -> &Str {
        &self.collate
    }

    pub fn set_collate(&mut self, s: impl crate::base::Bytes) {
        self.collate = Str::new_from(s);
    }

    /// The values of ENUM and SET.
    pub fn get_elems(&self) -> &[Str] {
        &self.elems
    }

    pub fn set_elems(&mut self, v: Vec<Str>) {
        self.elems = v;
    }

    /// Whether the value with number i was written as a binary literal.
    pub fn elem_is_binary(&self, i: usize) -> bool {
        self.elems_binary.get(i).copied().unwrap_or(false)
    }

    pub(crate) fn push_elem(&mut self, s: Str, binary: bool) {
        self.elems.push(s);
        if binary {
            self.elems_binary.resize(self.elems.len() - 1, false);
            self.elems_binary.push(true);
        }
    }

    /// Fills up the marks of binary literals when there are any.
    pub(crate) fn finish_elems(&mut self) {
        if !self.elems_binary.is_empty() {
            self.elems_binary.resize(self.elems.len(), false);
        }
    }

    pub fn is_array(&self) -> bool {
        self.array
    }

    pub fn set_array(&mut self, b: bool) {
        self.array = b;
    }

    pub fn set_geometry_type(&mut self, g: GeometryType) {
        self.subtype = g as u8;
    }

    pub fn get_geometry_type(&self) -> GeometryType {
        GeometryType::from_number(i64::from(self.subtype))
    }

    /// The name of the type without length, such as varbinary, text or point.
    pub fn type_str(&self) -> String {
        if self.tp == TYPE_GEOMETRY {
            return geometry_name(self.get_geometry_type()).to_string();
        }
        type_to_str(self.get_type(), &self.charset.as_str())
    }

    /// The type as SHOW CREATE TABLE gives it, without attributes.
    pub fn compact_str(&self) -> String {
        let (flen, decimal) = default_length(self.get_type());
        let given =
            self.decimal != decimal && self.decimal != 0 && self.decimal != UNSPECIFIED_LENGTH;
        let show_flen = if self.flen == UNSPECIFIED_LENGTH {
            flen
        } else {
            self.flen
        };
        let show_decimal = if self.decimal == UNSPECIFIED_LENGTH {
            decimal
        } else {
            self.decimal
        };
        let suffix = match self.get_type() {
            TYPE_ENUM | TYPE_SET => {
                let v: Vec<Str> = self
                    .elems
                    .iter()
                    .map(|e| Str::new_from(output_format(&e.as_str()).as_str()))
                    .collect();
                format!("('{}')", join(&v, "','"))
            }
            TYPE_TIMESTAMP | TYPE_DATETIME | TYPE_DURATION if given => format!("({show_decimal})"),
            TYPE_DOUBLE | TYPE_FLOAT if given => format!("({show_flen},{show_decimal})"),
            TYPE_NEW_DECIMAL => format!("({show_flen},{show_decimal})"),
            TYPE_BIT | TYPE_VARCHAR | TYPE_STRING | TYPE_VAR_STRING | TYPE_TINY | TYPE_SHORT
            | TYPE_INT24 | TYPE_LONG | TYPE_LONGLONG => {
                format!("({show_flen})")
            }
            TYPE_YEAR => format!("({})", self.flen),
            TYPE_TIDB_VECTOR_FLOAT32 if self.flen != UNSPECIFIED_LENGTH => {
                format!("({})", self.flen)
            }
            TYPE_NULL => "(0)".to_string(),
            _ => String::new(),
        };
        self.type_str() + &suffix
    }

    pub(crate) fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), crate::Error> {
        ctx.write_key_word(self.type_str().as_str());
        let (mut precision, mut scale) = (UNSPECIFIED_LENGTH, UNSPECIFIED_LENGTH);
        match self.get_type() {
            TYPE_ENUM | TYPE_SET => {
                ctx.write_plain("(");
                for (i, e) in self.elems.iter().enumerate() {
                    if i != 0 {
                        ctx.write_plain(",");
                    }
                    ctx.write_string(e);
                }
                ctx.write_plain(")");
            }
            TYPE_TIMESTAMP | TYPE_DATETIME | TYPE_DURATION => precision = self.decimal,
            TYPE_UNSPECIFIED | TYPE_FLOAT | TYPE_DOUBLE | TYPE_NEW_DECIMAL => {
                (precision, scale) = (self.flen, self.decimal)
            }
            _ => precision = self.flen,
        }
        if precision != UNSPECIFIED_LENGTH {
            ctx.write_plain(format_go("(%d", &[Arg::I(precision)]));
            if scale != UNSPECIFIED_LENGTH {
                ctx.write_plain(format_go(",%d", &[Arg::I(scale)]));
            }
            ctx.write_plain(")");
        }
        if self.has_flag(UNSIGNED_FLAG) {
            ctx.write_key_word(" UNSIGNED");
        }
        if self.has_flag(ZEROFILL_FLAG) {
            ctx.write_key_word(" ZEROFILL");
        }
        if self.has_flag(BINARY_FLAG) && self.charset != "binary" {
            ctx.write_key_word(" BINARY");
        }
        if is_char(self.get_type()) || is_blob(self.tp) {
            if !self.charset.is_empty() && self.charset != "binary" {
                ctx.write_key_word(" CHARACTER SET ");
                ctx.write_key_word(&self.charset);
            }
            if !self.collate.is_empty() && self.collate != "binary" {
                ctx.write_key_word(" COLLATE ");
                ctx.write_plain(&self.collate);
            }
        }
        Ok(())
    }

    pub(crate) fn restore_as_cast_type(&self, ctx: &mut RestoreCtx, explicit_charset: bool) {
        let key = ctx.flags.has(RestoreFlags::RESTORE_FOR_EXPRESSION_KEY);
        match self.tp {
            TYPE_VAR_STRING | TYPE_STRING => {
                let binary = self.charset == "binary" && self.collate == "binary";
                let as_binary = binary && (!key || self.tp == TYPE_STRING);
                ctx.write_key_word(if as_binary { "BINARY" } else { "CHAR" });
                if self.flen != UNSPECIFIED_LENGTH {
                    ctx.write_plain(format_go("(%d)", &[Arg::I(self.flen)]));
                }
                if !explicit_charset {
                    if binary && !as_binary {
                        ctx.write_key_word(" BINARY");
                    }
                } else {
                    if !as_binary && self.has_flag(BINARY_FLAG) {
                        ctx.write_key_word(" BINARY");
                    }
                    if key || self.charset != "binary" && self.charset != "utf8mb4" {
                        ctx.write_key_word(" CHARSET ");
                        ctx.write_key_word(&self.charset);
                    }
                }
            }
            TYPE_DATE => ctx.write_key_word("DATE"),
            TYPE_DATETIME | TYPE_DURATION => {
                ctx.write_key_word(if self.tp == TYPE_DATETIME {
                    "DATETIME"
                } else {
                    "TIME"
                });
                if self.decimal > 0 {
                    ctx.write_plain(format_go("(%d)", &[Arg::I(self.decimal)]));
                }
            }
            TYPE_NEW_DECIMAL => {
                ctx.write_key_word("DECIMAL");
                if self.flen > 0 && self.decimal > 0 {
                    ctx.write_plain(format_go(
                        "(%d, %d)",
                        &[Arg::I(self.flen), Arg::I(self.decimal)],
                    ));
                } else if self.flen > 0 {
                    ctx.write_plain(format_go("(%d)", &[Arg::I(self.flen)]));
                }
            }
            TYPE_LONGLONG => ctx.write_key_word(if self.has_flag(UNSIGNED_FLAG) {
                "UNSIGNED"
            } else {
                "SIGNED"
            }),
            TYPE_JSON => ctx.write_key_word("JSON"),
            TYPE_DOUBLE => ctx.write_key_word("DOUBLE"),
            TYPE_FLOAT => ctx.write_key_word("FLOAT"),
            TYPE_YEAR => ctx.write_key_word("YEAR"),
            TYPE_TIDB_VECTOR_FLOAT32 => {
                ctx.write_key_word("VECTOR");
                if key && self.flen != UNSPECIFIED_LENGTH {
                    ctx.write_plain(format_go("(%d)", &[Arg::I(self.flen)]));
                }
            }
            TYPE_GEOMETRY => ctx.write_key_word(geometry_name(self.get_geometry_type())),
            _ => {}
        }
        if self.array {
            ctx.write_plain(" ");
            ctx.write_key_word("ARRAY");
        }
    }
}

fn geometry_name(g: GeometryType) -> &'static str {
    [
        "geometry",
        "point",
        "linestring",
        "polygon",
        "multipoint",
        "multilinestring",
        "multipolygon",
        "geomcollection",
    ]
    .get(g as usize)
    .unwrap_or(&"")
}

fn digits(n: u64) -> i64 {
    i64::from(n.checked_ilog10().unwrap_or(0)) + 1
}

pub(crate) fn is_blob(tp: u8) -> bool {
    matches!(
        tp,
        TYPE_TINY_BLOB | TYPE_MEDIUM_BLOB | TYPE_BLOB | TYPE_LONG_BLOB
    )
}

pub(crate) fn is_char(tp: u8) -> bool {
    matches!(tp, TYPE_STRING | TYPE_VARCHAR)
}

/// The name of a type. With the character set binary, text becomes blob and char becomes binary.
pub fn type_to_str(tp: u8, charset: &str) -> String {
    let s = match tp {
        TYPE_BIT => "bit",
        TYPE_BLOB => "text",
        TYPE_DATE => "date",
        TYPE_DATETIME => "datetime",
        TYPE_UNSPECIFIED => "unspecified",
        TYPE_NEW_DECIMAL => "decimal",
        TYPE_DOUBLE => "double",
        TYPE_ENUM => "enum",
        TYPE_FLOAT => "float",
        TYPE_GEOMETRY => "geometry",
        TYPE_TIDB_VECTOR_FLOAT32 => "vector",
        TYPE_INT24 => "mediumint",
        TYPE_JSON => "json",
        TYPE_LONG => "int",
        TYPE_LONGLONG => "bigint",
        TYPE_LONG_BLOB => "longtext",
        TYPE_MEDIUM_BLOB => "mediumtext",
        TYPE_NULL => "null",
        TYPE_SET => "set",
        TYPE_SHORT => "smallint",
        TYPE_STRING => "char",
        TYPE_DURATION => "time",
        TYPE_TIMESTAMP => "timestamp",
        TYPE_TINY => "tinyint",
        TYPE_TINY_BLOB => "tinytext",
        TYPE_VARCHAR => "varchar",
        TYPE_VAR_STRING => "var_string",
        TYPE_YEAR => "year",
        _ => "",
    };
    match tp {
        _ if charset != "binary" => s.to_string(),
        TYPE_NULL => "binary".to_string(),
        _ if is_blob(tp) => s.replacen("text", "blob", 1),
        _ if is_char(tp) => s.replacen("char", "binary", 1),
        _ => s.to_string(),
    }
}

/// Length and decimals that a column has when they are not given.
pub fn default_length(tp: u8) -> (i64, i64) {
    match tp {
        TYPE_BIT | TYPE_STRING => (1, 0),
        TYPE_TINY | TYPE_YEAR => (4, 0),
        TYPE_SHORT => (6, 0),
        TYPE_INT24 => (9, 0),
        TYPE_LONG => (11, 0),
        TYPE_LONGLONG => (20, 0),
        TYPE_DOUBLE => (22, -1),
        TYPE_FLOAT => (12, -1),
        TYPE_NEW_DECIMAL | TYPE_DURATION | TYPE_DATE => (10, 0),
        TYPE_TIMESTAMP | TYPE_DATETIME => (19, 0),
        TYPE_VARCHAR | TYPE_VAR_STRING => (5, 0),
        TYPE_TINY_BLOB => (255, 0),
        TYPE_BLOB => (65535, 0),
        TYPE_MEDIUM_BLOB => (16_777_215, 0),
        TYPE_LONG_BLOB | TYPE_JSON => (4_294_967_295, 0),
        TYPE_NULL => (0, 0),
        TYPE_SET | TYPE_ENUM | TYPE_GEOMETRY => (-1, 0),
        _ => (-1, -1),
    }
}

/// Length and decimals of a type in CAST when they are not given.
pub(crate) fn default_length_for_cast(tp: u8) -> (i64, i64) {
    mysql::CAST_LENGTHS
        .iter()
        .find(|x| x.0 == tp)
        .map_or((-1, -1), |x| (x.1, x.2))
}

/// Escapes a value of ENUM or SET.
fn output_format(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\0' => out.push_str("\\0"),
            '\'' => out.push_str("''"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

impl crate::ValueExpr {
    pub(crate) fn restore(&self, ctx: &mut RestoreCtx) -> Result<(), crate::Error> {
        let charset = |ctx: &RestoreCtx| {
            let t = self.field_type();
            let c = t.get_charset();
            let hide = c.is_empty() || ctx.flags.has(RestoreFlags::RESTORE_STRING_WITHOUT_CHARSET);
            (!hide).then(|| c.clone())
        };
        match self.value() {
            Value::Null => ctx.write_key_word("NULL"),
            Value::Bool(b) => ctx.write_key_word(if *b { "TRUE" } else { "FALSE" }),
            Value::Int(n) => ctx.write_plain(n.to_string().as_str()),
            Value::Uint(n) => ctx.write_plain(n.to_string().as_str()),
            Value::Float(x) => ctx.write_plain(crate::base::float_e(*x).as_str()),
            Value::Decimal(s) => ctx.write_plain(&**s),
            Value::Str(s) => {
                if let Some(c) = charset(ctx)
                    && (c != "utf8mb4"
                        || !ctx
                            .flags
                            .has(RestoreFlags::RESTORE_STRING_WITHOUT_DEFAULT_CHARSET))
                {
                    ctx.write_plain("_");
                    ctx.write_key_word(&c);
                }
                ctx.write_string(s);
            }
            Value::Hex(b) | Value::Bit(b) => {
                if let Some(c) = charset(ctx)
                    && c != "utf8mb4"
                    && c != "binary"
                {
                    ctx.write_plain("_");
                    ctx.write_key_word(&c);
                    ctx.write_key_word(" ");
                }
                let mut s = String::new();
                if self.field_type().has_flag(UNSIGNED_FLAG) {
                    s.push_str("x'");
                    b.iter().for_each(|x| s.push_str(&format!("{x:02x}")));
                } else {
                    s.push_str("b'");
                    let bits: String = b.iter().map(|x| format!("{x:08b}")).collect();
                    let t = bits.trim_start_matches('0');
                    s.push_str(if t.is_empty() && !b.is_empty() {
                        "0"
                    } else {
                        t
                    });
                }
                s.push('\'');
                ctx.write_plain(s.as_str());
            }
        }
        Ok(())
    }
}

/// How a literal is written in a message.
pub fn display_value(v: &Value) -> String {
    match v {
        Value::Float(x) => float_g(*x),
        v => format_go("%v", &[Arg::V(v)]).as_str().into_owned(),
    }
}
