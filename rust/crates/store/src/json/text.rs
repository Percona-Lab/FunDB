//! Writes documents as texts.

use super::*;

/// Appends a text in quotes.
pub fn write_quoted(s: &[u8], out: &mut Vec<u8>) {
    out.push(b'"');
    let mut from = 0;
    for (i, &c) in s.iter().enumerate() {
        if !matches!(c, b'"' | b'\\' | 0..0x20) {
            continue;
        }
        out.extend_from_slice(&s[from..i]);
        from = i + 1;
        out.push(b'\\');
        let c = match c {
            b'"' | b'\\' => c,
            8 => b'b',
            12 => b'f',
            b'\n' => b'n',
            b'\r' => b'r',
            b'\t' => b't',
            _ => {
                out.extend_from_slice(b"u00");
                out.push(b'0' + (c >> 4));
                b"0123456789abcdef"[c as usize & 15]
            }
        };
        out.push(c);
    }
    out.extend_from_slice(&s[from..]);
    out.push(b'"');
}

/// Base64 in lines of 76 characters.
pub fn base64(s: &[u8]) -> impl Iterator<Item = u8> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    s.chunks(3).enumerate().flat_map(|(i, three)| {
        let byte = |i: usize| three.get(i).copied().unwrap_or(0) as u32;
        let n = byte(0) << 16 | byte(1) << 8 | byte(2);
        let last = three.len();
        let four = (0..4).map(move |j| match j > last {
            true => b'=',
            false => DIGITS[(n >> (18 - 6 * j)) as usize & 63],
        });
        let line = (i > 0 && i % 19 == 0).then_some(b'\n');
        line.into_iter().chain(four)
    })
}

impl Doc<'_> {
    /// Appends the document as MySQL writes it, with a space after each comma and colon.
    pub fn write(self, out: &mut Vec<u8>) {
        write(self, out, None);
    }

    /// The same on several lines.
    pub fn write_pretty(self, out: &mut Vec<u8>) {
        write(self, out, Some(0));
    }

    /// Appends what ->> shows: a text without quotes.
    pub fn write_unquoted(self, out: &mut Vec<u8>) {
        match self.item() {
            Item::Text(s) => out.extend_from_slice(s),
            Item::Time(v, _) => v.write_text(out),
            Item::Opaque(t, s) => write_opaque(t, s, out),
            _ => self.write(out),
        }
    }
}

fn write_opaque(typ: u8, s: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(b"base64:type");
    crate::datetime::write_digits(out, typ as u64, 1);
    out.push(b':');
    out.extend(base64(s));
}

fn write(d: Doc, out: &mut Vec<u8>, indent: Option<usize>) {
    let line = |out: &mut Vec<u8>, indent: Option<usize>| {
        if let Some(n) = indent {
            out.push(b'\n');
            out.resize(out.len() + 2 * n, b' ');
        }
    };
    let inner = indent.map(|n| n + 1);
    let comma: &[u8] = if indent.is_some() { b"," } else { b", " };
    match d.item() {
        Item::Null => out.extend_from_slice(b"null"),
        Item::Bool(true) => out.extend_from_slice(b"true"),
        Item::Bool(false) => out.extend_from_slice(b"false"),
        Item::Int(n) => Value::int(n).write_text(out),
        Item::Uint(n) => Value::uint(n).write_text(out),
        Item::Double(f) => {
            let from = out.len();
            Value::float(f).write_text(out);
            if !out[from..].iter().any(|c| matches!(c, b'.' | b'e')) {
                out.extend_from_slice(b".0");
            }
        }
        Item::Decimal(s) => out.extend_from_slice(s),
        Item::Text(s) => write_quoted(s, out),
        Item::Time(..) | Item::Opaque(..) => {
            out.push(b'"');
            d.write_unquoted(out);
            out.push(b'"');
        }
        Item::Array(l) => {
            out.push(b'[');
            for (i, d) in l.iter().enumerate() {
                out.extend_from_slice(if i > 0 { comma } else { b"" });
                line(out, inner);
                write(d, out, inner);
            }
            if !l.is_empty() {
                line(out, indent);
            }
            out.push(b']');
        }
        Item::Object(l) => {
            out.push(b'{');
            for (i, (k, d)) in l.members().enumerate() {
                out.extend_from_slice(if i > 0 { comma } else { b"" });
                line(out, inner);
                write_quoted(k, out);
                out.extend_from_slice(b": ");
                write(d, out, inner);
            }
            if !l.is_empty() {
                line(out, indent);
            }
            out.push(b'}');
        }
    }
}
