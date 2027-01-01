package sql

import (
	"cmp"
	"errors"
	"math"
	mathbits "math/bits"
	"runtime"
	"slices"
	"strings"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file chooses the order of joins and how each table is read, by cost.
//
// Costs are in microseconds of work of a FunDB server and FoundationDB
// together, as measured on small rows. What matters most is that a row found
// through a secondary index is a request of its own, which costs as much as
// scanning a dozen rows.
const (
	costTrip  = 300.0 // a round trip that everything after it waits for
	costRange = 18.0  // one more range read that is under way with others
	costPoint = 11.0  // one more read of a row by its key
	costRow   = 0.8   // a row that a range read returns
	costByte  = 0.005 // each of its bytes
	costEntry = 1.0   // an index entry
	costIndex = 5.0   // an index instead of the primary key
	costLock  = 200.0 // a row that is locked, for those who wait
	costGroup = 2.0   // putting a row of one of many workers into the result
	costBuild = 0.5   // a row put into a hash table
	costProbe = 0.4   // a lookup there
	costCheck = 0.2   // checking the conditions on a joined row
	costSort  = 1.0   // sorting a row
	costWidth = 24    // bytes of an unknown column
	guessRows = 1000.0

	// How much faster 16 cores do the work of one, at most, in large queries.
	// Looking up single rows keeps FoundationDB's client busy instead. Work up
	// to costLarge is in between: scans are not cut into so many pieces and the
	// client can take more lookups.
	scanSpeedup   = 8.0
	lookupSpeedup = 2.0
	smallSpeedup  = 4.0
	costLarge     = 150_000.0
	// worthWaiting is what reading a source at once has to cost for that not to begin before the
	// rows to join are there. Then a few rows are looked up instead. It is some round trips, so that
	// waiting for the rows makes little difference.
	worthWaiting = 4 * costTrip

	guessRange = 1.0 / 3
)

// fewSampled is how many sampled rows are too few to go by.
const fewSampled = 8

// maxBeam limits how many partial plans of the same size are kept.
const maxBeam = 128

// estimator knows what one block reads.
type estimator struct {
	*block
	conds   []*cond
	stats   []*store.Statistics // per source
	masks   [][]uint64          // per condition: the sampled rows it holds for
	tested  []bool              // masks is valid
	sizes   []float64           // rows of each source that pass its own conditions
	classes []int               // per condition: its class of equal columns, from 1
	access  map[accessKey]*access
	near    map[*area]float64 // the part of the rows that an area has
	needs   []uint64          // per source: those that have to come first
	parts   map[int]pruned
}

// errUnknown tells that a parameter has no value yet.
var errUnknown = errors.New("the parameter is not known")

type accessKey struct {
	src   int
	bound uint64
	first bool
}

// access is a way to read a source for the rows of those before it.
type access struct {
	path   *path
	once   bool    // read it once and join by hash or by looking at all rows
	hashed bool    // by hash
	setup  float64 // cost of the first
	each   float64 // cost per row of the sources before it
	fanout float64 // rows that join each of them
	read   float64 // rows read per row before it, or by the only read
	lookup *access // the alternative that looks rows up
	whole  *access // the alternative to a lookup that reads all at once and hashes it
}

// spread reports whether several cores can work on the block.
func (b *block) spread() bool {
	return b.parallel && !b.locking && !b.correlated && runtime.GOMAXPROCS(0) > 1
}

// wall turns a cost into the time it takes on all cores.
func (b *block) wall(cost, speedup float64) float64 {
	if cost <= ParallelCost || !b.spread() {
		return cost
	}
	cores := float64(runtime.GOMAXPROCS(0))
	small := min(cost, costLarge) - ParallelCost
	return ParallelCost + small/min(smallSpeedup, cores) + (cost-ParallelCost-small)/min(speedup, cores)
}

// wallOf is wall for reading source n along p.
func (e *estimator) wallOf(n int, p *path, cost float64) float64 {
	if p.any != nil || p.index != nil && !e.covers(p, n) {
		return e.wall(cost, lookupSpeedup)
	}
	return e.wall(cost, scanSpeedup)
}

func (b *block) estimator(conds []*cond) *estimator {
	e := &estimator{block: b, conds: conds, stats: make([]*store.Statistics, len(b.sources)), masks: make([][]uint64, len(conds)),
		tested: make([]bool, len(conds)), sizes: make([]float64, len(b.sources)), access: map[accessKey]*access{}, needs: make([]uint64, len(b.sources))}
	for i, src := range b.sources {
		e.needs[i] = src.lateral
		if src.left {
			for _, c := range src.on {
				e.needs[i] |= sourcesOnly(c.deps) &^ perRow &^ (1 << i)
			}
		}
		e.sizes[i] = -1
	}
	e.classify()
	e.estimateSearches()
	e.estimateAreas()
	return e
}

// statistics returns what is known about a table, or nil.
func (p *planner) statistics(t *store.Table) *store.Statistics {
	if p == nil || p.session == nil || p.session.db == nil || p.blind {
		return nil
	}
	if s, known := p.stats[t]; known {
		return s
	}
	s := p.session.db.Statistics(t)
	if p.stats == nil {
		p.stats = map[*store.Table]*store.Statistics{}
	}
	p.stats[t] = s
	return s
}

func (e *estimator) statsOf(n int) *store.Statistics {
	if e.stats[n] == nil && e.sources[n].table != nil {
		e.stats[n] = e.planner.statistics(e.sources[n].table)
	}
	return e.stats[n]
}

// rows returns the number of rows of a source without conditions.
func (e *estimator) rows(n int) float64 {
	src := e.sources[n]
	if src.table != nil {
		if s := e.statsOf(n); s != nil {
			return max(s.Rows, 1)
		}
		return guessRows
	}
	if src.derived != nil && src.derived.expected() > 0 {
		return src.derived.expected()
	}
	if src.function != "" {
		return 10
	}
	if len(src.parts) > 0 {
		rows := 0.0
		for i, m := range src.parts {
			if i == 0 || m.op == ast.Union || m.op == ast.UnionAll {
				rows += m.expected()
			}
		}
		return max(rows, 1)
	}
	return guessRows / 10
}

// different returns the number of different values of a column.
func (e *estimator) different(n, col int) float64 {
	src := e.sources[n]
	if src.table != nil {
		if s := e.statsOf(n); s != nil {
			return max(s.Distinct(src.table, col), 1)
		}
		return guessRows / 10
	}
	if d := src.derived; d != nil && col < len(d.out) {
		if o := d.out[col]; len(d.group) == 1 && o.expr == d.group[0] || d.distinct && len(d.out) == 1 {
			return max(d.expected(), 1)
		} else if o.src >= 0 && !d.sources[o.src].joined && d.planned != nil {
			return max(min(d.planned.different(o.src, o.col), d.expected()), 1)
		}
	}
	return max(e.rows(n)/3, 1)
}

// test finds out for which sampled rows condition i, which reads source n
// only, is true.
func (e *estimator) test(i, n int) []uint64 {
	if e.tested[i] {
		return e.masks[i]
	}
	e.tested[i] = true
	s := e.statsOf(n)
	c := e.conds[i]
	if s == nil || len(s.Sample) == 0 || c.unsafe || c.node != nil && !harmless(c.node) || c.node == nil && !c.derived && len(c.keys)+len(c.nulls) == 0 {
		return nil
	}
	session := e.planner.session
	before := session.diag
	defer func() { session.diag = before }()
	x := session.execution(nil, e.planner.args)
	x.trial = true
	env := &env{execution: x, rows: make([]store.Row, len(e.sources))}
	mask := make([]uint64, (len(s.Sample)+63)/64)
	for at, row := range s.Sample {
		if len(row) < len(e.sources[n].cols) {
			return nil // the table has got more columns since
		}
		env.rows[n] = row
		ok, err := c.holds(env)
		if err != nil {
			return nil
		}
		if ok {
			mask[at/64] |= 1 << (at % 64)
		}
	}
	e.masks[i] = mask
	return mask
}

// share returns the part of source n's rows for which all of the conditions
// that read only n are true. A nil list stands for all.
func (e *estimator) share(n int, wanted func(*cond) bool) float64 {
	guess, least := 1.0, 1.0
	var mask []uint64
	for i, c := range e.conds {
		if c.deps&^outerRef != 1<<n || wanted != nil && !wanted(c) {
			continue
		}
		if c.deps&outerRef != 0 {
			guess *= e.guess(n, c)
			continue
		}
		m := e.test(i, n)
		if m == nil {
			if !c.derived || len(c.keys)+len(c.nulls) > 0 {
				guess *= e.guess(n, c)
			}
			continue
		}
		for _, k := range c.keys { // for values that the sample lacks
			if k.op == opcode.EQ && k.src == n {
				least = min(least, float64(len(k.vals))/e.different(n, k.cols[0]))
			}
		}
		if mask == nil {
			mask = slices.Clone(m)
			continue
		}
		for j := range mask {
			mask[j] &= m[j]
		}
	}
	if mask == nil {
		return guess
	}
	found := 0
	for _, w := range mask {
		found += mathbits.OnesCount64(w)
	}
	size := float64(len(e.stats[n].Sample))
	if found < fewSampled {
		if part, ok := e.shareByKey(n, wanted); ok {
			return guess * part
		}
	}
	if found == 0 {
		return guess * min(0.5/size, least)
	}
	return guess * float64(found) / size
}

// shareByKey is for conditions that fix the first columns of the primary key and
// hold for hardly any sampled row. The sample consists of runs of neighbours, so
// it misses most of such values, but it is known how many there are.
func (e *estimator) shareByKey(n int, wanted func(*cond) bool) (float64, bool) {
	s, t := e.stats[n], e.sources[n].table
	fixed := map[int]float64{} // column -> number of values
	uses := func(c *cond) bool { return c.deps == 1<<n && (wanted == nil || wanted(c)) }
	for _, c := range e.conds {
		if !uses(c) {
			continue
		}
		for _, k := range c.keys {
			if k.op == opcode.EQ && k.src == n && len(k.cols) == 1 {
				fixed[k.cols[0]] = float64(len(k.vals))
			}
		}
	}
	columns, vals := 0, 1.0
	for _, col := range t.PrimaryKey {
		v := fixed[col]
		if v == 0 {
			break
		}
		columns, vals = columns+1, vals*v
	}
	if columns == 0 || columns > len(s.Primary) {
		return 0, false
	}
	share := min(vals/max(s.Primary[columns-1], 1), 1)
	seen := map[int]bool{}
	for i, c := range e.conds {
		if !uses(c) || e.masks[i] == nil {
			continue
		}
		least := 0.5 / float64(len(s.Sample))
		if len(c.keys) > 0 && c.keys[0].op == opcode.EQ && len(c.keys[0].cols) == 1 {
			col := c.keys[0].cols[0]
			if seen[col] || slices.Contains(t.PrimaryKey[:columns], col) {
				continue
			}
			seen[col] = true
			least = min(least, fixed[col]/e.different(n, col))
		}
		found := 0
		for _, w := range e.masks[i] {
			found += mathbits.OnesCount64(w)
		}
		share *= max(float64(found)/float64(len(s.Sample)), least)
	}
	return share, true
}

// guess is for conditions whose values are not known.
func (e *estimator) guess(n int, c *cond) float64 {
	if c.share > 0 {
		return c.share
	}
	for _, k := range c.keys {
		if k.src != n {
			continue
		}
		if k.op != opcode.EQ {
			return guessRange
		}
		all := 1.0
		for _, col := range k.cols {
			all *= e.different(n, col)
		}
		return min(1, float64(len(k.vals))/all)
	}
	if c.deps&perRow != 0 {
		return 0.5
	}
	return guessRange
}

// size returns the number of rows of source n that pass its own conditions.
func (e *estimator) size(n int) float64 {
	if e.sizes[n] < 0 {
		src := e.sources[n]
		if src.left {
			e.sizes[n] = e.rows(n)
			return e.sizes[n]
		}
		if src.table != nil { // no need to look at the sample for single rows
			for _, p := range e.paths(n, 0) {
				if p.single() {
					e.sizes[n] = 1
				}
			}
		}
		if e.sizes[n] < 0 {
			e.sizes[n] = max(e.rows(n)*e.share(n, nil), 0.1)
		}
	}
	return e.sizes[n]
}

// harmless reports whether evaluating n an additional time has no effect and
// gives the same result.
func harmless(n ast.Node) bool {
	v := &harmlessVisitor{ok: true}
	n.Accept(v)
	return v.ok
}

type harmlessVisitor struct{ ok bool }

func (v *harmlessVisitor) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.VariableExpr, *ast.MatchAgainst, *ast.SubqueryExpr, *ast.ExistsSubqueryExpr, *ast.CompareSubqueryExpr, *ast.AggregateFuncExpr, *ast.WindowFuncExpr:
		v.ok = false
	case *ast.FuncCallExpr:
		v.ok = v.ok && harmlessCall(x)
	}
	return n, !v.ok
}

func harmlessCall(x *ast.FuncCallExpr) bool {
	name := x.FnName.L
	_, known := functions[name]
	_, ofMariaDB := mariaJSON[name]
	known = known || ofMariaDB || strings.HasSuffix(name, "literal") || slices.Contains(otherFunctions, name) || isGeoFunction(name) // like DATE'2026-01-01'
	return known && x.Schema.O == "" && !slices.Contains(effective, name)
}

func (v *harmlessVisitor) Leave(n ast.Node) (ast.Node, bool) { return n, v.ok }

// skippable reports whether nothing else changes if n is not evaluated.
func skippable(n ast.Node) bool {
	v := &effectVisitor{}
	n.Accept(v)
	return !v.found
}

type effectVisitor struct{ found bool }

func (v *effectVisitor) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.VariableExpr:
		v.found = v.found || x.Value != nil
	case *ast.FuncCallExpr:
		v.found = v.found || !harmlessCall(x)
	}
	return n, v.found
}

func (v *effectVisitor) Leave(n ast.Node) (ast.Node, bool) { return n, !v.found }

var effective = strings.Fields("rand uuid uuid_short sleep benchmark get_lock release_lock release_all_locks is_free_lock is_used_lock last_insert_id found_rows row_count random_bytes")

// classify numbers the classes of columns that inner joins make equal.
func (e *estimator) classify() {
	e.classes = make([]int, len(e.conds))
	class := map[place]int{}
	next := 0
	for i, c := range e.conds {
		if !e.links(c) {
			continue
		}
		a, b := place{c.equal[0].src, c.equal[0].col}, place{c.equal[1].src, c.equal[1].col}
		ca, cb := class[a], class[b]
		switch {
		case ca == 0 && cb == 0:
			next++
			class[a], class[b], e.classes[i] = next, next, next
		case ca == 0:
			class[a], e.classes[i] = cb, cb
		case cb == 0:
			class[b], e.classes[i] = ca, ca
		default:
			for p, n := range class {
				if n == cb {
					class[p] = ca
				}
			}
			for j, n := range e.classes {
				if n == cb {
					e.classes[j] = ca
				}
			}
			e.classes[i] = ca
		}
	}
	// If a table is in a class with two columns, they have to be compared too.
	twice := map[int]bool{}
	seen := map[[2]int]bool{}
	for p, n := range class {
		twice[n] = twice[n] || seen[[2]int{n, p.src}]
		seen[[2]int{n, p.src}] = true
	}
	for i, n := range e.classes {
		if twice[n] {
			e.classes[i] = 0
		}
	}
}

// links reports whether c makes columns of two tables equal in every row, so
// that one can stand for the other.
func (b *block) links(c *cond) bool {
	if c.expr == nil || len(c.equal) != 2 || c.deps&(perRow|outerRef) != 0 {
		return false
	}
	l, r := c.equal[0], c.equal[1]
	return l.src >= 0 && r.src >= 0 && l.src != r.src && !b.sources[l.src].left && !b.sources[r.src].left &&
		l.kind == r.kind && l.coll == r.coll && l.scale == r.scale && l.width == r.width && !l.isTime()
}

// infer adds conditions that follow from others: if a = b and b = c then a = c,
// and if a = 5 as well then b = 5.
func (b *block) infer(conds []*cond) []*cond {
	if len(b.sources) < 2 {
		return conds
	}
	e := &estimator{block: b, conds: conds}
	e.classify()
	members := map[int][]*expr{}
	for i, c := range conds {
		if n := e.classes[i]; n > 0 {
			for _, x := range c.equal {
				if !slices.ContainsFunc(members[n], func(y *expr) bool { return y.src == x.src && y.col == x.col }) {
					members[n] = append(members[n], x)
				}
			}
		}
	}
	if len(members) == 0 {
		return conds
	}
	out := slices.Clone(conds)
	for n := 1; n <= len(conds); n++ {
		list := members[n]
		for i, x := range list {
			for _, y := range list[:i] {
				if x.src == y.src || slices.ContainsFunc(conds, func(c *cond) bool {
					return b.links(c) && (same(c.equal[0], x) && same(c.equal[1], y) || same(c.equal[0], y) && same(c.equal[1], x))
				}) {
					continue
				}
				if c, err := equality(opcode.EQ, x, y); err == nil {
					c.derived = true
					out = append(out, c)
				}
			}
		}
	}
	// implied returns what a condition on one column says about others that are equal to it.
	implied := func(c *cond) (out []*cond) {
		for n := 1; n <= len(conds); n++ {
			list := members[n]
			if len(c.keys) != 1 || c.deps&(perRow|outerRef) != 0 {
				continue
			}
			k := c.keys[0]
			if k.deps != 0 || len(k.cols) != 1 || c.deps != 1<<k.src || c.node != nil && !harmless(c.node) {
				continue
			}
			from := slices.IndexFunc(list, func(x *expr) bool { return x.src == k.src && x.col == k.cols[0] })
			if from < 0 {
				continue
			}
			for i, x := range list {
				if i == from {
					continue
				}
				var made *expr
				var err error
				if k.op == opcode.EQ {
					if made, err = inExpr([]*expr{x}, k.vals, false); err != nil {
						continue
					}
				} else {
					made = compared(k.op, x, k.vals[0][0])
				}
				more := &cond{expr: made, derived: true}
				more.key(k.op, []*expr{x}, k.vals)
				out = append(out, more)
			}
		}
		return out
	}
	for _, c := range conds {
		out = append(out, implied(c)...)
	}
	for _, c := range conds { // the same for the parts of an OR
		if c.parts == nil || c.deps&(perRow|outerRef) != 0 {
			continue
		}
		parts, known := slices.Clone(c.parts), len(c.parts) > 100
		for i, part := range c.parts {
			more := slices.Clip(part)
			for _, x := range part {
				if !known {
					more = append(more, implied(x)...)
				}
			}
			parts[i] = more
		}
		for src := range b.sources {
			if ownParts(c.parts, 1<<src) == nil {
				if own := ownParts(parts, 1<<src); own != nil {
					out = append(out, anyOf(own, 1<<src))
				}
			}
		}
	}
	return out
}

func same(a, b *expr) bool { return a.src == b.src && a.col == b.col }

// ends returns the two sides of an equality of which one reads only source n
// and the other only sources in bound, which a hash join can use.
func (c *cond) ends(n int, bound uint64) (inner, outer *expr, ok bool) {
	if c.sides[0] == nil || c.deps&perRow != 0 {
		return nil, nil, false
	}
	l, r := c.sides[0], c.sides[1]
	if l.deps != 1<<n {
		l, r = r, l
	}
	if l.deps != 1<<n || r.deps&^outerRef == 0 || r.deps&^(bound|outerRef) != 0 || !hashable(l.typ, r.typ) {
		return nil, nil, false
	}
	return l, r, true
}

// matchAny is match for one condition that is no equality. Each part of an OR may have some.
func (e *estimator) matchAny(n int, bound uint64, c *cond) float64 {
	if len(c.parts) < 2 {
		return e.guess(n, c)
	}
	none := 1.0
	for _, part := range c.parts {
		all := 1.0
		for _, x := range part {
			inner, outer, isEqual := x.ends(n, bound)
			switch about := sourcesOnly(x.deps) &^ perRow; {
			case isEqual && inner.src == n && outer.src >= 0:
				all /= max(e.different(n, inner.col), min(e.different(outer.src, outer.col), e.size(outer.src)), 1)
			case about&(1<<n) == 0 && about != 0 && about&(about-1) == 0:
				all *= e.guess(mathbits.TrailingZeros64(about), x)
			default:
				all *= e.guess(n, x)
			}
		}
		none *= 1 - min(all, 1)
	}
	return 1 - none
}

// match returns the part of all pairs of rows, one of source n and one of the
// sources in bound, that the conditions between them let through.
func (e *estimator) match(n int, bound uint64) float64 {
	src := e.sources[n]
	list, classes := e.conds, e.classes
	if src.left {
		list, classes = src.on, nil
	}
	share := 1.0
	seen := map[int]bool{}
	cols := map[int]float64{} // of n, with the other side's number of values
	from := map[int]uint64{}  // the sources that have the other side
	for i, c := range list {
		if c.deps&(1<<n) == 0 || c.deps&^outerRef == 1<<n && !src.left || sourcesOnly(c.deps)&^(bound|1<<n|perRow) != 0 {
			continue
		}
		if c.deps == 1<<n {
			share *= e.guess(n, c)
			continue
		}
		if inner, outer, isEqual := c.ends(n, bound); isEqual && inner.src >= 0 && outer.src >= 0 {
			from[inner.col] |= 1 << outer.src
		}
		if classes != nil && classes[i] > 0 {
			if seen[classes[i]] {
				continue
			}
			seen[classes[i]] = true
		} else if c.derived {
			continue
		}
		inner, outer, isEqual := c.ends(n, bound)
		if !isEqual {
			share *= e.matchAny(n, bound, c)
			continue
		}
		other := 1.0
		if outer.src >= 0 {
			other = min(e.different(outer.src, outer.col), e.size(outer.src))
		}
		if inner.src < 0 {
			own := max(e.rows(n)/10, 1)
			if outer.src >= 0 {
				own = max(other, 1)
			}
			share /= own
			continue
		}
		cols[inner.col] = max(cols[inner.col], other)
	}
	if len(cols) == 0 {
		return share
	}
	// Columns of one key are not independent of each other. But if the values come from
	// different tables, these need not go together.
	if s := e.statsOf(n); s != nil {
		keyed, most := 0, 0.0
		consider := func(columns []int, counts []float64) {
			k, same := 0, ^uint64(0)
			for k < len(columns) && k < len(counts) {
				if _, has := cols[columns[k]]; !has || same&from[columns[k]] == 0 {
					break
				}
				same &= from[columns[k]]
				k++
			}
			if k > keyed {
				keyed, most = k, counts[k-1]
			}
		}
		consider(src.table.PrimaryKey, s.Primary)
		for _, ix := range src.table.Indexes {
			consider(ix.Columns, s.Indexes[ix.ID])
		}
		if keyed > 1 {
			return share / max(most, 1)
		}
	}
	for col, other := range cols {
		share /= max(e.different(n, col), other, 1)
	}
	return share
}

// width is what reading a row costs beyond the request for it.
func (e *estimator) width(n int) float64 {
	if s := e.statsOf(n); s != nil {
		return costRow + costByte*s.RowBytes
	}
	return costRow + costByte*costWidth*float64(len(e.sources[n].cols))
}

// reads estimates how many rows path p returns each time and in how many ranges.
func (e *estimator) reads(n int, p *path) (rows, ranges float64) {
	if p.any != nil {
		for _, q := range p.any {
			r, g := e.reads(n, q)
			rows, ranges = rows+r, ranges+g
		}
		return min(rows, e.rows(n)), ranges
	}
	rows, ranges = e.readsOfAll(n, p)
	if p.prune == nil || p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique) {
		return rows, ranges
	}
	part, share := e.spreads(n, p)
	return max(min(rows, e.rows(n)*share), 0.1), ranges * part
}

// pruned is how many parts of a table a query reads and which share of its rows they have.
type pruned struct{ parts, share float64 }

// spreads returns the number of parts that p has to read, and their share of the rows.
func (e *estimator) spreads(n int, p *path) (parts, share float64) {
	if known, ok := e.parts[n]; ok {
		return known.parts, known.share
	}
	t := e.sources[n].table
	list := p.prune.constantParts(e.planner.session.execution(nil, e.planner.args))
	known := pruned{float64(max(len(list), 1)), 1}
	all := float64(len(t.Leaves()))
	if s := e.statsOf(n); known.parts < all {
		found := 0.0
		if s != nil {
			for _, row := range s.Sample {
				if i, err := t.Locate(row); err == nil && slices.Contains(list, i) {
					found++
				}
			}
		}
		if known.share = known.parts / all; s != nil && len(s.Sample) > 0 {
			known.share = max(found, 0.5) / float64(len(s.Sample))
		}
	}
	if e.parts == nil {
		e.parts = map[int]pruned{}
	}
	e.parts[n] = known
	return known.parts, known.share
}

func (e *estimator) readsOfAll(n int, p *path) (rows, ranges float64) {
	src := e.sources[n]
	rows, ranges = e.rows(n), 1
	if p.search != nil {
		return max(p.search.rows, 0.1), 1
	}
	if p.area != nil {
		return max(rows*e.shareOf(p.area), 0.1), spatialRanges
	}
	s := e.statsOf(n)
	if p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique) {
		for _, k := range p.eq {
			ranges *= float64(len(k.vals))
		}
		return min(ranges, rows), ranges
	}
	fixed := map[*cond]bool{}
	uses := func(k keyCond) *cond {
		for _, c := range slices.Concat(e.conds, src.on) {
			for _, own := range slices.Concat(c.keys, c.nulls) {
				if own.src == k.src && own.op == k.op && slices.Equal(own.cols, k.cols) && len(own.vals) == len(k.vals) && &own.vals[0] == &k.vals[0] {
					return c
				}
			}
		}
		return nil
	}
	local := true
	for _, k := range slices.Concat(p.eq, p.limits) {
		if k.op == opcode.EQ || k.op == opcode.NullEQ {
			ranges *= float64(len(k.vals))
		}
		if c := uses(k); c != nil && c.deps == 1<<n && !src.left && k.deps == 0 {
			fixed[c] = true
		} else {
			local = false
		}
	}
	if p.either != nil {
		ranges *= float64(len(p.either.either))
		fixed[p.either] = true
	}
	wanted := func(c *cond) bool { return fixed[c] }
	if local && len(fixed) > 0 {
		return max(rows*e.share(n, wanted), 0.1), ranges
	}
	different := 1.0
	if s != nil && p.eqCols > 0 {
		counts := s.Primary
		if p.index != nil {
			counts = s.Indexes[p.index.ID]
		}
		if len(counts) > 0 {
			different = max(counts[min(p.eqCols, len(counts))-1], 1)
		}
	} else if p.eqCols > 0 {
		different = math.Pow(10, float64(p.eqCols))
	}
	if p.ofNull() {
		rows *= e.share(n, wanted)
		different = 1
		for _, k := range p.eq {
			if k.deps != 0 {
				for _, col := range k.cols {
					different *= e.different(n, col)
				}
			}
		}
	}
	rows = rows / different * ranges
	if len(p.limits) > 0 {
		if len(fixed) > 0 && p.eqCols == 0 {
			rows *= e.share(n, wanted)
		} else {
			rows *= guessRange
		}
	}
	return max(rows, 0.1), ranges
}

// scanCost is the cost of one read along p.
func (e *estimator) scanCost(n int, p *path) (cost, rows float64) {
	cost, rows = e.readCost(n, p)
	if e.locking {
		cost += rows * costLock
	}
	return cost, rows
}

func (e *estimator) readCost(n int, p *path) (cost, rows float64) {
	rows, ranges := e.reads(n, p)
	if p.any != nil {
		for _, q := range p.any {
			c, _ := e.readCost(n, q)
			cost += c
		}
		return cost, rows
	}
	if p.index == nil {
		if p.eqCols == len(p.columns) {
			return ranges*costPoint + rows*e.width(n), rows
		}
		return ranges*costRange + rows*e.width(n), rows
	}
	if p.search != nil && e.covers(p, n) {
		return rows * costEntry, rows
	}
	if !e.covers(p, n) {
		return ranges*costRange + rows*(costEntry+costPoint+e.width(n)), rows
	}
	cost = ranges*costRange + rows*costEntry
	if p.eqCols == 0 && len(p.limits) == 0 && p.either == nil {
		cost = cost*1.2 + costIndex // because many expect the primary key's order
	}
	return cost, rows
}

// covers reports whether the entries of p's index hold all that is needed.
func (e *estimator) covers(p *path, n int) bool {
	trial := *p
	trial.finish(e.sources[n], n, e.locking)
	return trial.keyOnly
}

// paths returns all ways to find rows of table n, given rows of the sources in
// bound.
func (e *estimator) paths(n int, bound uint64) (list []*path) {
	src := e.sources[n]
	conds := e.conds
	if src.left {
		conds = src.on
	}
	list = append(list, e.pathOn(nil, n, conds, bound))
	for _, ix := range src.table.Indexes {
		if ix.State == store.IndexPublic && !ix.Invisible {
			list = append(list, e.pathOn(ix, n, conds, bound))
		}
	}
	for _, c := range conds {
		if c.search != nil && c.search.src == n {
			list = append(list, e.pathOf(c, conds))
		}
	}
	for _, c := range conds {
		if p := e.pathOfAny(n, c, conds, bound); p != nil {
			list = append(list, p)
		}
	}
	return e.areaPaths(list, n, conds, bound)
}

// pathOfAny returns the path that finds the rows for each part of the OR c in a key of its
// own, nil if there is none.
func (e *estimator) pathOfAny(n int, c *cond, conds []*cond, bound uint64) *path {
	const most = 100
	t := e.sources[n].table
	if len(c.parts) < 2 || len(c.parts) > most || t.IsPast() {
		return nil
	}
	helps := func(part []*cond) bool {
		return slices.ContainsFunc(part, func(c *cond) bool {
			return slices.ContainsFunc(c.keys, func(k keyCond) bool { return k.src == n && k.deps&^bound == 0 })
		})
	}
	for _, part := range c.parts {
		if !helps(part) {
			return nil
		}
	}
	p := &path{columns: t.PrimaryKey, total: true, used: map[*cond]bool{}, prune: e.pruner(n, conds, bound)}
	others := slices.DeleteFunc(slices.Clone(conds), func(o *cond) bool { return o == c })
	for _, part := range c.parts {
		var best *path
		least := math.Inf(1)
		for _, ix := range append([]*store.Index{nil}, t.Indexes...) {
			if ix != nil && (ix.State != store.IndexPublic || ix.Invisible) {
				continue
			}
			q := e.pathOn(ix, n, slices.Concat(part, others), bound)
			if q.eqCols == 0 && len(q.limits) == 0 || !slices.ContainsFunc(part, func(c *cond) bool { _, used := q.used[c]; return used }) {
				continue
			}
			if cost, _ := e.readCost(n, q); cost < least {
				best, least = q, cost
			}
		}
		if best == nil {
			return nil
		}
		best.among = true
		p.any = append(p.any, best)
		p.deps |= best.deps
	}
	if !slices.ContainsFunc(p.any, func(q *path) bool { return q.index != p.any[0].index }) && c.either != nil && c.col.src == n {
		return nil // one read of several ranges does it
	}
	return p
}

// single reports whether p has one value for each column of a unique key.
func (p *path) single() bool {
	return p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique) && p.deps == 0 && !p.lists
}

// ofNull tells whether p finds rows by a NULL, which often is the value of most of them.
func (p *path) ofNull() bool {
	return slices.ContainsFunc(p.eq, func(k keyCond) bool { return k.op == opcode.NullEQ })
}

// searches tells whether p is not simply one along a key.
func (p *path) searches() bool { return p.search != nil || p.area != nil || p.any != nil }

// ways returns the best way to read source n once and, if there is one, the best
// to look its rows up for each row of the sources in bound.
func (e *estimator) ways(n int, bound uint64, first bool) *access {
	src := e.sources[n]
	list := e.conds
	if src.left {
		list = src.on
	}
	relevant := src.lateral
	for _, c := range list {
		if c.deps&(1<<n) != 0 {
			relevant |= sourcesOnly(c.deps) &^ perRow
		}
	}
	key := accessKey{n, bound & relevant, first}
	if a, known := e.access[key]; known {
		return a
	}
	fanout := e.size(n) * e.match(n, bound)
	if src.left {
		fanout = max(fanout, 1)
	}
	best := &access{once: true, fanout: fanout, setup: math.Inf(1)}
	for _, c := range list {
		if _, _, ok := c.ends(n, bound); ok {
			best.hashed = true
		}
	}
	finish := func(a *access, rows float64) {
		if a.once = true; first {
			return
		}
		a.setup += costTrip
		if a.hashed {
			a.setup += rows * costBuild // one worker does it
			a.each = costProbe + a.fanout*costCheck
		} else {
			a.each = rows * costCheck
		}
	}
	if src.table == nil {
		best.path, best.read = &path{}, e.rows(n)
		best.setup = best.read * costRow
		if src.derived != nil {
			best.setup = max(src.derived.cost, best.setup)
		}
		if src.isLateral {
			best.once, best.each, best.setup = false, best.setup, 0
		} else {
			finish(best, e.size(n))
		}
		e.access[key] = best
		return best
	}
	reads := e.paths(n, 0)
	for _, p := range reads {
		if p.single() { // nothing can be better, so save the look at the sample
			reads = []*path{p}
			break
		}
	}
	for _, p := range reads {
		cost, rows := e.scanCost(n, p)
		if cost = e.wallOf(n, p, cost); cost < best.setup {
			best.path, best.setup, best.read = p, cost, rows
		}
	}
	finish(best, e.size(n))
	if bound != 0 {
		var other *access
		for _, p := range e.paths(n, bound) {
			if p.deps == 0 {
				continue
			}
			cost, rows := e.scanCost(n, p)
			if cost += rows * costCheck; other == nil || cost < other.each {
				other = &access{path: p, setup: costTrip, each: cost, fanout: fanout, read: rows}
			}
		}
		if other != nil {
			if best.lookup = other; best.hashed {
				other.whole = best
			}
		}
	}
	e.access[key] = best
	return best
}

// partial is a plan for some of the sources.
type partial struct {
	bound  uint64
	setup  float64 // before the first row
	run    float64 // until the last one
	rows   float64
	last   int
	access *access
	before *partial
	sorted bool
}

func (p *partial) cost(part float64) float64 { return p.setup + p.run*part }

// extend joins source n to p.
func (e *estimator) extend(p *partial, n int, part float64) *partial {
	a := e.ways(n, p.bound, false)
	each := e.wall(a.each*p.rows, scanSpeedup)
	if l := a.lookup; l != nil {
		if one := e.wall(l.each*p.rows, lookupSpeedup); l.setup+one*part < a.setup+each*part {
			a, each = l, one
		}
	}
	rows := max(p.rows*a.fanout, 0.01)
	return &partial{bound: p.bound | 1<<n, setup: p.setup + a.setup, run: p.run + each + e.wall(rows*costCheck, scanSpeedup), rows: rows, last: n, access: a, before: p, sorted: p.sorted}
}

// starts returns the plans for one source.
func (e *estimator) starts(n int) []*partial {
	a := e.ways(n, 0, true)
	list := []*partial{{bound: 1 << n, setup: costTrip, run: a.setup, rows: e.size(n), last: n, access: a}}
	src := e.sources[n]
	if src.table == nil || e.grouped || e.windows != nil || e.orderBy == nil {
		return list
	}
	for _, p := range e.paths(n, 0) {
		if sorted, _ := e.pathOrder(p, n); sorted {
			cost, rows := e.scanCost(n, p)
			list = append(list, &partial{bound: 1 << n, setup: costTrip, run: cost, rows: e.size(n), last: n, sorted: true,
				access: &access{path: p, once: true, setup: cost, read: rows, fanout: 1}})
		}
	}
	return list
}

// search looks for the cheapest plan. part is how much of the result LIMIT lets
// the client see.
func (e *estimator) search(fixed bool, wanted float64) *partial {
	all := e.order
	part := func(p *partial) float64 {
		if wanted == 0 || e.grouped || e.windows != nil || e.distinct || e.orderBy != nil && !p.sorted {
			return 1
		}
		return min(1, wanted/max(p.rows, 1))
	}
	type key struct {
		bound  uint64
		sorted bool
	}
	layer := map[key]*partial{}
	put := func(to map[key]*partial, p *partial) {
		k := key{p.bound, p.sorted}
		if old := to[k]; old == nil || p.cost(part(p)) < old.cost(part(old)) {
			to[k] = p
		}
	}
	for i, n := range all {
		if fixed && i > 0 {
			break
		}
		if e.sources[n].left || e.needs[n] != 0 {
			continue
		}
		for _, p := range e.starts(n) {
			put(layer, p)
		}
	}
	for size := 1; size < len(all); size++ {
		next := map[key]*partial{}
		beam := make([]*partial, 0, len(layer))
		for _, p := range layer {
			beam = append(beam, p)
		}
		slices.SortFunc(beam, func(a, b *partial) int {
			return cmp.Or(cmp.Compare(a.cost(1)+a.rows*costRange, b.cost(1)+b.rows*costRange), cmp.Compare(a.bound, b.bound))
		})
		width := maxBeam
		if len(all) > 10 {
			width = maxBeam / 4
		}
		for _, p := range beam[:min(len(beam), width)] {
			var candidates []int
			connected := false
			for i, n := range all {
				if p.bound&(1<<n) != 0 || e.needs[n]&^p.bound != 0 || fixed && i != size {
					continue
				}
				joins := e.joins(n, p.bound)
				if joins && !connected && !fixed {
					candidates = slices.DeleteFunc(candidates, func(n int) bool { return e.size(n) > 50 })
				}
				if connected = connected || joins; joins || !connected || e.size(n) <= 50 {
					candidates = append(candidates, n)
				}
			}
			for _, n := range candidates {
				put(next, e.extend(p, n, part(p)))
			}
		}
		if len(next) == 0 {
			return nil
		}
		layer = next
	}
	var best *partial
	total := func(p *partial) float64 {
		c := p.cost(part(p))
		if e.orderBy != nil && !p.sorted && !e.grouped {
			c += p.rows * costSort
		}
		return c
	}
	for _, p := range layer {
		if best == nil || total(p) < total(best) || total(p) == total(best) && p.sorted && !best.sorted {
			best = p
		}
	}
	return best
}

// joins reports whether some condition ties source n to those in bound.
func (e *estimator) joins(n int, bound uint64) bool {
	list := e.conds
	if e.sources[n].left {
		return true
	}
	return slices.ContainsFunc(list, func(c *cond) bool {
		return c.deps&(1<<n) != 0 && c.deps&bound != 0 && sourcesOnly(c.deps)&^(bound|1<<n) == 0
	}) || e.sources[n].lateral&bound != 0
}

// combinations estimates how many different values several columns of a source
// have together. The first columns of a key are not independent of each other,
// and their number is known.
func (e *estimator) combinations(n int, cols []int) float64 {
	product := func(cols []int) float64 {
		all := 1.0
		for _, col := range cols {
			all *= e.different(n, col)
		}
		return all
	}
	src := e.sources[n]
	if len(cols) < 2 || src.table == nil {
		return product(cols)
	}
	s := e.statsOf(n)
	if s == nil {
		return product(cols)
	}
	counts, first := []float64(nil), []int(nil)
	try := func(key []int, known []float64) {
		used := 0
		for used < min(len(key), len(known)) && slices.Contains(cols, key[used]) {
			used++
		}
		if used > len(first) {
			counts, first = known, key[:used]
		}
	}
	try(src.table.PrimaryKey, s.Primary)
	for _, ix := range src.table.Indexes {
		if known := s.Indexes[ix.ID]; len(known) > 0 {
			try(ix.Columns, known)
		}
	}
	if len(first) < 2 {
		return product(cols)
	}
	rest := slices.DeleteFunc(slices.Clone(cols), func(col int) bool { return slices.Contains(first, col) })
	return max(counts[len(first)-1], 1) * product(rest)
}

// result estimates the number of rows the block returns.
func (e *estimator) result(rows float64, wanted float64) float64 {
	if e.grouped {
		if e.group == nil {
			return 1
		}
		groups := 1.0
		cols := map[int][]int{} // per source
		for _, g := range e.group {
			if g.src >= 0 {
				cols[g.src] = append(cols[g.src], g.col)
			} else {
				groups *= 30
			}
		}
		for n, list := range cols {
			groups *= e.combinations(n, list)
		}
		if rows = min(rows, groups); e.having != nil {
			rows /= 3
		}
	} else if e.distinct && len(e.out) == 1 && e.out[0].src >= 0 {
		rows = min(rows, e.different(e.out[0].src, e.out[0].col))
	}
	if wanted > 0 {
		rows = min(rows, wanted)
	}
	return max(rows, 0.1)
}

// simple returns the plan for a block with a single source that needs no
// statistics, because there is only one way that makes sense.
func (e *estimator) simple(fixed bool) *partial {
	if len(e.order) != 1 {
		return nil
	}
	n := e.order[0]
	src := e.sources[n]
	if src.table == nil {
		return nil
	}
	whole := func(p *path) bool {
		return p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique) && p.deps == 0
	}
	list := e.paths(n, 0)
	if e.locking && len(src.table.Indexes) == 0 && !slices.ContainsFunc(list, (*path).searches) || len(list) == 1 || list[0].single() {
		a := &access{path: list[0], once: true, fanout: 1, read: 1}
		if !whole(list[0]) {
			a.read = guessRows
			if s := e.statsOf(n); s != nil && !e.locking {
				if a.read = s.Rows; a.path.eqCols > 0 && len(s.Primary) >= a.path.eqCols {
					a.read /= max(s.Primary[a.path.eqCols-1], 1)
				}
				if a.read > ParallelCost {
					return nil // worth a closer look
				}
			}
		}
		return &partial{bound: 1 << n, setup: costTrip, run: costPoint, rows: a.read, last: n, access: a}
	}
	for _, p := range list[1:] {
		if p.single() {
			return &partial{bound: 1 << n, setup: costTrip, run: 2 * costPoint, rows: 1, last: n, access: &access{path: p, once: true, fanout: 1, read: 1}}
		}
	}
	if slices.ContainsFunc(list, (*path).searches) {
		return nil
	}
	return e.obvious(n, list)
}

// obvious returns the plan that uses an index if that has values for all columns
// that any other one has, and is so much more selective that no look at the
// sampled rows can change the choice.
func (e *estimator) obvious(n int, list []*path) *partial {
	s := e.statsOf(n)
	if s == nil {
		return nil
	}
	values := func(p *path) float64 {
		counts := s.Primary
		if p.index != nil {
			counts = s.Indexes[p.index.ID]
		}
		if p.eqCols == 0 || p.eqCols > len(counts) {
			return 1
		}
		return counts[p.eqCols-1]
	}
	best := list[0]
	for _, p := range list[1:] {
		if p.eqCols > best.eqCols {
			best = p
		}
	}
	if best.eqCols == 0 || best.index != nil && best.index.Prefix(best.eqCols-1) > 0 {
		return nil
	}
	for _, p := range list {
		if len(p.limits) > 0 || p.lists || p.deps != 0 || p.either != nil || p.ofNull() {
			return nil
		}
		if p == best {
			continue
		}
		if values(best) < 20*values(p) {
			return nil
		}
		for _, col := range p.columns[:p.eqCols] {
			if !slices.Contains(best.columns[:best.eqCols], col) {
				return nil
			}
		}
	}
	read := max(s.Rows/values(best), 0.1)
	if read > 1000 {
		return nil
	}
	each := e.width(n)
	if best.index != nil {
		each += costEntry + costPoint
	}
	return &partial{bound: 1 << n, setup: costTrip, run: read * each, rows: read, last: n, access: &access{path: best, once: true, fanout: 1, read: read}}
}
