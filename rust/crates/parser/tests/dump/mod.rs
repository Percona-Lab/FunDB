//! Prints syntax trees and the other results for a statement as the Go program in
//! `rust/reference/parser/dump` does, to compare the two parsers.

use fundb_parser::*;

mod nodes;

/// The line between statements in a list.
pub const SEPARATOR: &str = "\n-- >8 --\n";

#[derive(Default)]
pub struct Out {
    pub b: Vec<u8>,
}

pub struct Fields<'a> {
    o: &'a mut Out,
    name: &'static str,
    first: bool,
}

impl Fields<'_> {
    fn field(&mut self, name: &str, x: &dyn Dump) {
        if x.zero() {
            return;
        }
        if !self.first {
            self.o.put(",");
        }
        self.first = false;
        self.o.put(name);
        self.o.put(":");
        x.dump(self.o);
        // In Go, rules without a value change the position of the last default value.
        if self.name == "ColumnOption"
            && name == "Expr"
            && let Some(i) = self.o.b.iter().rposition(|c| !c.is_ascii_digit())
            && self.o.b[i] == b'@'
        {
            self.o.b.truncate(i);
        }
    }
}

impl Out {
    fn put(&mut self, s: &str) {
        self.b.extend_from_slice(s.as_bytes());
    }

    fn open(&mut self, name: &'static str) -> Fields<'_> {
        self.put(name);
        self.put("{");
        Fields {
            o: self,
            name,
            first: true,
        }
    }

    fn close(&mut self) {
        self.put("}");
    }

    fn pos(&mut self, n: u32) {
        self.put(&format!("@{n}"));
    }

    fn text(&mut self, t: &Text) {
        if t.original().is_empty() {
            return;
        }
        self.put("=");
        self.quote(t.original());
        if t.text().as_bytes() != t.original() {
            self.put("~");
            self.quote(t.text().as_bytes());
        }
    }

    /// Writes a text on one line: bytes outside of printable ASCII become \xNN.
    pub fn quote(&mut self, s: &[u8]) {
        self.put("\"");
        for &c in s {
            if !(b' '..=b'~').contains(&c) || c == b'"' || c == b'\\' {
                self.put(&format!("\\x{c:02x}"));
            } else {
                self.b.push(c);
            }
        }
        self.put("\"");
    }
}

pub trait Dump {
    fn dump(&self, o: &mut Out);
    /// Nothing is set.
    fn zero(&self) -> bool;
}

macro_rules! numbers {
    ($($t:ty),*) => {$(
        impl Dump for $t {
            fn dump(&self, o: &mut Out) {
                o.put(&self.to_string());
            }
            fn zero(&self) -> bool {
                *self == 0
            }
        }
    )*};
}
numbers!(i8, i32, i64, u8, u16, u32, u64);

impl Dump for bool {
    fn dump(&self, o: &mut Out) {
        o.put(&self.to_string());
    }
    fn zero(&self) -> bool {
        !self
    }
}

impl Dump for f64 {
    fn dump(&self, o: &mut Out) {
        o.put(&format!("{:016x}f", self.to_bits()));
    }
    fn zero(&self) -> bool {
        *self == 0.0
    }
}

impl Dump for &str {
    fn dump(&self, o: &mut Out) {
        o.quote(self.as_bytes());
    }
    fn zero(&self) -> bool {
        self.is_empty()
    }
}

impl Dump for Str {
    fn dump(&self, o: &mut Out) {
        o.quote(self.as_bytes());
    }
    fn zero(&self) -> bool {
        self.is_empty()
    }
}

impl Dump for CiStr {
    fn dump(&self, o: &mut Out) {
        o.quote(self.o().as_bytes());
    }
    fn zero(&self) -> bool {
        self.is_empty()
    }
}

impl<T: Dump> Dump for P<T> {
    fn dump(&self, o: &mut Out) {
        deep(|| (**self).dump(o));
    }
    fn zero(&self) -> bool {
        false
    }
}

impl<T: Dump> Dump for Vec<T> {
    fn dump(&self, o: &mut Out) {
        o.put("[");
        for (i, x) in self.iter().enumerate() {
            if i > 0 {
                o.put(",");
            }
            x.dump(o);
        }
        o.put("]");
    }
    fn zero(&self) -> bool {
        self.is_empty()
    }
}

/// Options of numbers and texts are pointers to these in Go.
impl<T: Dump> Dump for Option<T> {
    fn dump(&self, o: &mut Out) {
        match self {
            None => o.put("nil"),
            Some(x) => {
                if matches!(
                    std::any::type_name::<T>(),
                    "bool"
                        | "i64"
                        | "u64"
                        | "fundb_parser::base::Str"
                        | "fundb_parser::ast::SetOprType"
                        | "fundb_parser::ast::RefreshStatsMode"
                ) {
                    o.put("&");
                }
                x.dump(o);
            }
        }
    }
    fn zero(&self) -> bool {
        self.is_none()
    }
}

impl Dump for FieldType {
    fn dump(&self, o: &mut Out) {
        o.put(&format!(
            "Type{{{}/{},{:x},{},{},",
            self.get_type(),
            self.get_geometry_type() as u8,
            self.get_flag(),
            self.get_flen(),
            self.get_decimal()
        ));
        o.quote(self.get_charset().as_bytes());
        o.put(",");
        o.quote(self.get_collate().as_bytes());
        for (i, e) in self.get_elems().iter().enumerate() {
            o.put(",");
            o.quote(e.as_bytes());
            if self.elem_is_binary(i) {
                o.put("b");
            }
        }
        if self.is_array() {
            o.put(",array");
        }
        o.put("}");
    }
    fn zero(&self) -> bool {
        *self == Self::default()
    }
}

impl Dump for ParamMarkerExpr {
    fn dump(&self, o: &mut Out) {
        o.put(&format!("ParamMarkerExpr{{{}}}@{}", self.offset, self.pos));
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for ValueExpr {
    fn dump(&self, o: &mut Out) {
        o.put("ValueExpr{");
        match self.value() {
            Value::Null => o.put("NULL"),
            Value::Bool(b) => o.put(if *b { "1" } else { "0" }),
            Value::Int(n) => o.put(&n.to_string()),
            Value::Uint(n) => o.put(&format!("{n}u")),
            Value::Float(x) => x.dump(o),
            Value::Str(s) => s.dump(o),
            Value::Decimal(s) => o.put(&format!("{s}m")),
            Value::Hex(b) | Value::Bit(b) => {
                o.put("x");
                o.quote(b);
            }
        }
        o.put(",");
        self.field_type().dump(o);
        o.put(&format!(",{}}}@{}", self.projection_offset(), self.pos));
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for HintData {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::None => {}
            Self::Uint(x) => x.dump(o),
            Self::Int(x) => x.dump(o),
            Self::Bool(x) => x.dump(o),
            Self::Str(x) => x.dump(o),
            Self::Name(x) => x.dump(o),
            Self::SetVar(x) => x.dump(o),
            Self::TimeRange(x) => x.dump(o),
            Self::Leading(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        matches!(self, Self::None)
    }
}

impl Dump for LeadingList {
    fn dump(&self, o: &mut Out) {
        o.open("LeadingList").field("Items", &self.items);
        o.close();
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for LeadingItem {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::Table(x) => x.dump(o),
            Self::List(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

impl Dump for RoleNode {
    fn dump(&self, o: &mut Out) {
        match self {
            Self::Role(x) => x.dump(o),
            Self::Priv(x) => x.dump(o),
        }
    }
    fn zero(&self) -> bool {
        false
    }
}

/// The ways to write a statement: TiDB's default, and the one that FunDB uses.
fn flags() -> [RestoreFlags; 2] {
    use RestoreFlags as F;
    [
        F::DEFAULT,
        F::RESTORE_STRING_SINGLE_QUOTES
            | F::RESTORE_STRING_ESCAPE_BACKSLASH
            | F::RESTORE_SPACES_AROUND_BINARY_OPERATION
            | F::RESTORE_KEY_WORD_LOWERCASE
            | F::RESTORE_STRING_WITHOUT_DEFAULT_CHARSET
            | F::RESTORE_NAME_BACK_QUOTES,
    ]
}

/// The text for one statement text: trees, warnings, error, restored texts and the normal form.
pub fn result(p: &mut Parser, sql: &[u8]) -> Vec<u8> {
    let mut o = Out::default();
    o.quote(sql);
    o.put("\n");
    let r = p.parse(sql);
    if let Err(e) = &r {
        o.put(" error ");
        o.quote(&e.full());
        o.put("\n");
    }
    for w in p.warnings() {
        o.put(" warning ");
        o.quote(&w.full());
        o.put("\n");
    }
    for s in r.iter().flatten() {
        o.put(" ");
        s.dump(&mut o);
        o.put("\n");
        for f in flags() {
            let mut c = RestoreCtx::new(f);
            o.put(" ");
            match s.restore(&mut c) {
                Ok(()) => o.quote(&c.out),
                Err(e) => {
                    o.put("error ");
                    o.quote(&e.full());
                }
            }
            o.put("\n");
        }
    }
    let (n, d) = digest::normalize_digest(sql);
    o.put(" normal ");
    o.quote(&n);
    o.put(&format!(" {d}\n binding "));
    o.quote(&digest::normalize_for_binding(sql, false));
    o.put("\n hints ");
    o.quote(&digest::normalize_keep_hint(sql));
    o.put("\n marker ");
    o.quote(&digest::normalize(sql, digest::Redact::Marker));
    o.put("\n");
    o.b
}

/// The statements of a list.
pub fn statements(text: &[u8]) -> Vec<&[u8]> {
    let sep = SEPARATOR.as_bytes();
    let mut rest = text.strip_suffix(sep).unwrap_or(text);
    let mut out = Vec::new();
    while let Some(i) = rest.windows(sep.len()).position(|w| w == sep) {
        out.push(&rest[..i]);
        rest = &rest[i + sep.len()..];
    }
    out.push(rest);
    out
}

/// The upper half of FNV-1a with 64 bits.
pub fn sum(b: &[u8]) -> u32 {
    let h = b.iter().fold(0xcbf2_9ce4_8422_2325, |h: u64, &c| {
        (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3)
    });
    (h >> 32) as u32
}
