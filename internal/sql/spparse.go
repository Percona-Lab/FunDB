package sql

import (
	"maps"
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
	kind    string // PROCEDURE, FUNCTION or TRIGGER
	params  []spParam
	vars    []*store.Column // of all blocks; those of the parameters come first
	returns *store.Column
	body    spNode
	table   *store.Table // of a trigger
	timing  string
	event   string
}

type spParam struct {
	name string
	mode string // IN, OUT or INOUT
}

// spScope holds the names that are visible at some point of a program.
type spScope struct {
	*spProgram
	up      *spScope
	slots   map[string]int
	conds   map[string]*spCondition
	cursors map[string]*spCursor
	label   *spLabel
	handler bool // the body of a handler, which cannot leave the blocks around it
}

type spLabel struct {
	name string
	loop bool
}

func (n *spScope) slot(name string) (int, bool) {
	name = strings.ToLower(name)
	for ; n != nil; n = n.up {
		if i, found := n.slots[name]; found {
			return i, true
		}
	}
	return 0, false
}

// spCondition is what a handler is for.
type spCondition struct {
	code  uint16 // or 0
	state string // SQLSTATE, or
	class string // SQLWARNING, NOT FOUND, SQLEXCEPTION
}

type spCursor struct {
	name string
	sql  *spSQL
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
		init     []spSet // DEFAULTs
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
	spReturn struct{ value *spExpr }
	spOpen   struct{ cursor *spCursor }
	spClose  struct{ cursor *spCursor }
	spFetch  struct {
		cursor *spCursor
		slots  []int
	}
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
	if _, err := e.statement(p.s); err != nil {
		p.fail(err)
	}
	return e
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

func (p *spParser) typed(name string) *store.Column {
	if p.accept("TYPE", "OF") {
		return p.typeOf(name)
	}
	c, err := p.s.columnOfType(name, p.typeText())
	if err != nil {
		p.fail(err)
	}
	return c
}

// columnOfType returns a column with a type that is given as text.
func (s *Session) columnOfType(name, text string) (*store.Column, error) {
	n, err := s.parser.ParseOneStmt("CREATE TABLE t (" + quoteName(name) + " " + text + ")")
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
		mode := "IN"
		if t := p.peek(); t.isOne("IN", "OUT", "INOUT") {
			if p.prog.kind == store.Function {
				p.syntax()
			}
			mode = strings.ToUpper(t.text)
			p.i++
		}
		name := p.shortName()
		c := p.typed(name)
		if _, twice := p.names.slots[strings.ToLower(name)]; twice {
			p.failWith(1330, "Duplicate parameter: "+name)
		}
		p.declare(c)
		p.prog.params = append(p.prog.params, spParam{name, mode})
		if p.peek().text != ")" {
			p.expect(",")
		} else if p.at(-1).text == "," {
			p.syntax()
		}
	}
	return p.text[start:p.at(-1).at]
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
	p.prog.body = p.statement()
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
	for !p.peek().isOne(stop...) {
		if p.peek().kind == 0 {
			p.syntax()
		}
		out = append(out, p.statement())
		p.expect(";")
	}
	return out
}

func (p *spParser) statement() spNode {
	t := p.peek()
	var label *spLabel
	if t.kind != 's' && p.at(1).text == ":" && p.at(1).kind == 'c' && p.at(2).text != "=" {
		label = &spLabel{name: t.name()}
		p.i += 2
		if t = p.peek(); !t.isOne("BEGIN", "LOOP", "WHILE", "REPEAT", "FOR") {
			p.syntax()
		}
		if p.names.labelled(label.name) != nil {
			p.failWith(1309, "Redefining label "+label.name)
		}
	}
	if t.isOne("BEGIN", "LOOP", "WHILE", "REPEAT", "FOR") {
		if label == nil {
			label = &spLabel{}
		}
		label.loop = !t.is("BEGIN")
		p.push()
		p.names.label = label
		defer p.pop()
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
		n := &spLoop{label: label, before: p.expr("DO")}
		p.expect("DO")
		n.body = p.list("END")
		p.expect("END", "WHILE")
		p.endLabel(label)
		return n
	case "FOR":
		p.i++
		return p.forLoop(label)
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
			n.then = append(n.then, p.list("ELSEIF", "ELSE", "END"))
			if !p.accept("ELSEIF") {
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
		if p.prog.kind != store.Function {
			p.failWith(1313, "RETURN is only allowed in a FUNCTION")
		}
		p.i++
		p.returned = true
		return &spReturn{p.expr(";")}
	case "OPEN":
		p.i++
		return &spOpen{p.cursor()}
	case "CLOSE":
		p.i++
		return &spClose{p.cursor()}
	case "FETCH":
		p.i++
		if p.accept("NEXT") {
			p.expect("FROM")
		} else {
			p.accept("FROM")
		}
		n := &spFetch{cursor: p.cursor()}
		p.expect("INTO")
		for {
			n.slots = append(n.slots, p.variable(p.name()))
			if !p.accept(",") {
				return n
			}
		}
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

// forLoop reads MariaDB's FOR i IN [REVERSE] from .. to DO ... END FOR.
func (p *spParser) forLoop(label *spLabel) spNode {
	name := p.shortName()
	p.expect("IN")
	down := p.accept("REVERSE")
	at := p.peek().at
	text := p.until("DO")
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
	if strings.TrimSpace(from) == "" || strings.TrimSpace(to) == "" {
		p.fail(unsupported("FOR for the rows of a query or cursor"))
	}
	p.expect("DO")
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
	i, end := p.declare(number(name)), p.declare(number(limit))
	b.init = []spSet{{slot: i, column: -1, value: first, bound: true}, {slot: end, column: -1, value: last, bound: true}}
	quoted := quoteName(name)
	n := &spLoop{label: label, before: expr(quoted + compare + quoteName(limit)), step: &spSet{slot: i, column: -1, value: expr(quoted + step + "1")}}
	n.body = p.list("END")
	p.expect("END", "FOR")
	p.endLabel(label)
	b.body = []spNode{n}
	return b
}

// typeOf reads the rest of TYPE OF [[schema.]table.]name, a column or variable.
func (p *spParser) typeOf(name string) *store.Column {
	parts := []string{p.name()}
	for len(parts) < 3 && p.accept(".") {
		parts = append(parts, p.name())
	}
	var c store.Column
	if len(parts) == 1 {
		c = *p.prog.vars[p.variable(parts[0])]
	} else {
		schema, table, column := p.s.schema, parts[len(parts)-2], parts[len(parts)-1]
		if len(parts) == 3 {
			schema = parts[0]
		}
		catalog, err := p.s.catalog()
		if err != nil {
			p.fail(err)
		}
		t := catalog.Table(schema, table)
		if t == nil {
			p.fail(mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, table))
		}
		i := t.Column(column)
		if i < 0 {
			p.fail(mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, column, table))
		}
		from := t.Columns[i]
		c = store.Column{Type: from.Type, Unsigned: from.Unsigned, Length: from.Length, Scale: from.Scale, Collation: from.Collation, Binary: from.Binary, Members: from.Members}
	}
	c.Name = name
	return &c
}

func (p *spParser) endLabel(l *spLabel) {
	if t := p.peek(); t.kind == 'q' || t.kind == 'w' {
		if !strings.EqualFold(t.name(), l.name) {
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
	for n := p.names; n != nil; n = n.up {
		if c := n.cursors[strings.ToLower(name)]; c != nil {
			return c
		}
	}
	p.failWith(1324, "Undefined CURSOR: "+name)
	return nil
}

func (p *spParser) block(label *spLabel) *spBlock {
	b := &spBlock{label: label}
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
			p.i += 2
			h := &spHandler{exit: !t.is("CONTINUE")}
			p.expect("FOR")
			for {
				c := p.condition(true)
				if slices.ContainsFunc(h.conds, func(o *spCondition) bool { return *o == *c }) ||
					slices.ContainsFunc(b.handlers, func(o *spHandler) bool {
						return slices.ContainsFunc(o.conds, func(o *spCondition) bool { return *o == *c })
					}) {
					p.failWith(1413, "Duplicate handler declared in the same block")
				}
				h.conds = append(h.conds, c)
				if !p.accept(",") {
					break
				}
			}
			p.push()
			p.names.handler = true
			h.body = p.statement()
			p.pop()
			b.handlers = append(b.handlers, h)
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
		case p.accept("CURSOR", "FOR"):
			order(1)
			key := strings.ToLower(names[0])
			if n.cursors[key] != nil {
				p.failWith(1333, "Duplicate cursor: "+names[0])
			}
			at := p.i
			q := p.sqlText(p.statementText(), true)
			if q.st.keeps() {
				p.failWith(1323, "Cursor SELECT must not have INTO")
			}
			switch q.st.node.(type) {
			case *ast.SelectStmt, *ast.SetOprStmt:
			default:
				p.i = at
				p.syntax()
			}
			c := &spCursor{names[0], q}
			n.cursors[key] = c
			b.cursors = append(b.cursors, c)
		default:
			for p.accept(",") {
				names = append(names, p.name())
			}
			order(0)
			c := p.typed(names[0])
			var value *spExpr
			if p.accept("DEFAULT") { // which does not see the variables themselves
				names, without := p.names, *p.names
				without.slots = maps.Clone(names.slots)
				p.names = &without
				value = p.expr(";")
				p.names = names
			}
			for _, name := range names {
				own := *c
				own.Name = name
				b.init = append(b.init, spSet{slot: p.declare(&own), column: -1, value: value})
			}
		}
		p.expect(";")
	}
	b.body = p.list("END")
	p.expect("END")
	p.endLabel(label)
	return b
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
		if t.kind == 'w' || t.kind == 'q' {
			assign := 1
			if row := strings.ToUpper(t.text); (row == "NEW" || row == "OLD") && p.at(1).text == "." && p.prog.kind == "TRIGGER" {
				col := p.at(2).name()
				if row == "OLD" {
					p.failWith(1362, "Updating of OLD row is not allowed in trigger")
				}
				if p.prog.event == "DELETE" {
					p.failWith(1363, "There is no NEW row in on DELETE trigger")
				}
				if p.prog.timing == "AFTER" {
					p.failWith(1362, "Updating of NEW row is not allowed in after trigger")
				}
				i := p.prog.table.Column(col)
				if i < 0 {
					p.failWith(mysql.ER_BAD_FIELD_ERROR, "Unknown column '"+col+"' in 'NEW'")
				}
				if c := p.prog.table.Columns[i]; c.Generated != "" {
					p.fail(givenGenerated(c, p.prog.table))
				}
				p.i += 3
				p.assign()
				out = append(out, spSet{column: i, value: p.expr(",", ";")})
				if !p.accept(",") {
					return out
				}
				continue
			}
			if slot, local := p.names.slot(t.name()); local && (p.at(assign).text == "=" || p.at(assign).text == ":" && p.at(assign+1).text == "=") {
				p.i++
				p.assign()
				out = append(out, spSet{slot: slot, column: -1, value: p.expr(",", ";")})
				if !p.accept(",") {
					return out
				}
				continue
			}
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
func (p *spParser) sql() *spSQL { return p.sqlText(p.statementText(), false) }

func (p *spParser) statementText() string {
	t := p.peek()
	start := t.at
	for p.peek().kind != 0 && p.peek().text != ";" {
		p.i++
	}
	return strings.TrimSpace(p.text[start:p.peek().at])
}

func (p *spParser) sqlText(text string, ofCursor bool) *spSQL {
	l := &lexer{text: text, mode: p.s.modes.parser}
	first, second := l.next(), l.next()
	inner := !p.prog.free()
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
	if p.prog.free() {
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
