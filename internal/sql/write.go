package sql

import (
	"math"
	"slices"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// plan is an executable statement. The writes it returns take effect only when
// the caller applies them, which it does if the plan is still current.
type plan interface {
	run(x *execution, ids *autoIDs, binary bool) (*mysql.Result, *store.Batch, error)
}

type selectPlan struct {
	*block
	fields []*mysql.Field
}

type insertPlan struct {
	table *store.Table
	cols  []int     // target columns
	rows  [][]*expr // nil: DEFAULT
	from  *block    // INSERT ... SELECT
}

type assignment struct {
	col int
	*expr
}

type updatePlan struct {
	*block
	table *store.Table
	set   []assignment
}

type deletePlan struct {
	*block
	table *store.Table
}

func (p *planner) plan(n ast.StmtNode) (plan, error) {
	switch s := n.(type) {
	case *ast.SelectStmt:
		b, err := p.selectBlock(s, nil)
		if err != nil {
			return nil, err
		}
		pl := &selectPlan{block: b}
		for _, o := range b.out {
			pl.fields = append(pl.fields, o.field)
		}
		return pl, nil
	case *ast.InsertStmt:
		return p.insertStmt(s)
	case *ast.UpdateStmt:
		return p.updateStmt(s)
	case *ast.DeleteStmt:
		return p.deleteStmt(s)
	}
	return nil, unsupported("this statement")
}

func (p *selectPlan) run(x *execution, _ *autoIDs, binary bool) (*mysql.Result, *store.Batch, error) {
	b := &resultBuilder{fields: p.fields, binary: binary}
	err := p.block.run(x, nil, func(_ *env, vals []store.Value) error {
		b.add(vals)
		return nil
	})
	return b.result(), nil, err
}

// target starts a block that reads the single table a statement changes.
func (p *planner) target(refs *ast.TableRefsClause) (*scope, *store.Table, error) {
	s := &scope{planner: p, block: &block{locking: true, lock: true}, clause: "field list"}
	if _, _, err := s.from(refs.TableRefs); err != nil {
		return nil, nil, err
	}
	if len(s.block.sources) != 1 || s.block.sources[0].table == nil {
		return nil, nil, unsupported("changing several tables or derived tables")
	}
	return s, s.block.sources[0].table, nil
}

func (s *scope) rowsToChange(where ast.ExprNode, order *ast.OrderByClause, limit *ast.Limit) (err error) {
	var conds []*cond
	if where != nil {
		s.clause = "where clause"
		if conds, err = s.conjuncts(nil, where); err != nil {
			return err
		}
	}
	if order != nil {
		s.clause = "order clause"
		for _, item := range order.Items {
			e, err := s.compile(item.Expr)
			if err != nil {
				return err
			}
			s.block.orderBy = append(s.block.orderBy, orderKey{e, item.Desc})
		}
	}
	if err = s.limits(limit); err == nil {
		s.block.join(conds, true)
	}
	return err
}

func (p *planner) insertStmt(x *ast.InsertStmt) (*insertPlan, error) {
	switch {
	case x.IsReplace:
		return nil, unsupported("REPLACE")
	case x.IgnoreErr:
		return nil, unsupported("INSERT IGNORE")
	case len(x.OnDuplicate) > 0:
		return nil, unsupported("ON DUPLICATE KEY UPDATE")
	case len(x.Returning) > 0 || len(x.PartitionNames) > 0 || x.RowAlias.O != "":
		return nil, unsupported("this form of INSERT")
	}
	s, t, err := p.target(x.Table)
	if err != nil {
		return nil, err
	}
	pl := &insertPlan{table: t}
	for _, n := range x.Columns {
		_, c, err := s.find(n)
		if err != nil {
			return nil, err
		}
		if c < 0 {
			return nil, s.unknown(n.OrigColName())
		}
		if slices.Contains(pl.cols, c) {
			return nil, mysql.NewDefaultError(mysql.ER_FIELD_SPECIFIED_TWICE, n.Name.O)
		}
		pl.cols = append(pl.cols, c)
	}
	if x.Columns == nil {
		for i, c := range t.Columns {
			if !c.Hidden {
				pl.cols = append(pl.cols, i)
			}
		}
	}
	if x.Select != nil {
		q, isSelect := x.Select.(*ast.SelectStmt)
		if !isSelect {
			return nil, unsupported("INSERT from anything but a simple SELECT")
		}
		if pl.from, err = p.selectBlock(q, nil); err != nil {
			return nil, err
		}
		if len(pl.from.out) != len(pl.cols) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, 1)
		}
		return pl, nil
	}
	values := &scope{planner: p, block: &block{}, clause: "field list"}
	for r, list := range x.Lists {
		if len(list) != len(pl.cols) && (len(list) > 0 || x.Columns != nil && len(pl.cols) > 0) {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_COUNT_ON_ROW, r+1)
		}
		row := make([]*expr, len(list))
		for i, e := range list {
			if d, isDefault := e.(*ast.DefaultExpr); isDefault && d.Name == nil {
				continue
			}
			if row[i], err = values.compile(e); err != nil {
				return nil, err
			}
		}
		pl.rows = append(pl.rows, row)
	}
	return pl, nil
}

func (p *planner) updateStmt(x *ast.UpdateStmt) (*updatePlan, error) {
	if x.MultipleTable || x.IgnoreErr || x.With != nil || len(x.Returning) > 0 {
		return nil, unsupported("this form of UPDATE")
	}
	s, t, err := p.target(x.TableRefs)
	if err != nil {
		return nil, err
	}
	pl := &updatePlan{block: s.block, table: t}
	for _, as := range x.List {
		_, c, err := s.find(as.Column)
		if err != nil {
			return nil, err
		}
		if c < 0 {
			return nil, s.unknown(as.Column.OrigColName())
		}
		a := assignment{col: c}
		if d, isDefault := as.Expr.(*ast.DefaultExpr); isDefault && d.Name == nil {
			v, err := defaultOf(t.Columns[c])
			if err != nil {
				return nil, err
			}
			a.expr = constant(v)
		} else if a.expr, err = s.compile(as.Expr); err != nil {
			return nil, err
		}
		pl.set = append(pl.set, a)
	}
	return pl, s.rowsToChange(x.Where, x.Order, x.Limit)
}

func (p *planner) deleteStmt(x *ast.DeleteStmt) (*deletePlan, error) {
	if x.IsMultiTable || x.IgnoreErr || x.With != nil || len(x.Returning) > 0 {
		return nil, unsupported("this form of DELETE")
	}
	s, t, err := p.target(x.TableRefs)
	if err != nil {
		return nil, err
	}
	return &deletePlan{s.block, t}, s.rowsToChange(x.Where, x.Order, x.Limit)
}

func defaultOf(c *store.Column) (store.Value, error) {
	switch {
	case c.Default != nil:
		return *c.Default, nil
	case c.NotNull:
		return store.Value{}, mysql.NewDefaultError(mysql.ER_NO_DEFAULT_FOR_FIELD, c.Name)
	}
	return store.Value{}, nil
}

// autoIDs keeps the ids allocated for a statement, so that running it again
// after a conflict does not leave gaps.
type autoIDs struct {
	first, count uint64
	hidden       bool // the ids are not visible to the client
}

// insertion turns the values of one statement into rows.
type insertion struct {
	*insertPlan
	auto     int
	defaults store.Row
	missing  []store.Row // rows that need an automatic id
	largest  uint64      // largest explicit id
	explicit bool
	rows     []store.Row
}

func (n *insertion) add(vals []store.Value, given func(i int) bool) error {
	t, number := n.table, len(n.rows)+1
	row := slices.Clone(n.defaults)
	auto := n.auto >= 0
	for i, v := range vals {
		c := n.cols[i]
		if !given(i) {
			continue
		}
		if c == n.auto {
			if v.K == store.String {
				if d, ok := exactNumber(v); ok {
					v = d
				}
			}
			if v.IsNull() || v.K != store.String && v.Float() == 0 {
				continue // NULL and 0 both ask for the next id
			}
			auto = false
		}
		var err error
		if row[c], err = assign(t.Columns[c], v, number); err != nil {
			return err
		}
	}
	for i, c := range t.Columns {
		if row[i].IsNull() && c.NotNull && i != n.auto { // neither a value nor a default
			return mysql.NewDefaultError(mysql.ER_NO_DEFAULT_FOR_FIELD, c.Name)
		}
	}
	if auto {
		n.missing = append(n.missing, row)
	} else if n.auto >= 0 {
		if id := row[n.auto]; id.K == store.Uint || id.Int() > 0 {
			n.largest, n.explicit = max(n.largest, id.N), true
		}
	}
	n.rows = append(n.rows, row)
	return nil
}

func (p *insertPlan) run(x *execution, ids *autoIDs, _ bool) (*mysql.Result, *store.Batch, error) {
	t := p.table
	n := &insertion{insertPlan: p, auto: t.AutoIncrement(), defaults: make(store.Row, len(t.Columns))}
	for i, c := range t.Columns {
		if c.Default != nil {
			n.defaults[i] = *c.Default
		}
	}
	if err := p.collect(x, n); err != nil {
		return nil, nil, err
	}
	if n.explicit {
		if err := x.session.db.NoteID(t, n.largest); err != nil {
			return nil, nil, err
		}
	}
	if want := uint64(len(n.missing)); want > 0 {
		if ids.count < want {
			first, err := x.session.db.AllocateIDs(t, want)
			if err != nil {
				return nil, nil, err
			}
			ids.first, ids.count, ids.hidden = first, want, t.Columns[n.auto].Hidden
		}
		c := t.Columns[n.auto]
		last := ids.first + want - 1
		if last > maxInteger(c) || last < ids.first || last == math.MaxUint64 {
			return nil, nil, mysql.NewDefaultError(mysql.ER_AUTOINC_READ_FAILED)
		}
		for i, row := range n.missing {
			v, err := assign(c, store.UintValue(ids.first+uint64(i)), i+1)
			if err != nil {
				return nil, nil, err
			}
			row[n.auto] = v
		}
	}
	b := x.tx.NewBatch()
	if err := b.Insert(t, n.rows); err != nil {
		return nil, nil, err
	}
	id := ids.first
	if ids.hidden {
		id = 0
	}
	return ok(uint64(len(n.rows)), id), b, nil
}

func (p *insertPlan) collect(x *execution, n *insertion) error {
	if p.from != nil {
		x.locking = true // the rows copied must still be there at commit
		return p.from.run(x, nil, func(_ *env, vals []store.Value) error {
			return n.add(vals, func(int) bool { return true })
		})
	}
	e := &env{execution: x}
	for _, exprs := range p.rows {
		vals := make([]store.Value, len(exprs))
		for i, v := range exprs {
			if v == nil {
				continue
			}
			var err error
			if vals[i], err = v.eval(e); err != nil {
				return err
			}
		}
		if err := n.add(vals, func(i int) bool { return exprs[i] != nil }); err != nil {
			return err
		}
	}
	return nil
}

func (p *updatePlan) run(x *execution, _ *autoIDs, _ bool) (*mysql.Result, *store.Batch, error) {
	x.locking = true // in subqueries too
	b := x.tx.NewBatch()
	matched, changed := 0, uint64(0)
	err := p.block.run(x, nil, func(e *env, _ []store.Value) error {
		matched++
		old := e.rows[0]
		row := slices.Clone(old)
		e.rows[0] = row // SET clauses see the effect of those before them
		for _, a := range p.set {
			v, err := a.eval(e)
			if err != nil {
				return err
			}
			if row[a.col], err = assign(p.table.Columns[a.col], v, matched); err != nil {
				return err
			}
		}
		if slices.Equal(row, old) {
			return nil // MySQL does not count or write unchanged rows
		}
		changed++
		return b.Update(p.table, old, row)
	})
	if err != nil {
		return nil, nil, err
	}
	return ok(changed, 0), b, nil
}

func (p *deletePlan) run(x *execution, _ *autoIDs, _ bool) (*mysql.Result, *store.Batch, error) {
	x.locking = true // in subqueries too
	b := x.tx.NewBatch()
	n := uint64(0)
	err := p.block.run(x, nil, func(e *env, _ []store.Value) error {
		b.Delete(p.table, e.rows[0])
		n++
		return nil
	})
	if err != nil {
		return nil, nil, err
	}
	return ok(n, 0), b, nil
}
