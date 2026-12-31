package sql

import (
	"cmp"
	"encoding/hex"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"
)

// This file has the SQL statements of sql_mode=ORACLE: what the parser does not
// know is changed in the text, and what means something else than in the other
// modes gets a name of its own in the parsed statement. So a view, or the
// expression of a column, means the same in all modes. plsql.go has the stored
// programs and orafunc.go the functions.

// oracleTypes are data types by their names in Oracle.
var oracleTypes = map[string]string{"VARCHAR2": "VARCHAR", "NUMBER": "DECIMAL", "RAW": "VARBINARY", "CLOB": "LONGTEXT", "BLOB": "LONGBLOB", "DATE": "DATETIME"}

// typeSchemas can stand before a type or function and tell whose it is.
var typeSchemas = []string{"MARIADB_SCHEMA", "ORACLE_SCHEMA", "MAXDB_SCHEMA"}

// oracleType returns the change for the data type at token i, and whether there
// is one.
func (t tokens) oracleType(i int, oracle bool) (c cut, changed bool) {
	from := i
	if i < len(t.list) && t.list[i].isOne(typeSchemas...) && t.at(i+1, ".") {
		oracle = t.at(i, "ORACLE_SCHEMA")
		i += 2
	}
	if i >= len(t.list) || t.list[i].kind != 'w' {
		return c, false
	}
	name := t.list[i].text
	if other := oracleTypes[strings.ToUpper(name)]; oracle && other != "" {
		name = other
		if t.at(i, "NUMBER") && !t.at(i+1, "(") {
			name = "DOUBLE"
		} else if t.at(i, "BLOB") && t.at(i+1, "(") {
			name = "BLOB"
		}
	} else if from == i {
		return c, false
	}
	return cut{t.start(from), t.after(i), name}, true
}

// columnTypes returns the changes for the types in CREATE TABLE and ALTER TABLE.
func (t tokens) columnTypes(oracle bool) (cuts []cut) {
	if !t.at(0, "CREATE") && !t.at(0, "ALTER", "TABLE") && !t.at(0, "ALTER", "IGNORE", "TABLE") {
		return nil
	}
	isName := func(i int) bool { return i < len(t.list) && (t.list[i].kind == 'w' || t.list[i].kind == 'q') }
	column := func(i int) { // a name and a type
		if isName(i) && !t.list[i].isOne("PRIMARY", "UNIQUE", "KEY", "INDEX", "CONSTRAINT", "CHECK", "FOREIGN", "FULLTEXT", "SPATIAL", "PERIOD") {
			if c, changed := t.oracleType(i+1, oracle); changed {
				cuts = append(cuts, c)
			}
		}
	}
	if t.at(0, "CREATE") {
		i := 1
		for t.at(i, "OR", "REPLACE") || t.at(i, "TEMPORARY") {
			i++
			if t.at(i, "REPLACE") {
				i++
			}
		}
		if !t.at(i, "TABLE") {
			return nil
		}
		for i < len(t.list) && !t.at(i, "(") {
			i++
		}
		if t.at(i+1, "SELECT") || t.at(i+1, "LIKE") {
			return nil
		}
		for end := t.closing(i); i < end; {
			column(i + 1)
			for i++; i < end && !t.at(i, ","); i++ {
				if t.at(i, "(") {
					i = t.closing(i)
				}
			}
		}
		return cuts
	}
	for i := range t.list {
		j := i + 1
		switch {
		case t.at(i, "ADD"), t.at(i, "MODIFY"), t.at(i, "CHANGE"):
			if t.at(j, "COLUMN") {
				j++
			}
			if t.at(j, "IF", "NOT", "EXISTS") {
				j += 3
			} else if t.at(j, "IF", "EXISTS") {
				j += 2
			}
			if t.at(i, "CHANGE") {
				j++
			}
			if !t.at(j, "(") {
				column(j)
				continue
			}
			for end := t.closing(j); j < end; { // ADD (a INT, b INT)
				column(j + 1)
				for j++; j < end && !t.at(j, ","); j++ {
					if t.at(j, "(") {
						j = t.closing(j)
					}
				}
			}
		}
	}
	return cuts
}

// outerMark is the function that stands for (+).
const outerMark = "\x08outer"

// oracleCuts returns the changes for sql_mode=ORACLE.
func (t tokens) oracleCuts() []cut {
	cuts := t.columnTypes(true)
	replace := func(i, j int, text string) { cuts = append(cuts, cut{t.start(i), t.after(j - 1), text}) }
	isName := func(i int) bool { return i >= 0 && i < len(t.list) && (t.list[i].kind == 'w' || t.list[i].kind == 'q') }
	queries, unnamed := []bool{false}, 0 // whether the parentheses around begin with SELECT after FROM
	for i := range t.list {
		alone := !t.at(i-1, ".") && !t.at(i-1, "AS") && !t.at(i+1, ".") && !t.at(i+1, "(") && t.list[i].kind == 'w'
		switch {
		case t.at(i, "("):
			queries = append(queries, (t.at(i+1, "SELECT") || t.at(i+1, "WITH") || t.at(i+1, "VALUES") || t.at(i+1, "(", "SELECT")) &&
				(t.at(i-1, "FROM") || t.at(i-1, "JOIN") || t.at(i-1, ",") && t.inFrom(i-1)))
			if t.at(i+1, "+") && t.at(i+2, ")") && isName(i-1) {
				first := i - 1
				for first >= 2 && t.at(first-1, ".") && isName(first-2) {
					first -= 2
				}
				cuts = append(cuts, cut{t.start(first), t.start(first), "`" + outerMark + "`("})
				replace(i, i+3, ")")
			}
		case t.at(i, ")"):
			if len(queries) > 1 {
				if queries[len(queries)-1] && (i+1 == len(t.list) || t.list[i+1].kind == 'c' && !t.at(i+1, "(") || t.list[i+1].isOne(afterTable...)) {
					unnamed++
					cuts = append(cuts, cut{t.after(i), t.after(i), " AS `__unnamed_" + strconv.Itoa(unnamed) + "`"})
				}
				queries = queries[:len(queries)-1]
			}
		case t.at(i, ".") && (t.at(i+1, "NEXTVAL") || t.at(i+1, "CURRVAL")) && !t.at(i+2, "(") && !t.at(i+2, "."):
			first := i
			if isName(i - 1) {
				if first--; t.at(first-1, ".") && isName(first-2) {
					first -= 2
				}
			}
			call := "NEXTVAL("
			if t.at(i+1, "CURRVAL") {
				call = "LASTVAL("
			}
			if first < i {
				call += t.text[t.start(first):t.start(i)] + ")"
				if t.at(first-1, "DEFAULT") {
					call = "'" + expressionMark + hex.EncodeToString([]byte("("+call+")")) + "'"
				}
				replace(first, i+2, call)
			}
		case t.at(i, "%") && isName(i-1) && i+1 < len(t.list) && t.list[i+1].isOne("FOUND", "NOTFOUND", "ISOPEN", "ROWCOUNT") && !t.at(i+2, "("):
			replace(i-1, i+2, "CURSOR_ATTRIBUTE('"+strings.ReplaceAll(t.list[i-1].name(), "'", "''")+"','"+t.list[i+1].text+"')")
		case t.at(i, ":") && i+1 < len(t.list) && t.list[i+1].isOne("NEW", "OLD") && t.at(i+2, "."):
			replace(i, i+1, "")
		case t.at(i, "AS", "VARCHAR2") && t.at(i+2, "("):
			replace(i+1, i+2, "CHAR")
		case t.list[i].text == pipeName && t.at(i+1, "("):
			replace(i, i+1, "CONCAT")
		case alone && t.at(i, "SYSDATE"):
			replace(i, i+1, "SYSDATE()")
		case alone && t.at(i, "ROWNUM"):
			replace(i, i+1, "ROWNUM()")
		case t.at(i, "MINUS") && i > 0 && (t.at(i+1, "SELECT") || t.at(i+1, "(") || t.at(i+1, "ALL") || t.at(i+1, "DISTINCT") || t.at(i+1, "VALUES")):
			replace(i, i+1, "EXCEPT")
		case t.at(i, "SELECT", "UNIQUE"):
			replace(i+1, i+2, "DISTINCT")
		case t.at(i, "STORAGE") && t.at(0, "TRUNCATE") && (t.at(i-1, "DROP") || t.at(i-1, "REUSE")) && i+1 == len(t.list):
			replace(i-1, i+1, "")
		}
	}
	return cuts
}

// inFrom reports whether the comma at i separates tables.
func (t tokens) inFrom(i int) bool {
	depth := 0
	for i--; i >= 0; i-- {
		switch {
		case t.at(i, ")"):
			depth++
		case t.at(i, "("):
			if depth--; depth < 0 {
				return false
			}
		case depth == 0 && t.at(i, "FROM"):
			return true
		case depth == 0 && t.list[i].isOne("SELECT", "WHERE", "BY", "HAVING", "SET", "VALUES", "LIMIT", "ON", "USING"):
			return t.list[i].isOne("ON", "USING")
		}
	}
	return false
}

// schemaCuts returns the changes for functions with the name of a dialect before
// them, such as oracle_schema.concat().
func (t tokens) schemaCuts() (cuts []cut) {
	for i := range t.list {
		if !t.list[i].isOne(typeSchemas...) || !t.at(i+1, ".") || i+3 >= len(t.list) || !t.at(i+3, "(") || t.at(i-1, ".") {
			continue
		}
		name := t.list[i+2].name()
		if t.at(i, "ORACLE_SCHEMA") {
			if other := oracleFunctions[strings.ToLower(name)]; other != "" {
				name = other
			}
		} else if t.at(i, "MARIADB_SCHEMA") && oracleFunctions[strings.ToLower(name)] != "" {
			name = plainSpelling(name)
		}
		if name == "trim_oracle" { // whose arguments the parser does not know
			end, from := t.closing(i+3), 0
			for j := i + 4; j < end; j++ {
				if t.at(j, "(") {
					j = t.closing(j)
				} else if t.at(j, "FROM") {
					from = j
				}
			}
			if from > 0 && end < len(t.list) {
				first, where := i+4, 0
				if at := slices.IndexFunc([]string{"BOTH", "LEADING", "TRAILING"}, t.list[first].is); at >= 0 {
					first, where = first+1, at
				}
				cut1 := "' '"
				if first < from {
					cut1 = t.text[t.start(first):t.start(from)]
				}
				cuts = append(cuts, cut{t.start(i), t.after(end), "trim_oracle(" + t.text[t.after(from):t.start(end)] + ", " + cut1 + ", " + strconv.Itoa(where) + ")"})
				continue
			}
		}
		cuts = append(cuts, cut{t.start(i), t.after(i + 2), name})
		if name == "substr_oracle" { // (text FROM position FOR length)
			for j := i + 4; j < t.closing(i+3); j++ {
				if t.at(j, "(") {
					j = t.closing(j)
				} else if t.at(j, "FROM") || t.at(j, "FOR") {
					cuts = append(cuts, cut{t.start(j), t.after(j), ","})
				}
			}
		}
	}
	return cuts
}

// plainSpelling spells the name of a function so that fromOracle leaves it alone.
func plainSpelling(name string) string {
	b := []byte(strings.ToLower(name))
	for i := 1; i < len(b); i += 2 {
		if b[i] >= 'a' && b[i] <= 'z' {
			b[i] -= 'a' - 'A'
		}
	}
	return string(b)
}

// noEmptyText turns empty literals into NULL for EMPTY_STRING_IS_NULL.
type noEmptyText struct{}

func (noEmptyText) Enter(n ast.Node) (ast.Node, bool) { return n, false }

func (noEmptyText) Leave(n ast.Node) (ast.Node, bool) {
	if x, isValue := n.(*driver.ValueExpr); isValue && x.Kind() == driver.KindString && x.GetString() == "" {
		return ast.NewValueExpr(nil, "", ""), true
	}
	return n, true
}

// oracleFunctions have the names of functions that work in another way in Oracle.
var oracleFunctions = map[string]string{"concat": "concat_operator_oracle", "substr": "substr_oracle", "substring": "substr_oracle", "trim": "trim_oracle",
	"ltrim": "ltrim_oracle", "rtrim": "rtrim_oracle", "lpad": "lpad_oracle", "rpad": "rpad_oracle", "replace": "replace_oracle", "decode": "decode_oracle",
	"regexp_replace": "regexp_replace_oracle", "length": "char_length"}

// fromOracle changes a statement that was parsed in sql_mode=ORACLE.
type fromOracle struct {
	s   *Session
	err error
}

func (v *fromOracle) Enter(n ast.Node) (ast.Node, bool) { return n, v.err != nil }

// pipes arranges expressions with || and other operators, because the parser
// lets || bind most closely.
type pipes struct{}

func (pipes) Enter(n ast.Node) (ast.Node, bool) { return n, false }

func (pipes) Leave(n ast.Node) (ast.Node, bool) {
	e, isExpr := n.(ast.ExprNode)
	if !isExpr {
		return n, true
	}
	mixed := negated(e) != nil
	switch x := e.(type) {
	case *ast.BinaryOperationExpr:
		mixed = precedence(x) > 0 && (isPipe(x.L) || isPipe(x.R))
	case *ast.FuncCallExpr:
		mixed = isPipe(x) && (precedence(x.Args[0]) > 0 && !isPipe(x.Args[0]) || precedence(x.Args[1]) > 0 || negated(x.Args[0]) != nil || negated(x.Args[1]) != nil)
	}
	if !mixed {
		return n, true
	}
	c := chain{}
	c.add(e)
	return c.build(1), true
}

// isPipe reports whether e is a || or a sign before one.
func isPipe(e ast.ExprNode) bool {
	f, isCall := e.(*ast.FuncCallExpr)
	return isCall && f.FnName.O == pipeName && len(f.Args) == 2 || negated(e) != nil
}

// pipeName is the name that the parser gives to the function that || stands for.
// oracleCuts writes the name of the function CONCAT() differently.
const pipeName = "concat"

// precedence tells how closely an operator binds in Oracle, where || is one of
// those that add. It is 0 for other expressions.
func precedence(e ast.ExprNode) int {
	switch x := e.(type) {
	case *ast.BinaryOperationExpr:
		switch x.Op {
		case opcode.Plus, opcode.Minus:
			return 1
		case opcode.Mul, opcode.Div, opcode.Mod, opcode.IntDiv:
			return 2
		}
	case *ast.FuncCallExpr:
		if isPipe(x) {
			return 1
		}
	}
	return 0
}

// negated returns the || that a sign was applied to by the parser, although the
// sign belongs to its first operand.
func negated(e ast.ExprNode) ast.ExprNode {
	if x, isSign := e.(*ast.UnaryOperationExpr); isSign && x.Op != opcode.Not && x.Op != opcode.Not2 {
		if _, isCall := x.V.(*ast.FuncCallExpr); isCall && precedence(x.V) > 0 {
			return x.V
		}
	}
	return nil
}

// chain is an expression of operands with operators between them.
type chain struct {
	operands []ast.ExprNode
	ops      []ast.ExprNode
}

func (c *chain) add(e ast.ExprNode) {
	if v := negated(e); v != nil {
		at := len(c.operands)
		c.add(v)
		sign := *e.(*ast.UnaryOperationExpr)
		sign.V = c.operands[at]
		c.operands[at] = &sign
		return
	}
	if precedence(e) == 0 {
		c.operands = append(c.operands, e)
		return
	}
	switch x := e.(type) {
	case *ast.BinaryOperationExpr:
		c.add(x.L)
		c.ops = append(c.ops, x)
		c.add(x.R)
	case *ast.FuncCallExpr:
		c.add(x.Args[0])
		c.ops = append(c.ops, x)
		c.add(x.Args[1])
	}
}

// build returns the expression with the operators that bind at least as closely as low.
func (c *chain) build(low int) ast.ExprNode {
	left := c.operands[0]
	c.operands = c.operands[1:]
	for len(c.ops) > 0 && precedence(c.ops[0]) >= low {
		op := c.ops[0]
		c.ops = c.ops[1:]
		right := c.build(precedence(op) + 1)
		switch x := op.(type) {
		case *ast.BinaryOperationExpr:
			left = &ast.BinaryOperationExpr{Op: x.Op, L: left, R: right}
		case *ast.FuncCallExpr:
			left = &ast.FuncCallExpr{FnName: ast.NewCIStr(pipeName), Args: []ast.ExprNode{left, right}}
		}
	}
	return left
}

func (v *fromOracle) Leave(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.FuncCallExpr:
		other := oracleFunctions[x.FnName.L]
		if other == "" || x.Schema.O != "" {
			break
		}
		if x.FnName.O == plainSpelling(x.FnName.O) {
			x.FnName = ast.NewCIStr(x.FnName.L)
			break
		}
		if other == "trim_oracle" {
			where := 0
			if len(x.Args) == 3 {
				if d, isDirection := x.Args[2].(*ast.TrimDirectionExpr); isDirection {
					where = map[ast.TrimDirectionType]int{ast.TrimLeading: 1, ast.TrimTrailing: 2}[d.Direction]
				}
			}
			if len(x.Args) > 1 {
				x.Args = append(x.Args[:2:2], ast.NewValueExpr(where, "", ""))
			}
		}
		x.FnName = ast.NewCIStr(other)
	case *ast.SelectStmt:
		v.err = v.s.outerJoins(x.From, &x.Where, x.Fields)
	case *ast.UpdateStmt:
		v.err = v.s.outerJoins(x.TableRefs, &x.Where, nil)
	case *ast.DeleteStmt:
		v.err = v.s.outerJoins(x.TableRefs, &x.Where, nil)
	}
	return n, v.err == nil
}

// inOracle changes parsed statements for sql_mode=ORACLE.
func (s *Session) inOracle(nodes []ast.StmtNode) error {
	v := &fromOracle{s: s}
	for _, n := range nodes {
		n.Accept(pipes{})
		n.Accept(v)
	}
	return v.err
}

// The errors about (+).
var (
	errOuterCycle = mysql.NewError(4232, "Invalid usage of (+) operator: cycle dependencies")
	errOuterMix   = mysql.NewError(4236, "Invalid usage of (+) operator: mixed with other type of join")
	errOuterFunc  = mysql.NewError(4235, "Invalid usage of (+) operator: used in OR, IN or ROW operation")
)

// marked finds the columns with (+) in an expression.
type marked struct {
	s      *Session
	joined *joinedTables
	marks  []string // the tables of columns with (+)
	plain  []string // and of those without
	column string   // the last one with (+)
	list   bool     // one is in a row or a list with others
	remove bool
}

func (m *marked) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.FuncCallExpr:
		if x.FnName.O != outerMark {
			break
		}
		if c, isColumn := x.Args[0].(*ast.ColumnNameExpr); isColumn {
			m.marks, m.column = append(m.marks, m.joined.tableOf(m.s, c.Name)), c.Name.Name.O
		}
		return n, true
	case *ast.ColumnNameExpr:
		m.plain = append(m.plain, m.joined.tableOf(m.s, x.Name))
	case *ast.RowExpr:
		m.list = m.list || hasMark(x.Values)
	case *ast.PatternInExpr:
		m.list = m.list || len(x.List) > 1 && hasMark(x.List)
	case *ast.SubqueryExpr:
		return n, true
	}
	return n, false
}

func hasMark(list []ast.ExprNode) bool {
	return slices.ContainsFunc(list, func(n ast.ExprNode) bool {
		x, isCall := n.(*ast.FuncCallExpr)
		return isCall && x.FnName.O == outerMark
	})
}

func (m *marked) Leave(n ast.Node) (ast.Node, bool) {
	if x, isCall := n.(*ast.FuncCallExpr); isCall && m.remove && x.FnName.O == outerMark {
		return x.Args[0], true
	}
	return n, true
}

// joinedTables are the tables of a query with their names in it.
type joinedTables struct {
	list  []*ast.TableSource
	names []string
	mixed bool // there are joins with ON and the like
}

func (j *joinedTables) add(n ast.ResultSetNode) {
	switch x := n.(type) {
	case *ast.Join:
		if x.Right != nil && (x.Tp != ast.CrossJoin || x.On != nil || x.Using != nil || x.NaturalJoin || x.StraightJoin || x.ExplicitParens) {
			j.mixed = true
		}
		j.add(x.Left)
		if x.Right != nil {
			j.add(x.Right)
		}
	case *ast.TableSource:
		name := x.AsName.L
		if t, isTable := x.Source.(*ast.TableName); isTable && name == "" {
			name = t.Name.L
		}
		j.list, j.names = append(j.list, x), append(j.names, name)
	default:
		j.mixed = true
	}
}

// tableOf returns the name of the table that has a column, or nothing.
func (j *joinedTables) tableOf(s *Session, c *ast.ColumnName) string {
	if c.Table.O != "" {
		for i, name := range j.names {
			t, isTable := j.list[i].Source.(*ast.TableName)
			if name == c.Table.L && (c.Schema.O == "" || isTable && j.list[i].AsName.O == "" && strings.EqualFold(c.Schema.O, cmp.Or(t.Schema.O, s.schema))) {
				return name
			}
		}
		return ""
	}
	catalog, err := s.current()
	if err != nil {
		return ""
	}
	for i, t := range j.list {
		n, isTable := t.Source.(*ast.TableName)
		if !isTable {
			continue
		}
		if t := catalog.Table(cmp.Or(n.Schema.O, s.schema), n.Name.O); t != nil && t.Column(c.Name.O) >= 0 {
			return j.names[i]
		}
	}
	return ""
}

// outerJoins turns the conditions with (+) of a statement into LEFT JOINs. fields is
// the list of a SELECT.
func (s *Session) outerJoins(from *ast.TableRefsClause, where *ast.ExprNode, fields *ast.FieldList) error {
	if *where == nil {
		return nil
	}
	var conds, rest []ast.ExprNode
	var all func(n ast.ExprNode)
	all = func(n ast.ExprNode) {
		if b, isBinary := unparenthesized(n).(*ast.BinaryOperationExpr); isBinary && b.Op == opcode.LogicAnd {
			all(b.L)
			all(b.R)
			return
		}
		conds = append(conds, n)
	}
	all(*where)
	if !slices.ContainsFunc(conds, func(n ast.ExprNode) bool {
		m := &marked{s: s, joined: &joinedTables{}}
		n.Accept(m)
		return len(m.marks) > 0
	}) {
		return nil
	}
	tables := &joinedTables{}
	if from != nil {
		tables.add(from.TableRefs)
	}
	type link struct {
		on   []ast.ExprNode
		from map[string]bool // the tables that must come before
	}
	links := map[string]*link{}
	for _, c := range conds {
		m := &marked{s: s, joined: tables}
		c.Accept(m)
		if len(m.marks) == 0 {
			rest = append(rest, c)
			continue
		}
		table := m.marks[0]
		switch i := slices.IndexFunc(m.marks, func(t string) bool { return t != table }); {
		case m.list:
			return errOuterFunc
		case table == "":
			x := &ast.ColumnName{Name: ast.NewCIStr(m.column)}
			return mysql.NewError(4233, "Invalid usage of (+) operator with outer reference "+x.Name.O)
		case i >= 0:
			return mysql.NewError(4234, "Invalid usage of (+) operator: both tables "+table+" and "+m.marks[i]+" are of INNER type in the relation")
		case tables.mixed:
			return errOuterMix
		case slices.Contains(m.plain, table):
			return errOuterCycle
		}
		l := links[table]
		if l == nil {
			l = &link{from: map[string]bool{}}
			links[table] = l
		}
		for _, t := range m.plain {
			if t != "" {
				l.from[t] = true
			}
		}
		m.remove = true
		n, _ := c.Accept(m)
		l.on = append(l.on, n.(ast.ExprNode))
	}
	for table, l := range links {
		if len(l.from) == 0 { // nothing that it could be joined to
			rest = append(rest, l.on...)
			delete(links, table)
			for _, on := range l.on {
				text, err := restored(on)
				if err != nil {
					return err
				}
				s.note("Warning", 4237, "Oracle outer join operator (+) ignored in '"+s.quotesOf(text)+"'")
			}
		}
	}
	placed := map[string]bool{}
	var tree *ast.Join
	var order []string
	add := func(i int, l *link) {
		placed[tables.names[i]] = true
		order = append(order, tables.names[i])
		if tree == nil {
			tree = &ast.Join{Left: tables.list[i]}
			return
		}
		j := &ast.Join{Left: tree, Right: tables.list[i], Tp: ast.CrossJoin}
		if tree.Right == nil {
			j.Left = tree.Left
		}
		if l != nil {
			j.Tp = ast.LeftJoin
			j.On = &ast.OnCondition{Expr: together(l.on)}
		}
		tree = j
	}
	for i, name := range tables.names {
		if links[name] == nil {
			add(i, nil)
		}
	}
	for len(order) < len(tables.names) {
		before := len(order)
		for i, name := range tables.names {
			l := links[name]
			if l == nil || placed[name] {
				continue
			}
			ready := tree != nil
			for t := range l.from {
				ready = ready && placed[t]
			}
			if ready {
				add(i, l)
			}
		}
		if len(order) == before {
			return errOuterCycle
		}
	}
	from.TableRefs, *where = tree, together(rest)
	if fields == nil || slices.Equal(order, tables.names) {
		return nil
	}
	var out []*ast.SelectField // * has the columns in the order of the tables as they were
	for _, f := range fields.Fields {
		if f.WildCard == nil || f.WildCard.Table.O != "" {
			out = append(out, f)
			continue
		}
		for _, name := range tables.names {
			out = append(out, &ast.SelectField{WildCard: &ast.WildCardField{Table: ast.NewCIStr(name)}})
		}
	}
	fields.Fields = out
	return nil
}

// together joins conditions with AND.
func together(list []ast.ExprNode) (out ast.ExprNode) {
	for _, c := range list {
		if out == nil {
			out = c
		} else {
			out = &ast.BinaryOperationExpr{Op: opcode.LogicAnd, L: out, R: c}
		}
	}
	return out
}

// numbersRows reports whether an expression has ROWNUM, not counting subqueries.
func numbersRows(n ast.Node) bool {
	v := &rowNumbers{}
	n.Accept(v)
	return v.found
}

type rowNumbers struct{ found bool }

func (v *rowNumbers) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.FuncCallExpr:
		v.found = v.found || x.FnName.L == "rownum"
	case *ast.SubqueryExpr:
		return n, true
	}
	return n, v.found
}

func (v *rowNumbers) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// withoutNumbered takes the conditions with ROWNUM out of conds.
func (b *block) withoutNumbered(conds []*cond) []*cond {
	if !b.numbers {
		return conds
	}
	return slices.DeleteFunc(conds, func(c *cond) bool {
		if c.node == nil || !numbersRows(c.node) {
			return false
		}
		b.numbered, b.ends = append(b.numbered, c), b.ends || endsAt(c.node)
		return true
	})
}

// numbering counts the rows for ROWNUM and leaves out those for which the
// conditions with it do not hold. A row that is left out does not count.
func (r *running) numbering(fn func() error) error {
	last, over := uint64(0), false
	err := r.scanned(func() error {
		r.env.number = last + 1
		if ok, err := allHold(r.numbered, r.env); err != nil {
			return err
		} else if !ok {
			if r.ends { // it will not hold for later ones either
				over = true
				return errStop
			}
			return nil
		}
		last++
		return fn()
	})
	if over && err == errStop {
		return nil
	}
	return err
}

// endsAt reports whether a condition is ROWNUM < n or ROWNUM <= n.
func endsAt(n ast.ExprNode) bool {
	x, isBinary := unparenthesized(n).(*ast.BinaryOperationExpr)
	if !isBinary {
		return false
	}
	l, r := x.L, x.R
	switch x.Op {
	case opcode.LT, opcode.LE:
	case opcode.GT, opcode.GE:
		l, r = r, l
	default:
		return false
	}
	f, isCall := unparenthesized(l).(*ast.FuncCallExpr)
	_, isValue := unparenthesized(r).(ast.ValueExpr)
	return isCall && f.FnName.L == "rownum" && isValue
}

// oracleNames shows the functions of this mode in a query as they are called.
func (s *Session) oracleNames(text string) string {
	if !strings.Contains(text, "_oracle") && (!s.modes.oracle || s.logging) {
		return text
	}
	if s.logging {
		return oracleInMySQL(text)
	}
	schema := "oracle_schema."
	if s.modes.oracle {
		schema = ""
	}
	t := tokensOf(text, 0)
	var cuts []cut
	for i := range t.list {
		if !t.at(i+1, "(") || t.at(i-1, ".") {
			continue
		}
		name := t.list[i].name()
		plain := strings.TrimSuffix(name, "_oracle")
		if name == "concat_operator_oracle" {
			plain = "concat"
		} else if s.modes.oracle && name == "length" && t.list[i].kind == 'w' {
			plain, schema = "octet_length", ""
		} else if s.modes.oracle && oracleFunctions[name] != "" && t.list[i].kind == 'w' {
			cuts = append(cuts, cut{t.start(i), t.start(i), "mariadb_schema."})
			continue
		} else if oracleFunctions[plain] != name {
			continue
		}
		cuts = append(cuts, cut{t.start(i), t.after(i), schema + plain})
		if name != "trim_oracle" {
			continue
		}
		end, first, commas := t.closing(i+1), t.after(i+1), []int(nil)
		for j := i + 2; j < end; j++ {
			if t.at(j, "(") {
				j = t.closing(j)
			} else if t.at(j, ",") {
				commas = append(commas, j)
			}
		}
		if len(commas) != 2 {
			continue
		}
		where := map[string]string{"1": "leading ", "2": "trailing "}[t.list[commas[1]+1].text]
		cuts = append(cuts, cut{first, first, where + strings.TrimSpace(text[t.after(commas[0]):t.start(commas[1])]) + " from "},
			cut{t.start(commas[0]), t.start(end), ""})
	}
	return applied(text, cuts)
}

// shownFor changes a definition as the SQL mode asks for.
func (s *Session) shownFor(text string) string {
	if at := strings.LastIndex(text, "\n) ENGINE="); at >= 0 && strings.Contains(s.modes.text, "NO_TABLE_OPTIONS") {
		rest := text[at:]
		if text = text[:at] + "\n)"; strings.HasSuffix(rest, " WITH SYSTEM VERSIONING") {
			text += " WITH SYSTEM VERSIONING"
		}
	}
	if s.modes.oracle && strings.HasPrefix(text, "CREATE T") { // where DATE has a time
		text = strings.NewReplacer("` date ", "` mariadb_schema.date ", "` date,", "` mariadb_schema.date,", "` date\n", "` mariadb_schema.date\n").Replace(text)
	}
	return s.quotesOf(text)
}

// quotesOf changes the quotes around names in a definition for ANSI_QUOTES.
func (s *Session) quotesOf(text string) string {
	if s.logging || !s.modes.parser.HasANSIQuotesMode() {
		return text
	}
	var out strings.Builder
	l, copied := &lexer{text: text}, 0
	for t := l.next(); t.kind != 0; t = l.next() {
		if t.kind == 'q' {
			out.WriteString(text[copied:t.at] + `"` + strings.ReplaceAll(t.name(), `"`, `""`) + `"`)
			copied = l.at
		} else if t.kind == 'v' && strings.HasPrefix(t.text, "@`") { // the host of a definer
			out.WriteString(text[copied:t.at+1] + `"` + strings.ReplaceAll(userName(t.text), `"`, `""`) + `"`)
			copied = l.at
		}
	}
	return out.String() + text[copied:]
}

// isOracle reports whether a list of SQL modes has ORACLE.
func isOracle(mode string) bool { return strings.Contains(","+mode+",", ",ORACLE,") }

// quotedIn changes the quotes in the first part of a definition for the SQL mode in
// which it was made.
func quotedIn(mode, text string) string {
	if !strings.Contains(mode, "ANSI_QUOTES") {
		return text
	}
	return (&Session{modes: &modes{parser: pmysql.ModeANSIQuotes}}).quotesOf(text)
}
