package sql

import (
	"bytes"
	"math"
	"slices"

	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/apple/foundationdb/bindings/go/src/fdb"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// path is how the rows of a table are found: through the primary key or an
// index, with conditions that fix its first columns and limit the next one.
type path struct {
	index   *store.Index // nil: primary key
	columns []int        // key columns, in order
	total   bool         // no two rows agree in all key columns
	eq      []keyCond    // conditions fixing the first eqCols columns, in key order
	eqCols  int
	lists   bool      // some condition in eq has several alternatives
	limits  []keyCond // <, <=, >, >= on the next column
	exact   bool      // the path implies all conditions on the table
	keyOnly bool      // the index entry holds every column needed
	deps    uint64    // other sources it depends on
	score   int
	used    map[*cond]bool // conditions it takes into account
}

// bestPath picks the most selective path to source n when the sources in
// bound already have a row. There are no statistics: more fixed columns win.
func (b *block) bestPath(n int, conds []*cond, bound uint64, first bool) *path {
	src := b.sources[n]
	if src.left {
		conds = src.on
	}
	if src.table == nil {
		return &path{score: 3} // often small, so a good start
	}
	best := b.pathOn(nil, n, conds, bound, first)
	for _, ix := range src.table.Indexes {
		if ix.State == store.IndexPublic && !ix.Invisible {
			if p := b.pathOn(ix, n, conds, bound, first); p.score > best.score {
				best = p
			}
		}
	}
	return best
}

func (b *block) pathOn(ix *store.Index, n int, conds []*cond, bound uint64, first bool) *path {
	t := b.sources[n].table
	p := &path{index: ix, columns: t.KeyColumns(ix), total: true}
	unique := ix == nil
	if ix != nil && ix.Unique {
		// Only entries with a NULL contain the primary key.
		p.columns, unique = ix.Columns, true
		p.total = !slices.ContainsFunc(ix.Columns, func(c int) bool { return !t.Columns[c].NotNull })
	}
	// complete tells whether the index holds all of its columns' values that k
	// compares, so that the condition needs no further check.
	complete := func(k keyCond) bool {
		return !slices.ContainsFunc(k.cols, func(c int) bool { return ix.Prefix(slices.Index(p.columns, c)) > 0 })
	}
	usable := func(k keyCond) bool {
		if k.src != n || k.deps&^bound != 0 {
			return false
		}
		for i, c := range k.cols {
			for _, v := range k.vals {
				col := t.Columns[c]
				if col.Type.IsText() && v[i].kind != store.String && v[i].kind != store.Null &&
					!(col.Binary && v[i].kind == store.Bytes) {
					return false // compared as numbers, or text by bytes
				}
				if k.op != opcode.EQ && ix.Prefix(max(slices.Index(p.columns, c), 0)) > 0 && col.Collation != 0 && !col.Collation.ByCode() {
					return false // the first characters do not decide the order
				}
			}
		}
		return true
	}
	used := map[*cond]bool{}
	p.used = used
	for p.eqCols < len(p.columns) {
		rest := p.columns[p.eqCols:]
		var found *keyCond
		var from *cond
		for _, c := range conds {
			for i := range c.keys {
				k := &c.keys[i]
				if k.op != opcode.EQ || !usable(*k) || len(k.cols) > len(rest) ||
					slices.ContainsFunc(k.cols, func(c int) bool { return !slices.Contains(rest[:len(k.cols)], c) }) {
					continue
				}
				if found == nil || len(k.vals) == 1 && len(found.vals) > 1 {
					found, from = k, c
				}
			}
		}
		if found == nil {
			break
		}
		used[from] = complete(*found)
		p.eq = append(p.eq, *found)
		p.eqCols += len(found.cols)
		p.deps |= found.deps
		if len(found.vals) > 1 {
			p.lists = true
			p.score += 8 * len(found.cols)
		} else {
			p.score += 10 * len(found.cols)
		}
	}
	if p.eqCols == len(p.columns) {
		if unique {
			p.score += 1000
		}
	} else {
		for _, c := range conds {
			for _, k := range c.keys {
				if k.op != opcode.EQ && k.cols[0] == p.columns[p.eqCols] && usable(k) {
					if len(p.limits) == 0 {
						p.score += 5
					}
					used[c] = complete(k)
					p.limits = append(p.limits, k)
					p.deps |= k.deps
				}
			}
		}
	}
	p.exact = true
	for _, c := range conds {
		p.exact = p.exact && (used[c] || c.deps&(1<<n) == 0)
	}
	if ix == nil {
		p.score += 2
	}
	if first && !b.grouped && b.orderBy != nil && b.limit != nil {
		if sorted, _ := b.pathOrder(p, n); sorted {
			p.score += 4
		}
	}
	return p
}

// finish decides whether index entries alone will do, once all columns the
// statement uses are known.
func (p *path) finish(src *source, n int, locking bool) {
	if p.index == nil || locking {
		return
	}
	p.keyOnly = true
	for c, used := range src.used {
		if used && (src.table.Columns[c].Type.IsText() || src.table.Columns[c].Generated != "" || !slices.Contains(p.columns, c)) {
			p.keyOnly = false
		}
	}
}

type keyUse int

const (
	keyFits  keyUse = iota
	keyNever        // no row can match
	keyFails        // the index cannot express the condition
)

// toKey converts v for comparison with column c in an index, adjusting op if v
// lies between two values the column can have.
func toKey(s *Session, c *store.Column, op opcode.Op, v store.Value) (store.Value, opcode.Op, keyUse) {
	switch {
	case v.IsNull():
		return v, op, keyNever // no comparison with NULL is true
	case c.Type.IsList():
		if op != opcode.EQ || !v.IsText() && !v.IsInteger() {
			return v, op, keyFails
		}
		if v.IsInteger() {
			return c.Member(v.N), op, keyFits
		}
		if c.Type == store.SetType {
			return v, op, keyFails // 'b,a' is not equal to 'a,b'
		}
		for i, m := range c.Members {
			if store.CompareText(m, v.S, c.Collation) == 0 {
				return c.Member(uint64(i + 1)), op, keyFits
			}
		}
		return v, op, keyFails
	case c.Type == store.JSONType:
		return v, op, keyFails
	case c.Type == store.TimeType:
		if v.IsText() {
			t, exact, ok := store.ParseTime(v.S, 6)
			if !ok || !exact {
				return v, op, keyFails
			}
			v = t
		}
		if v.K != store.Time {
			return v, op, keyFails
		}
		return v, op, keyFits
	case c.Type.IsText():
		if v.K != store.String && !(c.Binary && v.K == store.Bytes) {
			return v, op, keyFails
		}
		if c.Binary {
			v.K = store.Bytes
		} else {
			v = v.Collated(c.Collation)
		}
		return v, op, keyFits
	case c.Type.IsTime():
		if v.IsText() {
			d, ok := store.ParseDatetime(v.S, 6)
			if !ok {
				return v, op, keyFails
			}
			v = d
		}
		if !v.IsTime() {
			return v, op, keyFails
		}
		if c.Type == store.DateType && v.N != v.ToDate().N {
			return v, op, keyFails
		}
		if c.Type == store.TimestampType {
			v = s.utc(v)
		}
		return v, op, keyFits
	case v.IsInteger() && c.Type.IsInteger():
		return v, op, keyFits
	case v.IsTime() || v.K > store.Bytes:
		return v, op, keyFails
	}
	v = toNumber(v)
	if c.Type.IsFloat() {
		return store.FloatValue(v.Float() + 0), op, keyFits
	}
	if v.K == store.Float && (c.Type == store.DecimalType || math.Abs(v.Float()) > 1<<53) {
		return v, op, keyFails
	}
	d, ok := v.ToDecimal()
	if !ok {
		return v, op, keyFails
	}
	d, exact := floorDecimal(d, c.Scale)
	if d.S != "" && c.Type != store.DecimalType { // beyond 64 bits
		return v, op, keyFails
	}
	if !exact {
		switch op {
		case opcode.EQ:
			return v, op, keyNever
		case opcode.LT:
			op = opcode.LE
		case opcode.GE:
			op = opcode.GT
		}
	}
	if c.Type.IsInteger() {
		d = store.IntValue(d.Int())
	}
	return d, op, keyFits
}

const maxPrefixes = 20000

// ranges evaluates the path's conditions. full is false if some could not be
// expressed, in which case the ranges cover more rows than the path promises.
func (p *path) ranges(e *env, t *store.Table) (out []fdb.KeyRange, points [][]store.Value, full bool, err error) {
	prefixes := [][]store.Value{nil}
	full = true
	done := 0
eq:
	for _, k := range p.eq {
		n := len(k.cols)
		var alts [][]store.Value
	alternatives:
		for _, vals := range k.vals {
			alt := make([]store.Value, n)
			for i, x := range vals {
				v, err := x.eval(e)
				if err != nil {
					return nil, nil, false, err
				}
				v, _, use := toKey(e.session, t.Columns[k.cols[i]], opcode.EQ, v)
				switch use {
				case keyNever:
					continue alternatives
				case keyFails:
					full = false
					break eq
				}
				alt[slices.Index(p.columns[done:done+n], k.cols[i])] = v
			}
			alts = append(alts, alt)
		}
		if len(alts)*len(prefixes) > maxPrefixes {
			full = false
			break
		}
		next := make([][]store.Value, 0, len(alts)*len(prefixes))
		for _, prefix := range prefixes {
			for _, alt := range alts {
				next = append(next, append(slices.Clip(prefix), alt...))
			}
		}
		prefixes = next
		done += n
	}
	var lo, hi *store.Bound
	if full {
		for _, k := range p.limits {
			v, err := k.vals[0][0].eval(e)
			if err != nil {
				return nil, nil, false, err
			}
			v, op, use := toKey(e.session, t.Columns[k.cols[0]], k.op, v)
			if use == keyNever {
				return nil, nil, true, nil
			}
			if use == keyFails {
				full = false
				continue
			}
			b := &store.Bound{Value: v, Inclusive: op == opcode.GE || op == opcode.LE}
			at, sign := &lo, 1
			if op == opcode.LT || op == opcode.LE {
				at, sign = &hi, -1
			}
			if *at != nil {
				c, err := compare(v, (*at).Value)
				if err != nil { // the condition itself tells what to do
					full = false
					continue
				}
				if c *= sign; c < 0 || c == 0 && b.Inclusive {
					continue
				}
			}
			*at = b
		}
	}
	if p.index == nil && done == len(p.columns) && len(prefixes) <= 1 {
		return nil, prefixes, full, nil
	}
	for _, prefix := range prefixes {
		out = append(out, t.ScanRange(p.index, prefix, lo, hi))
	}
	if len(out) > 1 {
		order := make([]int, len(out))
		for i := range order {
			order[i] = i
		}
		// Key order, with repeated values in a list read only once.
		less := func(a, b int) int { return bytes.Compare(out[a].Begin.FDBKey(), out[b].Begin.FDBKey()) }
		slices.SortFunc(order, less)
		order = slices.CompactFunc(order, func(a, b int) bool { return less(a, b) == 0 })
		sorted := make([]fdb.KeyRange, len(order))
		points = make([][]store.Value, len(order))
		for i, o := range order {
			sorted[i], points[i] = out[o], prefixes[o]
		}
		if out = sorted; p.index != nil || done < len(p.columns) {
			points = nil
		} else {
			out = nil
		}
	}
	return out, points, full, nil
}

// reader returns the rows of one table from several ranges, a window of which
// is requested in advance.
type reader struct {
	tx      *store.Txn
	table   *store.Table
	index   *store.Index
	opts    store.ScanOptions
	ranges  []fdb.KeyRange
	points  [][]store.Value
	running []*store.Rows
	window  int
	rows    []store.Row // rows already in memory, returned instead
}

func (r *reader) start() {
	for len(r.running) < r.window && len(r.points)+len(r.ranges) > 0 {
		if len(r.points) > 0 {
			r.running = append(r.running, r.tx.Point(r.table, r.points[0], r.opts))
			r.points = r.points[1:]
		} else {
			r.running = append(r.running, r.tx.Scan(r.table, r.index, r.ranges[0], r.opts))
			r.ranges = r.ranges[1:]
		}
	}
}

func (r *reader) next() (store.Row, error) {
	if len(r.rows) > 0 {
		row := r.rows[0]
		r.rows = r.rows[1:]
		return row, nil
	}
	for {
		r.start()
		if len(r.running) == 0 {
			return nil, nil
		}
		if row, err := r.running[0].Next(); row != nil || err != nil {
			return row, err
		}
		r.running = r.running[1:]
	}
}

// open starts reading a table. A limit above 0 is how many rows the statement
// needs, which the read obeys if every row in its range qualifies.
func (src *source) open(e *env, by *running, partial, reverse bool, limit int) (r *reader, full bool, err error) {
	p := src.path
	ranges, points, full, err := p.ranges(e, src.table)
	if err != nil {
		return nil, false, err
	}
	r = &reader{tx: e.tx, table: src.table, index: p.index, ranges: ranges, points: points, window: 128,
		opts: store.ScanOptions{Locking: by.locking, Lock: by.lock, NoWait: by.nowait, Skip: by.skip, Partial: partial, Reverse: reverse, KeysOnly: p.keyOnly}}
	if partial {
		r.window = 8
	}
	if full && p.exact && len(ranges) == 1 {
		if r.opts.Limit = limit; limit > 0 && by.skip { // some do not count
			r.opts.Limit, r.opts.Partial = 0, true
		}
	}
	r.start()
	return r, full, nil
}
