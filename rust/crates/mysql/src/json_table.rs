//! JSON_TABLE: the rows that paths find in a document.

use crate::clause::{Clause, marked, syntax};
use crate::convert::{assign, assign_in};
use crate::ddl;
use crate::error::error;
use crate::expr::Expr;
use crate::front::Cx;
use crate::functions::{
    Id, Json, Otherwise, Tree, made_json, maria_message, maria_path, parse_path, scalar_text,
    written_json,
};
use crate::query::{Source, SourceColumn, What};
use crate::scope::Binder;
use crate::types::Type;
use fundb_engine::steps::{Emit, Rows};
use fundb_engine::{Error, Result};
use fundb_parser::{Expr as Ast, MARK, ResultSet, TableSource};
use fundb_store::catalog::{Column, ColumnType};
use fundb_store::json::{Doc, Item, Path};
use fundb_store::{Arena, Kind, OwnedValue, Value};
use std::ops::Range;
use std::sync::Arc;

/// What messages call the place of the document.
pub const ARGUMENT: &str = "a table function argument";

const NAME: &str = "json_table";

/// A path with its columns: the one at the top, or a NESTED one.
#[derive(Debug)]
struct Part {
    path: Path,
    /// With their places in the row.
    columns: Vec<(usize, JsonColumn)>,
    nested: Vec<Part>,
    /// The places of all these columns.
    places: Range<usize>,
}

#[derive(Debug)]
struct JsonColumn {
    column: Column,
    /// It takes documents as they are.
    document: bool,
    kind: Content,
}

#[derive(Debug)]
enum Content {
    /// FOR ORDINALITY
    Number,
    /// EXISTS
    Found(Path),
    Value(Path, [Otherwise<OwnedValue>; 2]),
}

#[derive(Debug)]
struct JsonTable {
    of: Json,
    top: Part,
}

impl Rows for JsonTable {
    fn rows<'a>(
        &self,
        _: &mut Cx,
        arena: &'a Arena,
        args: &[Value<'a>],
        emit: Emit<'_, 'a>,
    ) -> Result<()> {
        if args[0].is_null() {
            return Ok(());
        }
        let d = self.of.with(args, arena).doc(0)?;
        let mut row = vec![Value::NULL; self.top.places.end];
        self.top.add(arena, d, &mut row, emit).map(|_| ())
    }
}

impl Part {
    /// Gives the rows for `d`, and returns whether there are any. `row` has the values of the
    /// paths around this one.
    fn add<'a>(
        &self,
        arena: &'a Arena,
        d: Doc<'a>,
        row: &mut Vec<Value<'a>>,
        emit: Emit<'_, 'a>,
    ) -> Result<bool> {
        let (mut number, mut done) = (0, Ok(()));
        let mut item = |d: Doc<'a>| -> Result<()> {
            number += 1;
            for (at, c) in &self.columns {
                row[*at] = match &c.kind {
                    Content::Number => Value::int(number),
                    Content::Found(p) => {
                        let mut found = false;
                        p.each(d, true, &mut |_, _| {
                            found = true;
                            false
                        });
                        assign(&c.column, &Value::int(found.into()), 1, arena)?
                    }
                    Content::Value(p, otherwise) => c.value(p, otherwise, d, arena)?,
                };
            }
            let mut any = false;
            for n in &self.nested {
                any |= n.add(arena, d, row, emit)?;
                row[n.places.clone()].fill(Value::NULL);
            }
            match any {
                true => Ok(()),
                false => emit(row),
            }
        };
        self.path.each(d, true, &mut |d, _| {
            done = item(d);
            done.is_ok()
        });
        done.map(|()| number > 0)
    }
}

/// JSON_TABLE of MariaDB, where documents are texts, and values are changed to fit the columns,
/// with a warning.
#[derive(Debug)]
struct TextTable {
    alias: Box<str>,
    top: Part,
}

impl Rows for TextTable {
    fn rows<'a>(
        &self,
        cx: &mut Cx,
        arena: &'a Arena,
        args: &[Value<'a>],
        emit: Emit<'_, 'a>,
    ) -> Result<()> {
        if args[0].is_null() {
            return Ok(());
        }
        let mut tree = Tree::default();
        let d = tree.parse(args[0].text(arena));
        let d = d.map_err(|f| error(f.code, maria_message(f, "JSON_TABLE", 0)))?;
        let mut row = vec![Value::NULL; self.top.places.end];
        let mut of = TextRows {
            alias: &self.alias,
            tree: &tree,
            arena,
            cx,
            emit,
            rows: 0,
        };
        of.add(&self.top, d, &mut row)
    }
}

struct TextRows<'t, 'x, 'e, 'a> {
    alias: &'t str,
    tree: &'t Tree<'a>,
    arena: &'a Arena,
    cx: &'t mut Cx<'x>,
    emit: Emit<'e, 'a>,
    /// How many there were.
    rows: u64,
}

impl<'a> TextRows<'_, '_, '_, 'a> {
    /// Gives the rows of a part of the document, as `Part::add` does.
    fn add(&mut self, part: &Part, d: Id, row: &mut Vec<Value<'a>>) -> Result<()> {
        let (mut number, mut done) = (0, Ok(()));
        let tree = self.tree;
        let mut item = |d: Id| -> Result<()> {
            number += 1;
            for (at, c) in &part.columns {
                row[*at] = match &c.kind {
                    Content::Number => Value::int(number),
                    Content::Found(p) => {
                        let found = tree.first(d, &p.legs).is_some();
                        self.fit(&c.column, Value::int(found.into()))?
                    }
                    Content::Value(p, otherwise) => self.value(c, p, otherwise, d)?,
                };
            }
            let before = self.rows;
            for n in &part.nested {
                self.add(n, d, row)?;
                row[n.places.clone()].fill(Value::NULL);
            }
            if self.rows == before {
                self.rows += 1;
                (self.emit)(row)?;
            }
            Ok(())
        };
        tree.find(d, &part.path.legs, &mut |d| {
            done = item(d);
            done.is_ok()
        });
        done
    }

    fn fit(&mut self, c: &Column, v: Value<'a>) -> Result<Value<'a>> {
        assign_in(self.cx, c, &v, (self.rows + 1, true), self.arena)
    }

    fn value(
        &mut self,
        of: &JsonColumn,
        path: &Path,
        [empty, wrong]: &[Otherwise<OwnedValue>; 2],
        d: Id,
    ) -> Result<Value<'a>> {
        let (mut first, mut more) = (None, false);
        self.tree.find(d, &path.legs, &mut |d| {
            more = first.is_some();
            first = first.or(Some(d));
            path.is_wild() && !more
        });
        let c = &of.column;
        let (name, table) = (&c.name, self.alias);
        let found = first.map(|d| self.tree.get(d));
        let (otherwise, e) = match found {
            None => {
                let text = format!("Field '{name}' can't be set for JSON_TABLE '{table}'.");
                (empty, error(4176, text))
            }
            Some(_) if more => {
                let text = format!(
                    "Can't store multiple matches of the path in the column '{name}' of JSON_TABLE '{table}'."
                );
                (wrong, error(4179, text))
            }
            Some(n) if of.document => return Ok(Value::string(n.raw)),
            Some(n) if !n.is_scalar() => {
                let text = format!(
                    "Can't store an array or an object in the scalar column '{name}' of JSON_TABLE '{table}'."
                );
                (wrong, error(4178, text))
            }
            Some(n) if n.kind == b'n' => return Ok(Value::NULL),
            Some(n) if c.kind.is_text() => {
                let text = written_json(self.arena, |out| n.text(out))?;
                return self.fit(c, text);
            }
            Some(n) => {
                let v = scalar_text(&n, self.arena)?; // 1 for true
                return self.fit(c, v);
            }
        };
        let v = otherwise.give(e, self.arena)?;
        match v.is_null() {
            true => Ok(v),
            false => self.fit(c, v),
        }
    }
}

impl JsonColumn {
    fn value<'a>(
        &self,
        path: &Path,
        [empty, wrong]: &[Otherwise<OwnedValue>; 2],
        d: Doc<'a>,
        arena: &'a Arena,
    ) -> Result<Value<'a>> {
        let (mut found, mut more) = (None, vec![]);
        path.each(d, true, &mut |d, _| {
            match found {
                None => found = Some(d),
                Some(_) => more.push(d),
            }
            true
        });
        let name = &self.column.name;
        let Some(first) = found else {
            let text = format!("Missing value for JSON_TABLE column '{name}'");
            return empty.give(error(3665, text), arena);
        };
        let out = if more.is_empty() {
            self.convert(first, arena)
        } else if self.column.kind == ColumnType::Json {
            made_json(arena, |b| {
                let m = b.open();
                b.add(first);
                more.iter().for_each(|d| b.add(*d));
                crate::functions::closed(b.close(m, false))
            })
        } else {
            Err(self.no_scalar())
        };
        out.or_else(|e| wrong.give(e, arena))
    }

    fn no_scalar(&self) -> Error {
        let name = &self.column.name;
        let text = "Can't store an array or an object in the scalar JSON_TABLE column";
        error(3666, format!("{text} '{name}'"))
    }

    /// A document as a value of the column.
    fn convert<'a>(&self, d: Doc<'a>, arena: &'a Arena) -> Result<Value<'a>> {
        let c = &self.column;
        let v = match d.item() {
            Item::Null => return Ok(Value::NULL),
            _ if c.kind == ColumnType::Json => return Ok(Value::text_of(Kind::Json, d.0)),
            Item::Array(_) | Item::Object(_) => return Err(self.no_scalar()),
            _ if c.kind.is_text() || c.kind.is_list() => {
                written_json(arena, |out| d.write_unquoted(out))?
            }
            Item::Double(_) | Item::Decimal(_) if c.kind == ColumnType::Year => {
                Value::int(d.as_float().round() as i64)
            }
            _ => Value::text_of(Kind::Json, d.0),
        };
        assign(c, &v, 1, arena).map_err(|e| match e {
            Error::Raised(r) if matches!(r.code, 1264 | 1406) => {
                let text = "Value is out of range for JSON_TABLE's column";
                error(3669, format!("{text} '{}'", c.name))
            }
            e => e,
        })
    }
}

/// The arguments of JSON_TABLE, if that is what stands in FROM.
fn call(s: &TableSource) -> Option<(&Ast, &str)> {
    let mut of = &s.source;
    while let ResultSet::Subquery(q) = of {
        of = &q.query;
    }
    let ResultSet::Select(q) = of else {
        return None;
    };
    let [f] = &q.fields.fields[..] else {
        return None;
    };
    match &f.expr {
        Some(Ast::FuncCall(c)) if s.lateral && c.fn_name.l().as_str() == NAME => {
            match &c.args[..] {
                [d, spec] => Some((d, marked(spec)?)),
                _ => None,
            }
        }
        _ => None,
    }
}

impl Binder<'_> {
    /// The source that JSON_TABLE is. Its document can come from the sources before it.
    pub fn json_table(&mut self, s: &TableSource) -> Result<Option<Source>> {
        let Some((document, spec)) = call(s) else {
            return Ok(None);
        };
        let alias = s.as_name.o().as_str();
        let maria = self.build.modes.is_maria();
        if alias.is_empty() || alias.starts_with(MARK) {
            let text = "Every table function must have an alias";
            return Err(match maria {
                true => error(4177, format!("{text}.")),
                false => error(3667, text),
            });
        }
        if let Some(n) = s.column_names.first() {
            return Err(syntax(&format!("({})", n.o().as_str())));
        }
        let mut columns = vec![];
        let mut c = Clause::new(spec);
        let top = self.json_part(&mut c, &mut columns)?;
        if !c.is_done() {
            return Err(c.syntax());
        }
        let was = self.scope().clause;
        self.clause(if maria { "JSON_TABLE" } else { ARGUMENT });
        let document = self.expr(document);
        self.clause(was);
        let (of, args) = match maria {
            true => (None, vec![document?]),
            false => {
                let (of, args) = Json::new(NAME, vec![document?]);
                (Some(of), args)
            }
        };
        let t = &args[0].t;
        if !maria && !t.is_null() && t.kind != Kind::Json {
            if t.kind == Kind::Bytes {
                return Err(crate::functions::from_bytes());
            }
            if !matches!(t.kind, Kind::String | Kind::Enum | Kind::Set) {
                return Err(crate::functions::no_json(0, NAME));
            }
        }
        for (i, c) in columns.iter().enumerate() {
            let same = |o: &SourceColumn| o.name.to_lowercase() == c.name.to_lowercase();
            if let Some(o) = columns[..i].iter().find(|o| same(o)) {
                let name = if maria { &c.name } else { &o.name };
                return Err(error(1060, format!("Duplicate column name '{name}'")));
            }
        }
        let what = match of {
            None => {
                let alias = alias[..].into();
                What::Function(Arc::new(TextTable { alias, top }), args)
            }
            Some(of) => What::Function(Arc::new(JsonTable { of, top }), args),
        };
        Ok(Some(Source::new(&alias, "", what, columns)))
    }

    /// Reads a path and its columns.
    fn json_part(&mut self, c: &mut Clause, all: &mut Vec<SourceColumn>) -> Result<Part> {
        let first = all.len();
        let path = self.json_path(c)?;
        c.expect(&["COLUMNS"])?;
        c.expect_sign(b'(')?;
        let (mut columns, mut nested) = (vec![], vec![]);
        loop {
            if c.accept(&["NESTED"]) {
                if !c.accept(&["PATH"]) && self.build.modes.is_maria() {
                    return Err(c.syntax());
                }
                nested.push(fundb_parser::deep(|| self.json_part(c, all))?);
            } else {
                let column = self.json_column(c)?;
                let t = Type::of_column(&column.column);
                let shown = SourceColumn::new(&*column.column.name, t);
                columns.push((all.len(), column));
                all.push(shown);
            }
            if !c.sign(b',') {
                break;
            }
        }
        c.expect_sign(b')')?;
        Ok(Part {
            path,
            columns,
            nested,
            places: first..all.len(),
        })
    }

    fn json_path(&self, c: &mut Clause) -> Result<Path> {
        let path = c.string()?;
        if !self.build.modes.is_maria() {
            return parse_path(path.as_bytes());
        }
        maria_path(path.as_bytes()).map_err(|f| error(f.code, maria_message(f, "JSON_TABLE", 1)))
    }

    fn json_column(&mut self, c: &mut Clause) -> Result<JsonColumn> {
        let from = c.place();
        let name = c.name()?;
        if c.accept(&["FOR"]) {
            c.expect(&["ORDINALITY"])?;
            let kind = match self.build.modes.is_maria() {
                true => ColumnType::Int,
                false => ColumnType::BigInt,
            };
            let column = Column {
                name,
                kind,
                ..Column::default()
            };
            return Ok(JsonColumn {
                column,
                document: false,
                kind: Content::Number,
            });
        }
        let of_type = c.place();
        c.until(&["EXISTS", "PATH"]);
        let maria = self.build.modes.is_maria();
        let notes = &mut self.build.notes;
        let Some((column, document)) = ddl::column_alone(c.since(from), maria, notes)? else {
            c.back(of_type);
            return Err(c.syntax());
        };
        let found = c.accept(&["EXISTS"]);
        c.expect(&["PATH"])?;
        let path = self.json_path(c)?;
        let arena = Arena::new(1 << 24);
        if found {
            if !maria {
                assign(&column, &Value::int(0), 1, &arena)?;
            }
            return Ok(JsonColumn {
                column,
                document: false,
                kind: Content::Found(path),
            });
        }
        let mut out = JsonColumn {
            column,
            document,
            kind: Content::Number,
        };
        let mut otherwise = [Otherwise::Unsaid, Otherwise::Unsaid];
        loop {
            let o = if c.accept(&["NULL"]) {
                Otherwise::Null
            } else if c.accept(&["ERROR"]) {
                Otherwise::Error
            } else if c.accept(&["DEFAULT"]) {
                Otherwise::Default(match maria {
                    true => c.constant(&arena)?.to_owned(),
                    false => out.default(&c.string()?, &arena)?,
                })
            } else {
                break;
            };
            c.expect(&["ON"])?;
            let place = c.place();
            let i = match c.accept(&["EMPTY"]) {
                true => 0,
                false => c.expect(&["ERROR"]).map(|()| 1)?,
            };
            if !matches!(otherwise[i], Otherwise::Unsaid) {
                c.back(place);
                return Err(c.syntax());
            }
            if i == 0 && !maria && !matches!(otherwise[1], Otherwise::Unsaid) {
                self.build.note(1287, "Specifying an ON EMPTY clause after the ON ERROR clause in a JSON_TABLE column definition is deprecated syntax and will be removed in a future release. Specify ON EMPTY before ON ERROR instead.");
            }
            otherwise[i] = o;
        }
        out.kind = Content::Value(path, otherwise);
        Ok(out)
    }
}

impl JsonColumn {
    /// The value of DEFAULT, whose text is a document.
    fn default(&self, text: &str, arena: &Arena) -> Result<OwnedValue> {
        let (of, _) = Json::new("JSON_TABLE", vec![Expr::null()]);
        let args = [Value::string(text.as_bytes())];
        let d = of.with(&args, arena).doc(0)?;
        match self.convert(d, arena) {
            Ok(v) => Ok(v.to_owned()),
            Err(Error::Raised(e)) if e.code == 3666 => {
                let text = format!("Invalid default value for '{}'", self.column.name);
                Err(error(1067, text))
            }
            Err(e) => Err(e),
        }
    }
}
