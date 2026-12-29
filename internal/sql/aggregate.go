package sql

import (
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

type aggregateKind int

const (
	aggCount aggregateKind = iota
	aggSum
	aggAvg
	aggMin
	aggMax
	aggConcat
)

var aggregateKinds = map[string]aggregateKind{
	"count": aggCount, "sum": aggSum, "avg": aggAvg, "min": aggMin, "max": aggMax,
	"group_concat": aggConcat,
}

type aggregate struct {
	kind     aggregateKind
	arg      *expr
	distinct bool
	// for GROUP_CONCAT
	separator string
	order     []orderKey
}

func (s *scope) aggregate(x *ast.AggregateFuncExpr) (*expr, error) {
	kind, known := aggregateKinds[strings.ToLower(x.F)]
	if known && kind == aggConcat {
		return s.groupConcat(x)
	}
	if !known || len(x.Args) != 1 {
		return nil, unsupported("the aggregate function " + strings.ToUpper(x.F) + " with these arguments")
	}
	if !s.aggregates || s.inside {
		return nil, mysql.NewDefaultError(mysql.ER_INVALID_GROUP_FUNC_USE)
	}
	s.inside = true
	arg, err := s.compile(x.Args[0])
	s.inside = false
	if err != nil {
		return nil, err
	}
	a := &aggregate{kind: kind, arg: arg, distinct: x.Distinct && kind != aggMin && kind != aggMax}
	t := arg.typ
	t.notNull = false
	switch kind {
	case aggCount: // COUNT(*) is COUNT(1) to the parser
		t = intType
	case aggSum, aggAvg:
		switch {
		case t.isInteger() || t.kind == store.Datetime:
			t = typ{kind: store.Decimal, length: 42}
		case t.kind == store.Decimal:
			t.length = min(t.length+22, store.MaxDecimalDigits)
		default:
			t = typ{kind: store.Float}
		}
		if kind == aggAvg && t.kind == store.Decimal {
			t.scale = min(t.scale+4, store.MaxDecimalScale)
		}
	}
	return s.addAggregate(a, t), nil
}

func (s *scope) addAggregate(a *aggregate, t typ) *expr {
	n := len(s.block.aggs)
	s.block.aggs = append(s.block.aggs, a)
	return &expr{typ: t, src: -1, eval: func(e *env) (store.Value, error) { return e.aggs[n], nil }}
}

// maxGroupConcat is MySQL's default for group_concat_max_len.
const maxGroupConcat = 1024

func (s *scope) groupConcat(x *ast.AggregateFuncExpr) (*expr, error) {
	if !s.aggregates || s.inside {
		return nil, mysql.NewDefaultError(mysql.ER_INVALID_GROUP_FUNC_USE)
	}
	s.inside = true
	defer func() { s.inside = false }()
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	separator, err := args[len(args)-1].eval(&env{})
	if err != nil {
		return nil, err
	}
	arg := args[0]
	if args = args[:len(args)-1]; len(args) > 1 || arg.kind != store.String {
		text := textOf(args)
		text.length = maxGroupConcat
		arg = apply(text, true, args, func(a []store.Value) (store.Value, error) {
			var b strings.Builder
			for _, v := range a {
				b.WriteString(v.String())
			}
			return store.StringValue(b.String()), nil
		})
	}
	a := &aggregate{kind: aggConcat, arg: arg, distinct: x.Distinct, separator: separator.String()}
	if x.Order != nil {
		for _, item := range x.Order.Items {
			if _, isPosition := item.Expr.(*ast.PositionExpr); isPosition {
				return nil, unsupported("positions in the order of GROUP_CONCAT")
			}
			e, err := s.compile(item.Expr)
			if err != nil {
				return nil, err
			}
			a.order = append(a.order, orderKey{e, item.Desc})
		}
	}
	t := textOf([]*expr{arg})
	t.length = maxGroupConcat
	return s.addAggregate(a, t), nil
}

// total accumulates one aggregate over one group.
type total struct {
	count int64
	sum   store.Value
	best  store.Value
	seen  map[string]struct{} // DISTINCT
	parts []part              // GROUP_CONCAT
}

type part struct{ key, text string }

func (t *total) add(a *aggregate, e *env) error {
	v, err := a.arg.eval(e)
	if err != nil || v.IsNull() {
		return err
	}
	v = a.arg.coerce(v)
	if a.distinct {
		k := string(appendWeight(nil, v, false))
		if _, dup := t.seen[k]; dup {
			return nil
		}
		if t.seen == nil {
			t.seen = map[string]struct{}{}
		}
		t.seen[k] = struct{}{}
	}
	t.count++
	switch a.kind {
	case aggSum, aggAvg:
		if v.IsText() {
			v = store.FloatValue(v.Float())
		}
		if v = toNumber(v); v.IsInteger() {
			v, _ = v.ToDecimal()
		}
		if t.count == 1 {
			t.sum = v
			return nil
		}
		t.sum, err = arithmetic('+', t.sum, v)
	case aggConcat:
		var key []byte
		for _, o := range a.order {
			k, err := o.eval(e)
			if err != nil {
				return err
			}
			key = appendWeight(key, o.coerce(k), o.desc)
		}
		t.parts = append(t.parts, part{string(key), v.String()})
	case aggMin, aggMax:
		op := opcode.LT
		if a.kind == aggMax {
			op = opcode.GT
		}
		if t.count > 1 {
			c, err := compare(v, t.best)
			if err != nil || !holds(op, c) {
				return err
			}
		}
		t.best = v
	}
	return err
}

func (t *total) value(a *aggregate) store.Value {
	switch {
	case a.kind == aggCount:
		return store.IntValue(t.count)
	case t.count == 0:
		return store.Value{}
	case a.kind == aggSum:
		return t.sum
	case a.kind == aggConcat:
		slices.SortStableFunc(t.parts, func(x, y part) int { return strings.Compare(x.key, y.key) })
		var b strings.Builder
		for i, p := range t.parts {
			if i > 0 {
				b.WriteString(a.separator)
			}
			if b.WriteString(p.text); b.Len() > maxGroupConcat {
				return a.arg.coerce(store.StringValue(strings.ToValidUTF8(b.String()[:maxGroupConcat], "")))
			}
		}
		return a.arg.coerce(store.StringValue(b.String()))
	case a.kind == aggAvg:
		v, _ := arithmetic('/', t.sum, store.IntValue(t.count))
		return v
	}
	return t.best
}

// subselect compiles the SELECT inside a subquery expression.
func (s *scope) subselect(n ast.ExprNode) (*block, uint64, error) {
	q, isSubquery := n.(*ast.SubqueryExpr)
	if !isSubquery {
		return nil, 0, unsupported("this kind of subquery")
	}
	x, isSelect := q.Query.(*ast.SelectStmt)
	if !isSelect {
		b, err := s.query(q.Query, s)
		return b, 0, err
	}
	aliases := s.aliases // not visible inside
	s.aliases = nil
	defer func() { s.aliases = aliases }()
	b, err := s.selectBlock(x, s)
	if err != nil {
		return nil, 0, err
	}
	if b.keyless && len(b.aggs) > 0 && x.GroupBy == nil && x.Having == nil && x.Limit == nil {
		all, keys, err := s.buildBlock(x, s, true)
		if err != nil {
			return nil, 0, err
		}
		if all != nil {
			b.unnested = &unnested{all, keys}
		}
	}
	deps := b.outerDeps
	if b.correlated {
		deps |= perRow
	}
	return b, deps, nil
}

// unnested computes an aggregating subquery for all values of the enclosing
// block's columns in one pass.
type unnested struct {
	*block
	keys []*expr // which of the groups the current outer row needs
}

// unnestConds removes conditions of the form "column = outer value" and groups
// by their columns instead. No keys are returned if others refer to an
// enclosing block.
func (b *block) unnestConds(conds []*cond) (rest []*cond, keys []*expr) {
	for _, c := range conds {
		if c.deps&outerRef == 0 {
			rest = append(rest, c)
			continue
		}
		if len(c.keys) != 1 || c.deps&perRow != 0 {
			return nil, nil
		}
		k := c.keys[0]
		if k.op != opcode.EQ || len(k.cols) != 1 || len(k.vals) != 1 || k.deps != 0 {
			return nil, nil
		}
		src, col := k.src, k.cols[0]
		inner := &expr{typ: b.sources[src].cols[col].typ, deps: 1 << src, src: src, col: col,
			eval: func(e *env) (store.Value, error) { return e.rows[src][col], nil }}
		if b.sources[src].left || !hashable(inner.typ, k.vals[0][0].typ) {
			return nil, nil
		}
		b.group = append(b.group, inner)
		keys = append(keys, k.vals[0][0])
	}
	return rest, keys
}

// selfContained reports whether the select list and ON conditions stay within
// the block.
func (b *block) selfContained() bool {
	deps := uint64(0)
	for _, o := range b.out {
		deps |= o.deps
	}
	for _, a := range b.aggs {
		deps |= a.arg.deps
	}
	for _, s := range b.sources {
		for _, c := range s.on {
			deps |= c.deps
		}
	}
	return deps&(outerRef|perRow) == 0
}

// lookup returns the subquery's only row for the outer row in e.
func (u *unnested) lookup(e *env) ([]store.Value, error) {
	r := e.once(u.block)
	r.Do(func() {
		r.byKey = map[string][]store.Value{}
		r.err = u.run(e.execution, nil, func(g *env, vals []store.Value) error {
			var key []byte
			for _, x := range u.group {
				v, err := x.eval(g)
				if err != nil {
					return err
				}
				if v.IsNull() {
					return nil // equal to nothing
				}
				key = appendHashKey(key, v)
			}
			r.byKey[string(key)] = slices.Clone(vals)
			return nil
		})
	})
	if r.err != nil {
		return nil, r.err
	}
	inner := &env{execution: e.execution, rows: make([]store.Row, len(u.sources)), outer: e}
	var key []byte
	for _, x := range u.keys {
		v, err := x.eval(inner)
		if err != nil {
			return nil, err
		}
		key = appendHashKey(key, v)
	}
	if vals, found := r.byKey[string(key)]; found {
		return vals, nil
	}
	var none total // aggregates of no rows
	for _, a := range u.aggs {
		inner.aggs = append(inner.aggs, none.value(a))
	}
	vals := make([]store.Value, len(u.out))
	return vals, u.outputs(inner, vals)
}

// once returns the place for the result of a subquery that runs only once.
func (x *execution) once(b *block) *onceResult {
	x.mu.Lock()
	defer x.mu.Unlock()
	r := x.subqueries[b]
	if r == nil {
		r = &onceResult{}
		if x.subqueries == nil {
			x.subqueries = map[*block]*onceResult{}
		}
		x.subqueries[b] = r
	}
	return r
}

// results returns the subquery's rows. They are kept if they cannot change
// while the statement runs. Reading stops after max rows, 0 for all.
func (b *block) results(e *env, max int) ([][]store.Value, error) {
	if b.unnested != nil {
		vals, err := b.unnested.lookup(e)
		return [][]store.Value{vals}, err
	}
	if b.correlated {
		return b.collect(e, max)
	}
	r := e.once(b)
	r.Do(func() { r.rows, r.err = b.collect(e, max) })
	return r.rows, r.err
}

func (b *block) collect(e *env, max int) (rows [][]store.Value, err error) {
	err = b.run(e.execution, e, func(_ *env, vals []store.Value) error {
		rows = append(rows, slices.Clone(vals))
		if len(rows) == max {
			return errStop
		}
		return nil
	})
	return rows, err
}

func (s *scope) scalarSubquery(x *ast.SubqueryExpr) (*expr, error) {
	row, err := s.rowSubquery(x)
	if err != nil {
		return nil, err
	}
	if len(row) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	return row[0], nil
}

// rowSubquery compiles a subquery that returns at most one row.
func (s *scope) rowSubquery(x *ast.SubqueryExpr) (row []*expr, err error) {
	b, deps, err := s.subselect(x)
	if err != nil {
		return nil, err
	}
	for i, o := range b.out {
		t := o.typ
		t.notNull = false
		row = append(row, &expr{typ: t, src: -1, deps: deps, eval: func(e *env) (store.Value, error) {
			rows, err := b.results(e, 2)
			switch {
			case err != nil || len(rows) == 0:
				return store.Value{}, err
			case len(rows) > 1:
				return store.Value{}, mysql.NewDefaultError(mysql.ER_SUBQUERY_NO_1_ROW)
			}
			return rows[0][i], nil
		}})
	}
	return row, nil
}

// quantified compiles x op ANY (subquery) and x op ALL (subquery).
func (s *scope) quantified(x *ast.CompareSubqueryExpr) (*expr, error) {
	if x.Op == opcode.EQ && !x.All || x.Op == opcode.NE && x.All {
		return s.inSubquery(&ast.PatternInExpr{Expr: x.L, Sel: x.R, Not: x.All})
	}
	l, err := s.compile(x.L)
	if err != nil {
		return nil, err
	}
	b, deps, err := s.subselect(x.R)
	if err != nil {
		return nil, err
	}
	if len(b.out) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, 1)
	}
	if _, _, err := aligned(x.Op.String(), l, b.out[0].expr); err != nil {
		return nil, err
	}
	coll, _, _ := mixed(l.typ, b.out[0].typ)
	return &expr{typ: typ{kind: store.Int, truth: true, length: 1}, src: -1, deps: deps | l.deps, eval: func(e *env) (store.Value, error) {
		v, err := l.eval(e)
		if err != nil {
			return v, err
		}
		rows, err := b.results(e, 0)
		if err != nil {
			return store.Value{}, err
		}
		unknown := false
		for _, row := range rows {
			if v.IsNull() || row[0].IsNull() {
				unknown = true
				continue
			}
			c, err := compareIn(coll, v, row[0])
			if err != nil {
				return v, err
			}
			if holds(x.Op, c) != x.All { // decides alone
				return boolean(!x.All), nil
			}
		}
		if unknown {
			return store.Value{}, nil
		}
		return boolean(x.All), nil
	}}, nil
}

// compareIn compares two values, texts by the given collation.
func compareIn(c store.Collation, a, b store.Value) (int, error) {
	if a.K == store.String && b.K == store.String {
		return store.CompareText(a.S, b.S, c), nil
	}
	return compare(a, b)
}

func (s *scope) exists(x *ast.ExistsSubqueryExpr) (*expr, error) {
	b, deps, err := s.subselect(x.Sel)
	if err != nil {
		return nil, err
	}
	if b.limit == nil && !b.grouped {
		b.limit = constant(store.IntValue(1))
	}
	return &expr{typ: truthType, src: -1, deps: deps, eval: func(e *env) (store.Value, error) {
		rows, err := b.results(e, 1)
		return boolean(len(rows) > 0 != x.Not), err
	}}, nil
}

func (s *scope) inSubquery(x *ast.PatternInExpr) (*expr, error) {
	left, err := s.row(x.Expr)
	if err != nil {
		return nil, err
	}
	b, deps, err := s.subselect(x.Sel)
	if err != nil {
		return nil, err
	}
	if len(b.out) != len(left) {
		return nil, mysql.NewDefaultError(mysql.ER_OPERAND_COLUMNS, len(left))
	}
	colls := make([]store.Collation, len(left))
	for i, l := range left {
		if _, _, err := aligned("in", l, b.out[i].expr); err != nil {
			return nil, err
		}
		colls[i], _, _ = mixed(l.typ, b.out[i].typ)
	}
	return &expr{typ: typ{kind: store.Int, truth: true, length: 1}, src: -1, deps: deps | depsOf(left), eval: func(e *env) (store.Value, error) {
		vals := make([]store.Value, len(left))
		for i, l := range left {
			v, err := l.eval(e)
			if err != nil {
				return v, err
			}
			vals[i] = v
		}
		rows, err := b.results(e, 0)
		if err != nil {
			return store.Value{}, err
		}
		unknown := false
	row:
		for _, row := range rows {
			null := false
			for i, v := range vals {
				if v.IsNull() || row[i].IsNull() {
					null = true
					continue
				}
				if c, err := compareIn(colls[i], v, row[i]); err != nil {
					return v, err
				} else if c != 0 {
					continue row
				}
			}
			if !null {
				return boolean(!x.Not), nil
			}
			unknown = true
		}
		if unknown {
			return store.Value{}, nil
		}
		return boolean(x.Not), nil
	}}, nil
}
