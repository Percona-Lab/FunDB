//! Lower and upper case, as Go's package strings changes them: character by character.

use crate::{decode_char, tables};

/// Appends `s` in lower case. Damaged characters become U+FFFD if `s` is not ASCII.
pub fn append_lower(out: &mut Vec<u8>, s: &[u8]) {
    append(out, s, u8::to_ascii_lowercase, tables::LOWER)
}

/// Appends `s` in upper case. Damaged characters become U+FFFD if `s` is not ASCII.
pub fn append_upper(out: &mut Vec<u8>, s: &[u8]) {
    append(out, s, u8::to_ascii_uppercase, tables::UPPER)
}

fn append(out: &mut Vec<u8>, s: &[u8], ascii: impl Fn(&u8) -> u8, table: &[(u32, u32, u32, i32)]) {
    if s.is_ascii() {
        return out.extend(s.iter().map(ascii));
    }
    out.reserve(s.len());
    let mut at = 0;
    while at < s.len() {
        let (c, n) = decode_char(&s[at..]).unwrap_or((0xfffd, 1));
        at += n;
        if c < 0x80 {
            out.push(ascii(&(c as u8)));
            continue;
        }
        let i = table.partition_point(|r| r.1 < c);
        let c = match table.get(i) {
            Some(&(from, _, step, add)) if c >= from && (c - from).is_multiple_of(step) => {
                c.wrapping_add_signed(add)
            }
            _ => c,
        };
        let c = char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER);
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
}
