//! The system variables of MySQL 9.7, MySQL 8.0 and MariaDB, and the values that they take.
//!
//! `mysql97.txt`, `mysql80.txt` and `mariadb.txt` are what these servers answer about themselves,
//! collected by `rust/reference/variables`. Each line has, separated by tabs:
//!
//! * the name,
//! * who has a value: `b` the server and its sessions, `g` the server, `s` the session; then `r`
//!   if nobody can change it, `p` if sessions cannot, `h` if hints can, `d` if it has no default,
//! * the form, see `Form`,
//! * the default, `\N` for NULL,
//! * what the form needs: the lowest and the highest number and what it has to be a multiple of,
//!   or the names of the values,
//! * the number and the text of a warning that each SET gives, with `@` for the name.
//!
//! `fundb.txt` has what is different in FunDB.

use super::{text, truth};
use crate::describe::text_of;
use crate::error::error;
use crate::modes::wrong_value;
use fundb_engine::{Error, Raised, Result};
use fundb_store::catalog::Compat;
use fundb_store::{Kind, OwnedValue, Value};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    Both,
    Global,
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// ON or OFF, which is the number 1 or 0.
    Flag,
    /// A number is set to the nearest in these limits, and down to a multiple of `step`.
    Int {
        low: i128,
        high: i128,
        step: i128,
        /// @@x is no unsigned number.
        signed: bool,
    },
    Float {
        low: f64,
        high: f64,
    },
    /// One of these names, or its number from 0 on.
    Enum(&'static str),
    /// Some of these names, or a number with a bit for each.
    Set(&'static str),
    /// `name=on` or `name=off` for each of these names.
    Switches(&'static str),
    Text(Null),
}

/// What SET to NULL means for a text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Null {
    Wrong,
    Kept,
    Empty,
}

pub struct Variable {
    pub name: &'static str,
    pub reach: Reach,
    /// Nobody can change it.
    pub read_only: bool,
    /// Sessions cannot change their value.
    pub held: bool,
    /// The hint SET_VAR can set it.
    pub hint: bool,
    /// SET to DEFAULT is an error.
    pub no_default: bool,
    pub form: Form,
    pub default: OwnedValue,
    /// Only the default is supported.
    pub stays: bool,
    /// A warning that each SET gives.
    note: Option<(u32, &'static str)>,
    /// The name of the variable that has the value.
    pub base: &'static str,
}

/// The variables of a server in the order of their names.
pub struct Table {
    pub all: Vec<Variable>,
    places: HashMap<&'static str, usize>,
}

static TABLES: [LazyLock<Table>; 3] = [
    LazyLock::new(|| read(Compat::MySql97, include_str!("mysql97.txt"))),
    LazyLock::new(|| read(Compat::MySql80, include_str!("mysql80.txt"))),
    LazyLock::new(|| read(Compat::MariaDb, include_str!("mariadb.txt"))),
];

const OWN: &str = include_str!("fundb.txt");

/// The same variable by another name, where no warning tells.
const SAME: [(&str, &str); 6] = [
    ("log_slow_query", "slow_query_log"),
    ("log_slow_query_file", "slow_query_log_file"),
    ("identity", "last_insert_id"),
    ("tx_isolation", "transaction_isolation"),
    ("tx_read_only", "transaction_read_only"),
    ("log_slow_query_time", "long_query_time"),
];

impl Table {
    pub fn of(compat: Compat) -> &'static Table {
        &TABLES[compat as usize]
    }

    pub fn find(&self, name: &str) -> Option<&Variable> {
        self.places.get(name).map(|&i| &self.all[i])
    }
}

fn read(compat: Compat, lines: &'static str) -> Table {
    let mut all = HashMap::new();
    for v in lines.lines().map(variable) {
        all.insert(v.name, v);
    }
    let here = |modes| match modes {
        "all" => true,
        "mysql" => compat != Compat::MariaDb,
        m => compat.name() == m,
    };
    for line in OWN.lines().filter(|l| !l.starts_with('#')) {
        let (modes, rest) = line.split_once('\t').unwrap_or((line, ""));
        if !here(modes) {
            continue;
        }
        let (what, rest) = rest.split_once('\t').unwrap_or((rest, ""));
        if what == "+" {
            let v = variable(rest);
            all.insert(v.name, v);
            continue;
        }
        let (name, value) = match rest.split_once('\t') {
            Some((n, v)) => (n, Some(v)),
            None => (rest, None),
        };
        if let Some(v) = all.get_mut(name) {
            v.stays = what == "!";
            if let Some(value) = value {
                v.default = v.form.stored(value);
            }
        }
    }
    let mut all: Vec<Variable> = all.into_values().collect();
    all.sort_by_key(|v| v.name);
    let places = all.iter().enumerate().map(|(i, v)| (v.name, i));
    Table {
        places: places.collect(),
        all,
    }
}

fn variable(line: &'static str) -> Variable {
    let mut fields = line.split('\t');
    let mut next = || fields.next().unwrap_or_default();
    let (name, flags, form, default, args, note) = (next(), next(), next(), next(), next(), next());
    let form = form_of(form, args, flags.contains('n'));
    let note = note.split_once(' ');
    let note = note.and_then(|(code, text)| Some((code.parse().ok()?, text)));
    let instead = note.and_then(|(_, t)| {
        let (name, _) = t.split_once("Please use ")?.1.split_once(" instead.")?;
        Some(name)
    });
    // This one counts days instead of seconds.
    let instead = instead.filter(|_| name != "expire_logs_days");
    let same = SAME.iter().find(|s| s.0 == name).map(|s| s.1);
    Variable {
        name,
        reach: match flags.as_bytes()[0] {
            b'g' => Reach::Global,
            b's' => Reach::Session,
            _ => Reach::Both,
        },
        read_only: flags.contains('r'),
        held: flags.contains('p'),
        hint: flags.contains('h'),
        no_default: flags.contains('d'),
        form,
        default: form.stored(default),
        stays: false,
        note,
        base: same.or(instead).unwrap_or(name),
    }
}

fn form_of(form: &str, args: &'static str, signed: bool) -> Form {
    let mut numbers = args.split(' ');
    let mut next = || numbers.next().unwrap_or_default();
    match form {
        "flag" => Form::Flag,
        "int" => {
            let mut next = |d| next().parse().unwrap_or(d);
            Form::Int {
                low: next(0),
                high: next(u64::MAX as i128),
                step: next(1),
                signed,
            }
        }
        "float" => {
            let mut next = |d| next().parse().unwrap_or(d);
            Form::Float {
                low: next(0.0),
                high: next(f64::MAX),
            }
        }
        "enum" => Form::Enum(args),
        "set" => Form::Set(args),
        "switches" => Form::Switches(args),
        _ => Form::Text(match args {
            "null" => Null::Kept,
            "empty" => Null::Empty,
            _ => Null::Wrong,
        }),
    }
}

fn number(n: i128, signed: bool) -> OwnedValue {
    match i64::try_from(n) {
        Ok(n) if signed => Value::int(n).to_owned(),
        _ => Value::uint(n as u64).to_owned(),
    }
}

/// The text of a value in a warning or an error.
fn told(v: &Value) -> String {
    match v.is_null() {
        true => "NULL".into(),
        false => text_of(v),
    }
}

fn wrong_type(name: &str) -> Error {
    let text = format!("Incorrect argument type to variable '{name}'");
    error(1232, text)
}

/// The names of the bits that are set.
pub fn names(of: &str, bits: u64) -> String {
    let set = of
        .split(',')
        .enumerate()
        .filter(|(i, _)| bits >> i & 1 == 1);
    set.map(|(_, n)| n).collect::<Vec<_>>().join(",")
}

impl Form {
    /// The value for a text from the tables or from the store, which `shown` has made.
    pub fn stored(&self, t: &str) -> OwnedValue {
        match self {
            _ if t == "\\N" => Value::NULL.to_owned(),
            Form::Flag => Value::int((t == "1") as i64).to_owned(),
            Form::Int { signed, .. } => number(t.parse().unwrap_or(0), *signed),
            Form::Float { .. } => Value::float(t.parse().unwrap_or(0.0)).to_owned(),
            _ => text(t),
        }
    }

    /// What `stored` reads.
    pub fn kept(v: &Value) -> String {
        match v.is_null() {
            true => "\\N".into(),
            false => text_of(v),
        }
    }

    /// A value as SHOW VARIABLES has it.
    pub fn shown(&self, v: &Value) -> String {
        match self {
            _ if v.is_null() => String::new(),
            Form::Flag => if v.n != 0 { "ON" } else { "OFF" }.into(),
            Form::Float { .. } => format!("{:.6}", v.as_float()),
            _ => text_of(v),
        }
    }
}

impl Variable {
    /// The smallest and the largest value, if it is a number.
    pub fn range(&self) -> Option<(String, String)> {
        match self.form {
            Form::Int { low, high, .. } => Some((low.to_string(), high.to_string())),
            Form::Float { low, high } => Some((low.to_string(), high.to_string())),
            _ => None,
        }
    }

    /// The warning that each SET gives.
    pub fn note(&self) -> Option<Raised> {
        let (code, text) = self.note?;
        // `@@@` is the name behind `@@`, and `@@` is before the name of another variable.
        let marked = text.replace("@@@", "\u{1}").replace("@@", "\u{2}");
        let text = marked.replace('@', self.name).replace('\u{2}', "@@");
        let text = text.replace('\u{1}', &format!("@@{}", self.name));
        Some(Raised {
            code,
            text: text.into(),
        })
    }

    /// The value that the variable gets when it is set to `v`. MySQL calls the variable `name`
    /// in errors and warnings.
    pub fn convert(&self, v: &Value, maria: bool, notes: &mut Vec<Raised>) -> Result<OwnedValue> {
        // That of warnings.
        let base = if maria { self.name } else { self.base };
        let name = self.name;
        let bad = || match v.kind {
            Kind::Uint if !maria => wrong_value(name, &(v.n as i64).to_string()),
            _ => wrong_value(name, &told(v)),
        };
        let whole = v.is_integer();
        let negative = v.kind == Kind::Int && v.as_int() < 0;
        let in_list = |list: &'static str| -> Result<&'static str> {
            let t = text_of(v);
            let found = match whole {
                true if negative => None,
                true => list.split(',').nth(v.n.min(1 << 16) as usize),
                false => list.split(',').find(|o| o.eq_ignore_ascii_case(&t)),
            };
            found.ok_or_else(bad)
        };
        let fraction = !v.is_null() && !v.is_text() && !whole;
        Ok(match self.form {
            Form::Int { .. } if v.is_null() || v.is_text() => return Err(wrong_type(name)),
            Form::Int {
                low,
                high,
                step,
                signed,
            } => {
                let (mut n, mut fits) = match whole {
                    true if negative => (v.as_int() as i128, true),
                    true => (v.n as i128, true),
                    // MariaDB takes numbers that are too large for 64 bits.
                    false if maria && v.kind == Kind::Decimal && v.as_float() >= 18e18 => {
                        notes.push(Raised {
                            code: 1916,
                            text: format!(
                                "Got overflow when converting '{}' to INT. Value truncated",
                                told(v)
                            )
                            .into(),
                        });
                        (i64::MAX as i128, true)
                    }
                    false => return Err(wrong_type(name)),
                };
                let given = n;
                n = n.clamp(low, high);
                if low >= 0 && step > 1 {
                    n = (n - n % step).max(low);
                }
                fits &= n == given;
                if !fits {
                    notes.push(truncated(base, maria, &told(v)));
                }
                number(n, signed)
            }
            Form::Float { .. } if v.is_null() || v.is_text() => return Err(wrong_type(name)),
            Form::Float { low, high } => {
                let given = v.as_float();
                let x = given.clamp(low, high);
                if x != given {
                    let t = match whole && v.n < 1 << 53 || negative {
                        true => told(v),
                        false => text_of(&Value::float(given)),
                    };
                    notes.push(truncated(base, maria, &t));
                }
                Value::float(x).to_owned()
            }
            _ if fraction => return Err(wrong_type(name)),
            Form::Flag => match &text_of(v).to_ascii_uppercase()[..] {
                _ if v.is_null() => return Err(bad()),
                "1" if whole => truth(true),
                "0" if whole => truth(false),
                "ON" | "TRUE" => truth(true),
                "OFF" | "FALSE" => truth(false),
                _ => return Err(bad()),
            },
            _ if v.is_null() => match self.form {
                Form::Text(Null::Kept) => v.to_owned(),
                Form::Text(Null::Empty) => text(""),
                _ => return Err(bad()),
            },
            Form::Enum(list) => text(in_list(list)?),
            Form::Set(list) => {
                let count = list.split(',').count() as u32;
                let bits = match whole {
                    true if negative || v.n.checked_shr(count).unwrap_or(0) != 0 => {
                        return Err(bad());
                    }
                    true => v.n,
                    false => {
                        let mut bits = 0;
                        for w in text_of(v).split(',').filter(|w| !w.is_empty()) {
                            let at = list.split(',').position(|n| n.eq_ignore_ascii_case(w));
                            bits |= 1 << at.ok_or_else(|| wrong_value(name, w))?;
                        }
                        bits
                    }
                };
                text(&names(list, bits))
            }
            Form::Switches(list) => text(&self.switched(list, v, name)?),
            Form::Text(_) if whole => return Err(wrong_type(name)),
            Form::Text(_) => text(&text_of(v)),
        })
    }

    /// The value of switches for a change like `a=on,b=default`. `v` can also be the whole as a
    /// number.
    fn switched(&self, list: &'static str, v: &Value, name: &str) -> Result<String> {
        self.switched_from(list, &text_of(&self.default.get()), v, name)
    }

    /// The same, where switches that are not named keep what they are in `now`.
    pub fn switched_from(
        &self,
        list: &'static str,
        now: &str,
        v: &Value,
        name: &str,
    ) -> Result<String> {
        let given = text_of(v);
        let bad = || wrong_value(name, &given);
        let names: Vec<&str> = list.split(',').collect();
        let on = |t: &str| -> Vec<bool> { t.split(',').map(|s| s.ends_with("=on")).collect() };
        let default = on(&text_of(&self.default.get()));
        let mut set = on(now);
        set.resize(names.len(), false);
        if v.is_integer() {
            if v.kind == Kind::Int && v.as_int() < 0 || v.n >> names.len().min(63) != 0 {
                return Err(bad());
            }
            for (i, s) in set.iter_mut().enumerate() {
                *s = v.n >> i & 1 == 1;
            }
        } else {
            for (i, part) in given.split(',').filter(|p| !p.is_empty()).enumerate() {
                if i == 0 && part.eq_ignore_ascii_case("default") {
                    set.clone_from(&default);
                    continue;
                }
                let (n, to) = part.split_once('=').ok_or_else(bad)?;
                let at = names.iter().position(|o| o.eq_ignore_ascii_case(n));
                let at = at.ok_or_else(bad)?;
                set[at] = match &to.to_ascii_lowercase()[..] {
                    "on" => true,
                    "off" => false,
                    "default" => default.get(at).copied().unwrap_or_default(),
                    _ => return Err(bad()),
                };
            }
        }
        let all = names.iter().zip(set);
        let all = all.map(|(n, s)| format!("{n}={}", if s { "on" } else { "off" }));
        Ok(all.collect::<Vec<_>>().join(","))
    }
}

fn truncated(name: &str, maria: bool, value: &str) -> Raised {
    // MariaDB has no more room for the name.
    let name = match maria && name.len() > 32 {
        true => format!("{}...", &name[..29]),
        false => name.into(),
    };
    Raised {
        code: 1292,
        text: format!("Truncated incorrect {name} value: '{value}'").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_complete() {
        let sizes = Compat::ALL.map(|c| Table::of(c).all.len());
        assert!(sizes.iter().all(|n| *n > 650), "{sizes:?}");
        for c in Compat::ALL {
            for v in &Table::of(c).all {
                let again = v.form.stored(&Form::kept(&v.default.get()));
                assert_eq!(again, v.default, "{}", v.name);
                let base = Table::of(c).find(v.base);
                assert!(base.is_some(), "{} is {}", v.name, v.base);
            }
        }
        for line in OWN.lines().filter(|l| !l.starts_with('#')) {
            let name = line.split('\t').nth(2).unwrap();
            let known = Compat::ALL
                .iter()
                .any(|c| Table::of(*c).find(name).is_some());
            assert!(known, "{name}");
        }
    }
}
