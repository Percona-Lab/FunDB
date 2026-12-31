package sql

import (
	"cmp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has statements that MariaDB knows and MySQL reports as an error in
// the syntax. Others are in returning.go, sequence.go, rewrite.go and
// mariafunc.go.

// fromMariaDB parses them. t is the first word, which has been read.
func (p *spParser) fromMariaDB(t token) *custom {
	switch {
	case t.is("CREATE") && p.accept("OR", "REPLACE"):
		return p.orReplace()
	case t.is("SET") && p.accept("STATEMENT"):
		return p.setStatement()
	case t.is("EXECUTE") && p.accept("IMMEDIATE"):
		return p.executeImmediate()
	case t.is("EXECUTE"):
		return p.executeWith()
	case t.is("PREPARE") && p.at(1).is("FROM"):
		return p.prepareFrom()
	case t.is("BEGIN") && p.accept("NOT", "ATOMIC"):
		return p.notAtomic("BEGIN ", p.peek().at)
	case p.oracle() && (t.is("DECLARE") || t.is("BEGIN") && p.peek().kind != 0 && p.peek().text != ";" && !p.peek().is("WORK")):
		return p.notAtomic("", t.at)
	case p.oracle() && (t.kind == 'w' || t.kind == 'q' || t.kind == 'v') && oracleSet.MatchString(p.text[t.at:]):
		return p.assignment(t)
	case t.isOne("IF", "FOR", "LOOP", "WHILE", "REPEAT"):
		return p.notAtomic("", t.at)
	case t.is("ALTER") && p.accept("TABLE", "IF", "EXISTS"):
		return p.changeExisting(2)
	case t.is("RENAME") && (p.accept("TABLE", "IF", "EXISTS") || p.accept("TABLES", "IF", "EXISTS")):
		return p.changeExisting(2)
	case t.is("KILL"):
		return p.killUser()
	}
	return nil
}

// textUntil returns the text up to one of the words, outside of parentheses, or
// to the end of the statement.
func (p *spParser) textUntil(words ...string) string {
	start, depth := p.peek().at, 0
	for ; ; p.i++ {
		switch t := p.peek(); {
		case t.kind == 0, depth <= 0 && (t.kind == 'c' && t.text == ";" || t.isOne(words...)):
			return strings.TrimSpace(p.text[start:t.at])
		case t.kind == 'c' && t.text == "(":
			depth++
		case t.kind == 'c' && t.text == ")":
			depth--
		}
	}
}

// inside parses the rest of the text up to the end of the statement. at is where
// it begins.
func (p *spParser) inside(at int) *statement {
	c, end, err := p.s.parseCustom(p.text[at:])
	if err != nil {
		p.fail(err)
	}
	if c != nil {
		for p.peek().kind != 0 && p.peek().at < at+end {
			p.i++
		}
		return &statement{node: c, schema: p.s.schema, names: p.s.names}
	}
	text := p.textUntil()
	st, err := p.s.parseWithin(p.s.names, text)
	if err != nil {
		p.fail(err)
	}
	return st
}

// orReplace parses CREATE OR REPLACE ... except for views, which MySQL has.
func (p *spParser) orReplace() *custom {
	if at := p.i; p.accept("ALGORITHM") || p.accept("VIEW") || p.accept("SQL", "SECURITY") {
		return nil
	} else if p.accept("DEFINER", "=") {
		for i := range 8 {
			if p.at(i).isOne("VIEW", "SQL") {
				return nil
			}
		}
		p.i = at
	}
	begin := p.at(-2).at
	kind := strings.ToUpper(p.peek().text)
	if kind == "OR" {
		p.syntax()
	}
	words := p.text[begin:p.peek().at]
	text := p.text
	defer func() { p.text = text }()
	// The offsets stay the same, so that errors tell the right place.
	own := newSpParser(p.s, p.text[:begin]+strings.Repeat(" ", len(words))+p.text[begin+len(words):])
	own.prog = &spProgram{}
	own.push()
	for own.peek().kind != 0 && own.peek().at < p.peek().at {
		own.i++
	}
	var before func(*Session) error
	switch kind {
	case "DATABASE", "SCHEMA":
		own.i++
		if own.accept("IF") {
			own.syntax()
		}
		name := own.name()
		before = func(s *Session) error {
			x := &ast.DropDatabaseStmt{IfExists: true, Name: ast.NewCIStr(name)}
			if err := s.authorize(x); err != nil {
				return err
			}
			schema := s.schema
			_, err := s.ddl(x)
			s.diag = nil
			if schema == name && err == nil {
				defer func() { s.schema = "" }()
			}
			return err
		}
	case "UNIQUE", "INDEX", "FULLTEXT", "VECTOR":
		if kind != "INDEX" {
			own.i++
		}
		own.expect("INDEX")
		name := own.name()
		for !own.peek().is("ON") && own.peek().kind != 0 {
			own.i++
		}
		own.expect("ON")
		schema, table := own.qualified()
		before = func(s *Session) error {
			c, err := s.catalog()
			if err != nil {
				return err
			}
			if t := c.Table(schema, table); t == nil || t.Index(name) == nil {
				return nil
			}
			x := &ast.DropIndexStmt{IndexName: name, Table: &ast.TableName{Schema: ast.NewCIStr(schema), Name: ast.NewCIStr(table)}}
			if err := s.authorize(x); err != nil {
				return err
			}
			_, err = s.ddl(x)
			return err
		}
	case "USER", "ROLE":
		own.i++
		text := "DROP " + kind + " IF EXISTS " + own.accountName().Quoted()
		before = func(s *Session) error {
			st, err := s.parse(text)
			if err != nil {
				return err
			}
			_, err = s.other(st.node, false)
			s.diag = nil
			return err
		}
	case "TABLE", "TEMPORARY", "SEQUENCE", "PROCEDURE", "FUNCTION", "PACKAGE", "TRIGGER", "EVENT", "DEFINER", "AGGREGATE":
	default:
		p.syntax()
	}
	if kind == eventKind && p.at(1).is("IF") {
		p.fail(mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of OR REPLACE and IF NOT EXISTS"))
	}
	own.i, p.i = 0, 0
	for p.at(1).at < begin {
		p.i++
	}
	p.text = own.text
	p.s.replaces = true
	defer func() { p.s.replaces = false }()
	st := p.inside(p.peek().at)
	if n, isTable := st.node.(*ast.CreateTableStmt); isTable && n.IfNotExists {
		p.fail(mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of OR REPLACE and IF NOT EXISTS"))
	}
	c := customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		if before != nil {
			if err := before(s); err != nil {
				return nil, err
			}
		}
		s.replacing = true
		defer func() { s.replacing = false }()
		return s.other(st.node, binary)
	})
	c.create, c.ddl, c.kind = true, !temporary(st.node), kind
	if inner, isCustom := st.node.(*custom); isCustom {
		c.kind = inner.kind
	}
	return c
}

// mayReplace checks that CREATE OR REPLACE may drop a table.
func (s *Session) mayReplace(schema, name string) error {
	c, err := s.catalog()
	if err != nil {
		return err
	}
	t := c.Table(schema, name)
	if t == nil {
		return nil
	}
	if t.View != nil {
		return mysql.NewDefaultError(mysql.ER_WRONG_OBJECT, schema, name, "BASE TABLE")
	}
	if a, err := s.rights(); err != nil {
		return err
	} else if err := a.needTable(store.Drop, schema, name); err != nil {
		return err
	}
	return s.referenced([][2]string{{schema, name}})
}

// unfinished begins the name of a table that will replace another.
const unfinished = "#new-"

// replaceFrom runs CREATE OR REPLACE TABLE ... SELECT. The old table is there,
// also for the query, until the new one is complete.
func (s *Session) replaceFrom(x *ast.CreateTableStmt, schema, name string) (*mysql.Result, error) {
	own := *x
	own.Table = &ast.TableName{Schema: ast.NewCIStr(schema), Name: ast.NewCIStr(unfinished + s.uniqueName())}
	s.replacing = false
	res, err := s.createTable(&own)
	if err != nil {
		return nil, err
	}
	if err := s.db.ReplaceTable(schema, own.Table.Name.O, name); err != nil {
		if _, e := s.db.DropTables([][2]string{{schema, own.Table.Name.O}}, true); e != nil {
			err = cmp.Or(err, e)
		}
		return nil, ddlError(err, schema, name)
	}
	return res, nil
}

func (s *Session) uniqueName() string {
	return itoa(int(shortID.Add(1) & (1<<62 - 1)))
}

// setStatement parses SET STATEMENT variable = value, ... FOR statement.
func (p *spParser) setStatement() *custom {
	settings := p.textUntil("FOR")
	p.expect("FOR")
	if p.peek().isOne("SET", "PREPARE", "EXECUTE", "DEALLOCATE", "CALL", "LOCK", "UNLOCK") && !p.peek().is("CALL") {
		p.failWith(mysql.ER_PARSE_ERROR, "SET STATEMENT does not support this statement")
	}
	set, err := p.s.parseWithin(p.s.names, "SET SESSION "+settings)
	if err != nil {
		p.fail(err)
	}
	x, isSet := set.node.(*ast.SetStmt)
	if !isSet || slices.ContainsFunc(x.Variables, func(v *ast.VariableAssignment) bool { return !v.IsSystem || v.IsGlobal }) {
		p.syntax()
	}
	st := p.inside(p.peek().at)
	c := customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		type old struct {
			name  string
			value store.Value
			own   bool
		}
		var before []old
		for _, v := range x.Variables {
			name := strings.ToLower(v.Name)
			value, err := s.systemVar(name, false)
			if err != nil {
				return nil, err
			}
			_, own := s.settings[name]
			before = append(before, old{name, value, own})
		}
		defer func() {
			for _, o := range slices.Backward(before) {
				if s.setSystem(o.name, o.value, false, false) == nil && !o.own {
					delete(s.settings, o.name)
				}
			}
		}()
		if err := s.set(x); err != nil {
			return nil, err
		}
		return s.run(st, nil, binary)
	})
	if n, isCustom := st.node.(*custom); isCustom {
		c.kind, c.create, c.ddl, c.keep = n.kind, n.create, n.ddl, n.keep
	} else if _, isDDL := st.node.(ast.DDLNode); isDDL {
		c.ddl = !temporary(st.node)
	}
	return c
}

// executeImmediate parses EXECUTE IMMEDIATE text USING value, ...
func (p *spParser) executeImmediate() *custom {
	list := []string{p.textUntil("USING")}
	if p.accept("USING") {
		list = append(list, p.textUntil())
	}
	exprs, err := p.s.parseWithin(p.s.names, "SELECT "+strings.Join(list, ", "))
	if err != nil {
		p.fail(err)
	}
	x, isSelect := exprs.node.(*ast.SelectStmt)
	if !isSelect || x.From != nil || exprs.into != nil {
		p.syntax()
	}
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		if s.inner != nil {
			return nil, mysql.NewError(1336, "Dynamic SQL is not allowed in stored function or trigger")
		}
		var args []store.Value
		if err := s.computeWith(exprs, nil, func(vals []store.Value) { args = slices.Clone(vals) }); err != nil {
			return nil, err
		}
		text := args[0].String()
		if args[0].IsNull() {
			text = "NULL"
		}
		st, err := s.parseDynamic(text)
		if err != nil {
			return nil, err
		}
		switch st.node.(type) {
		case *ast.PrepareStmt, *ast.ExecuteStmt, *ast.DeallocateStmt:
			return nil, mysql.NewDefaultError(mysql.ER_UNSUPPORTED_PS)
		}
		if st.params != len(args)-1 {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "EXECUTE")
		}
		return s.runUsing(st, args[1:], given(x)[1:], exprs.names, binary)
	})
}

// prepareFrom parses PREPARE name FROM expression. It leaves texts and user variables
// to the parser.
func (p *spParser) prepareFrom() *custom {
	start := p.i
	name := p.name()
	p.expect("FROM")
	if n := p.at(1); n.kind == 0 || n.kind == 'c' && n.text == ";" || p.peek().text == "@" && (p.at(2).kind == 0 || p.at(2).text == ";") {
		p.i = start
		return nil
	}
	from, err := p.s.parseWithin(p.s.names, "SELECT "+p.textUntil())
	if err != nil {
		p.fail(err)
	}
	x, isSelect := from.node.(*ast.SelectStmt)
	if !isSelect || x.From != nil || from.into != nil || len(x.Fields.Fields) != 1 {
		p.syntax()
	}
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		if s.inner != nil {
			return nil, mysql.NewError(1336, "Dynamic SQL is not allowed in stored function or trigger")
		}
		text := "NULL"
		err := s.computeWith(from, nil, func(vals []store.Value) {
			if !vals[0].IsNull() {
				text = vals[0].String()
			}
		})
		if err != nil {
			return nil, err
		}
		return ok(0, 0), s.prepare(&ast.PrepareStmt{Name: name, SQLText: text})
	})
}

// executeWith parses EXECUTE name USING expression, ... It leaves the statement to the
// parser if there are only user variables.
func (p *spParser) executeWith() *custom {
	start := p.i
	name := p.name()
	only := true
	if p.accept("USING") {
		for i := 0; ; i++ {
			t := p.at(i)
			if t.kind == 0 || t.kind == 'c' && t.text == ";" {
				break
			}
			only = only && (i%2 == 0 && t.kind == 'v' || i%2 == 1 && t.text == ",")
		}
	}
	if only {
		p.i = start
		return nil
	}
	exprs, err := p.s.parseWithin(p.s.names, "SELECT "+p.textUntil())
	if err != nil {
		p.fail(err)
	}
	x, isSelect := exprs.node.(*ast.SelectStmt)
	if !isSelect || x.From != nil || exprs.into != nil {
		p.syntax()
	}
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		st := s.named[strings.ToLower(name)]
		if st == nil {
			return nil, unknownStatement(name, "EXECUTE")
		}
		var args []store.Value
		if err := s.computeWith(exprs, nil, func(vals []store.Value) { args = slices.Clone(vals) }); err != nil {
			return nil, err
		}
		if len(args) != st.params {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "EXECUTE")
		}
		return s.runUsing(st, args, given(x), exprs.names, binary)
	})
}

// given returns the expressions of a SELECT that was made of what follows USING.
func given(x *ast.SelectStmt) (list []ast.ExprNode) {
	for _, f := range x.Fields.Fields {
		list = append(list, f.Expr)
	}
	return list
}

// notAtomic parses BEGIN NOT ATOMIC ... END or a loop or IF, which runs without a
// stored procedure. The text after start, which has been read, begins at.
func (p *spParser) notAtomic(start string, at int) *custom {
	if p.s.names != nil {
		p.syntax()
	}
	own := newSpParser(p.s, start+p.text[at:])
	shift := at - len(start)
	own.prog = &spProgram{kind: store.Procedure}
	own.push()
	if p.oracle() { // see orLate
		first := *own
		first.creating, first.prog = true, &spProgram{kind: store.Procedure}
		first.push()
		if err := first.parse(func() { first.body() }); err != nil {
			p.fail(err)
		}
	}
	if err := own.parse(func() { own.body() }); err != nil {
		p.fail(err)
	}
	for p.peek().kind != 0 && p.peek().at < own.peek().at+shift {
		p.i++
	}
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		if s.frame == nil {
			s.refs = nil
			defer func() { s.refs = nil }()
		}
		if s.inner != nil || len(s.calls) > 0 {
			return nil, mysql.NewError(mysql.ER_PARSE_ERROR, "compound statements are not possible inside a prepared statement of a stored program")
		}
		f := &spFrame{spProgram: own.prog}
		f.start()
		s.diag, s.past = nil, diagnostic{}
		before := s.frame
		s.frame = f
		_, err := (&spRun{s, f}).exec(own.prog.body)
		s.frame = before
		if err != nil {
			return nil, bare(err)
		}
		return ok(uint64(max(s.rowCount, 0)), 0), nil
	})
}

// killUser parses KILL [CONNECTION | QUERY] USER name.
func (p *spParser) killUser() *custom {
	query := p.accept("QUERY")
	if !query {
		p.accept("CONNECTION")
	}
	if !p.accept("USER") {
		return nil
	}
	host := p.peek()
	name := p.accountName()
	anywhere := !strings.Contains(p.text[host.at:p.peek().at], "@")
	p.end()
	return customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		n := uint64(0)
		for _, o := range s.global.sessions.list() {
			if o.login.Account.User != name.User || !anywhere && o.login.Account.Host != name.Host {
				continue
			}
			if o.login.Account != s.login.Account && a.needGlobal("", store.Super, "CONNECTION_ADMIN") != nil {
				return nil, mysql.NewError(mysql.ER_KILL_DENIED_ERROR, "You are not owner of thread "+itoa(int(o.id())))
			}
			if o != s {
				o.Kill(!query)
				n++
			}
		}
		return ok(n, 0), nil
	})
}

// changeExisting parses ALTER TABLE and RENAME TABLE with IF EXISTS, which has
// just been read. words is how many words it has.
func (p *spParser) changeExisting(words int) *custom {
	text := p.text
	defer func() { p.text = text }()
	from, to := p.at(-words).at, p.peek().at
	p.text = text[:from] + strings.Repeat(" ", to-from) + text[to:]
	p.i -= words + 2
	st := p.inside(p.peek().at)
	switch st.node.(type) {
	case *ast.AlterTableStmt, *ast.RenameTableStmt:
	default:
		p.syntax()
	}
	c := customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		gone := map[[2]string]bool{} // or new, if false
		exists := func(n *ast.TableName) (bool, error) {
			schema, name, err := s.tableName(n)
			if err != nil {
				return false, err
			}
			away, changed := gone[[2]string{schema, name}]
			if changed && !away || !changed && (c.Table(schema, name) != nil || s.temps.Table(schema, name) != nil) {
				return true, nil
			}
			s.noteError("Note", mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name))
			return false, nil
		}
		node := st.node
		switch x := node.(type) {
		case *ast.AlterTableStmt:
			if found, err := exists(x.Table); err != nil || !found {
				return ok(0, 0), err
			}
		case *ast.RenameTableStmt:
			own := *x
			own.TableToTables = nil
			for _, r := range x.TableToTables {
				found, err := exists(r.OldTable)
				if err != nil {
					return nil, err
				}
				if !found {
					continue
				}
				schema, name, _ := s.tableName(r.OldTable)
				gone[[2]string{schema, name}] = true
				if schema, name, err = s.tableName(r.NewTable); err != nil {
					return nil, err
				}
				gone[[2]string{schema, name}] = false
				own.TableToTables = append(own.TableToTables, r)
			}
			if node = &own; len(own.TableToTables) == 0 {
				return ok(0, 0), nil
			}
		}
		return s.other(node, binary)
	})
	c.ddl = true
	return c
}
