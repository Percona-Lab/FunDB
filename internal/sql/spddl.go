package sql

import (
	"cmp"
	"errors"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/auth"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// custom is a statement that the parser library does not know.
type custom struct {
	*ast.DoStmt
	kind   string // PROCEDURE, FUNCTION, TRIGGER or nothing
	name   string // see statementKind
	create bool
	keep   bool // it reads the diagnostics, which it therefore keeps
	ddl    bool
	// password tells that it sets the password of whoever runs it, which is
	// possible when that has expired.
	password bool
	run      func(s *Session, binary bool) (*mysql.Result, error)
}

func customStatement(run func(*Session, bool) (*mysql.Result, error)) *custom {
	return &custom{DoStmt: &ast.DoStmt{}, run: run}
}

// parseCustom parses statements about stored programs. It returns nil if text
// is none, and else how much of the text the statement takes.
func (s *Session) parseCustom(text string) (st *custom, end int, err error) {
	if at := len(text) - len(fromComment(text)); at > 0 && strings.HasPrefix(strings.TrimSpace(text), scriptComment) {
		st, _, err = s.parseCustom(fromComment(text))
		return st, len(text), err
	}
	first := (&lexer{text: text}).next()
	if !first.isOne("CREATE", "DROP", "ALTER", "SHOW", "SIGNAL", "RESIGNAL", "GET", "LOCK", "UNLOCK", "ANALYZE", "OPTIMIZE", "CHECK", "REPAIR", "GRANT", "REVOKE", "RENAME", "SET", "PREPARE", "EXECUTE", "BEGIN", "KILL", "CHANGE", "START", "STOP", "RESET", "PROMOTE", "PURGE", "IF", "FOR", "LOOP", "WHILE", "REPEAT", "XA") &&
		!(s.modes.oracle && (first.is("DECLARE") || oracleSet.MatchString(text))) {
		return nil, 0, nil
	}
	p := newSpParser(s, text)
	p.prog = &spProgram{}
	p.push()
	verb, object := p.at(0).text, p.at(1).text
	err = p.parse(func() { st = p.custom() })
	if st != nil {
		st.name = customKind(verb, cmp.Or(st.kind, object))
	}
	return st, p.peek().at, err
}

func (p *spParser) custom() *custom {
	start := p.i
	t := p.next()
	if t.is("XA") {
		return p.xaStatement()
	}
	if c := p.location(t); c != nil {
		return c
	}
	p.i = start + 1
	if c := p.spatialSystem(t); c != nil {
		return c
	}
	if c := p.dictionary(t); c != nil {
		return c
	}
	p.i = start + 1
	if c := p.fromMariaDB(t); c != nil {
		return c
	}
	if c := p.accounts(t); c != nil {
		return c
	}
	p.i = start + 1
	if c := p.replication(t); c != nil {
		return c
	}
	p.i = start + 1
	if c := p.tenant(t); c != nil {
		return c
	}
	p.i = start + 1
	if c := p.branch(t); c != nil {
		return c
	}
	p.i = start + 1
	switch {
	case t.is("CREATE"):
		definer := p.definer()
		if kind := p.packageKind(); kind != "" {
			quiet := p.accept("IF", "NOT", "EXISTS")
			if quiet && p.s.replaces {
				p.fail(mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of OR REPLACE and IF NOT EXISTS"))
			}
			return p.createPackage(kind, definer, quiet)
		}
		kind := strings.ToUpper(p.next().text)
		if kind == store.Library && p.at(-2).is("CREATE") {
			return p.libraryStatement("CREATE")
		}
		if kind != store.Procedure && kind != store.Function && kind != "TRIGGER" && kind != eventKind {
			return nil
		}
		quiet := p.accept("IF", "NOT", "EXISTS")
		if kind == eventKind {
			return p.createEvent(definer, quiet)
		}
		if kind == "TRIGGER" {
			return p.createTrigger(definer, quiet)
		}
		return p.createRoutine(kind, definer, quiet)
	case t.isOne("DROP", "ALTER") && p.peek().is(store.Library):
		p.i++
		return p.libraryStatement(strings.ToUpper(t.text))
	case t.is("SHOW") && p.accept(store.Library):
		return p.showLibraries()
	case t.is("DROP"):
		kind := p.packageKind()
		if kind == "" {
			kind = strings.ToUpper(p.next().text)
		}
		if kind != store.Procedure && kind != store.Function && kind != "TRIGGER" && kind != eventKind && kind != packageSpec && kind != packageBody {
			return nil
		}
		quiet := p.accept("IF", "EXISTS")
		schema, name := p.qualified()
		p.end()
		c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) { return s.dropProgram(kind, schema, name, quiet) })
		c.kind, c.ddl = kind, true
		return c
	case t.is("LOCK"), t.is("UNLOCK"):
		if !p.accept("TABLES") && !p.accept("TABLE") {
			return nil
		}
		return p.lockTables(t.is("LOCK"))
	case t.is("ANALYZE"), t.is("OPTIMIZE"), t.is("CHECK"), t.is("REPAIR"):
		return p.maintenance(strings.ToLower(t.text))
	case t.is("ALTER"):
		if c := p.alterView(); c != nil {
			return c
		}
		definer := p.definer()
		if p.accept(eventKind) {
			return p.alterEvent(definer)
		}
		kind := strings.ToUpper(p.next().text)
		if kind != store.Procedure && kind != store.Function {
			return nil
		}
		schema, name := p.qualified()
		var given characteristics
		p.characteristics(&given)
		p.end()
		c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
			c, err := s.catalog()
			if err != nil {
				return nil, err
			}
			if err := s.accessIn(c).needRoutine(store.AlterRoutine, schema, kind, name); err != nil {
				return nil, err
			}
			old := c.Routine(schema, kind, name)
			if old == nil {
				return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, schema+"."+name)
			}
			if given.changed && given.Language != old.Language {
				s.note("Error", erNoLanguage, "Altering the language of an existing routine is not possible.")
				s.note("Error", 1334, "Failed to ALTER "+kind+" "+schema+"."+name)
				return nil, mysql.NewError(erNoLanguage, "Altering the language of an existing routine is not possible.")
			}
			if err := s.mayAlter(old); err != nil {
				return nil, err
			}
			def := *old
			def.Altered = s.now().UTC().Truncate(time.Second)
			if given.Libraries != nil {
				if old.Language == "" {
					return nil, errSQLLibraries
				}
				if err := s.mayUse(s.accessIn(c), given.Libraries); err != nil {
					return nil, err
				}
				def.Libraries = given.Libraries
			}
			if given.Routine.Characteristics != "" {
				if given.Access != "" {
					def.Access = given.Access
				}
				if given.Comment != "" {
					def.Comment = given.Comment
				}
				if given.Security != "" {
					def.Security = given.Security
				}
			}
			return ok(0, 0), toMySQL(s.db.PutRoutine(def, true, false, s.acting.name))
		})
		c.kind, c.ddl = kind, true
		return c
	case t.is("SHOW"):
		if !p.accept("CREATE") {
			return p.packageStatus()
		}
		kind := p.packageKind()
		if kind == "" {
			kind = strings.ToUpper(p.next().text)
		}
		if kind == store.Library {
			return p.libraryStatement("SHOW")
		}
		if kind != store.Procedure && kind != store.Function && kind != "TRIGGER" && kind != eventKind && kind != packageSpec && kind != packageBody {
			return nil
		}
		schema, name := p.qualified()
		p.end()
		return customStatement(func(s *Session, binary bool) (*mysql.Result, error) { return s.showProgram(kind, schema, name, binary) })
	case t.is("SIGNAL"), t.is("RESIGNAL"), t.is("GET") && p.peek().isOne("DIAGNOSTICS", "CURRENT", "STACKED"):
		p.i = start
		n := p.statement()
		p.end()
		c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
			_, err := n.run(&spRun{s, &spFrame{spProgram: &spProgram{}}})
			return ok(0, 0), err
		})
		c.keep = !t.is("SIGNAL")
		return c
	}
	return nil
}

// definer reads DEFINER = ..., without which it is whoever runs the statement.
func (p *spParser) definer() string {
	if !p.accept("DEFINER", "=") {
		if p.s.invoker != "" {
			return p.s.invoker
		}
		return p.s.acting.name.String()
	}
	if p.accept("CURRENT_USER") {
		if p.accept("(") {
			p.expect(")")
		}
		return p.s.acting.name.String()
	}
	return p.accountName().String()
}

func (p *spParser) end() {
	if t := p.peek(); t.kind != 0 && t.text != ";" {
		p.syntax()
	}
}

// characteristics are what stands between the parameters and the body.
type characteristics struct {
	store.Routine
	changed bool // LANGUAGE was given
}

var errSQLLibraries = mysql.NewError(6433, "Libraries are not supported for SQL.")

func (p *spParser) characteristics(r *characteristics) {
	start := p.peek().at
	for {
		switch {
		case p.accept("COMMENT"):
			if r.Comment = p.quoted(); len(r.Comment) > 1<<16-1 {
				p.failWith(3511, "Comment for routine '"+r.Comment+"' is too long (max = 65535)")
			}
		case p.accept("LANGUAGE"):
			r.Language, r.changed = p.language(), true
		case p.accept("USING"):
			if r.Libraries != nil {
				p.i--
				p.failWith(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; Multiple USING clauses are not supported near '"+p.text[p.peek().at:]+"' at line 1")
			}
			r.Libraries = p.using(r.Kind == "")
		case p.accept("NOT", "DETERMINISTIC"):
			r.Deterministic = false
		case p.accept("DETERMINISTIC"):
			r.Deterministic = true
		case p.accept("CONTAINS", "SQL"):
			r.Access = "CONTAINS SQL"
		case p.accept("NO", "SQL"):
			r.Access = "NO SQL"
		case p.accept("READS", "SQL", "DATA"):
			r.Access = "READS SQL DATA"
		case p.accept("MODIFIES", "SQL", "DATA"):
			r.Access = "MODIFIES SQL DATA"
		case p.accept("SQL", "SECURITY"):
			t := p.next()
			if !t.isOne("DEFINER", "INVOKER") {
				p.i--
				p.syntax()
			}
			r.Security = strings.ToUpper(t.text)
		default:
			r.Routine.Characteristics = strings.TrimSpace(p.text[start:p.peek().at])
			return
		}
	}
}

// evaluateText returns the value of a literal.
func (s *Session) evaluateText(text string) (store.Value, error) {
	nodes, err := s.parseSQL("SELECT " + text)
	if err != nil {
		return store.Value{}, syntaxError(text)
	}
	return s.evaluate(nodes[0].(*ast.SelectStmt).Fields.Fields[0].Expr)
}

// alterView reads ALTER VIEW, which is like CREATE OR REPLACE VIEW, except that
// the view must exist.
func (p *spParser) alterView() *custom {
	start, from := p.i, p.peek().at
	for !p.accept("VIEW") {
		if t := p.peek(); t.kind == 0 || !t.isOne("ALGORITHM", "DEFINER", "SQL") && t.text != "=" && t.text != "@" && p.at(-1).text != "=" && p.at(-1).text != "@" &&
			!p.at(-1).isOne("SQL", "SECURITY") && t.kind != 'v' {
			p.i = start
			return nil
		}
		p.i++
	}
	options := p.text[from:p.peek().at]
	says := func(word string) bool { return strings.Contains(strings.ToUpper(options), word) }
	schema, name := p.qualified()
	st, err := p.s.parse("CREATE OR REPLACE " + p.text[from:])
	if err != nil {
		p.fail(err)
	}
	view := st.node.(*ast.CreateViewStmt)
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		if err := s.accessIn(c).needTable(store.CreateView|store.Drop, schema, name); err != nil {
			return nil, err
		}
		t := c.Table(schema, name)
		if t == nil {
			return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
		} else if t.View == nil {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_OBJECT, schema, name, "VIEW")
		}
		view := *view // what is not said stays as it is
		if d := view.Definer; d == nil || d.CurrentUser && !says("DEFINER") {
			n := store.ParseAccountName(t.View.Definer)
			view.Definer = &auth.UserIdentity{Username: n.User, Hostname: n.Host}
		}
		if t.View.Security == "INVOKER" && !says("SECURITY") {
			view.Security = ast.SecurityInvoker
		}
		if t.View.Algorithm == "MERGE" && !says("ALGORITHM") {
			view.Algorithm = ast.AlgorithmMerge
		} else if t.View.Algorithm == "TEMPTABLE" && !says("ALGORITHM") {
			view.Algorithm = ast.AlgorithmTemptable
		}
		return s.createView(&view)
	})
	for p.peek().kind != 0 && p.peek().text != ";" {
		p.i++
	}
	c.kind, c.ddl = "VIEW", true
	return c
}

// maintenance reads statements that look after tables, for which there is
// nothing to do in FunDB.
func (p *spParser) maintenance(what string) *custom {
	if !p.accept("LOCAL") {
		p.accept("NO_WRITE_TO_BINLOG")
	}
	if !p.accept("TABLES") {
		p.expect("TABLE")
	}
	var names [][2]string
	for {
		schema, name := p.qualified()
		names = append(names, [2]string{schema, name})
		if !p.accept(",") {
			break
		}
	}
	for p.peek().isOne("FOR", "UPGRADE", "QUICK", "FAST", "MEDIUM", "EXTENDED", "CHANGED", "USE_FRM") {
		p.i++
	}
	if t := p.peek(); t.isOne("UPDATE", "DROP", "PARTITION") {
		p.fail(unsupported("this form of " + strings.ToUpper(what) + " TABLE"))
	}
	p.end()
	c := customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		a := s.accessIn(c)
		for _, n := range names {
			var err error
			if t := c.Table(n[0], n[1]); t != nil && t.Temporary {
				continue
			} else if what == "check" {
				err = a.guard(n[0], n[1], t).need(store.Select)
			} else {
				err = a.needTable(store.Select|store.Insert, n[0], n[1])
			}
			if err != nil {
				return nil, err
			}
		}
		var rows []store.Row
		for _, n := range names {
			full := n[0] + "." + n[1]
			t := c.Table(n[0], n[1])
			switch {
			case t == nil:
				rows = append(rows, listed(full, what, "Error", "Table '"+full+"' doesn't exist"), listed(full, what, "status", "Operation failed"))
				continue
			case t.View != nil && what != "check":
				rows = append(rows, listed(full, what, "Error", "'"+full+"' is not BASE TABLE"), listed(full, what, "status", "Operation failed"))
				continue
			case what == "optimize":
				rows = append(rows, listed(full, what, "note", "Table does not support optimize, doing recreate + analyze instead"))
			case what == "repair":
				rows = append(rows, listed(full, what, "note", "The storage engine for the table doesn't support repair"))
				continue
			}
			if what != "check" && t.View == nil {
				if what == "analyze" && t.Counting != store.Counted && !t.Temporary && t.Sequence == nil {
					if err := s.db.CountRows(n[0], n[1]); err != nil {
						return nil, err
					}
				}
				s.db.ForgetStatistics(t)
			}
			rows = append(rows, listed(full, what, "status", "OK"))
		}
		return s.list(fixed("Table Op Msg_type Msg_text", rows), &ast.ShowStmt{}, nil, binary)
	})
	c.kind, c.ddl = strings.ToUpper(what), true
	return c
}

func (p *spParser) lockTables(lock bool) *custom {
	if !lock {
		p.end()
		c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
			if s.locked == nil {
				return ok(0, 0), nil
			}
			err := s.endTxn(true)
			s.unlockTables()
			return ok(0, 0), err
		})
		c.kind = "UNLOCK"
		return c
	}
	var want []lockedTable
	for {
		schema, name := p.qualified()
		l := lockedTable{schema: schema, name: name, alias: name}
		if p.accept("AS") || !p.peek().isOne("READ", "WRITE", "LOW_PRIORITY") {
			l.alias = p.name()
		}
		if p.accept("READ") {
			p.accept("LOCAL")
		} else {
			p.accept("LOW_PRIORITY")
			p.expect("WRITE")
			l.write = true
		}
		want = append(want, l)
		if !p.accept(",") {
			break
		}
	}
	p.end()
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) { return ok(0, 0), s.lockTables(want) })
	c.kind = "LOCK"
	return c
}

func (p *spParser) longName(name string) {
	if len([]rune(name)) > 64 {
		p.fail(mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, name))
	}
}

func (p *spParser) createRoutine(kind, definer string, quiet bool) *custom {
	schema, name := p.qualified()
	p.longName(name)
	if name == "" || strings.HasSuffix(name, " ") {
		p.failWith(1458, "Incorrect routine name '"+name+"'")
	}
	if schema == "" || strings.HasSuffix(schema, " ") {
		p.fail(mysql.NewDefaultError(mysql.ER_WRONG_DB_NAME, schema))
	}
	def := store.Routine{Schema: schema, Kind: kind, Name: name, Definer: definer, Collation: p.s.collation, Security: "DEFINER", Access: "CONTAINS SQL"}
	p.prog.name, p.prog.kind = schema+"."+name, kind
	p.creating = true
	if !p.oracle() || p.peek().text == "(" {
		def.Params = p.parameters()
	}
	if kind == store.Function {
		if p.oracle() {
			p.expect("RETURN")
		} else {
			p.expect("RETURNS")
		}
		def.Returns = p.result(name)
	}
	given := characteristics{Routine: def}
	p.characteristics(&given)
	if def = given.Routine; def.Language != "" {
		return p.createScript(def, quiet)
	}
	if def.Libraries != nil {
		p.fail(errSQLLibraries)
	}
	def.Body = p.body()
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err == nil {
			err = cmp.Or(a.needSchema(store.CreateRoutine, schema), s.mayDefine(definer))
		}
		if err != nil {
			return nil, err
		}
		def.Mode = s.modeText()
		def.Created = s.now().UTC().Truncate(time.Second)
		def.Altered = def.Created
		return s.putRoutine(def, quiet)
	})
	c.kind, c.create, c.ddl = kind, true, true
	return c
}

func (s *Session) modeText() string {
	v, err := s.systemVar("sql_mode", false)
	if err != nil {
		return ""
	}
	return v.String()
}

func (p *spParser) createTrigger(definer string, quiet bool) *custom {
	name := p.name()
	explicit := ""
	if p.accept(".") {
		explicit, name = name, p.name()
	}
	p.longName(name)
	g := store.Trigger{Name: name, Definer: definer}
	if t := p.next(); t.isOne("BEFORE", "AFTER") {
		g.Timing = strings.ToUpper(t.text)
	} else {
		p.i--
		p.syntax()
	}
	if t := p.next(); t.isOne("INSERT", "UPDATE", "DELETE") {
		g.Event = strings.ToUpper(t.text)
	} else {
		p.i--
		p.syntax()
	}
	if g.Event == "UPDATE" && p.accept("OF") {
		for {
			g.Columns = append(g.Columns, p.shortName())
			if !p.accept(",") {
				break
			}
		}
	}
	p.expect("ON")
	schema, table := p.qualified()
	if explicit != "" && explicit != schema {
		p.failWith(1435, "Trigger in wrong schema")
	}
	p.expect("FOR", "EACH", "ROW")
	relative, after := "", false
	if t := p.peek(); t.isOne("FOLLOWS", "PRECEDES") {
		p.i++
		relative, after = p.name(), t.is("FOLLOWS")
	}
	c, err := p.s.catalog()
	if err != nil {
		p.fail(err)
	}
	if c.Schemas[schema] == nil {
		p.fail(mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema))
	}
	t := c.Table(schema, table)
	if err := cmp.Or(p.s.accessIn(c).needTable(store.TriggerPrivilege, schema, table), p.s.mayDefine(definer)); err != nil {
		p.fail(err)
	}
	switch {
	case t == nil:
		// The body is parsed later, when the statement fails anyway.
		p.fail(mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, table))
	case t.View != nil:
		p.failWith(1347, "'"+schema+"."+table+"' is not BASE TABLE")
	case t.Temporary:
		p.failWith(1361, "Trigger's '"+table+"' is view or temporary table")
	}
	p.prog.name, p.prog.kind, p.prog.table, p.prog.timing, p.prog.event = schema+"."+name, "TRIGGER", t, g.Timing, g.Event
	for _, name := range g.Columns {
		if t.Column(name) < 0 {
			p.fail(mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, table))
		}
	}
	from := p.i
	p.creating = true
	g.Body = p.body()
	p.checkRows(from)
	st := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		g.Mode, g.Collation, g.Created = s.modeText(), s.collation, s.now().UTC()
		err := s.db.CreateTrigger(schema, table, g, s.replacing, func(all []*store.Trigger) (int, error) {
			if relative == "" {
				return len(all), nil
			}
			i := slices.IndexFunc(all, func(o *store.Trigger) bool { return o.Name == relative && o.Timing == g.Timing && o.Event == g.Event })
			if i < 0 {
				return 0, mysql.NewError(3011, "Referenced trigger '"+relative+"' for the given action time and event type does not exist.")
			}
			if after {
				i++
			}
			return i, nil
		})
		if errors.Is(err, store.ErrTriggerExists) {
			if !quiet {
				return nil, mysql.NewDefaultError(mysql.ER_TRG_ALREADY_EXISTS)
			}
			s.note("Note", mysql.ER_TRG_ALREADY_EXISTS, "Trigger already exists")
			err = nil
		}
		if err != nil {
			return nil, ddlError(err, schema, table)
		}
		return ok(0, 0), nil
	})
	st.kind, st.create, st.ddl = "TRIGGER", true, true
	return st
}

// checkRows finds references to NEW and OLD that are not possible.
func (p *spParser) checkRows(from int) {
	for i := from; i < p.i; i++ {
		row, dot, col := p.toks[i], p.toks[i+1], p.toks[min(i+2, len(p.toks)-1)]
		if !row.isOne("NEW", "OLD") || dot.text != "." || i > 0 && p.toks[i-1].text == "." {
			continue
		}
		name := strings.ToUpper(row.text)
		if name == "NEW" && p.prog.event == "DELETE" || name == "OLD" && p.prog.event == "INSERT" {
			p.failWith(1363, "There is no "+name+" row in on "+p.prog.event+" trigger")
		}
		if (col.kind == 'w' || col.kind == 'q') && p.prog.table.Column(col.name()) < 0 {
			p.fail(mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, col.name(), name))
		}
	}
}

func (s *Session) dropProgram(kind, schema, name string, quiet bool) (*mysql.Result, error) {
	if kind == eventKind {
		return s.dropEvent(schema, name, quiet)
	}
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	a := s.accessIn(c)
	missing := mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, schema+"."+name)
	if kind == "TRIGGER" {
		if t, g := c.Trigger(schema, name); g != nil {
			if err := a.needTable(store.TriggerPrivilege, schema, t.Name); err != nil {
				return nil, err
			}
		} else if err := a.needSchema(store.TriggerPrivilege, schema); err != nil {
			return nil, err
		}
		err = s.db.DropTrigger(schema, name)
		missing = mysql.NewDefaultError(mysql.ER_TRG_DOES_NOT_EXIST)
	} else {
		if err := a.needRoutine(store.AlterRoutine, schema, kind, name); err != nil {
			return nil, err
		}
		err = s.db.DropRoutine(schema, kind, name)
	}
	if errors.Is(err, store.ErrNoRoutine) || errors.Is(err, store.ErrNoTrigger) {
		if !quiet {
			return nil, missing
		}
		s.note("Note", missing.Code, missing.Message)
		err = nil
	}
	return ok(0, 0), toMySQL(err)
}

func definerText(definer string) string {
	return "DEFINER=" + quotedName(store.ParseAccountName(definer))
}

func routineText(r *store.Routine) string {
	if r.Kind == store.Library {
		return libraryText(r)
	}
	text := quotedIn(r.Mode, "CREATE "+definerText(r.Definer)+" "+r.Kind+" "+quoteName(r.Name))
	if r.Kind == packageSpec || r.Kind == packageBody {
		if r.Comment+r.Security != "DEFINER" {
			if r.Security == "INVOKER" {
				text += "    SQL SECURITY INVOKER\n"
			}
			if r.Comment != "" {
				text += "    COMMENT " + quoteText(r.Comment) + "\n"
			}
		}
		return text + " " + withoutName(r)
	}
	text += "(" + r.Params + ")"
	if r.Returns != "" && isOracle(r.Mode) {
		text += " RETURN " + r.Returns
	} else if r.Returns != "" {
		text += " RETURNS " + r.Returns
	}
	text += "\n"
	if r.Access != "CONTAINS SQL" {
		text += "    " + r.Access + "\n"
	}
	if r.Deterministic {
		text += "    DETERMINISTIC\n"
	}
	if r.Security == "INVOKER" {
		text += "    SQL SECURITY INVOKER\n"
	}
	if r.Language != "" {
		text += "    LANGUAGE " + r.Language + "\n"
	}
	if r.Comment != "" {
		text += "    COMMENT " + quoteText(r.Comment) + "\n"
	}
	if len(r.Libraries) > 0 {
		text += "    " + usingText(r.Libraries) + "\n"
	}
	if r.Language != "" {
		return text + "AS " + dollared(r.Language, r.Body)
	}
	return text + withoutName(r)
}

// withoutName returns the body of a routine without its name after END, which
// MariaDB does not show.
func withoutName(r *store.Routine) string {
	if !isOracle(r.Mode) {
		return r.Body
	}
	t := tokensOf(r.Body, pmysql.ModeANSIQuotes)
	n := len(t.list)
	if t.at(n-3, ".") {
		n -= 2
	}
	if n > 1 && t.at(n-2, "END") && !t.at(n-1, ";") {
		return strings.TrimRight(r.Body[:t.start(n-1)], " \t\r\n")
	}
	return r.Body
}

// updateOf returns the columns of UPDATE OF.
func updateOf(g *store.Trigger) string {
	if len(g.Columns) == 0 {
		return ""
	}
	names := make([]string, len(g.Columns))
	for i, name := range g.Columns {
		names[i] = quoteName(name)
	}
	return " OF " + strings.Join(names, ", ")
}

func triggerText(t *store.Table, g *store.Trigger) string {
	return quotedIn(g.Mode, "CREATE "+definerText(g.Definer)+" TRIGGER "+quoteName(g.Name)+" "+g.Timing+" "+g.Event+updateOf(g)+" ON "+quoteName(t.Name)) + " FOR EACH ROW " + g.Body
}

func (s *Session) showProgram(kind, schema, name string, binary bool) (*mysql.Result, error) {
	if kind == eventKind {
		return s.showCreateEvent(schema, name, binary)
	}
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	a := s.accessIn(c)
	x := &ast.ShowStmt{}
	if kind == "TRIGGER" {
		t, g := c.Trigger(schema, name)
		if g == nil {
			return nil, mysql.NewDefaultError(mysql.ER_TRG_DOES_NOT_EXIST)
		}
		if a.needTable(store.TriggerPrivilege, schema, t.Name) != nil {
			return nil, mysql.NewDefaultError(mysql.ER_SPECIFIC_ACCESS_DENIED_ERROR, "TRIGGER")
		}
		l := fixed("Trigger sql_mode SQL character_set_client collation_connection Database Created", []store.Row{
			listed(g.Name, g.Mode, triggerText(t, g), charsetName, cmp.Or(g.Collation, collationName), collationName, clockText(g.Created))})
		return s.list(l.rename(2, "SQL Original Statement").rename(5, "Database Collation"), x, nil, binary)
	}
	r := a.visible(c).Routine(schema, kind, name)
	if r == nil {
		return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, kind, name)
	}
	text := any(nil)
	if !r.Closed {
		text = routineText(r)
	}
	title := kind[:1] + strings.ToLower(kind[1:])
	if kind == packageBody {
		title = "Package body"
	}
	if kind == store.Library {
		return s.list(fixed(title+" sql_mode Create", []store.Row{listed(r.Name, r.Mode, text)}).rename(2, "Create "+title), x, nil, binary)
	}
	l := fixed("Procedure sql_mode Create character_set_client collation_connection Database", []store.Row{
		listed(r.Name, r.Mode, text, charsetName, cmp.Or(r.Collation, collationName), collationName)})
	if kind == packageBody {
		return s.list(l.rename(0, title).rename(2, "Create Package Body").rename(5, "Database Collation"), x, nil, binary)
	}
	return s.list(l.rename(0, title).rename(2, "Create "+title).rename(5, "Database Collation"), x, nil, binary)
}

func clockText(t time.Time) string { return t.Format("2006-01-02 15:04:05.00") }

// routinesOf lists routines by schema and name. Libraries are listed only by kind.
func routinesOf(c *store.Catalog, kind string) (out []*store.Routine) {
	for _, s := range c.Schemas {
		for _, r := range s.Routines {
			if kind == "" && r.Kind != store.Library || r.Kind == kind {
				out = append(out, r)
			}
		}
	}
	slices.SortFunc(out, func(a, b *store.Routine) int {
		return strings.Compare(a.Schema+"\x00"+strings.ToLower(a.Name)+"\x00"+a.Kind, b.Schema+"\x00"+strings.ToLower(b.Name)+"\x00"+b.Kind)
	})
	return out
}

func routineStatus(c *store.Catalog, kind string, mode store.Compat) *listing {
	var rows []store.Row
	for _, r := range routinesOf(c, kind) {
		rows = append(rows, listed(r.Schema, r.Name, kind, r.Definer, timeOf(r.Altered), timeOf(r.Created), r.Security, r.Comment, charsetName, cmp.Or(r.Collation, collationName), collationName))
	}
	columns, last := "Db Name Type Definer Modified Created Security_type Comment character_set_client collation_connection Database", 10
	if mode == store.MySQL97 {
		columns, last = strings.Replace(columns, "Type", "Type Language", 1), 11
		for i, r := range routinesOf(c, kind) {
			rows[i] = slices.Insert(rows[i], 3, store.StringValue(cmp.Or(r.Language, "SQL")))
		}
	}
	return fixed(columns, rows).rename(last, "Database Collation")
}

func timeOf(t time.Time) store.Value { return store.DatetimeValue(t, 0) }

// orderOf is the position of a trigger among those for the same event.
func orderOf(t *store.Table, g *store.Trigger) (n int) {
	for _, o := range t.Triggers {
		if o.Timing == g.Timing && o.Event == g.Event {
			n++
		}
		if o == g {
			break
		}
	}
	return n
}

func showTriggers(tables []*store.Table) *listing {
	var rows []store.Row
	for _, t := range tables {
		for _, g := range sortedTriggers(t) {
			rows = append(rows, listed(g.Name, g.Event, t.Name, g.Body, g.Timing, clockText(g.Created), g.Mode, g.Definer, charsetName, cmp.Or(g.Collation, collationName), collationName))
		}
	}
	l := fixed("Trigger Event Table Statement Timing Created sql_mode Definer character_set_client collation_connection Database", rows).rename(10, "Database Collation")
	l.like = 2 // the table, as mysqldump expects
	return l
}

func sortedTriggers(t *store.Table) []*store.Trigger {
	out := slices.Clone(t.Triggers)
	rank := func(g *store.Trigger) int {
		n := map[string]int{"INSERT": 0, "UPDATE": 2, "DELETE": 4}[g.Event]
		if g.Timing == "AFTER" {
			n++
		}
		return n
	}
	slices.SortStableFunc(out, func(a, b *store.Trigger) int { return rank(a) - rank(b) })
	return out
}

// typeRow holds what information_schema tells about a data type.
func typeRow(col *store.Column) []any {
	var chars, bytes, precision, scale, fraction, charset, collation any
	dataType := string(col.Type)
	switch {
	case col.Type.IsList():
		chars = columnType(col).length
		bytes, charset, collation = columnType(col).length*4, charsetName, col.Collation.String()
	case col.Type == store.JSONType, col.Type.IsAddress():
	case col.Type == store.GeometryType:
		dataType = columnTypeName(col)
	case col.Type == store.VectorType:
		chars, bytes = 4*col.Length, 4*col.Length
	case col.Type == store.BitType:
		precision = col.Length
	case col.Type == store.YearType:
	case col.Type.IsText():
		chars, bytes, charset, collation = col.Length, col.Length*4, charsetName, col.Collation.String()
		if col.Type == store.Text {
			bytes, dataType = col.Length, textTypeName(col)
		}
		if col.Binary {
			bytes, charset, collation = col.Length, nil, nil
			dataType, _, _ = strings.Cut(columnTypeName(col), "(")
		}
	case col.Type == store.DecimalType:
		precision, scale = col.Length, col.Scale
	case col.Type == store.FloatType:
		precision = 12
	case col.Type == store.DoubleType:
		precision = 22
	case col.Type == store.DateType:
	case col.Type.IsTime() || col.Type == store.TimeType:
		fraction = col.Scale
	default:
		precision, scale = integerDigits(col), 0
	}
	return []any{dataType, chars, bytes, precision, scale, fraction, charset, collation}
}

func (p *planner) routineRows(c *store.Catalog, catalog string) (rows []store.Row) {
	for _, r := range routinesOf(c, "") {
		returns, full := []any{"", nil, nil, nil, nil, nil, nil, nil}, any(nil)
		if r.Kind == store.Function {
			if def, err := p.session.routine(r); err == nil {
				returns, full = typeRow(def.returns), columnTypeName(def.returns)
				if t := def.result; t.what != "" {
					returns, full = []any{t.what, nil, nil, nil, nil, nil, nil, nil}, r.Returns
				}
			}
		}
		row := append([]any{r.Name, catalog, r.Schema, r.Name, r.Kind}, returns...)
		body := "SQL"
		if r.Language != "" {
			body = "EXTERNAL"
		}
		language := any(languageOf(r))
		if r.Kind == packageSpec || r.Kind == packageBody {
			language = nil
		}
		row = append(row, full, body, routineBody(r), nil, language, "SQL", yesNo(r.Deterministic), r.Access, nil, r.Security, timeOf(r.Created), timeOf(r.Altered),
			r.Mode, r.Comment, r.Definer, charsetName, cmp.Or(r.Collation, collationName), collationName)
		rows = append(rows, listed(row...))
	}
	return rows
}

// parameterRow adds the default of a parameter, which only MariaDB shows.
func parameterRow(row store.Row, text string) store.Row {
	if text == "" || strings.EqualFold(text, "NULL") {
		return append(row, store.Value{})
	}
	return append(row, store.StringValue(text))
}

func (p *planner) parameterRows(c *store.Catalog, catalog string) (rows []store.Row) {
	for _, r := range routinesOf(c, "") {
		if r.Kind == packageSpec || r.Kind == packageBody {
			continue
		}
		def, err := p.session.routine(r)
		if err != nil {
			continue
		}
		add := func(n int, mode, name any, col *store.Column) {
			row := append([]any{catalog, r.Schema, r.Name, n, mode, name}, typeRow(col)...)
			rows = append(rows, listed(append(row, columnTypeName(col), r.Kind)...))
		}
		if def.returns != nil {
			if t := def.result; t.what != "" {
				rows = append(rows, listed(catalog, r.Schema, r.Name, 0, nil, nil, t.what, nil, nil, nil, nil, nil, nil, nil, r.Returns, r.Kind))
			} else {
				add(0, nil, nil, def.returns)
			}
			rows[len(rows)-1] = parameterRow(rows[len(rows)-1], "")
		}
		for i, p := range def.params {
			if p.typ.what != "" {
				rows = append(rows, parameterRow(listed(catalog, r.Schema, r.Name, i+1, p.mode, p.name, p.typ.what, nil, nil, nil, nil, nil, nil, nil, p.typ.text, r.Kind), p.text))
				continue
			}
			add(i+1, p.mode, p.name, p.typ.column)
			rows[len(rows)-1] = parameterRow(rows[len(rows)-1], p.text)
		}
	}
	return rows
}
