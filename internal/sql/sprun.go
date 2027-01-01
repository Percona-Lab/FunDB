package sql

import (
	"cmp"
	"errors"
	"slices"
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
	fields   []store.Value // the result of a function that returns a row
	lists    map[int]*spArray
}

type spRows struct {
	rows    [][]store.Value
	columns int
	next    int
	fetched bool
	over    bool // the last FETCH found no row
}

// raised is a condition that a statement ended with.
type raised struct {
	diagnostic
	err  error
	cond *spCondition // that RAISE named
}

type spRun struct {
	s *Session
	f *spFrame
}

// spFlow tells where a program continues: after the statement if kind is 0,
// after (l) or at the beginning (i) of what has the label, at a mark (g), or
// nowhere (r).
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
	for i := 0; i < len(nodes); i++ {
		if flow, err = r.exec(nodes[i]); err != nil {
			return flow, err
		}
		if flow.kind == 'g' {
			at := slices.IndexFunc(nodes, func(n spNode) bool { m, isMark := n.(*spMark); return isMark && m.label == flow.label })
			if at < 0 {
				return flow, nil
			}
			if i, flow = at, (spFlow{}); true {
				if err := r.s.interrupted(); err != nil {
					return flow, err
				}
			}
		}
		if flow.kind != 0 {
			return flow, nil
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
		d := raised{diagnostic: diagnostic{level: "Error", code: my.Code, message: my.Message, state: my.State}, err: err}
		var named *spRaised
		if errors.As(err, &named) {
			d.cond = named.cond
		}
		flow, found, err2 := r.handle(d)
		if !found {
			return flow, unhandled{err}
		}
		return flow, err2
	}
	switch n.(type) {
	case *spSQL, spSets, *spSetRow, *spSetElement, *spSignal, *spRaise:
		if len(r.f.handlers) == 0 {
			break
		}
		for i := len(r.s.diag) - 1; i >= 0; i-- {
			if d := r.s.diag[i]; d.level == "Warning" || r.s.modes.oracle {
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
	case c.own:
		if c == d.cond {
			return 4
		}
	case c.class == "OTHERS":
		return 1 // also for warnings and notes, as in MariaDB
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
		if _, err := r.exec(v); err != nil {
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
			if flow.label != n.label || flow.kind == 'r' || flow.kind == 'g' {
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
	if n.value == nil {
		return spFlow{kind: 'r'}, nil
	}
	if t := r.f.row; t != nil {
		vals, err := r.evalRow(n.value)
		if err != nil {
			return spFlow{}, err
		}
		for i := range vals {
			if vals[i], err = r.convert(t.fields[i], vals[i]); err != nil {
				return spFlow{}, err
			}
		}
		r.f.fields, r.f.result = vals, store.IntValue(1)
		return spFlow{kind: 'r'}, nil
	}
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
	r.s.forget()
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
	v, err := r.convert(r.f.column(slot), v)
	if err == nil {
		at := r.f.value(slot)
		if slot&ofPackage != 0 {
			old := *at
			r.s.undo(func() { *at = old })
		}
		*at = v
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
		if e.row {
			if err := e.asRow(s, st); err != nil {
				return nil, err
			}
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
		if !found && n.record(t.name()) != nil {
			from := *l
			if l.next().text != "." {
				return false, mysql.NewError(1691, "A variable of a non-integer based type in LIMIT clause")
			}
			var err error
			if slot, found, err = n.field(t.name(), l.next().name()); err != nil {
				return false, err
			}
			if slot < 0 { // not known yet
				*l = from
				l.next()
				l.next()
				out.WriteString(text[copied:t.at] + "1")
				copied = l.at
				return true, nil
			}
		}
		if !found {
			return false, mysql.NewError(1327, "Undeclared variable: "+t.name())
		}
		if !n.column(slot).Type.IsInteger() {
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
		args[i] = store.UintValue(r.f.value(slot).N)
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

var errOpen = mysql.NewError(1325, "Cursor is already open")

func (n *spOpen) run(r *spRun) (spFlow, error) {
	if n.query != nil {
		return spFlow{}, r.openRef(n.cursor, n.query)
	}
	c := n.cursor.spCursor
	if r.f.open[c] != nil {
		return spFlow{}, errOpen
	}
	if err := r.prepareCursor(c, n.args); err != nil {
		return spFlow{}, err
	}
	rows, err := r.openRows(c.sql)
	if err != nil {
		return spFlow{}, err
	}
	if r.f.open == nil {
		r.f.open = map[*spCursor]*spRows{}
	}
	r.f.open[c] = rows
	return spFlow{}, nil
}

var errNotOpen = mysql.NewError(1326, "Cursor is not open")

func (n *spClose) run(r *spRun) (spFlow, error) {
	if r.f.opened(r.s, n.cursor) == nil {
		return spFlow{}, errNotOpen
	}
	if n.cursor.spCursor != nil {
		delete(r.f.open, n.cursor.spCursor)
	} else {
		r.s.refs[r.f.value(n.cursor.slot).N] = nil
	}
	return spFlow{}, nil
}

func (n *spFetch) run(r *spRun) (spFlow, error) {
	c := r.f.opened(r.s, n.cursor)
	if c == nil {
		return spFlow{}, errNotOpen
	}
	r.s.forget()
	if c.columns != len(n.slots) {
		return spFlow{}, mysql.NewError(1328, "Incorrect number of FETCH variables")
	}
	if c.next == len(c.rows) {
		if c.over = true; n.quiet {
			return spFlow{}, nil
		}
		return spFlow{}, &mysql.MyError{Code: mysql.ER_SP_FETCH_NO_DATA, Message: noData, State: "02000"}
	}
	row := c.rows[c.next]
	c.next++
	c.fetched = true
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
		f.forgetArrays(s)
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
	if p := s.programs[key]; p != nil && !s.moved(p) {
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
		text, returns := "("+r.Params+")", "RETURNS"
		if isOracle(r.Mode) {
			returns = "RETURN"
		}
		if r.Kind == store.Function {
			text += " " + returns + " " + r.Returns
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
					p.expect(returns)
					p.result(r.Name)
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

// spTarget is where the value of an OUT parameter goes.
type spTarget struct {
	element *elementTarget
	slots   []int
	column  int // of the NEW row, or -1
	name    string
}

// targetOf returns where an argument for an OUT parameter is kept.
func (s *Session) targetOf(a ast.ExprNode, p *spProgram, i int) (t spTarget, err error) {
	t.column = -1
	bad := mysql.NewError(1414, "OUT or INOUT argument "+itoa(i+1)+" for routine "+p.name+" is not a variable or NEW pseudo-variable in BEFORE trigger")
	row := p.params[i].typ.record
	switch v := a.(type) {
	case *ast.VariableExpr:
		if row {
			return t, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
		}
		if !v.IsSystem && v.Value == nil {
			t.name = v.Name
			return t, nil
		}
	case *ast.RowExpr:
		for _, f := range v.Values {
			c, isColumn := f.(*ast.ColumnNameExpr)
			if !isColumn || s.names == nil {
				return t, bad
			}
			slot, known, err := s.names.field(c.Name.Table.O, c.Name.Name.O)
			if !known || err != nil {
				return t, cmp.Or[error](err, bad)
			}
			t.slots = append(t.slots, slot)
		}
		if row && len(t.slots) == len(p.params[i].slots) {
			return t, nil
		}
		return t, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(p.params[i].slots))
	case *ast.FuncCallExpr:
		if s.names == nil {
			break
		}
		if t.element, err = s.elementOf(v); t.element != nil || err != nil {
			return t, err
		}
	case *ast.ColumnNameExpr:
		if s.names == nil {
			break
		}
		switch n := v.Name; {
		case strings.EqualFold(n.Table.O, "NEW") && s.names.table != nil && s.names.timing == "BEFORE":
			if t.column = s.names.table.Column(n.Name.O); t.column >= 0 {
				return t, nil
			}
		case n.Table.O == "":
			if slot, known := s.names.slot(n.Name.O); known && !row {
				t.slots = []int{slot}
				return t, nil
			}
		default:
			if slot, known, err := s.names.field(n.Table.O, n.Name.O); known && err == nil && !row {
				t.slots = []int{slot}
				return t, nil
			}
		}
	}
	return t, bad
}

// keep puts the values of an OUT parameter where they belong.
func (t spTarget) keep(r *spRun, vals []store.Value) error {
	switch {
	case t.element != nil:
		e := t.element
		key, err := r.s.keyNow(e.key)
		if err != nil {
			return err
		}
		return r.put(e.slot, e.name, e.array, key, e.field, vals)
	case t.column >= 0:
		r.f.new[t.column] = vals[0]
	case len(t.slots) > 0:
		for i, slot := range t.slots {
			if err := r.assign(slot, vals[i]); err != nil {
				return err
			}
		}
	default:
		r.s.setUserVar(t.name, vals[0])
	}
	return nil
}

// defaults sets the parameters for which there is no argument.
func (r *spRun) defaults(given int) error {
	before := r.s.frame
	r.s.frame = r.f
	defer func() { r.s.frame = before }()
	for _, p := range r.f.params[min(given, len(r.f.params)):] {
		if p.value == nil {
			return wrongCount(r.f.kind, r.f.name, len(r.f.params), given)
		}
		if _, err := p.value.run(r); err != nil {
			return bare(err)
		}
	}
	return nil
}

// countArguments checks how many there are.
func (p *spProgram) countArguments(n int) error {
	if n > len(p.params) || n < len(p.params) && p.params[n].value == nil {
		return wrongCount(p.kind, p.name, len(p.params), n)
	}
	return nil
}

// call runs a stored procedure.
func (s *Session) call(x *ast.CallStmt) (*mysql.Result, error) {
	schema, name := x.Procedure.Schema.O, x.Procedure.FnName.O
	if schema == "" && s.schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	to, err := s.findRoutine(c, s.accessIn(c), store.Procedure, schema, name)
	if err != nil {
		return nil, err
	}
	def, p := to.def, to.prog
	args := x.Procedure.Args
	if err := p.countArguments(len(args)); err != nil {
		return nil, err
	}
	if limit, err := s.number("max_sp_recursion_depth"); err != nil {
		return nil, err
	} else if n := s.running(store.Procedure + " " + strings.ToLower(p.name)); n > int(limit) {
		return nil, mysql.NewError(1456, "Recursive limit "+itoa(int(limit))+" (as set by the max_sp_recursion_depth variable) was exceeded for routine "+name)
	} else if n > 0 { // needs statements of its own
		if p, err = to.another(s); err != nil {
			return nil, err
		}
	}
	f := &spFrame{spProgram: p}
	f.start()
	targets, using := make([]spTarget, len(args)), s.using
	s.using = nil
	outer, own := &spRun{s, s.frame}, &spRun{s, f}
	for i, a := range args {
		if p.params[i].mode != "IN" {
			if targets[i], err = s.targetUsing(using, a, p, i); err != nil {
				return nil, err
			}
		}
		if p.params[i].mode == "OUT" {
			continue
		}
		var vals []store.Value
		if p.params[i].typ.record {
			vals, err = s.rowOfArgument(a, len(p.params[i].slots))
		} else {
			err = s.compute([]ast.ExprNode{a}, func(v []store.Value) { vals = v[:1] })
		}
		if err != nil {
			return nil, err
		}
		for j, slot := range p.params[i].slots {
			if err := own.assign(slot, vals[j]); err != nil {
				return nil, err
			}
		}
	}
	if p.pack != nil {
		if err := p.pack.begin(s, nil); err != nil {
			return nil, err
		}
	}
	if s.frame == nil {
		defer func() { s.refs = nil }()
	}
	leave, err := s.within(f, def.Schema, def.Mode, definerOf(def))
	if err != nil {
		return nil, err
	}
	if err := s.mayKnow(p.anchors); err != nil {
		leave()
		return nil, err
	}
	s.diag, s.past = nil, diagnostic{}
	if def.Language != "" {
		err = s.callScript(def, f)
	} else if err = own.defaults(len(args)); err == nil {
		_, err = own.exec(p.body)
	}
	leave()
	if err != nil {
		return nil, bare(err)
	}
	for i, t := range targets {
		if p.params[i].mode == "IN" {
			continue
		}
		vals := make([]store.Value, len(p.params[i].slots))
		for j, slot := range p.params[i].slots {
			vals[j] = f.vals[slot]
		}
		if err := t.keep(outer, vals); err != nil {
			return nil, err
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
		if err := s.mayChange(p, st.exclusive); err != nil {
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
	on := s.session
	schema, names := on.schema, on.names
	on.schema, on.names = s.schema, s.names
	defer func() { on.schema, on.names = schema, names }()
	to, err := on.findRoutine(s.catalog, s.access, store.Function, x.Schema.O, x.FnName.O)
	if err != nil || to == nil {
		return nil, err
	}
	def, p := to.def, to.prog
	if err := p.countArguments(len(x.Args)); err != nil {
		return nil, err
	}
	if p.row != nil && !on.returnsRow {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	type argument struct {
		slots []int
		*expr
		row bool // it calls a function that returns one
	}
	var args []argument
	var deps uint64
	add := func(slots []int, row bool, x ast.ExprNode) error {
		before := on.returnsRow
		on.returnsRow = row
		e, err := s.compile(x)
		on.returnsRow = before
		if err != nil {
			return err
		}
		if row && e.typ != rowType {
			return mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(slots))
		}
		deps |= e.deps
		args = append(args, argument{slots, e, row})
		return nil
	}
	targets := make([]*spTarget, len(x.Args))
	for i, a := range x.Args {
		param := p.params[i]
		if param.mode != "IN" {
			if !on.assigning && !on.mayStore {
				return nil, mysql.NewError(4187, "OUT or INOUT argument "+itoa(i+1)+" for function "+def.Name+" is not allowed here")
			}
			t, err := on.targetOf(a, p, i)
			if err != nil {
				return nil, err
			}
			if t.element != nil {
				return nil, unsupported("an element of an array for an OUT parameter of a function")
			}
			targets[i] = &t
		}
		if !param.typ.record {
			if err := add(param.slots, false, a); err != nil {
				return nil, err
			}
			continue
		}
		for {
			inner, isParen := a.(*ast.ParenthesesExpr)
			if !isParen {
				break
			}
			a = inner.Expr
		}
		row, isRow := a.(*ast.RowExpr)
		if v, isValue := a.(ast.ValueExpr); isValue && v.GetValue() == nil {
			continue
		} else if f, isCall := a.(*ast.FuncCallExpr); isCall {
			if err := add(param.slots, true, f); err != nil {
				return nil, err
			}
			continue
		} else if q, isQuery := a.(*ast.SubqueryExpr); isQuery {
			fields, err := s.rowSubquery(q)
			if err != nil {
				return nil, err
			}
			if len(fields) != len(param.slots) {
				return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(param.slots))
			}
			for j, f := range fields {
				deps |= f.deps
				args = append(args, argument{param.slots[j : j+1], f, false})
			}
			continue
		}
		if !isRow || len(row.Values) != len(param.slots) {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(param.slots))
		}
		for j, v := range row.Values {
			if err := add(param.slots[j:j+1], false, v); err != nil {
				return nil, err
			}
		}
	}
	t := columnType(p.returns)
	t.notNull = false
	if p.row != nil {
		t = rowType
	}
	script := def.Language != ""
	s.calls = s.calls || !script || !def.Deterministic
	e := &expr{typ: t, src: -1, deps: deps, eval: func(e *env) (store.Value, error) {
		if script {
			vals := make([]store.Value, len(args))
			for i, a := range args {
				var err error
				if vals[i], err = a.eval(e); err != nil {
					return store.Value{}, err
				}
			}
			return e.scriptCall(def, p, vals)
		}
		f := &spFrame{spProgram: p}
		f.start()
		r := &spRun{on, f}
		for _, a := range args {
			v, err := a.eval(e)
			if err != nil {
				return store.Value{}, err
			}
			vals := []store.Value{v}
			if a.row {
				if vals = on.returned; len(vals) != len(a.slots) {
					return store.Value{}, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(a.slots))
				}
			}
			for i, slot := range a.slots {
				if err := r.assign(slot, vals[i]); err != nil {
					return store.Value{}, err
				}
			}
		}
		v, err := e.function(def, f, len(x.Args))
		if err != nil {
			return v, err
		}
		if p.row != nil {
			on.returned = f.fields
		}
		for i, t := range targets {
			if t == nil {
				continue
			}
			out := make([]store.Value, len(p.params[i].slots))
			for j, slot := range p.params[i].slots {
				out[j] = f.vals[slot]
			}
			if err := t.keep(&spRun{on, e.frame}, out); err != nil {
				return v, err
			}
		}
		return v, nil
	}}
	if !def.Deterministic && (s.clause == "where clause" || s.clause == "on clause") {
		e.deps |= perRow
	}
	return e, nil
}

// errTrial stops trials, for example of the optimizer on sampled rows, which
// must not have effects and have no transaction.
var errTrial = errors.New("a variable or function of a stored program in a trial")

// function runs a stored function whose first arguments are set.
func (x *execution) function(def *store.Routine, f *spFrame, given int) (store.Value, error) {
	s := x.session
	if x.trial {
		return store.Value{}, errTrial
	}
	if s.running(store.Function+" "+strings.ToLower(f.name)) > 0 {
		return store.Value{}, mysql.NewError(1424, "Recursive stored functions and triggers are not allowed.")
	}
	if f.pack != nil {
		if err := f.pack.begin(s, x); err != nil {
			return store.Value{}, err
		}
	}
	if given < len(f.params) {
		if err := (&spRun{s, f}).defaults(given); err != nil {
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
	if err := s.mayKnow(f.anchors); err != nil {
		return spFlow{}, err
	}
	s.diag = nil
	flow, err := (&spRun{s, f}).exec(f.body)
	return flow, bare(err)
}
