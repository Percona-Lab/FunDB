//! Functions of JSON documents.

use super::{Entry, MANY, special};
use crate::error::{error, wrong_arguments};
use crate::expr::{Build, Expr};
use crate::front::Cx;
use crate::types::Type;
use fundb_collate::{Collation, Like};
use fundb_engine::{Error, Ready, Result};
use fundb_store::catalog::ColumnType;
use fundb_store::json::{self, Builder, Cell, Doc, Item, Leg, List, Path, Step, TOO_DEEP};
use fundb_store::{Arena, Kind, Value};
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashSet;

/// The longest text of a document.
pub const LONG: u32 = u32::MAX / 4;

const JSON: Type = Type::of(Kind::Json);
const NUMBER: Type = Type::of(Kind::Int);
const TRUTH: Type = Type::TRUTH.nullable();

/// A text from a document is compared exactly.
const TEXT: Type = Type {
    collation: Collation::BinaryPad,
    ..Type::of(Kind::String).length(LONG)
};

pub const TABLE: &[Entry] = &[
    special("json_valid", 1, 1, |b, a| {
        Ok(json(b, "json_valid", TRUTH, a, 1, valid))
    }),
    special("json_type", 1, 1, |b, a| {
        Ok(json(b, "json_type", TEXT.length(51), a, 1, |c| {
            Ok(Value::string(type_name(c.doc(0)?).as_bytes()))
        }))
    }),
    special("json_extract", 2, MANY, |b, a| {
        Ok(json(b, "json_extract", JSON, a, 1, extract))
    }),
    special("json_unquote", 1, 1, |b, a| {
        Ok(json(b, "json_unquote", TEXT, a, 1, unquote))
    }),
    special("json_quote", 1, 1, |b, a| {
        Ok(json(b, "json_quote", TEXT, a, 1, |c| {
            let s = c.args[0];
            if !s.is_text() {
                return Err(no_text(c.of.name));
            }
            c.write(|out| json::write_quoted(s.s, out))
        }))
    }),
    special("json_array", 0, MANY, |b, a| {
        Ok(json(b, "json_array", JSON.always(), a, 0, |c| {
            c.make(|c, b| {
                let m = b.open();
                for i in 0..c.args.len() {
                    c.member(i, b);
                }
                closed(b.close(m, false))
            })
        }))
    }),
    special("json_object", 0, MANY, |b, a| {
        if a.len() % 2 != 0 {
            return Err(wrong_arguments("JSON_OBJECT"));
        }
        Ok(json(b, "json_object", JSON.always(), a, 0, |c| {
            c.make(|c, b| {
                let m = b.open();
                for i in (0..c.args.len()).step_by(2) {
                    let key = c.args[i];
                    if key.is_null() {
                        let text = "JSON documents may not contain NULL member names.";
                        return Err(error(3158, text));
                    }
                    b.key_from(|out| key.write_text(out));
                    c.member(i + 1, b);
                }
                closed(b.close(m, true))
            })
        }))
    }),
    special("json_set", 3, MANY, |b, a| {
        changing(b, "json_set", a, |c| c.change(set::<true, true>))
    }),
    special("json_insert", 3, MANY, |b, a| {
        changing(b, "json_insert", a, |c| c.change(set::<false, true>))
    }),
    special("json_replace", 3, MANY, |b, a| {
        changing(b, "json_replace", a, |c| c.change(set::<true, false>))
    }),
    special("json_array_append", 3, MANY, |b, a| {
        changing(b, "json_array_append", a, |c| c.change(append))
    }),
    special("json_array_insert", 3, MANY, |b, a| {
        changing(b, "json_array_insert", a, |c| c.change(insert))
    }),
    special("json_remove", 2, MANY, |b, a| {
        let n = a.len();
        Ok(json(b, "json_remove", JSON, a, n, remove))
    }),
    special("json_merge_preserve", 2, MANY, |b, a| {
        Ok(json(b, "json_merge_preserve", JSON, a, 0, |c| {
            merge_all(c, merge)
        }))
    }),
    special("json_merge", 2, MANY, |b, a| {
        b.note(1287, "'JSON_MERGE' is deprecated and will be removed in a future release. Please use JSON_MERGE_PRESERVE/JSON_MERGE_PATCH instead");
        Ok(json(b, "json_merge", JSON, a, 0, |c| merge_all(c, merge)))
    }),
    special("json_merge_patch", 2, MANY, |b, a| {
        Ok(json(b, "json_merge_patch", JSON, a, 0, |c| {
            merge_all(c, patch)
        }))
    }),
    special("json_contains", 2, 3, |b, a| {
        Ok(json(b, "json_contains", TRUTH, a, 3, |c| {
            let Some(part) = c.part(2)? else {
                return Ok(Value::NULL);
            };
            Ok(truth(contains(part, c.doc(1)?)))
        }))
    }),
    special("json_overlaps", 2, 2, |b, a| {
        Ok(json(b, "json_overlaps", TRUTH, a, 2, |c| {
            Ok(truth(overlap(c.doc(0)?, c.doc(1)?)))
        }))
    }),
    special("json_memberof", 2, 2, |b, a| {
        Ok(json(b, "member of", TRUTH, a, 2, |c| {
            let list = c.doc(1)?;
            let v = c.make(|c, b| {
                c.member(0, b);
                Ok(())
            })?;
            let same = |d| json::compare(d, Doc(v.s)).is_eq();
            Ok(truth(match list.array() {
                Some(l) => l.iter().any(same),
                None => same(list),
            }))
        }))
    }),
    special("json_contains_path", 3, MANY, |b, a| {
        Ok(json(b, "json_contains_path", TRUTH, a, 2, |c| {
            let d = c.doc(0)?;
            let all = c.all(1)?;
            for i in 2..c.args.len() {
                if c.args[i].is_null() {
                    return Ok(Value::NULL);
                }
                let mut found = false;
                c.path(i, true)?.each(d, true, &mut |_, _| {
                    found = true;
                    false
                });
                if found != all {
                    return Ok(truth(found));
                }
            }
            Ok(truth(all))
        }))
    }),
    special("json_keys", 1, 2, |b, a| {
        Ok(json(b, "json_keys", JSON, a, 2, |c| {
            let (d, mut part) = (c.doc(0)?, None);
            match c.args.len() {
                1 => part = Some(d),
                _ => c.path(1, false)?.each(d, false, &mut |d, _| {
                    part = Some(d);
                    true
                }),
            }
            let Some(list) = part.and_then(Doc::object) else {
                return Ok(Value::NULL);
            };
            c.make(|_, b| {
                let m = b.open();
                list.members().for_each(|(k, _)| b.text(k));
                closed(b.close(m, false))
            })
        }))
    }),
    special("json_length", 1, 2, |b, a| {
        Ok(json(b, "json_length", NUMBER, a, 2, |c| {
            let mut d = c.doc(0)?;
            if c.args.len() == 2 {
                let (path, whole) = (c.path(1, true)?, d);
                let mut count = 0;
                path.each(whole, true, &mut |part, _| {
                    (d, count) = (part, count + 1);
                    true
                });
                if count == 0 {
                    return Ok(Value::NULL);
                }
                if path.is_wild() {
                    return Ok(Value::int(count));
                }
            }
            Ok(Value::int(match d.item() {
                Item::Array(l) | Item::Object(l) => l.len() as i64,
                _ => 1,
            }))
        }))
    }),
    special("json_depth", 1, 1, |b, a| {
        Ok(json(b, "json_depth", NUMBER, a, 1, |c| {
            Ok(Value::int(c.doc(0)?.depth() as i64))
        }))
    }),
    special("json_pretty", 1, 1, |b, a| {
        Ok(json(b, "json_pretty", TEXT, a, 1, |c| {
            let d = c.doc(0)?;
            c.write(|out| d.write_pretty(out))
        }))
    }),
    special("json_storage_size", 1, 1, |b, a| {
        Ok(json(b, "json_storage_size", NUMBER, a, 1, |c| {
            let d = c.doc(0)?;
            let size = with_buffer(|out| {
                json::write_mysql(d, out);
                out.len()
            });
            Ok(Value::int(size as i64))
        }))
    }),
    special("json_storage_free", 1, 1, |b, a| {
        Ok(json(b, "json_storage_free", NUMBER, a, 1, |c| {
            c.doc(0)?;
            Ok(Value::int(0)) // a changed document is written anew
        }))
    }),
    special("json_search", 3, MANY, |b, a| {
        Ok(json(b, "json_search", JSON, a, 3, search))
    }),
];

/// How a value of some type becomes a part of a document.
#[derive(Clone, Copy, Debug)]
pub struct Member {
    /// The number of the type of bytes.
    binary: u8,
    /// Of a BIT column: how many bytes.
    bits: u8,
    stamp: bool,
    truth: bool,
}

impl Member {
    pub fn of(t: &Type) -> Member {
        let bit = t.width == Some(ColumnType::Bit);
        Member {
            binary: match t.width {
                _ if bit => 16,
                Some(ColumnType::Char) => 254,
                Some(ColumnType::Text) => match t.length {
                    ..0x100 => 249,
                    0x100..0x1_0000 => 252,
                    0x1_0000..0x100_0000 => 250,
                    _ => 251,
                },
                _ => 15,
            },
            bits: if bit {
                t.length.max(1).div_ceil(8) as u8
            } else {
                0
            },
            stamp: t.width == Some(ColumnType::Timestamp),
            truth: t.truth,
        }
    }

    pub fn add(self, v: &Value, b: &mut Builder) {
        if v.is_integer() && self.truth {
            b.bool(v.n != 0);
        } else if v.is_integer() && self.bits > 0 {
            let all = v.n.to_be_bytes();
            b.opaque(self.binary, &all[8 - self.bits.min(8) as usize..]);
        } else {
            b.value(v, self.binary, self.stamp);
        }
    }
}

type Body = for<'a> fn(&Call<'_, 'a>) -> Result<Value<'a>>;

/// A function with the paths that are the same for all rows.
#[derive(Debug)]
pub struct Json {
    pub name: &'static str,
    /// It is NULL if one of so many arguments is.
    strict: usize,
    members: Box<[Member]>,
    paths: Box<[Option<Path>]>,
    body: Body,
}

/// One call of a function.
pub struct Call<'c, 'a> {
    of: &'c Json,
    args: &'c [Value<'a>],
    arena: &'a Arena,
}

impl Json {
    /// Reads constant documents and paths, each once.
    pub fn new(name: &'static str, mut args: Vec<Expr>) -> (Json, Vec<Expr>) {
        let documents = documents(name);
        for (i, a) in args.iter_mut().enumerate().take(64) {
            if documents >> i & 1 != 0
                && let Some(v) = a.value().filter(|v| v.kind == Kind::String)
                && let Ok(d) = with_builder(|b| json::parse(v.s, b).map(|_| b.doc().0.to_vec()))
            {
                *a = Expr::constant(&Value::text_of(Kind::Json, &d));
            }
        }
        let path = |e: &Expr| Path::parse(e.value().filter(Value::is_text)?.s).ok();
        let f = Json {
            name,
            strict: 0,
            members: args.iter().map(|a| Member::of(&a.t)).collect(),
            paths: args.iter().map(path).collect(),
            body: |_| Ok(Value::NULL),
        };
        (f, args)
    }

    pub fn with<'c, 'a>(&'c self, args: &'c [Value<'a>], arena: &'a Arena) -> Call<'c, 'a> {
        Call {
            of: self,
            args,
            arena,
        }
    }
}

impl Ready for Json {
    fn call<'a>(&self, _: &mut Cx, arena: &'a Arena, args: &[Value<'a>]) -> Result<Value<'a>> {
        if args.iter().take(self.strict).any(Value::is_null) {
            return Ok(Value::NULL);
        }
        (self.body)(&self.with(args, arena))
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// Which arguments are documents, as bits.
fn documents(name: &str) -> u64 {
    match name {
        "json_array" | "json_object" | "json_quote" | "json_unquote" | "json" => 0,
        "json_contains" | "json_overlaps" => 3,
        _ if name.starts_with("json_schema") => 3,
        "member of" => 2,
        _ if name.starts_with("json_merge") => u64::MAX,
        _ => 1,
    }
}

fn json(
    b: &mut Build,
    name: &'static str,
    t: Type,
    args: Vec<Expr>,
    strict: usize,
    body: Body,
) -> Expr {
    let args = args.into_iter().map(|a| b.exact(a)).collect();
    let (f, args) = Json::new(name, args);
    let f = Json { strict, body, ..f };
    let all = args.iter().take(strict).all(|a| a.t.not_null);
    let t = Type {
        not_null: t.not_null && all,
        ..t
    };
    b.ready(t, f, args, false)
}

/// A function that changes a document at paths, each of which has a value behind it.
fn changing(b: &mut Build, name: &'static str, a: Vec<Expr>, body: Body) -> Result<Expr> {
    if a.len() % 2 == 0 {
        return Err(wrong_arguments(name));
    }
    Ok(json(b, name, JSON, a, 1, body))
}

thread_local! {
    /// Builders that are not in use, and a buffer.
    static BUILDERS: RefCell<Vec<Builder>> = const { RefCell::new(vec![]) };
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(vec![]) };
}

/// The most that a builder or buffer keeps for the next document.
const MOST_KEPT: usize = 1 << 20;

pub fn with_builder<T>(f: impl FnOnce(&mut Builder) -> T) -> T {
    let mut b = BUILDERS.with_borrow_mut(Vec::pop).unwrap_or_default();
    b.clear();
    let out = f(&mut b);
    if b.size() <= MOST_KEPT {
        BUILDERS.with_borrow_mut(|l| l.push(b));
    }
    out
}

pub fn with_buffer<T>(f: impl FnOnce(&mut Vec<u8>) -> T) -> T {
    let mut b = BUFFER.take();
    b.clear();
    let out = f(&mut b);
    if b.capacity() <= MOST_KEPT {
        BUFFER.set(b);
    }
    out
}

pub fn closed(fits: bool) -> Result<()> {
    match fits {
        true => Ok(()),
        false => Err(error(3157, TOO_DEEP)),
    }
}

/// The text that `write` makes, in the arena.
pub fn written<'a>(arena: &'a Arena, write: impl FnOnce(&mut Vec<u8>)) -> Result<Value<'a>> {
    Ok(Value::string(with_buffer(|out| {
        write(out);
        arena.copy(out)
    })?))
}

/// What `write` makes, in the arena.
pub fn made<'a>(
    arena: &'a Arena,
    write: impl FnOnce(&mut Builder) -> Result<()>,
) -> Result<Value<'a>> {
    with_builder(|b| {
        write(b)?;
        Ok(Value::text_of(Kind::Json, arena.copy(b.doc().0)?))
    })
}

/// Reads argument `i`, counted from 0, of the function `name`.
fn parsed<'a>(s: &[u8], i: usize, name: &str, arena: &'a Arena) -> Result<Doc<'a>> {
    let v = made(arena, |b| {
        json::parse(s, b).map_err(|e| no_document(e, i, name))
    })?;
    Ok(Doc(v.s))
}

/// The error for a text in argument `i` that is no document.
pub fn no_document(e: json::Fault, i: usize, name: &str) -> Error {
    if e.text == TOO_DEEP {
        return error(3157, TOO_DEEP);
    }
    let text = format!(
        "Invalid JSON text in argument {} to function {name}: \"{}\" at position {}.",
        i + 1,
        e.text,
        e.at
    );
    error(3141, text)
}

/// The error for a value in argument `i` that is neither.
pub fn no_json(i: usize, name: &str) -> Error {
    let text = format!(
        "Invalid data type for JSON data in argument {} to function {name}; a JSON string or JSON type is required.",
        i + 1
    );
    error(3146, text)
}

pub fn parse_path(s: &[u8]) -> Result<Path> {
    Path::parse(s).map_err(|at| {
        let text = "Invalid JSON path expression. The error is around character position";
        error(3143, format!("{text} {at}."))
    })
}

pub fn from_bytes() -> Error {
    let text = "Cannot create a JSON value from a string with CHARACTER SET 'binary'.";
    error(3144, text)
}

/// A document as the text that it is without quotes, and other values as they are.
pub fn unquoted(b: &mut Build, e: Expr) -> Expr {
    match e.t.kind {
        Kind::Json => json(b, "json_unquote", TEXT, vec![e], 1, unquote),
        _ => e,
    }
}

/// CAST(e AS JSON): a text is read as a document.
pub fn to_json(b: &mut Build, e: Expr) -> Expr {
    if !e.t.compares_as_text() && e.t.kind != Kind::Bytes {
        return b.as_json(e);
    }
    json(b, "cast_as_json", JSON.always(), vec![e], 1, |c| {
        Ok(Value::text_of(Kind::Json, c.doc(0)?.0))
    })
}

fn no_text(name: &str) -> Error {
    let text = format!("Incorrect type for argument 1 in function {name}.");
    error(3064, text)
}

impl<'a> Call<'_, 'a> {
    /// Argument `i` as a document: a text is parsed.
    pub fn doc(&self, i: usize) -> Result<Doc<'a>> {
        let v = self.args[i];
        match v.kind {
            Kind::Json => Ok(Doc(v.s)),
            Kind::String | Kind::Enum | Kind::Set => parsed(v.s, i, self.of.name, self.arena),
            Kind::Bytes => Err(from_bytes()),
            _ => Err(no_json(i, self.of.name)),
        }
    }

    /// Adds argument `i` as a value: a text is a string.
    fn member(&self, i: usize, b: &mut Builder) {
        self.of.members[i].add(&self.args[i], b);
    }

    pub fn path(&self, i: usize, wild: bool) -> Result<Cow<'_, Path>> {
        let path = match &self.of.paths[i] {
            Some(p) => Cow::Borrowed(p),
            None => Cow::Owned(parse_path(self.args[i].text(self.arena))?),
        };
        if !wild && path.is_wild() {
            let text = "In this situation, path expressions may not contain the * and ** tokens or an array range.";
            return Err(error(3149, text));
        }
        Ok(path)
    }

    fn make(&self, write: impl FnOnce(&Self, &mut Builder) -> Result<()>) -> Result<Value<'a>> {
        made(self.arena, |b| write(self, b))
    }

    fn write(&self, write: impl FnOnce(&mut Vec<u8>)) -> Result<Value<'a>> {
        written(self.arena, write)
    }

    /// Document 0, or the part of it that the path in argument `i` leads to, if there is one.
    fn part(&self, i: usize) -> Result<Option<Doc<'a>>> {
        let d = self.doc(0)?;
        match self.args.len() > i {
            true => Ok(self.path(i, false)?.one(d)),
            false => Ok(Some(d)),
        }
    }

    /// Whether the argument is 'all' and not 'one'.
    fn all(&self, i: usize) -> Result<bool> {
        let s = self.args[i].text(self.arena);
        if s.eq_ignore_ascii_case(b"all") {
            return Ok(true);
        }
        if s.eq_ignore_ascii_case(b"one") {
            return Ok(false);
        }
        let text = format!(
            "The oneOrAll argument to {} may take these values: 'one' or 'all'.",
            self.of.name
        );
        Err(error(3154, text))
    }

    /// Changes the document for each pair of a path and a value.
    fn change(&self, f: Change) -> Result<Value<'a>> {
        let mut d = self.doc(0)?;
        for i in (1..self.args.len()).step_by(2) {
            if self.args[i].is_null() {
                return Ok(Value::NULL);
            }
            let path = self.path(i, false)?;
            d = Doc(self.make(|c, b| f(c, b, d, (&path, i + 1)))?.s);
        }
        Ok(Value::text_of(Kind::Json, d.0))
    }
}

/// Writes a document changed at a path by the argument with this number.
type Change = for<'a> fn(&Call<'_, 'a>, &mut Builder, Doc<'a>, (&Path, usize)) -> Result<()>;

fn set<const OLD: bool, const NEW: bool>(
    c: &Call,
    b: &mut Builder,
    d: Doc,
    (path, value): (&Path, usize),
) -> Result<()> {
    if path.one(d).is_some() {
        return closed(b.replace(d, &path.legs, &mut |b, old| {
            match OLD {
                true => c.member(value, b),
                false => b.add(old),
            }
            true
        }));
    }
    let (Some((last, before)), true) = (path.legs.split_last(), NEW) else {
        b.add(d);
        return Ok(());
    };
    // The new one comes to what is at the path before the last step.
    if json::at(d, before).is_none() {
        b.add(d);
        return Ok(());
    }
    closed(b.replace(d, before, &mut |b, old| {
        let m = match (last, old.item()) {
            (Leg::Member(key), Item::Object(l)) => {
                let m = b.open();
                for (k, d) in l.members() {
                    b.key(k);
                    b.add(d);
                }
                b.key(key);
                c.member(value, b);
                return b.close(m, true);
            }
            (Leg::Cell(_), _) => b.open(),
            _ => {
                b.add(old);
                return true;
            }
        };
        let front = matches!(last, Leg::Cell(Cell { last: true, .. }));
        if front {
            c.member(value, b);
        }
        elements(b, old);
        if !front {
            c.member(value, b);
        }
        b.close(m, false)
    }))
}

/// Adds the elements of an array, or the value if it is none.
fn elements(b: &mut Builder, d: Doc) {
    match d.array() {
        Some(l) => l.iter().for_each(|d| b.add(d)),
        None => b.add(d),
    }
}

fn append(c: &Call, b: &mut Builder, d: Doc, (path, value): (&Path, usize)) -> Result<()> {
    if path.one(d).is_none() {
        b.add(d);
        return Ok(());
    }
    closed(b.replace(d, &path.legs, &mut |b, old| {
        let m = b.open();
        elements(b, old);
        c.member(value, b);
        b.close(m, false)
    }))
}

fn insert(c: &Call, b: &mut Builder, d: Doc, (path, value): (&Path, usize)) -> Result<()> {
    let Some((Leg::Cell(cell), before)) = path.legs.split_last() else {
        let text = "A path expression is not a path to a cell in an array.";
        return Err(error(3165, text));
    };
    let Some(list) = json::exactly_at(d, before).and_then(Doc::array) else {
        b.add(d);
        return Ok(());
    };
    let at = cell.of(list.len()).unwrap_or(0).min(list.len());
    closed(b.replace(d, before, &mut |b, _| {
        let m = b.open();
        for i in 0..=list.len() {
            if i == at {
                c.member(value, b);
            }
            if i < list.len() {
                b.add(list.get(i));
            }
        }
        b.close(m, false)
    }))
}

fn remove<'a>(c: &Call<'_, 'a>) -> Result<Value<'a>> {
    let mut d = c.doc(0)?;
    for i in 1..c.args.len() {
        let path = c.path(i, false)?;
        if path.legs.is_empty() {
            let text = "The path expression '$' is not allowed in this context.";
            return Err(error(3153, text));
        }
        // `$.a[0]` is `$.a` if that is no array.
        let mut legs = &path.legs[..];
        while let Some((Leg::Cell(_), before)) = legs.split_last()
            && let Some(of) = json::at(d, before)
            && !of.is_array()
        {
            legs = before;
        }
        if !legs.is_empty() && path.one(d).is_some() {
            d = Doc(c
                .make(|_, b| closed(b.replace(d, legs, &mut |_, _| true)))?
                .s);
        }
    }
    Ok(Value::text_of(Kind::Json, d.0))
}

fn valid<'a>(c: &Call<'_, 'a>) -> Result<Value<'a>> {
    let v = c.args[0];
    if !matches!(v.kind, Kind::String | Kind::Enum | Kind::Set) {
        return Ok(truth(v.kind == Kind::Json));
    }
    match with_builder(|b| json::parse(v.s, b)) {
        Err(e) if e.text == TOO_DEEP => Err(error(3157, TOO_DEEP)),
        r => Ok(truth(r.is_ok())),
    }
}

fn extract<'a>(c: &Call<'_, 'a>) -> Result<Value<'a>> {
    let d = c.doc(0)?;
    if c.args[1..].iter().any(Value::is_null) {
        return Ok(Value::NULL);
    }
    let of = |d: Doc<'a>| Value::text_of(Kind::Json, d.0);
    if c.args.len() == 2 && !c.path(1, true)?.is_wild() {
        return Ok(c.path(1, true)?.one(d).map_or(Value::NULL, of));
    }
    let mut count = 0;
    let all = c.make(|c, b| {
        let m = b.open();
        for i in 1..c.args.len() {
            c.path(i, true)?.each(d, true, &mut |d, _| {
                b.add(d);
                true
            });
        }
        count = b.count(&m);
        closed(b.close(m, false))
    })?;
    Ok(if count == 0 { Value::NULL } else { all })
}

fn unquote<'a>(c: &Call<'_, 'a>) -> Result<Value<'a>> {
    let v = c.args[0];
    let d = match v.kind {
        Kind::Json => Doc(v.s),
        Kind::String | Kind::Bytes | Kind::Enum | Kind::Set => {
            if v.s.len() < 2 || !v.s.starts_with(b"\"") || !v.s.ends_with(b"\"") {
                return Ok(Value::string(v.s));
            }
            parsed(v.s, 0, c.of.name, c.arena)?
        }
        _ => return Err(no_text(c.of.name)),
    };
    match d.text() {
        Some(s) => Ok(Value::string(s)),
        None => c.write(|out| d.write_unquoted(out)),
    }
}

fn type_name(d: Doc) -> &'static str {
    match d.item() {
        Item::Null => "NULL",
        Item::Bool(_) => "BOOLEAN",
        Item::Int(_) => "INTEGER",
        Item::Uint(_) => "UNSIGNED INTEGER",
        Item::Double(_) => "DOUBLE",
        Item::Decimal(_) => "DECIMAL",
        Item::Text(_) => "STRING",
        Item::Time(_, true) => "TIMESTAMP",
        Item::Time(v, _) => match v.kind {
            Kind::Date => "DATE",
            Kind::Time => "TIME",
            _ => "DATETIME",
        },
        Item::Opaque(16, _) => "BIT",
        Item::Opaque(t, _) if json::is_blob(t) => "BLOB",
        Item::Opaque(..) => "OPAQUE",
        Item::Array(_) => "ARRAY",
        Item::Object(_) => "OBJECT",
    }
}

fn truth(b: bool) -> Value<'static> {
    Value::int(b as i64)
}

/// Writes what two documents become together.
type Join = fn(&mut Builder, Option<Doc>, Doc) -> bool;

fn merge_all<'a>(c: &Call<'_, 'a>, join: Join) -> Result<Value<'a>> {
    let patches = c.of.name == "json_merge_patch";
    let (mut all, mut null) = (None, false);
    for (i, v) in c.args.iter().enumerate() {
        if v.is_null() {
            null = true;
            continue;
        }
        let d = c.doc(i)?;
        if i == 0 || null && patches && !d.is_object() {
            (all, null) = (Some(d), false);
        } else if !null {
            all = Some(Doc(c.make(|_, b| closed(join(b, all, d)))?.s));
        }
    }
    Ok(match all {
        Some(d) if !null => Value::text_of(Kind::Json, d.0),
        _ => Value::NULL,
    })
}

/// Calls `f` for the keys of two objects in order.
fn keys_of<'a>(
    x: List<'a>,
    y: List<'a>,
    mut f: impl FnMut(&[u8], Option<Doc<'a>>, Option<Doc<'a>>) -> bool,
) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < x.len() || j < y.len() {
        let order = match (i < x.len(), j < y.len()) {
            (true, true) => json::compare_keys(x.key(i), y.key(j)),
            (true, false) => Ordering::Less,
            _ => Ordering::Greater,
        };
        let (a, b) = (order.is_le(), order.is_ge());
        let key = if a { x.key(i) } else { y.key(j) };
        if !f(key, a.then(|| x.get(i)), b.then(|| y.get(j))) {
            return false;
        }
        i += a as usize;
        j += b as usize;
    }
    true
}

fn merge(b: &mut Builder, x: Option<Doc>, y: Doc) -> bool {
    let Some(x) = x else {
        b.add(y);
        return true;
    };
    let m = b.open();
    let (Some(l), Some(r)) = (x.object(), y.object()) else {
        elements(b, x);
        elements(b, y);
        return b.close(m, false);
    };
    let fits = keys_of(l, r, |key, x, y| {
        b.key(key);
        match (x, y) {
            (Some(x), Some(y)) => return merge(b, Some(x), y),
            (x, y) => x.or(y).into_iter().for_each(|d| b.add(d)),
        }
        true
    });
    fits && b.close(m, true)
}

fn patch(b: &mut Builder, x: Option<Doc>, y: Doc) -> bool {
    let Some(r) = y.object() else {
        b.add(y);
        return true;
    };
    let l = x.and_then(Doc::object).unwrap_or_default();
    let m = b.open();
    let fits = keys_of(l, r, |key, x, y| {
        match (x, y) {
            (_, Some(y)) if y.is_null() => {}
            (x, Some(y)) => {
                b.key(key);
                return patch(b, x, y);
            }
            (Some(x), None) => {
                b.key(key);
                b.add(x);
            }
            _ => {}
        }
        true
    });
    fits && b.close(m, true)
}

fn contains(a: Doc, b: Doc) -> bool {
    match (a.item(), b.item()) {
        (Item::Array(x), Item::Array(y)) => y.iter().all(|e| match e.is_array() {
            // It has to be in an array that is an element too.
            true => x.iter().any(|o| o.is_array() && contains(o, e)),
            false => contains(a, e),
        }),
        (Item::Array(x), _) => x.iter().any(|e| contains(e, b)),
        (Item::Object(x), Item::Object(y)) => {
            let has = |(k, v)| x.member(k).is_some_and(|d| contains(d, v));
            y.members().all(has)
        }
        _ => json::compare(a, b).is_eq(),
    }
}

fn overlap(a: Doc, b: Doc) -> bool {
    let same = |x, y| json::compare(x, y).is_eq();
    match (a.item(), b.item()) {
        (Item::Array(x), Item::Array(y)) => x.iter().any(|e| y.iter().any(|f| same(e, f))),
        (Item::Array(x), _) => x.iter().any(|e| same(e, b)),
        (_, Item::Array(y)) => y.iter().any(|e| same(a, e)),
        (Item::Object(x), Item::Object(y)) => {
            let both = |(k, v)| x.member(k).is_some_and(|d| same(d, v));
            y.members().any(both)
        }
        (Item::Object(_), _) | (_, Item::Object(_)) => false,
        _ => same(a, b),
    }
}

/// Calls `f` with the place of each text in a document until it returns false.
fn texts<'d>(
    d: Doc<'d>,
    steps: &mut Vec<Step<'d>>,
    f: &mut dyn FnMut(&[u8], &[Step<'d>]) -> bool,
) -> bool {
    let mut go = |d, step| {
        steps.push(step);
        let more = texts(d, steps, f);
        steps.pop();
        more
    };
    match d.item() {
        Item::Text(s) => f(s, steps),
        Item::Array(l) => (0..l.len()).all(|i| go(l.get(i), Step::Index(i))),
        Item::Object(l) => l.members().all(|(k, d)| go(d, Step::Key(k))),
        _ => true,
    }
}

fn search<'a>(c: &Call<'_, 'a>) -> Result<Value<'a>> {
    let all = c.all(1)?;
    let d = c.doc(0)?;
    let mut escape = '\\';
    if let Some(v) = c.args.get(3).filter(|v| !v.is_null()) {
        let text = String::from_utf8_lossy(v.text(c.arena));
        let mut chars = text.chars();
        escape = chars.next().unwrap_or(escape);
        if chars.next().is_some() {
            return Err(error(1210, "Incorrect arguments to ESCAPE"));
        }
    }
    let like = Like::new(c.args[2].text(c.arena), escape, Collation::BinaryPad);
    let mut seen = HashSet::new();
    let mut count = 0;
    let mut list = c.make(|c, b| {
        let m = b.open();
        // A path without wildcards is shown as it is, also with `last`.
        let mut found = |path: &Path, s: &[u8], steps: &[Step]| {
            if !like.matches(s) {
                return true;
            }
            let mut place = vec![];
            if path.is_wild() {
                json::write_path(steps, &mut place);
            } else {
                path.write(&mut place);
                json::write_steps(&steps[path.legs.len()..], &mut place);
            }
            if seen.insert(place.clone()) {
                b.text(&place);
                count += 1;
            }
            all
        };
        let whole = Path::default();
        let paths = c.args.len().max(5);
        for i in 4..paths {
            let path = match c.args.get(i) {
                Some(v) if v.is_null() => {
                    count = 0;
                    break;
                }
                Some(_) => c.path(i, true)?,
                None => Cow::Borrowed(&whole),
            };
            let mut more = true;
            path.each(d, false, &mut |d, steps| {
                more = texts(d, &mut steps.to_vec(), &mut |s, steps| {
                    found(&path, s, steps)
                });
                more
            });
            if !more {
                break;
            }
        }
        closed(b.close(m, false))
    })?;
    if count == 1 {
        let one = Doc(list.s).array().map(|l| l.get(0));
        list.s = one.map_or(list.s, |d| d.0);
    }
    Ok(if count == 0 { Value::NULL } else { list })
}
