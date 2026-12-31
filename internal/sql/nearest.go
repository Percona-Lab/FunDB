package sql

import (
	"math"
	"slices"
	"strings"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about ORDER BY distance LIMIT n with a VECTOR index. The plan of such a
// block is one without that index. The search takes place when the block runs, and gives
// it a few rows instead of the table; they go through ORDER BY and LIMIT as others do. If
// conditions leave so few rows that a search would have to read more than the plan does, it
// gives up or does not start.

// proximity is what a search for the nearest rows needs to know.
type proximity struct {
	*distance
	index *store.Index
	// limits are conditions on the distance itself.
	limits []*within
	share  float64 // of the rows that fulfil the conditions
	forced bool    // by a hint
}

// within is an expression that is true only up to a distance.
type within struct {
	*distance
	most *expr
}

// withinOf finds out whether l op r is one.
func withinOf(op opcode.Op, l, r *expr) *within {
	if op == opcode.GT || op == opcode.GE {
		l, r = r, l
	} else if op != opcode.LT && op != opcode.LE {
		return nil
	}
	if l.distance == nil || sourcesOnly(r.deps) != 0 {
		return nil
	}
	return &within{l.distance, r}
}

// inIndex converts a distance to the square that the index has for it.
func (m metric) inIndex(d float64) float64 {
	switch m {
	case euclidean:
		return max(d, 0) * math.Abs(d)
	case cosine:
		return 2 * d
	}
	return d
}

// hinted tells whether the hints of a statement are against an index, or want it even if it
// does not seem to help.
func (src *source) hinted(ix *store.Index) (refused, forced bool) {
	use, named := false, false
	for _, h := range src.hints {
		if h.HintScope != ast.HintForScan && h.HintScope != ast.HintForOrderBy {
			continue
		}
		name := slices.ContainsFunc(h.IndexNames, func(n ast.CIStr) bool { return strings.HasPrefix(strings.ToLower(ix.Name), n.L) })
		if h.HintType != ast.HintIgnore {
			use, named = true, named || name
			forced = forced || name && h.HintType == ast.HintForce
		} else if name {
			return true, false
		}
	}
	return use && !named, forced
}

// findNearest finds out whether a search may help.
func (b *block) findNearest() *proximity {
	if len(b.sources) != 1 || b.sources[0].table == nil || len(b.sources[0].table.FullText) == 0 || b.grouped || b.windows != nil || b.distinct || b.calc || b.limit == nil ||
		len(b.orderBy) == 0 || b.orderBy[0].desc || b.orderBy[0].distance == nil || b.locking || len(b.late) > 0 {
		return nil
	}
	src := b.sources[0]
	t, d := src.table, b.orderBy[0].distance
	for i, k := range b.orderBy[1:] { // of rows at the same distance, the first ones come by primary key
		if i >= len(t.PrimaryKey) || k.src != 0 || k.col != t.PrimaryKey[i] || k.desc {
			return nil
		}
	}
	for _, ix := range t.FullText {
		refused, forced := src.hinted(ix)
		if ix.Vector == nil || ix.Columns[0] != d.col || ix.State != store.IndexPublic || ix.Invisible || refused ||
			ix.Vector.Cosine != (d.metric == cosine) || !ix.Vector.Cosine && d.metric != euclidean && d.metric != euclideanSquared {
			continue
		}
		n := &proximity{distance: d, index: ix, share: 1, forced: forced}
		same := func(e *expr) {
			if e.within != nil && e.within.col == d.col && e.within.metric == d.metric {
				n.limits = append(n.limits, e.within)
			}
		}
		for _, c := range src.where {
			same(c.expr)
		}
		if b.having != nil {
			same(b.having)
		}
		if len(src.where) > 0 && b.planned != nil {
			if all := b.planned.rows(0); all > 0 {
				n.share = min(1, max(b.planned.size(0)/all, 1e-9))
			}
		}
		return n
	}
	return nil
}

// pays compares the search with the plan of the block. most is how many rows the search
// may read before it takes more time than that.
func (n *proximity) pays(b *block, want int) (most int, ok bool) {
	if n.forced {
		return math.MaxInt, true
	}
	s := b.planner.statistics(b.sources[0].table)
	if s == nil {
		return 0, false
	}
	width := costPoint + costRow + costByte*s.RowBytes
	plan := b.wall(max(b.cost, 1), scanSpeedup)
	if p := b.sources[0].path; p.index == nil && p.eqCols == 0 && len(p.limits) == 0 && p.any == nil { // a plan without a choice has no cost
		plan = b.wall(max(b.cost, s.Rows*(costRow+costByte*s.RowBytes)), scanSpeedup)
	}
	read := 4 * float64(want) / n.share
	cost := 2*costTrip + 3000*costEntry + b.wall(read*width, lookupSpeedup)
	return int(min(plan*lookupSpeedup/width, 1<<30)), cost < plan
}

// nearestExpected returns how many rows the search should give, or false if there will be none.
func (b *block) nearestExpected() (int, bool) {
	want, known := b.wanted()
	if b.nearest == nil || !known {
		return 0, false
	}
	_, pays := b.nearest.pays(b, want)
	return want, pays
}

// wanted returns how many rows LIMIT and OFFSET let the block look for, if they are constants.
func (b *block) wanted() (int, bool) {
	if b.limit == nil || b.limit.known == nil {
		return 0, false
	}
	want := b.limit.known.N
	if b.offset != nil && b.offset.known != nil {
		want += b.offset.known.N
	}
	return int(min(want, 1<<20)), want > 0
}

// nearestRows searches. ok is false if the block has to read the table instead.
func (r *running) nearestRows(want uint64) (rows []store.Row, ok bool, err error) {
	n := r.nearest
	if n == nil || r.numbers || r.locking || r.env.trial || want == 0 || want > 1<<20 {
		return nil, false, nil
	}
	most, pays := n.pays(r.block, int(want))
	if !pays {
		return nil, false, nil
	}
	q, err := n.query.eval(r.env)
	if err != nil || q.IsNull() {
		return nil, false, err
	}
	src := r.sources[0]
	if !src.table.CanSearch(n.index, q.S) {
		return nil, false, nil
	}
	recall, err := r.env.session.systemVar(vectorRecall, false)
	if err != nil {
		return nil, false, err
	}
	o := &store.VectorSearch{Table: src.table, Index: n.index, Query: q.S, Want: int(want), Recall: recall.Float(), Most: most, Within: math.Inf(1),
		Columns: src.path.columnsUsed, Check: r.check, Grow: r.env.grow}
	if o.Columns != nil && !o.Columns[n.col] {
		o.Columns = nil
	}
	for _, l := range n.limits {
		if to, err := l.query.eval(r.env); err != nil {
			return nil, false, err
		} else if to.S != q.S { // it is about another vector
			continue
		}
		v, err := l.most.eval(r.env)
		if err != nil {
			return nil, false, err
		}
		if v.IsNull() {
			return nil, true, nil
		}
		o.Within = min(o.Within, l.metric.inIndex(v.Float())*(1+1e-9))
	}
	if len(src.where) > 0 || r.having != nil {
		e := &env{execution: r.env.execution, rows: make([]store.Row, 1), outer: r.env.outer}
		o.Keep = func(row store.Row) (bool, error) {
			e.rows[0] = row
			if ok, err := allHold(src.where, e); !ok || err != nil || r.having == nil {
				return ok, err
			}
			v, err := r.having.eval(e)
			return err == nil && !v.IsNull() && truth(v), err
		}
	}
	found, err := r.tx.SearchVectors(o)
	if err != nil || found.GaveUp {
		return nil, false, err
	}
	return found.Rows, true, nil
}

// near passes the rows that a search has found.
func (r *running) near(rows []store.Row, fn func() error) error {
	for _, row := range rows {
		r.env.rows[0] = row
		if err := fn(); err != nil {
			return err
		}
	}
	return nil
}
