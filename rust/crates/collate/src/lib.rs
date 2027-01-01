//! Collations: how text is compared, sorted, matched by `LIKE` and changed between lower and
//! upper case.
//!
//! The weights are Vitess's copy of MySQL's tables (Apache-2.0), see `rust/reference/collate`.
//! Text is given as bytes. As in the Go version, text that is not UTF-8 ends, for the
//! collations with weights, where the first damaged character begins.

mod case;
mod like;
mod sortkey;
#[rustfmt::skip]
mod tables;
mod weights;

pub use case::{append_lower, append_upper};
pub use like::Like;
pub use sortkey::{
    Folding, append_sort_key, append_sort_key_prefix, folds_to_sort_key, text_of_sort_key,
};
pub use weights::{append_weights, compare, equal};

/// How text is compared. The numbers are stored.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum Collation {
    /// `utf8mb4_0900_ai_ci`, the default: ignores accents and case.
    #[default]
    IgnoreCase = 0,
    /// `utf8mb4_0900_as_cs`
    CaseSensitive = 1,
    /// `utf8mb4_bin`: by character code, spaces at the end do not count.
    BinaryPad = 2,
    /// `utf8mb4_0900_bin`
    Binary = 3,
    /// `utf8mb4_0900_as_ci`
    IgnoreCaseOnly = 4,
    /// `utf8mb4_uca1400_ai_ci`, MariaDB's default: like the first one, but spaces at the end do
    /// not count.
    IgnoreCasePad = 5,
}

use Collation::*;

impl Collation {
    /// All collations in the order of their numbers.
    pub const ALL: [Collation; 6] = [
        IgnoreCase,
        CaseSensitive,
        BinaryPad,
        Binary,
        IgnoreCaseOnly,
        IgnoreCasePad,
    ];

    /// Finds a collation by the number that is stored.
    pub fn from_number(n: u8) -> Option<Collation> {
        Self::ALL.get(n as usize).copied()
    }

    /// Finds a collation by MySQL's name for it.
    pub fn named(name: &str) -> Option<Collation> {
        Self::ALL
            .into_iter()
            .find(|c| c.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            IgnoreCase => "utf8mb4_0900_ai_ci",
            CaseSensitive => "utf8mb4_0900_as_cs",
            BinaryPad => "utf8mb4_bin",
            Binary => "utf8mb4_0900_bin",
            IgnoreCaseOnly => "utf8mb4_0900_as_ci",
            IgnoreCasePad => "utf8mb4_uca1400_ai_ci",
        }
    }

    /// The number of the collation in MySQL or MariaDB.
    pub fn id(self) -> u16 {
        match self {
            IgnoreCase => 255,
            CaseSensitive => 278,
            BinaryPad => 46,
            Binary => 309,
            IgnoreCaseOnly => 305,
            IgnoreCasePad => 2304,
        }
    }

    /// The name of the collation that is most like this one in MySQL.
    pub fn in_mysql(self) -> &'static str {
        if self == IgnoreCasePad {
            IgnoreCase.name()
        } else {
            self.name()
        }
    }

    /// Whether text is compared by character code.
    pub fn by_code(self) -> bool {
        matches!(self, Binary | BinaryPad)
    }

    /// Whether spaces at the end do not count.
    pub fn pads(self) -> bool {
        matches!(self, BinaryPad | IgnoreCasePad)
    }

    /// Whether neither case nor accents count.
    pub fn folds(self) -> bool {
        matches!(self, IgnoreCase | IgnoreCasePad)
    }

    /// How many levels of weights count.
    fn levels(self) -> usize {
        match self {
            CaseSensitive => 3,
            IgnoreCaseOnly => 2,
            _ => 1,
        }
    }
}

/// Takes away the spaces at the end.
pub fn trim_spaces(mut s: &[u8]) -> &[u8] {
    while let [rest @ .., b' '] = s {
        s = rest;
    }
    s
}

/// Decodes the character at the start of `s`, if there is one and it is not damaged.
#[inline]
pub fn decode_char(s: &[u8]) -> Option<(u32, usize)> {
    let (&a, rest) = s.split_first()?;
    if a < 0x80 {
        return Some((a as u32, 1));
    }
    let more = |b: u8| (b & 0xc0 == 0x80).then_some((b & 0x3f) as u32);
    match (a, rest) {
        (0xc2..=0xdf, &[b, ..]) => Some(((a as u32 & 0x1f) << 6 | more(b)?, 2)),
        (0xe0..=0xef, &[b, c, ..]) => {
            let n = (a as u32 & 0x0f) << 12 | more(b)? << 6 | more(c)?;
            (n >= 0x800 && !(0xd800..0xe000).contains(&n)).then_some((n, 3))
        }
        (0xf0..=0xf4, &[b, c, d, ..]) => {
            let n = (a as u32 & 0x07) << 18 | more(b)? << 12 | more(c)? << 6 | more(d)?;
            (0x10000..0x110000).contains(&n).then_some((n, 4))
        }
        _ => None,
    }
}
