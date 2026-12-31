package sql

import (
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file measures what the steps of a statement do, for EXPLAIN ANALYZE. Other statements
// have no measure, so all that it costs them is to see that a pointer is nil.
//
// Each goroutine that runs a block has a meter with a clock. At the end of a step it takes the
// time since the last reading and adds it to that step, so that every moment belongs to one
// step and nothing is counted twice. A subquery that runs within a step is part of the step's
// time, and has a meter of its own as well.
//
// Workers that share a block have one meter for each piece of work. Their times together are
// longer than what passes. So the time that the block has waited for them is divided among
// the steps in the ratio of the times that the workers have measured.

// measure is what a statement did.
type measure struct {
	writes bool // ANALYZE of MariaDB: the statement takes effect

	mu     sync.Mutex
	plan   plan
	run    *execution
	blocks map[*block]*measured
	peak   atomic.Int64 // bytes in memory
	tries  int
	took   time.Duration // the last try
}

// step is what one step of a block did.
type step struct {
	loops, rows int64
	first, busy int64 // nanoseconds until the first row, for all loops, and altogether
	at          int64 // when the first row of a step with one loop came
}

func (s *step) add(o *step) {
	s.loops += o.loops
	s.rows += o.rows
	s.first += o.first
	s.busy += o.busy
}

// measured are the steps of a block, of all its runs.
type measured struct {
	runs, out   int64
	first, took int64

	scans   []step        // per source: reading it, or looking rows up
	filters []step        // per source: the conditions on what was read
	joins   []step        // per source: joining it to those before
	afters  []step        // per source: WHERE after an outer join
	builds  []step        // per source: waiting for its hash table
	wholes  []step        // per source: reading all of it for that; rows are those read
	kept    []int64       // per source: the rows in the hash table
	lookups []int64       // per source: how many rows were looked up before that
	reads   []store.Tally // per source

	late, group, having, windows, distinct, order, end step

	spent           int64 // waiting for the workers
	pieces, workers int64
	busy            int64 // time of all workers
	nearest, counts bool  // the VECTOR index was used, the number of rows was known
}

func newMeasured(b *block) *measured {
	n := len(b.sources)
	steps := make([]step, 6*n)
	part := func(i int) []step { return steps[i*n : (i+1)*n : (i+1)*n] }
	numbers := make([]int64, 2*n)
	return &measured{scans: part(0), filters: part(1), joins: part(2), afters: part(3), wholes: part(4), builds: part(5), kept: numbers[:n:n], lookups: numbers[n:], reads: make([]store.Tally, n)}
}

// read returns what reading source n did, and how many of its rows passed the conditions on
// it.
func (m *measured) read(n int) (step, int64) {
	if w := m.wholes[n]; w.loops > 0 && m.scans[n].loops == 0 {
		return w, m.kept[n]
	}
	return m.scans[n], m.filters[n].rows
}

// steps calls fn for all steps of m, together with those of o.
func (m *measured) steps(o *measured, fn func(to, from *step)) {
	for i := range m.scans {
		fn(&m.scans[i], &o.scans[i])
		fn(&m.filters[i], &o.filters[i])
		fn(&m.joins[i], &o.joins[i])
		fn(&m.afters[i], &o.afters[i])
		fn(&m.builds[i], &o.builds[i])
		fn(&m.wholes[i], &o.wholes[i])
	}
	for _, s := range [][2]*step{{&m.late, &o.late}, {&m.group, &o.group}, {&m.having, &o.having}, {&m.windows, &o.windows}, {&m.distinct, &o.distinct}, {&m.order, &o.order}, {&m.end, &o.end}} {
		fn(s[0], s[1])
	}
}

// numbers adds what does not depend on time.
func (m *measured) numbers(o *measured) {
	for i := range m.kept {
		m.kept[i] += o.kept[i]
		m.lookups[i] += o.lookups[i]
		m.reads[i].Requests += o.reads[i].Requests
		m.reads[i].Rows += o.reads[i].Rows
		m.reads[i].Read += o.reads[i].Read
	}
	m.pieces += o.pieces
	m.workers = max(m.workers, o.workers)
	m.busy += o.busy
	m.nearest, m.counts = m.nearest || o.nearest, m.counts || o.counts
}

var clockStart = time.Now()

func nanos() int64 { return int64(time.Since(clockStart)) }

// meter measures one run of a block, or a piece of it.
type meter struct {
	*measured
	begin, last int64

	mu     sync.Mutex
	others *measured // of the pieces that are done
}

func newMeter(b *block) *meter {
	t := nanos()
	return &meter{measured: newMeasured(b), begin: t, last: t}
}

// lap gives the time since the last call to a step.
func (m *meter) lap(s *step) {
	t := nanos()
	s.busy += t - m.last
	m.last = t
}

// row is lap for a step that has got a row.
func (m *meter) row(s *step) {
	m.lap(s)
	m.passed(s)
}

func (m *meter) passed(s *step) {
	if s.rows == 0 {
		s.at = m.last
	}
	s.rows++
}

// reading returns the step that r is part of: reading source n, or joining it.
func (m *meter) reading(n int, r *reader) *step {
	if r.hashed {
		return &m.joins[n]
	}
	return &m.scans[n]
}

// found notes the rows of a search for the nearest ones.
func (m *meter) found(rows []store.Row) {
	s := &m.scans[0]
	m.lap(s)
	m.nearest = true
	if s.rows = int64(len(rows)); s.rows > 0 {
		s.at = m.last
	}
	m.filters[0].rows = s.rows
}

// looked is row for a step that has begun its loop at a time. It returns whether the row
// was the first.
func (m *meter) looked(s *step, begin int64, first bool) bool {
	if m.lap(s); first {
		s.first += m.last - begin
	}
	s.rows++
	return false
}

// waited notes the time that has passed while others worked.
func (m *meter) waited() {
	t := nanos()
	m.spent += t - m.last
	m.last = t
}

// shared notes the end of n pieces of work.
func (m *meter) shared(n int) {
	m.waited()
	m.workers = max(m.workers, int64(min(n, workers())))
}

// passing measures the rows that a block passes on. The time that their receiver takes is
// not the block's.
func (m *meter) passing(emit func(*env, []store.Value) error) func(*env, []store.Value) error {
	return func(e *env, vals []store.Value) error {
		m.row(&m.end)
		err := emit(e, vals)
		m.last = nanos()
		return err
	}
}

// piece returns the meter for a piece of the work of m.
func (m *meter) piece(b *block) *meter {
	if m == nil {
		return nil
	}
	return newMeter(b)
}

// done adds a piece to the others.
func (m *meter) done(p *meter) {
	if m == nil {
		return
	}
	p.pieces, p.busy = 1, nanos()-p.begin
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.others == nil {
		m.others = p.measured
		return
	}
	m.others.numbers(p.measured)
	m.others.steps(p.measured, func(to, from *step) {
		if to.add(from); from.at > 0 && (to.at == 0 || from.at < to.at) {
			to.at = from.at
		}
	})
}

// add notes that a run of a block is over.
func (x *measure) add(b *block, m *meter) {
	end := nanos()
	if o := m.others; o != nil {
		all := int64(0)
		o.steps(o, func(s, _ *step) { all += s.busy })
		part := float64(m.spent) / float64(max(all, 1))
		m.numbers(o)
		m.steps(o, func(to, from *step) {
			from.busy, from.first = int64(float64(from.busy)*part), int64(float64(from.first)*part)
			if to.add(from); from.at > 0 && (to.at == 0 || from.at < to.at) {
				to.at = from.at
			}
		})
	}
	x.mu.Lock()
	defer x.mu.Unlock()
	all := x.of(b)
	all.numbers(m.measured)
	all.runs++
	all.out += m.end.rows
	all.took += end - m.begin
	if m.end.at == 0 {
		m.end.at = end
	}
	all.first += m.end.at - m.begin
	all.steps(m.measured, func(to, from *step) {
		if from.at > 0 {
			from.first += from.at - m.begin
		}
		to.add(from)
	})
}

// of returns the place for what b does. The caller holds the lock.
func (x *measure) of(b *block) *measured {
	m := x.blocks[b]
	if m == nil {
		m = newMeasured(b)
		x.blocks[b] = m
	}
	return m
}

// whole notes that source n was read for a hash table.
func (x *measure) whole(b *block, n int, rows, kept, lookups, took int64, reads store.Tally) {
	x.mu.Lock()
	defer x.mu.Unlock()
	m := x.of(b)
	s := &m.wholes[n]
	s.loops++
	s.rows += rows
	s.first += took
	s.busy += took
	m.kept[n] += kept
	m.lookups[n] += lookups
	m.reads[n].Requests += reads.Requests
	m.reads[n].Rows += reads.Rows
	m.reads[n].Read += reads.Read
}

// grown notes how much memory the statement needs.
func (x *measure) grown(n int64) {
	for {
		if old := x.peak.Load(); n <= old || x.peak.CompareAndSwap(old, n) {
			return
		}
	}
}

// perform runs a plan and measures it. The client gets no rows. Without writes, a statement
// that changes rows only looks for them, as it does in MySQL.
func (x *measure) perform(p plan, e *execution, ids *autoIDs, binary bool) (res *mysql.Result, writes *store.Batch, err error) {
	x.plan, x.run, x.blocks = p, e, map[*block]*measured{}
	x.peak.Store(0)
	x.tries++
	e.measure = x
	begin := time.Now()
	defer func() { x.took = time.Since(begin) }()
	look := func(b *block) error {
		return b.run(e, nil, func(*env, []store.Value) error { return nil })
	}
	unlocked := func(b *block) *block {
		own := *b
		own.lock, own.locking, own.guard = false, false, false
		return &own
	}
	res = ok(0, 0)
	switch p := p.(type) {
	case *selectPlan:
		if e.tx != nil && p.block.streams() && p.block.volume() > float64(e.session.global.share(8)) {
			e.stream = true
			defer e.streaming()()
		}
		return res, nil, look(p.block)
	case *insertPlan:
		if !x.writes {
			if p.from != nil {
				err = look(p.from)
			}
			return res, nil, err
		}
	case *updatePlan:
		if !x.writes {
			own := *p
			own.block = unlocked(p.block)
			x.plan = &own
			return res, nil, look(own.block)
		}
	case *deletePlan:
		if !x.writes {
			own := *p
			own.block = unlocked(p.block)
			x.plan = &own
			return res, nil, look(own.block)
		}
	}
	return p.run(e, ids, binary)
}
