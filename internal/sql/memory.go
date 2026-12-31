package sql

import (
	"log/slog"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/memory"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// The server has a limit for its memory, and one statement or transaction fails before the
// machine has none left for all of them:
//
//   - A transaction cannot have more changes than fit Settings.TransactionMemory.
//   - A statement that keeps more and more rows looks from time to time at what the process
//     uses. When memory gets short it waits, and only the one that has most goes on, so
//     that it can finish and make room for the next.
//   - A guard looks all the time. If there is too much in use nevertheless, it ends the
//     statement that needs most, or the connection of an idle client whose open transaction
//     does, and then looks again before it ends another one.
//   - Until there is memory again, nobody can connect.

// The variables that show the limits.
const (
	memoryLimit       = "fundb_memory"
	transactionMemory = "fundb_transaction_memory"
)

// erNoMemory is ER_CAPACITY_EXCEEDED.
const erNoMemory = 3170

const (
	// memoryStep is after how much new data a statement looks at the memory in use, or
	// after memoryPart of the limit if that is less.
	memoryStep = 32 << 20
	memoryPart = 100
	guardEvery = 100 * time.Millisecond
	// waitForRoom is how long a statement waits at each step while memory is short, but
	// still there: the one that goes on may itself wait for a lock of this one.
	waitForRoom = time.Second
	// waitForGuard is how long it waits while there is too much in use.
	waitForGuard = 10 * time.Second
	// smallNeed is what a statement or transaction needs at least to be ended for others.
	smallNeed = 4 << 20
)

// need is about what a session has in memory.
type need struct {
	statement atomic.Int64 // for the running statement
	changes   atomic.Int64 // of the open transaction
	variables atomic.Int64 // of the user
	scripts   atomic.Int64 // of contexts for JavaScript
	passing   atomic.Int64 // for long values that are being computed
	latest    atomic.Int64 // of these, for the one outside of pieces of work
}

var memoryFailures atomic.Int64

func (s *Session) needs() int64 {
	return s.need.statement.Load() + s.need.changes.Load() + s.need.variables.Load() + s.need.scripts.Load() + s.need.passing.Load()
}

func (g *Settings) noMemory() error {
	return mysql.NewError(erNoMemory, "Memory capacity of "+itoa(int(g.Memory))+" bytes for 'the server' exceeded. The statement needs too much of it.")
}

// TransactionLimit returns how much memory the changes of one transaction may need, 0 for
// any amount.
func (g *Settings) TransactionLimit() int64 {
	if g.TransactionMemory > 0 {
		return g.TransactionMemory
	}
	return g.Memory / 2
}

// grow tells that the statement keeps n more bytes. That is only an estimate, what counts
// is what the process uses.
func (x *execution) grow(n int) error {
	s, g := x.session, x.session.global
	now := s.need.statement.Add(int64(n))
	if x.measure != nil {
		x.measure.grown(now)
	}
	step := min(memoryStep, g.Memory/memoryPart)
	if g.short.Load() {
		step /= 32
	}
	if x.kept.Add(int64(n)) < step || g.Memory == 0 {
		return nil
	}
	x.kept.Store(0)
	if memory.Now().Used > g.Memory {
		// It may be garbage. The guard finds out, and nothing more is kept until then.
		seen := g.looks.Load()
		guards.wake()
		for begin := time.Now(); g.looks.Load() < seen+2 && time.Since(begin) < waitForGuard; time.Sleep(guardEvery / 50) {
			if err := x.check(); err != nil {
				return err
			}
			guards.wake()
		}
	}
	for begin := time.Now(); g.short.Load(); time.Sleep(guardEvery / 5) {
		if err := x.check(); err != nil {
			return err
		}
		over, waited := g.full.Load(), time.Since(begin)
		if largest, _ := g.neediest(true); !over && (largest == s || waited > waitForRoom) || largest == nil {
			return nil
		}
		if over && waited > waitForGuard {
			memoryFailures.Add(1)
			return g.noMemory()
		}
	}
	return nil
}

// Values of many MB can fill the memory before the guard has looked. So those that are
// being computed share a quarter of it. What a statement keeps of them counts as always.
const (
	longValue = 1 << 20
	copies    = 8 // of a value for the next functions, keys, which are longer, and the result
)

var passing atomic.Int64

// pass is called for a value of n bytes, which takes the place of the one before. It
// waits until there is room. Who waits has none, so those before it get done.
func (e *env) pass(n int) error {
	if e.execution == nil || e.session == nil || e.session.global.Memory == 0 {
		return nil
	}
	for e.awaited == nil && e.outer != nil {
		e = e.outer
	}
	s, most, want := e.session, e.session.global.Memory/4, copies*int64(n)
	take := func(n int64) {
		var before int64
		if e.awaited == nil {
			before = s.need.latest.Swap(n)
		} else {
			before, e.passing = e.passing, n
		}
		passing.Add(n - before)
		s.need.passing.Add(n - before)
	}
	take(0)
	for begin := time.Now(); ; time.Sleep(time.Millisecond) {
		if take(want); passing.Load() <= max(most, want) {
			return nil
		}
		// If it takes long, somebody who has some may wait for this one.
		if waited := time.Since(begin); waited > waitForRoom || waited > waitForRoom/10 && e.awaited != nil && e.awaited() {
			return nil
		}
		take(0)
		if err := e.check(); err != nil {
			return err
		}
	}
}

// passed is called when the piece of work of e is done.
func (e *env) passed() {
	passing.Add(-e.passing)
	e.session.need.passing.Add(-e.passing)
	e.passing = 0
}

// changed notes what the transaction needs with the changes of the statement, and fails if
// that is too much.
func (x *execution) changed(b *store.Batch) error {
	n := b.Footprint()
	x.session.need.changes.Store(n)
	if most := x.session.global.TransactionLimit(); most > 0 && n > most {
		memoryFailures.Add(1)
		return &store.TooLarge{Bytes: n, Limit: most, Memory: true}
	}
	return nil
}

// memoryGuard watches the memory for all instances that this process serves.
type memoryGuard struct {
	mu      sync.Mutex
	of      map[*Settings]bool
	running bool
	look    chan struct{}
}

var guards = memoryGuard{of: map[*Settings]bool{}, look: make(chan struct{}, 1)}

// wake has the guard look now.
func (w *memoryGuard) wake() {
	select {
	case w.look <- struct{}{}:
	default:
	}
}

// GuardMemory has the guard take care of g until done is closed.
func (g *Settings) GuardMemory(done <-chan struct{}) {
	if g.Memory == 0 {
		return
	}
	guards.mu.Lock()
	guards.of[g] = true
	if !guards.running {
		guards.running = true
		go guards.run()
	}
	guards.mu.Unlock()
	<-done
	guards.mu.Lock()
	delete(guards.of, g)
	guards.mu.Unlock()
}

// neediest returns the session that needs most memory of all, nil if none needs much. If
// running is set, idle clients do not count.
func (g *Settings) neediest(running bool) (found *Session, bytes int64) {
	guards.mu.Lock()
	defer guards.mu.Unlock()
	bytes = smallNeed - 1
	for o := range guards.of {
		if o.Memory != g.Memory {
			continue
		}
		o.sessions.each(func(s *Session) {
			if n := s.needs(); n > bytes && !(running && s.activity.Load() == nil) {
				found, bytes = s, n
			}
		})
	}
	return found, bytes
}

func (w *memoryGuard) run() {
	var told time.Time
	var took time.Duration
	ended := false
	for {
		// To collect garbage must not become the main work. But when a statement has just been ended,
		// clients are refused until this has looked again, and on a single core that took seconds.
		if !ended {
			time.Sleep(2 * took)
			select {
			case <-w.look:
			case <-time.After(guardEvery + 2*took):
			}
		}
		ended = false
		w.mu.Lock()
		var one *Settings
		for g := range w.of {
			if one == nil || g.Memory < one.Memory {
				one = g
			}
		}
		if one == nil {
			w.running = false
			w.mu.Unlock()
			return
		}
		w.mu.Unlock()
		var over, short bool
		over, short, took = memory.Look(one.Memory)
		w.mu.Lock()
		for g := range w.of {
			g.short.Store(short)
			g.full.Store(over)
			g.looks.Add(1)
		}
		w.mu.Unlock()
		if !over {
			continue
		}
		s, bytes := one.neediest(false)
		if s == nil {
			if time.Since(told) > time.Minute {
				told = time.Now()
				slog.Warn("the server uses more memory than allowed, but no statement needs much", "limit", one.Memory, "used", memory.Now().Used)
			}
			memory.Trim()
			continue
		}
		memoryFailures.Add(1)
		slog.Warn("ending what needs most memory", "connection", s.id(), "bytes", bytes, "limit", one.Memory, "used", memory.Now().Used)
		s.giveUp()
		for begin := time.Now(); s.needs() >= bytes/2 && time.Since(begin) < 2*time.Second; {
			time.Sleep(guardEvery / 10)
		}
		memory.Trim()
		ended = true
	}
}

// giveUp ends the running statement for the sake of the others, or the connection if the
// client is idle.
func (s *Session) giveUp() {
	reason := s.global.noMemory()
	if s.activity.Load() != nil {
		s.interrupt.Load().stop(reason)
		return
	}
	s.Kill(true)
}

// Full tells whether there is no memory for more clients.
func (g *Settings) Full() bool { return g.full.Load() }

// MemoryFailures counts the statements that have failed because they needed too much memory.
func MemoryFailures() int64 { return memoryFailures.Load() }
