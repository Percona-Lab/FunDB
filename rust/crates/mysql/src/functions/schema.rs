//! Checks documents against a JSON schema: draft 4 for MySQL, and the keywords of newer drafts for
//! MariaDB.

use super::json::{Json, with_builder};
use super::{Entry, special};
use crate::error::error;
use crate::expr::{Build, Expr};
use crate::front::Cx;
use crate::types::Type;
use fancy_regex::Regex;
use fundb_engine::{Error, Ready, Result};
use fundb_store::json::{self, Doc, Item, List};
use fundb_store::{Arena, Kind, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub const TABLE: &[Entry] = &[
    special("json_schema_valid", 2, 2, |b, a| {
        Ok(made(b, "json_schema_valid", Type::TRUTH, a))
    }),
    special("json_schema_validation_report", 2, 2, |b, a| {
        let t = Type::of(Kind::Json);
        Ok(made(b, "json_schema_validation_report", t, a))
    }),
];

fn made(b: &Build, name: &'static str, t: Type, args: Vec<Expr>) -> Expr {
    let (of, args) = Json::new(name, args);
    let schema = args[0].value().filter(|v| v.kind == Kind::Json);
    let patterns = schema.map(|v| Patterns::of(Doc(v.s)));
    let t = Type {
        not_null: args.iter().all(|a| a.t.not_null),
        ..t
    };
    b.ready(t, Valid { of, patterns }, args, true)
}

#[derive(Debug)]
struct Valid {
    of: Json,
    /// Those of a constant schema.
    patterns: Option<Patterns>,
}

impl Ready for Valid {
    fn call<'a>(&self, cx: &mut Cx, arena: &'a Arena, a: &[Value<'a>]) -> Result<Value<'a>> {
        let c = self.of.with(a, arena);
        let schema = c.doc(0)?;
        let name = self.of.name;
        if !schema.is_object() {
            let text = format!(
                "Invalid JSON type in argument 1 to function {name}; an object is required."
            );
            return Err(error(3853, text));
        }
        let d = c.doc(1)?;
        let own;
        let patterns = match &self.patterns {
            Some(p) => p,
            None => {
                own = Patterns::of(schema);
                &own
            }
        };
        let report = name == "json_schema_validation_report";
        let failure = Check::new(schema, patterns, false).run(d)?;
        if !report {
            if let Some(f) = &failure
                && let Ok(front) = cx.front::<crate::front::Front>()
            {
                front.shared().unfit = f.reason();
            }
            return Ok(Value::int(failure.is_none() as i64));
        }
        super::made_json(arena, |b| {
            let m = b.open();
            b.key(b"valid");
            b.bool(failure.is_none());
            if let Some(f) = &failure {
                for (key, text) in [
                    (&b"reason"[..], &*f.reason()),
                    (b"schema-location", &f.schema),
                    (b"document-location", &f.doc),
                    (b"schema-failed-keyword", f.keyword),
                ] {
                    b.key(key);
                    b.text(text.as_bytes());
                }
            }
            super::closed(b.close(m, true))
        })
    }

    fn name(&self) -> &'static str {
        self.of.name
    }
}

/// The regular expressions in a schema. Those that are wrong have none.
#[derive(Debug, Default)]
pub struct Patterns(HashMap<Box<[u8]>, Option<Regex>>);

impl Patterns {
    pub fn of(schema: Doc) -> Patterns {
        let mut out = Patterns::default();
        out.add(schema);
        out
    }

    fn add(&mut self, d: Doc) {
        let mut insert = |s: &[u8]| {
            let r = std::str::from_utf8(s).ok().and_then(|s| Regex::new(s).ok());
            self.0.insert(s.into(), r);
        };
        match d.item() {
            Item::Array(l) => l.iter().for_each(|d| self.add(d)),
            Item::Object(l) => {
                for (key, d) in l.members() {
                    match (key, d.text(), d.object()) {
                        (b"pattern", Some(s), _) => insert(s),
                        (b"patternProperties", _, Some(l)) => {
                            l.members().for_each(|(k, _)| insert(k));
                        }
                        _ => {}
                    }
                }
                l.members().for_each(|(_, d)| self.add(d));
            }
            _ => {}
        }
    }
}

/// The first thing in a document that a schema does not allow.
pub struct Failure {
    keyword: &'static str,
    /// Where it is, as pointers.
    schema: String,
    doc: String,
}

impl Failure {
    pub fn reason(&self) -> String {
        let Failure {
            keyword,
            schema,
            doc,
        } = self;
        format!(
            "The JSON document location '{doc}' failed requirement '{keyword}' at JSON Schema location '{schema}'"
        )
    }
}

/// A step of a pointer.
#[derive(Clone, Copy)]
enum Step<'d> {
    /// It begins anew with the pointer of a reference.
    Root(&'d [u8]),
    Key(&'d [u8]),
    Index(usize),
}

/// A JSON pointer as a part of a URL.
fn pointer(steps: &[Step]) -> String {
    let root = steps.iter().rposition(|s| matches!(s, Step::Root(_)));
    let mut out = String::new();
    for s in &steps[root.unwrap_or(0)..] {
        match s {
            Step::Root(s) => {
                out.push('#');
                out.push_str(&String::from_utf8_lossy(s.strip_prefix(b"#").unwrap_or(s)));
            }
            Step::Index(i) => out.push_str(&format!("/{i}")),
            Step::Key(k) => {
                out.push('/');
                for c in *k {
                    match c {
                        b'~' => out.push_str("~0"),
                        b'/' => out.push_str("~1"),
                        b'-' | b'_' | b'.' | b'$' | b'&' | b'+' | b':' | b'=' | b'@' => {
                            out.push(*c as char);
                        }
                        c if c.is_ascii_alphanumeric() => out.push(*c as char),
                        c => out.push_str(&format!("%{c:02X}")),
                    }
                }
            }
        }
    }
    out
}

/// A reference within a document without the signs that a URL needs.
fn unescaped(s: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut i = 0;
    while i < s.len() {
        let code = s
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        let code = code.and_then(|h| u8::from_str_radix(h, 16).ok());
        match code.filter(|_| s[i] == b'%') {
            Some(c) => {
                out.push(c);
                i += 3;
            }
            None => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    out
}

type Found = Option<Failure>;

pub struct Check<'d> {
    root: Doc<'d>,
    patterns: &'d Patterns,
    maria: bool,
    schema: Vec<Step<'d>>,
    doc: Vec<Step<'d>>,
    /// Nobody will see where a failure is.
    quiet: bool,
    depth: usize,
    /// What is wrong with the schema itself.
    error: Option<Error>,
}

const SIGNS: [(&str, &str, Ordering); 2] = [
    ("minimum", "exclusiveMinimum", Ordering::Less),
    ("maximum", "exclusiveMaximum", Ordering::Greater),
];

fn number(s: List, key: &str) -> Option<f64> {
    let d = s.member(key.as_bytes())?;
    is_number(d).then(|| d.as_float())
}

fn is_number(d: Doc) -> bool {
    matches!(
        d.item(),
        Item::Int(_) | Item::Uint(_) | Item::Double(_) | Item::Decimal(_)
    )
}

fn is_true(d: Option<Doc>) -> bool {
    d.is_some_and(|d| matches!(d.item(), Item::Bool(true)))
}

fn list<'d>(s: List<'d>, key: &str) -> Option<List<'d>> {
    s.member(key.as_bytes())?.array()
}

fn object<'d>(s: List<'d>, key: &str) -> List<'d> {
    let d = s.member(key.as_bytes()).and_then(Doc::object);
    d.unwrap_or_default()
}

fn same(a: Doc, b: Doc) -> bool {
    json::compare(a, b).is_eq()
}

fn is_of(kind: &[u8], d: Doc) -> bool {
    match kind {
        b"object" => d.is_object(),
        b"array" => d.is_array(),
        b"string" => d.text().is_some(),
        b"null" => d.is_null(),
        b"boolean" => matches!(d.item(), Item::Bool(_)),
        b"number" => is_number(d),
        b"integer" => matches!(d.item(), Item::Int(_) | Item::Uint(_)),
        _ => false,
    }
}

impl<'d> Check<'d> {
    pub fn new(root: Doc<'d>, patterns: &'d Patterns, maria: bool) -> Check<'d> {
        Check {
            root,
            patterns,
            maria,
            schema: vec![Step::Root(b"#")],
            doc: vec![Step::Root(b"#")],
            quiet: maria,
            depth: 0,
            error: None,
        }
    }

    pub fn run(mut self, d: Doc<'d>) -> Result<Found> {
        let failure = self.check(self.root, d);
        match self.error {
            Some(e) => Err(e),
            None => Ok(failure),
        }
    }

    fn fail(&self, keyword: &'static str) -> Found {
        let of = |steps: &[Step]| match self.quiet {
            true => String::new(),
            false => pointer(steps),
        };
        Some(Failure {
            keyword,
            schema: of(&self.schema),
            doc: of(&self.doc),
        })
    }

    fn matches(&self, pattern: &[u8], s: &[u8]) -> bool {
        let text = String::from_utf8_lossy(s);
        match self.patterns.0.get(pattern) {
            Some(Some(r)) => r.is_match(&*text).unwrap_or(false),
            _ => !self.maria, // the servers do not complain about such a pattern
        }
    }

    /// Checks with another part of the schema, at a place in it.
    fn sub(&mut self, steps: &[Step<'d>], schema: Doc<'d>, d: Doc<'d>) -> Found {
        let n = self.schema.len();
        self.schema.extend_from_slice(steps);
        let out = self.check(schema, d);
        self.schema.truncate(n);
        out
    }

    /// The same for a part of the document.
    fn within(&mut self, at: Step<'d>, steps: &[Step<'d>], schema: Doc<'d>, d: Doc<'d>) -> Found {
        self.doc.push(at);
        let out = self.sub(steps, schema, d);
        self.doc.pop();
        out
    }

    fn fits(&mut self, schema: Doc<'d>, d: Doc<'d>) -> bool {
        let was = std::mem::replace(&mut self.quiet, true);
        let out = self.check(schema, d).is_none();
        self.quiet = was;
        out
    }

    /// The schema that a reference leads to.
    fn find(&self, to: &[u8]) -> Option<Doc<'d>> {
        let to = unescaped(to.strip_prefix(b"#").unwrap_or(to));
        let mut at = self.root;
        for step in to.split(|&c| c == b'/').skip(1) {
            let step = String::from_utf8_lossy(step);
            let step = step.replace("~1", "/").replace("~0", "~");
            at = match at.item() {
                Item::Object(l) => l.member(step.as_bytes())?,
                Item::Array(l) => {
                    let i: usize = step.parse().ok()?;
                    (i < l.len()).then(|| l.get(i))?
                }
                _ => return None,
            };
        }
        Some(at)
    }

    fn check(&mut self, schema: Doc<'d>, d: Doc<'d>) -> Found {
        if self.maria && matches!(schema.item(), Item::Bool(false)) {
            return self.fail("false");
        }
        let s = schema.object()?;
        if self.error.is_some() || self.depth == 100 {
            return None;
        }
        self.depth += 1;
        let out = self.object(s, d);
        self.depth -= 1;
        out
    }

    fn object(&mut self, s: List<'d>, d: Doc<'d>) -> Found {
        if let Some(to) = s.member(b"$ref") {
            let to = to.text()?;
            if !to.starts_with(b"#") {
                let what = "references to external JSON Schema documents";
                let text = format!("This version of MySQL doesn't yet support '{what}'");
                self.error = Some(error(1235, text));
                return None;
            }
            let schema = self.find(to)?;
            return self.sub(&[Step::Root(to)], schema, d);
        }
        if let Some(kinds) = s.member(b"type") {
            let is = |k: Doc| k.text().is_some_and(|k| is_of(k, d));
            let fits = match kinds.array() {
                Some(l) => l.iter().any(is),
                None => is(kinds),
            };
            if !fits {
                return self.fail("type");
            }
        }
        let mut failure = match d.item() {
            Item::Text(t) => self.text(s, t),
            Item::Array(l) => self.array(s, l),
            Item::Object(l) => self.members(s, d, l),
            _ if is_number(d) => self.number(s, d),
            _ => None,
        };
        if failure.is_none() && self.maria {
            failure = self.rest(s, d);
        }
        if failure.is_some() || self.error.is_some() {
            return failure;
        }
        if list(s, "enum").is_some_and(|l| !l.iter().any(|e| same(e, d))) {
            return self.fail("enum");
        }
        if self.maria && s.member(b"const").is_some_and(|c| !same(c, d)) {
            return self.fail("const");
        }
        for (key, least) in [("allOf", usize::MAX), ("anyOf", 1), ("oneOf", 1)] {
            let Some(l) = list(s, key).filter(|l| !l.is_empty()) else {
                continue;
            };
            let n = l.iter().filter(|x| self.fits(*x, d)).count();
            if n < least.min(l.len()) || key == "oneOf" && n > 1 {
                return self.fail(key);
            }
        }
        if let Some(not) = s.member(b"not")
            && self.fits(not, d)
            && self.error.is_none()
        {
            return self.fail("not");
        }
        if let (Some(condition), true) = (s.member(b"if"), self.maria) {
            let next = if self.fits(condition, d) {
                "then"
            } else {
                "else"
            };
            return self.check(s.member(next.as_bytes())?, d);
        }
        None
    }

    /// Checks a number of characters, items or members.
    fn size(&self, s: List, least: &'static str, most: &'static str, n: usize) -> Found {
        if number(s, least).is_some_and(|l| (n as f64) < l) {
            return self.fail(least);
        }
        number(s, most).filter(|&l| n as f64 > l)?;
        self.fail(most)
    }

    fn text(&self, s: List, t: &[u8]) -> Found {
        let n = t.iter().filter(|&&b| b & 0xc0 != 0x80).count();
        if let Some(f) = self.size(s, "minLength", "maxLength", n) {
            return Some(f);
        }
        let pattern = s.member(b"pattern").and_then(Doc::text)?;
        match self.matches(pattern, t) {
            true => None,
            false => self.fail("pattern"),
        }
    }

    fn number(&self, s: List, d: Doc) -> Found {
        for (key, exclusive, beyond) in SIGNS {
            let order = |key: &str| {
                let limit = s.member(key.as_bytes()).filter(|l| is_number(*l))?;
                Some(json::compare(d, limit))
            };
            let way = order(key);
            if self.maria {
                if order(exclusive).is_some_and(|o| o.is_eq() || o == beyond) {
                    return self.fail(exclusive);
                }
            } else if way.is_some_and(Ordering::is_eq) && is_true(s.member(exclusive.as_bytes())) {
                return self.fail(key);
            }
            if way == Some(beyond) {
                return self.fail(key);
            }
        }
        let unit = s.member(b"multipleOf").filter(|u| is_number(*u))?;
        let whole = match (unit.item(), d.item()) {
            (Item::Int(u), Item::Int(n)) if u != 0 => n % u == 0,
            _ => {
                let q = d.as_float() / unit.as_float();
                unit.as_float() <= 0.0 || (q - q.round()).abs() <= 1e-9 * q.abs().max(1.0)
            }
        };
        match whole {
            true => None,
            false => self.fail("multipleOf"),
        }
    }

    fn array(&mut self, s: List<'d>, l: List<'d>) -> Found {
        let items = s.member(b"items");
        let (mut first, mut first_key) = (List::default(), "items");
        let (mut rest, mut rest_key) = (items, "items");
        if self.maria {
            if let Some(p) = s.member(b"prefixItems") {
                (first, first_key) = (p.array().unwrap_or_default(), "prefixItems");
                if rest.is_none() {
                    (rest, rest_key) = (s.member(b"additionalItems"), "additionalItems");
                }
            }
        } else if let Some(p) = items.and_then(Doc::array) {
            (first, rest, rest_key) = (p, s.member(b"additionalItems"), "additionalItems");
        }
        let unique = is_true(s.member(b"uniqueItems"));
        for (i, x) in l.iter().enumerate() {
            if unique && l.iter().take(i).any(|y| same(x, y)) {
                return self.fail_at(Step::Index(i), "uniqueItems");
            }
            let failure = if i < first.len() {
                let steps = [Step::Key(first_key.as_bytes()), Step::Index(i)];
                self.within(Step::Index(i), &steps, first.get(i), x)
            } else if let Some(rest) = rest {
                if matches!(rest.item(), Item::Bool(false)) {
                    return self.fail_at(Step::Index(i), rest_key);
                }
                let steps = [Step::Key(rest_key.as_bytes())];
                self.within(Step::Index(i), &steps, rest, x)
            } else {
                None
            };
            if failure.is_some() {
                return failure;
            }
        }
        if let (Some(sub), true) = (s.member(b"contains"), self.maria) {
            let n = l.iter().filter(|x| self.fits(sub, *x)).count() as f64;
            let few = n < number(s, "minContains").unwrap_or(1.0);
            if few || number(s, "maxContains").is_some_and(|m| n > m) {
                return self.fail("contains");
            }
        }
        self.size(s, "minItems", "maxItems", l.len())
    }

    /// Something is wrong with a part of the document.
    fn fail_at(&mut self, at: Step<'d>, keyword: &'static str) -> Found {
        self.doc.push(at);
        let out = self.fail(keyword);
        self.doc.pop();
        out
    }

    fn members(&mut self, s: List<'d>, d: Doc<'d>, l: List<'d>) -> Found {
        let properties = object(s, "properties");
        let patterns = object(s, "patternProperties");
        let more = s.member(b"additionalProperties");
        let names = s.member(b"propertyNames").filter(|_| self.maria);
        for (key, x) in l.members() {
            let here = Step::Key(key);
            let mut known = false;
            if let Some(names) = names
                && !self.name_fits(names, key)
            {
                return self.fail("propertyNames");
            }
            if let Some(sub) = properties.member(key) {
                known = true;
                let steps = [Step::Key(b"properties"), here];
                let failure = self.within(here, &steps, sub, x);
                if failure.is_some() {
                    return failure;
                }
            }
            for (pattern, sub) in patterns.members() {
                if self.matches(pattern, key) {
                    known = true;
                    if !self.fits(sub, x) {
                        return self.fail_at(here, "patternProperties");
                    }
                }
            }
            if let (Some(more), false) = (more, known) {
                if matches!(more.item(), Item::Bool(false)) {
                    return self.fail_at(here, "additionalProperties");
                }
                let steps = [Step::Key(b"additionalProperties")];
                let failure = self.within(here, &steps, more, x);
                if failure.is_some() {
                    return failure;
                }
            }
        }
        let lacks = |names: List| {
            let missing = |n: Doc| n.text().is_some_and(|n| l.member(n).is_none());
            names.iter().any(missing)
        };
        if list(s, "required").is_some_and(lacks) {
            return self.fail("required");
        }
        let size = self.size(s, "minProperties", "maxProperties", l.len());
        if size.is_some() {
            return size;
        }
        let keyword = match self.maria {
            true => "dependentRequired",
            false => "dependencies",
        };
        let needs = object(s, keyword).members().map(|n| (keyword, n));
        let schemas = match self.maria {
            true => object(s, "dependentSchemas"),
            false => List::default(),
        };
        let schemas = schemas.members().map(|n| ("dependentSchemas", n));
        for (keyword, (key, need)) in needs.chain(schemas) {
            if l.member(key).is_none() {
                continue;
            }
            let fits = match need.array() {
                Some(names) => !lacks(names),
                None => self.fits(need, d),
            };
            if !fits {
                return self.fail(keyword);
            }
        }
        None
    }

    /// Whether the name of a member is what a schema for texts allows.
    fn name_fits(&self, schema: Doc, name: &[u8]) -> bool {
        with_builder(|b| {
            b.text(name);
            let mut c = Check::new(self.root, self.patterns, true);
            c.depth = self.depth;
            // The schema and the name live as long as this check.
            c.check(schema, b.doc()).is_none()
        })
    }

    /// Checks what no other keyword of the schema was about.
    fn rest(&mut self, s: List<'d>, d: Doc<'d>) -> Found {
        let keyword = match d.is_object() {
            true => "unevaluatedProperties",
            false => "unevaluatedItems",
        };
        let sub = s.member(keyword.as_bytes())?;
        let mut seen = Seen::default();
        self.look(s, d, &mut seen, true);
        if seen.all {
            return None;
        }
        let fits = match d.item() {
            Item::Object(l) => {
                let mut unseen = l.members().filter(|(k, _)| !seen.keys.contains(k));
                unseen.all(|(_, x)| self.fits(sub, x))
            }
            Item::Array(l) => l.iter().skip(seen.items).all(|x| self.fits(sub, x)),
            _ => true,
        };
        match fits {
            true => None,
            false => self.fail(keyword),
        }
    }

    /// Finds out what a schema says something about.
    fn look(&mut self, s: List<'d>, d: Doc<'d>, seen: &mut Seen<'d>, top: bool) {
        let has = |keys: &[&str]| keys.iter().any(|k| s.member(k.as_bytes()).is_some());
        if let Some(l) = d.object() {
            let named = object(s, "properties");
            let patterns = object(s, "patternProperties");
            for (key, _) in l.members() {
                let matched = || patterns.members().any(|(p, _)| self.matches(p, key));
                if named.member(key).is_some() || matched() {
                    seen.keys.insert(key);
                }
            }
            seen.all |= has(&["additionalProperties"]) || !top && has(&["unevaluatedProperties"]);
        } else {
            let prefix = list(s, "prefixItems").map_or(0, |l| l.len());
            seen.items = seen.items.max(prefix);
            seen.all |= has(&["items", "additionalItems"]) || !top && has(&["unevaluatedItems"]);
        }
        let mut within = |c: &mut Self, sub: Doc<'d>| {
            let fits = c.fits(sub, d);
            if let (true, Some(s)) = (fits, sub.object()) {
                c.look(s, d, seen, false);
            }
            fits
        };
        for key in ["allOf", "anyOf", "oneOf"] {
            for sub in list(s, key).unwrap_or_default().iter() {
                within(self, sub);
            }
        }
        if let Some(condition) = s.member(b"if") {
            let next = match within(self, condition) {
                true => s.member(b"then"),
                false => s.member(b"else"),
            };
            next.map(|sub| within(self, sub));
        }
        if let Some(l) = d.object() {
            for (key, sub) in object(s, "dependentSchemas").members() {
                if l.member(key).is_some() {
                    within(self, sub);
                }
            }
        }
    }
}

/// The members or items of a value that some keyword was about.
#[derive(Default)]
struct Seen<'d> {
    keys: HashSet<&'d [u8]>,
    items: usize,
    all: bool,
}
