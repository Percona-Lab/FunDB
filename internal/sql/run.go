package sql

import (
	"bytes"
	"errors"
	"fmt"
	"math"
	"runtime/debug"
	"slices"
	"sync"
	"sync/atomic"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// errStop ends a read early without being an error.
var errStop = errors.New("stop")

// running is one execution of a block.
type running struct {
	*block
	env     *env
	locking bool
	partial bool   // the reader may stop early
	limit   int    // rows needed from the first source if all of them qualify, or 0
	want    uint64 // rows of the result that LIMIT leaves
	reverse bool
	once    []*onceRows   // per source
	full    bool          // the first source's path was followed completely
	vals    []store.Value // select list of the current row, if already computed
	last    int           // the level of the join that gives the result
	// For work on several cores, see split:
	spread  bool // hash tables are filled by several workers
	shares  int  // pieces that the work was cut into, 0: none
	readers []*store.Txn
	rest    []fdb.KeyRange // of the first source, for later pieces
	tx      *store.Txn     // where this worker reads
	piece   *piece         // what it works on
	meter   *meter         // for EXPLAIN ANALYZE, else nil
	stopped *atomic.Bool
}

// onceRows are the rows of a source that is read a single time.
type onceRows struct {
	path   *path
	reader *reader
	// later tells that rows are looked up one by one first, until whole does. probes counts
	// those rows, and spent has the microseconds that they cost.
	later   bool
	whole   atomic.Bool
	probes  atomic.Int64
	spent   atomic.Int64
	parts   [][]fdb.KeyRange // instead, for several workers
	loading sync.Once
	err     error
	rows    []store.Row
	byKey   map[string][]store.Row
	// For EXPLAIN ANALYZE: the rows read and those of them that are here, and what the
	// workers have read.
	read, kept atomic.Int64
	mu         sync.Mutex
	took       store.Tally
}

func rowCount(e *expr, env *env, dflt uint64) (uint64, error) {
	if e == nil {
		return dflt, nil
	}
	v, err := e.eval(env)
	if err != nil {
		return 0, err
	}
	if !v.IsInteger() || v.K == store.Int && v.Int() < 0 {
		return 0, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "LIMIT")
	}
	return v.N, nil
}

func (c *cond) holds(e *env) (bool, error) {
	v, err := c.eval(e)
	return err == nil && !v.IsNull() && truth(v), err
}

func allHold(conds []*cond, e *env) (bool, error) {
	for _, c := range conds {
		if ok, err := c.holds(e); !ok {
			return false, err
		}
	}
	return true, nil
}

// run executes the block and passes each result row to emit, which may keep
// neither the env nor the values. outer is the enclosing block's env.
func (b *block) run(x *execution, outer *env, emit func(*env, []store.Value) error) error {
	if x.trial {
		return errUnknown // no time for that while planning
	}
	r := &running{block: b, locking: b.locking || x.locking, tx: x.tx, last: len(b.order) - 1,
		env: &env{execution: x, rows: make([]store.Row, len(b.sources)), outer: outer}}
	if x.measure != nil {
		r.meter = newMeter(b)
		emit = r.meter.passing(emit)
		defer func() { x.measure.add(b, r.meter) }()
	}
	limit, err := rowCount(b.limit, r.env, math.MaxUint64)
	if err != nil {
		return err
	}
	offset, err := rowCount(b.offset, r.env, 0)
	if err != nil || limit == 0 && !b.calc {
		return err
	}
	r.want = limit
	if offset < 1<<20 && limit < 1<<20 {
		r.want += offset
	}
	r.reverse = b.reverse && (b.sorted || b.extreme)
	if !b.calc && !b.grouped && b.windows == nil && b.sorted && !b.distinct && b.limit != nil && limit < 1<<20 && offset < 1<<20 {
		r.partial = true
		if len(b.sources) == 1 && b.having == nil && len(b.late) == 0 && !b.numbers {
			r.limit = int(limit + offset)
		}
	}
	if b.extreme {
		r.partial, r.limit = true, 1
	}
	out := &sink{running: r, limit: limit, offset: offset, emit: emit, vals: make([]store.Value, len(b.out))}
	possible, err := allHold(b.always, r.env)
	if err != nil {
		return err
	}
	if err := r.search(); err != nil {
		return err
	}
	if r.meter != nil && len(b.order) > 0 {
		r.meter.lap(&r.meter.scans[b.order[0]])
		r.meter.scans[b.order[0]].loops++
	}
	if b.grouped {
		err = r.groups(possible, out)
	} else if rows, found, e := r.nearestOrClosest(limit + offset); possible && (found || e != nil) {
		if r.meter != nil {
			r.meter.found(rows)
		}
		if err = e; err == nil {
			err = r.near(rows, out.add)
		}
	} else if possible {
		var pieces []piece
		var several bool
		if pieces, several, err = r.split(); err == nil && several {
			for err == nil && len(pieces) > 0 {
				r.shares = len(pieces)
				if err = r.rowsAtOnce(pieces, out); r.meter != nil {
					r.meter.shared(len(pieces))
				}
				if err == nil {
					pieces, err = r.goOn()
				}
			}
		} else if err == nil {
			err = r.scan(out.add)
		}
	}
	if err == nil {
		err = out.finish()
	}
	if err == errStop {
		err = nil
	}
	if outer == nil { // subqueries may set it too, but the statement itself ends last
		x.mu.Lock()
		x.found = out.found
		x.mu.Unlock()
	}
	return err
}

// scan calls fn for every row that qualifies, which it leaves in r.env.rows.
func (r *running) scan(fn func() error) error {
	if r.numbers {
		return r.numbering(fn)
	}
	return r.scanned(fn)
}

func (r *running) scanned(fn func() error) error {
	if len(r.late) == 0 && !r.nested {
		return r.joined(fn)
	}
	size := 512
	if r.partial || r.piece != nil {
		size = 32
	}
	var window [][]store.Row
	err := r.joined(func() error {
		if err := r.check(); err != nil {
			return err
		}
		if window = append(window, slices.Clone(r.env.rows)); len(window) < size {
			return nil
		}
		full := window
		window = nil
		return r.evaluate(full, fn)
	})
	if err != nil {
		return err
	}
	return r.evaluate(window, fn)
}

// evaluate runs the subqueries that depend on the row for many rows at a time,
// as each of them waits for reads. It then calls fn for the rows in order.
func (r *running) evaluate(window [][]store.Row, fn func() error) error {
	results := r.evaluated(window, r.late, r.nested)
	if r.meter != nil {
		r.meter.lap(&r.meter.late)
	}
	for i, res := range results {
		if res.err != nil {
			return res.err
		}
		if res.ok {
			if r.meter != nil {
				r.meter.row(&r.meter.late)
			}
			r.env.rows, r.vals = window[i], res.vals
			if err := fn(); err != nil {
				return err
			}
		}
	}
	return nil
}

// sift returns the rows of a batch, joined up to source n, that fulfil the conditions with
// subqueries that are checked there.
func (r *running) sift(n int, batch [][]store.Row) ([][]store.Row, error) {
	m := r.meter
	kept := batch[:0:0]
	for i, res := range r.evaluated(batch, r.sources[n].nested, false) {
		if res.err != nil {
			return nil, res.err
		}
		if res.ok {
			kept = append(kept, batch[i])
		}
	}
	if m != nil {
		m.lap(&m.afters[n])
		for range kept {
			m.passed(&m.afters[n])
		}
	}
	return kept, nil
}

type evaluation struct {
	ok   bool
	vals []store.Value
	err  error
}

// evaluated checks conditions for all rows of window and, if asked to, computes the select
// list.
func (r *running) evaluated(window [][]store.Row, conds []*cond, outputs bool) []evaluation {
	size := 128
	if r.piece != nil { // there are others
		size = 16
	}
	results := make([]evaluation, len(window))
	one := func(i int) (res evaluation) {
		e := &env{execution: r.env.execution, rows: window[i], outer: r.env.outer}
		if res.ok, res.err = allHold(conds, e); res.ok && outputs {
			res.vals = make([]store.Value, len(r.out))
			res.err = r.outputs(e, res.vals)
		}
		return res
	}
	if r.env.serial {
		for i := range window {
			if results[i] = one(i); results[i].err != nil {
				break
			}
		}
	}
	var next atomic.Int64
	var wg sync.WaitGroup
	var crash atomic.Value
	for range min(len(window), size) {
		if r.env.serial {
			break
		}
		wg.Go(func() {
			defer func() {
				if p := recover(); p != nil {
					crash.Store(fmt.Sprintf("%v\n%s", p, debug.Stack()))
				}
			}()
			for i := int(next.Add(1)) - 1; i < len(window); i = int(next.Add(1)) - 1 {
				results[i] = one(i)
			}
		})
	}
	wg.Wait()
	if p := crash.Load(); p != nil {
		panic(p)
	}
	return results
}

func (b *block) outputs(e *env, vals []store.Value) error {
	for i, o := range b.out {
		if o.skippable && !b.distinct && b.isUnread(i) {
			vals[i] = store.Value{}
			continue
		}
		v, err := o.eval(e)
		if err != nil {
			return err
		}
		vals[i] = o.coerce(v)
	}
	return nil
}

// isUnread tells that no enclosing block uses column i of the result.
func (b *block) isUnread(i int) bool {
	return b.unread || len(b.readers) > 0 && !slices.ContainsFunc(b.readers, func(src *source) bool { return src.used[i] })
}

// joined calls fn for every joined row, which it leaves in r.env.rows.
func (r *running) joined(fn func() error) error {
	r.full = true
	if len(r.sources) == 0 {
		return fn()
	}
	if r.piece != nil && r.piece.batch != nil {
		return r.batches(r.piece.level, r.piece.batch, fn)
	}
	if r.once == nil {
		if err := r.prepare(); err != nil {
			return err
		}
	}
	if len(r.sources) == 1 {
		return r.single(fn)
	}
	size := joinBatch
	if r.partial {
		size = int(min(max(r.want, 4), inFlight))
	}
	return r.join(0, [][]store.Row{r.env.rows}, size, fn)
}

// prepare requests the rows of sources that are read a single time.
func (r *running) prepare() error {
	r.once = make([]*onceRows, len(r.sources))
	for _, n := range r.order[1:] {
		src := r.sources[n]
		if !src.once {
			if src.whole != nil && !r.locking {
				r.once[n] = &onceRows{path: src.whole, later: true}
			}
			continue
		}
		o := &onceRows{path: src.path, later: src.lookup != nil && !r.locking}
		if r.once[n] = o; o.later {
			continue
		}
		if src.table == nil {
			continue
		}
		var err error
		if r.spread {
			if o.parts, _, err = r.parts(src, src.path, piecesPerCore*workers()); err != nil {
				return err
			}
			if len(o.parts) > 1 {
				continue
			}
		}
		if o.reader, _, err = src.open(r.env, r, false, false, false, 0); err != nil {
			return err
		}
	}
	return nil
}

// single reads a block with one source.
func (r *running) single(fn func() error) error {
	rd, err := r.open(0, 0)
	if err != nil {
		return err
	}
	where := rd.remaining(r.sources[0].where, r.sources[0].path)
	m := r.meter
	for {
		row, err := rd.next()
		if row == nil || err != nil {
			if m != nil {
				m.lap(&m.scans[0])
			}
			return err
		}
		if m != nil {
			m.row(&m.scans[0])
		}
		if err := r.check(); err != nil {
			return err
		}
		r.env.rows[0] = row
		ok, err := allHold(where, r.env)
		if err != nil {
			return err
		}
		if m != nil {
			m.lap(&m.filters[0])
		}
		if ok {
			if m != nil {
				m.passed(&m.filters[0])
			}
			if err := fn(); err != nil {
				return err
			}
		}
	}
}

// lookups is the path for the rows that join a single one.
func (src *source) lookups() *path {
	if src.lookup != nil {
		return src.lookup
	}
	return src.path
}

// open starts reading source n for the current row of the sources before it.
func (r *running) open(level, n int) (*reader, error) {
	src := r.sources[n]
	if once := r.once[n]; once != nil && (!once.later || once.whole.Load()) {
		return once.match(r, src)
	}
	if level == 0 && r.piece != nil && src.table != nil && src.path.search != nil {
		found, err := r.env.search(src.path.search, r.env, r.locking)
		return src.openSearch(r, src.path, found, r.piece, false), err
	}
	if level == 0 && r.piece != nil {
		return src.readPiece(r, src.path, r.piece.ranges)
	}
	if src.table == nil {
		rows, err := r.derive(src)
		return &reader{rows: rows}, err
	}
	if level > 0 {
		rd, _, err := src.openAlong(src.lookups(), r.env, r, r.partial, false, false, 0)
		return rd, err
	}
	rd, full, err := src.open(r.env, r, r.partial, r.extreme || r.orderBy != nil && r.sorted, r.reverse, r.limit)
	r.full = full
	return rd, err
}

// derive computes a derived table.
func (r *running) derive(src *source) (rows []store.Row, err error) {
	outer := r.env.outer
	if src.isLateral {
		outer = &env{execution: r.env.execution, rows: slices.Clone(r.env.rows), outer: outer}
	}
	switch {
	case src.round != nil:
		return r.env.lastRound(src.round), nil
	case src.virtual != nil:
		if src.some != nil {
			if wanted := r.tablesWanted(src); wanted != nil {
				return src.some(r.env.execution, src.used, wanted)
			}
		}
		return src.virtual(r.env.execution, src.used)
	case src.compute != nil:
		return src.compute(r.env.execution, outer)
	case src.shared:
		o := r.env.once(src.derived)
		o.Do(func() {
			o.err = src.derived.run(r.env.execution, nil, func(_ *env, vals []store.Value) error {
				o.rows = append(o.rows, slices.Clone(vals))
				return r.env.keep(vals)
			})
		})
		for _, row := range o.rows {
			rows = append(rows, row)
		}
		return rows, o.err
	}
	err = src.derived.run(r.env.execution, outer, func(_ *env, vals []store.Value) error {
		rows = append(rows, slices.Clone(vals))
		return r.env.keep(vals)
	})
	return rows, err
}

// tablesWanted tells from conditions such as TABLE_SCHEMA = 'a' which tables a source in
// information_schema is asked about, nil: all. The conditions are still to be checked.
func (r *running) tablesWanted(src *source) func(*store.Table) bool {
	n := slices.Index(r.sources, src)
	names := map[string][]string{} // by column
	for _, c := range src.where {
		for _, k := range c.keys {
			if k.src != n || k.op != opcode.EQ || len(k.cols) != 1 || k.deps != 0 {
				continue
			}
			column := src.cols[k.cols[0]].name
			if _, known := names[column]; known || column != "TABLE_SCHEMA" && column != "TABLE_NAME" {
				continue
			}
			list := []string{}
			for _, v := range k.vals {
				one, err := v[0].eval(r.env)
				if err != nil || one.K != store.String {
					list = nil
					break
				}
				list = append(list, one.S)
			}
			if list != nil {
				names[column] = list
			}
		}
	}
	if len(names) == 0 {
		return nil
	}
	in := func(name, column string) bool {
		list, known := names[column]
		return !known || slices.ContainsFunc(list, func(one string) bool { return store.CompareText(one, name, store.IgnoreCasePad) == 0 })
	}
	return func(t *store.Table) bool { return in(t.Schema, "TABLE_SCHEMA") && in(t.Name, "TABLE_NAME") }
}

// match returns those rows of a source read once that can join the current
// row of the sources before it.
func (o *onceRows) match(r *running, src *source) (*reader, error) {
	if err := o.load(r, src); err != nil {
		return nil, err
	}
	if r.meter != nil {
		r.meter.lap(&r.meter.builds[slices.Index(r.sources, src)])
	}
	if o.byKey == nil {
		return &reader{rows: o.rows, hashed: true}, nil
	}
	var key []byte
	for _, h := range src.hash {
		v, err := h.outer.eval(r.env)
		if err != nil || v.IsNull() {
			return &reader{hashed: true}, err
		}
		key = appendHashKey(key, v)
	}
	return &reader{rows: o.byKey[string(key)], hashed: true}, nil
}

// appendHashKey encodes equal numbers equally, whatever their exact type.
func appendHashKey(b []byte, v store.Value) []byte {
	if v.IsInteger() {
		v, _ = v.ToDecimal()
	}
	return appendWeight(b, v, false)
}

const (
	joinBatch  = 512     // rows joined together
	mostJoined = 1 << 20 // bytes of their last parts, about
)

// join extends each partial row in batch by the source at the given level.
// It works on batches so that the reads for many rows are under way at once.
func (r *running) join(level int, batch [][]store.Row, size int, fn func() error) error {
	if level > 0 && len(r.sources[r.order[level-1]].nested) > 0 {
		var err error
		if batch, err = r.sift(r.order[level-1], batch); err != nil || len(batch) == 0 {
			return err
		}
	}
	n := r.order[level]
	src := r.sources[n]
	last := level == r.last
	m := r.meter
	readers := make([]*reader, len(batch))
	path := src.lookups()
	if once := r.once[n]; once != nil && once.later {
		once.expect(src, len(batch), max(r.shares, 1))
	}
	// open has more readers on their way as soon as half of the others are done, so that requests
	// go on while rows are looked at.
	opened := 0
	open := func(i int) error {
		if opened == len(batch) || opened-i > inFlight/2 {
			return nil
		}
		for ; opened < min(i+inFlight, len(batch)); opened++ {
			r.env.rows = batch[opened]
			var err error
			if readers[opened], err = r.open(level, n); err != nil {
				return err
			}
		}
		return nil
	}
	if err := open(0); err != nil {
		return err
	}
	var next [][]store.Row
	held := 0
	push := func(rows []store.Row) error {
		if last {
			return fn()
		}
		next = append(next, slices.Clone(rows))
		if held += rowBytes(rows[n]); len(next) < size && held < mostJoined {
			return nil
		}
		full := next
		next, held = nil, 0
		size = min(size*4, joinBatch)
		return r.join(level+1, full, size, fn)
	}
	if m != nil {
		m.lap(m.reading(n, readers[0]))
	}
	matching := src.matching()
	conds, covered := matching, false
	flying, asked := 0, 0
	var ahead [inFlight]int
	for i, rows := range batch {
		if err := open(i); err != nil {
			return err
		}
		for ; asked < opened && (asked <= i || flying < inFlight); asked++ {
			if len(batch) > 1 {
				n := readers[asked].prefetch()
				ahead[asked%len(ahead)] = n
				flying += n
			}
		}
		flying -= ahead[i%len(ahead)]
		if readers[i].covered != covered {
			covered = readers[i].covered
			matching = readers[i].remaining(conds, path)
		}
		matched := false
		var reading *step
		begin, first := int64(0), true
		if m != nil {
			m.lap(&m.joins[n])
			if reading, begin = m.reading(n, readers[i]), m.last; level > 0 && !readers[i].hashed {
				reading.loops++
			}
		}
		for {
			row, err := readers[i].next()
			if err != nil {
				return err
			}
			if row == nil {
				if m != nil {
					m.lap(reading)
				}
				break
			}
			if m != nil && level == 0 {
				m.row(reading)
			} else if m != nil && !readers[i].hashed {
				first = m.looked(reading, begin, first)
			}
			if err := r.check(); err != nil {
				return err
			}
			rows[n] = row
			r.env.rows = rows
			ok, err := allHold(matching, r.env)
			if err != nil {
				return err
			}
			if m != nil && !readers[i].hashed {
				if m.lap(&m.filters[n]); ok {
					m.passed(&m.filters[n])
				}
			}
			if !ok {
				continue
			}
			matched = true
			if m != nil {
				m.row(&m.joins[n])
			}
			if src.left {
				if ok, err = allHold(src.where, r.env); err != nil {
					return err
				}
				if m != nil && ok && src.nested == nil {
					m.row(&m.afters[n])
				}
			}
			if ok {
				if err := push(rows); err != nil {
					return err
				}
			}
		}
		if src.left && !matched {
			rows[n], r.env.rows = nil, rows
			if m != nil {
				m.row(&m.joins[n])
			}
			ok, err := allHold(src.where, r.env)
			if err != nil {
				return err
			}
			if m != nil && ok && src.nested == nil {
				m.row(&m.afters[n])
			}
			if ok {
				if err := push(rows); err != nil {
					return err
				}
			}
		}
		readers[i] = nil
	}
	if len(next) > 0 {
		return r.join(level+1, next, size, fn)
	}
	return nil
}

// sink applies HAVING, DISTINCT, ORDER BY and LIMIT.
type sink struct {
	*running
	limit, offset uint64
	found         uint64 // rows passed on or, with calc, all
	emit          func(*env, []store.Value) error
	vals          []store.Value
	seen          map[string]struct{}
	scratch       []byte
	kept          []keptRow
	keptSize      int
	space         store.Space[store.Value] // for kept
	joinedSpace   store.Space[store.Row]
	waiting       []windowRow // for window functions
}

type keptRow struct {
	key  []byte
	rows []store.Row
	vals []store.Value
}

func (k *keptRow) size() int {
	n := rowBytes(k.vals) + len(k.key) + 64
	for _, row := range k.rows {
		n += rowBytes(row)
	}
	return n
}

// most returns how many of the kept rows can be part of the result.
func (s *sink) most() int {
	if s.calc || s.limit >= 1<<20 || s.offset >= 1<<20 {
		return math.MaxInt
	}
	return int(s.limit + s.offset)
}

// keepFirst keeps a row. If only the first ones in ORDER BY's order are needed, it forgets
// the others from time to time.
func (s *sink) keepFirst(k keptRow, most int) error {
	n := k.size()
	s.keptSize += n
	if s.kept = append(s.kept, k); most < math.MaxInt/2 && len(s.kept) >= 2*most && (len(s.kept) >= 2*most+1000 || s.keptSize > smallNeed) {
		before := s.keptSize
		s.sort(most)
		s.keptSize = 0
		for i := range s.kept {
			s.keptSize += s.kept[i].size()
		}
		s.env.release(before - s.keptSize)
	}
	return s.env.grow(n)
}

// sort puts the kept rows in order, and forgets those after so many.
func (s *sink) sort(most int) {
	slices.SortStableFunc(s.kept, func(a, b keptRow) int { return bytes.Compare(a.key, b.key) })
	n := min(len(s.kept), most)
	clear(s.kept[n:])
	s.kept = s.kept[:n]
}

func (s *sink) add() error {
	if s.having != nil {
		v, err := s.having.eval(s.env)
		if s.meter != nil {
			s.meter.lap(&s.meter.having)
		}
		if err != nil || v.IsNull() || !truth(v) {
			return err
		}
		if s.meter != nil {
			s.meter.row(&s.meter.having)
		}
	}
	if s.windows != nil {
		s.waiting = append(s.waiting, windowRow{rows: slices.Clone(s.env.rows), aggs: slices.Clone(s.env.aggs), level: s.env.level})
		return s.env.keepJoined(s.env.rows)
	}
	return s.output()
}

// output computes the select list.
func (s *sink) output() error {
	if s.nested && s.running.vals != nil {
		s.vals = s.running.vals
	} else if err := s.outputs(s.env, s.vals); err != nil {
		return err
	}
	return s.accept(nil)
}

// sortKey returns the current row's place in ORDER BY's order.
func (s *sink) sortKey(vals []store.Value) (key []byte, err error) {
	for _, k := range s.orderBy {
		v, err := k.eval(s.env)
		if err != nil {
			return nil, err
		}
		key = appendWeight(key, k.coerce(v), k.desc)
	}
	return key, nil
}

// accept takes a row whose select list is in s.vals. key is its sort key, if
// that is known already.
func (s *sink) accept(key []byte) error {
	if s.distinct {
		if s.seen == nil {
			s.seen = map[string]struct{}{}
		}
		s.scratch = s.scratch[:0]
		for _, v := range s.vals {
			s.scratch = appendWeight(s.scratch, v, false)
		}
		_, dup := s.seen[string(s.scratch)]
		if s.meter != nil {
			s.meter.lap(&s.meter.distinct)
		}
		if dup {
			return nil
		}
		if s.meter != nil {
			s.meter.row(&s.meter.distinct)
		}
		s.seen[string(s.scratch)] = struct{}{}
		if err := s.env.grow(len(s.scratch) + 32); err != nil {
			return err
		}
	}
	// The path to the rows was planned to give ORDER BY's order, but cannot
	// do so if an index condition turned out not to fit the index.
	if s.orderBy != nil && !(s.sorted && s.full) {
		if key == nil {
			var err error
			if key, err = s.sortKey(s.vals); err != nil {
				return err
			}
		}
		err := s.keepFirst(keptRow{key, s.joinedSpace.Clone(s.env.rows), s.space.Clone(s.vals)}, s.most())
		if s.meter != nil {
			s.meter.lap(&s.meter.order)
		}
		return err
	}
	return s.pass()
}

func (s *sink) pass() error {
	if s.calc {
		if s.found++; s.found > s.offset && s.limit > 0 {
			s.limit--
			return s.emit(s.env, s.vals)
		}
		return nil
	}
	if s.offset > 0 {
		s.offset--
		return nil
	}
	s.found++
	if err := s.emit(s.env, s.vals); err != nil {
		return err
	}
	if s.limit--; s.limit == 0 {
		return errStop
	}
	return nil
}

func (s *sink) finish() error {
	if s.waiting != nil {
		if err := s.windowed(); err != nil {
			return err
		}
		if s.meter != nil {
			s.meter.lap(&s.meter.windows)
			s.meter.windows.rows, s.meter.windows.at = int64(len(s.waiting)), s.meter.last
		}
		for _, w := range s.waiting {
			s.env.rows, s.env.aggs, s.env.level, s.env.wins = w.rows, w.aggs, w.level, w.wins
			if err := s.output(); err != nil {
				return err
			}
		}
	}
	s.sort(math.MaxInt)
	if m := s.meter; m != nil && len(s.kept) > 0 {
		m.lap(&m.order)
		m.order.rows, m.order.at = int64(len(s.kept)), m.last
	}
	for _, k := range s.kept {
		s.env.rows, s.vals = k.rows, k.vals
		if err := s.pass(); err != nil {
			return err
		}
	}
	return nil
}

type group struct {
	rows   []store.Row // its first row, for columns that are the same in all
	totals []total
	level  int // see env.level
	key    []byte
}

// grouping collects groups in the order of their first rows.
type grouping struct {
	*running
	order   []*group
	byKey   map[string]*group
	only    *group // without GROUP BY
	scratch []byte
}

func newGrouping(r *running) *grouping {
	g := &grouping{running: r, byKey: map[string]*group{}}
	if r.group == nil {
		g.only = g.start(nil, nil)
	}
	return g
}

func (gs *grouping) start(rows []store.Row, key []byte) *group {
	g := &group{rows: rows, totals: make([]total, len(gs.aggs)), key: key}
	gs.order = append(gs.order, g)
	return g
}

// add adds the current row to its group.
func (gs *grouping) add() error {
	r := gs.running
	if r.rollup {
		return r.rollGroups(gs.byKey, &gs.order)
	}
	g := gs.only
	if g == nil {
		key := gs.scratch[:0]
		for _, x := range r.group {
			v, err := x.eval(r.env)
			if err != nil {
				return err
			}
			key = appendWeight(key, x.coerce(v), false)
		}
		gs.scratch = key
		if g = gs.byKey[string(key)]; g == nil {
			g = gs.start(slices.Clone(r.env.rows), slices.Clone(key))
			gs.byKey[string(key)] = g
			if err := r.env.keepJoined(g.rows); err != nil {
				return err
			}
		}
	} else if g.rows == nil {
		g.rows = slices.Clone(r.env.rows)
	}
	for i, a := range r.aggs {
		if err := g.totals[i].add(a, r.env); err != nil {
			return err
		}
	}
	if r.meter != nil {
		r.meter.lap(&r.meter.group)
	}
	return nil
}

// groups scans, aggregates and passes one row per group on.
func (r *running) groups(possible bool, out *sink) error {
	all := newGrouping(r)
	if possible {
		done, err := r.count(all)
		if err != nil {
			return err
		}
		if possible = !done; done && r.meter != nil {
			r.meter.counts = true
		}
	}
	if possible {
		pieces, several, err := r.split()
		if err == nil && several {
			r.shares = len(pieces)
			if err = r.groupsAtOnce(pieces, all); r.meter != nil {
				r.meter.shared(len(pieces))
			}
		} else if err == nil {
			err = r.scan(all.add)
		}
		if err != nil {
			return err
		}
	}
	order := all.order
	if r.rollup && len(order) == 0 && r.env.execution.session.compat != store.MySQL80 {
		order = append(order, &group{totals: make([]total, len(r.aggs)), level: 1}) // the sum of nothing
	}
	if r.rollup {
		slices.SortStableFunc(order, func(a, b *group) int { return bytes.Compare(a.key, b.key) })
	}
	r.env.aggs = make([]store.Value, len(r.aggs))
	for _, g := range order {
		r.env.level = g.level
		if r.env.rows = g.rows; g.rows == nil {
			r.env.rows = make([]store.Row, len(r.sources))
		}
		for i, a := range r.aggs {
			r.env.aggs[i] = g.totals[i].value(a, r.env.execution)
		}
		if r.meter != nil {
			r.meter.row(&r.meter.group)
		}
		if err := out.add(); err != nil {
			return err
		}
	}
	return nil
}

// count takes the number of rows from where it is kept, if it can.
func (r *running) count(all *grouping) (done bool, err error) {
	if !r.counted || r.numbers || r.locking {
		return false, nil
	}
	n, done, err := r.tx.CountOf(r.sources[0].table, positions(r.sources[0].selected))
	if done {
		for i := range all.only.totals {
			all.only.totals[i].count = n
		}
	}
	return done, err
}

// rollGroups adds the current row to its group and to those of the totals.
func (r *running) rollGroups(byKey map[string]*group, order *[]*group) error {
	var key []byte
	ends := make([]int, len(r.group)+1) // of the key's first columns
	for i, x := range r.group {
		v, err := x.eval(r.env)
		if err != nil {
			return err
		}
		key = append(key, 0) // before the total that ends here
		key = appendWeight(key, x.coerce(v), false)
		ends[i+1] = len(key)
	}
	for n, end := range ends {
		k := key[:end:end]
		level := n + 1
		if n == len(r.group) {
			level = 0
		} else {
			k = append(k, 1)
		}
		g := byKey[string(k)]
		if g == nil {
			g = &group{rows: slices.Clone(r.env.rows), totals: make([]total, len(r.aggs)), level: level, key: k}
			for _, x := range r.group[n:] {
				if x.src >= 0 && level > 0 && g.rows[x.src] != nil {
					row := slices.Clone(g.rows[x.src])
					row[x.col] = store.Value{}
					g.rows[x.src] = row
				}
			}
			byKey[string(k)] = g
			*order = append(*order, g)
		}
		for i, a := range r.aggs {
			if err := g.totals[i].add(a, r.env); err != nil {
				return err
			}
		}
	}
	return nil
}
