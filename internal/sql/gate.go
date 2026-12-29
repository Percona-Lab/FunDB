package sql

import (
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
	least := max(float64(runtime.GOMAXPROCS(0))/4, 1)
	return int64(max(all-2*g.gate.load()*2, least))
}

// enter waits until another piece may start. It returns false if done says that
// there is none to wait for.
func (g *Settings) enter(done func() bool) bool {
	for {
		if n := g.gate.used.Load(); n < g.limit() {
			if g.gate.used.CompareAndSwap(n, n+1) {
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

func (g *Settings) leave() { g.gate.used.Add(-1) }
