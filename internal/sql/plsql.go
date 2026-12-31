package sql

import (
	"cmp"
	"errors"
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file parses what stored programs have in sql_mode=ORACLE, and variables
// that are rows, which MariaDB has in all modes. See spparse.go for the rest.

// spRecord is a variable that is a row: its fields are variables of their own. Their
// names among the variables have that of the record and a dot before them.
type spRecord struct {
	name  string
	names []string
	slots []int
	// loose tells that the table is not there yet, so that the fields are not known.
	// It is there when the program runs.
	loose bool
}

// spType is the type of a variable.
type spType struct {
	column *store.Column
	record bool
	fields []*store.Column
	loose  bool
	array  *spArrayType
	cursor bool   // SYS_REFCURSOR
	what   string // for information_schema, if it is not a column's type
	text   string // the same with what it refers to
	open   bool   // text without a length, which can be as long as the argument
}

// spAnchor is a table that a type refers to with %TYPE or %ROWTYPE. The program is
// parsed again when the table has changed.
type spAnchor struct {
	schema, name string
	table        *store.Table
	named        bool // by a type of the program, which tells what the columns are
}

// spGoto is a GOTO whose label may follow later.
type spGoto struct {
	name   string
	places []int
	node   *spJump
}

// spMark is a label that GOTO can go to.
type spMark struct{ label *spLabel }

func (*spMark) run(*spRun) (spFlow, error) { return spFlow{}, nil }

func (p *spParser) oracle() bool { return p.s.modes.oracle }

// record finds a variable that is a row.
func (n *spScope) record(name string) *spRecord {
	name = strings.ToLower(name)
	for own := n; n != nil; n = n.up {
		if r := n.records[name]; r != nil {
			if n.spProgram != own.spProgram {
				seen := *r
				seen.slots = slices.Clone(r.slots)
				for i := range seen.slots {
					seen.slots[i] |= ofPackage
				}
				return &seen
			}
			return r
		}
		if _, other := n.slots[name]; other {
			return nil
		}
	}
	return nil
}

// field finds a field of a row. known tells whether there is such a row.
func (n *spScope) field(record, name string) (slot int, known bool, err error) {
	r := n.record(record)
	if r == nil {
		return 0, false, nil
	}
	for i, f := range r.names {
		if strings.EqualFold(f, name) {
			return r.slots[i], true, nil
		}
	}
	if r.loose {
		return -1, true, nil
	}
	return 0, true, mysql.NewError(4082, "Row variable '"+r.name+"' does not have a field '"+name+"'")
}

func (n *spScope) hasRecords() bool {
	for ; n != nil; n = n.up {
		if len(n.records)+len(n.arrays)+len(n.types) > 0 {
			return true
		}
	}
	return false
}

// structured reports whether a variable is a row or an array.
func (n *spScope) structured(name string) bool {
	_, t := n.array(name)
	return t != nil || n.record(name) != nil
}

// rowNames replaces the names of rows in a statement by their fields.
type rowNames struct{ names *spScope }

func (v rowNames) Enter(n ast.Node) (ast.Node, bool) {
	if f, isField := n.(*ast.SelectField); isField && f.AsName.O == "" && f.Expr != nil {
		if x, isColumn := f.Expr.(*ast.ColumnNameExpr); isColumn && x.Name.Table.O != "" && x.Name.Schema.O == "" && v.names.structured(x.Name.Table.O) {
			f.AsName = ast.NewCIStr(x.Name.Table.O + "." + x.Name.Name.O)
		}
	}
	return n, false
}

func (v rowNames) Leave(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.FuncCallExpr:
		if row := v.names.rowValue(x); row != nil {
			return row, true
		}
	case *ast.IsNullExpr:
		if c, isColumn := x.Expr.(*ast.ColumnNameExpr); isColumn && c.Name.Table.O == "" {
			if _, t := v.names.array(c.Name.Name.O); t != nil {
				x.Expr = &ast.ColumnNameExpr{Name: &ast.ColumnName{Table: c.Name.Name, Name: ast.NewCIStr(arrayIsSet)}}
			}
		}
	}
	x, isColumn := n.(*ast.ColumnNameExpr)
	if !isColumn || x.Name.Table.O != "" {
		return n, true
	}
	r := v.names.record(x.Name.Name.O)
	if r == nil {
		return n, true
	}
	row := &ast.RowExpr{}
	for _, f := range r.names {
		row.Values = append(row.Values, &ast.ColumnNameExpr{Name: &ast.ColumnName{Table: ast.NewCIStr(r.name), Name: ast.NewCIStr(f)}})
	}
	return row, true
}

// missing reports whether err says that a table or column is not there, which
// can still be created before the program runs.
func missing(err error) bool {
	var my *mysql.MyError
	return errors.As(err, &my) && (my.Code == mysql.ER_NO_SUCH_TABLE || my.Code == mysql.ER_BAD_FIELD_ERROR || my.Code == mysql.ER_BAD_DB_ERROR)
}

// anchor returns a table that a type refers to. It is nil if that does not exist
// while the program is being created.
func (p *spParser) anchor(schema, name string) *store.Table {
	if schema == "" {
		schema = p.s.schema
	}
	if schema == "" {
		p.fail(mysql.NewDefaultError(mysql.ER_NO_DB_ERROR))
	}
	c, err := p.s.current()
	if err != nil {
		p.fail(err)
	}
	t := c.Table(schema, name)
	p.prog.anchors = append(p.prog.anchors, spAnchor{schema, name, t, true})
	if t == nil && !p.creating {
		p.fail(mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name))
	}
	return t
}

// mayKnow checks that who a program runs as may see the tables that its types come from.
func (s *Session) mayKnow(anchors []spAnchor) error {
	if len(anchors) == 0 {
		return nil
	}
	a, err := s.rights()
	if err != nil || a.all {
		return err
	}
	for _, x := range anchors {
		if !x.named || x.table == nil || x.table.Temporary {
			continue
		}
		if all, columns := a.table(x.schema, x.name); all == 0 && len(columns) == 0 {
			return a.deniedTable("SELECT", x.name)
		}
	}
	return nil
}

// moved reports whether a table that the types of a program refer to is another now.
func (s *Session) moved(p *spProgram) bool { return s.changed(p.anchors) }

func (s *Session) changed(anchors []spAnchor) bool {
	if len(anchors) == 0 {
		return false
	}
	c, err := s.current()
	if err != nil {
		return true
	}
	for _, a := range anchors {
		t := c.Table(a.schema, a.name)
		if t == a.table {
			continue
		}
		if t == nil || a.table == nil || !slices.EqualFunc(t.Columns, a.table.Columns, func(x, y *store.Column) bool {
			return x.Name == y.Name && columnTypeName(x) == columnTypeName(y) && x.Collation == y.Collation
		}) || t.View != nil {
			return true
		}
	}
	return false
}

// ownColumn returns a variable like a column of a table.
func ownColumn(from *store.Column) *store.Column {
	return &store.Column{Name: from.Name, Type: from.Type, Unsigned: from.Unsigned, Length: from.Length, Scale: from.Scale, Collation: from.Collation, Binary: from.Binary, Members: from.Members}
}

// columnsLike returns the fields of a row like those of a table.
func columnsLike(t *store.Table) (out []*store.Column) {
	for _, c := range t.Columns {
		if !c.Hidden && !c.Invisible && !c.Implicit {
			out = append(out, ownColumn(c))
		}
	}
	return out
}

// likeColumn returns the type of a variable or column: name, table.column or
// schema.table.column.
func (p *spParser) likeColumn(parts []string) spType {
	switch len(parts) {
	case 1:
		if r := p.names.record(parts[0]); r != nil {
			return p.likeRecord(r)
		}
		slot := p.variable(parts[0])
		if p.names.isCursor(slot) {
			return spType{cursor: true, column: p.names.column(slot)}
		}
		return spType{column: ownColumn(p.names.column(slot)), array: p.names.arrayType(slot)}
	case 2:
		if slot, known, err := p.names.field(parts[0], parts[1]); err != nil {
			p.fail(err)
		} else if known && slot >= 0 {
			return spType{column: ownColumn(p.names.column(slot))}
		}
		parts = append([]string{""}, parts...)
	}
	t := p.anchor(parts[0], parts[1])
	unknown := p.scalar("INT")
	what, text := p.shownAnchor("TYPE", parts)
	unknown.what, unknown.text = what, text
	if t == nil || p.creating {
		return unknown
	}
	i := t.Column(parts[2])
	if t.View != nil {
		for _, f := range p.fieldsOf("SELECT * FROM " + quoteName(t.Schema) + "." + quoteName(t.Name)) {
			if strings.EqualFold(f.Name, parts[2]) {
				return spType{column: f, what: what, text: text}
			}
		}
	} else if i >= 0 {
		return spType{column: ownColumn(t.Columns[i]), what: what, text: text}
	}
	p.fail(mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, parts[2], parts[1]))
	return unknown
}

func (p *spParser) likeRecord(r *spRecord) spType {
	t := spType{record: true, loose: r.loose}
	for i, slot := range r.slots {
		c := ownColumn(p.names.column(slot))
		c.Name = r.names[i]
		t.fields = append(t.fields, c)
	}
	return t
}

// likeRow returns the type of a row of a cursor or table: name or schema.name.
func (p *spParser) likeRow(parts []string) spType {
	if len(parts) == 1 {
		if c := p.cursorNamed(parts[0]); c != nil {
			return p.rowOf(c.sql)
		}
		if r := p.names.record(parts[0]); r != nil {
			return p.likeRecord(r)
		}
		parts = append([]string{""}, parts...)
	} else if len(parts) != 2 {
		p.syntax()
	}
	t := p.anchor(parts[0], parts[1])
	out := spType{record: true}
	out.what, out.text = p.shownAnchor("ROWTYPE", parts)
	switch {
	case t == nil || p.creating:
		out.loose = true
	case t.View != nil:
		out.fields = p.fieldsOf("SELECT * FROM " + quoteName(t.Schema) + "." + quoteName(t.Name))
	default:
		out.fields = columnsLike(t)
	}
	return out
}

// shownAnchor returns how a type like a column or row of a table is shown.
func (p *spParser) shownAnchor(kind string, parts []string) (what, text string) {
	var names []string
	for _, n := range parts {
		if n != "" {
			names = append(names, quoteName(n))
		}
	}
	text = p.s.quotesOf(strings.Join(names, "."))
	if what = "TYPE OF"; kind == "ROWTYPE" {
		what = "ROW TYPE OF"
	}
	if p.oracle() {
		return what, text + "%" + kind
	}
	return what, what + " " + text
}

func (p *spParser) fieldsOf(query string) []*store.Column {
	return p.rowOf(p.sqlText(query, true)).fields
}

// rowOf returns the type of the rows of a query.
func (p *spParser) rowOf(q *spSQL) spType {
	if p.creating {
		return spType{record: true, loose: true}
	}
	fields, err := p.s.columnsOf(q, p.prog)
	if err != nil {
		p.fail(err)
	}
	seen := map[string]bool{}
	for _, c := range fields {
		if key := strings.ToLower(c.Name); seen[key] {
			p.fail(mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, c.Name))
		} else {
			seen[key] = true
		}
	}
	return spType{record: true, fields: fields}
}

// columnsOf plans a query of a program for the types of its columns.
func (s *Session) columnsOf(q *spSQL, prog *spProgram) ([]*store.Column, error) {
	st, err := q.statement(s)
	if err != nil {
		return nil, err
	}
	c, err := s.current()
	if err != nil {
		return nil, err
	}
	pl := &planner{session: s, catalog: c, access: &rights{all: true}, schema: st.schema, names: st.names, params: make([]typ, len(q.limits)), args: make([]store.Value, len(q.limits))}
	for i := range q.limits {
		pl.params[i], pl.args[i] = typ{kind: store.Uint}, store.UintValue(1)
	}
	b, err := pl.query(st.node, nil)
	if err != nil {
		return nil, toMySQL(err)
	}
	for _, t := range pl.uses {
		if now := c.Table(t.Schema, t.Name); now != nil {
			prog.anchors = append(prog.anchors, spAnchor{t.Schema, t.Name, now, false})
		}
	}
	var out []*store.Column
	for _, o := range b.out {
		f := ownColumn(columnFor(o.name, o.typ))
		out = append(out, f)
	}
	return out, nil
}

func (p *spParser) scalar(text string) spType {
	c, err := p.s.columnOfType("x", text)
	if err != nil {
		p.fail(err)
	}
	return spType{column: c}
}

// dotted reads names with dots between them.
func (p *spParser) dotted() []string {
	parts := []string{p.name()}
	for len(parts) < 3 && p.accept(".") {
		parts = append(parts, p.name())
	}
	return parts
}

// dataType reads the type of a variable, parameter or result. free tells that a text
// needs no length, as for parameters.
func (p *spParser) dataType(free bool) spType {
	switch {
	case p.accept("TYPE", "OF"):
		return p.likeColumn(p.dotted())
	case p.accept("ROW", "TYPE", "OF"):
		return p.likeRow(p.dotted())
	case p.peek().is("ROW") && p.at(1).text == "(":
		p.i++
		return spType{record: true, fields: p.fieldList(), what: "ROW", text: "ROW"}
	case p.accept("SYS_REFCURSOR"):
		return spType{cursor: true, column: p.scalar("BIGINT").column, what: "sys_refcursor", text: "sys_refcursor"}
	}
	if t := p.peek(); t.kind == 'w' || t.kind == 'q' {
		n := 1 // tokens of the name
		for n < 5 && p.at(n).text == "." {
			n += 2
		}
		if p.oracle() && p.at(n).text == "%" && p.at(n+1).isOne("TYPE", "ROWTYPE") {
			parts, row := p.dotted(), p.at(1).is("ROWTYPE")
			p.i += 2
			if row {
				return p.likeRow(parts)
			}
			return p.likeColumn(parts)
		}
		if n == 1 {
			if own := p.names.typeNamed(t.name()); own != nil {
				p.i++
				return *own
			}
		} else if n == 3 {
			if q := p.packageNamed(t.name()); q != nil {
				if own := q.typeNamed(p.at(2).name()); own != nil {
					p.i += 3
					return *own
				}
			}
			p.failWith(4161, "Unknown data type: '"+quoteName(t.name())+"."+quoteName(p.at(2).name())+"'")
		} else if n == 5 {
			if q := p.packageIn(t.name(), p.at(2).name()); q != nil {
				if own := q.typeNamed(p.at(4).name()); own != nil {
					p.i += 5
					return *own
				}
			}
			p.failWith(4161, "Unknown data type: '"+quoteName(t.name())+"."+quoteName(p.at(2).name())+"."+quoteName(p.at(4).name())+"'")
		}
	}
	name, text, open := p.peek(), p.typeText(), false
	if free && p.oracle() && !strings.Contains(text, "(") {
		word, rest, _ := strings.Cut(text, " ")
		if size := map[string]string{"VARCHAR": "(4000)", "VARCHAR2": "(4000)", "CHAR": "(2000)", "RAW": "(4000)", "NVARCHAR": "(4000)"}[strings.ToUpper(word)]; size != "" {
			if strings.EqualFold(word, "CHAR") {
				word = "VARCHAR"
			}
			text, open = strings.TrimSpace(word+size+" "+rest), true
		}
	}
	c, err := p.s.columnOfType("x", text)
	if err != nil {
		var my *mysql.MyError
		if p.s.maria() && errors.As(err, &my) && my.Code == mysql.ER_PARSE_ERROR && strings.EqualFold(text, name.text) {
			p.failWith(4161, "Unknown data type: '"+name.name()+"'")
		}
		p.fail(err)
	}
	return spType{column: c, open: open}
}

// fieldList reads the fields of a row in parentheses.
func (p *spParser) fieldList() (out []*store.Column) {
	p.expect("(")
	for {
		name := p.shortName()
		t := p.dataType(false)
		if t.array != nil {
			p.failWith(4161, "Unknown data type: '"+t.array.name+"'")
		}
		if t.record || t.cursor {
			p.fail(unsupported("a row or cursor as a field of a row"))
		}
		c := *t.column
		c.Name = name
		if slices.ContainsFunc(out, func(o *store.Column) bool { return strings.EqualFold(o.Name, name) }) {
			p.fail(mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, name))
		}
		out = append(out, &c)
		if !p.accept(",") {
			break
		}
	}
	p.expect(")")
	return out
}

// define declares a variable of a type and returns its slots.
func (p *spParser) define(name string, t spType) (slots []int) {
	n, key := p.names, strings.ToLower(name)
	if n.records[key] != nil {
		p.failWith(1331, "Duplicate variable: "+name)
	}
	if !t.record {
		c := *t.column
		c.Name = name
		if t.open {
			if c.Length = 21844; c.Binary {
				c.Length = 65532
			}
		}
		slot := p.declare(&c)
		if t.cursor {
			if p.prog.cursors == nil {
				p.prog.cursors = map[int]bool{}
			}
			p.prog.cursors[slot] = true
		}
		if t.array != nil {
			if p.prog.arrays == nil {
				p.prog.arrays = map[int]*spArrayType{}
			}
			p.prog.arrays[slot] = t.array
		}
		return []int{slot}
	}
	if _, twice := n.slots[key]; twice {
		p.failWith(1331, "Duplicate variable: "+name)
	}
	r := &spRecord{name: name, loose: t.loose}
	for _, f := range t.fields {
		c := *f
		p.prog.vars = append(p.prog.vars, &c)
		r.names, r.slots = append(r.names, f.Name), append(r.slots, len(p.prog.vars)-1)
	}
	if n.records == nil {
		n.records = map[string]*spRecord{}
	}
	n.records[key] = r
	return r.slots
}

// spGroup stands for several variables: a row, or one variable that is no row.
type spGroup struct {
	slots []int
	row   bool
	loose bool
}

// spSetRow assigns a row.
type spSetRow struct {
	group spGroup
	value *spExpr
}

// setTo returns the assignment of an expression to variables.
func (p *spParser) setTo(g spGroup, stop ...string) spNode {
	if g.row {
		e := &spExpr{text: p.until(stop...), names: p.names, row: true, fields: len(g.slots), loose: g.loose}
		if _, err := e.statement(p.s); err != nil {
			p.fail(err)
		}
		return &spSetRow{g, e}
	}
	slot := -1
	if len(g.slots) > 0 {
		slot = g.slots[0]
	}
	return &spSet{slot: slot, column: -1, value: p.expr(stop...)}
}

// setNew reads what follows NEW or OLD in an assignment.
func (p *spParser) setNew(stop ...string) spNode {
	row, col := strings.ToUpper(p.peek().text), p.at(2).name()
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
	return &spSet{column: i, value: p.expr(stop...)}
}

// target reads the variable of an assignment, if one of the program comes next.
func (p *spParser) target() (g spGroup, found bool) {
	t := p.peek()
	if t.kind != 'w' && t.kind != 'q' {
		return g, false
	}
	isAssign := func(i int) bool { return p.at(i).text == "=" || p.at(i).text == ":" && p.at(i+1).text == "=" }
	if isAssign(1) {
		if r := p.names.record(t.name()); r != nil {
			p.i++
			return spGroup{r.slots, true, r.loose}, true
		}
		if slot, local := p.names.slot(t.name()); local {
			p.i++
			return spGroup{slots: []int{slot}}, true
		}
		return g, false
	}
	if p.at(1).text != "." || !isAssign(3) {
		return g, false
	}
	name := p.at(2).name()
	slot, known, err := p.names.field(t.name(), name)
	if err != nil {
		p.fail(err)
	}
	if known {
		p.i += 3
		if slot < 0 {
			return spGroup{loose: true}, true
		}
		return spGroup{slots: []int{slot}}, true
	}
	if !t.isOne("GLOBAL", "SESSION", "LOCAL", "NEW", "OLD") && p.at(-1).text != "@" {
		p.failWith(4081, "Unknown structured system variable or ROW routine variable '"+t.name()+"'")
	}
	return g, false
}

// targets reads the variables after INTO.
func (p *spParser) targets() (slots []int, loose bool) {
	for first := true; ; first = false {
		name := p.name()
		if r := p.names.record(name); r != nil && p.peek().text != "." {
			if !first || p.peek().text == "," {
				p.fail(mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1))
			}
			return r.slots, r.loose
		}
		if p.accept(".") {
			field := p.name()
			slot, known, err := p.names.field(name, field)
			if err != nil {
				p.fail(err)
			}
			if !known {
				p.failWith(1327, "Undeclared variable: "+name)
			}
			slots, loose = append(slots, slot), loose || slot < 0
		} else {
			slots = append(slots, p.variable(name))
		}
		if !p.accept(",") {
			return slots, loose
		}
	}
}

// Conditions that have names in Oracle.
var oracleConditions = map[string]*spCondition{
	"too_many_rows":    {code: mysql.ER_TOO_MANY_ROWS, name: "TOO_MANY_ROWS"},
	"no_data_found":    {code: mysql.ER_SP_FETCH_NO_DATA, name: "NO_DATA_FOUND"},
	"invalid_cursor":   {code: 1326, name: "INVALID_CURSOR"},
	"dup_val_on_index": {code: mysql.ER_DUP_ENTRY, name: "DUP_VAL_ON_INDEX"},
}

// declarations reads what stands before BEGIN in Oracle.
func (p *spParser) declarations(b *spBlock) {
	n := p.names
	for !p.peek().is("BEGIN") && !(p.inPackage() && p.peek().isOne(store.Procedure, store.Function, "END")) {
		switch {
		case p.peek().is("CURSOR") && p.prog.kind != packageBody:
			p.i++
			c := p.newCursor(p.shortName())
			if !p.accept("IS") {
				p.expect("AS")
			}
			p.cursorQuery(c)
			b.cursors = append(b.cursors, c)
			p.expect(";")
			continue
		case p.peek().is("TYPE") && p.at(2).is("IS"):
			p.typeDefinition()
			p.expect(";")
			continue
		case p.peek().isOne("CONTINUE", "EXIT") && p.at(1).is("HANDLER"):
			if p.inPackage() {
				p.syntax()
			}
			b.handlers = append(b.handlers, p.handler(b))
			p.expect(";")
			continue
		}
		names := []string{p.shortName()}
		if p.accept("EXCEPTION") {
			key := strings.ToLower(names[0])
			if n.conds[key] != nil {
				p.failWith(1332, "Duplicate condition: "+names[0])
			}
			n.conds[key] = &spCondition{state: "45000", name: names[0], own: true}
			p.expect(";")
			continue
		}
		if p.accept("CONDITION", "FOR") {
			n.conds[strings.ToLower(names[0])] = p.condition(false)
			p.expect(";")
			continue
		}
		for p.accept(",") {
			names = append(names, p.shortName())
		}
		p.variables(b, names)
		p.expect(";")
	}
}

// variables reads the type and default of variables with these names.
func (p *spParser) variables(b *spBlock, names []string) {
	t := p.dataType(false)
	var value spNode
	given := p.accept("DEFAULT")
	if !given && p.oracle() && p.peek().text == ":" {
		p.assign()
		given = true
	}
	from := p.i
	if t.array != nil {
		if p.peek().text == "(" {
			p.failWith(4255, "Data type '"+t.array.name+"' doesn't support LENGTH attribute.")
		}
		for _, name := range names {
			value = &spFillArray{array: t.array, name: name}
			if p.i = from; given {
				p.before(nil, func() { value = p.arrayValue(0, name, t.array, ";") })
			}
			slot := p.define(name, t)[0]
			switch x := value.(type) {
			case *spFillArray:
				x.slot = slot
			case *spCopyArray:
				x.to = slot
			}
			b.init = append(b.init, spInit{[]int{slot}, value})
		}
		return
	}
	for i, name := range names {
		if given { // each of them sees those before the statement
			p.i = from
			g := spGroup{row: t.record, loose: t.loose}
			if t.record {
				g.slots = make([]int, len(t.fields))
			} else {
				g.slots = []int{-1}
			}
			p.before(names[:i], func() { value = p.setTo(g, ";") })
		}
		slots := p.define(name, t)
		switch x := value.(type) {
		case *spSet:
			x.slot = slots[0]
		case *spSetRow:
			x.group.slots = slots
		}
		b.init = append(b.init, spInit{slots, value})
	}
}

// before runs f, which reads an expression, with the names that there are now but
// the hidden ones. Those declared later do not change what the expression means.
func (p *spParser) before(hidden []string, f func()) {
	without := *p.names
	without.slots, without.records = map[string]int{}, map[string]*spRecord{}
	isHidden := func(k string) bool {
		return slices.ContainsFunc(hidden, func(h string) bool { return strings.EqualFold(h, k) })
	}
	for k, v := range p.names.slots {
		if !isHidden(k) {
			without.slots[k] = v
		}
	}
	for k, v := range p.names.records {
		if !isHidden(k) {
			without.records[k] = v
		}
	}
	names := p.names
	p.names = &without
	defer func() { p.names = names }()
	f()
}

// newCursor declares a cursor and reads its parameters. The query follows, see
// cursorQuery.
func (p *spParser) newCursor(name string) *spCursor {
	n, key := p.names, strings.ToLower(name)
	if n.cursors[key] != nil {
		p.failWith(1333, "Duplicate cursor: "+name)
	}
	c := &spCursor{name: name}
	p.push()
	c.names = p.names
	p.pop()
	if p.accept("(") {
		p.names = c.names
		for {
			param := p.shortName()
			if p.accept("IN") && !p.oracle() {
				p.syntax()
			}
			t := p.dataType(true)
			if t.array != nil {
				p.fail(illegalFor("associative_array", "<routine parameter>"))
			}
			if t.record {
				p.fail(unsupported("a row as the parameter of a cursor"))
			}
			c.params = append(c.params, p.define(param, t)[0])
			if !p.accept(",") {
				break
			}
		}
		p.expect(")")
		p.names = n
	}
	return c
}

func (p *spParser) cursorQuery(c *spCursor) {
	n := p.names
	p.names = c.names
	defer func() { p.names = n }()
	at := p.i
	text := p.statementText()
	if named := (&lexer{text: text, mode: p.s.modes.parser}); p.isQuery(named.next()) {
		c.sql = p.sqlText(text, true)
	} else {
		p.i = at
		p.syntax()
	}
	if c.sql.st.keeps() {
		p.failWith(1323, "Cursor SELECT must not have INTO")
	}
	switch c.sql.st.node.(type) {
	case *ast.SelectStmt, *ast.SetOprStmt:
	default:
		p.i = at
		p.syntax()
	}
	n.cursors[strings.ToLower(c.name)] = c
}

func (p *spParser) isQuery(t token) bool {
	return t.isOne("SELECT", "WITH", "VALUES", "TABLE") || t.text == "("
}

// cursorNamed finds a cursor.
func (p *spParser) cursorNamed(name string) *spCursor { return p.names.cursor(name) }

func (n *spScope) cursor(name string) *spCursor {
	for ; n != nil; n = n.up {
		if c := n.cursors[strings.ToLower(name)]; c != nil {
			return c
		}
	}
	return nil
}

// exceptions reads the part of a block after EXCEPTION.
func (p *spParser) exceptions(b *spBlock) {
	for p.accept("WHEN") {
		h := &spHandler{exit: true}
		for {
			c := p.exception()
			p.addCondition(b, h, c)
			if !p.accept("OR") {
				break
			}
		}
		p.expect("THEN")
		p.push()
		p.names.handler = true
		h.body = &spGroupOf{p.list("WHEN", "END")}
		p.pop()
		b.handlers = append(b.handlers, h)
	}
	if len(b.handlers) == 0 {
		p.syntax()
	}
}

// spGroupOf is a list of statements.
type spGroupOf struct{ body []spNode }

func (n *spGroupOf) run(r *spRun) (spFlow, error) { return r.list(n.body) }

func (p *spParser) addCondition(b *spBlock, h *spHandler, c *spCondition) {
	same := func(o *spCondition) bool {
		return o == c || !o.own && !c.own && o.code == c.code && o.state == c.state && o.class == c.class
	}
	if slices.ContainsFunc(h.conds, same) || slices.ContainsFunc(b.handlers, func(o *spHandler) bool { return slices.ContainsFunc(o.conds, same) }) {
		p.failWith(1413, "Duplicate handler declared in the same block")
	}
	h.conds = append(h.conds, c)
}

func (p *spParser) exception() *spCondition {
	if p.accept("OTHERS") {
		return &spCondition{class: "OTHERS"}
	}
	return p.condition(true)
}

// typeDefinition reads TYPE name IS ...
func (p *spParser) typeDefinition() {
	p.expect("TYPE")
	name := p.shortName()
	p.expect("IS")
	n, key := p.names, strings.ToLower(name)
	if n.types[key] != nil {
		p.failWith(1331, "Duplicate variable: "+name)
	}
	var t spType
	switch {
	case p.accept("RECORD"):
		t = spType{record: true, fields: p.fieldList()}
	case p.accept("REF", "CURSOR"):
		t = spType{cursor: true, column: p.scalar("BIGINT").column}
		if p.accept("RETURN") {
			p.dataType(false)
		}
	case p.accept("TABLE", "OF"):
		t = p.arrayDefinition(name)
	default:
		p.syntax()
	}
	if n.types == nil {
		n.types = map[string]*spType{}
	}
	n.types[key] = &t
}

func (n *spScope) typeNamed(name string) *spType {
	for ; n != nil; n = n.up {
		if t := n.types[strings.ToLower(name)]; t != nil {
			return t
		}
	}
	return nil
}

// oracleStatement reads a statement that only this mode has, or returns nil.
func (p *spParser) oracleStatement() spNode {
	t := p.peek()
	switch {
	case t.is("NULL") && p.at(1).text == ";":
		p.i++
		return spNothing{}
	case t.is("GOTO") && (p.at(1).kind == 'w' || p.at(1).kind == 'q'):
		p.i++
		n := &spJump{kind: 'g'}
		p.gotos = append(p.gotos, spGoto{p.name(), slices.Clone(p.places), n})
		return n
	case (t.is("EXIT") || t.is("CONTINUE")) && !p.at(1).is("HANDLER") && p.at(1).text != ":" && p.at(1).text != ".":
		p.i++
		return p.exit(t)
	case t.is("RAISE") && p.at(1).text != ":" && p.at(1).text != "." && p.at(1).text != "(":
		p.i++
		if p.peek().text == ";" || p.peek().kind == 0 {
			return &spSignal{again: true, items: map[string]*spExpr{}}
		}
		return &spRaise{p.conditionNamed(p.name())}
	case t.text == ":" && p.at(1).isOne("NEW", "OLD") && p.at(2).text == "." && p.prog.kind == "TRIGGER":
		p.i++
		return spSets{p.setNew(";")}
	case t.kind == 'v':
		if i := p.i + 1; p.toks[i].text == ":" && p.toks[min(i+1, len(p.toks)-1)].text == "=" {
			return p.sqlText("SET "+p.statementText(), false)
		}
		return nil
	case t.kind != 'w' && t.kind != 'q':
		return nil
	}
	if n := p.arrayStatement(); n != nil {
		return n
	}
	if p.prog.kind == "TRIGGER" && t.is("NEW") && p.at(1).text == "." && p.at(3).text == ":" {
		return spSets{p.setNew(";")}
	}
	end := 1 // of the name
	for end < 5 && p.at(end).text == "." && (p.at(end+1).kind == 'w' || p.at(end+1).kind == 'q') {
		end += 2
	}
	if p.at(end).text == ":" && p.at(end+1).text == "=" {
		if g, found := p.target(); found {
			p.assign()
			return spSets{p.setTo(g, ";")}
		}
		text := p.statementText()
		name, value, _ := strings.Cut(text, ":=")
		return p.sqlText("SET "+name+"="+value, false)
	}
	if next := p.at(end).text; (next == ";" || next == "(" || p.at(end).kind == 0) && (end > 1 || t.kind == 'q' || !isStatement(t.text)) {
		return p.sqlText("CALL "+p.statementText(), false)
	}
	return nil
}

// statementWords begin statements that can end after the word or go on with a
// parenthesis.
var statementWords = []string{"SELECT", "VALUES", "WITH", "COMMIT", "ROLLBACK", "BEGIN", "END", "TABLE", "START", "FLUSH", "RESET", "ANALYZE", "EXECUTE", "RETURN", "IF", "CASE",
	"LOOP", "WHILE", "FOR", "REPEAT", "DECLARE", "ELSE", "ELSIF", "ELSEIF", "UNTIL", "EXCEPTION", "WHEN", "THEN", "DO", "RESIGNAL", "SIGNAL", "RAISE", "SHUTDOWN", "UNLOCK", "LEAVE", "ITERATE", "SET",
	"CREATE", "DROP", "ALTER", "INSERT", "UPDATE", "DELETE", "REPLACE", "TRUNCATE", "CALL", "OPEN", "CLOSE", "FETCH", "GOTO", "SHOW", "EXPLAIN", "PREPARE", "DEALLOCATE", "GET", "NULL"}

func isStatement(word string) bool {
	return slices.ContainsFunc(statementWords, func(w string) bool { return strings.EqualFold(w, word) })
}

// exit reads the rest of EXIT or CONTINUE [label] [WHEN condition].
func (p *spParser) exit(t token) spNode {
	n := &spJump{kind: 'l'}
	if t.is("CONTINUE") {
		n.kind = 'i'
	}
	word := strings.ToUpper(t.text)
	if next := p.peek(); (next.kind == 'w' || next.kind == 'q') && !next.is("WHEN") {
		p.i++
		n.label = p.names.labelled(next.name())
		if n.label == nil || !n.label.loop {
			p.failWith(1308, word+" with no matching label: "+next.name())
		}
	} else {
		for s := p.names; s != nil && !s.handler && n.label == nil; s = s.up {
			if s.label != nil && s.label.loop {
				n.label = s.label
			}
		}
		if n.label == nil {
			p.failWith(1308, word+" with no matching label: ")
		}
	}
	if !p.accept("WHEN") {
		return n
	}
	return &spIf{conds: []*spExpr{p.expr(";")}, then: [][]spNode{{n}}, found: true}
}

// label reads <<name>> and returns the name.
func (p *spParser) angled() (string, bool) {
	if p.peek().text != "<" || p.at(1).text != "<" || p.at(3).text != ">" || p.at(4).text != ">" {
		return "", false
	}
	p.i += 2
	name := p.name()
	p.i += 2
	return name, true
}

// mark registers a label for GOTO.
func (p *spParser) mark(name string) *spMark {
	list := p.places[len(p.places)-1]
	for _, m := range p.marks {
		if m.list == list && strings.EqualFold(m.label.name, name) {
			p.failWith(1309, "Redefining label "+name)
		}
	}
	m := spMarked{list, &spLabel{name: name}}
	p.marks = append(p.marks, m)
	return &spMark{m.label}
}

// spMarked is a label and the list of statements that it is in.
type spMarked struct {
	list  int
	label *spLabel
}

// resolve finds the labels of the GOTOs.
func (p *spParser) resolve() {
	for _, g := range p.gotos {
		for _, l := range slices.Backward(g.places) {
			for _, m := range p.marks {
				if m.list == l && strings.EqualFold(m.label.name, g.name) && g.node.label == nil {
					g.node.label = m.label
				}
			}
		}
		if g.node.label == nil {
			p.failWith(1308, "GOTO with no matching label: "+g.name)
		}
	}
	p.gotos = nil
}

// spLate is a statement that refers to tables which are not there yet when the
// program starts. It is parsed when it runs.
type spLate struct {
	text   string
	names  *spScope
	label  *spLabel
	places []int
	from   *spParser
}

// spAnchored is a statement whose types are like tables or queries. If those have
// changed since it was parsed, it is parsed again.
type spAnchored struct {
	node    spNode
	anchors []spAnchor
	late    *spLate
}

func (n *spAnchored) run(r *spRun) (spFlow, error) {
	if r.s.changed(n.anchors) {
		return n.late.run(r)
	}
	return r.exec(n.node)
}

// orLate runs fn, which reads a statement. If its types are like tables, they are those
// of the time when it runs, see spAnchored and spLate.
func (p *spParser) orLate(label *spLabel, fn func() spNode) (n spNode) {
	if p.creating {
		return fn()
	}
	start, vars, anchors, saved := p.i, len(p.prog.vars), len(p.prog.anchors), *p
	err := p.parse(func() { n = fn() })
	if err == nil && len(p.prog.anchors) == anchors {
		return n
	}
	if err != nil { // what is wrong depends on the types, as it was right when it was created
		restore := func() {
			*p = saved
			p.prog.vars, p.prog.anchors = p.prog.vars[:vars], p.prog.anchors[:anchors]
		}
		restore()
		p.creating = true // to find its end
		fn()
		end, returned := p.i, p.returned
		restore()
		p.i, p.returned = end, returned
	}
	late := &spLate{text: p.text[p.toks[start].at:p.peek().at], names: p.names, label: label, places: slices.Clone(p.places), from: p}
	if err != nil {
		return late
	}
	own := slices.Clone(p.prog.anchors[anchors:])
	p.prog.anchors = p.prog.anchors[:anchors]
	return &spAnchored{n, own, late}
}

func (n *spLate) run(r *spRun) (spFlow, error) {
	f, prog := r.f, n.names.spProgram
	vars, anchors := len(prog.vars), len(prog.anchors)
	p := newSpParser(r.s, n.text)
	p.prog, p.names, p.places, p.marks = prog, n.names, slices.Clone(n.places), slices.Clone(n.from.marks)
	var b spNode
	err := p.parse(func() {
		b = p.compound(n.label, false)
		p.resolve()
	})
	defer func() { prog.vars, prog.anchors = prog.vars[:vars], prog.anchors[:anchors] }()
	if err != nil {
		return spFlow{}, err
	}
	f.vals = append(f.vals[:vars:vars], make([]store.Value, len(prog.vars)-vars)...)
	return r.exec(b)
}

// oracleBlock reads a block with its declarations before BEGIN.
func (p *spParser) oracleBlock(label *spLabel) *spBlock {
	b := &spBlock{label: label}
	n := p.names
	n.conds, n.cursors = map[string]*spCondition{}, map[string]*spCursor{}
	p.accept("DECLARE")
	p.declarations(b)
	p.expect("BEGIN")
	b.body = p.list("END", "EXCEPTION")
	if p.accept("EXCEPTION") {
		p.exceptions(b)
	}
	p.expect("END")
	p.endLabel(label)
	return b
}

// oracleBody reads the body of a program after AS or IS.
func (p *spParser) oracleBody() spNode {
	label := &spLabel{name: p.prog.name[strings.LastIndexByte(p.prog.name, '.')+1:], program: true}
	p.push()
	defer p.pop()
	b := p.oracleBlock(label)
	return b
}

// eachRow reads the rest of FOR name IN query or cursor.
func (p *spParser) eachRow(label *spLabel, name, open, end string) spNode {
	n := &spEach{label: label}
	outer := p.names.up
	if p.peek().text == "(" {
		text := p.until(open)
		n.cursor = &spCursor{names: outer, sql: nil}
		own := p.names
		p.names = outer
		n.cursor.sql = p.sqlText(strings.TrimSpace(text[1:len(text)-1]), true)
		p.names = own
		if n.cursor.sql.st.keeps() {
			p.failWith(1323, "Cursor SELECT must not have INTO")
		}
	} else {
		n.cursor = p.cursor()
		n.args = p.cursorArgs(n.cursor)
	}
	p.expect(open)
	t := p.rowOf(n.cursor.sql)
	n.slots = p.define(name, t)
	n.body = p.list("END")
	p.expect("END", end)
	p.endLabel(label)
	return n
}

// cursorArgs reads the arguments for a cursor.
func (p *spParser) cursorArgs(c *spCursor) (args []*spExpr) {
	if p.accept("(") {
		for {
			args = append(args, p.expr(",", ")"))
			if !p.accept(",") {
				break
			}
		}
		p.expect(")")
	}
	if len(args) != len(c.params) {
		p.failWith(4080, "Incorrect parameter count to cursor '"+c.name+"'")
	}
	return args
}

// The rest is about the running program.

// value returns a variable.
func (f *spFrame) value(slot int) *store.Value {
	if slot&ofPackage != 0 {
		return &f.pack.frame.vals[slot&^ofPackage]
	}
	return &f.vals[slot]
}

// column returns the definition of a variable.
func (p *spProgram) column(slot int) *store.Column {
	if slot&ofPackage != 0 {
		return p.pack.prog.vars[slot&^ofPackage]
	}
	return p.vars[slot]
}

func (p *spProgram) isCursor(slot int) bool {
	if slot&ofPackage != 0 {
		return p.pack.prog.cursors[slot&^ofPackage]
	}
	return p.cursors[slot]
}

func (n spInit) run(r *spRun) (spFlow, error) {
	if n.value != nil {
		return n.value.run(r)
	}
	for _, slot := range n.slots {
		*r.f.value(slot) = store.Value{}
	}
	return spFlow{}, nil
}

func (n *spSetRow) run(r *spRun) (spFlow, error) {
	r.s.forget()
	vals, err := r.evalRow(n.value)
	if err != nil {
		return spFlow{}, err
	}
	for i, slot := range n.group.slots {
		if err := r.assign(slot, vals[i]); err != nil {
			return spFlow{}, err
		}
	}
	return spFlow{}, nil
}

// evalRow computes the values of a row.
func (r *spRun) evalRow(e *spExpr) (vals []store.Value, err error) {
	st, err := e.statement(r.s)
	if err != nil {
		return nil, err
	}
	s := r.s
	before, row := s.assigning, s.returnsRow
	s.assigning, s.returnsRow, s.returned = true, true, nil
	defer func() { s.assigning, s.returnsRow, s.returned = before, row, nil }()
	switch {
	case e.query:
		var rows [][]store.Value
		st.into = func(all [][]store.Value) error { rows = all; return nil }
		if _, err := s.step(st, nil, false); err != nil {
			return nil, err
		}
		switch len(rows) {
		case 0:
			return make([]store.Value, e.fields), nil
		case 1:
			vals = rows[0]
		default:
			return nil, mysql.NewDefaultError(mysql.ER_SUBQUERY_NO_1_ROW)
		}
	default:
		err = s.computeWith(st, r.limitValues(e.limits), func(all []store.Value) { vals = slices.Clone(all) })
		if err != nil {
			return nil, err
		}
		if e.single { // NULL, or a function that returned a row
			if s.returned == nil && vals[0].IsNull() {
				return make([]store.Value, e.fields), nil
			}
			vals = s.returned
		}
	}
	if len(vals) != e.fields {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, e.fields)
	}
	return vals, nil
}

// asRow makes a statement out of SELECT row, which gives the values of the row.
func (e *spExpr) asRow(s *Session, st *statement) error {
	x := st.node.(*ast.SelectStmt)
	field := x.Fields.Fields[0]
	for {
		inner, isParen := field.Expr.(*ast.ParenthesesExpr)
		if !isParen {
			break
		}
		field.Expr = inner.Expr
	}
	switch v := field.Expr.(type) {
	case *ast.RowExpr:
		if len(v.Values) == 0 { // of a table that is not known yet
			return nil
		}
		if len(v.Values) != e.fields && !e.loose {
			return mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, e.fields)
		}
		x.Fields.Fields = nil
		for _, one := range v.Values {
			x.Fields.Fields = append(x.Fields.Fields, &ast.SelectField{Expr: one})
		}
		return nil
	case *ast.SubqueryExpr:
		n, isStatement := v.Query.(ast.StmtNode)
		if isStatement {
			st.node, st.tables, e.query = n, true, true
			return nil
		}
	case *ast.FuncCallExpr:
		if t := e.names.typeNamed(v.FnName.O); t != nil && t.record && v.Schema.O == "" && s.modes.oracle {
			if len(v.Args) != len(t.fields) {
				return mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(t.fields))
			}
			field.Expr = &ast.RowExpr{Values: v.Args}
			return e.asRow(s, st)
		}
		e.single = true
		return nil
	case ast.ValueExpr:
		if v.GetValue() == nil {
			e.single = true
			return nil
		}
	}
	if e.loose {
		return nil
	}
	return mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, e.fields)
}

// rowOfArgument returns the values of an argument for a parameter that is a row.
func (s *Session) rowOfArgument(x ast.ExprNode, fields int) (vals []store.Value, err error) {
	switch v := x.(type) {
	case *ast.ParenthesesExpr:
		return s.rowOfArgument(v.Expr, fields)
	case *ast.RowExpr:
		if len(v.Values) != fields {
			return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, fields)
		}
		err = s.compute(v.Values, func(all []store.Value) { vals = slices.Clone(all) })
		return vals, err
	case *ast.FuncCallExpr:
		before := s.returnsRow
		s.returnsRow, s.returned = true, nil
		err = s.compute([]ast.ExprNode{x}, func([]store.Value) {})
		vals, s.returnsRow, s.returned = s.returned, before, nil
		if err != nil {
			return nil, err
		}
	case *ast.SubqueryExpr:
		n, isStatement := v.Query.(ast.StmtNode)
		if !isStatement {
			break
		}
		st := &statement{node: n, tables: true, schema: s.schema, names: s.names}
		st.into = func(rows [][]store.Value) error {
			switch len(rows) {
			case 0:
				vals = make([]store.Value, fields)
			case 1:
				vals = rows[0]
			default:
				return mysql.NewDefaultError(mysql.ER_SUBQUERY_NO_1_ROW)
			}
			return nil
		}
		defer s.withoutSelectLimit()()
		if _, err = s.step(st, nil, false); err != nil {
			return nil, err
		}
	case ast.ValueExpr:
		if v.GetValue() == nil {
			return make([]store.Value, fields), nil
		}
	}
	if len(vals) != fields {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, fields)
	}
	return vals, nil
}

// openRows reads the rows of a cursor.
func (r *spRun) openRows(q *spSQL) (*spRows, error) {
	st, err := q.statement(r.s)
	if err != nil {
		return nil, err
	}
	c := &spRows{}
	st.into = func(rows [][]store.Value) error {
		c.rows, c.columns = rows, r.s.taken
		return nil
	}
	defer r.s.withoutSelectLimit()()
	if _, err := r.s.step(st, r.limitValues(q.limits), false); err != nil {
		return nil, err
	}
	return c, nil
}

// prepareCursor gives the parameters of a cursor their values.
func (r *spRun) prepareCursor(c *spCursor, args []*spExpr) error {
	vals := make([]store.Value, len(args))
	for i, a := range args {
		var err error
		if vals[i], err = r.eval(a); err != nil {
			return err
		}
	}
	for i, v := range vals {
		if err := r.assign(c.params[i], v); err != nil {
			return err
		}
	}
	return nil
}

func (n *spEach) run(r *spRun) (spFlow, error) {
	if err := r.prepareCursor(n.cursor, n.args); err != nil {
		return spFlow{}, err
	}
	rows, err := r.openRows(n.cursor.sql)
	if err != nil {
		return spFlow{}, err
	}
	if n.cursor.name != "" { // the body may ask for its attributes
		if r.f.open[n.cursor] != nil {
			return spFlow{}, errOpen
		}
		if r.f.open == nil {
			r.f.open = map[*spCursor]*spRows{}
		}
		r.f.open[n.cursor] = rows
		defer delete(r.f.open, n.cursor)
	}
	for rows.next < len(rows.rows) {
		row := rows.rows[rows.next]
		rows.next++
		rows.fetched = true
		if len(row) != len(n.slots) {
			return spFlow{}, mysql.NewError(1328, "Incorrect number of FETCH variables")
		}
		for i, slot := range n.slots {
			if err := r.assign(slot, row[i]); err != nil {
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
		}
		if err := r.s.interrupted(); err != nil {
			return spFlow{}, err
		}
	}
	rows.over = true
	return spFlow{}, nil
}

// opened returns the rows of an open cursor, or nil.
func (f *spFrame) opened(s *Session, c spCursorRef) *spRows {
	if c.spCursor != nil {
		return f.open[c.spCursor]
	}
	v := *f.value(c.slot)
	if v.IsNull() || v.N >= uint64(len(s.refs)) {
		return nil
	}
	return s.refs[v.N]
}

// openRef opens a cursor that a variable holds.
func (r *spRun) openRef(c spCursorRef, q *spSQL) error {
	rows, err := r.openRows(q)
	if err != nil {
		return err
	}
	s := r.s
	if v := *r.f.value(c.slot); !v.IsNull() && v.N < uint64(len(s.refs)) {
		s.refs[v.N] = rows
		return nil
	}
	at := slices.Index(s.refs, nil)
	if at < 0 {
		if limit, err := s.number("max_open_cursors"); err == nil && int64(len(s.refs)) >= int64(limit) {
			return mysql.NewError(4199, "Too many open cursors; max "+itoa(int(limit))+" cursors allowed")
		}
		at = len(s.refs)
		s.refs = append(s.refs, nil)
	}
	s.refs[at] = rows
	*r.f.value(c.slot) = store.IntValue(int64(at))
	return nil
}

// spRaised is an error made by RAISE.
type spRaised struct {
	*mysql.MyError
	cond *spCondition
}

func (e *spRaised) Unwrap() error { return e.MyError }

func (n *spRaise) run(r *spRun) (spFlow, error) {
	r.s.forget()
	c := n.cond
	if !c.own && c.code == mysql.ER_SP_FETCH_NO_DATA {
		r.s.note("Warning", c.code, noData)
		return spFlow{}, nil
	}
	e := &mysql.MyError{Code: 1644, State: cmp.Or(c.state, "45000"), Message: "Unhandled user-defined exception condition"}
	switch {
	case c.code == 1326:
		e = errNotOpen
	case c.code != 0:
		e = &mysql.MyError{Code: c.code, State: diagnostic{code: c.code}.sqlState(), Message: cmp.Or(mysql.MySQLErrName[c.code], c.name)}
	}
	r.s.note("Error", e.Code, e.Message)
	r.s.diag[len(r.s.diag)-1].state = e.State
	return spFlow{}, &spRaised{e, c}
}

// cursorAttribute compiles name%FOUND and the like, which are calls of a function
// after rewriting.
func (s *scope) cursorAttribute(x *ast.FuncCallExpr) (*expr, error) {
	text := func(i int) string { return x.Args[i].(ast.ValueExpr).GetString() }
	name, what := text(0), strings.ToUpper(text(1))
	out := &expr{typ: typ{kind: store.Int, width: store.BigInt}, src: -1}
	if strings.EqualFold(name, "SQL") {
		out.deps |= perRow
		out.eval = func(e *env) (store.Value, error) {
			n := e.session.rowCount
			switch what {
			case "ROWCOUNT":
				return store.IntValue(max(n, 0)), nil
			case "ISOPEN":
				return store.IntValue(0), nil
			}
			return truthValue(n > 0 == (what == "FOUND")), nil
		}
		return out, nil
	}
	ref := spCursorRef{}
	if s.names != nil {
		if ref.spCursor = s.names.cursor(name); ref.spCursor == nil {
			slot, found := s.names.slot(name)
			if !found || !s.names.isCursor(slot) {
				return nil, mysql.NewError(1324, "Undefined CURSOR: "+name)
			}
			ref.slot = slot
		}
	} else {
		return nil, mysql.NewError(1324, "Undefined CURSOR: "+name)
	}
	out.deps |= perRow
	out.eval = func(e *env) (store.Value, error) {
		if e.frame == nil {
			return store.Value{}, errTrial
		}
		c := e.frame.opened(e.session, ref)
		switch {
		case what == "ISOPEN":
			return truthValue(c != nil), nil
		case c == nil:
			return store.Value{}, errNotOpen
		case what == "ROWCOUNT":
			return store.IntValue(int64(c.next)), nil
		case !c.fetched && !c.over:
			return store.Value{}, nil
		}
		return truthValue(c.over == (what == "NOTFOUND")), nil
	}
	return out, nil
}

func truthValue(b bool) store.Value {
	if b {
		return store.IntValue(1)
	}
	return store.IntValue(0)
}

// rowType is that of a call of a function that returns a row.
var rowType = typ{kind: store.Int, width: store.BigInt, length: -1}

// lastCondition returns SQLCODE and SQLERRM, or nil.
func (s *scope) lastCondition(name string) *expr {
	if !s.session.modes.oracle {
		return nil
	}
	switch strings.ToUpper(name) {
	case "SQLCODE":
		return &expr{typ: typ{kind: store.Int, width: store.BigInt}, src: -1, deps: perRow, eval: func(e *env) (store.Value, error) {
			code, _ := e.condition()
			return store.IntValue(int64(code)), nil
		}}
	case "SQLERRM":
		return &expr{typ: typ{kind: store.String, length: 512}, src: -1, deps: perRow, eval: func(e *env) (store.Value, error) {
			code, message := e.condition()
			if code == 0 {
				message = "normal, successful completion"
			}
			return store.StringValue(message), nil
		}}
	}
	return nil
}

// condition is what SQLCODE and SQLERRM tell.
func (e *env) condition() (code uint16, message string) {
	if f := e.frame; f != nil && len(f.handling) > 0 {
		d := f.handling[len(f.handling)-1]
		return d.code, d.message
	}
	if n := len(e.session.diag); n > 0 {
		return e.session.diag[n-1].code, e.session.diag[n-1].message
	}
	return e.session.past.code, e.session.past.message
}

// forget empties the diagnostics for the next statement, but keeps the last one for
// SQLCODE.
func (s *Session) forget() {
	if n := len(s.diag); n > 0 {
		s.past = s.diag[n-1]
	} else {
		s.past = diagnostic{}
	}
	s.diag = nil
}

// dottedCalls joins the first two of three names before a parenthesis, which the
// parser library does not know: schema.package.function(). See apart.
func (t tokens) dottedCalls() (cuts []cut) {
	isName := func(i int) bool { return i >= 0 && i < len(t.list) && (t.list[i].kind == 'w' || t.list[i].kind == 'q') }
	for i := range t.list {
		if isName(i) && !t.at(i-1, ".") && t.at(i+1, ".") && isName(i+2) && t.at(i+3, ".") && isName(i+4) && (t.at(i+5, "(") || t.at(i-1, "CALL")) {
			cuts = append(cuts, cut{t.start(i), t.after(i + 2), quoteName(t.list[i].name() + inPackage + t.list[i+2].name())})
		}
	}
	return cuts
}

// inPackage stands between the names of a database and a package.
const inPackage = "\x09"

// apart splits what stands before the name of a routine.
func apart(name string) (schema, pack string) {
	if schema, pack, found := strings.Cut(name, inPackage); found {
		return schema, pack
	}
	return name, ""
}

// shown returns the text of a type in SHOW CREATE, where the names of tables have a
// schema.
func (t spType) shown(p *spParser) string {
	switch {
	case t.what == "ROW" || t.record && t.what == "":
		var fields []string
		for _, c := range t.fields {
			fields = append(fields, c.Name+" "+columnTypeName(c))
		}
		return "row(" + strings.Join(fields, ",") + ")"
	case strings.HasSuffix(t.what, " OF"):
		schema := p.s.quotesOf(quoteName(p.s.schema)) + "."
		if rest, plain := strings.CutPrefix(t.text, t.what+" "); plain && strings.Count(rest, ".") < strings.Count(t.what, "ROW")*-1+2 {
			return t.what + " " + schema + rest
		} else if !plain && strings.Count(t.text, ".") < strings.Count(t.what, "ROW")*-1+2 {
			return schema + t.text
		}
	}
	return t.text
}

// oracleSet finds an assignment without SET.
var oracleSet = regexp.MustCompile(`^\s*[\w$.@"]+\s*:=`)

// assignment reads name := value outside of a program.
func (p *spParser) assignment(t token) *custom {
	p.textUntil()
	name, value, _ := strings.Cut(p.text[t.at:p.peek().at], ":=")
	st, err := p.s.parseWithin(p.s.names, "SET "+name+"="+value)
	if err != nil {
		p.fail(err)
	}
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) { return s.run(st, nil, binary) })
}

// packageStatus reads SHOW PACKAGE [BODY] STATUS [LIKE ... | WHERE ...].
func (p *spParser) packageStatus() *custom {
	kind := p.packageKind()
	if kind == "" || !p.accept("STATUS") {
		return nil
	}
	st, err := p.s.parse("SHOW PROCEDURE STATUS " + p.textUntil())
	if err != nil {
		p.fail(err)
	}
	x, isShow := st.node.(*ast.ShowStmt)
	if !isShow {
		p.syntax()
	}
	return customStatement(func(s *Session, binary bool) (*mysql.Result, error) {
		a, err := s.rights()
		if err != nil {
			return nil, err
		}
		c, err := s.current()
		if err != nil {
			return nil, err
		}
		return s.list(routineStatus(a.visible(c), kind, s.compat), x, nil, binary)
	})
}
