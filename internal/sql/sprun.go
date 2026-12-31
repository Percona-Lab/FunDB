package sql

import (
	"errors"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// spFrame holds the variables of one run of a stored program.
type spFrame struct {
	*spProgram
	vals     []store.Value
	old, new store.Row // of a trigger
	open     map[*spCursor]*spRows
	handlers []*spBlock // those in reach, innermost last
	handling []raised   // what the running handlers were called for
	result   store.Value
}

type spRows struct {
	rows [][]store.Value
	next int
}

// raised is a condition that a statement ended with.
type raised struct {
	diagnostic
	err error
}

type spRun struct {
	s *Session
	f *spFrame
}

// spFlow tells where a program continues: after the statement if kind is 0,
// after (l) or at the beginning (i) of what has the label, or nowhere (r).
type spFlow struct {
	kind  byte
	label *spLabel
}

// unhandled wraps an error for which no handler was found.
type unhandled struct{ error }

func (u unhandled) Unwrap() error { return u.error }

// caller is the statement within which a function or trigger runs.
type caller struct {
	*execution
	kind string // of the program: FUNCTION or TRIGGER
}

func (r *spRun) list(nodes []spNode) (flow spFlow, err error) {
	for _, n := range nodes {
		if flow, err = r.exec(n); err != nil || flow.kind != 0 {
			return flow, err
		}
	}
	return flow, nil
}

// exec runs a statement and the handler for the error or warning that it ends
// with.
func (r *spRun) exec(n spNode) (spFlow, error) {
	flow, err := n.run(r)
	if err != nil {
		var u unhandled
		var my *mysql.MyError
		if errors.As(err, &u) || !errors.As(err, &my) {
			return flow, err
		}
		flow, found, err2 := r.handle(raised{diagnostic{level: "Error", code: my.Code, message: my.Message, state: my.State}, err})
		if !found {
			return flow, unhandled{err}
		}
		return flow, err2
	}
	switch n.(type) {
	case *spSQL, spSets, *spSignal:
		if len(r.f.handlers) == 0 {
			break
		}
		for i := len(r.s.diag) - 1; i >= 0; i-- {
			if d := r.s.diag[i]; d.level == "Warning" {
				if flow, found, err := r.handle(raised{diagnostic: d}); found {
					return flow, err
				}
			}
		}
	}
	return flow, nil
}

// rank tells how closely the condition matches, 0 if it does not.
func (c *spCondition) rank(d raised) int {
	class := d.sqlState()[:2]
	switch {
	case c.code != 0:
		if c.code == d.code {
			return 3
		}
	case c.state != "":
		if c.state == d.sqlState() {
			return 2
		}
	case c.class == "NOT FOUND" && class == "02",
		c.class == "SQLWARNING" && class != "02" && d.err == nil,
		c.class == "SQLEXCEPTION" && class != "02" && class != "01" && d.err != nil:
		return 1
	}
	return 0
}

func (d diagnostic) sqlState() string {
	if len(d.state) == 5 {
		return d.state
	}
	if s, known := mysql.MySQLState[d.code]; known {
		return s
	}
	return "HY000"
}

func (r *spRun) handle(d raised) (flow spFlow, found bool, err error) {
	f := r.f
	for i := len(f.handlers) - 1; i >= 0; i-- {
		b := f.handlers[i]
		var best *spHandler
		rank := 0
		for _, h := range b.handlers {
			for _, c := range h.conds {
				if n := c.rank(d); n > rank {
					best, rank = h, n
				}
			}
		}
		if best == nil {
			continue
		}
		reach := f.handlers
		f.handlers = reach[:i:i]
		f.handling = append(f.handling, d)
		flow, err = r.exec(best.body)
		f.handlers, f.handling = reach, f.handling[:len(f.handling)-1]
		if err == nil && flow.kind == 0 && best.exit {
			flow = spFlow{'l', b.label}
		}
		return flow, true, err
	}
	return flow, false, nil
}

func (b *spBlock) run(r *spRun) (spFlow, error) {
	f := r.f
	reach := len(f.handlers)
	defer func() {
		f.handlers = f.handlers[:reach]
		for _, c := range b.cursors {
			delete(f.open, c)
		}
	}()
	for _, v := range b.init {
		if v.value == nil {
			f.vals[v.slot] = store.Value{}
		} else if _, err := r.exec(v); err != nil {
			return spFlow{}, err
		}
	}
	if len(b.handlers) > 0 {
		f.handlers = append(f.handlers[:reach:reach], b)
	}
	flow, err := r.list(b.body)
	if err == nil && flow.kind == 'l' && flow.label == b.label {
		flow = spFlow{}
	}
	return flow, err
}

func (n *spLoop) run(r *spRun) (spFlow, error) {
	for {
		if n.before != nil {
			if v, err := r.eval(n.before); err != nil || v.IsNull() || !truth(v) {
				return spFlow{}, err
			}
		}
		flow, err := r.list(n.body)
		if err != nil {
			return flow, err
		}
		if flow.kind != 0 {
			if flow.label != n.label || flow.kind == 'r' {
				return flow, nil
			}
			if flow.kind == 'l' {
				return spFlow{}, nil
			}
			if flow.kind == 'i' && n.after != nil {
				continue // without a look at UNTIL
			}
		}
		if n.after != nil {
			if v, err := r.eval(n.after); err != nil || !v.IsNull() && truth(v) {
				return spFlow{}, err
			}
		}
		if n.step != nil {
			if _, err := n.step.run(r); err != nil {
				return spFlow{}, err
			}
		}
		if err := r.s.interrupted(); err != nil {
			return spFlow{}, err
		}
	}
}

func (n *spIf) run(r *spRun) (spFlow, error) {
	for i, c := range n.conds {
		v, err := r.eval(c)
		if err != nil {
			return spFlow{}, err
		}
		if !v.IsNull() && truth(v) {
			return r.list(n.then[i])
		}
	}
	if !n.found {
		return spFlow{}, mysql.NewError(1339, "Case not found for CASE statement")
	}
	return r.list(n.other)
}

func (n *spJump) run(*spRun) (spFlow, error) { return spFlow{n.kind, n.label}, nil }

func (spNothing) run(*spRun) (spFlow, error) { return spFlow{}, nil }

func (n *spReturn) run(r *spRun) (spFlow, error) {
	v, err := r.eval(n.value)
	if err == nil {
		v, err = r.convert(r.f.returns, v)
	}
	r.f.result = v
	return spFlow{kind: 'r'}, err
}

func (r *spRun) convert(c *store.Column, v store.Value) (store.Value, error) {
	if v.IsNull() {
		return v, nil
	}
	return assignIn(r.s.execution(nil, nil), c, v, 1, !r.s.modes.strict)
}

func (n spSets) run(r *spRun) (spFlow, error) {
	r.s.diag = nil
	for _, x := range n {
		if _, err := x.run(r); err != nil {
			return spFlow{}, err
		}
	}
	return spFlow{}, nil
}

func (n spSet) run(r *spRun) (spFlow, error) {
	v, err := r.eval(n.value)
	if err != nil {
		return spFlow{}, err
	}
	if n.bound && v.IsNull() {
		return spFlow{}, mysql.NewDefaultError(mysql.ER_BAD_NULL_ERROR, "[target_bound]")
	}
	if n.column >= 0 {
		c := r.f.table.Columns[n.column]
		if v.IsNull() && c.NotNull {
			r.f.new[n.column] = v // checked when all triggers have run
			return spFlow{}, nil
		}
		if v, err = r.convert(c, v); err == nil {
			r.f.new[n.column] = v
		}
		return spFlow{}, err
	}
	return spFlow{}, r.assign(n.slot, v)
}

func (r *spRun) assign(slot int, v store.Value) error {
	v, err := r.convert(r.f.vars[slot], v)
	if err == nil {
		r.f.vals[slot] = v
	}
	return err
}

func (e *spExpr) statement(s *Session) (*statement, error) {
	if e.st == nil {
		text, limits, err := e.names.limitVariables("SELECT " + e.text)
		if err != nil {
			return nil, err
		}
		st, err := s.parseWithin(e.names, text)
		if err != nil {
			return nil, err
		}
		if x, isSelect := st.node.(*ast.SelectStmt); !isSelect || len(x.Fields.Fields) != 1 || x.From != nil || x.Fields.Fields[0].WildCard != nil {
			return nil, syntaxError(e.text)
		}
		if st.params != len(limits) {
			return nil, syntaxError("?")
		}
		e.st, e.limits = st, limits
	}
	return e.st, nil
}

func (r *spRun) eval(e *spExpr) (v store.Value, err error) {
	st, err := e.statement(r.s)
	if err != nil {
		return v, err
	}
	before := r.s.assigning
	r.s.assigning = true
	defer func() { r.s.assigning = before }()
	err = r.s.computeWith(st, r.limitValues(e.limits), func(vals []store.Value) { v = vals[0] })
	return v, err
}

func (n *spSQL) statement(s *Session) (*statement, error) {
	if n.st == nil {
		text, limits, err := n.names.limitVariables(n.text)
		if err != nil {
			return nil, err
		}
		n.limits = limits
		st, err := s.parseWithin(n.names, text)
		if err != nil {
			return nil, err
		}
		if st.params != len(n.limits) {
			return nil, syntaxError("?")
		}
		n.st = st
	}
	return n.st, nil
}

// limitVariables replaces variables after LIMIT, which the parser library
// does not expect there, by parameters.
func (n *spScope) limitVariables(text string) (string, []int, error) {
	if !strings.Contains(strings.ToLower(text), "limit") {
		return text, nil, nil
	}
	var out strings.Builder
	var slots []int
	l, copied := &lexer{text: text}, 0
	number := func(t token) (ok bool, err error) { // or a variable
		if t.kind == 'w' && t.text[0] >= '0' && t.text[0] <= '9' || t.text == "?" {
			return true, nil
		}
		if t.kind != 'w' && t.kind != 'q' || t.isOne("ALL") {
			return false, nil
		}
		slot, found := n.slot(t.name())
		if !found {
			return false, mysql.NewError(1327, "Undeclared variable: "+t.name())
		}
		if !n.vars[slot].Type.IsInteger() {
			return false, mysql.NewError(mysql.ER_PARSE_ERROR, "The variable \""+t.name()+"\" has a non-integer based type near '"+text[t.at:]+"' at line 1")
		}
		out.WriteString(text[copied:t.at] + "?")
		copied = l.at
		slots = append(slots, slot)
		return true, nil
	}
	previous := token{}
	for t := l.next(); t.kind != 0; {
		if !t.isOne("LIMIT", "OFFSET") || previous.text == "." || previous.isOne("AS") {
			previous = t
			t = l.next()
			continue
		}
		previous = t
		if t = l.next(); t.kind == 0 {
			break
		}
		ok, err := number(t)
		if err != nil {
			return "", nil, err
		}
		if !ok {
			continue
		}
		if t = l.next(); t.text == "," && previous.is("LIMIT") {
			t = l.next()
			if _, err := number(t); err != nil {
				return "", nil, err
			}
		}
	}
	out.WriteString(text[copied:])
	return out.String(), slots, nil
}

// limitValues returns the values of variables after LIMIT: no rows for NULL,
// all of them for negative numbers.
func (r *spRun) limitValues(slots []int) []store.Value {
	args := make([]store.Value, len(slots))
	for i, slot := range slots {
		args[i] = store.UintValue(r.f.vals[slot].N)
	}
	return args
}

func (n *spSQL) run(r *spRun) (spFlow, error) {
	st, err := n.statement(r.s)
	if err != nil {
		return spFlow{}, err
	}
	res, err := r.s.step(st, r.limitValues(n.limits), r.s.binary)
	if err != nil || res == nil || res.Resultset == nil || len(res.Fields) == 0 || st.keeps() {
		return spFlow{}, err
	}
	if r.s.inner != nil {
		return spFlow{}, mysql.NewError(1415, "Not allowed to return a result set from a "+strings.ToLower(r.s.inner.kind))
	}
	return spFlow{}, r.s.send(res)
}

func (n *spOpen) run(r *spRun) (spFlow, error) {
	if r.f.open[n.cursor] != nil {
		return spFlow{}, mysql.NewError(1325, "Cursor is already open")
	}
	st, err := n.cursor.sql.statement(r.s)
	if err != nil {
		return spFlow{}, err
	}
	c := &spRows{}
	st.into = func(rows [][]store.Value) error { c.rows = rows; return nil }
	defer r.s.withoutSelectLimit()()
	if _, err := r.s.step(st, r.limitValues(n.cursor.sql.limits), false); err != nil {
		return spFlow{}, err
	}
	if r.f.open == nil {
		r.f.open = map[*spCursor]*spRows{}
	}
	r.f.open[n.cursor] = c
	return spFlow{}, nil
}

var errNotOpen = mysql.NewError(1326, "Cursor is not open")

func (n *spClose) run(r *spRun) (spFlow, error) {
	if r.f.open[n.cursor] == nil {
		return spFlow{}, errNotOpen
	}
	delete(r.f.open, n.cursor)
	return spFlow{}, nil
}

func (n *spFetch) run(r *spRun) (spFlow, error) {
	c := r.f.open[n.cursor]
	if c == nil {
		return spFlow{}, errNotOpen
	}
	r.s.diag = nil
	if c.next == len(c.rows) {
		return spFlow{}, &mysql.MyError{Code: mysql.ER_SP_FETCH_NO_DATA, Message: noData, State: "02000"}
	}
	row := c.rows[c.next]
	if len(row) != len(n.slots) {
		return spFlow{}, mysql.NewError(1328, "Incorrect number of FETCH variables")
	}
	c.next++
	for i, slot := range n.slots {
		if err := r.assign(slot, row[i]); err != nil {
			return spFlow{}, err
		}
	}
	return spFlow{}, nil
}

const noData = "No data - zero rows fetched, selected, or processed"

func (n *spSignal) run(r *spRun) (spFlow, error) {
	d := diagnostic{level: "Error"}
	if n.again {
		if len(r.f.handling) == 0 {
			return spFlow{}, mysql.NewError(1645, "RESIGNAL when handler not active")
		}
		d = r.f.handling[len(r.f.handling)-1].diagnostic
	}
	if n.cond != nil {
		d.state, d.level = n.cond.state, "Error"
		switch d.state[:2] {
		case "01":
			d.code, d.message, d.level = 1642, "Unhandled user-defined warning condition", "Warning"
		case "02":
			d.code, d.message = 1643, "Unhandled user-defined not found condition"
		default:
			d.code, d.message = 1644, "Unhandled user-defined exception condition"
		}
	}
	for _, name := range signalItems {
		e := n.items[name]
		if e == nil {
			continue
		}
		v, err := r.eval(e)
		if err != nil {
			return spFlow{}, err
		}
		wrong := func() error {
			text := v.String()
			if v.IsNull() {
				text = "NULL"
			}
			return mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, text)
		}
		if v.IsNull() {
			return spFlow{}, wrong()
		}
		switch name {
		case "MESSAGE_TEXT":
			d.message = v.String()
			if text := []rune(d.message); len(text) > 128 {
				if r.s.modes.strict {
					return spFlow{}, mysql.NewError(1648, "Data too long for condition item 'MESSAGE_TEXT'")
				}
				d.message = string(text[:128])
			}
		case "MYSQL_ERRNO":
			if n := toNumber(v).Float(); n < 1 || n > 65535 {
				return spFlow{}, wrong()
			} else {
				d.code = uint16(n)
			}
		default:
			if d.items == nil {
				d.items = map[string]string{}
			}
			d.items[name] = v.String()
		}
	}
	if !n.again {
		r.s.diag = nil
	}
	if d.sqlState()[:2] == "01" || d.level == "Warning" {
		r.s.diag = append(r.s.diag, d)
		return spFlow{}, nil
	}
	return spFlow{}, &mysql.MyError{Code: d.code, Message: d.message, State: d.sqlState()}
}

func (n *spDiagnostics) run(r *spRun) (spFlow, error) {
	list := r.s.diag
	if n.stacked {
		if len(r.f.handling) == 0 {
			return spFlow{}, mysql.NewError(1887, "GET STACKED DIAGNOSTICS when handler not active")
		}
		list = []diagnostic{r.f.handling[len(r.f.handling)-1].diagnostic}
	} else if k := len(r.f.handling); k > 0 && len(list) == 0 {
		list = []diagnostic{r.f.handling[k-1].diagnostic}
	}
	rows := r.s.rowCount
	var d diagnostic
	if n.number != nil {
		v, err := r.eval(n.number)
		if err != nil {
			return spFlow{}, err
		}
		i := int(toNumber(v).Float())
		if v.IsNull() || i < 1 || i > len(list) {
			r.s.note("Error", 1758, "Invalid condition number")
			return spFlow{}, nil
		}
		d = list[i-1]
	}
	for _, item := range n.items {
		var v store.Value
		switch item.name {
		case "NUMBER":
			v = store.IntValue(int64(len(list)))
		case "ROW_COUNT":
			v = store.IntValue(rows)
		case "MESSAGE_TEXT":
			v = store.StringValue(d.message)
		case "MYSQL_ERRNO":
			v = store.IntValue(int64(d.code))
		case "RETURNED_SQLSTATE":
			v = store.StringValue(d.sqlState())
		case "CLASS_ORIGIN", "SUBCLASS_ORIGIN":
			if v = store.StringValue("ISO 9075"); d.items[item.name] != "" {
				v = store.StringValue(d.items[item.name])
			} else if d.sqlState() == "HY000" || d.state != "" && d.sqlState()[0] >= '4' && d.sqlState()[2:] != "000" {
				v = store.StringValue("MySQL")
			}
		default:
			v = store.StringValue(d.items[item.name])
		}
		if item.slot < 0 {
			r.s.setUserVar(item.target, v)
		} else if err := r.assign(item.slot, v); err != nil {
			return spFlow{}, err
		}
	}
	return spFlow{}, nil
}

// within prepares the session for running a stored program and returns a
// function that restores it. The rights are those of definer, if there is one.
func (s *Session) within(f *spFrame, schema, mode, definer string) (func(), error) {
	before := struct {
		frame    *spFrame
		schema   string
		modes    *modes
		diag     []diagnostic
		autoinc  uint64
		found    uint64
		rowCount int64
		points   []savepoint
		acting   identity
	}{s.frame, s.schema, s.modes, s.diag, s.lastInsertID, s.foundRows, s.rowCount, s.savepoints, s.acting}
	if definer != "" {
		c := s.db.CachedCatalog() // which the caller has just read
		if s.inner != nil {
			var err error
			if c, err = s.inner.tx.Catalog(); err != nil {
				return nil, err
			}
		}
		a, err := s.definer(c, definer)
		if err != nil {
			return nil, err
		}
		defer func() { s.acting = a.identity }()
	}
	if s.inner != nil {
		s.savepoints = nil
	}
	m := s.modesFor[mode]
	if m == nil {
		var err error
		if m, err = parseModes(mode, s.maria()); err != nil {
			return nil, err
		}
		if s.modesFor == nil {
			s.modesFor = map[string]*modes{}
		}
		s.modesFor[mode] = m
	}
	if len(s.calls) >= 64 {
		return nil, mysql.NewError(mysql.ER_STACK_OVERRUN_NEED_MORE, "Thread stack overrun: too many nested stored programs")
	}
	s.schemas = append(s.schemas, &before.schema)
	s.frame, s.schema, s.modes = f, schema, m
	s.parser.SetSQLMode(m.parser)
	s.calls = append(s.calls, f.kind+" "+strings.ToLower(f.name))
	return func() {
		s.schemas = s.schemas[:len(s.schemas)-1]
		s.frame, s.schema, s.modes, s.acting = before.frame, before.schema, before.modes, before.acting
		s.parser.SetSQLMode(s.modes.parser)
		s.calls = s.calls[:len(s.calls)-1]
		if s.inner != nil {
			s.savepoints = before.points
			s.diag, s.lastInsertID, s.foundRows, s.rowCount = before.diag, before.autoinc, before.found, before.rowCount
		}
	}, nil
}

func (f *spFrame) start() {
	f.vals = make([]store.Value, len(f.vars))
}

func bare(err error) error {
	var u unhandled
	if errors.As(err, &u) {
		return u.error
	}
	return err
}

func (s *Session) running(name string) (n int) {
	for _, c := range s.calls {
		if c == name {
			n++
		}
	}
	return n
}

// programOf returns a parsed routine or trigger. key is its definition.
func (s *Session) programOf(key any, parse func() (*spProgram, error)) (*spProgram, error) {
	if p := s.programs[key]; p != nil {
		return p, nil
	}
	p, err := parse()
	if err != nil {
		return nil, err
	}
	if s.programs == nil || len(s.programs) > 256 {
		s.programs = map[any]*spProgram{}
	}
	s.programs[key] = p
	return p, nil
}

func routineName(kind, schema, name string) string { return kind + " " + schema + "." + name }

func (s *Session) routine(r *store.Routine) (*spProgram, error) {
	return s.programOf(r, func() (*spProgram, error) {
		text := "(" + r.Params + ")"
		if r.Kind == store.Function {
			text += " RETURNS " + r.Returns
		}
		if r.Language == "" {
			text += "\n" + r.Body
		}
		p := newSpParser(s, text)
		p.prog = &spProgram{name: r.Schema + "." + r.Name, kind: r.Kind}
		return p.prog, s.under(r.Schema, r.Mode, func() error {
			return p.parse(func() {
				p.push()
				p.parameters()
				if r.Kind == store.Function {
					p.expect("RETURNS")
					p.prog.returns = p.typed(r.Name)
				}
				if r.Language == "" {
					p.body()
				}
			})
		})
	})
}

// under runs fn with a database and SQL mode.
func (s *Session) under(schema, mode string, fn func() error) error {
	m, err := parseModes(mode, s.maria())
	if err != nil {
		return err
	}
	before, own := s.schema, s.modes
	s.schemas = append(s.schemas, &before)
	s.schema, s.modes = schema, m
	s.parser.SetSQLMode(m.parser)
	defer func() {
		s.schemas = s.schemas[:len(s.schemas)-1]
		s.schema, s.modes = before, own
		s.parser.SetSQLMode(own.parser)
	}()
	return fn()
}

func wrongCount(kind, name string, want, got int) error {
	return mysql.NewDefaultError(mysql.ER_SP_WRONG_NO_OF_ARGS, kind, name, want, got)
}

// definerOf returns with whose rights a routine runs, or nothing if they are
// those of its caller.
func definerOf(r *store.Routine) string {
	if r.Security == "INVOKER" {
		return ""
	}
	return r.Definer
}

// call runs a stored procedure.
func (s *Session) call(x *ast.CallStmt) (*mysql.Result, error) {
	schema, name := x.Procedure.Schema.O, x.Procedure.FnName.O
	if schema == "" {
		schema = s.schema
	}
	if schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	if err := s.accessIn(c).needRoutine(store.Execute, schema, store.Procedure, name); err != nil {
		return nil, err
	}
	def := c.Routine(schema, store.Procedure, name)
	if def == nil {
		return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, store.Procedure, schema+"."+name)
	}
	p, err := s.routine(def)
	if err != nil {
		return nil, err
	}
	args := x.Procedure.Args
	if len(args) != len(p.params) {
		return nil, wrongCount(store.Procedure, p.name, len(p.params), len(args))
	}
	if limit, err := s.number("max_sp_recursion_depth"); err != nil {
		return nil, err
	} else if n := s.running(store.Procedure + " " + strings.ToLower(p.name)); n > int(limit) {
		return nil, mysql.NewError(1456, "Recursive limit "+itoa(int(limit))+" (as set by the max_sp_recursion_depth variable) was exceeded for routine "+name)
	} else if n > 0 { // needs statements of its own
		delete(s.programs, any(def))
		again, err := s.routine(def)
		s.programs[def] = p
		if p = again; err != nil {
			return nil, err
		}
	}
	f := &spFrame{spProgram: p}
	f.start()
	type target struct {
		slot, column int
		name         string
	}
	targets := make([]target, len(args))
	outer := &spRun{s, s.frame}
	for i, a := range args {
		t := target{slot: -1, column: -1}
		if p.params[i].mode != "IN" {
			known := false
			switch v := a.(type) {
			case *ast.VariableExpr:
				known, t.name = !v.IsSystem && v.Value == nil, v.Name
			case *ast.ColumnNameExpr:
				if s.names != nil {
					if n := v.Name; strings.EqualFold(n.Table.O, "NEW") && s.frame.table != nil && s.frame.timing == "BEFORE" {
						t.column = s.frame.table.Column(n.Name.O)
						known = t.column >= 0
					} else if n.Table.O == "" {
						t.slot, known = s.names.slot(n.Name.O)
					}
				}
			}
			if !known {
				return nil, mysql.NewError(1414, "OUT or INOUT argument "+itoa(i+1)+" for routine "+p.name+" is not a variable or NEW pseudo-variable in BEFORE trigger")
			}
		}
		targets[i] = t
		if p.params[i].mode == "OUT" {
			continue
		}
		var v store.Value
		if err := s.compute([]ast.ExprNode{a}, func(vals []store.Value) { v = vals[0] }); err != nil {
			return nil, err
		}
		if err := (&spRun{s, f}).assign(i, v); err != nil {
			return nil, err
		}
	}
	leave, err := s.within(f, schema, def.Mode, definerOf(def))
	if err != nil {
		return nil, err
	}
	s.diag = nil
	if def.Language != "" {
		err = s.callScript(def, f)
	} else {
		_, err = (&spRun{s, f}).exec(p.body)
	}
	leave()
	if err != nil {
		return nil, bare(err)
	}
	for i, t := range targets {
		switch v := f.vals[i]; {
		case p.params[i].mode == "IN":
		case t.column >= 0:
			s.frame.new[t.column] = v
		case t.slot >= 0:
			if err := outer.assign(t.slot, v); err != nil {
				return nil, err
			}
		default:
			s.setUserVar(t.name, v)
		}
	}
	return ok(uint64(max(s.rowCount, 0)), 0), nil
}

// current returns the catalog that the running statement or transaction uses.
func (s *Session) current() (*store.Catalog, error) {
	tx := s.txn
	if s.inner != nil {
		tx = s.inner.tx
	}
	if tx == nil {
		if c := s.db.CachedCatalog(); c != nil && len(s.calls) > 0 {
			return s.temps.View(c), nil
		}
		return s.catalog()
	}
	c, err := tx.Catalog()
	return s.temps.View(c), toMySQL(err)
}

// innerDML runs a statement of a function or trigger in the transaction of the
// statement that called it.
func (s *Session) innerDML(st *statement, args []store.Value, binary bool) (res *mysql.Result, err error) {
	by := s.inner
	var ids autoIDs
	err = by.tx.Inner(func() error {
		c, err := by.tx.Catalog()
		if err != nil {
			return err
		}
		p, err := s.planFor(st, s.temps.View(c), args)
		if err != nil {
			return err
		}
		if err := s.mayChange(p); err != nil {
			return err
		}
		for _, t := range changes(p) {
			for _, o := range by.uses {
				if o.ID == t.ID {
					return mysql.NewError(1442, "Can't update table '"+t.Name+"' in stored function/trigger because it is already used by statement which invoked this stored function/trigger.")
				}
			}
		}
		mark := by.tx.Mark()
		x := s.execution(by.tx, args)
		x.export = st.out
		x.into, x.serial, x.locking, x.changing = st.into, true, x.locking || by.locking, st.changes()
		x.uses = append(append(x.uses, by.uses...), st.uses...)
		result, writes, err := p.run(x, &ids, binary)
		if err != nil {
			var my *mysql.MyError
			if err = known(err); errors.As(err, &my) {
				if e := by.tx.RollbackTo(mark); e != nil {
					return e
				}
			}
			return err
		}
		if err := by.tx.KeepReads(); err != nil {
			return err
		}
		if writes != nil {
			writes.Apply()
		} else {
			s.foundRows = x.found
		}
		res = result
		return nil
	})
	if err == nil && ids.count > 0 && !ids.hidden && !ids.unused {
		s.lastInsertID = ids.first
	}
	return res, err
}

// known turns errors about data into MySQL errors, but keeps those for which
// the whole statement has to run again.
func known(err error) error {
	var dup *store.DuplicateKeyError
	if errors.As(err, &dup) || errors.Is(err, store.ErrLockTimeout) || errors.Is(err, store.ErrInterrupted) || errors.Is(err, store.ErrLockNoWait) {
		return toMySQL(err)
	}
	return err
}

// changes lists the tables that a plan writes to.
func changes(p plan) (out []*store.Table) {
	switch p := p.(type) {
	case *insertPlan:
		out = append(out, p.table)
	case *updatePlan:
		for _, a := range p.set {
			out = append(out, p.sources[a.src].table)
		}
	case *deletePlan:
		for _, i := range p.from {
			out = append(out, p.sources[i].table)
		}
	}
	return out
}

// storedFunction compiles a call of a stored function. It returns nil if there
// is none of that name.
func (s *scope) storedFunction(x *ast.FuncCallExpr) (*expr, error) {
	schema := x.Schema.O
	if schema == "" {
		schema = s.schema
	}
	def := s.catalog.Routine(schema, store.Function, x.FnName.O)
	if s.access != nil && (def != nil || x.Schema.O != "") {
		if err := s.access.needRoutine(store.Execute, schema, store.Function, x.FnName.O); err != nil {
			return nil, err
		}
	}
	if def == nil {
		if x.Schema.O != "" {
			return nil, mysql.NewDefaultError(mysql.ER_SP_DOES_NOT_EXIST, store.Function, schema+"."+x.FnName.O)
		}
		return nil, nil
	}
	on := s.session
	p, err := on.routine(def)
	if err != nil {
		return nil, err
	}
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	if len(args) != len(p.params) {
		return nil, wrongCount(store.Function, p.name, len(p.params), len(args))
	}
	t := columnType(p.returns)
	t.notNull = false
	script := def.Language != ""
	s.calls = s.calls || !script || !def.Deterministic
	e := &expr{typ: t, src: -1, deps: depsOf(args), eval: func(e *env) (store.Value, error) {
		vals := make([]store.Value, len(args))
		for i, a := range args {
			var err error
			if vals[i], err = a.eval(e); err != nil {
				return store.Value{}, err
			}
		}
		if script {
			return e.scriptCall(def, p, vals)
		}
		return e.function(def, p, vals)
	}}
	if !def.Deterministic && (s.clause == "where clause" || s.clause == "on clause") {
		e.deps |= perRow
	}
	return e, nil
}

func (x *execution) function(def *store.Routine, p *spProgram, args []store.Value) (store.Value, error) {
	s := x.session
	if s.running(store.Function+" "+strings.ToLower(p.name)) > 0 {
		return store.Value{}, mysql.NewError(1424, "Recursive stored functions and triggers are not allowed.")
	}
	f := &spFrame{spProgram: p}
	f.start()
	r := &spRun{s, f}
	for i, v := range args {
		if err := r.assign(i, v); err != nil {
			return store.Value{}, err
		}
	}
	flow, err := x.program(f, def.Schema, def.Mode, definerOf(def))
	if err == nil && flow.kind != 'r' {
		err = mysql.NewError(1321, "FUNCTION "+def.Name+" ended without RETURN")
	}
	return f.result, err
}

// program runs a function or trigger within the statement.
func (x *execution) program(f *spFrame, schema, mode, definer string) (spFlow, error) {
	s := x.session
	outer := s.inner
	s.inner = &caller{x, f.kind}
	defer func() { s.inner = outer }()
	leave, err := s.within(f, schema, mode, definer)
	if err != nil {
		return spFlow{}, err
	}
	defer leave()
	s.diag = nil
	flow, err := (&spRun{s, f}).exec(f.body)
	return flow, bare(err)
}
