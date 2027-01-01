//! Definitions as SHOW, DESCRIBE and `information_schema` tell them.

use fundb_store::catalog::{Check, Column, ColumnType, ForeignKey, Index, Table as Definition};
use fundb_store::{Kind, Value};
use std::fmt::Write;

pub const ENGINE: &str = "FoundationDB";
pub const CHARSET: &str = "utf8mb4";

/// The types of TEXT by the most bytes that they hold.
pub const TEXT_SIZES: [(&str, u32); 4] = [
    ("tinytext", u8::MAX as u32),
    ("text", u16::MAX as u32),
    ("mediumtext", (1 << 24) - 1),
    ("longtext", u32::MAX),
];

pub fn quote_name(s: &str) -> String {
    format!("`{}`", s.replace('`', "``"))
}

pub fn quote_text(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// The types of GEOMETRY by `Column::shape`.
const SHAPES: [&str; 8] = [
    "geometry",
    "point",
    "linestring",
    "polygon",
    "multipoint",
    "multilinestring",
    "multipolygon",
    "geomcollection",
];

/// The type as CREATE TABLE has it.
pub fn type_name(c: &Column) -> String {
    let mut name = c.kind.name().to_string();
    let boolean = c.kind == ColumnType::TinyInt && c.display == 1 && !c.unsigned;
    match c.kind {
        ColumnType::Year => return name,
        ColumnType::Geometry => return SHAPES[c.shape as usize & 7].into(),
        ColumnType::Bit | ColumnType::Vector => return format!("{name}({})", c.length),
        ColumnType::Decimal => name += &format!("({},{})", c.length, c.scale),
        ColumnType::Char | ColumnType::Varchar => {
            if c.binary {
                name = name.replace("char", "binary");
            }
            name += &format!("({})", c.length);
        }
        ColumnType::Text => {
            let of = TEXT_SIZES.iter().find(|t| c.length <= t.1);
            name = of.map_or("longtext", |t| t.0).into();
            if c.binary {
                name = name.replace("text", "blob");
            }
        }
        k if k.is_list() => {
            let list: Vec<String> = c.members.iter().map(|m| quote_text(m)).collect();
            name += &format!("({})", list.join(","));
        }
        k if k.is_float() && c.length > 0 => name += &format!("({},{})", c.length, c.scale),
        k if k.is_integer() && c.display > 0 && (c.zerofill || boolean) => {
            name += &format!("({})", c.display);
        }
        k if (k.is_time() || k == ColumnType::Time) && c.scale > 0 => {
            name += &format!("({})", c.scale);
        }
        _ => {}
    }
    if c.unsigned {
        name += " unsigned";
    }
    if c.zerofill {
        name += " zerofill";
    }
    name
}

fn now_text(c: &Column) -> String {
    match c.scale {
        0 => "CURRENT_TIMESTAMP".into(),
        n => format!("CURRENT_TIMESTAMP({n})"),
    }
}

/// An expression as it is shown outside CREATE TABLE.
pub fn escaped(expr: &str) -> String {
    expr.replace('\\', "\\\\").replace('\'', "\\'")
}

/// A value as text. What is no UTF-8 is replaced.
pub fn text_of(v: &Value) -> String {
    let mut text = vec![];
    v.write_text(&mut text);
    String::from_utf8_lossy(&text).into_owned()
}

fn constant_text(c: &Column, v: &Value) -> String {
    let text = text_of(v);
    match c.kind {
        ColumnType::Bit => format!("b'{:b}'", v.n),
        ColumnType::Year => format!("{:04}", v.n),
        ColumnType::Char if c.binary => text.trim_end_matches('\0').into(),
        _ if c.zerofill => format!("{text:0>width$}", width = c.display as usize),
        _ => text,
    }
}

/// The default of a column as DESCRIBE has it, nothing if that is NULL or there is none.
pub fn default_of(c: &Column) -> Option<String> {
    if c.default_now {
        return Some(now_text(c));
    }
    if !c.default_expr.is_empty() {
        return Some(escaped(&c.default_expr));
    }
    let v = c.default.as_ref().filter(|v| v.kind != Kind::Null)?;
    Some(constant_text(c, &v.get()))
}

/// What CREATE TABLE has behind DEFAULT.
fn default_clause(c: &Column) -> Option<String> {
    if !c.default_expr.is_empty() {
        return Some(format!("({})", c.default_expr));
    }
    let text = default_of(c)?;
    Some(match c.default_now || c.kind == ColumnType::Bit {
        true => text,
        false => quote_text(&text),
    })
}

pub fn extra(c: &Column) -> String {
    let mut list = vec![];
    if c.auto_increment {
        list.push("auto_increment".to_string());
    }
    if c.default_now || !c.default_expr.is_empty() {
        list.push("DEFAULT_GENERATED".into());
    }
    if c.update_now {
        list.push(format!("on update {}", now_text(c)));
    }
    if !c.generated.is_empty() {
        let kind = if c.stored { "STORED" } else { "VIRTUAL" };
        list.push(format!("{kind} GENERATED"));
    }
    if c.invisible {
        list.push("INVISIBLE".into());
    }
    list.join(" ")
}

/// How a column is indexed: PRI, UNI, MUL or nothing.
pub fn key_of(t: &Definition, column: usize) -> &'static str {
    if t.primary_key.contains(&column) {
        return "PRI";
    }
    let mut key = "";
    for ix in t.indexes.iter().chain(&t.fulltext) {
        if ix.columns[0] != column {
            continue;
        }
        if ix.name == "PRIMARY" {
            return "PRI";
        }
        if ix.unique && ix.columns.len() == 1 {
            return "UNI";
        }
        key = "MUL";
    }
    key
}

pub fn has_collation(c: &Column) -> bool {
    c.kind.is_text() && !c.binary || c.kind.is_list()
}

/// A column of a key, as SHOW INDEX has one in a row.
pub struct KeyPart<'t> {
    pub index: &'t str,
    pub unique: bool,
    /// From 1.
    pub number: usize,
    /// A hidden one if the key has an expression.
    pub column: &'t Column,
    /// How many characters the key has of it, if not all.
    pub prefix: Option<usize>,
    pub descends: bool,
    pub comment: &'t str,
    pub visible: bool,
    pub kind: &'static str,
}

impl<'t> KeyPart<'t> {
    /// The name of the column, or nothing and what the index computes.
    pub fn of(&self) -> (Option<&'t str>, Option<String>) {
        match self.column.hidden {
            true => (None, Some(escaped(&self.column.generated))),
            false => (Some(&self.column.name), None),
        }
    }
}

pub fn has_hidden_key(t: &Definition) -> bool {
    t.primary_key.first().is_none_or(|&c| t.columns[c].hidden)
}

pub fn key_parts(t: &Definition) -> Vec<KeyPart<'_>> {
    let mut out = vec![];
    if !has_hidden_key(t) {
        for (i, &c) in t.primary_key.iter().enumerate() {
            out.push(KeyPart {
                index: "PRIMARY",
                unique: true,
                number: i + 1,
                column: &t.columns[c],
                prefix: None,
                descends: t.key_desc.get(i).is_some_and(|d| *d),
                comment: &t.key_comment,
                visible: true,
                kind: "BTREE",
            });
        }
    }
    for ix in t.indexes.iter().chain(&t.fulltext) {
        for (i, &c) in ix.columns.iter().enumerate() {
            out.push(KeyPart {
                index: &ix.name,
                unique: ix.unique,
                number: i + 1,
                column: &t.columns[c],
                prefix: Some(ix.prefix(i)).filter(|n| *n > 0),
                descends: ix.desc.get(i).is_some_and(|d| *d),
                comment: &ix.comment,
                visible: !ix.invisible,
                kind: index_kind(ix),
            });
        }
    }
    out
}

/// What SHOW INDEX has as the type of an index.
fn index_kind(ix: &Index) -> &'static str {
    if ix.text.is_some() {
        "FULLTEXT"
    } else if ix.spatial.is_some() {
        "SPATIAL"
    } else if ix.vector.is_some() {
        "VECTOR"
    } else {
        "BTREE"
    }
}

/// The columns of a key with what follows them.
fn columns_of(t: &Definition, columns: &[usize], prefixes: &[usize], desc: &[bool]) -> String {
    let mut list = vec![];
    for (i, &c) in columns.iter().enumerate() {
        let c = &t.columns[c];
        let mut name = match c.hidden {
            true => format!("({})", c.generated),
            false => quote_name(&c.name),
        };
        if let Some(n) = prefixes.get(i).filter(|n| **n > 0) {
            name += &format!("({n})");
        }
        if desc.get(i).is_some_and(|d| *d) {
            name += " DESC";
        }
        list.push(name);
    }
    format!("({})", list.join(","))
}

fn column_text(t: &Definition, c: &Column) -> String {
    let mut l = format!("  {} {}", quote_name(&c.name), type_name(c));
    if has_collation(c) {
        let own = c.collated || c.collation != t.collation;
        if own {
            l += &format!(" CHARACTER SET {CHARSET}");
        }
        if own || c.collation.0 != Default::default() {
            l += &format!(" COLLATE {}", c.collation.0.name());
        }
    }
    if !c.generated.is_empty() {
        let kind = if c.stored { "STORED" } else { "VIRTUAL" };
        l += &format!(" GENERATED ALWAYS AS ({}) {kind}", c.generated);
    }
    if c.not_null {
        l += " NOT NULL";
    } else if c.kind == ColumnType::Timestamp {
        l += " NULL";
    }
    if let Some(n) = c.srid {
        l += &format!(" /*!80003 SRID {n} */");
    }
    if c.auto_increment && c.default_expr.is_empty() {
        l += " AUTO_INCREMENT";
    } else if let Some(d) = default_clause(c) {
        l += &format!(" DEFAULT {d}");
    } else if !c.not_null && c.kind != ColumnType::Text && c.generated.is_empty() {
        l += " DEFAULT NULL";
    }
    if c.update_now {
        l += &format!(" ON UPDATE {}", now_text(c));
    }
    if c.invisible {
        l += " /*!80023 INVISIBLE */";
    }
    if !c.comment.is_empty() {
        l += &format!(" COMMENT {}", quote_text(&c.comment));
    }
    l
}

/// The checks of a table in the order of their names, in which they are shown.
pub fn checks(t: &Definition) -> Vec<&Check> {
    let mut all: Vec<&Check> = t.checks.iter().filter(|k| !k.period).collect();
    all.sort_by_key(|k| k.name.to_lowercase());
    all
}

/// The foreign keys of a table in the order of their names.
pub fn foreign_keys(t: &Definition) -> Vec<&ForeignKey> {
    let mut all: Vec<&ForeignKey> = t.foreign_keys.iter().collect();
    all.sort_by_key(|k| k.name.to_lowercase());
    all
}

/// A foreign key of a table of `schema`, as it is `shown` or as errors have it.
pub fn foreign_text(t: &Definition, k: &ForeignKey, schema: &str, shown: bool) -> String {
    let quoted = |n: &str| match shown {
        true => quote_name(n),
        false => format!("`{n}`"),
    };
    let list = |all: Vec<String>| all.join(", ");
    let own = k.columns.iter().map(|&c| quoted(&t.columns[c].name));
    let mut table = quoted(&k.table);
    if k.schema != schema {
        table = format!("{}.{table}", quoted(&k.schema));
    }
    let mut text = format!(
        "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {table} ({})",
        quoted(&k.name),
        list(own.collect()),
        list(k.parent.iter().map(|n| quoted(n)).collect())
    );
    for (on, action) in [("DELETE", &k.on_delete), ("UPDATE", &k.on_update)] {
        let hidden = ["", "NO ACTION"].contains(&&action[..]) || !shown && action == "SET DEFAULT";
        if !hidden {
            let _ = write!(text, " ON {on} {action}");
        }
    }
    text
}

/// The options of an index as they follow its columns.
fn index_options(btree: bool, comment: &str, invisible: bool) -> String {
    let mut l = String::new();
    if btree {
        l += " USING BTREE";
    }
    if !comment.is_empty() {
        l += &format!(" COMMENT {}", quote_text(comment));
    }
    if invisible {
        l += " /*!80000 INVISIBLE */";
    }
    l
}

/// The statement that creates a table. `next` is the next number of AUTO_INCREMENT.
pub fn create_table(schema: &str, name: &str, t: &Definition, next: u64) -> String {
    let shown = t.columns.iter().filter(|c| !c.hidden);
    let mut lines: Vec<String> = shown.map(|c| column_text(t, c)).collect();
    if !has_hidden_key(t) {
        let of = columns_of(t, &t.primary_key, &[], &t.key_desc);
        let options = index_options(t.key_btree, &t.key_comment, false);
        lines.push(format!("  PRIMARY KEY {of}{options}"));
    }
    for ix in t.indexes.iter().chain(&t.fulltext) {
        let of = columns_of(t, &ix.columns, &ix.prefixes, &ix.desc);
        let kind = match index_kind(ix) {
            "BTREE" if ix.unique => "UNIQUE ",
            "BTREE" => "",
            "FULLTEXT" => "FULLTEXT ",
            "SPATIAL" => "SPATIAL ",
            _ => "VECTOR ",
        };
        let mut l = match &ix.name[..] {
            "PRIMARY" => format!("  PRIMARY KEY {of}"),
            n => format!("  {kind}KEY {} {of}", quote_name(n)),
        };
        l += &index_options(ix.btree, &ix.comment, ix.invisible);
        if ix.text.as_ref().is_some_and(|x| x.ngram) {
            l += " /*!50100 WITH PARSER `ngram` */ ";
        }
        lines.push(l);
    }
    for k in foreign_keys(t) {
        lines.push(format!("  {}", foreign_text(t, k, schema, true)));
    }
    for k in checks(t) {
        let mut l = format!("  CONSTRAINT {} CHECK ({})", quote_name(&k.name), k.expr);
        if k.not_enforced {
            l += " /*!80016 NOT ENFORCED */";
        }
        lines.push(l);
    }
    let mut text = format!(
        "CREATE TABLE {} (\n{}\n) ENGINE={ENGINE}",
        quote_name(name),
        lines.join(",\n")
    );
    if next > 1 {
        let _ = write!(text, " AUTO_INCREMENT={next}");
    }
    let _ = write!(
        text,
        " DEFAULT CHARSET={CHARSET} COLLATE={}",
        t.collation.0.name()
    );
    for (name, value) in &t.options {
        let _ = write!(text, " {name}={value}");
    }
    if !t.comment.is_empty() {
        let _ = write!(text, " COMMENT={}", quote_text(&t.comment));
    }
    text
}
