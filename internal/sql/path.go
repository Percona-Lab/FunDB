package sql

import (
	"bytes"
	"math"
	"slices"

	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// path is how the rows of a table are found: through the primary key or an
// index, with conditions that fix its first columns and limit the next one.
type path struct {
	index       *store.Index // nil: primary key
	columns     []int        // key columns, in order
	total       bool         // no two rows agree in all key columns
	eq          []keyCond    // conditions fixing the first eqCols columns, in key order
	eqCols      int
	lists       bool           // some condition in eq has several alternatives
	limits      []keyCond      // <, <=, >, >= on the next column
	exact       bool           // the path implies all conditions on the table
	columnsUsed []bool         // to read, nil for all
	keyOnly     bool           // the index entry holds every column needed
	deps        uint64         // other sources it depends on
	used        map[*cond]bool // conditions it takes into account
	either      *cond          // several ranges of the next column
	search      *search        // the rows are those that it finds, best ones first
	area        *area          // the index is a SPATIAL one, and gives what may be there
	// any has several paths, for the parts of an OR: the rows are those of all of them.
	any []*path
	// among tells that this is one of them, so that it may find the same rows as others.
	among bool
	prune *pruner // which parts of the table to read, nil if it has none
}

func (b *block) pathOn(ix *store.Index, n int, conds []*cond, bound uint64) *path {
	t := b.sources[n].table
	p := &path{index: ix, columns: t.KeyColumns(ix), total: true, prune: b.pruner(n, conds, bound)}
	fixed := len(p.columns) // how many of the columns can be used
	if t.IsPast() {
		if fixed--; ix != nil && t.PresentIndex(ix).Unique {
			fixed = len(ix.Columns) // the current rows have no others there
		}
	}
	if ix != nil && ix.Unique {
		// Only entries with a NULL contain the primary key.
		p.columns = ix.Columns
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
			if at := slices.Index(p.columns, c); at >= fixed {
				return false
			}
			for _, v := range k.vals {
				col := t.Columns[c]
				if col.Type == store.GeometryType && (k.op != opcode.EQ || v[i].kind != store.Bytes && v[i].kind != store.Null) {
					return false
				}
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
			keys := c.keys
			if len(c.nulls) > 0 && ix != nil && !ix.Unique && !t.IsPast() {
				keys = slices.Concat(keys, c.nulls)
			}
			for i := range keys {
				k := &keys[i]
				if k.op != opcode.EQ && k.op != opcode.NullEQ || !usable(*k) || len(k.cols) > len(rest) ||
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
		}
	}
	if p.eqCols < len(p.columns) {
		for _, c := range conds {
			for _, k := range c.keys {
				if k.op != opcode.EQ && k.cols[0] == p.columns[p.eqCols] && usable(k) {
					used[c] = complete(k)
					p.limits = append(p.limits, k)
					p.deps |= k.deps
				}
			}
		}
	}
	if p.eqCols < len(p.columns) && p.limits == nil {
		for _, c := range conds {
			if c.either == nil || c.col != (place{n, p.columns[p.eqCols]}) {
				continue
			}
			ok := true
			for _, part := range c.either {
				for _, k := range part {
					ok = ok && usable(k)
				}
			}
			if ok {
				p.either = c
				break
			}
		}
	}
	p.exact = true
	for _, c := range conds {
		p.exact = p.exact && (used[c] || c.deps&(1<<n) == 0)
	}
	return p
}

// finish decides whether index entries alone will do, once all columns the
// statement uses are known.
func (p *path) finish(src *source, n int, locking bool) {
	if !locking && src.used != nil && !slices.ContainsFunc(src.table.Columns, func(c *store.Column) bool { return c.Generated != "" }) {
		p.columnsUsed = src.used
	}
	for _, q := range p.any {
		q.finish(src, n, locking)
		q.keyOnly = false // the keys of the rows tell which are the same
	}
	if p.index == nil || locking {
		return
	}
	if p.area != nil {
		p.keyOnly = src.areaOnly(p.index)
		return
	}
	p.keyOnly = !src.table.IsPast()
	for c, used := range src.used {
		if used && !p.index.Has(c) {
			p.keyOnly = false
		}
	}
}

type keyUse int

const (
	keyFits  keyUse = iota
	keyNever        // no row can match
	keyFails        // the index cannot express the condition
	keyNear         // the range has all rows that match, and maybe others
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
	case c.Type == store.GeometryType && v.K == store.Bytes && op == opcode.EQ:
		return v, op, keyFits
	case c.Type == store.JSONType, c.Type == store.VectorType, c.Type == store.GeometryType:
		return v, op, keyFails
	case c.Type.IsAddress():
		kind, _, _ := c.Type.AddressKind()
		out, ok := toAddress(kind, v)
		if !ok {
			return v, op, keyFails
		}
		return out, op, keyFits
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
			op, use := ofFloor(op)
			return v.ToDate(), op, use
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
	if v.K == store.Float && c.Type == store.DecimalType && op != opcode.EQ && op != opcode.NullEQ {
		return nearDecimal(c, op, v)
	}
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
	use := keyFits
	if !exact {
		op, use = ofFloor(op)
	}
	if c.Type.IsInteger() {
		d = store.IntValue(d.Int())
	}
	return d, op, use
}

// nearDecimal returns a bound for decimals that are compared with v as floating-point
// numbers. As the conversion rounds, it is a little wider.
func nearDecimal(c *store.Column, op opcode.Op, v store.Value) (store.Value, opcode.Op, keyUse) {
	wide, to := opcode.GE, math.Inf(-1)
	if op == opcode.LT || op == opcode.LE {
		wide, to = opcode.LE, math.Inf(1)
	}
	near := math.Nextafter(math.Nextafter(v.Float(), to), to)
	d, ok := store.FloatValue(near).ToDecimal()
	if !ok {
		return v, op, keyFails
	}
	d, _ = floorDecimal(d, c.Scale) // for a lower bound, too, as it may only be too low
	return d, wide, keyNear
}

// ofFloor returns how to compare with the next smaller value that the column can have
// instead of one that it cannot.
func ofFloor(op opcode.Op) (opcode.Op, keyUse) {
	switch op {
	case opcode.EQ:
		return op, keyNever
	case opcode.LT:
		return opcode.LE, keyFits
	case opcode.GE:
		return opcode.GT, keyFits
	}
	return op, keyFits
}

const maxPrefixes = 20000

// ranges evaluates the path's conditions as if the table had no partitions, see places.
func (p *path) ranges(e *env, t *store.Table) (places, error) {
	if p.area != nil {
		l, err := e.look(p, t, false)
		if err != nil {
			return places{}, err
		}
		return places{ranges: l.ranges, full: true}, nil
	}
	if t.IsPast() { // the current rows and then the past ones
		now, main := *p, t.Main()
		now.index = t.PresentIndex(p.index)
		found, err := now.ranges(e, main)
		if err != nil {
			return places{}, err
		}
		for _, r := range slices.Clone(found.ranges) {
			found.ranges = append(found.ranges, main.PastRange(now.index, r))
		}
		return places{ranges: found.ranges, full: found.full}, nil
	}
	var out []fdb.KeyRange
	var points [][]store.Value
	var full bool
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
					return places{}, err
				}
				v, _, use := toKey(e.session, t.Columns[k.cols[i]], opcode.EQ, v)
				if k.op == opcode.NullEQ && v.IsNull() {
					use = keyFits
				}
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
	bounds := func(limits []keyCond) (lo, hi *store.Bound, never bool, err error) {
		for _, k := range limits {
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
			if use == keyNear {
				full = false
			}
			if op == opcode.EQ { // of an OR
				lo, hi = &store.Bound{Value: v, Inclusive: true}, &store.Bound{Value: v, Inclusive: true}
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
		return lo, hi, false, nil
	}
	if full && p.either != nil {
		merged, err := p.union(t, prefixes, bounds)
		return places{ranges: merged}, err
	}
	var lo, hi *store.Bound
	if full {
		never, err := false, error(nil)
		if lo, hi, never, err = bounds(p.limits); err != nil || never {
			return places{full: true}, err
		}
	}
	if p.index == nil && done == len(p.columns) && len(prefixes) <= 1 {
		return places{points: prefixes, full: full}, nil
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
		prefixes = points
		if out = sorted; p.index != nil || done < len(p.columns) {
			points = nil
		} else {
			out = nil
		}
	}
	return places{ranges: out, points: points, fixed: prefixes, full: full, all: done == 0 && lo == nil && hi == nil}, nil
}

// union returns the ranges of an OR in the order of their keys, without overlaps.
func (p *path) union(t *store.Table, prefixes [][]store.Value, bounds func([]keyCond) (lo, hi *store.Bound, never bool, err error)) (out []fdb.KeyRange, err error) {
	for _, part := range p.either.either {
		lo, hi, never, err := bounds(part)
		if err != nil {
			return nil, err
		}
		if never {
			continue
		}
		for _, prefix := range prefixes {
			if r := t.ScanRange(p.index, prefix, lo, hi); bytes.Compare(r.Begin.FDBKey(), r.End.FDBKey()) < 0 {
				out = append(out, r)
			}
		}
	}
	slices.SortFunc(out, func(a, b fdb.KeyRange) int { return bytes.Compare(a.Begin.FDBKey(), b.Begin.FDBKey()) })
	merged := out[:0]
	for _, r := range out {
		if n := len(merged); n > 0 && bytes.Compare(r.Begin.FDBKey(), merged[n-1].End.FDBKey()) <= 0 {
			if bytes.Compare(r.End.FDBKey(), merged[n-1].End.FDBKey()) > 0 {
				merged[n-1].End = r.End
			}
			continue
		}
		merged = append(merged, r)
	}
	return merged, nil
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
	ahead   bool              // the rows after running[0] are on their way
	rows    []store.Row       // rows already in memory, returned instead
	found   *store.TextResult // where to go on in the result of a search
	at, end int
	// anyOrder is for reading them by primary key, and sieve for picking them out of ranges.
	anyOrder, sieve bool
	hashed          bool // rows are those of a hash table
	covered         bool // all rows fulfil the conditions that the path used
	merge           *merger
	// several are read one after the other, without the rows whose keys have been seen.
	several []*reader
	seen    map[string]bool
	held    int // bytes of seen
	env     *env
}

// merger puts the rows of several readers, each of which has them in the order of the keys,
// in that order.
type merger struct {
	readers []*reader
	heads   []store.Row // the next one of each
	started bool
}

func (m *merger) next(reverse bool) (store.Row, error) {
	advance := func(i int) error {
		row, err := m.readers[i].next()
		if err != nil {
			return err
		}
		if m.heads[i] = row; row == nil {
			m.readers = slices.Delete(m.readers, i, i+1)
			m.heads = slices.Delete(m.heads, i, i+1)
		}
		return nil
	}
	before := func(a, b int) bool {
		c := bytes.Compare(m.readers[a].running[0].Last(), m.readers[b].running[0].Last())
		return c < 0 && !reverse || c > 0 && reverse
	}
	// The readers are a heap, whose first one has the row that comes next.
	down := func(i int) {
		for {
			least := i
			for c := 2*i + 1; c <= 2*i+2 && c < len(m.heads); c++ {
				if before(c, least) {
					least = c
				}
			}
			if least == i {
				return
			}
			m.readers[i], m.readers[least] = m.readers[least], m.readers[i]
			m.heads[i], m.heads[least] = m.heads[least], m.heads[i]
			i = least
		}
	}
	if !m.started {
		m.started, m.heads = true, make([]store.Row, len(m.readers))
		for i := len(m.readers) - 1; i >= 0; i-- {
			if err := advance(i); err != nil {
				return nil, err
			}
		}
		for i := len(m.heads)/2 - 1; i >= 0; i-- {
			down(i)
		}
	} else if len(m.heads) > 0 {
		// The row that was the last result is not needed any more.
		row, err := m.readers[0].next()
		if err != nil {
			return nil, err
		}
		if m.heads[0] = row; row == nil {
			end := len(m.heads) - 1
			m.readers[0], m.heads[0] = m.readers[end], m.heads[end]
			m.readers, m.heads = m.readers[:end], m.heads[:end]
		}
		down(0)
	}
	if len(m.heads) == 0 {
		return nil, nil
	}
	return m.heads[0], nil
}

// remaining returns those of conds that a row from r still has to fulfil.
func (r *reader) remaining(conds []*cond, p *path) []*cond {
	if !r.covered || !slices.ContainsFunc(conds, func(c *cond) bool { return p.used[c] }) {
		return conds
	}
	var out []*cond
	for _, c := range conds {
		if !p.used[c] {
			out = append(out, c)
		}
	}
	return out
}

func (r *reader) start() {
	for r.at < r.end && len(r.running) < r.window && !r.opts.KeysOnly {
		r.running = append(r.running, r.tx.PointAt(r.table, r.foundKey(), r.opts))
	}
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

// inFlight is how many rows are asked for at the same time.
const inFlight = 128

// prefetch has the rows that follow on their way, so that not every one takes a round trip of its
// own. It returns how many there are.
func (r *reader) prefetch() (n int) {
	for _, one := range r.several {
		if n += one.prefetch(); n >= inFlight {
			return n
		}
	}
	if r.index == nil || r.opts.KeysOnly {
		return n
	}
	for _, o := range r.running {
		if n += o.Prefetch(); n >= inFlight {
			break
		}
	}
	return n
}

// foundKey returns the key of the next row that a search has found.
func (r *reader) foundKey() fdb.Key {
	if r.at++; r.anyOrder {
		return r.found.KeyInOrder(r.table, r.at-1)
	}
	return r.found.Key(r.table, r.at-1)
}

func (r *reader) next() (store.Row, error) {
	if r.merge != nil {
		return r.merge.next(r.opts.Reverse)
	}
	if r.several != nil {
		return r.nextOfSeveral()
	}
	if len(r.rows) > 0 {
		row := r.rows[0]
		r.rows = r.rows[1:]
		return row, nil
	}
	if r.opts.KeysOnly && r.found != nil {
		if r.at == r.end {
			return nil, nil
		}
		return r.table.KeyRow(r.foundKey())
	}
	for {
		r.start()
		if len(r.running) == 0 {
			return nil, nil
		}
		if !r.ahead && len(r.running) > 1 {
			r.prefetch()
		}
		r.ahead = true
		if n := r.running[0].Ahead(); n > 0 { // others may need theirs too
			for _, o := range r.running[1:] {
				if n += o.Ahead(); n >= store.ReadApart {
					break
				}
			}
		}
		if row, err := r.running[0].Next(); row != nil || err != nil {
			if row != nil && r.sieve && r.found.Rank(r.table, row) == 0 {
				continue
			}
			return row, err
		}
		r.running, r.ahead = r.running[1:], false
	}
}

func (r *reader) nextOfSeveral() (store.Row, error) {
	for len(r.several) > 0 {
		row, err := r.several[0].next()
		if err != nil {
			return nil, err
		}
		if row == nil {
			r.several = r.several[1:]
			continue
		}
		key := fdb.Text(r.several[0].running[0].Key())
		if r.seen[key] {
			continue
		}
		if len(r.several) > 1 {
			n := len(key) + 32
			if err := r.env.grow(n); err != nil {
				return nil, err
			}
			r.held += n
			r.seen[key] = true
		}
		return row, nil
	}
	r.env.release(r.held)
	r.held, r.seen = 0, nil
	return nil, nil
}

// reader returns the rows of the table in the given places.
func (src *source) reader(by *running, p *path, ranges []fdb.KeyRange, points [][]store.Value, partial, reverse bool) *reader {
	r := &reader{tx: by.tx, table: src.table, index: p.index, ranges: ranges, points: points, window: 128,
		opts: store.ScanOptions{Locking: by.locking, Lock: by.lock, Guard: by.guard, NoWait: by.nowait, Skip: by.skip, Partial: partial, Reverse: reverse, KeysOnly: p.keyOnly}}
	if partial {
		r.window = 8
	}
	if !by.locking {
		r.opts.Columns = p.columnsUsed
	}
	if by.meter != nil {
		r.opts.Tally = &by.meter.reads[slices.Index(by.sources, src)]
	}
	if by.env.outer == nil {
		n := slices.Index(by.sources, src)
		o := (*onceRows)(nil)
		if by.once != nil && n >= 0 {
			o = by.once[n]
		}
		// what the statement reads in several places comes from memory after the first time
		r.opts.Once = (n == by.order[0] || o != nil && o.path == p) && !by.env.readsAgain(src.table) && !p.among
	}
	return r
}

// readsAgain tells whether the statement names a table more than once.
func (x *execution) readsAgain(t *store.Table) bool {
	n := 0
	for _, o := range x.uses {
		if o == t {
			n++
		}
	}
	return n > 1
}

// open starts reading a table. A limit above 0 is how many rows the statement
// needs, which the read obeys if every row in its range qualifies. ordered tells that the
// rows have to come in the order of the path.
func (src *source) open(e *env, by *running, partial, ordered, reverse bool, limit int) (r *reader, full bool, err error) {
	return src.openAlong(src.path, e, by, partial, ordered, reverse, limit)
}

func (src *source) openAlong(p *path, e *env, by *running, partial, ordered, reverse bool, limit int) (r *reader, full bool, err error) {
	if p.any != nil {
		r = &reader{seen: map[string]bool{}, env: by.env}
		for _, q := range p.any {
			one, _, err := src.openAlong(q, e, by, partial, false, false, 0)
			if err != nil {
				return nil, false, err
			}
			r.several = append(r.several, one)
		}
		return r, false, nil
	}
	if p.search != nil {
		found, err := e.execution.search(p.search, e, by.locking)
		if err != nil || found == nil {
			return &reader{}, true, err
		}
		return src.openSearch(by, p, found, nil, partial), true, nil
	}
	if p.area != nil {
		l, err := e.look(p, src.table, by.locking)
		if err != nil {
			return nil, false, err
		}
		r = src.reader(by, p, l.ranges, nil, partial, false)
		r.opts.Near = l.near
		r.start()
		return r, true, nil
	}
	at, err := p.places(e, src.table, ordered, reverse)
	if err != nil {
		return nil, false, err
	}
	if full = at.full; at.groups != nil {
		r = src.reader(by, p, nil, nil, partial, reverse)
		r.covered = full && !by.locking
		r.merge = &merger{}
		for _, ranges := range at.groups {
			one := src.reader(by, p, ranges, nil, partial, reverse)
			if one.opts.All = r.covered; full && p.exact && !by.skip {
				one.opts.Limit = limit
			}
			one.start()
			r.merge.readers = append(r.merge.readers, one)
		}
		return r, full, nil
	}
	ranges := at.ranges
	r = src.reader(by, p, ranges, at.points, partial, reverse)
	r.covered = full && !by.locking // otherwise rows can change until they are locked
	r.opts.All = r.covered
	if full && p.exact && len(ranges) == 1 {
		if r.opts.Limit = limit; limit > 0 && by.skip { // some do not count
			r.opts.Limit, r.opts.Partial = 0, true
		}
	}
	r.start()
	return r, full, nil
}
