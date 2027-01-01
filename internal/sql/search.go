package sql

import (
	"slices"
	"sync"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about MATCH ... AGAINST. A search runs once for a statement and gives
// all rows that it finds with their relevance. WHERE can read just these rows, the most
// relevant ones first; elsewhere the expression looks its row up among them.

// search is a MATCH ... AGAINST of a block. Equal ones share it.
type search struct {
	src     int
	table   *store.Table
	index   *store.Index
	against *expr
	boolean bool
	expand  bool
	text    string // of the expression
	rows    float64
	known   bool // rows is an estimate
}

// searched is the result of a search in one execution.
type searched struct {
	sync.Once
	found *store.TextResult
	err   error
}

func (s *scope) match(x *ast.MatchAgainst) (*expr, error) {
	src := -1
	var cols []int
	for _, n := range x.ColumnNames {
		var used [][]bool
		for _, src := range s.block.sources {
			used = append(used, slices.Clone(src.used))
		}
		e, err := s.column(n)
		if err != nil {
			return nil, err
		}
		for i, src := range s.block.sources { // nobody reads the text itself
			copy(src.used, used[i])
		}
		if e.src < 0 || src >= 0 && e.src != src {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "MATCH")
		}
		if src = e.src; !slices.Contains(cols, e.col) {
			cols = append(cols, e.col)
		}
	}
	against, err := s.compile(x.Against)
	if err != nil {
		return nil, err
	}
	if against.deps != 0 {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "AGAINST")
	}
	t := s.block.sources[src].table
	if t == nil {
		return nil, mysql.NewDefaultError(mysql.ER_FT_MATCHING_KEY_NOT_FOUND)
	}
	if t.IsPast() {
		return nil, unsupported("MATCH with FOR SYSTEM_TIME")
	}
	var index *store.Index
	old := false
	for _, ix := range t.FullText {
		if ix.Vector != nil || ix.Spatial != nil || len(ix.Columns) != len(cols) || slices.ContainsFunc(ix.Columns, func(c int) bool { return !slices.Contains(cols, c) }) {
			continue
		}
		if ix.Text == nil {
			old = true
		} else if ix.State == store.IndexPublic && !ix.Invisible {
			index = ix
		}
	}
	if index == nil && old {
		return nil, mysql.NewError(mysql.ER_FT_MATCHING_KEY_NOT_FOUND, "The FULLTEXT index is from a version of FunDB that could not search. Build it with ALTER TABLE "+quoteName(t.Name)+" FORCE")
	}
	if index == nil {
		return nil, mysql.NewDefaultError(mysql.ER_FT_MATCHING_KEY_NOT_FOUND)
	}
	for _, c := range t.PrimaryKey { // to find a row in the result
		s.block.sources[src].used[c] = true
	}
	f := &search{src: src, table: t, index: index, against: against, boolean: x.Modifier.IsBooleanMode(), expand: x.Modifier.WithQueryExpansion(), text: s.canonical(x)}
	same := func(o *search) bool {
		return o.src == src && o.index == index && o.text == f.text && f.text != "" && against.known != nil
	}
	if i := slices.IndexFunc(s.block.searches, same); i >= 0 {
		f = s.block.searches[i]
	} else {
		s.block.searches = append(s.block.searches, f)
	}
	return &expr{typ: typ{kind: store.Float, notNull: true}, src: -1, deps: 1 << src, search: f, eval: func(e *env) (store.Value, error) {
		row := e.rows[src]
		if row == nil {
			return store.FloatValue(0), nil
		}
		found, err := e.execution.search(f, e, false)
		if err != nil || found == nil {
			return store.FloatValue(0), err
		}
		return store.FloatValue(found.Rank(t, row)), nil
	}}, nil
}

// query returns the parsed search string, nil if that is NULL.
func (f *search) query(e *env) (*store.TextQuery, error) {
	v, err := f.against.eval(e)
	if err != nil || v.IsNull() {
		return nil, err
	}
	q, err := f.table.ParseText(f.index, v.String(), f.boolean)
	if err != nil {
		return nil, mysql.NewError(mysql.ER_PARSE_ERROR, err.Error())
	}
	return q, nil
}

// search runs f, or returns what it has found before.
func (x *execution) search(f *search, e *env, locking bool) (*store.TextResult, error) {
	if x == nil || x.trial || x.tx == nil {
		return nil, errUnknown
	}
	x.mu.Lock()
	s := x.searches[f]
	if s == nil {
		if x.searches == nil {
			x.searches = map[*search]*searched{}
		}
		s = &searched{}
		x.searches[f] = s
	}
	x.mu.Unlock()
	s.Do(func() {
		q, err := f.query(e)
		if q == nil || err != nil {
			s.err = err
			return
		}
		s.found, s.err = x.tx.SearchText(f.table, q, f.expand, locking, x.grow)
	})
	return s.found, s.err
}

// search runs all searches of a block before anything else, as they would else run in the
// middle of parallel work.
func (r *running) search() error {
	for _, f := range r.searches {
		if _, err := r.env.search(f, r.env, r.locking); err != nil {
			return err
		}
	}
	return nil
}

// searching notes that a condition is true only for what a search finds.
func (c *cond) searching(op opcode.Op, l, r *expr) {
	if l.search == nil || r.known == nil || !r.known.IsInteger() && r.known.K != store.Decimal && r.known.K != store.Float {
		return
	}
	if v := r.known.Float(); op == opcode.GT && v >= 0 || op == opcode.GE && v > 0 {
		c.search = l.search
	}
}

// guessSearch is the part of the rows that a search finds if there is nothing to tell.
const guessSearch = 0.01

// estimateSearches finds out how many rows the searches in conditions find.
func (e *estimator) estimateSearches() {
	for _, list := range append([][]*cond{e.conds}, onOf(e.sources)...) {
		for _, c := range list {
			if c.search == nil {
				continue
			}
			f := c.search
			all := e.rows(f.src)
			// It matters only if there is another way.
			if !f.known && e.planner != nil && !e.planner.blind && e.planner.session.db != nil && (len(e.sources) > 1 || len(list) > 1 || e.orderBy != nil) {
				f.known, f.rows = true, all*guessSearch
				x := e.planner.session.execution(nil, e.planner.args)
				if q, err := f.query(&env{execution: x}); err == nil && q == nil {
					f.rows = 0
				} else if err == nil {
					if n, err := e.planner.session.db.EstimateText(f.table, q); err == nil {
						f.rows = min(n, all)
					}
				}
			}
			if !f.known {
				f.rows = all * guessSearch
			}
			c.share = max(f.rows/all, 1e-9)
		}
	}
}

func onOf(sources []*source) (out [][]*cond) {
	for _, src := range sources {
		if src.left {
			out = append(out, src.on)
		}
	}
	return out
}

// pathOf returns the way to read just the rows that the search in c finds.
func (b *block) pathOf(c *cond, conds []*cond) *path {
	f := c.search
	p := &path{index: f.index, search: f, columns: f.table.PrimaryKey, used: map[*cond]bool{c: c.expr.search != nil}}
	p.exact = true
	for _, o := range conds {
		p.exact = p.exact && (p.used[o] || o.deps&(1<<f.src) == 0)
	}
	return p
}

// readSearch decides how to read the rows that a search has found, which is known by now,
// and what that costs. With anyOrder it need not be that of their relevance. With sieve
// there are so many that it is faster to read the whole table and pick them out.
func (r *running) readSearch(src *source, p *path, found *store.TextResult) (cost float64, anyOrder, sieve bool) {
	rows := float64(found.Len())
	stats := r.planner.statistics(src.table)
	if p.keyOnly || stats == nil {
		if cost = rows * costEntry; !p.keyOnly {
			cost = rows * costPoint
		}
		return cost, r.grouped || !r.sorted, false
	}
	width := costRow + costByte*stats.RowBytes
	cost = rows * (costPoint + width)
	// Without ORDER BY, they come by relevance, as in MySQL.
	anyOrder = r.grouped || !r.sorted
	if r.locking || r.partial || !anyOrder {
		return cost, anyOrder, false
	}
	if all := stats.Rows * width; r.wall(all, scanSpeedup) < r.wall(cost, lookupSpeedup) {
		return all, true, true
	}
	return cost, true, false
}

// openSearch reads the rows that a search has found, or those of a piece.
func (src *source) openSearch(by *running, p *path, found *store.TextResult, of *piece, partial bool) *reader {
	_, anyOrder, sieve := by.readSearch(src, p, found)
	r := src.reader(by, p, nil, nil, partial, false)
	r.found, r.end, r.covered, r.anyOrder = found, found.Len(), true, anyOrder
	if of != nil {
		r.at, r.end = of.from, of.to
	}
	if sieve {
		r.sieve, r.index, r.at = true, nil, r.end
		if r.ranges = found.Range(src.table); of != nil {
			r.ranges = of.ranges
		}
	}
	r.start()
	return r
}

// ordersBySearch reports whether ORDER BY asks for the order in which p finds the rows.
func (b *block) ordersBySearch(p *path) bool {
	return len(b.orderBy) == 0 || len(b.orderBy) == 1 && b.orderBy[0].desc && b.orderBy[0].search == p.search
}
