//! Names of character sets and collations.

use crate::base::{Arg, Bytes, Error, format_go};
use crate::errs;
use crate::mysql::{CHARSETS, COLLATIONS, SUPPORTED_CHARSETS};

fn find(
    table: &[(&'static str, &'static str)],
    name: &[u8],
) -> Option<(&'static str, &'static str)> {
    table
        .iter()
        .find(|x| x.0.as_bytes().eq_ignore_ascii_case(name))
        .copied()
}

/// Name and default collation of a character set that MySQL knows, also when TiDB does not support it.
pub fn charset_info(name: impl Bytes) -> Option<(&'static str, &'static str)> {
    let mut name = name.view();
    if name.eq_ignore_ascii_case(b"utf8mb3") {
        name = b"utf8";
    }
    find(SUPPORTED_CHARSETS, name).or_else(|| find(CHARSETS, name))
}

/// Like charset_info, but an error for those that are not supported.
pub(crate) fn supported(name: impl Bytes) -> Result<(&'static str, &'static str), Error> {
    let name = name.view();
    let real = if name.eq_ignore_ascii_case(b"utf8mb3") {
        b"utf8"
    } else {
        name
    };
    if let Some(x) = find(SUPPORTED_CHARSETS, real) {
        return Ok(x);
    }
    let what = if find(CHARSETS, real).is_some() {
        "Unsupported charset %s"
    } else {
        "Unknown charset %s"
    };
    Err(Error::plain(format_go(what, &[Arg::S(real)])))
}

pub(crate) fn supported_name(name: impl Bytes) -> Result<&'static str, Error> {
    supported(name).map(|x| x.0)
}

pub fn default_collation(name: impl Bytes) -> Result<&'static str, Error> {
    supported(name).map(|x| x.1)
}

/// The default collation of the character sets that can be used before a literal.
pub(crate) fn default_collation_legacy(name: impl Bytes) -> Result<&'static str, Error> {
    let s = name.view();
    if ["utf8mb3", "utf8", "utf8mb4", "ascii", "latin1", "binary"]
        .iter()
        .any(|x| x.as_bytes().eq_ignore_ascii_case(s))
    {
        return default_collation(s);
    }
    Err(Error::plain(format_go("Unknown charset %s", &[Arg::S(s)])))
}

/// Name and character set of a collation.
pub fn collation_info(name: impl Bytes) -> Option<(&'static str, &'static str)> {
    let s = name.view();
    let s = match () {
        () if s.eq_ignore_ascii_case(b"utf8mb3_bin") => &b"utf8_bin"[..],
        () if s.eq_ignore_ascii_case(b"utf8mb3_unicode_ci") => &b"utf8_unicode_ci"[..],
        () if s.eq_ignore_ascii_case(b"utf8mb3_general_ci") => &b"utf8_general_ci"[..],
        () => s,
    };
    find(COLLATIONS, s)
}

pub(crate) fn collation_by_name(name: impl Bytes) -> Result<&'static str, Error> {
    let s = name.view();
    collation_info(s)
        .map(|x| x.0)
        .ok_or_else(|| errs::ERR_UNKNOWN_COLLATION.with(&[Arg::S(s)]))
}
