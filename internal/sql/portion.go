package sql

import (
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// portionCall is the function that stands for FOR PORTION OF: the name of the period, FROM
// and TO. In an UPDATE it is assigned to a column that does not exist, in a DELETE it is the
// first condition.
const portionCall = "fundb_portion"

const (
	erNotConstant = 1487
	erIsView      = 1965
)

// portion is FOR PORTION OF of an UPDATE or DELETE. What rows were before and after it stays
// as rows of their own.
type portion struct {
	table      *store.Table
	bounds     [2]ast.ExprNode
	values     [2]*expr
	program    *program
	start, end int
}

// runningPortion is a portion while the statement runs. nil stands for all of each row.
type runningPortion struct {
	*portion
	from, to store.Value // NULL if there is none
	ids      *autoIDs
	left     int // rows that were inserted
}

func portionOfCall(n ast.ExprNode) *ast.FuncCallExpr {
	if f, isCall := n.(*ast.FuncCallExpr); isCall && f.FnName.L == portionCall && len(f.Args) == 3 {
		return f
	}
	return nil
}

func portionSet(x *ast.UpdateStmt) *ast.FuncCallExpr {
	if len(x.List) == 0 || x.List[0].Column.Name.O != versionMark {
		return nil
	}
	return portionOfCall(x.List[0].Expr)
}

func portionWhere(where ast.ExprNode) (f *ast.FuncCallExpr, rest ast.ExprNode) {
	if f = portionOfCall(where); f != nil {
		return f, nil
	}
	b, isBinary := where.(*ast.BinaryOperationExpr)
	if !isBinary || b.Op != opcode.LogicAnd {
		return nil, where
	}
	if f = portionOfCall(b.L); f == nil {
		return nil, where
	}
	return f, b.R
}

// variableParts finds what FOR PORTION OF does not take.
type variableParts struct{ found bool }

func (v *variableParts) Enter(n ast.Node) (ast.Node, bool) {
	switch n := n.(type) {
	case *ast.ColumnNameExpr, *ast.SubqueryExpr, ast.ParamMarkerExpr:
		v.found = true
	case *ast.FuncCallExpr:
		v.found = v.found || slices.Contains([]string{"rand", "uuid", "uuid_short", "uuid_v4", "uuid_v7", "sys_guid", "sleep"}, n.FnName.L)
	}
	return n, v.found
}

func (v *variableParts) Leave(n ast.Node) (ast.Node, bool) { return n, !v.found }

func (s *scope) portionOf(f *ast.FuncCallExpr) (*portion, error) {
	name := f.Args[0].(ast.ValueExpr).GetString()
	if len(s.block.sources) != 1 {
		return nil, syntaxError("FOR PORTION OF")
	}
	src := s.block.sources[0]
	if src.joinView != nil || src.view != nil || src.columns != nil || src.table == nil {
		return nil, mysql.NewError(erIsView, "'"+src.alias+"' is a view")
	}
	t := src.table
	if t.Period == nil || !strings.EqualFold(t.Period.Name, name) {
		return nil, periodNotFound(name)
	}
	p := &portion{table: t, start: t.Period.Start, end: t.Period.End, bounds: [2]ast.ExprNode{f.Args[1], f.Args[2]}}
	for i, n := range p.bounds {
		var parts variableParts
		n.Accept(&parts)
		notConstant := mysql.NewError(erNotConstant, "Expression in FOR PORTION OF must be constant")
		if parts.found {
			return nil, notConstant
		}
		e, err := s.compile(n)
		if err != nil {
			return nil, err
		}
		if e.deps != 0 {
			return nil, notConstant
		}
		p.values[i] = e
	}
	var err error
	p.program, err = s.program(t)
	return p, err
}

// and returns the condition where and that a row is true at some time in the portion.
func (p *portion) and(where ast.ExprNode) ast.ExprNode {
	column := func(i int) ast.ExprNode {
		return &ast.ColumnNameExpr{Name: &ast.ColumnName{Name: ast.NewCIStr(p.table.Columns[i].Name)}}
	}
	both := func(l, r ast.ExprNode) ast.ExprNode {
		return &ast.BinaryOperationExpr{Op: opcode.LogicAnd, L: l, R: r}
	}
	out := both(&ast.BinaryOperationExpr{Op: opcode.LT, L: column(p.start), R: p.bounds[1]},
		&ast.BinaryOperationExpr{Op: opcode.GT, L: column(p.end), R: p.bounds[0]})
	if where != nil {
		out = both(out, where)
	}
	return out
}

// assignments adds those that cut the period to the portion.
func (p *portion) assignments(set []assignment) ([]assignment, error) {
	for _, a := range set {
		if a.col == p.start || a.col == p.end {
			return nil, mysql.NewError(erPeriodUpdated, "Column `"+p.table.Columns[a.col].Name+"` used in period `"+p.table.Period.Name+"` specified in update SET list")
		}
	}
	return append(set, assignment{col: p.start, cut: true}, assignment{col: p.end, cut: true}), nil
}

// begin computes the bounds. Those that are no dates fail if strict is set.
func (p *portion) begin(x *execution, ids *autoIDs, strict bool) (*runningPortion, error) {
	r := &runningPortion{portion: p, ids: ids}
	for i, to := range []*store.Value{&r.from, &r.to} {
		v, err := p.values[i].eval(&env{execution: x})
		if err != nil {
			return nil, err
		}
		if v.IsNull() {
			r.from, r.to = store.Value{}, store.Value{}
			return r, nil
		}
		c := *p.table.Columns[p.start]
		if *to, err = assignIn(x, &c, p.values[i].coerce(v), 1, !strict); err != nil {
			return nil, err
		}
	}
	return r, nil
}

// earlier compares two values of the columns of the period.
func earlier(a, b store.Value) bool {
	c, err := compare(a, b)
	return err == nil && c < 0
}

// covers tells whether a row is true at some time in the portion.
func (r *runningPortion) covers(row store.Row) bool {
	return r == nil || !r.from.IsNull() && earlier(r.from, r.to) && earlier(row[r.start], r.to) && earlier(r.from, row[r.end])
}

// within returns the start or the end of a row, cut to the portion.
func (r *runningPortion) within(col int, v store.Value) store.Value {
	if col == r.start && earlier(v, r.from) {
		return r.from
	}
	if col == r.end && earlier(r.to, v) {
		return r.to
	}
	return v
}

// leave inserts what of a row is before and after the portion.
func (r *runningPortion) leave(w *changer, old store.Row) error {
	if r == nil {
		return nil
	}
	if earlier(old[r.start], r.from) {
		if err := r.insert(w, old, r.end, r.from); err != nil {
			return err
		}
	}
	if earlier(r.to, old[r.end]) {
		return r.insert(w, old, r.start, r.to)
	}
	return nil
}

func (r *runningPortion) insert(w *changer, old store.Row, col int, v store.Value) error {
	t, x := r.table, w.x
	row := make(store.Row, len(old))
	copy(row, old)
	row[col] = v
	if start, end := t.RowTimes(); start >= 0 {
		row[start], row[end] = store.Value{}, store.Value{}
	}
	auto := t.AutoIncrement()
	if hidden, ids := t.RowIDs(); hidden >= 0 {
		id, err := x.session.db.AllocateIDs(ids, 1)
		if err != nil {
			return err
		}
		row[hidden] = store.UintValue(id)
	}
	own := store.Value{}
	if auto >= 0 && !t.KeepsID() {
		id, err := r.ids.take(r.left, 1, func() (uint64, error) { return x.session.db.AllocateIDs(t, 1) })
		if err != nil {
			return err
		}
		r.ids.hidden = true
		if id > maxInteger(t.Columns[auto]) {
			return mysql.NewDefaultError(mysql.ER_AUTOINC_READ_FAILED)
		}
		if own, err = assign(t.Columns[auto], store.UintValue(id), 1); err != nil {
			return err
		}
		row[auto] = own
	}
	r.left++
	if w.has("BEFORE", "INSERT") {
		if err := w.fire("BEFORE", "INSERT", nil, row); err != nil {
			return err
		}
		if err := checkNulls(t, row, nil); err != nil {
			return err
		}
	}
	if err := r.program.finish(x, row, 1, false); err != nil {
		return err
	}
	return w.insert(row)
}

// noOverlapsYet is the error for what MariaDB does not do with keys WITHOUT OVERLAPS either.
func noOverlapsYet() error {
	return mysql.NewError(mysql.ER_NOT_SUPPORTED_YET, "This version of MariaDB doesn't yet support 'WITHOUT OVERLAPS'")
}
