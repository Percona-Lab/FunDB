package sql

import (
	"cmp"
	"fmt"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Error numbers that the protocol library does not define.
const (
	erNonDefaultForGenerated = 3105
	erCheckViolated          = 3819
	erCheckDuplicate         = 3822
	erCheckColumn            = 3820
)

// expressionText returns an expression of a table definition in the form in
// which it is stored: without the names of tables.
func expressionText(n ast.ExprNode) string {
	n.Accept(unqualify{})
	var joins []*ast.Join
	whole, _ := n.Accept(parentheses{&joins})
	n = whole.(ast.ExprNode)
	var b strings.Builder
	flags := format.RestoreStringSingleQuotes | format.RestoreStringEscapeBackslash | format.RestoreKeyWordLowercase |
		format.RestoreNameBackQuotes | format.RestoreSpacesAroundBinaryOperation
	if err := n.Restore(format.NewRestoreCtx(flags, &b)); err != nil {
		panic(err)
	}
	return polished(b.String())
}

type unqualify struct{}

func (unqualify) Enter(n ast.Node) (ast.Node, bool) {
	if c, isColumn := n.(*ast.ColumnName); isColumn {
		c.Schema, c.Table = ast.CIStr{}, ast.CIStr{}
	}
	return n, false
}

func (unqualify) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func parseExpression(text string) (ast.ExprNode, error) {
	n, err := parser.New().ParseOneStmt("SELECT "+text, "", "")
	if err != nil {
		return nil, fmt.Errorf("expression %s of a table definition: %w", text, err)
	}
	return n.(*ast.SelectStmt).Fields.Fields[0].Expr, nil
}

type columnNames struct{ names []string }

func (c *columnNames) Enter(n ast.Node) (ast.Node, bool) {
	if x, isColumn := n.(*ast.ColumnName); isColumn && !slices.Contains(c.names, x.Name.O) {
		c.names = append(c.names, x.Name.O)
	}
	return n, false
}

func (c *columnNames) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// columnsIn lists the columns that a stored expression reads.
func columnsIn(text string) []string {
	n, err := parseExpression(text)
	if err != nil {
		return nil
	}
	c := &columnNames{}
	n.Accept(c)
	return c.names
}

func (a *alteration) renameColumn(c *store.Column, name string) error {
	if by := a.dependent(c); by != "" {
		return mysql.NewError(3108, "Column '"+c.Name+"' has a generated column dependency.")
	}
	for _, x := range a.checks {
		if usesColumn(x.Expr, c.Name) {
			return mysql.NewError(3959, "Check constraint '"+x.Name+"' uses column '"+c.Name+"', hence column cannot be dropped or renamed.")
		}
	}
	if a.renamed == nil {
		a.renamed = map[string]string{}
	}
	a.renamed[strings.ToLower(c.Name)] = name
	c.Name = name
	return nil
}

// dependent returns the name of a generated column that reads c, if there is one.
func (d *design) dependent(c *store.Column) string {
	for _, x := range d.columns {
		if x != c && x.Generated != "" && slices.ContainsFunc(columnsIn(x.Generated), func(n string) bool { return strings.EqualFold(n, c.Name) }) {
			return x.Name
		}
	}
	return ""
}

func (d *design) addCheck(name string, n ast.ExprNode, enforced bool, column string) error {
	named := name != ""
	if name == "" {
		for i := 1; name == "" || d.hasCheck(name); i++ {
			name = d.name + "_chk_" + strconv.Itoa(i)
		}
	}
	if d.hasCheck(name) {
		return mysql.NewError(erCheckDuplicate, "Duplicate check constraint name '"+name+"'.")
	}
	text := expressionText(n)
	for _, c := range columnsIn(text) {
		switch {
		case column != "" && !strings.EqualFold(c, column):
			return mysql.NewError(3813, "Column check constraint '"+name+"' references other column.")
		case column == "" && d.find(c) == nil:
			return mysql.NewError(3820, "Check constraint '"+name+"' refers to non-existing column '"+c+"'.")
		}
	}
	if err := checkable(name, n); err != nil {
		return err
	}
	k := &store.Check{Name: name, Expr: text, NotEnforced: !enforced}
	if !named {
		d.unnamed = append(d.unnamed, k)
	}
	d.checks = append(d.checks, k)
	return nil
}

func usesColumn(text, name string) bool {
	return slices.ContainsFunc(columnsIn(text), func(n string) bool { return strings.EqualFold(n, name) })
}

// sortedChecks returns the constraints in the order in which MySQL shows them.
func sortedChecks(t *store.Table) []*store.Check {
	return slices.SortedStableFunc(slices.Values(t.Checks), func(a, b *store.Check) int {
		return strings.Compare(strings.ToLower(a.Name), strings.ToLower(b.Name))
	})
}

// checkable checks what a CHECK constraint says.
func checkable(name string, n ast.ExprNode) error {
	inner := n
	for {
		p, isParentheses := inner.(*ast.ParenthesesExpr)
		if !isParentheses {
			break
		}
		inner = p.Expr
	}
	switch x := inner.(type) {
	case *ast.ColumnNameExpr:
	case *driver.ValueExpr:
		if pmysql.HasIsBooleanFlag(x.GetType().GetFlag()) {
			return nil
		}
	case *ast.BinaryOperationExpr:
		if _, isArithmetic := arithmeticOps[x.Op]; !isArithmetic && !slices.Contains([]opcode.Op{opcode.And, opcode.Or, opcode.Xor, opcode.LeftShift, opcode.RightShift, opcode.IntDiv}, x.Op) {
			inner = nil
		}
	default:
		inner = nil
	}
	if inner != nil {
		return mysql.NewError(3812, "An expression of non-boolean type specified to a check constraint '"+name+"'.")
	}
	return nil
}

func (d *design) hasCheck(name string) bool {
	return slices.ContainsFunc(d.checks, func(c *store.Check) bool { return strings.EqualFold(c.Name, name) })
}

// orderChecks puts the constraints in the order in which the statement has them,
// of columns and of the table. of the table is what the parser lists last.
func (d *design) orderChecks(statement string) {
	var ofColumns, ofTable []*store.Check
	places := checkPlaces(statement)
	columns := 0
	for _, isTable := range places {
		if !isTable {
			columns++
		}
	}
	if len(places) != len(d.checks) {
		return
	}
	ofColumns, ofTable = d.checks[:columns], d.checks[columns:]
	var all []*store.Check
	for _, isTable := range places {
		if isTable {
			all, ofTable = append(all, ofTable[0]), ofTable[1:]
		} else {
			all, ofColumns = append(all, ofColumns[0]), ofColumns[1:]
		}
	}
	d.checks = all
	for _, k := range d.unnamed {
		k.Name = ""
	}
	for _, k := range all {
		for i := 1; k.Name == ""; i++ {
			if n := d.name + "_chk_" + strconv.Itoa(i); !d.hasCheck(n) {
				k.Name = n
			}
		}
	}
}

// checkPlaces tells for every CHECK in CREATE TABLE whether it is one of the
// table rather than part of a column definition.
func checkPlaces(statement string) (ofTable []bool) {
	l := &lexer{text: statement}
	depth, start := 0, false
	table := false
	for t := l.next(); t.kind != 0; t = l.next() {
		switch {
		case t.kind == 'c' && t.text == "(":
			depth++
			start = depth == 1
			continue
		case t.kind == 'c' && t.text == ")":
			depth--
		case t.kind == 'c' && t.text == "," && depth == 1:
			start = true
			continue
		case depth != 1:
		case start && t.is("CONSTRAINT"):
			table, start = true, false
			continue
		case t.is("CHECK"):
			ofTable = append(ofTable, start || table)
		case start:
			table = false
		}
		start = false
	}
	return ofTable
}

// renameChecks gives the constraints names after another table.
func (d *design) renameChecks(table string) {
	all := d.checks
	d.checks, d.name = nil, table
	for _, c := range all {
		for i := 1; ; i++ {
			if c.Name = table + "_chk_" + strconv.Itoa(i); !d.hasCheck(c.Name) {
				break
			}
		}
		d.checks = append(d.checks, c)
	}
}

// functional adds the hidden column that holds the values of an expression in
// an index. It is nil if the expression cannot be used.
func (d *design) functional(n ast.ExprNode) *store.Column {
	text := expressionText(n)
	for _, c := range d.columns {
		if c.Hidden && c.Generated == text {
			return c
		}
	}
	s := &scope{planner: &planner{session: &Session{modes: &modes{}}, catalog: &store.Catalog{}}, block: d.rowBlock(), clause: "functional index"}
	e, err := s.compile(n)
	if err != nil {
		return nil
	}
	c := columnFor(fmt.Sprintf("!hidden!%d", d.nextColumn), e.typ)
	c.Hidden, c.NotNull, c.Generated = true, false, text
	if c.Type == store.Text || c.Type == store.JSONType || d.add(c, nil) != nil {
		return nil
	}
	return c
}

// rowBlock is a block that reads one row of the table.
func (d *design) rowBlock() *block { return rowBlock(d.name, d.columns) }

func rowBlock(name string, columns []*store.Column) *block {
	src := &source{alias: name, used: make([]bool, len(columns))}
	for _, c := range columns {
		src.cols = append(src.cols, sourceColumn{typ: columnType(c), name: c.Name, hidden: c.Hidden})
	}
	return &block{sources: []*source{src}}
}

// withDefault gives a column for an expression that is not NULL the default MySQL
// chooses.
func withDefault(m *modes, c *store.Column) *store.Column {
	if !c.NotNull || c.Type == store.JSONType || c.Type == store.Text {
		return c
	}
	zero := implicitDefault(c)
	if c.Type == store.DateType || c.Type.IsTime() {
		if m.noZeroDate {
			return c
		}
		zero = store.Value{K: zero.K, Scale: zero.Scale}
	}
	c.Default = &zero
	return c
}

// columnFor returns the definition of a column that holds values of type t, as
// CREATE TABLE ... SELECT makes it.
func columnFor(name string, t typ) *store.Column {
	c := &store.Column{Name: name, NotNull: t.notNull}
	switch t.kind {
	case store.Int, store.Uint:
		c.Type, c.Unsigned = store.BigInt, t.kind == store.Uint
		if c.Type = t.integerWidth(); t.truth {
			c.Type = store.IntType
		}
		if c.Type == store.BitType {
			c.Length = t.length
		}
	case store.Decimal:
		c.Type, c.Scale = store.DecimalType, t.scale
		c.Length = min(max(t.length, t.scale+1), store.MaxDecimalDigits)
	case store.Float:
		c.Type = store.DoubleType
		if t.short {
			c.Type = store.FloatType
		}
		if t.scale > 0 { // FLOAT(7,2)
			c.Length, c.Scale = cmp.Or(t.length, 17+t.scale), t.scale
		}
	case store.Datetime:
		c.Type, c.Scale = store.DatetimeType, t.scale
	case store.Date:
		c.Type = store.DateType
	case store.Time:
		c.Type, c.Scale = store.TimeType, t.scale
	case store.JSON:
		c.Type = store.JSONType
	case store.String, store.Bytes, store.Enum, store.Set:
		c.Type, c.Length, c.Collation, c.Binary = store.Varchar, t.length, t.coll, t.kind == store.Bytes
		if limit := 16383; c.Length > limit {
			c.Type = store.Text
			for _, size := range textSizes[1:] {
				if c.Length = size.size; t.length <= size.size/4 || c.Binary && t.length <= size.size {
					break
				}
			}
		}
	default:
		c.Type, c.Binary = store.Varchar, true // NULL
	}
	return c
}

// program computes what a table definition derives from other columns.
type program struct {
	table     *store.Table
	defaults  map[int]*expr // DEFAULT (expression)
	generated []generated
	checks    []checked
}

type generated struct {
	col int
	*expr
}

type checked struct {
	name string
	view string // for WITH CHECK OPTION
	src  int    // as which the condition reads the row
	*expr
}

// checkView adds the conditions of the view src that rows must not violate.
func (p *program) checkView(src *source, number int) {
	for _, c := range src.checks {
		p.checks = append(p.checks, checked{view: src.schema + "." + src.alias, src: number, expr: c})
	}
}

func (p *planner) program(t *store.Table) (*program, error) {
	out := &program{table: t, defaults: map[int]*expr{}}
	own := *p
	own.names, p = nil, &own
	compile := func(text, clause string) (*expr, error) {
		n, err := parseExpression(text)
		if err != nil {
			return nil, err
		}
		s := &scope{planner: p, block: rowBlock(t.Name, t.Columns), clause: clause}
		return s.compile(n)
	}
	for i, c := range t.Columns {
		switch {
		case c.DefaultExpr != "":
			e, err := compile(c.DefaultExpr, "default value expression")
			if err != nil {
				return nil, err
			}
			out.defaults[i] = e
		case c.Generated != "":
			e, err := compile(c.Generated, "generated column function")
			if err != nil {
				return nil, err
			}
			out.generated = append(out.generated, generated{i, e})
		}
	}
	for _, c := range t.Checks {
		e, err := compile(c.Expr, "check constraint "+c.Name+" expression")
		if err != nil {
			return nil, err
		}
		if !c.NotEnforced {
			out.checks = append(out.checks, checked{name: c.Name, expr: e})
		}
	}
	return out, nil
}

func (s *Session) programFor(t *store.Table) (*program, error) {
	return (&planner{session: s, catalog: &store.Catalog{}, schema: s.schema}).program(t)
}

// finish computes the generated columns of row and checks its constraints.
func (p *program) finish(x *execution, row store.Row, number int, ignore bool) error {
	if len(p.generated)+len(p.checks) == 0 {
		return nil
	}
	e := &env{execution: x, rows: []store.Row{row}}
	for _, g := range p.generated {
		v, err := g.eval(e)
		if err != nil {
			return err
		}
		c := p.table.Columns[g.col]
		if row[g.col], err = assignIn(x, c, g.coerce(v), number, ignore || !x.session.modes.strict); err != nil {
			return err
		}
	}
	for _, c := range p.checks {
		if len(e.rows) <= c.src {
			e.rows = make([]store.Row, c.src+1)
		}
		e.rows[c.src] = row
		v, err := c.eval(e)
		if err != nil {
			return err
		}
		if c.view != "" && (v.IsNull() || !truth(v)) {
			return mysql.NewError(1369, "CHECK OPTION failed '"+c.view+"'")
		}
		if !v.IsNull() && !truth(v) {
			return mysql.NewError(erCheckViolated, "Check constraint '"+c.name+"' is violated.")
		}
	}
	return nil
}
