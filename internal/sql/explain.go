package sql

import (
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// explainer lists the steps of a plan the way MySQL's EXPLAIN does.
type explainer struct {
	stats func(*store.Table) int64 // the number of rows
	rows  []store.Row
	next  int // number of the last query block
	todo  []func()
	seen  map[*block]int
}

func (s *Session) explain(x *ast.ExplainStmt, binary bool) (*mysql.Result, error) {
	switch format := strings.ToLower(x.Format); {
	case x.Analyze:
		return nil, unsupported("EXPLAIN ANALYZE")
	case format != "" && format != "row" && format != "traditional":
		return nil, unsupported("EXPLAIN FORMAT=" + strings.ToUpper(format))
	}
	tx, c, err := s.snapshot()
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	pl := &planner{session: s, catalog: s.temps.View(c), access: s.accessIn(c), schema: s.schema, names: s.names}
	p, err := pl.plan(x.Stmt)
	if err != nil {
		return nil, err
	}
	if slices.ContainsFunc(pl.uses, func(t *store.Table) bool { return t.View != nil }) { // the plan tells what is in it
		for _, t := range pl.uses {
			g := pl.access.guard(t.Schema, t.Name, t)
			if g != nil && (!g.some(store.Select) || t.View != nil && g.all&store.ShowView == 0) {
				return nil, mysql.NewError(1345, "EXPLAIN/SHOW can not be issued; lacking privileges for underlying table")
			}
		}
	}
	known := map[*store.Table]int64{}
	e := &explainer{seen: map[*block]int{}, stats: func(t *store.Table) int64 {
		n, have := known[t]
		if !have {
			if !t.Temporary {
				n, _, _, _ = tx.Stats(t)
			}
			known[t] = max(n, 1)
		}
		return known[t]
	}}
	change := func(b *block, what string) {
		at := len(e.rows)
		e.block(b, "SIMPLE")
		for i := at; i < len(e.rows); i++ {
			if t := e.rows[i][1].S; !s.maria() && (t == "SIMPLE" || t == "PRIMARY") {
				e.rows[i][1] = store.StringValue(what)
			}
		}
		e.rest()
	}
	switch p := p.(type) {
	case *selectPlan:
		e.block(p.block, "SIMPLE")
	case *updatePlan:
		change(p.block, "UPDATE")
	case *deletePlan:
		change(p.block, "DELETE")
	case *insertPlan:
		what := "INSERT"
		if p.replace {
			what = "REPLACE"
		}
		e.rows = append(e.rows, listed(1, what, p.table.Name, nil, "ALL", nil, nil, nil, nil, nil, nil, nil))
		if p.from != nil {
			e.block(p.from, "SIMPLE")
		}
	}
	e.rest()
	names := "id# select_type table partitions type possible_keys key key_len ref rows# filtered Extra"
	if s.maria() {
		names = "id# select_type table type possible_keys key key_len ref rows# Extra"
		for i, r := range e.rows {
			if r[11].IsNull() {
				r[11] = store.StringValue("")
			}
			e.rows[i] = append(append(r[:3:3], r[4:10]...), r[11])
		}
	}
	return s.list(fixed(names, e.rows), &ast.ShowStmt{}, tx, binary)
}

func (e *explainer) rest() {
	for len(e.todo) > 0 {
		next := e.todo[0]
		e.todo = e.todo[1:]
		next()
	}
}

// parts returns the queries that b combines, if it is a UNION or the like.
func (b *block) parts() []member {
	if len(b.sources) == 1 {
		return b.sources[0].parts
	}
	return nil
}

// block lists b and leaves the queries inside for later. It returns the number
// of the block.
func (e *explainer) block(b *block, kind string) int {
	if parts := b.parts(); parts != nil {
		first := 0
		var ids []string
		for i, m := range parts {
			what := kind
			switch {
			case i == 0 && kind == "SIMPLE":
				what = "PRIMARY"
			case i > 0 && strings.HasPrefix(kind, "DEPENDENT"):
				what = "DEPENDENT UNION"
			case i > 0:
				what = "UNION"
			}
			n := e.block(m.block, what)
			if ids = append(ids, itoa(n)); i == 0 {
				first = n
			}
		}
		word := "union"
		switch parts[len(parts)-1].op {
		case ast.Except, ast.ExceptAll:
			word = "except"
		case ast.Intersect, ast.IntersectAll:
			word = "intersect"
		}
		if b.orderBy != nil || b.limit != nil || slices.ContainsFunc(parts[1:], func(m member) bool { return m.op != ast.UnionAll }) {
			extra := "Using temporary"
			if b.orderBy != nil {
				extra += "; Using filesort"
			}
			e.rows = append(e.rows, listed(nil, strings.ToUpper(word)+" RESULT", "<"+word+strings.Join(ids, ",")+">", nil, "ALL", nil, nil, nil, nil, nil, nil, extra))
		}
		return first
	}
	e.next++
	id := e.next
	if kind == "SIMPLE" && (len(b.subs) > 0 || slices.ContainsFunc(b.sources, func(s *source) bool { return s.derived != nil })) {
		kind = "PRIMARY"
	}
	if len(b.order) == 0 {
		e.rows = append(e.rows, listed(id, kind, nil, nil, nil, nil, nil, nil, nil, nil, nil, "No tables used"))
	}
	if b.counted {
		e.rows = append(e.rows, listed(id, kind, nil, nil, nil, nil, nil, nil, nil, nil, nil, "Select tables optimized away"))
		return id
	}
	for i, n := range b.order {
		e.source(b, id, kind, i, n)
	}
	for _, sub := range b.subs {
		what := "SUBQUERY"
		if sub.correlated {
			what = "DEPENDENT SUBQUERY"
		}
		e.todo = append(e.todo, func() { e.block(sub, what) })
	}
	return id
}

func (e *explainer) source(b *block, id int, kind string, at, n int) {
	src := b.sources[n]
	var extra []string
	note := func(on bool, text string) {
		if on {
			extra = append(extra, text)
		}
	}
	join := ""
	if src.once && at > 0 {
		if join = "Using join buffer (hash join)"; src.hash == nil {
			join = "Using join buffer"
		}
	}
	temporary := at == 0 && (b.grouped && b.group != nil || b.distinct || b.windows != nil)
	sorted := at == 0 && b.orderBy != nil && !b.sorted
	if src.table == nil {
		name := src.alias
		var rows any
		if src.function != "" {
			rows = 2 // as MySQL guesses
			note(true, "Table function: "+src.function)
			temporary = true
		}
		if d := src.derived; d != nil {
			number, known := e.seen[d]
			if !known {
				number = e.next + 1 // of a block still to come; corrected below
			}
			if n := d.expected(); n > 0 {
				rows = int64(math.Ceil(n))
			}
			row := len(e.rows)
			name = "<derived" + itoa(number) + ">"
			if !known {
				what := "DERIVED"
				if d.correlated {
					what = "DEPENDENT DERIVED"
				}
				e.todo = append(e.todo, func() {
					if _, known := e.seen[d]; !known {
						e.seen[d] = e.block(d, what)
					}
					e.rows[row][2] = store.StringValue("<derived" + itoa(e.seen[d]) + ">")
				})
			}
		}
		note(len(src.where)+len(src.on) > 0, "Using where")
		note(temporary, "Using temporary")
		note(sorted, "Using filesort")
		note(join != "", join)
		e.rows = append(e.rows, listed(id, kind, name, nil, "ALL", nil, nil, nil, nil, rows, "100.00", orNull(strings.Join(extra, "; "))))
		return
	}
	p := src.path
	t := src.table
	conds := slices.Concat(src.on, src.where)
	bound := uint64(0)
	for _, m := range b.order[:at] {
		bound |= 1 << m
	}
	var possible []string
	for _, ix := range append([]*store.Index{nil}, t.Indexes...) {
		if ix != nil && (ix.State != store.IndexPublic || ix.Invisible) || ix == nil && t.Columns[t.PrimaryKey[0]].Hidden {
			continue
		}
		if q := b.pathOn(ix, n, conds, bound); q.eqCols > 0 || len(q.limits) > 0 {
			possible = append(possible, indexName(ix))
		}
	}
	if b.closest != nil {
		possible = append(possible, indexName(b.closest.index))
	}
	if b.planned != nil {
		for _, q := range b.planned.areaPaths(nil, n, append(slices.Clone(b.planned.conds), src.on...), bound) {
			if name := indexName(q.index); !slices.Contains(possible, name) {
				possible = append(possible, name)
			}
		}
	}
	total := e.stats(t)
	rows := total
	if p.search != nil {
		possible = append(possible, indexName(p.index))
		sorted = sorted && !b.ordersBySearch(p)
	}
	nearest, byVector := b.nearestExpected()
	if b.nearest != nil {
		possible = append(possible, indexName(b.nearest.index))
	}
	access, usesKey := "ALL", p.eqCols > 0 || len(p.limits) > 0 || p.index != nil || at == 0 && b.orderBy != nil && b.sorted || b.extreme
	whole := p.eqCols == len(p.columns) && (p.index == nil || p.index.Unique)
	switch {
	case p.area != nil:
		access = "range"
	case p.search != nil:
		access, rows = "fulltext", max(1, int64(math.Round(p.search.rows)))
	case whole && !p.lists && p.deps == 0:
		access, rows = "const", 1
	case whole && !p.lists:
		access, rows = "eq_ref", 1
	case p.lists || len(p.limits) > 0:
		if access = "range"; whole && len(p.eq) == 1 {
			rows = min(rows, int64(len(p.eq[0].vals)))
		} else {
			rows = max(1, rows/int64(math.Pow(10, float64(p.eqCols)))/3)
		}
	case p.eqCols > 0:
		access, rows = "ref", max(1, rows/int64(math.Pow(10, float64(p.eqCols))))
	case usesKey:
		access = "index"
	}
	var key, keyLen, ref any
	if usesKey && !(p.index == nil && t.Columns[t.PrimaryKey[0]].Hidden) {
		key = indexName(p.index)
		cols := p.eqCols
		if len(p.limits) > 0 {
			cols++
		}
		if access == "index" {
			cols = len(p.columns)
			if p.index != nil {
				cols = len(p.index.Columns)
			}
		}
		size := 0
		for i, c := range p.columns[:min(cols, len(p.columns))] {
			size += keyBytes(t.Columns[c], p.index.Prefix(i))
		}
		keyLen = itoa(size)
		if p.area != nil {
			keyLen = "34"
		} else if access == "fulltext" {
			keyLen, ref = "0", "const"
		}
		if access == "const" || access == "eq_ref" || access == "ref" {
			var refs []string
			for _, k := range p.eq {
				for i := range k.cols {
					v := k.vals[0][i]
					switch {
					case v.src >= 0 && v.src < len(b.sources) && v.deps != 0 && b.sources[v.src].cols[v.col].name != "":
						from := b.sources[v.src]
						refs = append(refs, strings.TrimPrefix(from.schema+"."+from.alias+"."+from.cols[v.col].name, "."))
					case v.deps != 0:
						refs = append(refs, "func")
					default:
						refs = append(refs, "const")
					}
				}
			}
			ref = strings.Join(refs, ",")
		}
	} else if access == "index" {
		access = "ALL"
	}
	if byVector {
		access, key, keyLen, ref, rows = "index", indexName(b.nearest.index), itoa(4*t.Columns[b.nearest.col].Length), nil, int64(nearest)
		note(true, "Using vector index")
		sorted = false
	}
	near, around := b.closestExpected()
	if around {
		access, key, keyLen, ref = "range", indexName(b.closest.index), "34", nil
		note(true, "Using spatial index")
		sorted = false
	}
	filtered, where := 100.0, false
	for _, c := range conds {
		if p.used[c] || access == "const" && !p.exact && c.deps&^(1<<n) == 0 && len(c.keys) > 0 && p.used[c] {
			continue
		}
		where = true
		switch {
		case slices.ContainsFunc(c.keys, func(k keyCond) bool { return k.src == n && k.op == opcode.EQ }):
			filtered /= 10
		case len(c.keys) > 0:
			filtered /= 3
		}
	}
	if len(p.limits) > 0 || p.lists {
		where = true
	}
	if known := b.planned; known != nil && known.statsOf(n) != nil && !src.left { // what the planner went by
		if access == "ref" || access == "range" {
			read, _ := known.reads(n, p)
			rows = min(total, max(1, int64(math.Round(read))))
		}
		filtered = 100 * known.share(n, func(c *cond) bool { return !p.used[c] })
		if p.area != nil {
			filtered = min(100, filtered/known.shareOf(p.area))
		}
		if around {
			rows = min(total, int64(float64(near)/b.closest.share))
		}
	}
	note(where, "Using where")
	note(p.keyOnly, "Using index")
	note(temporary, "Using temporary")
	note(sorted, "Using filesort")
	note(join != "", join)
	note(at == 0 && b.parallel && b.cost >= ParallelCost && !b.correlated && !b.reverse && !b.locking, "Using parallel workers")
	var candidates any
	if possible != nil {
		candidates = strings.Join(possible, ",")
	}
	e.rows = append(e.rows, listed(id, kind, src.alias, nil, access, candidates, key, keyLen, ref, rows,
		strconv.FormatFloat(max(filtered, 0.01), 'f', 2, 64), orNull(strings.Join(extra, "; "))))
}

func orNull(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func indexName(ix *store.Index) string {
	if ix == nil {
		return "PRIMARY"
	}
	return ix.Name
}

// keyBytes is how long MySQL says that a column is in an index.
func keyBytes(c *store.Column, prefix int) int {
	n := 0
	switch c.Type {
	case store.TinyInt, store.YearType:
		n = 1
	case store.SmallInt:
		n = 2
	case store.MediumInt, store.DateType:
		n = 3
	case store.IntType, store.FloatType:
		n = 4
	case store.BigInt, store.DoubleType:
		n = 8
	case store.DatetimeType:
		n = 5 + (c.Scale+1)/2
	case store.TimestampType:
		n = 4 + (c.Scale+1)/2
	case store.TimeType:
		n = 3 + (c.Scale+1)/2
	case store.DecimalType:
		part := func(digits int) int { return digits/9*4 + (digits%9+1)/2 }
		n = part(c.Length-c.Scale) + part(c.Scale)
	case store.EnumType:
		if n = 1; len(c.Members) > 255 {
			n = 2
		}
	case store.SetType:
		if n = (len(c.Members) + 7) / 8; n > 4 {
			n = 8
		}
	case store.BitType:
		n = (c.Length + 7) / 8
	default:
		n = c.Length
		if prefix > 0 {
			n = prefix
		}
		if n *= charSize(c); c.Type != store.Char || prefix > 0 {
			n += 2
		}
	}
	if !c.NotNull {
		n++
	}
	return n
}
