//! MariaDB's functions of JSON documents, which are texts there.

use super::json::{LONG, with_buffer, written};
use super::node::{self, Fault, Id, Node, Reader, Style, Tree, same_key};
use super::{Entry, MANY, special, text_of};
use crate::convert::NOTE;
use crate::error::{error, wrong_arguments};
use crate::expr::{Build, Expr};
use crate::front::Cx;
use crate::types::{Document, Firm, Type};
use crate::value::{to_number, whole};
use fundb_collate::{Collation, Like};
use fundb_engine::{Function, Ready, Result};
use fundb_store::json::{Leg, Path, write_quoted};
use fundb_store::{Arena, Kind, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

const TRUTH: Type = Type::TRUTH.nullable();
const NUMBER: Type = Type::of(Kind::Int).length(10);
const TEXT: Type = Type::of(Kind::String).length(LONG);
const DOCUMENT: Type = Type {
    document: Document::Whole,
    ..TEXT
};
/// A text that is compared exactly.
const EXACT: Type = Type {
    collation: Collation::BinaryPad,
    ..TEXT
};

pub const TABLE: &[Entry] = &[
    special("json_schema_valid", 2, 2, |b, a| {
        super::schema::of_texts(b, a)
    }),
    special("json_valid", 1, 1, |b, a| {
        make(b, "json_valid", TRUTH, 1, a, |c| {
            let mut r = Reader::new(c.args[0].text(c.arena));
            let fault = r.skip().and_then(|_| r.end()).err();
            if let Some(f) = fault {
                c.complain(NOTE, 0, f);
            }
            Ok(truth(fault.is_none()))
        })
    }),
    special("json_type", 1, 1, |b, a| {
        let t = Type::of(Kind::String).length(12);
        make(b, "json_type", t, 1, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            Ok(Value::string(t.get(d).type_name().as_bytes()))
        })
    }),
    special("json_extract", 2, MANY, |b, a| {
        let t = Type {
            document: Document::Extract,
            ..TEXT
        };
        make(b, "json_extract", t, 1, a, extract)
    }),
    special("json_unquote", 1, 1, |b, a| {
        make(b, "json_unquote", EXACT, 1, a, |c| {
            let s = c.args[0].text(c.arena);
            if s.trim_ascii_start().first() != Some(&b'"') {
                return Ok(Value::string(s));
            }
            match Reader::new(s).skip() {
                Ok(n) => written(c.arena, |out| n.text(out)),
                Err(f) => {
                    c.complain(0, 0, f);
                    Ok(Value::string(s))
                }
            }
        })
    }),
    special("json_quote", 1, 1, |b, a| {
        let t = EXACT.length(a[0].t.chars().saturating_mul(6).saturating_add(2));
        let text = a[0].t.is_text() || matches!(a[0].t.kind, Kind::Enum | Kind::Set);
        if !text {
            return Ok(Expr::null());
        }
        make(b, "json_quote", t, 1, a, |c| {
            written(c.arena, |out| write_quoted(c.args[0].text(c.arena), out))
        })
    }),
    special("json_array", 0, MANY, |b, a| {
        let t = made_of(&a);
        make(b, "json_array", t, 0, a, |c| {
            written(c.arena, |out| {
                out.push(b'[');
                for i in 0..c.args.len() {
                    if i > 0 {
                        out.extend_from_slice(b", ");
                    }
                    c.member(i, out);
                }
                out.push(b']');
            })
        })
    }),
    special("json_object", 0, MANY, |b, a| {
        if a.len() % 2 != 0 {
            return Err(wrong_arguments("JSON_OBJECT"));
        }
        let t = made_of(&a);
        make(b, "json_object", t, 0, a, |c| {
            written(c.arena, |out| {
                out.push(b'{');
                for i in (0..c.args.len()).step_by(2) {
                    if i > 0 {
                        out.extend_from_slice(b", ");
                    }
                    let key = match c.args[i].is_null() {
                        true => b"",
                        false => c.args[i].text(c.arena),
                    };
                    write_quoted(key, out);
                    out.extend_from_slice(b": ");
                    c.member(i + 1, out);
                }
                out.push(b'}');
            })
        })
    }),
    special("json_set", 3, MANY, |b, a| {
        pairs(&a, "JSON_SET")?;
        make(b, "json_set", DOCUMENT, 1, a, |c| {
            modify(c, &|t, d, p, v| {
                t.set(d, &p.legs, v, true, true);
                true
            })
        })
    }),
    special("json_insert", 3, MANY, |b, a| {
        pairs(&a, "JSON_INSERT")?;
        make(b, "json_insert", DOCUMENT, 1, a, |c| {
            modify(c, &|t, d, p, v| {
                t.set(d, &p.legs, v, false, true);
                true
            })
        })
    }),
    special("json_replace", 3, MANY, |b, a| {
        pairs(&a, "JSON_REPLACE")?;
        make(b, "json_replace", DOCUMENT, 1, a, |c| {
            modify(c, &|t, d, p, v| {
                t.set(d, &p.legs, v, true, false);
                true
            })
        })
    }),
    special("json_array_append", 3, MANY, |b, a| {
        pairs(&a, "JSON_ARRAY_APPEND")?;
        make(b, "json_array_append", DOCUMENT, 1, a, |c| {
            modify(c, &|t, d, p, v| {
                let Some(at) = t.first(d, &p.legs) else {
                    return false;
                };
                t.wrap(at);
                t.append(at, b"", v);
                true
            })
        })
    }),
    special("json_array_insert", 3, MANY, |b, a| {
        pairs(&a, "JSON_ARRAY_INSERT")?;
        make(b, "json_array_insert", DOCUMENT, 1, a, |c| {
            modify(c, &|t, d, p, v| {
                let Some((Leg::Cell(cell), before)) = p.legs.split_last() else {
                    return matches!(p.legs.last(), Some(Leg::Cells | Leg::Range(..)));
                };
                if let Some(list) = t.first(d, before).filter(|l| t.get(*l).kind == b'[') {
                    let size = t.get(list).count as usize;
                    let i = cell.of(size + 1).unwrap_or(size);
                    t.insert(list, i, v);
                }
                true
            })
        })
    }),
    special("json_remove", 2, MANY, |b, a| {
        let n = a.len();
        make(b, "json_remove", DOCUMENT, n, a, |c| {
            let Some((mut t, d)) = c.doc(0) else {
                return NULL;
            };
            for i in 1..c.args.len() {
                let Some(p) = c.path(i, false) else {
                    return NULL;
                };
                if p.legs.is_empty() {
                    return c.refuse(i, node::NO_ROOT, 0);
                }
                t.remove(d, &p.legs);
            }
            c.write(&t, d, Style::Loose)
        })
    }),
    special("json_merge_preserve", 2, MANY, |b, a| {
        make(b, "json_merge_preserve", DOCUMENT, 0, a, |c| {
            merge(c, false)
        })
    }),
    special("json_merge", 2, MANY, |b, a| {
        make(b, "json_merge_preserve", DOCUMENT, 0, a, |c| {
            merge(c, false)
        })
    }),
    special("json_merge_patch", 2, MANY, |b, a| {
        make(b, "json_merge_patch", DOCUMENT, 0, a, |c| merge(c, true))
    }),
    special("json_contains", 2, 3, |b, a| {
        make(b, "json_contains", TRUTH, 3, a, |c| {
            let Some((mut t, d)) = c.doc(0) else {
                return NULL;
            };
            let Some(part) = c.part(&t, d, 2) else {
                return NULL;
            };
            let Some(want) = c.parse(1, &mut t) else {
                return NULL;
            };
            Ok(truth(part.is_some_and(|p| t.holds(p, want))))
        })
    }),
    special("json_overlaps", 2, 2, |b, a| {
        make(b, "json_overlaps", TRUTH, 2, a, |c| {
            let Some((mut t, x)) = c.doc(0) else {
                return NULL;
            };
            let y = c.parse(1, &mut t);
            Ok(truth(y.is_some_and(|y| t.overlaps(x, y))))
        })
    }),
    special("json_contains_path", 3, MANY, |b, a| {
        make(b, "json_contains_path", TRUTH, 2, a, |c| {
            let Some(all) = c.all(1) else { return NULL };
            let Some((t, d)) = c.doc(0) else { return NULL };
            let mut result = all;
            for i in 2..c.args.len() {
                if c.args[i].is_null() {
                    return NULL;
                }
                let Some(p) = c.path(i, true) else {
                    return NULL;
                };
                let found = t.first(d, &p.legs).is_some();
                if found != all {
                    result = found;
                }
            }
            Ok(truth(result))
        })
    }),
    special("json_exists", 2, 2, |b, a| {
        make(b, "json_exists", TRUTH, 2, a, |c| {
            let Some(p) = c.path(1, true) else {
                return NULL;
            };
            let mut found = false;
            let read = c.find(&p, &mut |_| {
                found = true;
                false
            });
            read.map_or(NULL, |()| Ok(truth(found)))
        })
    }),
    special("json_keys", 1, 2, |b, a| {
        make(b, "json_keys", TEXT, 2, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            let Some(Some(part)) = c.part(&t, d, 1) else {
                return NULL;
            };
            if t.get(part).kind != b'{' {
                return NULL;
            }
            let mut seen = HashSet::new();
            written(c.arena, |out| {
                out.push(b'[');
                for i in t.items(part) {
                    let key = t.get(i).key;
                    if seen.insert(key) {
                        if seen.len() > 1 {
                            out.extend_from_slice(b", ");
                        }
                        quoted(key, out);
                    }
                }
                out.push(b']');
            })
        })
    }),
    special("json_length", 1, 2, |b, a| {
        make(b, "json_length", NUMBER, 2, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            let Some(Some(part)) = c.part(&t, d, 1) else {
                return NULL;
            };
            let n = t.get(part);
            Ok(Value::int(if n.is_scalar() { 1 } else { n.count as i64 }))
        })
    }),
    special("json_depth", 1, 1, |b, a| {
        make(b, "json_depth", NUMBER, 1, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            Ok(Value::int(t.depth(d) as i64))
        })
    }),
    special("json_search", 3, MANY, |b, a| {
        let escape = a.get(3).and_then(Expr::value).filter(Value::is_text);
        if escape.is_some_and(|v| String::from_utf8_lossy(v.s).chars().count() > 1) {
            return Err(error(1210, "Incorrect arguments to ESCAPE"));
        }
        make(b, "json_search", DOCUMENT, 3, a, search)
    }),
    special("json_loose", 1, 1, |b, a| {
        make(b, "json_loose", DOCUMENT, 1, a, |c| styled(c, Style::Loose))
    }),
    special("json_compact", 1, 1, |b, a| {
        make(b, "json_compact", DOCUMENT, 1, a, |c| {
            styled(c, Style::Compact)
        })
    }),
    special("json_detailed", 1, 2, |b, a| {
        make(b, "json_detailed", DOCUMENT, 2, a, |c| styled(c, c.tab()))
    }),
    special("json_pretty", 1, 2, |b, a| {
        make(b, "json_pretty", DOCUMENT, 2, a, |c| styled(c, c.tab()))
    }),
    special("json_value", 2, 2, |b, a| {
        make(b, "json_value", TEXT, 2, a, |c| {
            let Some(p) = c.path(1, false) else {
                return NULL;
            };
            let mut found = None;
            let read = c.find(&p, &mut |n| {
                found = Some(n).filter(Node::is_scalar);
                found.is_none()
            });
            match (read, found) {
                (Some(()), Some(n)) => scalar_text(&n, c.arena),
                _ => NULL,
            }
        })
    }),
    special("json_query", 2, 2, |b, a| {
        make(b, "json_query", DOCUMENT, 2, a, |c| {
            let Some(p) = c.path(1, true) else {
                return NULL;
            };
            let mut found = None;
            let read = c.find(&p, &mut |n| {
                found = Some(n).filter(|n| !n.is_scalar());
                found.is_none()
            });
            let found = read.and(found);
            Ok(found.map_or(Value::NULL, |n| Value::string(n.raw)))
        })
    }),
    special("json_normalize", 1, 1, |b, a| {
        let t = Type {
            document: Document::Whole,
            ..EXACT
        };
        make(b, "json_normalize", t, 1, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            written(c.arena, |out| t.normal(d, out))
        })
    }),
    special("json_equals", 2, 2, |b, a| {
        make(b, "json_equals", TRUTH, 2, a, |c| {
            let Some((mut t, x)) = c.doc(0) else {
                return NULL;
            };
            let Some(y) = c.parse(1, &mut t) else {
                return NULL;
            };
            Ok(truth(t.normalized(x) == t.normalized(y)))
        })
    }),
    special("json_array_intersect", 2, 2, |b, a| {
        make(b, "json_array_intersect", TEXT, 2, a, |c| {
            let second = c.doc(1);
            if let Some((t, y)) = &second
                && t.get(*y).kind != b'['
            {
                return c.refuse(1, node::SYNTAX, 1);
            }
            let (Some((x, a)), Some((y, b))) = (c.doc(0), second) else {
                return NULL;
            };
            if x.get(a).kind != b'[' {
                return NULL;
            }
            let mut have: HashMap<Vec<u8>, u32> = HashMap::new();
            for i in x.items(a) {
                *have.entry(x.normalized(i)).or_default() += 1;
            }
            let mut both = y.items(b).filter(|i| {
                let n = have.get_mut(&y.normalized(*i)).filter(|n| **n > 0);
                n.map(|n| *n -= 1).is_some()
            });
            c.list(&mut |out| {
                let i = both.next();
                i.map(|i| y.write(i, Style::Loose, 0, out)).is_some()
            })
        })
    }),
    special("json_object_to_array", 1, 1, |b, a| {
        make(b, "json_object_to_array", DOCUMENT, 1, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            if t.get(d).kind != b'{' {
                return NULL;
            }
            let mut items = t.items(d);
            c.list(&mut |out| {
                let Some(i) = items.next() else { return false };
                out.push(b'[');
                quoted(t.get(i).key, out);
                out.extend_from_slice(b", ");
                t.write(i, Style::Loose, 0, out);
                out.push(b']');
                true
            })
        })
    }),
    special("json_object_filter_keys", 2, 2, |b, a| {
        make(b, "json_object_filter_keys", TEXT, 2, a, |c| {
            let (Some((mut t, d)), Some((keys, k))) = (c.doc(0), c.doc(1)) else {
                return NULL;
            };
            if t.get(d).kind != b'{' || keys.get(k).kind != b'[' {
                return NULL;
            }
            let is_wanted = |key: &[u8]| {
                keys.items(k).map(|i| keys.get(i)).any(|n| {
                    n.kind == b'"' && same_key(&n.raw[1..n.raw.len() - 1], key, c.of.collation)
                })
            };
            let others = t.items(d).filter(|i| !is_wanted(t.get(*i).key));
            for i in others.collect::<Vec<_>>() {
                t.delete(d, i);
            }
            match t.get(d).count {
                0 => NULL,
                _ => c.write(&t, d, Style::Loose),
            }
        })
    }),
    special("json_key_value", 2, 2, |b, a| {
        make(b, "json_key_value", DOCUMENT, 2, a, |c| {
            let Some((t, d)) = c.doc(0) else { return NULL };
            let Some(p) = c.path(1, true) else {
                return NULL;
            };
            let part = t.first(d, &p.legs).filter(|i| t.get(*i).kind == b'{');
            let Some(part) = part else { return NULL };
            if t.get(part).count == 0 {
                return Ok(Value::string(b"[]"));
            }
            let mut items = t.items(part);
            c.list(&mut |out| {
                let Some(i) = items.next() else { return false };
                out.extend_from_slice(b"{\"key\": ");
                quoted(t.get(i).key, out);
                out.extend_from_slice(b", \"value\": ");
                out.extend_from_slice(t.get(i).raw);
                out.push(b'}');
                true
            })
        })
    }),
];

/// Behind the document come paths and values.
fn pairs(args: &[Expr], name: &str) -> Result<()> {
    match args.len() % 2 {
        0 => Err(wrong_arguments(name)),
        _ => Ok(()),
    }
}

const NULL: Result<Value<'static>> = Ok(Value::NULL);

fn truth(b: bool) -> Value<'static> {
    Value::int(b as i64)
}

fn quoted(key: &[u8], out: &mut Vec<u8>) {
    out.push(b'"');
    out.extend_from_slice(key);
    out.push(b'"');
}

/// How a value of some type becomes a part of a document.
#[derive(Clone, Copy, Debug)]
pub struct Member {
    document: bool,
    truth: bool,
}

impl Member {
    pub fn of(t: &Type) -> Member {
        Member {
            document: t.document != Document::No || t.kind == Kind::Json,
            truth: t.truth,
        }
    }

    pub fn write(self, v: &Value, arena: &Arena, out: &mut Vec<u8>) {
        match v.kind {
            Kind::Null => out.extend_from_slice(b"null"),
            _ if self.document => out.extend_from_slice(v.text(arena)),
            Kind::Int | Kind::Uint if self.truth => {
                out.extend_from_slice(if v.n != 0 { b"true" } else { b"false" })
            }
            Kind::Float => {
                let f = v.as_float();
                match f == f.trunc() && f.abs() < 1e15 {
                    _ if f == 0.0 => out.push(b'0'),
                    true => out.extend_from_slice(format!("{f}").as_bytes()),
                    false => out.extend_from_slice(v.text(arena)),
                }
            }
            Kind::Int | Kind::Uint | Kind::Decimal => out.extend_from_slice(v.text(arena)),
            _ => write_quoted(v.text(arena), out),
        }
    }
}

type Body = for<'a> fn(&mut Call<'_, '_, 'a>) -> Result<Value<'a>>;

/// A function with the paths that are the same for all rows.
#[derive(Debug)]
struct MariaJson {
    name: &'static str,
    /// It is NULL if one of so many arguments is.
    strict: usize,
    members: Box<[Member]>,
    paths: Box<[Option<Path>]>,
    collation: Collation,
    body: Body,
}

/// One call of a function.
struct Call<'c, 'x, 'a> {
    of: &'c MariaJson,
    args: &'c [Value<'a>],
    arena: &'a Arena,
    cx: &'c mut Cx<'x>,
}

fn make(
    b: &mut Build,
    name: &'static str,
    mut t: Type,
    strict: usize,
    args: Vec<Expr>,
    body: Body,
) -> Result<Expr> {
    let from = text_of(&args);
    if t.kind == Kind::String && t.collation != Collation::BinaryPad {
        t.firm = from.firm.min(Firm::Implicit);
        t.collation = match args.iter().any(|a| a.t.compares_as_text()) {
            true if name != "json_type" => from.collation,
            _ => b.text,
        };
    }
    let path = |e: &Expr| node::parse_path(e.value().filter(Value::is_text)?.s).ok();
    let f = MariaJson {
        name,
        strict,
        members: args.iter().map(|a| Member::of(&a.t)).collect(),
        paths: args.iter().map(path).collect(),
        collation: args.first().map_or(b.text, |a| a.t.collation),
        body,
    };
    Ok(b.ready(t, f, args, false))
}

/// The type of a document that is made of values.
fn made_of(args: &[Expr]) -> Type {
    let chars = args.iter().map(|a| a.t.chars().saturating_add(7));
    DOCUMENT.always().length(chars.fold(2, u32::saturating_add))
}

impl Ready for MariaJson {
    fn call<'a>(&self, cx: &mut Cx, arena: &'a Arena, args: &[Value<'a>]) -> Result<Value<'a>> {
        if args.iter().take(self.strict).any(Value::is_null) {
            return NULL;
        }
        (self.body)(&mut Call {
            of: self,
            args,
            arena,
            cx,
        })
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

/// What is wrong with argument `i` of a function.
pub fn message(f: Fault, name: &str, i: usize) -> String {
    let n = i + 1;
    let of = format!("argument {n} to function '{name}'");
    let at = format!("at position {}", f.at);
    match f.code {
        node::BROKEN => format!("Broken JSON string in {of} {at}"),
        node::DISALLOWED => format!("Character disallowed in JSON in {of} {at}"),
        node::ENDS => format!("Unexpected end of JSON text in {of}"),
        node::SYNTAX => format!("Syntax error in JSON text in {of} {at}"),
        node::ESCAPE => format!("Incorrect escaping in JSON text in {of} {at}"),
        node::PATH_ENDS => format!("Unexpected end of JSON path in {of}"),
        node::PATH_SYNTAX => format!("Syntax error in JSON path in {of} {at}"),
        node::NO_WILDCARD => format!("Wildcards or range in JSON path not allowed in {of}"),
        node::ONE_OR_ALL => {
            format!("Argument {n} to function '{name}' must be \"one\" or \"all\".")
        }
        _ => format!("Path expression '$' is not allowed in {of}."),
    }
}

impl<'c, 'a> Call<'c, '_, 'a> {
    fn complain(&mut self, level: u32, i: usize, f: Fault) {
        self.cx.warn(f.code | level, message(f, self.of.name, i));
    }

    /// NULL with a warning.
    fn refuse(&mut self, i: usize, code: u32, at: usize) -> Result<Value<'a>> {
        self.complain(0, i, Fault { code, at });
        NULL
    }

    /// Adds argument `i` to the documents, or gives a warning.
    fn parse(&mut self, i: usize, t: &mut Tree<'a>) -> Option<Id> {
        let read = t.parse(self.args[i].text(self.arena));
        read.map_err(|f| self.complain(0, i, f)).ok()
    }

    fn doc(&mut self, i: usize) -> Option<(Tree<'a>, Id)> {
        let mut t = Tree::default();
        let id = self.parse(i, &mut t)?;
        Some((t, id))
    }

    fn path(&mut self, i: usize, wild: bool) -> Option<Cow<'c, Path>> {
        let path = match &self.of.paths[i] {
            Some(p) => Ok(Cow::Borrowed(p)),
            None => node::parse_path(self.args[i].text(self.arena)).map(Cow::Owned),
        };
        let path = path.and_then(|p| match !wild && p.is_wild() {
            true => Err(Fault {
                code: node::NO_WILDCARD,
                at: 0,
            }),
            false => Ok(p),
        });
        path.map_err(|f| self.complain(0, i, f)).ok()
    }

    /// Calls `f` with the parts of document 0 that a path leads to, until it returns false. What
    /// follows that in the text is not read. Nothing after a warning.
    fn find(&mut self, p: &Path, f: &mut dyn FnMut(Node<'a>) -> bool) -> Option<()> {
        let s = self.args[0].text(self.arena);
        if p.legs.contains(&Leg::Anywhere) {
            let (t, d) = self.doc(0)?;
            t.find(d, &p.legs, &mut |i| f(t.get(i)));
            return Some(());
        }
        let mut r = Reader::new(s);
        let read = r.find(&p.legs, f);
        let read = read.and_then(|all| if all { r.end() } else { Ok(()) });
        read.map_err(|f| self.complain(0, 0, f)).ok()
    }

    /// The part of a document that the path in argument `i` leads to, if there is such a path.
    /// Nothing after a warning.
    fn part(&mut self, t: &Tree<'a>, d: Id, i: usize) -> Option<Option<Id>> {
        if i >= self.args.len() {
            return Some(Some(d));
        }
        let p = self.path(i, false)?;
        Some(t.first(d, &p.legs))
    }

    /// Whether argument `i` is 'all' and not 'one'.
    fn all(&mut self, i: usize) -> Option<bool> {
        let s = self.args[i].text(self.arena).to_ascii_lowercase();
        match &s[..] {
            b"one" => Some(false),
            b"all" => Some(true),
            _ => {
                _ = self.refuse(i, node::ONE_OR_ALL, 0);
                None
            }
        }
    }

    /// Writes argument `i` as a part of a document.
    fn member(&self, i: usize, out: &mut Vec<u8>) {
        self.of.members[i].write(&self.args[i], self.arena, out);
    }

    fn write(&self, t: &Tree, d: Id, style: Style) -> Result<Value<'a>> {
        written(self.arena, |out| t.write(d, style, 0, out))
    }

    /// An array of what `item` writes as long as it returns true, or NULL if there is nothing.
    fn list(&self, item: &mut dyn FnMut(&mut Vec<u8>) -> bool) -> Result<Value<'a>> {
        let mut any = false;
        let v = written(self.arena, |out| {
            out.push(b'[');
            loop {
                let before = out.len();
                if any {
                    out.extend_from_slice(b", ");
                }
                if !item(out) {
                    out.truncate(before);
                    break;
                }
                any = true;
            }
            out.push(b']');
        })?;
        Ok(if any { v } else { Value::NULL })
    }

    /// The spaces for each level that argument 1 asks for.
    fn tab(&self) -> Style {
        const MOST: i64 = 20;
        match self.args.get(1) {
            Some(v) => Style::Lines(whole(v, self.arena).clamp(0, MOST) as usize),
            None => Style::Lines(4),
        }
    }
}

fn styled<'a>(c: &mut Call<'_, '_, 'a>, style: Style) -> Result<Value<'a>> {
    let Some((t, d)) = c.doc(0) else { return NULL };
    c.write(&t, d, style)
}

/// What a function does at a path with a new value. It returns whether the result is not NULL.
type Change<'f> = dyn for<'t> Fn(&mut Tree<'t>, Id, &'t Path, Id) -> bool + 'f;

fn modify<'a>(c: &mut Call<'_, '_, 'a>, change: &Change) -> Result<Value<'a>> {
    let mut paths = vec![];
    let mut fault = false;
    for i in (1..c.args.len().saturating_sub(1)).step_by(2) {
        // What is wrong matters in the order of the arguments.
        if c.args[i].is_null() {
            fault = true;
            break;
        }
        paths.push(match c.of.paths[i].as_ref().filter(|p| !p.is_wild()) {
            Some(p) => Ok(Cow::Borrowed(p)),
            None => Err(i),
        });
    }
    let Some((t, d)) = c.doc(0) else { return NULL };
    let mut made: Vec<Cow<Path>> = vec![];
    let mut values: Vec<&'a [u8]> = vec![];
    for (n, p) in paths.into_iter().enumerate() {
        match p {
            Ok(p) => made.push(p),
            Err(i) => match c.path(i, false) {
                Some(p) => made.push(p),
                None => return NULL,
            },
        }
        let i = 2 + 2 * n;
        let text = with_buffer(|out| {
            c.member(i, out);
            c.arena.copy(out)
        })?;
        if c.of.members[i].document
            && let Err(f) = Tree::default().parse(text)
        {
            c.complain(0, i, f);
            return NULL;
        }
        values.push(text);
    }
    if fault {
        return NULL;
    }
    let mut t: Tree = t;
    for (p, v) in made.iter().zip(values) {
        let Ok(v) = t.parse(v) else { return NULL };
        if !change(&mut t, d, p, v) {
            return NULL;
        }
    }
    c.write(&t, d, Style::Loose)
}

fn merge<'a>(c: &mut Call<'_, '_, 'a>, patch: bool) -> Result<Value<'a>> {
    let mut t = Tree::default();
    let (mut doc, mut null) = (None, false);
    for i in 0..c.args.len() {
        if c.args[i].is_null() {
            null = true;
            continue;
        }
        let Some(d) = c.parse(i, &mut t) else {
            return NULL;
        };
        match doc {
            _ if i == 0 || null && patch && t.get(d).kind != b'{' => (doc, null) = (Some(d), false),
            _ if null => {}
            Some(before) if patch => doc = Some(t.patch(Some(before), d)),
            Some(before) => t.merge(before, d),
            None => doc = Some(d),
        }
    }
    match doc {
        Some(d) if !null => c.write(&t, d, Style::Loose),
        _ => NULL,
    }
}

fn extract<'a>(c: &mut Call<'_, '_, 'a>) -> Result<Value<'a>> {
    if c.args[1..].iter().any(Value::is_null) {
        return NULL;
    }
    let mut paths = vec![];
    let single = c.args.len() == 2 && c.of.paths[1].as_ref().is_some_and(|p| !p.is_wild());
    if single {
        let Some(p) = c.path(1, true) else {
            return NULL;
        };
        let mut found: Option<Node> = None;
        let read = c.find(&p, &mut |n| {
            found.get_or_insert(n);
            true
        });
        let Some(n) = read.and(found) else {
            return NULL;
        };
        if n.is_scalar() {
            return Ok(Value::string(n.raw));
        }
        let mut t = Tree::default();
        let Ok(d) = t.parse(n.raw) else { return NULL };
        return c.write(&t, d, Style::Loose);
    }
    let Some((t, d)) = c.doc(0) else { return NULL };
    for i in 1..c.args.len() {
        let Some(p) = c.path(i, true) else {
            return NULL;
        };
        paths.push(p);
    }
    if let [p] = &paths[..]
        && !p.is_wild()
    {
        let found = t.first(d, &p.legs);
        return found.map_or(NULL, |i| c.write(&t, i, Style::Loose));
    }
    let mut found = vec![];
    for p in &paths {
        t.find(d, &p.legs, &mut |i| {
            found.push(i);
            true
        });
    }
    found.sort_by_key(|i| t.get(*i).raw.as_ptr() as usize);
    let mut found = found.into_iter();
    c.list(&mut |out| {
        let i = found.next();
        i.map(|i| t.write(i, Style::Loose, 0, out)).is_some()
    })
}

/// What JSON_VALUE makes of a scalar.
pub fn scalar_text<'a>(n: &Node, arena: &'a Arena) -> Result<Value<'a>> {
    Ok(match n.kind {
        b'n' => Value::NULL,
        b't' => Value::string(b"1"),
        b'f' => Value::string(b"0"),
        _ => return written(arena, |out| n.text(out)),
    })
}

fn search<'a>(c: &mut Call<'_, '_, 'a>) -> Result<Value<'a>> {
    let Some(all) = c.all(1) else { return NULL };
    let Some((t, d)) = c.doc(0) else { return NULL };
    let escape = c.args.get(3).filter(|v| !v.is_null());
    let escape = escape.and_then(|v| {
        let text = String::from_utf8_lossy(v.text(c.arena));
        text.chars().next()
    });
    let collation = c.of.collation;
    let like = Like::new(c.args[2].text(c.arena), escape.unwrap_or('\\'), collation);
    let mut within = HashSet::new();
    for i in 4..c.args.len() {
        if c.args[i].is_null() {
            return NULL;
        }
        let Some(p) = c.path(i, true) else {
            return NULL;
        };
        t.find(d, &p.legs, &mut |i| {
            within.insert(i);
            true
        });
    }
    let mut s = Search {
        t: &t,
        like: &|s| like.matches(s),
        within: &within,
        all,
        found: vec![],
    };
    s.look(d, &mut b"$".to_vec(), c.args.len() <= 4);
    if let [one] = &s.found[..] {
        return written(c.arena, |out| quoted(one, out));
    }
    let mut found = s.found.iter();
    c.list(&mut |out| found.next().map(|p| quoted(p, out)).is_some())
}

/// Looks for a text in a document.
struct Search<'s, 'a> {
    t: &'s Tree<'a>,
    like: &'s dyn Fn(&[u8]) -> bool,
    /// The parts to look at.
    within: &'s HashSet<Id>,
    all: bool,
    found: Vec<Vec<u8>>,
}

impl Search<'_, '_> {
    fn look(&mut self, id: Id, path: &mut Vec<u8>, inside: bool) {
        if !self.found.is_empty() && !self.all {
            return;
        }
        let (n, inside) = (self.t.get(id), inside || self.within.contains(&id));
        if n.is_scalar() {
            let fits = inside
                && with_buffer(|out| {
                    n.text(out);
                    (self.like)(out)
                });
            if fits {
                self.found.push(path.clone());
            }
            return;
        }
        let size = path.len();
        for (i, item) in self.t.items(id).enumerate() {
            match n.kind {
                b'{' => {
                    path.push(b'.');
                    path.extend_from_slice(self.t.get(item).key);
                }
                _ => path.extend_from_slice(format!("[{i}]").as_bytes()),
            }
            fundb_parser::deep(|| self.look(item, path, inside));
            path.truncate(size);
        }
    }
}

impl Build {
    /// `e IS JSON`. `kind` is what it has to be besides, and `unique` if no object has a key twice.
    pub fn is_document(&mut self, e: Expr, kind: u8, unique: bool) -> Expr {
        let args = vec![e, Expr::info(kind as i64 | (unique as i64) << 8)];
        let f: Function = |_, arena, a| {
            let (kind, unique) = (a[1].n as u8, a[1].n >> 8 != 0);
            let mut r = Reader::new(a[0].text(arena));
            let read = r.skip().and_then(|n| r.end().map(|()| n));
            let is = read.is_ok_and(|n| match kind {
                0 => true,
                b's' => n.is_scalar(),
                k => n.kind == k,
            });
            let mut t = Tree::default();
            let is = is
                && (!unique || {
                    let d = t.parse(a[0].text(arena));
                    d.is_ok_and(|d| t.is_unique(d))
                });
            Ok(truth(is))
        };
        self.strict(TRUTH, f, args)
    }

    /// The value of JSON_EXTRACT as the number that it counts as.
    pub fn counted(&self, e: Expr) -> Expr {
        if e.t.document < Document::Counted {
            return e;
        }
        let t = Type {
            not_null: e.t.not_null,
            ..Type::of(Kind::Float)
        };
        let f: Function = |_, arena, a| Ok(Value::float(to_number(&a[0], arena).as_float()));
        self.strict(t, f, vec![self.extracted(e)])
    }

    /// The same as a text.
    pub fn extracted(&self, e: Expr) -> Expr {
        if e.t.document < Document::Counted {
            return e;
        }
        let t = Type {
            document: Document::No,
            ..e.t
        };
        let f: Function = |_, arena, a| {
            let mut r = Reader::new(a[0].s);
            Ok(match r.skip() {
                Ok(n) if n.kind == b't' => Value::string(b"1"),
                Ok(n) if !n.is_scalar() || matches!(n.kind, b'f' | b'n') => Value::string(b"0"),
                Ok(n) => return written(arena, |out| n.text(out)),
                Err(_) => a[0],
            })
        };
        self.strict(t, f, vec![e])
    }

    /// What `e` stands for where it is compared with `other`: the text in a string that
    /// JSON_EXTRACT returns.
    pub fn compared(&self, e: Expr, other: &Type) -> Expr {
        let number = other.is_time() || other.is_number() || other.kind == Kind::Time;
        if e.t.document != Document::Extract || other.document == Document::Extract || number {
            return e;
        }
        let t = Type {
            document: Document::No,
            ..e.t
        };
        let f: Function = |_, arena, a| match Reader::new(a[0].s).skip() {
            Ok(n) if n.kind == b'"' => written(arena, |out| n.text(out)),
            _ => Ok(a[0]),
        };
        self.strict(t, f, vec![e])
    }
}

/// What a row adds to a JSON_ARRAYAGG or, with the name of a member, to a JSON_OBJECTAGG. It is
/// NULL if the name is.
pub fn member(b: &Build, args: Vec<Expr>, t: Type) -> Expr {
    let f = MariaJson {
        name: "json_arrayagg",
        strict: args.len() - 1,
        members: args.iter().map(|a| Member::of(&a.t)).collect(),
        paths: args.iter().map(|_| None).collect(),
        collation: t.collation,
        body: |c| {
            written(c.arena, |out| {
                if c.args.len() > 1 {
                    write_quoted(c.args[0].text(c.arena), out);
                    out.push(b':');
                }
                c.member(c.args.len() - 1, out);
            })
        },
    };
    b.ready(t, f, args, false)
}

/// The members or items of a document between its brackets.
pub fn enclosed(b: &Build, e: Expr, object: bool) -> Expr {
    let f: Function = match object {
        true => |_, arena, a| between(arena, b'{', a[0].s, b'}'),
        false => |_, arena, a| between(arena, b'[', a[0].s, b']'),
    };
    b.strict(e.t, f, vec![e])
}

fn between<'a>(arena: &'a Arena, from: u8, s: &[u8], to: u8) -> Result<Value<'a>> {
    written(arena, |out| {
        out.push(from);
        out.extend_from_slice(s);
        out.push(to);
    })
}

/// CAST(... AS JSON)
pub fn cast(b: &mut Build, e: Expr) -> Result<Expr> {
    make(b, "cast_as_json", DOCUMENT, 1, vec![e], |c| {
        if c.args[0].is_text() {
            return styled(c, Style::Loose);
        }
        written(c.arena, |out| c.member(0, out))
    })
}
