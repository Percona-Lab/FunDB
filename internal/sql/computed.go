package sql

import (
	"cmp"
	"fmt"
	mathbits "math/bits"
	"slices"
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
	if p, isParentheses := n.(*ast.ParenthesesExpr); isParentheses {
		if u, isUnary := p.Expr.(*ast.UnaryOperationExpr); isUnary && u.Op == opcode.Minus {
			n = u
		}
	}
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
	if err := a.neededBy(c); err != nil {
		return err
	}
	for _, x := range a.checks {
		if a.maria {
			if x.Expr = renamedIn(x.Expr, c.Name, name); x.Column != "" && strings.EqualFold(x.Column, c.Name) {
				x.Name, x.Column = name, name
			}
		} else if usesColumn(x.Expr, c.Name) {
			return mysql.NewError(3959, "Check constraint '"+x.Name+"' uses column '"+c.Name+"', hence column cannot be dropped or renamed.")
		}
	}
	if a.renamed == nil {
		a.renamed = map[string]string{}
	}
	a.renamed[strings.ToLower(c.Name)] = name
	a.renamePartitioning(c.Name, name)
	c.Name = name
	return nil
}

// neededBy returns an error if a generated column or an index reads c.
func (d *design) neededBy(c *store.Column) error {
	for _, x := range d.columns {
		if x != c && x.Generated != "" && usesColumn(x.Generated, c.Name) {
			if x.Hidden && !slices.ContainsFunc(d.indexes, func(ix *indexDesign) bool { return slices.Contains(ix.columns, x) }) {
				continue // its index was dropped
			}
			if x.Hidden {
				return mysql.NewError(3837, "Column '"+c.Name+"' has a functional index dependency and cannot be dropped or renamed.")
			}
			return mysql.NewError(3108, "Column '"+c.Name+"' has a generated column dependency.")
		}
	}
	return nil
}

func (d *design) addCheck(name string, n ast.ExprNode, enforced bool, column string) error {
	named, of := name != "", ""
	if d.maria && !named && column != "" && !d.hasCheck(column) {
		name, of, named = column, column, true
	}
	if name == "" {
		for i := 1; name == "" || d.hasCheck(name); i++ {
			name = d.nameCheck(i)
		}
	}
	if d.hasCheck(name) {
		return mysql.NewError(erCheckDuplicate, "Duplicate check constraint name '"+name+"'.")
	}
	if err := storable('c', name, n); err != nil {
		return err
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
	if err := checkable(name, n); err != nil && !d.maria {
		return err
	}
	k := &store.Check{Name: name, Column: of, Expr: text, NotEnforced: !enforced}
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
	if t.Temporary || slices.ContainsFunc(t.Checks, func(k *store.Check) bool { return strings.HasPrefix(k.Name, constraintPrefix) }) {
		return t.Checks
	}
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

// restrictions finds what the definition of a table cannot contain.
type restrictions struct {
	of       byte   // 'c'heck, 'g'enerated column, 'd'efault or 'i'ndex
	function string // that is not allowed; quoted if it is not a built-in one
	variable bool
	query    bool
}

// Functions whose result does not depend on their arguments only. DEFAULT can
// use most of them.
var (
	unstable = strings.Fields("now curdate curtime unix_timestamp utc_date utc_time utc_timestamp connection_id current_user user " +
		"rand uuid uuid_v4 uuid_v7 uuid_short database current_role")
	neverStored = strings.Fields("version found_rows row_count last_insert_id sleep get_lock is_free_lock is_used_lock release_lock release_all_locks " +
		"load_file benchmark values source_pos_wait")
	otherNames = map[string]string{"current_timestamp": "now", "localtime": "now", "localtimestamp": "now", "current_date": "curdate", "current_time": "curtime",
		"session_user": "user", "system_user": "user", "schema": "database", "master_pos_wait": "source_pos_wait"}
)

func (r *restrictions) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.VariableExpr:
		r.variable = true
	case *ast.SubqueryExpr, *ast.ExistsSubqueryExpr:
		r.query = true
	case *ast.ValuesExpr:
		r.function = cmp.Or(r.function, "values")
	case *ast.FuncCallExpr:
		name := x.FnName.L
		if name == "nextval" && r.of == 'd' {
			return n, true
		}
		name = cmp.Or(otherNames[name], name)
		switch {
		case name == "name_const":
			r.query = true
		case r.function != "":
		case x.Schema.L != "" || !isFunction(name) && !storedOracle[name] && !native(name) && !slices.Contains(unstable, name) && !slices.Contains(neverStored, name):
			r.function = quoteName(x.FnName.O)
		case slices.Contains(neverStored, name), r.of != 'd' && slices.Contains(unstable, name),
			(r.of == 'g' || r.of == 'i') && slices.Contains([]string{"sysdate", "random_bytes", "statement_digest"}, name):
			if r.function = name; name == "version" {
				r.function = "version()"
			}
		}
	}
	return n, r.query || r.variable
}

func (r *restrictions) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// storable checks that the expression of a table definition contains only what
// is allowed there. of is one of those of restrictions, name what it belongs to.
func storable(of byte, name string, n ast.ExprNode) error {
	r := &restrictions{of: of}
	n.Accept(r)
	what := map[byte]string{'c': "An expression of a check constraint ", 'g': "Expression of generated column ", 'd': "Default value expression of column ",
		'i': "Expression of functional index "}[of] + "'" + name + "'"
	numbers := map[byte][2]uint16{'c': {3814, 3815}, 'g': {3763, 3102}, 'd': {3770, 3769}, 'i': {3758, 3758}}[of]
	a := " a"
	if of == 'c' {
		a = ""
	}
	switch {
	case r.variable && of == 'c':
		return mysql.NewError(3816, what+" cannot refer to a user or system variable.")
	case r.variable:
		return mysql.NewError(3772, "Default value expression of column '"+name+"' cannot refer user or system variables.")
	case r.query, r.function != "" && of == 'i':
		return mysql.NewError(numbers[1], what+" contains"+a+" disallowed function.")
	case r.function != "":
		return mysql.NewError(numbers[0], what+" contains"+a+" disallowed function: "+r.function+".")
	}
	return nil
}

// checkReferences checks which columns the expressions of the definition use.
func (d *design) checkReferences() error {
	for i, c := range d.columns {
		text := cmp.Or(c.Generated, c.DefaultExpr)
		if text == "" {
			continue
		}
		for _, n := range columnsIn(text) {
			at := slices.IndexFunc(d.columns, func(o *store.Column) bool { return strings.EqualFold(o.Name, n) })
			if at < 0 {
				continue
			}
			o := d.columns[at]
			switch {
			case o.RowTime != "": // known only when the row is stored
				return unsupported("an expression with a ROW START or ROW END column in the definition of a table")
			case c.Hidden && o.AutoInc:
				for _, ix := range d.indexes {
					if slices.Contains(ix.columns, c) {
						return mysql.NewError(3754, "Functional index '"+ix.Name+"' cannot refer to an auto-increment column.")
					}
				}
			case c.Generated != "" && o.AutoInc:
				return mysql.NewError(3109, "Generated column '"+c.Name+"' cannot refer to auto-increment column.")
			case c.Generated != "" && !c.Hidden && o.Generated != "" && at >= i:
				return mysql.NewError(3107, "Generated column can refer only to generated columns defined prior to it.")
			case c.DefaultExpr != "" && o.AutoInc:
				return mysql.NewError(3768, "Default value expression of column '"+c.Name+"' cannot refer to an auto-increment column.")
			case c.DefaultExpr != "" && at >= i && (o.Generated != "" || o.DefaultExpr != ""):
				return mysql.NewError(3767, "Default value expression of column '"+c.Name+"' cannot refer to a column defined after it if that column is a generated column or has an expression as default value.")
			}
		}
	}
	for _, f := range d.foreign {
		action := f.OnUpdate == "CASCADE" || f.OnUpdate == "SET NULL" || f.OnDelete == "SET NULL"
		for _, c := range f.columns {
			switch {
			case c.Generated != "" && !c.Stored:
				return mysql.NewError(3733, "Foreign key '"+f.Name+"' uses virtual column '"+c.Name+"' which is not supported.")
			case c.Generated != "" && action:
				clause := "ON UPDATE CASCADE"
				if f.OnDelete == "SET NULL" {
					clause = "ON DELETE SET NULL"
				} else if f.OnUpdate == "SET NULL" {
					clause = "ON UPDATE SET NULL"
				}
				return mysql.NewError(3104, "Cannot define foreign key with "+clause+" clause on a generated column.")
			case (action || f.OnDelete == "CASCADE") && slices.ContainsFunc(d.columns, func(g *store.Column) bool {
				return g.Stored && slices.ContainsFunc(columnsIn(g.Generated), func(n string) bool { return strings.EqualFold(n, c.Name) })
			}):
				return mysql.NewDefaultError(mysql.ER_CANNOT_ADD_FOREIGN)
			}
		}
	}
	for _, k := range d.checks {
		for _, n := range columnsIn(k.Expr) {
			c := d.find(n)
			if c == nil {
				continue
			}
			if c.RowTime != "" {
				return unsupported("an expression with a ROW START or ROW END column in the definition of a table")
			}
			if c.AutoInc {
				return mysql.NewError(3818, "Check constraint '"+k.Name+"' cannot refer to an auto-increment column.")
			}
			for _, f := range d.foreign {
				if slices.Contains(f.columns, c) && (f.OnDelete == "SET NULL" || f.OnUpdate == "SET NULL" || f.OnUpdate == "CASCADE") {
					return mysql.NewError(3823, "Column '"+c.Name+"' cannot be used in a check constraint '"+k.Name+"': needed in a foreign key constraint '"+f.Name+"' referential action.")
				}
			}
		}
	}
	return nil
}

func (d *design) hasCheck(name string) bool {
	return slices.ContainsFunc(d.checks, func(c *store.Check) bool { return !c.Period && strings.EqualFold(c.Name, name) })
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
			if n := d.nameCheck(i); !d.hasCheck(n) {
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
	all := sortedChecks(&store.Table{Checks: d.checks})
	d.checks, d.name = nil, table
	for _, c := range all {
		for i := 1; c.Column == ""; i++ { // in the order in which MySQL shows them
			if c.Name = d.nameCheck(i); !d.hasCheck(c.Name) {
				break
			}
		}
		d.checks = append(d.checks, c)
	}
}

// functional adds the hidden column that holds the values of an expression in
// an index.
func (d *design) functional(n ast.ExprNode, index string) (*store.Column, error) {
	inner := n
	for {
		p, isParentheses := inner.(*ast.ParenthesesExpr)
		if !isParentheses {
			break
		}
		inner = p.Expr
	}
	if _, isColumn := inner.(*ast.ColumnNameExpr); isColumn {
		return nil, mysql.NewError(3762, "Functional index on a column is not supported. Consider using a regular index instead.")
	}
	if err := storable('i', cmp.Or(index, "functional_index"), n); err != nil {
		return nil, err
	}
	text := expressionText(n)
	for _, c := range d.columns {
		if c.Hidden && c.Generated == text {
			return c, nil
		}
	}
	s := &scope{planner: &planner{session: &Session{modes: &modes{}, global: &Settings{}}, catalog: &store.Catalog{}}, block: d.rowBlock(), clause: "functional index"}
	e, err := s.compile(n)
	if err != nil {
		return nil, err
	}
	c := columnFor(fmt.Sprintf("!hidden!%d", d.nextColumn), e.typ)
	c.Hidden, c.NotNull, c.Generated = true, false, text
	cast, isCast := inner.(*ast.FuncCastExpr)
	switch {
	case isCast && cast.Tp.IsArray():
		return nil, unsupported("indexes on the elements of a JSON array")
	case c.Type == store.JSONType:
		return nil, mysql.NewError(3753, "Cannot create a functional index on a function that returns a JSON or GEOMETRY value.")
	case c.Type == store.Text, c.Type.IsText() && c.Length > 512:
		return nil, mysql.NewError(3757, "Cannot create a functional index on an expression that returns a BLOB or TEXT. Please consider using CAST.")
	}
	return c, d.add(c, nil)
}

// rowBlock is a block that reads one row of the table.
func (d *design) rowBlock() *block { return rowBlock(d.name, d.columns) }

func rowBlock(name string, columns []*store.Column) *block {
	src := &source{alias: name, used: make([]bool, len(columns)), definition: &store.Table{Name: name, Columns: columns}}
	for _, c := range columns {
		src.cols = append(src.cols, sourceColumn{typ: columnType(c), name: c.Name, hidden: c.Hidden})
	}
	return &block{sources: []*source{src}}
}

// withDefault gives a column for an expression that is not NULL the default MySQL
// chooses.
func withDefault(m *modes, c *store.Column) *store.Column {
	if !c.NotNull || c.Type.IsAddress() || c.Type == store.JSONType || c.Type == store.Text || c.Type == store.VectorType || c.Type == store.GeometryType {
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
		if t.width == store.TimestampType {
			c.Type = t.width
		}
	case store.Date:
		c.Type = store.DateType
	case store.Time:
		c.Type, c.Scale = store.TimeType, t.scale
	case store.JSON:
		c.Type = store.JSONType
	case store.UUID, store.Inet6, store.Inet4:
		c.Type = t.kind.AddressType()
	case store.String, store.Bytes, store.Enum, store.Set:
		if t.isGeometry() {
			c.Type, c.Shape = store.GeometryType, t.shape
			break
		}
		if t.isVector() {
			c.Type, c.Length = store.VectorType, t.length/4
			break
		}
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
	vectors   []int // columns with a VECTOR index: all have the same number of dimensions
	// selected are the parts of a partitioned table that the statement names, nil for all.
	selected []bool
}

type generated struct {
	col int
	*expr
}

type checked struct {
	name   string
	view   string // for WITH CHECK OPTION
	column string // in whose definition MariaDB has it
	src    int    // as which the condition reads the row
	*expr
}

// checkView adds the conditions of the view src that rows must not violate.
func (p *program) checkView(src *source, number int) {
	number = max(number, src.number)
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
	for _, ix := range t.FullText {
		if ix.Vector != nil {
			out.vectors = append(out.vectors, ix.Columns[0])
		}
	}
	for _, c := range t.Checks {
		e, err := compile(c.Expr, "check constraint "+c.Name+" expression")
		if err != nil {
			return nil, err
		}
		if !c.NotEnforced {
			out.checks = append(out.checks, checked{name: c.Name, column: c.Column, expr: e})
		}
	}
	return out, nil
}

func (s *Session) programFor(t *store.Table) (*program, error) {
	return (&planner{session: s, catalog: &store.Catalog{}, schema: s.schema}).program(t)
}

// finish computes the generated columns of row and checks its constraints.
// joined are the rows that the statement joins with it, for the conditions of
// views.
func (p *program) finish(x *execution, row store.Row, number int, ignore bool, joined ...store.Row) error {
	for _, i := range p.vectors {
		if c, v := p.table.Columns[i], row[i]; !v.IsNull() && len(v.S) != 4*c.Length {
			return wrongDimensions(c, len(v.S)/4)
		}
	}
	if len(p.generated)+len(p.checks) == 0 {
		return p.placed(row)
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
	unchecked := len(p.checks) > 0 && x.session.maria() && !x.session.isOn("check_constraint_checks")
	for _, c := range p.checks {
		if unchecked && c.view == "" {
			continue
		}
		if c.view != "" {
			e.rows = make([]store.Row, max(len(joined), c.src+1, mathbits.Len64(sourcesOnly(c.deps)&^perRow)))
			copy(e.rows, joined)
			e.rows[c.src] = row
		}
		v, err := c.eval(e)
		if err != nil {
			return err
		}
		if c.view != "" && (v.IsNull() || !truth(v)) {
			return mysql.NewError(1369, "CHECK OPTION failed '"+c.view+"'")
		}
		if !v.IsNull() && !truth(v) {
			if x.session.maria() {
				if c.column != "" {
					c.name = p.table.Name + "." + c.column
				}
				return &mysql.MyError{Code: erConstraintFailed, State: "23000", Message: "CONSTRAINT `" + c.name + "` failed for " + quoteName(p.table.Schema) + "." + quoteName(p.table.Name)}
			}
			if c.called == "json_schema_valid" {
				x.warn("Error", erSchemaFailed, x.unfit+".")
			}
			return mysql.NewError(erCheckViolated, "Check constraint '"+c.name+"' is violated.")
		}
	}
	return p.placed(row)
}
