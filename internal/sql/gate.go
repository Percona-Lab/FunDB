package sql

import (
	"errors"
	"runtime"
	"sync/atomic"
	"time"
)

// gate shares the processor cores between large queries, which would take all of
// them, and the many small statements of transactions. A large query starts its
// next piece only while fewer than limit pieces are under way in the server.
// The first worker of a query never waits, so all of them make progress.
type gate struct {
	used  atomic.Int64 // pieces under way that went through the gate
	small atomic.Int64 // nanoseconds that small statements took
	// The last window in which small was looked at.
	since atomic.Int64
	seen  atomic.Int64
	busy  atomic.Int64 // how many small statements ran at the same time, in thousandths
	turns atomic.Int64 // the largest queries that are running
}

// processors is the gate of the process, whose servers share the cores.
var processors gate

const (
	// largest is from which estimated time in microseconds a query is one of
	// the largest. Only maxLargest of them run at once: all have to be done
	// within 5 seconds, and sharing the cores among many makes all of them late.
	largest    = 300_000.0
	maxLargest = 2
)

// errQueue tells that a statement has to wait for its turn and then start over,
// because its 5 seconds have begun.
var errQueue = errors.New("waiting for other large queries")

// queue takes a turn for a query that is expected to run for so many
// microseconds.
func (s *Session) queue(cost float64) error {
	if cost < largest || !s.canQueue || s.turn || s.takeTurn() {
		return nil
	}
	return errQueue
}

func (s *Session) takeTurn() bool {
	g := &processors
	if g.turns.Add(1) > maxLargest {
		g.turns.Add(-1)
		return false
	}
	s.turn = true
	return true
}

// waitTurn waits until fewer large queries are running.
func (s *Session) waitTurn() error {
	for !s.takeTurn() {
		if err := s.interrupted(); err != nil {
			return err
		}
		time.Sleep(5 * time.Millisecond)
	}
	return nil
}

func (s *Session) endTurn() {
	if s.turn {
		processors.turns.Add(-1)
	}
	s.turn, s.canQueue = false, false
	s.hurry.Store(false)
}

const gateWindow = 20 * time.Millisecond

// parallelWorkers is the setting for the number of pieces, 0 for automatic.
const parallelWorkers = "fundb_parallel_workers"

// load returns how many small statements have been running at the same time.
func (g *gate) load() float64 {
	now := time.Now().UnixNano()
	if since := g.since.Load(); now-since > int64(gateWindow) && g.since.CompareAndSwap(since, now) {
		small := g.small.Load()
		latest := float64(small-g.seen.Swap(small)) / float64(now-since)
		g.busy.Store(int64(1000 * (latest + float64(g.busy.Load())/1000) / 2))
	}
	return float64(g.busy.Load()) / 1000
}

// limit is how many pieces may be under way.
func (g *Settings) limit() int64 {
	if n := g.value(parallelWorkers).N; n > 0 {
		return int64(n)
	}
	all := float64(workers())
	least := max(float64(runtime.GOMAXPROCS(0))/2, 1)
	return int64(max(all-2*processors.load()*2, least))
}

// enter waits until another piece may start. It returns false if done says that
// there is none to wait for. A statement that has failed because of the 5 second
// limit does not wait again. waiting pieces do nothing until this one is done.
func (s *Session) enter(waiting int64, done func() bool) bool {
	g := s.global
	for {
		if n := processors.used.Load(); n-waiting < g.limit() || s.hurry.Load() {
			if processors.used.CompareAndSwap(n, n+1) {
				return true
			}
			continue
		}
		if done() {
			return false
		}
		time.Sleep(2 * time.Millisecond)
	}
}

func (g *Settings) leave() { processors.used.Add(-1) }
