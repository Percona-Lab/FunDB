package sql

import (
	"cmp"
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/format"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file writes plans as MySQL's FORMAT=TREE does, and as its FORMAT=JSON does from
// version 2 of that format on.

// planStep is a step of a plan, with the steps that it gets its rows from.
type planStep struct {
	heading string // what the step is for, in a line of its own
	text    string
	keys    map[string]any // for JSON
	inputs  []*planStep
	nested  []*planStep // subqueries of the select list

	rows, cost float64 // expected; the cost in microseconds, 0: not known
	guessed    bool    // rows is set

	measured    bool
	loops, seen int64 // real runs, and rows of all of them
	first, last int64 // nanoseconds of all runs, until the first row and the last one
	facts       []fact
}

// fact is something that MySQL has no word for.
type fact struct {
	name  string
	value int64
}

func newStep(text, access string, inputs ...*planStep) *planStep {
	return &planStep{text: text, keys: map[string]any{"access_type": access}, inputs: inputs}
}

func (s *planStep) set(key string, value any) *planStep {
	s.keys[key] = value
	return s
}

func (s *planStep) expect(rows, cost float64) *planStep {
	s.rows, s.cost, s.guessed = rows, cost, true
	return s
}

// ran notes what was measured. first and last include the inputs.
func (s *planStep) ran(loops, rows, first, last int64) *planStep {
	s.measured, s.loops, s.seen, s.first, s.last = true, loops, rows, min(first, last), last
	return s
}

func (s *planStep) fact(name string, n int64) {
	if n > 0 {
		s.facts = append(s.facts, fact{name, n})
	}
}

// sum returns the time of some steps, given their own.
func sum(s *planStep, own ...step) int64 {
	n := s.last
	for _, o := range own {
		n += o.busy
	}
	return n
}

// steps returns what b does, as a tree.
func (e *explainer) steps(b *block) *planStep {
	if s := e.trees[b]; s != nil {
		return s
	}
	m := e.of(b)
	shown := map[*block]bool{}
	var top *planStep
	over := func(s *planStep, rows float64, own step) {
		s.inputs = append([]*planStep{top}, s.inputs...)
		if rows >= 0 && b.planned != nil {
			s.expect(rows, b.cost)
		}
		if m != nil {
			s.ran(m.runs, own.rows, own.first, sum(top, own))
		}
		top = s
	}
	aggregates := func() (list []string) {
		for _, a := range b.aggs {
			list = append(list, e.aggregateText(b, a))
		}
		return list
	}
	switch {
	case b.counted && (m == nil || m.counts || m.runs == 0):
		name := b.sources[0].alias
		top = newStep("Count rows in "+name, "count_rows").set("table_name", name)
		if m != nil {
			top.ran(m.runs, m.group.rows, m.group.first, m.group.busy)
		}
	case b.parts() != nil:
		top = e.combined(b, m)
	case e.impossible(b):
		top = newStep("Zero rows (Impossible WHERE)", "zero_rows").set("zero_rows_cause", "Impossible WHERE")
		if m != nil {
			top.ran(m.runs, 0, 0, 0)
		}
	case len(b.order) == 0:
		top = newStep("Rows fetched before execution", "rows_fetched_before_execution").expect(1, 0)
		if m != nil {
			top.ran(m.runs, m.runs, 0, 0)
		}
		if len(b.always) > 0 {
			passed := step{}
			if m != nil {
				passed.rows = m.end.rows
			}
			over(e.filter(b, b.always, shown), -1, passed)
		}
	default:
		top = e.joined(b, m, shown)
		if len(b.always) > 0 {
			rows := step{rows: top.seen, first: top.first}
			over(e.filter(b, b.always, shown), -1, rows)
		}
	}
	at := func(pick func(*measured) step) step {
		if m == nil {
			return step{}
		}
		return pick(m)
	}
	if len(b.late) > 0 {
		over(e.filter(b, b.late, shown), -1, at(func(m *measured) step { return m.late }))
	}
	if b.grouped && !(b.counted && len(top.inputs) == 0 && top.keys["access_type"] == "count_rows") {
		own := at(func(m *measured) step { return m.group })
		list := strings.Join(aggregates(), ", ")
		switch {
		case b.group == nil:
			s := newStep("Aggregate", "aggregate").set("functions", aggregates())
			if list != "" {
				s.text += ": " + list
			}
			over(s, 1, own)
		default:
			what := "Aggregate using temporary table"
			if b.rollup {
				what = "Aggregate with rollup using temporary table"
			}
			s := newStep(what, "temp_table_aggregate").set("functions", aggregates()).set("group_by", e.exprTexts(b, b.group)).set("rollup", b.rollup)
			over(s, b.estimate, own)
			over(newStep("Table scan on <temporary>", "table").set("table_name", "<temporary>"), b.estimate, step{rows: own.rows, first: own.first})
		}
	}
	if b.having != nil {
		text := enclosed(e.exprText(b, b.having))
		s := newStep("Filter: "+text, "filter").set("condition", text)
		e.within(b, b.having.node, s, shown)
		over(s, -1, at(func(m *measured) step { return m.having }))
	}
	if b.windows != nil {
		var list []string
		for _, w := range b.windows {
			list = append(list, e.nodeText(b, w.node))
		}
		text := "Window aggregate"
		over(newStep(text+": "+strings.Join(list, ", "), "window").set("functions", list).set("buffering", true), -1, at(func(m *measured) step { return m.windows }))
	}
	if b.distinct {
		own := at(func(m *measured) step { return m.distinct })
		over(newStep("Temporary table with deduplication", "materialize").set("deduplication", true).set("temp_table", true), b.estimate, own)
		over(newStep("Table scan on <temporary>", "table").set("table_name", "<temporary>"), b.estimate, step{rows: own.rows, first: own.first})
	}
	limit, offset := e.limits(b)
	if b.orderBy != nil && !b.sorted && (e.vector(b) == nil && !e.closest(b) || m != nil && m.runs > 0 && !m.nearest) {
		var fields []string
		for _, k := range b.orderBy {
			text := e.exprText(b, k.expr)
			if k.desc {
				text += " DESC"
			}
			fields = append(fields, text)
		}
		s := newStep("Sort: "+strings.Join(fields, ", "), "sort").set("sort_fields", fields)
		rows := b.estimate
		if limit >= 0 && !b.calc {
			s.text += ", limit input to " + strconv.FormatInt(limit+offset, 10) + " row(s) per chunk"
			s.set("per_chunk_limit", limit+offset)
			rows = min(rows, float64(limit+offset))
		}
		over(s, rows, at(func(m *measured) step { return m.order }))
	}
	if limit >= 0 {
		text := "Limit: " + strconv.FormatInt(limit, 10) + " row(s)"
		if offset > 0 {
			text = "Limit/Offset: " + strconv.FormatInt(limit, 10) + "/" + strconv.FormatInt(offset, 10) + " row(s)"
		}
		if b.calc {
			text += " (no early end due to SQL_CALC_FOUND_ROWS)"
		}
		s := newStep(text, "limit").set("limit", limit+offset).set("limit_offset", offset)
		over(s, min(b.estimate, float64(limit)), at(func(m *measured) step { return m.end }))
	}
	if m != nil && m.runs > 0 { // the last step also computes the select list
		if top.last = max(m.took, top.last); top.seen == 0 && limit < 0 {
			top.seen = m.out
		}
		top.first = min(max(m.first, top.first), top.last)
	}
	for _, sub := range b.subs {
		if !shown[sub] {
			top.nested = append(top.nested, e.subquery(sub, b.place(sub))...)
		}
	}
	e.trees[b] = top
	return top
}

// place tells where b has a subquery. It is a condition also if an index does what that asks for.
func (b *block) place(sub *block) string {
	in := func(c *cond) bool { return contains(c.node, sub.asked) }
	if slices.ContainsFunc(b.conds, in) || slices.ContainsFunc(b.sources, func(s *source) bool { return slices.ContainsFunc(s.on, in) }) {
		return "condition"
	}
	return "projection"
}

// limits returns LIMIT and OFFSET, or -1.
func (e *explainer) limits(b *block) (limit, offset int64) {
	if b.limit == nil {
		return -1, 0
	}
	x := e.session.execution(nil, e.args)
	x.trial = true
	n, err := rowCount(b.limit, &env{execution: x}, math.MaxUint64)
	if err != nil || n > math.MaxInt64/4 {
		return -1, 0
	}
	from, _ := rowCount(b.offset, &env{execution: x}, 0)
	return int64(n), int64(min(from, math.MaxInt64/4))
}

// vector returns the search in a VECTOR index that is expected.
func (e *explainer) vector(b *block) *proximity {
	if _, uses := b.nearestExpected(); uses {
		return b.nearest
	}
	return nil
}

// closest tells whether a SPATIAL index is expected to give the nearest rows.
func (e *explainer) closest(b *block) bool {
	_, uses := b.closestExpected()
	return uses
}

// subquery returns the tree of a subquery. If it has also run once for all rows of the
// enclosing block, that is another tree.
func (e *explainer) subquery(b *block, where string) []*planStep {
	number := strconv.Itoa(e.ids[b])
	kind := "run only once"
	if b.correlated {
		kind = "dependent"
	}
	own := *e.steps(b)
	s := &own
	s.keys = map[string]any{"subquery": true, "dependent": b.correlated, "cacheable": !b.correlated, "subquery_location": where}
	for k, v := range e.steps(b).keys {
		s.keys[k] = v
	}
	s.heading = "Select #" + number + " (subquery in " + where + "; " + kind + ")"
	list := []*planStep{s}
	if w := e.of(b.whole); w != nil && w.runs > 0 {
		e.block(b.whole, "SUBQUERY")
		e.rest()
		own := *e.steps(b.whole)
		own.heading = "Select #" + number + " (subquery in " + where + "; run once for all rows)"
		list = append(list, &own)
	}
	return list
}

// filter returns the step that checks conditions.
func (e *explainer) filter(b *block, conds []*cond, shown map[*block]bool) *planStep {
	text := e.condTexts(b, conds)
	s := newStep("Filter: "+text, "filter").set("condition", text)
	var columns []string
	for _, c := range conds {
		e.within(b, c.node, s, shown)
		for n, src := range b.sources {
			if c.deps&(1<<n) == 0 || c.node == nil {
				continue
			}
			for _, name := range columnsRead(c.node) {
				if i := src.column(name.Name.O); i >= 0 {
					if full := e.columnName(src, i); !slices.Contains(columns, full) {
						columns = append(columns, full)
					}
				}
			}
		}
	}
	slices.Sort(columns)
	return s.set("filter_columns", columns)
}

func (e *explainer) columnName(src *source, col int) string {
	return strings.TrimPrefix(src.schema+"."+src.alias+"."+src.cols[col].name, ".")
}

// subFinder finds a subquery.
type subFinder struct {
	sub   *ast.SubqueryExpr
	found bool
}

func (f *subFinder) Enter(n ast.Node) (ast.Node, bool) {
	f.found = f.found || n == ast.Node(f.sub)
	return n, f.found
}

func (f *subFinder) Leave(n ast.Node) (ast.Node, bool) { return n, true }

func contains(n ast.Node, sub *ast.SubqueryExpr) bool {
	if n == nil || sub == nil {
		return false
	}
	f := &subFinder{sub: sub}
	n.Accept(f)
	return f.found
}

// within adds the subqueries in n to the step.
func (e *explainer) within(b *block, n ast.ExprNode, s *planStep, shown map[*block]bool) {
	if n == nil {
		return
	}
	for _, sub := range b.subs {
		if !shown[sub] && contains(n, sub.asked) {
			shown[sub] = true
			s.inputs = append(s.inputs, e.subquery(sub, "condition")...)
		}
	}
}

// nodeText writes an expression.
func (e *explainer) nodeText(b *block, n ast.Node) string {
	restored := func(n ast.Node) (string, bool) {
		var t strings.Builder
		flags := format.RestoreStringSingleQuotes | format.RestoreStringEscapeBackslash | format.RestoreKeyWordLowercase |
			format.RestoreSpacesAroundBinaryOperation | format.RestoreStringWithoutDefaultCharset
		err := n.Restore(format.NewRestoreCtx(flags, &t))
		return t.String(), err == nil
	}
	text, ok := restored(n)
	if !ok {
		return "?"
	}
	for _, sub := range b.subs {
		if contains(n, sub.asked) {
			if inner, ok := restored(sub.asked); ok {
				text = strings.Replace(text, inner, "(select #"+itoa(e.ids[sub])+")", 1)
			}
		}
	}
	return strings.ReplaceAll(strings.ReplaceAll(polished(text), "count(1)", "count(0)"), ",", ", ")
}

// exprText writes what an expression computes.
func (e *explainer) exprText(b *block, x *expr) string {
	switch {
	case x == nil:
		return "?"
	case x.up != nil && x.up.name != "":
		if x.node != nil {
			return e.nodeText(b, x.node)
		}
		return x.up.name
	case x.src >= 0 && x.src < len(b.sources) && x.deps != 0:
		if src := b.sources[x.src]; src.cols[x.col].name != "" {
			return strings.TrimPrefix(src.alias+"."+src.cols[x.col].name, ".")
		} else if d := src.derived; d != nil && x.col < len(d.out) {
			return e.exprText(d, d.out[x.col].expr)
		}
	case x.node != nil:
		return e.nodeText(b, x.node)
	case x.known != nil:
		return constantText(*x.known)
	}
	return "?"
}

func constantText(v store.Value) string {
	switch {
	case v.IsNull():
		return "NULL"
	case v.K == store.String || v.K == store.Bytes || v.K == store.Time:
		return "'" + strings.ReplaceAll(v.String(), "'", "\\'") + "'"
	}
	return v.String()
}

func (e *explainer) exprTexts(b *block, list []*expr) (texts []string) {
	for _, x := range list {
		texts = append(texts, e.exprText(b, x))
	}
	return texts
}

func (e *explainer) aggregateText(b *block, a *aggregate) string {
	if a.node == nil {
		return "?"
	}
	return e.nodeText(b, a.node)
}

// condText writes a condition. Those that the planner has concluded from others are not in the
// statement.
func (e *explainer) condText(b *block, c *cond) string {
	text := "?"
	switch {
	case c.node != nil:
		text = e.nodeText(b, c.node)
	case c.sides[0] != nil && c.sides[1] != nil:
		text = e.exprText(b, c.sides[0]) + " = " + e.exprText(b, c.sides[1])
	case c.expr != nil:
		text = e.exprText(b, c.expr)
	}
	if text == "?" && c.node == nil && c.parts != nil {
		var each []string
		for _, part := range c.parts {
			var all []string
			for _, o := range part {
				if t := e.condText(b, o); !slices.Contains(all, t) {
					all = append(all, t)
				}
			}
			each = append(each, strings.Join(all, " and "))
		}
		return "(" + strings.Join(each, " or ") + ")"
	}
	if text == "?" && len(c.keys) > 0 {
		k := c.keys[0]
		src := b.sources[k.src]
		var each []string
		for _, v := range k.vals {
			for i, col := range k.cols {
				left := &expr{src: k.src, col: col, deps: 1 << k.src}
				if col >= len(src.cols) {
					continue
				}
				each = append(each, e.exprText(b, left)+" "+operators[k.op]+" "+e.exprText(b, v[i]))
			}
		}
		text = strings.Join(each, " or ")
	}
	return enclosed(text)
}

var operators = map[opcode.Op]string{opcode.EQ: "=", opcode.LT: "<", opcode.LE: "<=", opcode.GT: ">", opcode.GE: ">="}

// enclosed puts parentheses around a condition, unless it has them.
func enclosed(text string) string {
	if !strings.HasPrefix(text, "(") || !strings.HasSuffix(text, ")") || strings.Contains(text, ") ") {
		text = "(" + text + ")"
	}
	return text
}

func (e *explainer) condTexts(b *block, conds []*cond) string {
	var list []string
	for _, c := range conds {
		if t := e.condText(b, c); !slices.Contains(list, t) {
			list = append(list, t)
		}
	}
	if len(list) == 1 {
		return list[0]
	}
	return "(" + strings.Join(list, " and ") + ")"
}

// combined returns the steps of a UNION or the like, and of a recursive WITH.
func (e *explainer) combined(b *block, m *measured) *planStep {
	parts := b.parts()
	first := slices.IndexFunc(parts, func(p member) bool {
		return slices.ContainsFunc(p.block.sources, func(s *source) bool { return s.round != nil })
	})
	timed := func(s *planStep) *planStep {
		if m != nil {
			n := b.order[0]
			s.ran(m.runs, m.scans[n].rows, m.scans[n].first, m.scans[n].busy)
		}
		if b.planned != nil {
			s.expect(b.estimate, b.cost)
		}
		return s
	}
	if first > 0 {
		s := newStep("Repeat until convergence", "")
		seeds := e.fold(b, parts[:first], timed)
		if len(parts[:first]) == 1 || seeds.keys["access_type"] != "append" {
			s.inputs = append(s.inputs, seeds)
		} else {
			s.inputs = append(s.inputs, seeds.inputs...)
		}
		repeated := make([]*planStep, 0, len(parts))
		for _, p := range parts[first:] {
			own := *e.steps(p.block)
			own.heading = "Repeat until convergence"
			repeated = append(repeated, &own)
		}
		s.inputs = append(s.inputs, repeated...)
		s.text = "Materialize recursive CTE " + e.names[b]
		s.keys = map[string]any{"access_type": "materialize", "recursive": true, "cte": true, "union": true,
			"deduplication": slices.ContainsFunc(parts[first:], func(p member) bool { return p.op == ast.Union })}
		return timed(s)
	}
	return e.fold(b, parts, timed)
}

// fold combines queries from left to right.
func (e *explainer) fold(b *block, parts []member, timed func(*planStep) *planStep) *planStep {
	top := e.steps(parts[0].block)
	for i := 1; i < len(parts); {
		op, inputs := parts[i].op, []*planStep{top}
		for ; i < len(parts) && parts[i].op == op; i++ {
			inputs = append(inputs, e.steps(parts[i].block))
		}
		word, access := "", "materialize"
		switch op {
		case ast.Union:
			word = "Union materialize with deduplication"
		case ast.UnionAll:
			word, access = "Append", "append"
		case ast.Except:
			word = "Except materialize with deduplication"
		case ast.ExceptAll:
			word = "Except all materialize"
		case ast.Intersect:
			word = "Intersect materialize with deduplication"
		case ast.IntersectAll:
			word = "Intersect all materialize"
		}
		top = timed(newStep(word, access, inputs...))
		if access == "append" {
			continue
		}
		name := strings.ToLower(strings.Fields(word)[0])
		top.set(name, true).set("temp_table", true).set("deduplication", strings.HasSuffix(word, "deduplication"))
		top = timed(newStep("Table scan on <"+name+" temporary>", "table", top).set("table_name", "<"+name+" temporary>"))
	}
	return top
}

// joined returns the steps that read and join the sources.
func (e *explainer) joined(b *block, m *measured, shown map[*block]bool) *planStep {
	var top *planStep
	for level, n := range b.order {
		src := b.sources[n]
		f := e.facts[src]
		if f == nil {
			f = &sourceFacts{name: src.alias, access: "ALL", rows: -1}
		}
		inner, after := f.rest, []*cond(nil)
		if src.left {
			inner = slices.DeleteFunc(slices.Clone(inner), func(c *cond) bool { return slices.Contains(src.where, c) })
			after = src.where
		}
		after = slices.Concat(after, src.nested)
		hashed := level > 0 && src.once
		var extra []*cond
		if hashed { // what is checked before the join, and after that
			for _, c := range inner {
				if !(c.early && c.deps == 1<<n) && !slices.ContainsFunc(src.hash, func(h hashKey) bool {
					return c.sides[0] == h.inner && c.sides[1] == h.outer || c.sides[0] == h.outer && c.sides[1] == h.inner
				}) {
					extra = append(extra, c)
				}
			}
			inner = slices.DeleteFunc(slices.Clone(inner), func(c *cond) bool { return !c.early || c.deps != 1<<n })
		}
		scan := e.access(b, n, f, m)
		if m != nil {
			s := m.scans[n]
			if hashed {
				s = m.wholes[n]
			}
			loops := s.loops
			if level == 0 {
				loops = m.runs
			}
			scan.ran(loops, s.rows, s.first, s.busy)
			if scan.facts = nil; m.workers > 0 && level == 0 {
				scan.fact("workers", m.workers)
				scan.fact("pieces", m.pieces)
			}
			scan.fact("requests", m.reads[n].Requests)
			scan.fact("bytes", m.reads[n].Read)
		}
		if len(inner) > 0 {
			s := e.filter(b, inner, shown)
			s.inputs = append([]*planStep{scan}, s.inputs...)
			if m != nil {
				own, rows := m.filters[n], m.filters[n].rows
				if hashed {
					own, rows = step{}, m.kept[n]
				}
				s.ran(scan.loops, rows, max(scan.first, min(own.first, scan.last+own.busy)), scan.last+own.busy)
			}
			if src.expected > 0 && level == 0 {
				s.expect(src.expected, src.total)
			} else if f.rows >= 0 {
				s.expect(math.Max(float64(f.rows)*f.filtered/100, 0), src.cost)
			}
			scan = s
		}
		if level == 0 {
			if top = scan; m != nil && len(inner) == 0 { // nothing to check, but time was spent on seeing that
				top.last += m.filters[n].busy
			}
			top = e.after(b, n, m, after, top, shown)
			continue
		}
		kind := map[bool]string{true: "left", false: "inner"}[src.left]
		var s *planStep
		if hashed {
			var on []string
			for _, h := range src.hash {
				on = append(on, "("+e.exprText(b, h.outer)+" = "+e.exprText(b, h.inner)+")")
			}
			text := strings.ToUpper(kind[:1]) + kind[1:] + " hash join "
			if on == nil {
				text += "(no condition)"
			} else {
				text += strings.Join(on, ", ")
			}
			var more []string
			for _, c := range extra {
				more = append(more, e.condText(b, c))
			}
			if more != nil {
				text += ", extra conditions: " + strings.Join(more, " and ")
			}
			scan = e.headed(scan, "Hash")
			s = newStep(text, "join", top, scan).set("join_algorithm", "hash").set("hash_condition", on).set("extra_condition", more)
			if m != nil && m.scans[n].loops > 0 {
				l := m.scans[n]
				few := e.headed(newStep("Index lookup on "+f.name, "index").set("table_name", f.name).ran(l.loops, l.rows, l.first, l.busy), "Lookups, as there were few rows")
				s.inputs = append(s.inputs, few)
			}
		} else {
			s = newStep("Nested loop "+kind+" join", "join", top, scan).set("join_algorithm", "nested_loop")
			if m != nil && m.wholes[n].loops > 0 {
				w := m.wholes[n]
				all := e.headed(newStep("Table scan on "+f.name, "table").set("table_name", f.name).ran(w.loops, w.rows, w.first, w.busy), "Hash, instead of further lookups")
				all.fact("after_lookups", m.lookups[n])
				s.inputs = append(s.inputs, all)
			}
		}
		if s.set("join_type", kind+" join"); src.alias == "" && src.derived != nil {
			s.set("semijoin_strategy", "materialization")
		}
		for _, c := range extra {
			e.within(b, c.node, s, shown)
		}
		if b.planned != nil {
			s.expect(src.expected, src.total)
		}
		if m != nil {
			last := top.last + m.joins[n].busy + m.builds[n].busy + m.scans[n].busy + m.filters[n].busy
			s.ran(m.runs, m.joins[n].rows, m.joins[n].first, last)
		}
		top = e.after(b, n, m, after, s, shown)
	}
	return top
}

// headed returns s with a heading. It does not change s, which may be shown elsewhere.
func (e *explainer) headed(s *planStep, heading string) *planStep {
	own := *s
	own.heading = heading
	return &own
}

// after adds the conditions that are checked after an outer join.
func (e *explainer) after(b *block, n int, m *measured, conds []*cond, top *planStep, shown map[*block]bool) *planStep {
	if len(conds) == 0 {
		return top
	}
	s := e.filter(b, conds, shown)
	s.inputs = append([]*planStep{top}, s.inputs...)
	if m != nil {
		s.ran(m.runs, m.afters[n].rows, m.afters[n].first, top.last+m.afters[n].busy)
	}
	return s
}

// access returns the step that reads a source.
func (e *explainer) access(b *block, n int, f *sourceFacts, m *measured) *planStep {
	src := b.sources[n]
	if src.table == nil {
		return e.computed(b, src, f, m)
	}
	p, t := src.path, src.table
	name := src.alias
	var s *planStep
	covering := map[bool]string{true: "Covering index ", false: "Index "}[f.covering]
	index := func(text, kind string) *planStep {
		s := newStep(text, "index").set("index_name", f.key).set("covering", f.covering).set("index_access_type", kind)
		return s.set("key_columns", f.parts)
	}
	compared := func(k keyCond, v []*expr) (list []string) {
		for i, c := range k.cols {
			switch column := t.Columns[c].Name; k.op {
			case opcode.EQ, opcode.NullEQ:
				list = append(list, column+" = "+e.exprText(b, v[i]))
			case opcode.LT, opcode.LE:
				list = append(list, column+map[bool]string{true: " < ", false: " <= "}[k.op == opcode.LT]+e.exprText(b, v[i]))
			default:
				list = append(list, e.exprText(b, v[i])+map[bool]string{true: " < ", false: " <= "}[k.op == opcode.GT]+column)
			}
		}
		return list
	}
	over := func(p *path) string {
		var on []string
		for _, k := range p.eq {
			var each []string
			for _, v := range k.vals[:min(len(k.vals), 3)] {
				each = append(each, "("+strings.Join(compared(k, v), " AND ")+")")
			}
			if text := strings.Join(each, " OR "); len(k.vals) > 3 {
				on = append(on, "("+text+" OR ("+strconv.Itoa(len(k.vals)-3)+" more))")
			} else if len(k.vals) > 1 && len(p.eq)+len(p.limits) > 1 {
				on = append(on, "("+text+")")
			} else {
				on = append(on, text)
			}
		}
		for _, k := range p.limits {
			on = append(on, "("+strings.Join(compared(k, k.vals[0]), " AND ")+")")
		}
		return strings.Join(on, " AND ")
	}
	switch near := e.vector(b); {
	case near != nil && (m == nil || m.runs == 0 || m.nearest):
		s = index("Vector index search on "+name+" using "+near.index.Name, "vector_search")
	case e.closest(b) && (m == nil || m.runs == 0 || m.nearest):
		s = index("Spatial index search on "+name+" using "+b.closest.index.Name+" (nearest to "+e.exprText(b, b.closest.area.other)+")", "spatial_search")
	case near != nil || f.vector || e.closest(b): // the search had too few rows
		s = newStep("Table scan on "+name, "table")
	case p.any != nil:
		var each []string
		for _, q := range p.any {
			each = append(each, indexName(q.index)+" over "+over(q))
		}
		s = index("Index lookups on "+name+" using "+strings.Join(each, " or "), "index_merge")
	case p.area != nil:
		s = index("Spatial index search on "+name+" using "+f.key+" (at "+e.exprText(b, p.area.other)+")", "spatial_search")
	case f.access == "fulltext":
		text := p.search.text
		if against := p.search.against; against != nil {
			text = f.key + " = " + e.exprText(b, against)
		}
		s = index("Full-text index search on "+name+" using "+f.key+" ("+text+")", "full_text_search")
	case f.access == "const" || f.access == "eq_ref" || f.access == "ref":
		var on []string
		for _, k := range p.eq {
			on = append(on, compared(k, k.vals[0])...)
		}
		text := covering + "lookup on "
		if f.access != "ref" {
			text = "Single-row " + strings.ToLower(text)
		}
		s = index(text+name+" using "+f.key+" ("+strings.Join(on, ", ")+")", "index_lookup")
		s.set("lookup_condition", strings.Join(on, ", ")).set("lookup_references", f.refs)
	case f.access == "range":
		text := over(p)
		s = index(covering+"range scan on "+name+" using "+f.key+" over "+text, "index_range_scan").set("ranges", []string{text})
	case f.access == "index":
		s = index(covering+"scan on "+name+" using "+f.key, "index_scan")
	default:
		s = newStep("Table scan on "+name, "table")
	}
	if b.reverse && n == b.order[0] {
		s.text += " (reverse)"
		s.set("reverse", true)
	}
	if b.extreme {
		s.text += " (first row only)"
	}
	s.set("table_name", name).set("schema_name", t.Schema)
	var used []string
	for i, c := range t.Columns {
		if !c.Hidden && (src.used == nil || i < len(src.used) && src.used[i]) {
			used = append(used, c.Name)
		}
	}
	s.set("used_columns", used)
	if f.rows >= 0 {
		s.expect(float64(f.rows), src.cost)
	}
	if f.parallel {
		s.fact("workers", int64(workers()))
	}
	return s
}

// computed returns the steps for a source that is not a table.
func (e *explainer) computed(b *block, src *source, f *sourceFacts, m *measured) *planStep {
	if src.round != nil {
		return newStep("Scan new records on "+src.alias, "scan_new_records").set("table_name", src.alias)
	}
	name := cmp.Or(src.alias, "<subquery>")
	if src.derived != nil && src.alias == "" {
		name = "<subquery" + strconv.Itoa(e.seen[src.derived]) + ">"
	}
	s := newStep("Table scan on "+name, "table").set("table_name", name)
	if f.rows >= 0 {
		s.expect(float64(f.rows), 0)
	}
	if src.derived == nil {
		switch {
		case src.function != "":
			s.text = "Materialize table function"
			s.keys["access_type"] = "materialize_table_function"
		case src.virtual != nil && src.definition == nil && len(b.sources) > 0:
			s.set("schema_name", src.schema)
		}
		return s
	}
	d := src.derived
	what := "Materialize"
	if src.common != "" {
		what = "Materialize CTE " + src.common
	}
	made := newStep(what, "materialize").set("materialized", true)
	if src.common != "" {
		made.set("cte", true)
	}
	if e.names[d] == "" {
		e.names[d] = src.common
	}
	repeated := e.listed[d]
	e.listed[d] = true
	inner := (*planStep)(nil)
	if !repeated {
		inner = e.steps(d)
		// These steps say themselves that they keep their rows.
		if strings.HasPrefix(inner.text, "Materialize recursive") {
			s.inputs = []*planStep{inner}
			return s
		}
		if src.alias == "" {
			for _, skip := range []string{"Table scan on <temporary>", "Temporary table with deduplication"} {
				if inner.text == skip {
					inner = inner.inputs[0]
				}
			}
			made.text += " with deduplication"
			made.set("deduplication", true)
		}
		made.inputs = []*planStep{inner}
	} else {
		made.text += " if needed (query plan printed elsewhere)"
	}
	if src.isLateral {
		var from []string
		for n, o := range b.sources {
			if src.lateral&(1<<n) != 0 {
				from = append(from, cmp.Or(o.alias, "<subquery>"))
			}
		}
		made.text += " (invalidate on row from " + strings.Join(from, "; ") + ")"
	}
	if b.planned != nil && d.planned != nil {
		made.expect(d.estimate, d.cost)
	}
	if o := e.of(d); o != nil && !repeated {
		made.ran(o.runs, o.out, o.took, o.took)
	}
	s.inputs = []*planStep{made}
	return s
}

// tree returns the steps of the whole statement.
func (e *explainer) tree() *planStep {
	switch p := e.plan.(type) {
	case *selectPlan:
		return e.steps(p.block)
	case *updatePlan:
		return e.changing("Update", "update_rows", p.block, func(yield func(int)) {
			var done []int
			for _, a := range p.set {
				if !slices.Contains(done, a.src) {
					done = append(done, a.src)
					yield(a.src)
				}
			}
		})
	case *deletePlan:
		return e.changing("Delete from", "delete_rows", p.block, func(yield func(int)) {
			for _, n := range p.from {
				yield(n)
			}
		})
	case *insertPlan:
		what := "Insert into "
		if p.replace {
			what = "Replace into "
		}
		s := newStep(what+p.table.Name, "insert_values").set("table_name", p.table.Name).set("schema_name", p.table.Schema)
		var used []string
		for _, c := range p.cols {
			if c < len(p.table.Columns) && !p.table.Columns[c].Hidden {
				used = append(used, p.table.Columns[c].Name)
			}
		}
		s.set("used_columns", used)
		if p.from != nil {
			s.inputs = []*planStep{e.steps(p.from)}
			delete(s.keys, "access_type")
		} else {
			s.inputs = []*planStep{newStep("Rows fetched before execution", "rows_fetched_before_execution")}
		}
		return e.wrote(s)
	}
	return newStep("?", "")
}

func (e *explainer) changing(what, access string, b *block, targets func(func(int))) *planStep {
	from := e.steps(b)
	var names []string
	targets(func(n int) { names = append(names, cmp.Or(b.sources[n].alias, "?")+" (buffered)") })
	list := strings.Join(names, ", ")
	s := newStep(what+" "+list, access, from).set("tables", list)
	if from.guessed {
		s.expect(from.rows, from.cost)
	}
	return e.wrote(s)
}

// wrote adds the measured time to a step that changes rows, if it has done so.
func (e *explainer) wrote(s *planStep) *planStep {
	if e.measure == nil {
		return s
	}
	if !e.measure.writes {
		last := int64(0)
		if in := s.inputs[0]; in.measured {
			last = in.last
		}
		return s.ran(1, 0, last, last)
	}
	return s.ran(1, 0, int64(e.took), int64(e.took))
}

// treeText is FORMAT=TREE.
func (e *explainer) treeText() string {
	var b strings.Builder
	var write func(s *planStep, depth int)
	write = func(s *planStep, depth int) {
		indent := strings.Repeat("    ", depth)
		if s.heading != "" {
			b.WriteString(indent + "-> " + s.heading + "\n")
			indent += "    "
			depth++
		}
		b.WriteString(indent + "-> " + s.text)
		if s.guessed && (s.cost > 0 || s.rows > 0) {
			b.WriteString("  (")
			if s.cost > 0 {
				b.WriteString("cost=" + threeDigits(s.cost) + " ")
			}
			b.WriteString("rows=" + threeDigits(s.rows) + ")")
		}
		if s.measured && s.loops == 0 {
			b.WriteString(" (never executed)")
		} else if s.measured {
			per := func(n int64, unit float64) string { return threeDigits(float64(n) / float64(s.loops) / unit) }
			b.WriteString(" (actual time=" + per(s.first, 1e6) + ".." + per(s.last, 1e6) + " rows=" + per(s.seen, 1) + " loops=" + strconv.FormatInt(s.loops, 10) + ")")
		}
		if len(s.facts) > 0 {
			var list []string
			for _, f := range s.facts {
				list = append(list, f.name+"="+strconv.FormatInt(f.value, 10))
			}
			b.WriteString(" (" + strings.Join(list, " ") + ")")
		}
		b.WriteByte('\n')
		for _, in := range s.inputs {
			write(in, depth+1)
		}
		for _, in := range s.nested {
			write(in, depth)
		}
	}
	write(e.tree(), 0)
	if e.measure != nil {
		b.WriteString("Statement: ")
		var list []string
		for _, f := range e.total() {
			list = append(list, f.name+"="+strconv.FormatInt(f.value, 10))
		}
		b.WriteString("time=" + threeDigits(float64(e.took)/1e6) + " " + strings.Join(list, " ") + "\n")
	}
	return b.String()
}

// total is what the statement needed as a whole. attempts counts how often it ran, which is
// more than once after a conflict with another transaction.
func (e *explainer) total() []fact {
	return []fact{{"requests", e.work[0]}, {"rows_read", e.work[1]}, {"bytes_read", e.work[2]}, {"memory", e.measure.peak.Load()}, {"attempts", int64(e.measure.tries)}}
}

// threeDigits writes a number with three digits, as MySQL does.
func threeDigits(f float64) string {
	switch {
	case f <= 0 || math.IsNaN(f):
		return "0"
	case f < 0.001 || f >= 999999.5:
		digits := strconv.FormatFloat(f, 'e', 2, 64)
		mantissa, power, _ := strings.Cut(digits, "e")
		mantissa = strings.TrimRight(strings.TrimRight(mantissa, "0"), ".")
		if n, _ := strconv.Atoi(power); f < 0.001 { // powers of thousand
			shift := ((n % 3) + 3) % 3
			v, _ := strconv.ParseFloat(mantissa, 64)
			return strconv.FormatFloat(v*math.Pow10(shift), 'f', -1, 64) + "e" + strconv.Itoa(n-shift)
		}
		sign := power[:1]
		return mantissa + "e" + sign + strings.TrimLeft(power[1:], "0")
	case f >= 100:
		return strconv.FormatFloat(f, 'f', 0, 64)
	}
	text := strconv.FormatFloat(f, 'g', 3, 64)
	return text
}
