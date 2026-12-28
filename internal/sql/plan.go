package sql

import (
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// scalar is a constant or a statement parameter.
type scalar struct {
	param int // -1: constant
	val   store.Value
}

func (s scalar) eval(args []store.Value) store.Value {
	if s.param >= 0 {
		return args[s.param]
	}
	return s.val
}

type predicate struct {
	col int
	op  opcode.Op // EQ, NE, LT, LE, GT, GE
	arg scalar
}

// access is how a statement finds its rows: WHERE is a conjunction of
// comparisons on integer columns, and those on leading primary key columns
// narrow the rows that are read.
type access struct {
	table *store.Table
	preds []predicate
	point []scalar // set when every primary key column is fixed by "="
	limit *scalar
	skip  *scalar
}

// assignment sets col to arg, or to base col plus or minus arg.
type assignment struct {
	col  int
	base int // -1: plain value
	neg  bool
	arg  scalar
	dflt bool // SET col = DEFAULT
}

type selectPlan struct {
	access
	columns []int
	count   bool // SELECT COUNT(*)
	locking bool
	fields  []*mysql.Field
}

type insertPlan struct {
	table *store.Table
	rows  [][]assignment // one entry per table column
}

type updatePlan struct {
	access
	set []assignment
}

type deletePlan struct{ access }

// planner turns a parsed DML statement into a plan for one catalog version.
type planner struct {
	catalog *store.Catalog
	schema  string // current database
}

func (p *planner) plan(n ast.StmtNode) (any, error) {
	switch s := n.(type) {
	case *ast.SelectStmt:
		return p.selectStmt(s)
	case *ast.InsertStmt:
		return p.insertStmt(s)
	case *ast.UpdateStmt:
		return p.updateStmt(s)
	case *ast.DeleteStmt:
		return p.deleteStmt(s)
	}
	return nil, unsupported("this statement")
}

func (p *planner) resolve(n *ast.TableName) (*store.Table, error) {
	schema := n.Schema.O
	if schema == "" {
		schema = p.schema
	}
	if schema == "" {
		return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	if len(n.PartitionNames) > 0 || n.TableSample != nil || n.AsOf != nil || len(n.IndexHints) > 0 {
		return nil, unsupported("table modifiers and index hints")
	}
	if t := p.catalog.Table(schema, n.Name.O); t != nil {
		return t, nil
	}
	return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, n.Name.O)
}

// singleTable resolves a FROM clause of exactly one table and returns the
// name columns may be qualified with.
func (p *planner) singleTable(refs *ast.TableRefsClause) (*store.Table, string, error) {
	if refs == nil || refs.TableRefs == nil || refs.TableRefs.Right != nil {
		return nil, "", unsupported("statements on several tables")
	}
	src, isSource := refs.TableRefs.Left.(*ast.TableSource)
	if !isSource {
		return nil, "", unsupported("joins")
	}
	name, isName := src.Source.(*ast.TableName)
	if !isName {
		return nil, "", unsupported("subqueries")
	}
	t, err := p.resolve(name)
	if err != nil {
		return nil, "", err
	}
	if src.AsName.O != "" {
		return t, src.AsName.O, nil
	}
	return t, name.Name.O, nil
}

func column(t *store.Table, alias string, n *ast.ColumnName, clause string) (int, error) {
	full := n.OrigColName()
	if (n.Table.O != "" && n.Table.O != alias) || (n.Schema.O != "" && n.Schema.O != t.Schema) {
		return -1, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, full, clause)
	}
	i := t.Column(n.Name.O)
	if i < 0 {
		return -1, mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, full, clause)
	}
	return i, nil
}

// constant evaluates literals, optionally negated, and parameters.
func constant(e ast.ExprNode) (scalar, error) {
	none := scalar{param: -1}
	switch x := e.(type) {
	case *driver.ParamMarkerExpr:
		return scalar{param: x.Order}, nil
	case *driver.ValueExpr:
		switch x.Kind() {
		case driver.KindNull:
			return none, nil
		case driver.KindInt64:
			none.val = store.IntValue(x.GetInt64())
			return none, nil
		case driver.KindUint64:
			none.val = store.UintValue(x.GetUint64())
			return none, nil
		case driver.KindString:
			none.val = store.StringValue(x.GetString())
			return none, nil
		}
		return none, unsupported("literals other than integers and strings")
	case *ast.ParenthesesExpr:
		return constant(x.Expr)
	case *ast.UnaryOperationExpr:
		v, err := constant(x.V)
		if err != nil {
			return v, err
		}
		if x.Op == opcode.Minus && v.param < 0 && v.val.IsInteger() && v.val.N <= 1<<63 {
			v.val = store.IntValue(-int64(v.val.N))
			return v, nil
		}
	}
	return none, unsupported("this expression")
}

func (p *planner) access(t *store.Table, alias string, where ast.ExprNode, order *ast.OrderByClause, limit *ast.Limit) (access, error) {
	a := access{table: t}
	if order != nil {
		return a, unsupported("ORDER BY")
	}
	if where != nil {
		if err := a.conjunct(where, alias); err != nil {
			return a, err
		}
	}
	for _, c := range t.PrimaryKey {
		for _, q := range a.preds {
			if q.col == c && q.op == opcode.EQ {
				a.point = append(a.point, q.arg)
				break
			}
		}
	}
	if len(a.point) < len(t.PrimaryKey) {
		a.point = nil
	}
	if limit != nil {
		n, err := constant(limit.Count)
		if err != nil {
			return a, err
		}
		a.limit = &n
		if limit.Offset != nil {
			o, err := constant(limit.Offset)
			if err != nil {
				return a, err
			}
			a.skip = &o
		}
	}
	return a, nil
}

var mirrored = map[opcode.Op]opcode.Op{
	opcode.EQ: opcode.EQ, opcode.NE: opcode.NE, opcode.LT: opcode.GT,
	opcode.LE: opcode.GE, opcode.GT: opcode.LT, opcode.GE: opcode.LE,
}

func (a *access) conjunct(e ast.ExprNode, alias string) error {
	switch x := e.(type) {
	case *ast.ParenthesesExpr:
		return a.conjunct(x.Expr, alias)
	case *ast.BetweenExpr:
		if x.Not {
			return unsupported("NOT BETWEEN")
		}
		if err := a.compare(x.Expr, opcode.GE, x.Left, alias); err != nil {
			return err
		}
		return a.compare(x.Expr, opcode.LE, x.Right, alias)
	case *ast.BinaryOperationExpr:
		if x.Op == opcode.LogicAnd {
			if err := a.conjunct(x.L, alias); err != nil {
				return err
			}
			return a.conjunct(x.R, alias)
		}
		if flipped, isCompare := mirrored[x.Op]; isCompare {
			if _, onLeft := x.L.(*ast.ColumnNameExpr); onLeft {
				return a.compare(x.L, x.Op, x.R, alias)
			}
			return a.compare(x.R, flipped, x.L, alias)
		}
	}
	return unsupported("WHERE conditions other than comparisons joined by AND")
}

func (a *access) compare(l ast.ExprNode, op opcode.Op, r ast.ExprNode, alias string) error {
	name, isColumn := l.(*ast.ColumnNameExpr)
	if !isColumn {
		return unsupported("WHERE conditions that do not compare a column with a constant")
	}
	c, err := column(a.table, alias, name.Name, "where clause")
	if err != nil {
		return err
	}
	if !a.table.Columns[c].Type.IsInteger() {
		return unsupported("WHERE conditions on string columns")
	}
	arg, err := constant(r)
	if err != nil {
		return err
	}
	a.preds = append(a.preds, predicate{c, op, arg})
	return nil
}

func (p *planner) selectStmt(s *ast.SelectStmt) (*selectPlan, error) {
	switch {
	case s.Kind != ast.SelectStmtKindSelect || s.With != nil || s.SelectIntoOpt != nil:
		return nil, unsupported("this form of SELECT")
	case s.Distinct:
		return nil, unsupported("SELECT DISTINCT")
	case s.GroupBy != nil || s.Having != nil || len(s.WindowSpecs) > 0:
		return nil, unsupported("GROUP BY, HAVING and window functions")
	}
	t, alias, err := p.singleTable(s.From)
	if err != nil {
		return nil, err
	}
	pl := &selectPlan{}
	if s.LockInfo != nil {
		switch s.LockInfo.LockType {
		case ast.SelectLockNone:
		case ast.SelectLockForUpdateSkipLocked, ast.SelectLockForShareSkipLocked:
			return nil, unsupported("SKIP LOCKED")
		default:
			pl.locking = true
		}
	}
	for _, f := range s.Fields.Fields {
		if f.WildCard != nil {
			if q := f.WildCard.Table.O; q != "" && q != alias {
				return nil, mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, q)
			}
			for i, c := range t.Columns {
				pl.columns = append(pl.columns, i)
				pl.fields = append(pl.fields, columnField(t, i, c.Name))
			}
			continue
		}
		switch x := f.Expr.(type) {
		case *ast.ColumnNameExpr:
			c, err := column(t, alias, x.Name, "field list")
			if err != nil {
				return nil, err
			}
			name := f.AsName.O
			if name == "" {
				name = x.Name.Name.O
			}
			pl.columns = append(pl.columns, c)
			pl.fields = append(pl.fields, columnField(t, c, name))
		case *ast.AggregateFuncExpr:
			if !isCountStar(x) || len(s.Fields.Fields) > 1 {
				return nil, unsupported("aggregates other than a single COUNT(*)")
			}
			pl.count = true
			pl.fields = []*mysql.Field{valueField(fieldName(f), store.IntValue(0))}
		default:
			return nil, unsupported("expressions in the select list")
		}
	}
	if pl.access, err = p.access(t, alias, s.Where, s.OrderBy, s.Limit); err != nil {
		return nil, err
	}
	return pl, nil
}

func isCountStar(x *ast.AggregateFuncExpr) bool {
	if !strings.EqualFold(x.F, "count") || x.Distinct || len(x.Args) != 1 {
		return false
	}
	v, isValue := x.Args[0].(*driver.ValueExpr) // the parser turns * into 1
	return isValue && v.Kind() != driver.KindNull
}

func fieldName(f *ast.SelectField) string {
	if f.AsName.O != "" {
		return f.AsName.O
	}
	return strings.TrimSpace(f.Text())
}

func (p *planner) insertStmt(s *ast.InsertStmt) (*insertPlan, error) {
	switch {
	case s.IsReplace:
		return nil, unsupported("REPLACE")
	case s.IgnoreErr:
		return nil, unsupported("INSERT IGNORE")
	case len(s.OnDuplicate) > 0:
		return nil, unsupported("ON DUPLICATE KEY UPDATE")
	case s.Select != nil:
		return nil, unsupported("INSERT ... SELECT")
	case len(s.Returning) > 0 || len(s.PartitionNames) > 0 || s.RowAlias.O != "":
		return nil, unsupported("this form of INSERT")
	}
	t, alias, err := p.singleTable(s.Table)
	if err != nil {
		return nil, err
	}
	var cols []int
	seen := map[int]bool{}
	for _, n := range s.Columns {
		c, err := column(t, alias, n, "field list")
		if err != nil {
			return nil, err
		}
		if seen[c] {
			return nil, mysql.NewDefaultError(mysql.ER_FIELD_SPECIFIED_TWICE, n.Name.O)
		}
		seen[c] = true
		cols = append(cols, c)
	}
	if s.Columns == nil {
		for i := range t.Columns {
			cols = append(cols, i)
		}
	}
	pl := &insertPlan{table: t}
	for r, list := range s.Lists {
		row := make([]assignment, len(t.Columns))
		for i := range row {
			row[i] = assignment{col: i, base: -1, dflt: true}
		}
		if len(list) != len(cols) && (len(list) > 0 || s.Columns != nil && len(cols) > 0) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, r+1)
		}
		for i, e := range list {
			if d, isDefault := e.(*ast.DefaultExpr); isDefault && d.Name == nil {
				continue
			}
			v, err := constant(e)
			if err != nil {
				return nil, err
			}
			row[cols[i]] = assignment{col: cols[i], base: -1, arg: v}
		}
		pl.rows = append(pl.rows, row)
	}
	return pl, nil
}

func (p *planner) updateStmt(s *ast.UpdateStmt) (*updatePlan, error) {
	if s.MultipleTable || s.IgnoreErr || s.With != nil || len(s.Returning) > 0 {
		return nil, unsupported("this form of UPDATE")
	}
	t, alias, err := p.singleTable(s.TableRefs)
	if err != nil {
		return nil, err
	}
	pl := &updatePlan{}
	for _, as := range s.List {
		c, err := column(t, alias, as.Column, "field list")
		if err != nil {
			return nil, err
		}
		if t.InPrimaryKey(c) {
			return nil, unsupported("updating primary key columns")
		}
		a, err := setExpr(t, alias, c, as.Expr)
		if err != nil {
			return nil, err
		}
		pl.set = append(pl.set, a)
	}
	if pl.access, err = p.access(t, alias, s.Where, s.Order, s.Limit); err != nil {
		return nil, err
	}
	return pl, nil
}

// setExpr accepts constants, DEFAULT, and "column + constant" or
// "column - constant" on integer columns.
func setExpr(t *store.Table, alias string, c int, e ast.ExprNode) (assignment, error) {
	a := assignment{col: c, base: -1}
	var err error
	switch x := e.(type) {
	case *ast.DefaultExpr:
		if x.Name != nil {
			return a, unsupported("DEFAULT(column)")
		}
		a.dflt = true
		return a, nil
	case *ast.ColumnNameExpr:
		if a.base, err = column(t, alias, x.Name, "field list"); err != nil {
			return a, err
		}
		if !t.Columns[a.base].Type.IsInteger() {
			return a, unsupported("copying string columns in UPDATE")
		}
		a.arg = scalar{param: -1, val: store.IntValue(0)}
		return a, nil
	case *ast.BinaryOperationExpr:
		name, isColumn := x.L.(*ast.ColumnNameExpr)
		if !isColumn || (x.Op != opcode.Plus && x.Op != opcode.Minus) {
			return a, unsupported("this expression")
		}
		if a.base, err = column(t, alias, name.Name, "field list"); err != nil {
			return a, err
		}
		if !t.Columns[a.base].Type.IsInteger() {
			return a, unsupported("arithmetic on string columns")
		}
		a.neg = x.Op == opcode.Minus
		a.arg, err = constant(x.R)
		return a, err
	}
	a.arg, err = constant(e)
	return a, err
}

func (p *planner) deleteStmt(s *ast.DeleteStmt) (*deletePlan, error) {
	if s.IsMultiTable || s.IgnoreErr || s.With != nil || len(s.Returning) > 0 {
		return nil, unsupported("this form of DELETE")
	}
	t, alias, err := p.singleTable(s.TableRefs)
	if err != nil {
		return nil, err
	}
	a, err := p.access(t, alias, s.Where, s.Order, s.Limit)
	if err != nil {
		return nil, err
	}
	return &deletePlan{a}, nil
}
