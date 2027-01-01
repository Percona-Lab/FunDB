p='mysql/src/ddl/spell.rs'
s=open(p).read()
i=s.index("    /// EXISTS (...), whose fields"); j=s.index("    /// A comparison with ALL or ANY.")
s=s[:i]+'''    /// EXISTS (...), whose fields do not matter.
    pub fn exists(&mut self, e: &Ast) -> Result<()> {
        let Ast::Subquery(q) = bare(e) else {
            return Err(unsupported("this EXISTS"));
        };
        let list = match &q.query {
            ResultSet::Select(x) if !(x.distinct || is_grouped(x) || x.having.is_some()) => List::One,
            _ => List::Plain,
        };
        self.put("exists(");
        self.query(&q.query, list)?;
        self.put(")");
        Ok(())
    }

'''+s[j:]
s=s.replace("named: bool","list: List").replace(", named)",", list)").replace("&q.query, true)","&q.query, List::Named)").replace("query(q, true)","query(q, List::Named)").replace("&x.query, false)","&x.query, List::Plain)")
s=s.replace("Without `named`, its fields have no names.","`list` tells what is shown of its fields.")
s=s.replace('''                if named {
                    self.put(&format!(" AS {}", quote_name(name)));
                }
            }
        }
''','''                if list == List::Named {
                    self.put(&format!(" AS {}", quote_name(name)));
                }
            }
        }
        if list == List::One {
            self.out.truncate(begin);
            self.put("1");
        }
''').replace('''        let mut first = true;
        for f in &x.fields''','''        let begin = self.out.len();
        let mut first = true;
        for f in &x.fields''')
s=s.replace('''/// `table`.`column`, with''','''/// What is shown of the fields of a query.
#[derive(Clone, Copy, PartialEq)]
pub enum List {
    /// Each with its name.
    Named,
    Plain,
    /// 1 in their place.
    One,
}

/// `table`.`column`, with''')
s=s.replace('''        let list = &x.select_list;
        if list.with.is_some() || list.order_by.is_some() || list.limit.is_some() {''','''        let all = &x.select_list;
        if all.with.is_some() || all.order_by.is_some() || all.limit.is_some() {''').replace("self.parts(&list.selects, list)","self.parts(&all.selects, list)").replace("self.first_fields(&list.selects)","self.first_fields(&all.selects)")
s=s.replace('''            let Some((list, kind)) = &mut out else''','''            let Some((texts, kind)) = &mut out else''').replace('''                *list = vec![format!("({})", list.join(&sign))];
            }
            list.push(text);''','''                *texts = vec![format!("({})", texts.join(&sign))];
            }
            texts.push(text);''').replace('''        let (list, kind) = out.unwrap_or_default();
        Ok(list.join''','''        let (texts, kind) = out.unwrap_or_default();
        Ok(texts.join''')
open(p,'w').write(s)

p='mysql/src/ddl/print.rs'
s=open(p).read()
def sub(a,b,n=1):
    global s
    assert a in s,a
    s=s.replace(a,b,n)
sub('''use crate::error::unsupported;''','''use super::spell::Around;
use crate::error::unsupported;
use crate::origins::Origins;''')
sub("fn sign(op: Op)","pub fn sign(op: Op)"); sub("fn negated(op: Op)","pub fn negated(op: Op)")
sub('''fn literal(out: &mut String, v: &ValueExpr) {''','''/// `plain` strings do not tell their character set.
fn literal(out: &mut String, v: &ValueExpr, plain: bool) {''')
sub('''                Ok(s) => {
                    let _ = write!(out, "_{charset}");
                    escaped''','''                Ok(s) => {
                    if !plain || v.field_type().has_flag(mysql::UNDER_SCORE_CHARSET_FLAG) {
                        let _ = write!(out, "_{charset}");
                    }
                    escaped''')
sub('''        Value::Hex(b) | Value::Bit(b) => hex(out, b),
    };''','''        Value::Hex(b) | Value::Bit(b) if plain => {
            let _ = out.write_str("0x");
            b.iter().try_for_each(|b| write!(out, "{b:02x}"))
        }
        Value::Hex(b) | Value::Bit(b) => hex(out, b),
    };''')
sub('''    pub out: String,
}

impl Printer<'_> {
    fn put(''','''    pub out: String,
    /// What the names in the query of a view are, and the database of tables without one.
    pub view: Option<&'n Origins>,
    pub schema: &'n str,
    pub around: Around,
}

impl<'n> Printer<'n> {
    pub fn new(
        name: &'n dyn Fn(&ColumnName) -> String,
        marker: &'n dyn Fn(u32) -> Option<String>,
    ) -> Self {
        Printer {
            name,
            marker,
            out: String::new(),
            view: None,
            schema: "",
            around: Around::default(),
        }
    }

    fn column(&mut self, c: &ColumnName, pos: u32) -> Result<()> {
        match self.view {
            Some(v) => self.column_of_view(v, pos, &c.name.o().as_str()),
            None => {
                let name = (self.name)(c);
                self.put(&name);
                Ok(())
            }
        }
    }

    pub fn put(''')
sub("    fn list<'e>","    pub fn list<'e>")
sub("    fn truth(","    pub fn truth(")
sub("Ast::Value(v) => literal(&mut self.out, v),","Ast::Value(v) => literal(&mut self.out, v, self.view.is_some()),")
sub('''            Ast::ColumnName(c) => {
                let name = (self.name)(&c.name);
                self.put(&name);
            }''','''            Ast::ColumnName(c) => self.column(&c.name, c.pos)?,''')
sub('''                let name = (self.name)(n);
                self.put(&format!("default({name})"));''','''                self.put("default(");
                self.column(n, x.pos)?;
                self.put(")");''')
sub('''                    self.put(" escape _utf8mb4");''','''                    self.put(match self.view {
                        Some(_) => " escape ",
                        None => " escape _utf8mb4",
                    });''')
sub('''            Ast::FuncCall(f) => self.call(f)?,
''','''            Ast::FuncCall(f) => self.call(f)?,
            Ast::AggregateFunc(x) => self.aggregate(x)?,
            Ast::WindowFunc(x) => self.window_function(x)?,
            Ast::Subquery(x) => self.subquery(x)?,
            Ast::ExistsSubquery(x) => {
                self.put(if x.not { "(not " } else { "" });
                self.exists(&x.sel)?;
                self.put(if x.not { ")" } else { "" });
            }
            Ast::CompareSubquery(x) => self.compared(x, false)?,
            Ast::PatternIn(x) => self.among_rows(x, x.not)?,
            Ast::Position(x) => self.put(&x.n.to_string()),
''')
sub('''            Ast::PatternIn(x) if x.sel.is_none() && x.list.len() > 1 => {
                return self.among(&x.expr, &x.list, !x.not);
            }
''','''            Ast::PatternIn(x) if x.sel.is_none() && x.list.len() > 1 => {
                return self.among(&x.expr, &x.list, !x.not);
            }
            Ast::PatternIn(x) if x.sel.is_some() => return self.among_rows(x, !x.not),
            Ast::CompareSubquery(x) if negated(x.op).is_some() => return self.compared(x, true),
            Ast::ExistsSubquery(x) if x.not => return self.exists(&x.sel),
            Ast::ExistsSubquery(_) => {
                self.put("(not ");
                self.expr(e)?;
                self.put(")");
                return Ok(());
            }
''')
sub('''    pub fn expr(&mut self, e: &Ast)''','''    /// IN with a query.
    fn among_rows(&mut self, x: &PatternInExpr, not: bool) -> Result<()> {
        self.expr(&x.expr)?;
        self.put(if not { " not in " } else { " in " });
        x.sel.as_ref().map_or(Ok(()), |q| self.expr(q))
    }

    pub fn expr(&mut self, e: &Ast)''')
sub("FuncCallExpr, Op, Value,","FuncCallExpr, Op, PatternInExpr, Value,")
open(p,'w').write(s)

p='mysql/src/computed.rs'; s=open(p).read()
sub('''        let mut p = Printer {
            name: &name,
            marker: &marker,
            out: String::new(),
        };''','''        let mut p = Printer::new(&name, &marker);'''); open(p,'w').write(s)
p='mysql/src/ddl/stored.rs'; s=open(p).read()
sub('''    let mut p = Printer {
        name: &name,
        marker: &|_| None,
        out: String::new(),
    };''','''    let mut p = Printer::new(&name, &|_| None);'''); open(p,'w').write(s)
p='mysql/src/write.rs'; s=open(p).read()
sub('''        let source = self.scope().block.sources[s as usize].definition().cloned();''','''        self.found(self.scopes.len() - 1, (s, c));
        self.note_name(x.pos);
        let source = self.scope().block.sources[s as usize].definition().cloned();'''); open(p,'w').write(s)
p='mysql/src/bind.rs'; s=open(p).read()
i=s.index("        if self.indexed"); print(s[i-100:i+300])
