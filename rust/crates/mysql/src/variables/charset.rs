//! Names and numbers of character sets and collations.
//!
//! `collations.txt` has all that MySQL and MariaDB know, each with its number and with letters for
//! who knows it: `m` MySQL, `a` MariaDB, and capitals where it is the default of its character
//! set. FunDB keeps text in utf8mb4 and has the collations of `fundb_collate`.

use crate::error::{error, unsupported};
use fundb_collate::Collation;
use fundb_engine::{Raised, Result};
use std::collections::HashMap;
use std::sync::LazyLock;

/// A collation that MySQL or MariaDB has.
#[derive(Debug, PartialEq)]
pub struct Named {
    pub id: u16,
    pub name: &'static str,
    owners: &'static str,
}

struct Table {
    all: Vec<Named>,
    names: HashMap<&'static str, usize>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let line = |l: &'static str| {
        let mut f = l.split('\t');
        Some(Named {
            id: f.next()?.parse().ok()?,
            name: f.next()?,
            owners: f.next()?,
        })
    };
    let all: Vec<Named> = include_str!("collations.txt")
        .lines()
        .filter_map(line)
        .collect();
    let names = all.iter().enumerate().map(|(i, c)| (c.name, i)).collect();
    Table { all, names }
});

impl Named {
    pub fn charset(&self) -> &'static str {
        self.name.split('_').next().unwrap_or_default()
    }

    fn is_in(&self, maria: bool) -> bool {
        let owners = if maria { ['a', 'A'] } else { ['m', 'M'] };
        self.owners.contains(owners)
    }

    fn is_default(&self, maria: bool) -> bool {
        self.owners.contains(if maria { 'A' } else { 'M' })
    }
}

/// Finds a collation by its name or its number.
pub fn collation(name: &str, maria: bool) -> Option<&'static Named> {
    let t = &*TABLE;
    let name = name.to_ascii_lowercase();
    let whole = match name.strip_prefix("utf8_") {
        Some(rest) => format!("utf8mb3_{rest}"),
        // MariaDB also takes these without the character set.
        None if maria && name.starts_with("uca1400_") => format!("utf8mb4_{name}"),
        None => name,
    };
    let found = t.names.get(&whole[..]).map(|&i| &t.all[i]);
    found.filter(|c| c.is_in(maria))
}

pub fn collation_with(id: u64, maria: bool) -> Option<&'static Named> {
    let mut all = TABLE.all.iter();
    all.find(|c| c.id as u64 == id && c.is_in(maria))
}

/// The default collation of a character set.
pub fn charset(name: &str, maria: bool) -> Option<&'static Named> {
    let name = name.to_ascii_lowercase();
    let name = if name == "utf8" { "utf8mb3" } else { &name };
    let mut all = TABLE.all.iter();
    all.find(|c| c.is_default(maria) && c.charset() == name)
}

pub fn unknown_collation(name: &str) -> fundb_engine::Error {
    error(1273, format!("Unknown collation: '{name}'"))
}

pub fn unknown_charset(name: &str) -> fundb_engine::Error {
    error(1115, format!("Unknown character set: '{name}'"))
}

/// What FunDB does for a collation of a connection. `utf8mb4_0900_ai_ci` stands in for others that
/// ignore case and accents too.
pub fn used_for(c: &Named) -> Result<Collation> {
    let rest = c.name.split_once('_').map_or("", |n| n.1);
    let utf8 = matches!(c.charset(), "utf8mb4" | "utf8mb3");
    let like_default = matches!(
        rest,
        "0900_ai_ci" | "unicode_520_ci" | "unicode_ci" | "general_ci"
    );
    match rest {
        _ if c.name == "binary" || utf8 && like_default => Ok(Collation::IgnoreCase),
        "bin" if utf8 => Ok(Collation::BinaryPad),
        "uca1400_ai_ci" if utf8 => Ok(Collation::IgnoreCasePad),
        _ => {
            Collation::named(c.name).ok_or_else(|| unsupported(format!("the collation {}", c.name)))
        }
    }
}

/// The collation that a statement means for what it stores. What latin1 and ascii have fits into
/// utf8mb4, which stands in for them.
pub fn stored_as(name: &str, maria: bool, notes: &mut Vec<Raised>) -> Result<Collation> {
    let found = match name.contains('_') {
        true => collation(name, maria).ok_or_else(|| unknown_collation(name)),
        false => charset(name, maria).ok_or_else(|| unknown_charset(name)),
    }?;
    let (c, instead) = match found.name {
        "latin1_swedish_ci" | "latin1_general_ci" | "ascii_general_ci" => {
            (Collation::IgnoreCase, super::DEFAULT_COLLATION)
        }
        "latin1_bin" | "ascii_bin" => (Collation::BinaryPad, "utf8mb4_bin"),
        "binary" => {
            let what = format!("the character set or collation {name}");
            return Err(unsupported(what));
        }
        _ => return used_for(found),
    };
    notes.push(Raised {
        code: crate::error::code::UNKNOWN,
        text: format!("FunDB uses {instead} instead of {name}").into(),
    });
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds() {
        let name = |c: Option<&'static Named>| c.map(|c| c.name);
        assert_eq!(name(charset("UTF8MB4", false)), Some("utf8mb4_0900_ai_ci"));
        assert_eq!(
            name(charset("utf8mb4", true)),
            Some("utf8mb4_uca1400_ai_ci")
        );
        assert_eq!(name(charset("utf8", false)), Some("utf8mb3_general_ci"));
        assert_eq!(name(charset("latin", false)), None);
        assert_eq!(name(collation("utf8_bin", false)), Some("utf8mb3_bin"));
        assert_eq!(name(collation("uca1400_ai_ci", false)), None);
        assert_eq!(name(collation_with(8, false)), Some("latin1_swedish_ci"));
        assert_eq!(name(collation_with(63, true)), Some("binary"));
        for c in Collation::ALL {
            let of = [false, true].map(|m| collation(c.name(), m));
            let of = of.into_iter().flatten().next().unwrap();
            assert_eq!((of.id, used_for(of).unwrap()), (c.id(), c));
        }
    }
}
