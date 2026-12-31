package sql

import (
	"math"
	"slices"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file turns IN and EXISTS in WHERE into joins with the different values
// that the subquery finds. The planner can then start with those values and look
// up the rows that belong to them, or put them anywhere else in the order.

// semi is what a subquery condition needs for that.
type semi struct {
	// block is the subquery. Its columns are compared with keys. If those of
	// the enclosing block were in its conditions, it is without those.
	block *block
	keys  []*expr
	// inner is the subquery as it runs for a single row, or nil if it does not
	// depend on the row.
	inner *block
	// truth is the condition itself, but false instead of NULL. It changes from
	// running the subquery for each row to running it once.
	truth *expr
	// all is the subquery as it runs once for all rows, or nil if inner is.
	all *unnested
	// joins tells that block and keys can be joined, exact that nothing remains
	// to be checked then.
	joins, exact bool
}

// plainSelect returns the SELECT of a subquery if its rows can be computed for
// all outer rows at once.
func plainSelect(n ast.ExprNode) *ast.SelectStmt {
	s, isSubquery := n.(*ast.SubqueryExpr)
	if !isSubquery {
		return nil
	}
	q, isSelect := s.Query.(*ast.SelectStmt)
	if !isSelect || q.With != nil || q.Kind != ast.SelectStmtKindSelect || q.Limit != nil || q.LockInfo != nil {
		return nil
	}
	return q
}

// allMatches builds the plan that finds all rows of a correlated subquery, b, that
// have equal values in some enclosing row. left are the values that IN compares
// with the select list; EXISTS has none. single evaluates the condition for one row.
func (s *scope) allMatches(n ast.ExprNode, b *block, left []*expr, single func(*env) (store.Value, error)) (*semi, error) {
	q := plainSelect(n)
	if q == nil || !b.correlated || b.grouped || b.windows != nil {
		return nil, nil
	}
	for i, l := range left {
		if !hashable(l.typ, b.out[i].typ) || l.deps&perRow != 0 {
			return nil, nil
		}
	}
	s.members = len(left)
	m, keys, err := s.buildBlock(q, s, matches)
	s.members = 0
	if err != nil || m == nil {
		return nil, err
	}
	// The conditions see the enclosing block's row from inside the subquery.
	all := &unnested{block: m}
	b.whole = m
	sm := &semi{block: m, inner: b, all: all, joins: true, exact: len(m.residual) == 0}
	for _, l := range left {
		all.keys = append(all.keys, &expr{typ: l.typ, src: -1, deps: outerRef, eval: func(e *env) (store.Value, error) { return l.eval(e.outer) }})
		sm.keys = append(sm.keys, l)
	}
	for _, k := range keys {
		all.keys = append(all.keys, k)
		sm.keys = append(sm.keys, k.up)
		sm.joins = sm.joins && k.up != nil
	}
	sm.truth = &expr{typ: truthType, src: -1, deps: b.dependence() | depsOf(left), eval: func(e *env) (store.Value, error) {
		if _, known, err := b.recall(e, false); err != nil {
			return store.Value{}, err
		} else if !known && all.pays(b, e) {
			found, err := all.exists(e)
			return boolean(found), err
		}
		return single(e)
	}}
	return sm, nil
}

// joinSubqueries replaces conditions with subqueries by joins where that is
// cheaper.
func (b *block) joinSubqueries(conds []*cond, fixed bool, wanted float64) []*cond {
	for i := 0; i < len(conds); i++ {
		c := conds[i]
		if c.expr == nil || c.semi == nil {
			continue
		}
		sm := c.semi
		own := *c
		if sm.truth != nil {
			own.expr = sm.truth
		}
		c, conds = &own, slices.Clone(conds)
		conds[i] = c
		if !sm.joins || len(b.sources) == 0 || len(b.sources) > maxSources-8 {
			continue
		}
		rest := slices.Delete(slices.Clone(conds), i, i+1)
		sources, order := b.sources, b.order
		joined, ok := b.joinSubquery(sm)
		joinedSources, joinedOrder := b.sources, b.order
		b.sources, b.order = sources, order
		if !ok {
			continue
		}
		values := joinedSources[len(sources)].derived.estimate
		c.share = b.shareOf(sm.keys, values)
		// The condition can also be checked where the join has all that it
		// compares: row by row, or from some point on in one pass, for which the
		// subquery runs only once.
		cost, rows := b.costOf(conds, fixed, wanted)
		check := func(rows float64) float64 {
			once := sm.block.cost + rows*(costProbe+costCheck)
			if sm.inner == nil {
				return once
			}
			return min(b.wall(rows*max(sm.inner.cost-costTrip, costRange), lookupSpeedup), once)
		}
		limit := cost + check(rows/c.share)
		if sm.all != nil {
			sm.all.expected = rows / c.share
		}
		b.sources, b.order = joinedSources, joinedOrder
		if cost, rows = b.costOf(append(slices.Clone(rest), joined...), fixed, wanted); !sm.exact {
			cost += check(rows)
		}
		ok = cost < limit
		if ok && sm.all != nil {
			sm.all.expected = rows
		}
		if !ok {
			b.sources, b.order = sources, order
			continue
		}
		if sm.exact {
			b.subs = slices.DeleteFunc(slices.Clone(b.subs), func(s *block) bool { return s == sm.block || s == sm.inner })
			conds = append(rest, joined...)
			i--
		} else {
			conds = append(slices.Clip(conds), joined...)
		}
	}
	return conds
}

// shareOf estimates for which part of the rows keys are among values different
// lists of values.
func (b *block) shareOf(keys []*expr, values float64) float64 {
	e := b.estimator(nil)
	all, known := 1.0, false
	for _, k := range keys {
		if k.src >= 0 && b.sources[k.src].table != nil && e.statsOf(k.src) != nil {
			all *= e.different(k.src, k.col)
			known = true
		}
	}
	if !known {
		return guessRange
	}
	return min(max(values, 1)/all, 1)
}

// joinSubquery adds the subquery to the sources and returns the conditions that
// join it.
func (b *block) joinSubquery(sm *semi) (conds []*cond, ok bool) {
	own := *sm.block
	d := &own
	if sm.inner != nil {
		d.out = nil
		for _, m := range d.match {
			o := &output{expr: m}
			o.field = d.fieldOf(o)
			d.out = append(d.out, o)
		}
	}
	if d.distinct = !d.grouped || d.group != nil; d.distinct && d.planned != nil && !d.grouped {
		d.estimate = d.planned.result(max(d.expected(), 1), 0)
	}
	src := &source{derived: d}
	n := len(b.sources)
	for i, o := range d.out {
		src.cols = append(src.cols, sourceColumn{typ: o.typ, hidden: true})
		src.used = append(src.used, true)
		col := &expr{typ: o.typ, deps: 1 << n, src: n, col: i, eval: func(e *env) (store.Value, error) {
			if r := e.rows[n]; r != nil {
				return r[i], nil
			}
			return store.Value{}, nil
		}}
		c, err := equality(opcode.EQ, sm.keys[i], col)
		if err != nil {
			return nil, false
		}
		conds = append(conds, c)
	}
	b.sources, b.order = append(slices.Clip(b.sources), src), append(slices.Clip(b.order), n)
	return conds, true
}

// costOf returns the expected cost and number of rows of a join.
func (b *block) costOf(conds []*cond, fixed bool, wanted float64) (cost, rows float64) {
	e := b.estimator(b.infer(conds))
	p := e.simple(fixed)
	if p == nil {
		p = e.search(fixed, wanted)
	}
	if p == nil {
		return math.Inf(1), 0
	}
	return p.cost(1), p.rows
}
