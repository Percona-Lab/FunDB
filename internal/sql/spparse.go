package sql

import (
	"cmp"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file parses stored programs: procedures, functions and triggers. The
// parser library knows only some of their statements, so that this is a parser
// of its own for everything around the expressions and SQL statements in them.

// spProgram is a parsed stored program.
type spProgram struct {
	name    string // schema.name
	kind    string // PROCEDURE, FUNCTION, TRIGGER or PACKAGE BODY
	params  []spParam
	vars    []*store.Column // of all blocks; those of the parameters come first
	returns *store.Column
	result  spType               // of a function
	row     *spType              // the same if it is a row
	cursors map[int]bool         // variables that are SYS_REFCURSOR
	arrays  map[int]*spArrayType // variables that are arrays
	anchors []spAnchor
	pack    *spPackage // that the program is in
	body    spNode
	table   *store.Table // of a trigger
	timing  string
	event   string
}

type spParam struct {
	name  string
	mode  string // IN, OUT or INOUT
	typ   spType
	slots []int
	value spNode // sets the default
	text  string // of the default
}

// spScope holds the names that are visible at some point of a program.
type spScope struct {
	*spProgram
	up      *spScope
	slots   map[string]int
	conds   map[string]*spCondition
	cursors map[string]*spCursor
	records map[string]*spRecord
	types   map[string]*spType
	label   *spLabel
	handler bool // the body of a handler, which cannot leave the blocks around it
}

type spLabel struct {
	name    string
	loop    bool
	program bool // it is the name of the program
}

func (n *spScope) slot(name string) (int, bool) {
	name = strings.ToLower(name)
	for own := n; n != nil; n = n.up {
		if i, found := n.slots[name]; found {
			return n.seenFrom(own, i), true
		}
		if n.records[name] != nil {
			return 0, false
		}
	}
	return 0, false
}

// spCondition is what a handler is for.
type spCondition struct {
	code  uint16 // or 0
	state string // SQLSTATE, or
	class string // SQLWARNING, NOT FOUND, SQLEXCEPTION or OTHERS
	name  string
	own   bool // an EXCEPTION of the program, which is only equal to itself
}

type spCursor struct {
	name   string
	names  *spScope // with the parameters
	params []int    // slots
	sql    *spSQL
}

// spCursorRef is a cursor or a variable that holds one.
type spCursorRef struct {
	*spCursor
	slot int
}

type spHandler struct {
	exit  bool
	conds []*spCondition
	body  spNode
}

// The nodes of a program. See sprun.go for what they do.
type (
	spNode interface {
		run(r *spRun) (spFlow, error)
	}
	spBlock struct {
		label    *spLabel
		init     []spInit
		cursors  []*spCursor
		handlers []*spHandler
		body     []spNode
	}
	spSQL struct {
		text   string
		names  *spScope
		limits []int // slots of the variables after LIMIT
		st     *statement
	}
	spExpr struct {
		text   string
		names  *spScope
		limits []int
		st     *statement
		row    bool // it is a row with
		fields int  // so many values
		loose  bool // it is not known how many
		query  bool // that a query returns, or
		single bool // that are not in the text
	}
	spInit struct {
		slots []int
		value spNode // DEFAULT, or nil
	}
	spSet struct {
		slot   int // or
		column int // of the NEW row, -1 if it is a variable
		value  *spExpr
		bound  bool // of a FOR: cannot be NULL
	}
	spSets []spNode
	spIf   struct {
		conds []*spExpr
		then  [][]spNode
		other []spNode
		found bool // a CASE without ELSE fails if nothing matches
	}
	spLoop struct {
		label         *spLabel
		before, after *spExpr // WHILE, UNTIL
		body          []spNode
		step          spNode // of a FOR, after each round
	}
	spJump struct {
		kind  byte
		label *spLabel
	}
	spReturn struct{ value *spExpr } // nil for a procedure
	spOpen   struct {
		cursor spCursorRef
		args   []*spExpr
		query  *spSQL // of a SYS_REFCURSOR
	}
	spClose struct{ cursor spCursorRef }
	spFetch struct {
		cursor spCursorRef
		slots  []int
		quiet  bool // no error at the end
	}
	// spEach is a FOR over the rows of a query or cursor.
	spEach struct {
		label  *spLabel
		cursor *spCursor
		args   []*spExpr
		slots  []int
		body   []spNode
	}
	spRaise  struct{ cond *spCondition }
	spSignal struct {
		again bool // RESIGNAL
		cond  *spCondition
		items map[string]*spExpr
	}
	spDiagnostics struct {
		stacked bool
		number  *spExpr // of a condition, or nil
		items   []spItem
	}
	spItem struct {
		target string
		slot   int
		name   string
	}
	spNothing struct{}
)

type spParser struct {
	s     *Session
	text  string
	toks  []token
	i     int
	prog  *spProgram
	names *spScope
	// returned tells that a RETURN was seen.
	returned bool
	// creating tells that the program is only checked, so that tables may be missing.
	creating bool
	places   []int // the lists of statements around this place
	lastList int
	marks    []spMarked
	gotos    []spGoto
	hidden   int // variables without a name in the text, see intoElements
}

// spError carries an error out of the parser.
type spError struct{ error }

func newSpParser(s *Session, text string) *spParser {
	p := &spParser{s: s, text: text}
	l := &lexer{text: text, mode: s.modes.parser, own: true}
	for {
		t := l.next()
		p.toks = append(p.toks, t)
		if t.kind == 0 {
			return p
		}
	}
}

// parse runs fn, which may fail by panicking with an spError.
func (p *spParser) parse(fn func()) (err error) {
	defer func() {
		if r := recover(); r != nil {
			e, isError := r.(spError)
			if !isError {
				panic(r)
			}
			err = e.error
		}
	}()
	fn()
	return nil
}

func (p *spParser) fail(err error) { panic(spError{err}) }

func (p *spParser) failWith(code uint16, message string) { p.fail(mysql.NewError(code, message)) }

func syntaxError(near string) error {
	if len(near) > 80 {
		near = near[:80]
	}
	return mysql.NewError(mysql.ER_PARSE_ERROR, "You have an error in your SQL syntax; check the manual that corresponds to your MySQL server version for the right syntax to use near '"+near+"' at line 1")
}

func (p *spParser) syntax() { p.fail(syntaxError(p.text[p.peek().at:])) }

func (p *spParser) at(i int) token { return p.toks[min(p.i+i, len(p.toks)-1)] }
func (p *spParser) peek() token    { return p.at(0) }

func (p *spParser) next() token {
	t := p.peek()
	if t.kind != 0 {
		p.i++
	}
	return t
}

func (t token) isOne(words ...string) bool {
	return slices.ContainsFunc(words, t.is)
}

// accept skips the words if all of them come next.
func (p *spParser) accept(words ...string) bool {
	for i, w := range words {
		if t := p.at(i); !t.is(w) && (t.kind != 'c' || t.text != w) {
			return false
		}
	}
	p.i += len(words)
	return true
}

func (p *spParser) expect(words ...string) {
	for _, w := range words {
		if !p.accept(w) {
			p.syntax()
		}
	}
}

func (t token) name() string {
	if t.kind == 'q' {
		return strings.ReplaceAll(t.text[1:len(t.text)-1], t.text[:1]+t.text[:1], t.text[:1])
	}
	return t.text
}

func (p *spParser) name() string {
	t := p.next()
	if t.kind != 'w' && t.kind != 'q' {
		p.i--
		p.syntax()
	}
	return t.name()
}

func (p *spParser) shortName() string {
	name := p.name()
	if tooLong(name) {
		p.fail(mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, name))
	}
	return name
}

// qualified reads [schema.]name.
func (p *spParser) qualified() (schema, name string) {
	name = p.shortName()
	if p.accept(".") {
		return name, p.shortName()
	}
	if schema = p.s.schema; schema == "" {
		p.fail(mysql.NewDefaultError(mysql.ER_NO_DB_ERROR))
	}
	return schema, name
}

func (p *spParser) quoted() string {
	t := p.next()
	if t.kind != 's' {
		p.i--
		p.syntax()
	}
	if t.text[0] == '$' {
		text, ok := undollared(t.text)
		if !ok {
			p.i--
			p.syntax()
		}
		return text
	}
	v, err := p.s.evaluateText(t.text)
	if err != nil {
		p.fail(err)
	}
	return v.String()
}

// until returns the text up to one of the words, or characters, that is not
// within parentheses or a CASE expression.
func (p *spParser) until(stop ...string) string {
	start, depth, cases := p.peek().at, 0, 0
	for {
		t := p.peek()
		if depth == 0 && cases == 0 && (t.isOne(stop...) || t.kind == 'c' && slices.Contains(stop, t.text)) || t.kind == 0 || t.text == ";" && t.kind == 'c' {
			text := strings.TrimSpace(p.text[start:t.at])
			if text == "" {
				p.syntax()
			}
			return text
		}
		switch {
		case t.kind == 'c' && t.text == "(":
			depth++
		case t.kind == 'c' && t.text == ")":
			depth--
		case t.is("CASE"):
			cases++
		case t.is("END") && cases > 0:
			cases--
		}
		p.i++
	}
}

func (p *spParser) expr(stop ...string) *spExpr {
	e := &spExpr{text: p.until(stop...), names: p.names}
	p.cursorsIn(e.text)
	if _, err := e.statement(p.s); err != nil {
		p.fail(err)
	}
	return e
}

// cursorsIn checks that the cursors exist whose attributes a statement uses.
func (p *spParser) cursorsIn(text string) {
	if !p.oracle() || !strings.Contains(text, "%") {
		return
	}
	t := tokensOf(text, p.s.modes.parser)
	for i := 1; i+1 < len(t.list); i++ {
		if c := t.list[i-1]; t.at(i, "%") && t.list[i+1].isOne("FOUND", "NOTFOUND", "ISOPEN", "ROWCOUNT") && (c.kind == 'w' || c.kind == 'q') && !c.is("SQL") && p.names.cursor(c.name()) == nil {
			if slot, found := p.names.slot(c.name()); !found || !p.names.isCursor(slot) {
				p.failWith(1324, "Undefined CURSOR: "+c.name())
			}
		}
	}
}

// typeText reads a data type.
func (p *spParser) typeText() string {
	start := p.peek().at
	first := p.next()
	if first.kind != 'w' {
		p.i--
		p.syntax()
	}
	if first.is("DOUBLE") {
		p.accept("PRECISION")
	}
	if first.is("LONG") {
		_ = p.accept("VARCHAR") || p.accept("VARBINARY")
	}
	if first.is("NATIONAL") || first.is("CHARACTER") || first.is("CHAR") || first.is("NCHAR") {
		_ = p.accept("CHARACTER") || p.accept("CHAR") || p.accept("VARCHAR")
		p.accept("VARYING")
	}
	if p.peek().text == "(" {
		for p.peek().text != ")" {
			if p.next().kind == 0 {
				p.syntax()
			}
		}
		p.i++
	}
	for {
		t := p.peek()
		switch {
		case t.isOne("UNSIGNED", "SIGNED", "ZEROFILL", "BINARY", "ASCII", "UNICODE", "BYTE"):
			p.i++
		case t.isOne("CHARSET", "COLLATE"):
			p.i += 2
		case t.is("CHARACTER") && p.at(1).is("SET"):
			p.i += 3
		default:
			return strings.TrimSpace(p.text[start:t.at])
		}
	}
}

// columnOfType returns a column with a type that is given as text.
func (s *Session) columnOfType(name, text string) (*store.Column, error) {
	create := "CREATE TABLE t (" + quoteName(name) + " " + text + ")"
	var n ast.StmtNode
	var err error
	if s.modes.oracle {
		err = syntaxError(text) // where the types have other names
	} else {
		n, err = s.parser.ParseOneStmt(create)
	}
	if err != nil {
		if changed, _, wrong := rewrite(create, s.modes.parser); wrong == nil && changed != create {
			if again, e := s.parser.ParseOneStmt(changed); e == nil {
				n, err = again, nil
			}
		} else if wrong != nil {
			return nil, wrong
		} else if s.modes.oracle {
			n, err = s.parser.ParseOneStmt(create)
		}
	}
	if err != nil {
		return nil, parseError(text, err)
	}
	x, isCreate := n.(*ast.CreateTableStmt)
	if !isCreate || len(x.Cols) != 1 {
		return nil, syntaxError(text)
	}
	c, _, _, err := s.columnDef(x.Cols[0], &design{collation: s.defaultCollation()})
	return c, err
}

func (p *spParser) push() {
	p.names = &spScope{spProgram: p.prog, up: p.names, slots: map[string]int{}}
}

func (p *spParser) pop() { p.names = p.names.up }

func (p *spParser) declare(c *store.Column) int {
	key := strings.ToLower(c.Name)
	if _, twice := p.names.slots[key]; twice {
		p.failWith(1331, "Duplicate variable: "+c.Name)
	}
	p.prog.vars = append(p.prog.vars, c)
	p.names.slots[key] = len(p.prog.vars) - 1
	return len(p.prog.vars) - 1
}

// parameters reads the list in parentheses and returns its text.
func (p *spParser) parameters() string {
	p.expect("(")
	start := p.peek().at
	for !p.accept(")") {
		mode := ""
		direction := func() {
			switch {
			case mode != "":
			case p.accept("IN", "OUT"), p.accept("INOUT"):
				mode = "INOUT"
			case p.accept("IN"):
				mode = "IN"
			case p.accept("OUT"):
				mode = "OUT"
			}
			if mode != "" && p.prog.kind == store.Function && !p.s.maria() && !p.oracle() {
				p.i--
				p.syntax()
			}
		}
		if !p.oracle() {
			direction()
		}
		name := p.shortName()
		if p.oracle() {
			if direction(); p.peek().is("NOCOPY") && (p.at(1).kind == 'w' || p.at(1).kind == 'q') {
				p.i++
			}
		}
		mode = cmp.Or(mode, "IN")
		t := p.dataType(true)
		if t.array != nil {
			p.fail(illegalFor("associative_array", "<routine parameter>"))
		}
		_, twice := p.names.slots[strings.ToLower(name)]
		if twice || p.names.records[strings.ToLower(name)] != nil {
			p.failWith(1330, "Duplicate parameter: "+name)
		}
		param := spParam{name: name, mode: mode, typ: t}
		assigned := p.oracle() && p.peek().text == ":"
		if assigned {
			p.assign()
		}
		if assigned || p.accept("DEFAULT") {
			if mode != "IN" {
				p.failWith(1230, "Variable '"+name+"' doesn't have a default value")
			}
			g := spGroup{slots: make([]int, max(1, len(t.fields))), row: t.record, loose: t.loose}
			from := p.i
			p.before(nil, func() { param.value = p.setTo(g, ",", ")") })
			param.text = p.text[p.toks[from].at : p.at(-1).at+len(p.at(-1).text)]
		} else if n := len(p.prog.params); n > 0 && p.prog.params[n-1].value != nil {
			if mode == "IN" {
				p.failWith(1230, "Variable '"+name+"' doesn't have a default value")
			}
			p.fail(unsupported("a parameter without a default after one that has one"))
		}
		param.slots = p.define(name, t)
		switch x := param.value.(type) {
		case *spSet:
			x.slot = param.slots[0]
		case *spSetRow:
			x.group.slots = param.slots
		}
		p.prog.params = append(p.prog.params, param)
		if p.peek().text != ")" {
			p.expect(",")
		} else if p.at(-1).text == "," {
			p.syntax()
		}
	}
	return p.text[start:p.at(-1).at]
}

// result reads the type that a function returns, and returns its text.
func (p *spParser) result(name string) string {
	t := p.dataType(true)
	if t.array != nil {
		p.fail(illegalFor("associative_array", "RETURN"))
	}
	p.prog.result = t
	if t.record {
		p.prog.row = &p.prog.result
		p.prog.returns = p.scalar("INT").column
		return t.shown(p)
	}
	c := *t.column
	c.Name = name
	p.prog.returns = &c
	if t.what != "" {
		return t.shown(p)
	}
	text := columnTypeName(&c)
	if (c.Type.IsText() || c.Type.IsList()) && !c.Binary {
		if text += " CHARSET " + charsetName; c.Collation != store.IgnoreCase {
			text += " COLLATE " + c.Collation.String()
		}
	}
	return text
}

// labels finds a label that LEAVE or ITERATE can go to.
func (n *spScope) labelled(name string) *spLabel {
	for ; n != nil && !n.handler; n = n.up {
		if n.label != nil && strings.EqualFold(n.label.name, name) {
			return n.label
		}
	}
	return nil
}

// body reads the statement that a program consists of.
func (p *spParser) body() string {
	start := p.peek().at
	if p.oracle() && p.prog.name != "" && p.prog.kind != "TRIGGER" {
		if !p.accept("IS") {
			p.expect("AS")
		}
		p.prog.body = p.oracleBody()
	} else {
		p.prog.body = p.statement()
	}
	p.resolve()
	end := p.peek()
	if end.kind != 0 && end.text != ";" {
		p.syntax()
	}
	if p.prog.kind == store.Function && !p.returned {
		p.failWith(1320, "No RETURN found in FUNCTION "+p.prog.name)
	}
	return strings.TrimRight(p.text[start:end.at], " \t\r\n")
}

func (p *spParser) list(stop ...string) (out []spNode) {
	p.lastList++
	p.places = append(p.places, p.lastList)
	defer func() { p.places = p.places[:len(p.places)-1] }()
	for !p.peek().isOne(stop...) {
		if p.peek().kind == 0 {
			p.syntax()
		}
		label := ""
		for p.oracle() {
			name, found := p.angled()
			if !found {
				break
			}
			label = name
			out = append(out, p.mark(name))
		}
		if label != "" && p.peek().isOne("BEGIN", "DECLARE", "LOOP", "WHILE", "FOR") {
			out = append(out, p.compound(&spLabel{name: label}, true))
		} else {
			out = append(out, p.statement())
		}
		p.expect(";")
	}
	return out
}

func (p *spParser) statement() spNode {
	t := p.peek()
	var label *spLabel
	if !p.oracle() && t.kind != 's' && p.at(1).text == ":" && p.at(1).kind == 'c' && p.at(2).text != "=" {
		label = &spLabel{name: t.name()}
		p.i += 2
		if t = p.peek(); !t.isOne("BEGIN", "LOOP", "WHILE", "REPEAT", "FOR") {
			p.syntax()
		}
	}
	if p.oracle() && label == nil {
		if n := p.oracleStatement(); n != nil {
			return n
		}
	}
	return p.compound(label, true)
}

// compound reads a statement that can have a label. late tells that it may be parsed
// later, see orLate.
func (p *spParser) compound(label *spLabel, late bool) spNode {
	if late && len(p.places) > 0 && p.peek().isOne("BEGIN", "DECLARE", "FOR") {
		return p.orLate(label, func() spNode { return p.compound(label, false) })
	}
	t := p.peek()
	if label != nil && label.name != "" && p.names.labelled(label.name) != nil {
		p.failWith(1309, "Redefining label "+label.name)
	}
	if t.isOne("BEGIN", "LOOP", "WHILE", "REPEAT", "FOR") || t.is("DECLARE") && p.oracle() {
		if label == nil {
			label = &spLabel{}
		}
		label.loop = !t.isOne("BEGIN", "DECLARE")
		p.push()
		p.names.label = label
		defer p.pop()
		if p.oracle() && !label.loop {
			return p.oracleBlock(label)
		}
	}
	// What stands before and after the statements of a loop.
	open, end := "DO", ""
	if p.oracle() {
		open, end = "LOOP", "LOOP"
	}
	switch strings.ToUpper(t.text) {
	case "BEGIN":
		p.i++
		return p.block(label)
	case "LOOP":
		p.i++
		n := &spLoop{label: label, body: p.list("END")}
		p.expect("END", "LOOP")
		p.endLabel(label)
		return n
	case "WHILE":
		p.i++
		n := &spLoop{label: label, before: p.expr(open)}
		p.expect(open)
		n.body = p.list("END")
		p.expect("END", cmp.Or(end, "WHILE"))
		p.endLabel(label)
		return n
	case "FOR":
		p.i++
		return p.forLoop(label, open, cmp.Or(end, "FOR"))
	case "REPEAT":
		p.i++
		n := &spLoop{label: label, body: p.list("UNTIL")}
		p.expect("UNTIL")
		n.after = p.expr("END")
		p.expect("END", "REPEAT")
		p.endLabel(label)
		return n
	case "IF":
		p.i++
		n := &spIf{}
		for {
			n.conds = append(n.conds, p.expr("THEN"))
			p.expect("THEN")
			if p.oracle() {
				n.then = append(n.then, p.list("ELSIF", "ELSE", "END"))
			} else {
				n.then = append(n.then, p.list("ELSEIF", "ELSE", "END"))
			}
			if !p.accept("ELSEIF") && !p.accept("ELSIF") {
				break
			}
		}
		if p.accept("ELSE") {
			n.other = p.list("END")
		}
		p.expect("END", "IF")
		n.found = true
		return n
	case "CASE":
		p.i++
		n, operand := &spIf{}, ""
		if !p.peek().is("WHEN") {
			operand = p.until("WHEN")
		}
		for p.accept("WHEN") {
			text := p.until("THEN")
			if operand != "" {
				text = "(" + operand + ") = (" + text + ")"
			}
			e := &spExpr{text: text, names: p.names}
			if _, err := e.statement(p.s); err != nil {
				p.fail(err)
			}
			n.conds = append(n.conds, e)
			p.expect("THEN")
			n.then = append(n.then, p.list("WHEN", "ELSE", "END"))
		}
		if len(n.conds) == 0 {
			p.syntax()
		}
		if n.found = p.accept("ELSE"); n.found {
			n.other = p.list("END")
		}
		p.expect("END", "CASE")
		return n
	case "LEAVE", "ITERATE":
		p.i++
		name := p.name()
		to := p.names.labelled(name)
		if to == nil || t.is("ITERATE") && !to.loop {
			p.failWith(1308, strings.ToUpper(t.text)+" with no matching label: "+name)
		}
		return &spJump{kind: strings.ToLower(t.text)[0], label: to}
	case "RETURN":
		if p.oracle() && p.prog.kind == store.Procedure && p.at(1).text == ";" {
			p.i++
			return &spReturn{}
		}
		if p.prog.kind != store.Function {
			p.failWith(1313, "RETURN is only allowed in a FUNCTION")
		}
		p.i++
		p.returned = true
		if r := p.prog.row; r != nil {
			return &spReturn{p.setTo(spGroup{slots: make([]int, len(r.fields)), row: true, loose: r.loose}, ";").(*spSetRow).value}
		}
		return &spReturn{p.expr(";")}
	case "OPEN":
		p.i++
		n := &spOpen{cursor: p.cursorRef()}
		if n.cursor.spCursor != nil {
			n.args = p.cursorArgs(n.cursor.spCursor)
			return n
		}
		p.expect("FOR")
		if !p.isQuery(p.peek()) {
			p.fail(unsupported("OPEN for a prepared statement"))
		}
		n.query = p.sqlText(p.statementText(), true)
		if n.query.st.keeps() {
			p.failWith(1323, "Cursor SELECT must not have INTO")
		}
		return n
	case "CLOSE":
		p.i++
		return &spClose{p.cursorRef()}
	case "FETCH":
		p.i++
		if p.accept("NEXT") {
			p.expect("FROM")
		} else {
			p.accept("FROM")
		}
		n := &spFetch{cursor: p.cursorRef(), quiet: p.oracle()}
		p.expect("INTO")
		n.slots, _ = p.targets()
		return n
	case "SIGNAL", "RESIGNAL":
		p.i++
		return p.signal(t.is("RESIGNAL"))
	case "GET":
		if p.at(1).isOne("DIAGNOSTICS", "CURRENT", "STACKED") {
			p.i++
			return p.diagnostics()
		}
	case "SET":
		return p.set()
	case "DECLARE", "END", "ELSE", ";", "":
		p.syntax()
	}
	return p.sql()
}

// forLoop reads MariaDB's FOR i IN [REVERSE] from .. to DO ... END FOR, or Oracle's
// that ends with LOOP ... END LOOP. See eachRow for queries and cursors.
func (p *spParser) forLoop(label *spLabel, open, end string) spNode {
	name := p.shortName()
	p.expect("IN")
	down := p.accept("REVERSE")
	at, begin := p.peek().at, p.i
	text := p.until(open)
	from, to := "", ""
	for i, depth := at, 0; i < at+len(text); i++ {
		switch c := p.text[i]; {
		case c == '\'' || c == '"' || c == '`':
			l := &lexer{text: p.text, at: i, mode: p.s.modes.parser}
			l.quoted(c)
			i = l.at - 1
		case c == '(':
			depth++
		case c == ')':
			depth--
		case depth == 0 && strings.HasPrefix(p.text[i:], ".."):
			from, to = p.text[at:i], p.text[i+2:at+len(text)]
			i = at + len(text)
		}
	}
	if from == "" && to == "" && !down {
		p.i = begin
		return p.eachRow(label, name, open, end)
	}
	if strings.TrimSpace(from) == "" || strings.TrimSpace(to) == "" {
		p.syntax()
	}
	p.expect(open)
	expr := func(text string) *spExpr {
		e := &spExpr{text: text, names: p.names}
		if _, err := e.statement(p.s); err != nil {
			p.fail(err)
		}
		return e
	}
	number := func(name string) *store.Column {
		c, err := p.s.columnOfType(name, "BIGINT")
		if err != nil {
			p.fail(err)
		}
		return c
	}
	first, last := expr(from), expr(to)
	const limit = "for limit" // no name that a program could use without quotes
	b := &spBlock{label: &spLabel{}}
	compare, step := "<=", "+"
	if down {
		first, last, compare, step = last, first, ">=", "-"
	}
	i, till := p.declare(number(name)), p.declare(number(limit))
	b.init = []spInit{{[]int{i}, &spSet{slot: i, column: -1, value: first, bound: true}}, {[]int{till}, &spSet{slot: till, column: -1, value: last, bound: true}}}
	quoted := quoteName(name)
	n := &spLoop{label: label, before: expr(quoted + compare + quoteName(limit)), step: &spSet{slot: i, column: -1, value: expr(quoted + step + "1")}}
	n.body = p.list("END")
	p.expect("END", end)
	p.endLabel(label)
	b.body = []spNode{n}
	return b
}

func (p *spParser) endLabel(l *spLabel) {
	if t := p.peek(); t.kind == 'q' || t.kind == 'w' {
		if schema, name, _ := strings.Cut(p.prog.name, "."); l.program { // END [schema.]name
			given := t.name()
			if p.at(1).text == "." {
				given += "." + p.at(2).name()
				p.i += 2
			} else if p.prog.pack == nil {
				given = schema + "." + given
			} else {
				name = l.name
			}
			own := p.prog.name
			if p.prog.pack != nil {
				own = name
			}
			if !strings.EqualFold(given, own) {
				p.failWith(4083, "END identifier '"+given+"' does not match '"+own+"'")
			}
		} else if !strings.EqualFold(t.name(), l.name) {
			p.failWith(1310, "End-label "+t.name()+" without match")
		}
		p.i++
	}
}

func (p *spParser) variable(name string) int {
	slot, found := p.names.slot(name)
	if !found {
		p.failWith(1327, "Undeclared variable: "+name)
	}
	return slot
}

func (p *spParser) cursor() *spCursor {
	name := p.name()
	if c := p.names.cursor(name); c != nil {
		return c
	}
	p.failWith(1324, "Undefined CURSOR: "+name)
	return nil
}

// cursorRef reads the name of a cursor or of a variable that holds one.
func (p *spParser) cursorRef() spCursorRef {
	if p.names.cursor(p.peek().name()) == nil {
		if slot, found := p.names.slot(p.peek().name()); found && p.names.isCursor(slot) {
			p.i++
			return spCursorRef{slot: slot}
		}
	}
	return spCursorRef{spCursor: p.cursor()}
}

func (p *spParser) block(label *spLabel) *spBlock {
	b := &spBlock{label: label}
	p.declares(b)
	b.body = p.list("END")
	p.expect("END")
	p.endLabel(label)
	return b
}

// declares reads the DECLAREs of a block.
func (p *spParser) declares(b *spBlock) {
	n := p.names
	n.conds, n.cursors = map[string]*spCondition{}, map[string]*spCursor{}
	stage := 0 // variables and conditions, then cursors, then handlers
	order := func(at int) {
		if stage > at {
			if at == 0 {
				p.failWith(1337, "Variable or condition declaration after cursor or handler declaration")
			}
			p.failWith(1338, "Cursor declaration after handler declaration")
		}
		stage = at
	}
	for p.accept("DECLARE") {
		if t := p.peek(); t.isOne("CONTINUE", "EXIT", "UNDO") && p.at(1).is("HANDLER") {
			stage = 2
			b.handlers = append(b.handlers, p.handler(b))
			p.expect(";")
			continue
		} else if t.is("TYPE") && p.at(2).is("IS") && p.s.maria() {
			order(0)
			p.typeDefinition()
			p.expect(";")
			continue
		}
		names := []string{p.name()}
		switch {
		case p.accept("CONDITION", "FOR"):
			order(0)
			key := strings.ToLower(names[0])
			if n.conds[key] != nil {
				p.failWith(1332, "Duplicate condition: "+names[0])
			}
			n.conds[key] = p.condition(false)
		case p.peek().is("CURSOR"):
			order(1)
			p.i++
			c := p.newCursor(names[0])
			p.expect("FOR")
			p.cursorQuery(c)
			b.cursors = append(b.cursors, c)
		default:
			for p.accept(",") {
				names = append(names, p.name())
			}
			order(0)
			p.variables(b, names)
		}
		p.expect(";")
	}
}

// handler reads a handler after DECLARE.
func (p *spParser) handler(b *spBlock) *spHandler {
	h := &spHandler{exit: !p.next().is("CONTINUE")}
	p.expect("HANDLER", "FOR")
	for {
		p.addCondition(b, h, p.condition(true))
		if !p.accept(",") {
			break
		}
	}
	p.push()
	p.names.handler = true
	h.body = p.statement()
	p.pop()
	return h
}

// condition reads what a handler is for or, unless named is set, what a name
// stands for.
func (p *spParser) condition(named bool) *spCondition {
	t := p.peek()
	switch {
	case t.is("SQLSTATE"):
		p.i++
		p.accept("VALUE")
		state := p.quoted()
		if len(state) != 5 || strings.Trim(state, "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ") != "" || strings.HasPrefix(state, "00") {
			p.failWith(1407, "Bad SQLSTATE: '"+state+"'")
		}
		return &spCondition{state: state}
	case t.kind == 'w' && t.text[0] >= '0' && t.text[0] <= '9':
		n, err := strconv.ParseUint(t.text, 10, 16)
		if err != nil {
			p.syntax()
		}
		if n == 0 {
			p.failWith(1525, "Incorrect CONDITION value: '0'")
		}
		p.i++
		return &spCondition{code: uint16(n)}
	case !named:
		p.syntax()
	case t.is("SQLWARNING") || t.is("SQLEXCEPTION"):
		p.i++
		return &spCondition{class: strings.ToUpper(t.text)}
	case t.is("NOT") && p.at(1).is("FOUND"):
		p.i += 2
		return &spCondition{class: "NOT FOUND"}
	}
	name := p.name()
	return p.conditionNamed(name)
}

func (p *spParser) conditionNamed(name string) *spCondition {
	for n := p.names; n != nil; n = n.up {
		if c := n.conds[strings.ToLower(name)]; c != nil {
			return c
		}
	}
	if c := oracleConditions[strings.ToLower(name)]; c != nil && p.oracle() {
		return c
	}
	p.failWith(1319, "Undefined CONDITION: "+name)
	return nil
}

var signalItems = []string{"CLASS_ORIGIN", "SUBCLASS_ORIGIN", "MESSAGE_TEXT", "MYSQL_ERRNO", "CONSTRAINT_CATALOG", "CONSTRAINT_SCHEMA", "CONSTRAINT_NAME",
	"CATALOG_NAME", "SCHEMA_NAME", "TABLE_NAME", "COLUMN_NAME", "CURSOR_NAME"}

func (p *spParser) signal(again bool) spNode {
	n := &spSignal{again: again, items: map[string]*spExpr{}}
	switch t := p.peek(); {
	case t.is("SQLSTATE"):
		n.cond = p.condition(false)
	case (t.kind == 'w' || t.kind == 'q') && !t.is("SET"):
		if n.cond = p.conditionNamed(p.name()); n.cond.state == "" {
			p.failWith(1646, "SIGNAL/RESIGNAL can only use a CONDITION defined with SQLSTATE")
		}
	case !again:
		p.syntax()
	}
	if p.accept("SET") {
		for {
			t := p.next()
			name := strings.ToUpper(t.text)
			if !slices.Contains(signalItems, name) {
				p.i--
				p.syntax()
			}
			if n.items[name] != nil {
				p.failWith(1641, "Duplicate condition information item '"+name+"'")
			}
			p.expect("=")
			n.items[name] = p.expr(",", ";")
			if !p.accept(",") {
				break
			}
		}
	}
	return n
}

func (p *spParser) diagnostics() spNode {
	n := &spDiagnostics{stacked: p.accept("STACKED")}
	p.accept("CURRENT")
	p.expect("DIAGNOSTICS")
	known := []string{"NUMBER", "ROW_COUNT"}
	if p.accept("CONDITION") {
		t := p.next()
		n.number = &spExpr{text: t.text, names: p.names}
		if _, err := n.number.statement(p.s); err != nil || t.kind == 0 {
			p.i--
			p.syntax()
		}
		known = append(slices.Clone(signalItems), "RETURNED_SQLSTATE")
	}
	for {
		t := p.next()
		item := spItem{slot: -1}
		switch t.kind {
		case 'v':
			item.target = userName(t.text)
		case 'w', 'q':
			item.slot = p.variable(t.name())
		default:
			p.i--
			p.syntax()
		}
		p.expect("=")
		if item.name = strings.ToUpper(p.peek().text); !slices.Contains(known, item.name) {
			p.syntax()
		}
		p.i++
		n.items = append(n.items, item)
		if !p.accept(",") {
			return n
		}
	}
}

func userName(text string) string { return strings.Trim(strings.TrimPrefix(text, "@"), "`'\"") }

// set reads a SET statement, of which only the assignments to variables of the
// program are special.
func (p *spParser) set() spNode {
	start := p.i
	p.i++
	if t := p.peek(); t.isOne("NAMES", "CHARACTER", "CHARSET", "TRANSACTION", "PASSWORD", "ROLE", "DEFAULT", "RESOURCE") && p.at(1).text != "=" ||
		t.isOne("SESSION", "GLOBAL") && p.at(1).is("TRANSACTION") {
		p.i = start
		return p.sql()
	}
	var out spSets
	for {
		t := p.peek()
		if t.isOne("NEW", "OLD") && p.at(1).text == "." && p.prog.kind == "TRIGGER" {
			out = append(out, p.setNew(",", ";"))
			if !p.accept(",") {
				return out
			}
			continue
		}
		if g, found := p.target(); found {
			p.assign()
			out = append(out, p.setTo(g, ",", ";"))
			if !p.accept(",") {
				return out
			}
			continue
		}
		out = append(out, p.sqlText("SET "+p.until(",", ";"), false))
		if !p.accept(",") {
			return out
		}
	}
}

func (p *spParser) assign() {
	p.accept(":")
	p.expect("=")
}

// sql reads a statement that is executed as it is.
func (p *spParser) sql() spNode {
	text := p.statementText()
	if n := p.intoElements(text); n != nil {
		return n
	}
	return p.sqlText(text, false)
}

func (p *spParser) statementText() string {
	t := p.peek()
	start := t.at
	for p.peek().kind != 0 && p.peek().text != ";" {
		p.i++
	}
	return strings.TrimSpace(p.text[start:p.peek().at])
}

// free tells that the program is not run by a statement that uses tables, so that it can
// send results and commit.
func (p *spParser) free() bool {
	return p.prog.kind == store.Procedure || p.prog.kind == "" || p.prog.kind == packageBody
}

func (p *spParser) sqlText(text string, ofCursor bool) *spSQL {
	l := &lexer{text: text, mode: p.s.modes.parser}
	first, second := l.next(), l.next()
	inner := !p.free()
	commits := func() { p.failWith(1422, "Explicit or implicit commit is not allowed in stored function or trigger.") }
	switch word := strings.ToUpper(first.text); word {
	case "HANDLER", "HELP", "CHECK", "LOCK", "UNLOCK":
		p.failWith(1314, word+" is not allowed in stored procedures")
	case "FLUSH", "RESET":
		if inner {
			p.failWith(1336, word+" is not allowed in stored function or trigger")
		}
	case "OPTIMIZE", "REPAIR", "ANALYZE", "CHECKSUM", "LOAD", "CACHE":
		if inner && !(word == "LOAD" && second.is("DATA")) {
			p.failWith(1415, "Not allowed to return a result set from a "+strings.ToLower(p.prog.kind))
		}
	case "DROP", "ALTER":
		if what := strings.ToUpper(second.text); what == store.Procedure || what == store.Function {
			p.failWith(1357, "Can't drop or alter a "+what+" from within another stored routine")
		}
		if word == "ALTER" && p.definesEvent(text) {
			p.failWith(erEventRecursion, "Recursion of EVENT DDL statements is forbidden when body is present")
		}
		if inner && second.isOne("TRIGGER", "USER", "VIEW", "EVENT", "ROLE") {
			commits()
		}
	case "CREATE", "RENAME":
		if p.definesEvent(text) {
			p.failWith(erEventRecursion, "Recursion of EVENT DDL statements is forbidden when body is present")
		}
		if inner && second.isOne("USER", "ROLE") {
			commits()
		}
	case "GRANT", "REVOKE":
		if inner {
			commits()
		}
	case "SET":
		if inner && regexp.MustCompile(`(?i)^set\s+((@@)?(session|local)?[\s.]*autocommit|password)\b`).MatchString(text) {
			p.failWith(1445, "Not allowed to set autocommit from a stored function or trigger")
		}
	}
	n := &spSQL{text: text, names: p.names}
	p.cursorsIn(text)
	st, err := n.statement(p.s)
	if err != nil {
		p.fail(err)
	}
	what := ""
	switch x := st.node.(type) {
	case *ast.UseStmt:
		what = "USE"
	case *ast.CreateViewStmt:
		f := &collector{}
		x.Select.Accept(f)
		for _, c := range f.columns {
			if _, local := p.names.slot(c.Name.O); local && c.Table.O == "" {
				p.failWith(1351, "View's SELECT contains a variable or parameter")
			}
		}
	case *ast.LoadDataStmt:
		what = "LOAD DATA"
	case *custom:
		if x.create {
			p.failWith(1303, "Can't create a "+x.kind+" from within another stored routine")
		}
	}
	if what != "" {
		p.failWith(1314, what+" is not allowed in stored procedures")
	}
	if p.free() {
		return n
	}
	if returnsRows(st.node) && !st.keeps() {
		p.failWith(1415, "Not allowed to return a result set from a "+strings.ToLower(p.prog.kind))
	}
	switch x := st.node.(type) {
	case *custom:
		if first.is("SHOW") {
			p.failWith(1415, "Not allowed to return a result set from a "+strings.ToLower(p.prog.kind))
		}
	case *ast.PrepareStmt, *ast.ExecuteStmt, *ast.DeallocateStmt:
		p.failWith(1336, "Dynamic SQL is not allowed in stored function or trigger")
	case *ast.SelectStmt, *ast.SetOprStmt:
		if !st.keeps() && !ofCursor {
			p.failWith(1415, "Not allowed to return a result set from a "+strings.ToLower(p.prog.kind))
		}
	case *ast.ShowStmt, *ast.ExplainStmt:
		p.failWith(1415, "Not allowed to return a result set from a "+strings.ToLower(p.prog.kind))
	case *ast.BeginStmt, *ast.CommitStmt:
		p.failWith(1422, "Explicit or implicit commit is not allowed in stored function or trigger.")
	case *ast.RollbackStmt:
		if x.SavepointName == "" {
			p.failWith(1422, "Explicit or implicit commit is not allowed in stored function or trigger.")
		}
	case ast.DDLNode:
		if !temporary(st.node) {
			p.failWith(1422, "Explicit or implicit commit is not allowed in stored function or trigger.")
		}
	}
	return n
}

// free tells that a program can do nearly everything, unlike functions and triggers, which
// are part of a statement.
func (p *spProgram) free() bool {
	return p.kind == store.Procedure || p.kind == eventKind || p.kind == ""
}

// definesEvent tells whether a statement says what an event does.
func (p *spParser) definesEvent(text string) bool {
	l := &lexer{text: text, mode: p.s.modes.parser}
	if t := l.next(); !t.isOne("CREATE", "ALTER") {
		return false
	}
	for event := false; ; {
		switch t := l.next(); {
		case t.kind == 0, !event && t.isOne("TABLE", "VIEW", "PROCEDURE", "FUNCTION", "TRIGGER", "USER"):
			return false
		case t.is(eventKind):
			event = true
		case event && t.is("DO"):
			return true
		}
	}
}
