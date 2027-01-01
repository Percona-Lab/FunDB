//! REGEXP and the functions of regular expressions.

use super::pattern::{Flags, Pattern, bad_name};
use super::{Entry, special, text_of};
use crate::error::{error, wrong_arguments};
use crate::expr::{Build, Expr};
use crate::front::{Cx, Front, lock};
use crate::types::{MAX_PACKET, Type};
use crate::value::bits;
use fundb_engine::{Ready, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::{Arena, Kind, Value};
use std::borrow::Cow;
use std::sync::Arc;

pub const TABLE: &[Entry] = &[
    special("regexp_like", 2, 3, |b, args| build(b, args, Task::Like)),
    special("regexp_instr", 2, 6, |b, args| build(b, args, Task::Instr)),
    special("regexp_substr", 2, 5, |b, args| {
        build(b, args, Task::Substr)
    }),
    special("regexp_replace", 3, 6, |b, args| {
        build(b, args, Task::Replace)
    }),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Task {
    Like,
    Instr,
    Substr,
    Replace,
}

impl Task {
    fn name(self) -> &'static str {
        match self {
            Task::Like => "regexp_like",
            Task::Instr => "regexp_instr",
            Task::Substr => "regexp_substr",
            Task::Replace => "regexp_replace",
        }
    }

    /// Where the match type is.
    fn flags(self) -> usize {
        match self {
            Task::Like => 2,
            Task::Substr => 4,
            Task::Instr | Task::Replace => 5,
        }
    }
}

#[derive(Debug)]
struct Regexp {
    task: Task,
    /// What the collation says.
    flags: Flags,
    binary: bool,
    maria: bool,
    /// Made of constants.
    pattern: Option<Arc<Pattern>>,
}

/// text REGEXP pattern
pub fn matching(b: &mut Build, of: Expr, pattern: Expr) -> Result<Expr> {
    build(b, vec![of, pattern], Task::Like)
}

fn build(b: &mut Build, args: Vec<Expr>, task: Task) -> Result<Expr> {
    let maria = b.modes.is_maria();
    let most = if task == Task::Replace { 3 } else { 2 };
    if maria && args.len() > most {
        return Err(wrong_arguments(task.name()));
    }
    let args = args.into_iter().enumerate();
    let texts = |i: usize| i < 2 || i == task.flags() || i == 2 && task == Task::Replace;
    let args: Vec<_> = args
        .map(|(i, a)| match texts(i) && a.t.kind != Kind::Bytes {
            true => b.as_text(a),
            false => a,
        })
        .collect();
    let subjects = match task {
        Task::Replace => &args[..3],
        _ => &args[..2],
    };
    let binary = subjects.iter().any(|a| a.t.kind == Kind::Bytes);
    if binary && !maria {
        let text = subjects
            .iter()
            .find(|a| a.t.kind != Kind::Bytes && !a.t.is_null());
        if let Some(text) = text {
            let text = text.t.collation.name();
            let (x, y) = match args[0].t.kind {
                Kind::Bytes => ("binary", text),
                _ => (text, "binary"),
            };
            return Err(error(
                3995,
                format!(
                    "Character set '{x}' cannot be used in conjunction with '{y}' in call to {}.",
                    task.name()
                ),
            ));
        }
    }
    let (l, r) = b.aligned("regexp", args[0].clone(), args[1].clone())?;
    let flags = Flags {
        ignore_case: !binary && l.t.collation.folds() && r.t.collation.folds(),
        ..Flags::default()
    };
    let mut regexp = Regexp {
        task,
        flags,
        binary,
        maria,
        pattern: None,
    };
    let control = args.get(task.flags());
    let known = args[1].value().zip(match control {
        Some(c) => c.value(),
        None => Some(Value::string(b"")),
    });
    if let Some((p, c)) = known
        && !p.is_null()
        && !c.is_null()
        && !maria
        && flags.with(c.s).is_some()
    {
        regexp.pattern = Some(regexp.compiled(p.s, c.s)?);
    }
    let not_null = args.iter().all(|a| a.t.not_null);
    let t = match task {
        Task::Like => Type {
            not_null,
            ..Type::TRUTH
        },
        Task::Instr => Type {
            not_null,
            width: Some(if maria {
                ColumnType::Int
            } else {
                ColumnType::BigInt
            }),
            ..Type::of(Kind::Int)
        },
        Task::Substr => text_of(&args[..1]).length(args[0].t.chars()),
        Task::Replace => text_of(&args[..3]).length(1 << 30),
    };
    Ok(b.ready(t, regexp, args, maria))
}

/// The most patterns of a statement that are kept, if they are not constants.
const KEPT: usize = 16;

impl Regexp {
    fn compiled(&self, pattern: &[u8], control: &[u8]) -> Result<Arc<Pattern>> {
        let text = self.text(pattern);
        let flags = self.flags.with(control);
        let flags = flags
            .ok_or_else(|| error(1210, format!("Incorrect arguments to {}", self.task.name())))?;
        Ok(Arc::new(Pattern::new(&text, flags)?))
    }

    /// Bytes are matched as the characters with their codes.
    fn text<'t>(&self, s: &'t [u8]) -> Cow<'t, str> {
        match self.binary {
            true if !s.is_ascii() => s.iter().map(|&b| b as char).collect(),
            _ => String::from_utf8_lossy(s),
        }
    }

    fn result<'a>(&self, s: &str, arena: &'a Arena) -> Result<Value<'a>> {
        Ok(if self.binary {
            let bytes: Vec<u8> = s.chars().map(|c| c as u32 as u8).collect();
            Value::bytes(arena.copy(&bytes)?)
        } else {
            Value::string(arena.copy(s.as_bytes())?)
        })
    }

    /// The pattern for a row. Nothing if MariaDB warns about it.
    fn pattern(&self, cx: &mut Cx, pattern: &[u8], control: &[u8]) -> Result<Option<Arc<Pattern>>> {
        if let Some(p) = &self.pattern {
            return Ok(Some(p.clone()));
        }
        let key = (pattern.into(), control.into(), self.flags.ignore_case);
        let front = cx.front::<Front>()?;
        if let Some((_, p)) = lock(&front.patterns).iter().find(|(k, _)| *k == key) {
            return Ok(Some(p.clone()));
        }
        let p = if self.maria {
            let text = self.text(pattern);
            let Some(p) = Pattern::perl(&text, self.flags) else {
                cx.warn(
                    1139,
                    "Got error 'PCRE2 compile error: the pattern is wrong' from regexp",
                );
                return Ok(None);
            };
            Arc::new(p)
        } else {
            self.compiled(pattern, control)?
        };
        let mut kept = lock(&front.patterns);
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((key, p.clone()));
        Ok(Some(p))
    }
}

/// A number as MySQL keeps it for the library, which is in 32 bits.
fn small(v: &Value, arena: &Arena) -> i64 {
    bits(v, arena) as i32 as i64
}

fn outside() -> fundb_engine::Error {
    error(3686, "Index out of bounds in regular expression search.")
}

/// Where the next search begins after a match.
fn after(s: &str, (from, to): (usize, usize)) -> usize {
    let empty = from == to;
    let next = s.get(to..).and_then(|s| s.chars().next());
    to + if empty {
        next.map_or(1, char::len_utf8)
    } else {
        0
    }
}

impl Ready for Regexp {
    fn call<'a>(&self, cx: &mut Cx<'_>, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        if !self.maria && self.is_null(a, arena)? {
            return Ok(Value::NULL);
        }
        let control = a.get(self.task.flags()).map_or(&b""[..], |v| v.s);
        let pattern = a[1].text(arena);
        let Some(p) = self.pattern(cx, pattern, control)? else {
            return Ok(match self.task {
                Task::Instr | Task::Like => Value::int(0),
                _ => Value::NULL,
            });
        };
        let s = self.text(a[0].text(arena));
        let number = |i: usize| a.get(i).map_or(1, |v| small(v, arena));
        // The position and the number of the match follow the text that replaces.
        let first = if self.task == Task::Replace { 3 } else { 2 };
        let start = || {
            let n = number(first);
            let mut places = s.char_indices().map(|c| c.0).chain([s.len()]);
            let at = (n > 0).then(|| places.nth(n as usize - 1)).flatten();
            let at = at.filter(|&at| self.task != Task::Instr || at < s.len() || n == 1);
            at.ok_or_else(outside)
        };
        let found = |mut at: usize| {
            for _ in 1..number(first + 1) {
                match p.find(&s, at)? {
                    Some(m) => at = after(&s, m),
                    None => return Ok(None),
                }
                if at > s.len() {
                    return Ok(None);
                }
            }
            p.find(&s, at)
        };
        match self.task {
            Task::Like => Ok(Value::int(p.matches(&s)? as i64)),
            Task::Instr => {
                let end = a.get(4).is_some_and(|v| small(v, arena) == 1);
                Ok(Value::int(match found(start()?)? {
                    Some((from, to)) => {
                        let at = if end { to } else { from };
                        s[..at].chars().count() as i64 + 1
                    }
                    None => 0,
                }))
            }
            Task::Substr => match found(start()?)? {
                Some((from, to)) => self.result(&s[from..to], arena),
                None if self.maria => Ok(Value::string(b"")),
                None => Ok(Value::NULL),
            },
            Task::Replace => {
                let by = self.text(a[2].text(arena));
                let (at, which) = (start()?, a.get(4).map_or(0, |v| small(v, arena)));
                self.replaced(cx, &p, &s, &by, (at, which), arena)
            }
        }
    }
}

impl Regexp {
    /// Whether an argument is NULL, unless others are wrong, which counts first.
    fn is_null(&self, a: &[Value], arena: &Arena) -> Result<bool> {
        let wrong = || {
            Err(error(
                1210,
                format!("Incorrect arguments to {}", self.task.name()),
            ))
        };
        let number = |i: usize| {
            a.get(i)
                .filter(|v| !v.is_null())
                .map_or(1, |v| small(v, arena))
        };
        let first = match self.task {
            Task::Like => 1,
            Task::Instr if !(0..=1).contains(&number(4)) => {
                let text = "Incorrect arguments to regexp_instr: return_option must be 1 or 0.";
                return Err(error(1210, text));
            }
            Task::Instr => 1,
            Task::Substr => number(2),
            Task::Replace => number(3),
        };
        // A NULL behind the texts counts first.
        let texts = if self.task == Task::Replace { 3 } else { 2 };
        if self.task != Task::Instr && a.iter().skip(texts).any(Value::is_null) {
            return Ok(true);
        }
        if first < 1 {
            let name = self.task.name();
            let text = format!("Incorrect parameters in the call to native function '{name}'");
            return Err(error(1583, text));
        }
        let control = a.get(self.task.flags()).filter(|v| !v.is_null());
        if control.is_some_and(|c| self.flags.with(c.s).is_none()) {
            return wrong();
        }
        Ok(a.iter().any(Value::is_null))
    }

    /// Replaces the match with this number from a place on, or all for 0.
    fn replaced<'a>(
        &self,
        cx: &mut Cx<'_>,
        p: &Pattern,
        s: &str,
        by: &str,
        (mut at, which): (usize, i64),
        arena: &'a Arena,
    ) -> Result<Value<'a>> {
        let which = if which < 0 { 1 } else { which };
        let (mut out, mut copied, mut n) = (String::new(), 0, 0);
        // MySQL finds nothing in an empty text here.
        while at <= s.len()
            && (!s.is_empty() || self.maria)
            && let Some(m) = p.captures(s, at)?
        {
            let Some(all) = m.get(0) else { break };
            n += 1;
            at = after(s, (all.start(), all.end()));
            if which != 0 && n != which {
                continue;
            }
            out.push_str(&s[copied..all.start()]);
            copied = all.end();
            if self.maria {
                put_maria(&mut out, by, &m);
            } else {
                put(&mut out, by, &m, p)?;
            }
            if out.len() > MAX_PACKET {
                cx.warn(
                    1301,
                    format!(
                        "Result of regexp_replace() was larger than max_allowed_packet \
                         ({MAX_PACKET}) - truncated"
                    ),
                );
                return Ok(Value::NULL);
            }
            if which != 0 {
                break;
            }
        }
        out.push_str(&s[copied..]);
        self.result(&out, arena)
    }
}

/// Puts what replaces a match, in which $1 stands for a group.
fn put(out: &mut String, by: &str, m: &fancy_regex::Captures<str>, p: &Pattern) -> Result<()> {
    let mut rest = by.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '\\' => match rest.next() {
                Some('u') => {
                    let digits: String = rest.clone().take(4).collect();
                    let code = u32::from_str_radix(&digits, 16).ok();
                    match code.and_then(char::from_u32).filter(|_| digits.len() == 4) {
                        Some(c) => {
                            out.push(c);
                            rest.nth(3);
                        }
                        None => out.push('u'),
                    }
                }
                c => out.extend(c),
            },
            '$' => match rest.peek() {
                Some('{') => {
                    rest.next();
                    let name: String = rest.by_ref().take_while(|&c| c != '}').collect();
                    if !p.names.contains(&name) {
                        return Err(bad_name());
                    }
                    out.push_str(m.name(&name).map_or("", |m| m.as_str()));
                }
                Some(c) if c.is_ascii_digit() => {
                    let mut n = 0;
                    let mut any = false;
                    while let Some(d) = rest.peek().and_then(|c| c.to_digit(10)) {
                        if n * 10 + d as usize > p.groups {
                            break;
                        }
                        (n, any) = (n * 10 + d as usize, true);
                        rest.next();
                    }
                    if !any {
                        return Err(outside());
                    }
                    out.push_str(m.get(n).map_or("", |m| m.as_str()));
                }
                _ => return Err(bad_name()),
            },
            c => out.push(c),
        }
    }
    Ok(())
}

/// The same for MariaDB, where \1 stands for a group.
fn put_maria(out: &mut String, by: &str, m: &fancy_regex::Captures<str>) {
    let mut rest = by.chars();
    while let Some(c) = rest.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match rest.next() {
            Some(d) if d.is_ascii_digit() => {
                let n = d as usize - '0' as usize;
                out.push_str(m.get(n).map_or("", |m| m.as_str()));
            }
            c => out.extend(c),
        }
    }
}
