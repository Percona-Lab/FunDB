package sql

import (
	"fmt"
	"math"
	"runtime"
	"runtime/debug"
	"slices"
	"sync"
	"sync/atomic"

	"github.com/pingcap/tidb/pkg/parser/ast"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file runs a block on all processor cores. The rows of its first source,
// or of the first join that gives enough of them, are cut into pieces, which
// workers join, filter and aggregate independently, each reading what it needs.
// All of them read the same version of the data, and hash tables are shared, so
// rows never have to be sent from one worker to another as in databases whose
// nodes own the data. The results are put together in the order of the pieces,
// which makes them the same as those of a single worker.

const (
	// piecesPerCore evens out pieces that take different times.
	piecesPerCore = 4
	// fewestRows is how many rows are worth several pieces, if each of them has
	// to be joined to others.
	fewestRows = 8
)

// ParallelCost is from which estimated cost in microseconds a block uses several
// cores. Tests lower it.
var ParallelCost = 3000.0

// steady reports whether it does not matter in which order, or whether at the
// same time, the expressions in x are evaluated for different rows. It returns
// the deterministic functions in JavaScript among them, for which it does not.
func (s *scope) steady(x ast.Node) (ok bool, scripts []*store.Routine) {
	v := &steadyVisitor{ok: true, scope: s}
	x.Accept(v)
	return v.ok, v.scripts
}

type steadyVisitor struct {
	ok      bool
	scope   *scope
	scripts []*store.Routine
}

func (v *steadyVisitor) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.VariableExpr:
		v.ok = v.ok && x.Value == nil
	case *ast.FuncCallExpr:
		if v.ok && !harmlessCall(x) {
			r := v.scope.scriptOf(x)
			if v.ok = r != nil && r.Deterministic; v.ok {
				v.scripts = append(v.scripts, r)
			}
		}
	}
	return n, !v.ok
}

func (v *steadyVisitor) Leave(n ast.Node) (ast.Node, bool) { return n, v.ok }

// piece is a part of the work of a block.
type piece struct {
	ranges []fdb.KeyRange // of the first source
	// from and to tell which of the rows that a search has found, if there are no ranges.
	from, to int
	// batch has joined rows of the sources before level instead.
	batch [][]store.Row
	level int
}

// workers is how many pieces are under way at once. They wait for FoundationDB
// some of the time, so there are more of them than cores.
func workers() int { return 2 * runtime.GOMAXPROCS(0) }

// split cuts the block's work into pieces. ok is false if it is better done by
// one worker, or has to be.
func (r *running) split() (pieces []piece, ok bool, err error) {
	x, cost := r.env.execution, r.cost
	var found *store.TextResult
	if x.tx != nil && len(r.sources) > 0 && r.sources[r.order[0]].table != nil {
		if first := r.sources[r.order[0]]; first.path != nil && first.path.search != nil {
			if found, err = r.env.search(first.path.search, r.env, r.locking); err != nil {
				return nil, false, err
			}
			if found != nil {
				read, _, _ := r.readSearch(first, first.path, found)
				cost = max(cost, read)
			}
		}
	}
	if !r.parallel || cost < ParallelCost || r.correlated || r.partial || r.reverse || r.locking || r.lock ||
		x.serial || x.trial || x.tx == nil || len(r.sources) == 0 || runtime.GOMAXPROCS(0) < 2 {
		return nil, false, nil
	}
	for _, a := range r.aggs {
		if a.kind == aggJSONObject || a.distinct && (a.kind == aggConcat || a.text) {
			return nil, false, nil
		}
	}
	if x.stream && r.env.outer == nil && r.streams() {
		if pieces, ok, err := r.stream(); ok || err != nil {
			return pieces, ok, err
		}
	}
	if err := x.session.queue(r.wall(cost, scanSpeedup)); err != nil {
		return nil, false, err
	}
	if r.readers, err = x.tx.Readers(workers()); err != nil {
		return nil, false, err
	}
	r.spread = true
	if err := r.prepare(); err != nil {
		return nil, false, err
	}
	most := piecesPerCore * runtime.GOMAXPROCS(0)
	first := r.sources[r.order[0]]
	if found != nil {
		if _, _, sieve := r.readSearch(first, first.path, found); sieve {
			for _, ranges := range r.planner.statistics(first.table).Split(nil, found.Range(first.table), most) {
				pieces = append(pieces, piece{ranges: ranges})
			}
		} else {
			n := min(most, found.Len()/fewestRows)
			for i := range n {
				pieces = append(pieces, piece{from: i * found.Len() / n, to: (i + 1) * found.Len() / n})
			}
		}
		if len(pieces) > 1 {
			r.full = true
			return pieces, true, nil
		}
		pieces = nil
	} else if first.table != nil {
		parts, full, err := r.parts(first, first.path, most)
		if err != nil {
			return nil, false, err
		}
		if len(parts) > 1 {
			r.full = full
			for _, ranges := range parts {
				pieces = append(pieces, piece{ranges: ranges})
			}
			return pieces, true, nil
		}
	}
	// Join sources until there are enough rows to share out.
	batch := [][]store.Row{make([]store.Row, len(r.sources))}
	level := 0
	for ; level < len(r.order) && (level == 0 || len(batch) < fewestRows); level++ {
		var next [][]store.Row
		held := 0
		one := r.fork(nil, 0)
		one.last, one.meter = level, r.meter
		err := one.batches(level, batch, func() error {
			row := one.env.rows[r.order[level]]
			next = append(next, slices.Clone(one.env.rows))
			if held += rowBytes(row); x.stream && held > int(x.session.global.share(16)) {
				return errStop
			}
			return x.keep(row)
		})
		if err == errStop { // too many to have them all, so there are fewer pieces
			if len(batch) < 2 {
				return nil, false, nil
			}
			break
		}
		if err != nil {
			return nil, false, err
		}
		if level == 0 {
			r.full = one.full
		}
		batch = next
	}
	if most = min(most, len(batch)); level == len(r.order) {
		most = min(most, len(batch)/256+1)
	}
	for i := range most {
		pieces = append(pieces, piece{batch: batch[i*len(batch)/most : (i+1)*len(batch)/most], level: level})
	}
	return pieces, true, nil
}

// largestStreamPiece is about how many bytes of the first table a piece reads if the rows
// do not stay in memory. With little memory it is less: rows take about 8 times as much
// there, and those of all workers of all such statements get an eighth of it. The table is
// divided into mostStreamPieces at a time.
const (
	largestStreamPiece = 1 << 20
	mostStreamPieces   = 20_000
)

func (x *execution) streamPiece() int64 {
	size := int64(largestStreamPiece)
	if m := x.session.global.Memory; m > 0 {
		size = min(size, max(m/int64(64*workers())/max(x.session.global.streams.Load(), 1), 1<<16))
	}
	return size
}

// stream cuts the work into many small pieces, so that those under way are a small part of
// the result. Such a query can last for as long as somebody takes its rows, and therefore
// takes no turn of the largest queries.
func (r *running) stream() (pieces []piece, ok bool, err error) {
	first := r.sources[r.order[0]]
	if first.path == nil || first.path.search != nil {
		return nil, false, nil
	}
	at, err := first.path.places(r.env, first.table, r.orderBy != nil, false)
	if err != nil || at.points != nil || at.groups != nil || len(at.ranges) != 1 && (first.path.prune == nil || len(at.ranges) == 0) || r.orderBy != nil && !at.full {
		return nil, false, err
	}
	var ranges []fdb.KeyRange
	if ranges, r.rest, err = r.portion(at.ranges); err != nil || len(ranges) < 2 {
		return nil, false, err
	}
	if r.readers, err = r.env.tx.Readers(workers()); err != nil {
		return nil, false, err
	}
	r.spread = true
	if err := r.prepare(); err != nil {
		return nil, false, err
	}
	r.full = at.full
	for _, one := range ranges {
		pieces = append(pieces, piece{ranges: []fdb.KeyRange{one}})
	}
	return pieces, true, nil
}

// portion cuts the first of ranges into pieces, and more of them if that gives only a few.
func (r *running) portion(ranges []fdb.KeyRange) (out, rest []fdb.KeyRange, err error) {
	for rest = ranges; len(rest) > 0 && len(out) < 2*workers(); {
		some, more, err := r.env.tx.SplitRange(rest[0], r.env.streamPiece(), mostStreamPieces)
		if err != nil {
			return nil, nil, err
		}
		out, rest = append(out, some...), append(more, rest[1:]...)
	}
	return out, rest, nil
}

// goOn returns the pieces of the next part of what stream has begun, nil at the end.
func (r *running) goOn() (pieces []piece, err error) {
	ranges, rest, err := r.portion(r.rest)
	if r.rest = rest; err != nil {
		return nil, err
	}
	for _, one := range ranges {
		pieces = append(pieces, piece{ranges: []fdb.KeyRange{one}})
	}
	return pieces, nil
}

// parts divides what a path reads into at most n parts.
func (r *running) parts(src *source, p *path, n int) (parts [][]fdb.KeyRange, full bool, err error) {
	stats := r.planner.statistics(src.table)
	if stats == nil || p == nil || p.search != nil || p.any != nil {
		return nil, false, nil
	}
	ordered := r.orderBy != nil && r.sorted && src == r.sources[r.order[0]]
	at, err := p.places(r.env, src.table, ordered, false)
	if err != nil || at.points != nil {
		return nil, false, err
	}
	return stats.Split(p.index, at.ranges, n), at.full && at.groups == nil, nil
}

// batches joins the sources from level on to the rows in batch.
func (r *running) batches(level int, batch [][]store.Row, fn func() error) error {
	for part := range slices.Chunk(batch, joinBatch) {
		if level > r.last {
			for _, rows := range part {
				if err := r.check(); err != nil {
					return err
				}
				r.env.rows = rows
				if err := fn(); err != nil {
					return err
				}
			}
			continue
		}
		if err := r.join(level, part, joinBatch, fn); err != nil {
			return err
		}
	}
	return nil
}

// fork returns r for another goroutine, which works on p.
func (r *running) fork(p *piece, reader int) *running {
	c := *r
	c.env = &env{execution: r.env.execution, rows: make([]store.Row, len(r.sources)), outer: r.env.outer}
	c.piece, c.vals, c.meter = p, nil, nil
	if len(r.readers) > 0 {
		c.tx = r.readers[reader%len(r.readers)]
	}
	return &c
}

func (r *running) check() error {
	if r.stopped != nil && r.stopped.Load() {
		return errStop
	}
	return r.env.check()
}

// each runs work for n pieces on all cores and passes the results to merge in
// the order of the pieces. It does not run far ahead of merge. A piece can also hand over
// parts of its result with give, which waits until merge has taken the one before.
func each[T any](x *execution, n int, stopped *atomic.Bool, work func(p share[T]) (T, error), merge func(int, T) error) (err error) {
	type result struct {
		val   T
		err   error
		crash string
		more  bool
	}
	results := make([]chan result, n)
	for i := range results {
		results[i] = make(chan result, 1)
	}
	ahead := 2 * workers()
	if x.stream {
		ahead = workers()
	}
	slots := make(chan struct{}, ahead) // pieces started and not merged
	var next, merging atomic.Int64
	quit := make(chan struct{}) // closed when nobody takes results any more
	var wg sync.WaitGroup
	one := func(w, i int) (res result) {
		defer func() {
			if p := recover(); p != nil {
				res.crash = fmt.Sprintf("%v\n%s", p, debug.Stack())
			}
		}()
		res.val, res.err = work(share[T]{at: i, awaited: func() bool { return int(merging.Load()) == i }, give: func(v T) error {
			r := result{val: v, more: true}
			select {
			case results[i] <- r:
				return nil
			default:
			}
			// Others can have the core. Nobody waits to get one back, as merge may be
			// about to wait for this piece.
			if w > 0 {
				x.session.global.leave()
				defer processors.used.Add(1)
			}
			select {
			case results[i] <- r:
				return nil
			case <-quit:
				return errStop
			}
		}})
		return res
	}
	s := x.session
	s.large.Store(true)
	// Pieces that wait for this work, if it is for a subquery, keep no core busy.
	waiting := x.inPieces.Load()
	done := func() bool { return stopped.Load() || int(next.Load()) >= n }
	for w := range min(n, workers()) {
		wg.Go(func() {
			for {
				if x.stream { // merge can be slow, which is not to keep other queries out
					slots <- struct{}{}
				}
				if w > 0 && !s.enter(waiting, done) {
					if x.stream {
						<-slots
					}
					return
				}
				x.inPieces.Add(1)
				if !x.stream {
					slots <- struct{}{}
				}
				i := int(next.Add(1)) - 1
				more := i < n && !stopped.Load()
				if more {
					select {
					case results[i] <- one(w, i):
					case <-quit:
					}
				} else {
					<-slots
				}
				if x.inPieces.Add(-1); w > 0 {
					s.global.leave()
				}
				if !more {
					return
				}
			}
		})
	}
	crash := ""
	for i := range n {
		merging.Store(int64(i))
		for more := true; more && err == nil && crash == ""; {
			res := <-results[i]
			if more, crash = res.more, res.crash; crash == "" {
				if err = res.err; err == nil {
					err = merge(i, res.val)
				}
			}
		}
		if <-slots; err != nil || crash != "" {
			break
		}
	}
	stopped.Store(true)
	close(quit)
	wg.Wait()
	if crash != "" {
		panic(crash)
	}
	return err
}

// share is what each passes to the work for a piece.
type share[T any] struct {
	at      int
	give    func(T) error
	awaited func() bool // whether merge waits for this piece
}

// rowsAtOnce computes the rows of a block that does not group them.
func (r *running) rowsAtOnce(pieces []piece, out *sink) error {
	r.stopped = &atomic.Bool{}
	ordered := r.orderBy != nil && !(r.sorted && r.full)
	most := math.MaxInt // rows of a piece that can be part of the result
	if ordered && !r.distinct && r.windows == nil {
		most = out.most()
	}
	return each(r.env.execution, len(pieces), r.stopped, func(p share[[]keptRow]) ([]keptRow, error) {
		c := r.fork(&pieces[p.at], p.at)
		c.env.awaited = p.awaited
		defer c.env.passed()
		if c.meter = r.meter.piece(r.block); c.meter != nil {
			defer r.meter.done(c.meter)
		}
		mine := &sink{running: c}
		stream, held := c.env.stream && c.windows == nil, 0
		portion := int(c.env.streamPiece())
		err := c.scan(func() error {
			if c.having != nil {
				if v, err := c.having.eval(c.env); err != nil || v.IsNull() || !truth(v) {
					return err
				}
				if c.meter != nil {
					c.meter.row(&c.meter.having)
				}
			}
			k := keptRow{}
			if !stream {
				k.rows = slices.Clone(c.env.rows)
			}
			if c.windows == nil {
				if k.vals = c.vals; !c.nested || k.vals == nil {
					k.vals = make([]store.Value, len(c.out))
					if err := c.outputs(c.env, k.vals); err != nil {
						return err
					}
				}
				if ordered {
					var err error
					if k.key, err = mine.sortKey(k.vals); err != nil {
						return err
					}
				}
				if c.meter != nil {
					c.meter.lap(&c.meter.end)
				}
				if stream { // the rows of other pieces are gone soon
					mine.kept = append(mine.kept, k)
					if held += rowBytes(k.vals); held < portion {
						return nil
					}
					err := c.env.grow(held)
					if held = 0; err != nil || ordered {
						return err
					}
					rows := mine.kept
					mine.kept = nil
					c.env.passed()
					err = p.give(rows)
					if c.meter != nil { // it has waited for others
						c.meter.last = nanos()
					}
					return err
				}
			}
			return mine.keepFirst(k, most)
		})
		if err == nil && held > 0 {
			err = c.env.grow(held)
		}
		if err != nil || !ordered {
			return mine.kept, err
		}
		mine.sort(most)
		return mine.kept, nil
	}, func(_ int, rows []keptRow) error {
		if r.meter != nil {
			r.meter.waited()
		}
		for i, k := range rows {
			if rows[i] = (keptRow{}); r.env.stream && r.windows == nil {
				r.env.release(rowBytes(k.vals))
			}
			r.env.rows = k.rows
			if r.windows != nil {
				out.waiting = append(out.waiting, windowRow{rows: k.rows})
				continue
			}
			out.vals = k.vals
			if err := out.accept(k.key); err != nil {
				return err
			}
		}
		return nil
	})
}

// groupsAtOnce aggregates each piece and then puts the groups together.
func (r *running) groupsAtOnce(pieces []piece, all *grouping) error {
	r.stopped = &atomic.Bool{}
	return each(r.env.execution, len(pieces), r.stopped, func(p share[*grouping]) (*grouping, error) {
		c := r.fork(&pieces[p.at], p.at)
		c.env.awaited = p.awaited
		defer c.env.passed()
		if c.meter = r.meter.piece(r.block); c.meter != nil {
			defer r.meter.done(c.meter)
		}
		g := newGrouping(c)
		return g, c.scan(g.add)
	}, func(_ int, part *grouping) error {
		if m := r.meter; m != nil {
			m.waited()
			defer func() { m.lap(&m.group) }()
		}
		for _, g := range part.order {
			have := all.only
			if r.group != nil {
				have = all.byKey[string(g.key)]
			}
			if have == nil {
				all.byKey[string(g.key)] = g
				all.order = append(all.order, g)
				continue
			}
			if have.rows == nil {
				have.rows = g.rows
			}
			for i, a := range r.aggs {
				if err := have.totals[i].merge(a, &g.totals[i]); err != nil {
					return err
				}
			}
		}
		return nil
	})
}

// merge adds the rows that o has seen, which come after those of t.
func (t *total) merge(a *aggregate, o *total) (err error) {
	if a.distinct && t.count > 0 {
		for _, key := range o.ordered {
			if _, dup := t.seen[key]; !dup {
				v := o.seen[key]
				t.note(key, v)
				if err := t.take(a, v, nil); err != nil {
					return err
				}
			}
		}
		return nil
	}
	if o.count == 0 {
		return nil
	}
	if t.count == 0 {
		*t = *o
		return nil
	}
	before := t.count
	t.count += o.count
	switch a.kind {
	case aggSum, aggAvg:
		t.sum, err = arithmetic('+', t.sum, o.sum)
	case aggVarPop, aggVarSamp, aggStdPop, aggStdSamp: // Chan, Golub and LeVeque
		n, m := float64(before), float64(o.count)
		d := o.mean - t.mean
		t.mean += d * m / (n + m)
		t.dev += o.dev + d*d*n*m/(n+m)
	case aggBitAnd, aggBitOr, aggBitXor:
		if a.arg.kind == store.Bytes {
			return t.addBytes(a, o.bytes)
		}
		switch a.kind {
		case aggBitAnd:
			t.bits &= o.bits
		case aggBitOr:
			t.bits |= o.bits
		default:
			t.bits ^= o.bits
		}
	case aggConcat:
		t.parts = append(t.parts, o.parts...)
	case aggCollect:
		t.enough = min(t.enough, o.enough)
		return t.gather(o.parts, a.maria)
	case aggJSONArray:
		if t.parts = append(t.parts, o.parts...); a.text {
			break
		}
		t.json = append(t.json.([]any), o.json.([]any)...)
	case aggMin, aggMax:
		op := opcode.LT
		if a.kind == aggMax {
			op = opcode.GT
		}
		c, err := compare(o.best, t.best)
		if err != nil {
			return err
		}
		if holds(op, c) {
			t.best = o.best
		}
	}
	return err
}

// tallied notes what a worker has read, for EXPLAIN ANALYZE.
func (o *onceRows) tallied(t store.Tally) {
	o.mu.Lock()
	defer o.mu.Unlock()
	o.took.Requests += t.Requests
	o.took.Rows += t.Rows
	o.took.Read += t.Read
}

// load reads the rows of a source that is read a single time and, for a hash
// join, indexes them.
func (o *onceRows) load(r *running, src *source) error {
	o.loading.Do(func() {
		if r.env.measure == nil {
			o.err = o.fill(r, src)
			return
		}
		begin, lookups := nanos(), int64(0)
		if o.later {
			lookups = o.probes.Load()
		}
		o.err = o.fill(r, src)
		r.env.measure.whole(r.block, slices.Index(r.sources, src), o.read.Load(), o.kept.Load(), lookups, nanos()-begin, o.took)
	})
	return o.err
}

// expect tells that n rows are about to be looked up, all at the same time. If reading the whole
// source costs no more than that and what was spent before, this is what happens from then on,
// unless the join is nearly done. The planner did not expect so many rows, or the statement may end
// early. So a wrong estimate costs about twice the time.
//
// If it did expect them, and plans to read everything, it is enough that the other shares of the work
// together would need so many lookups if each had as many rows as this one.
func (o *onceRows) expect(src *source, n, shares int) {
	if o.whole.Load() {
		return
	}
	cost := float64(n) * src.each
	if n < inFlight { // otherwise the next ones are on their way before these have arrived
		cost += costTrip
	}
	if src.lookup != nil && (n == joinBatch || float64(n*shares)*src.each > src.setup) || float64(o.spent.Add(int64(cost))) > src.setup && o.left(src, n)*src.each > src.setup {
		o.whole.Store(true)
	} else {
		o.probes.Add(int64(n))
	}
}

// left guesses how many lookups there are still to come if the next are n: what is left of those that
// the planner expects. If there are more than that, then twice the excess, so a few rows more do
// not count as a wrong estimate.
func (o *onceRows) left(src *source, n int) float64 {
	seen := float64(o.probes.Load())
	return max(src.before-seen, 2*(seen+float64(n)-src.before))
}

type hashedRow struct {
	key string
	row store.Row
}

func (o *onceRows) fill(r *running, src *source) (err error) {
	at := slices.Index(r.sources, src)
	if len(src.hash) > 0 {
		o.byKey = map[string][]store.Row{}
	}
	// Rows that fail the source's own conditions cannot match.
	var own []*cond
	for _, c := range src.matching() {
		if c.deps == 1<<at && c.early {
			own = append(own, c)
		}
	}
	prepare := func(e *env, row store.Row) (h hashedRow, ok bool, err error) {
		e.rows[at] = row
		if ok, err = allHold(own, e); !ok || len(src.hash) == 0 {
			return hashedRow{row: row}, ok, err
		}
		var room [64]byte
		key := room[:0]
		for _, h := range src.hash {
			v, err := h.inner.eval(e)
			if err != nil || v.IsNull() {
				return hashedRow{}, false, err
			}
			key = appendHashKey(key, v)
		}
		return hashedRow{string(key), row}, true, nil
	}
	put := func(h hashedRow) {
		if o.byKey != nil {
			o.byKey[h.key] = append(o.byKey[h.key], h.row)
		} else {
			o.rows = append(o.rows, h.row)
		}
	}
	read := func(rd *reader, r *running, to func(hashedRow)) error {
		e := &env{execution: r.env.execution, rows: make([]store.Row, len(r.sources)), outer: r.env.outer}
		seen, kept := int64(0), int64(0)
		defer func() {
			if r.env.measure != nil {
				o.read.Add(seen)
				o.kept.Add(kept)
			}
		}()
		for {
			row, err := rd.next()
			if row == nil || err != nil {
				return err
			}
			if err := r.check(); err != nil {
				return err
			}
			seen++
			h, ok, err := prepare(e, row)
			if err != nil {
				return err
			}
			if ok {
				kept++
				to(h)
				if err := r.env.keep(row); err != nil {
					return err
				}
			}
		}
	}
	if o.later {
		if r.spread {
			if o.parts, _, err = r.parts(src, o.path, piecesPerCore*workers()); err != nil {
				return err
			}
		}
		if o.path.any != nil || o.path.search != nil {
			if o.reader, _, err = src.openAlong(o.path, r.env, r, false, false, false, 0); err != nil {
				return err
			}
		} else if len(o.parts) < 2 {
			at, err := o.path.places(r.env, src.table, false, false)
			if err != nil {
				return err
			}
			if o.path.area != nil {
				o.reader, err = src.readPiece(r, o.path, at.ranges)
				if err != nil {
					return err
				}
			} else {
				o.reader = src.reader(r, o.path, at.ranges, at.points, false, false)
			}
		}
	}
	if len(o.parts) > 1 {
		return each(r.env.execution, len(o.parts), &atomic.Bool{}, func(p share[[]hashedRow]) (list []hashedRow, err error) {
			c := r.fork(nil, p.at)
			c.env.awaited = p.awaited
			defer c.env.passed()
			if r.env.measure != nil {
				c.meter = newMeter(r.block)
				defer func() { o.tallied(c.meter.reads[at]) }()
			}
			rd, err := src.readPiece(c, o.path, o.parts[p.at])
			if err == nil {
				err = read(rd, c, func(h hashedRow) { list = append(list, h) })
			}
			return list, err
		}, func(_ int, list []hashedRow) error {
			for _, h := range list {
				put(h)
			}
			return nil
		})
	}
	rd := o.reader
	if src.table == nil {
		rows, err := r.derive(src)
		if err != nil {
			return err
		}
		rd = &reader{rows: rows}
	}
	o.reader = nil
	return read(rd, r, put)
}
