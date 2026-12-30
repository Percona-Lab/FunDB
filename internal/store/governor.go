package store

import (
	"encoding/json"
	"log/slog"
	"math"
	"math/rand/v2"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// A governor decides how fast background work may go, by what that does to others and
// not by a fixed speed, as nobody knows what the disks and the network can do. Small
// transactions like those of the users tell how long things take. Again and again the
// work stops for a moment to see how it is without it. If the difference is less than
// what is allowed, the work gets faster, else slower. It also gets slower when
// FoundationDB begins to hold back transactions of low priority, which it does before
// it holds back others.
//
// How much slower things may get depends on how many transactions others have under
// way on average. With less than one there is hardly anybody to notice.
type governor struct {
	db *DB
	// probed are keys that the small transactions read, and wrote is what they write.
	probed []fdb.Key
	wrote  fdb.Key

	start float64 // bytes per second to begin with, if known
	least float64 // the speed does not get lower

	mu      sync.Mutex
	allowed float64 // how much longer things may take, 0.1 for 10%
	paused  bool
	rate    float64   // bytes per second
	free    time.Time // when the next step may begin
	done    int64     // bytes since the beginning of the phase
	sum     float64   // seconds that small transactions took in it
	count   int
}

const (
	governPause  = time.Second     // without work
	governWork   = 3 * time.Second // with it
	governSettle = 300 * time.Millisecond
	governFew    = 20 // small transactions, less tell nothing
	// stepsPerSecond is into how many the work is divided, so that none is long.
	stepsPerSecond     = 50
	minStep, maxStep   = 4 << 10, 1 << 20 // bytes; FoundationDB allows 10 MB
	fastest            = 1 << 40          // bytes per second, without a governor
	governorSlots      = 2
	governorKeepsPause = 3 // of which the fastest counts
)

// wait returns how large the next step should be once it may begin, or 0 when stop
// is closed.
func (g *governor) wait(stop <-chan struct{}) int {
	for {
		g.mu.Lock()
		now := time.Now()
		d := g.free.Sub(now)
		if g.paused || g.rate == 0 {
			d = max(d, governSettle/10)
		}
		if d <= 0 {
			n := min(max(g.rate/stepsPerSecond, minStep), maxStep)
			// What was not used a moment ago is not lost.
			if least := now.Add(-governSettle / 3); g.free.Before(least) {
				g.free = least
			}
			g.free = g.free.Add(g.time(n))
			g.mu.Unlock()
			return int(n)
		}
		g.mu.Unlock()
		select {
		case <-stop:
			return 0
		case <-time.After(min(d, governSettle)):
		}
	}
}

func (g *governor) time(bytes float64) time.Duration {
	return time.Duration(bytes / g.rate * float64(time.Second))
}

// did tells that a step was of n bytes instead of what wait has returned.
func (g *governor) did(step, n int) {
	g.mu.Lock()
	defer g.mu.Unlock()
	g.free = g.free.Add(g.time(float64(n - step)))
	g.done += int64(n)
}

// allow changes how much slower others may get, in percent, or -1 for anything.
func (g *governor) allow(percent int) {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.allowed = float64(percent) / 100; percent < 0 {
		g.allowed, g.paused = math.Inf(1), false
	}
}

func (g *governor) careless() bool {
	g.mu.Lock()
	defer g.mu.Unlock()
	return math.IsInf(g.allowed, 1)
}

// probe runs a small transaction as a user would.
func (g *governor) probe() error {
	tr, err := g.db.handles[0].CreateTransaction()
	if err != nil {
		return err
	}
	defer tr.Cancel()
	begin := time.Now()
	if len(g.probed) > 0 {
		if _, err := tr.Get(g.probed[rand.IntN(len(g.probed))]).Get(); err != nil {
			return err
		}
	}
	tr.Set(g.wrote, nil)
	if err := tr.Commit().Get(); err != nil {
		return err
	}
	g.mu.Lock()
	defer g.mu.Unlock()
	g.sum += time.Since(begin).Seconds()
	g.count++
	return nil
}

// phase works or pauses for a while and returns how long small transactions took,
// 0 if that is not known, and how many bytes per second there were.
func (g *governor) phase(pause bool, d time.Duration, stop <-chan struct{}) (took, rate float64) {
	reset := func() {
		g.mu.Lock()
		defer g.mu.Unlock()
		g.sum, g.count, g.done = 0, 0, 0
		g.paused = pause
	}
	sleep := func(d time.Duration) {
		select {
		case <-stop:
		case <-time.After(d):
		}
	}
	reset()
	sleep(governSettle)
	reset()
	begin := time.Now()
	for try := 0; ; try++ { // with slow ones it takes longer
		sleep(d)
		g.mu.Lock()
		took, rate = g.sum/float64(max(g.count, 1)), float64(g.done)/time.Since(begin).Seconds()
		enough := g.count >= governFew || math.IsInf(g.allowed, 1)
		g.mu.Unlock()
		if enough {
			return took, rate
		}
		if try == 3 {
			return 0, rate
		}
		select {
		case <-stop:
			return 0, rate
		default:
		}
	}
}

// cluster tells whether FoundationDB holds back transactions of low priority, and how
// many others it starts per second.
func (g *governor) cluster() (limited bool, others float64) {
	b, err := g.db.ClusterStatus()
	if err != nil {
		return true, 0
	}
	var s struct {
		Cluster struct {
			QoS struct {
				Batch struct {
					Name string `json:"name"`
				} `json:"batch_performance_limited_by"`
				All float64 `json:"released_transactions_per_second"`
				Low float64 `json:"batch_released_transactions_per_second"`
			} `json:"qos"`
		} `json:"cluster"`
	}
	if json.Unmarshal(b, &s) != nil {
		return true, 0
	}
	q := s.Cluster.QoS
	return q.Batch.Name != "" && q.Batch.Name != "workload", q.All - q.Low
}

// run governs until stop is closed.
func (g *governor) run(stop <-chan struct{}) {
	var wg sync.WaitGroup
	defer wg.Wait()
	var probes atomic.Int64
	for range governorSlots {
		wg.Go(func() {
			for {
				begin := time.Now()
				err := g.probe()
				probes.Add(1)
				d := max(4*time.Since(begin), time.Millisecond) // it should be no load itself
				if err != nil || g.careless() {
					d = governSettle
				}
				select {
				case <-stop:
					return
				case <-time.After(d):
				}
			}
		})
	}
	start := time.Now()
	for range governorSlots {
		g.probe()
	}
	g.mu.Lock()
	g.rate = max(minStep*governorSlots/time.Since(start).Seconds(), minStep, g.start) // one after the other
	g.mu.Unlock()
	var without []float64
	for {
		begin, before := time.Now(), probes.Load()
		length := governWork
		if g.careless() {
			length = governPause
		} else if took, _ := g.phase(true, governPause, stop); took > 0 {
			if without = append(without, took); len(without) > governorKeepsPause {
				without = without[1:]
			}
		}
		took, rate := g.phase(false, length, stop)
		limited, others := g.cluster()
		others -= float64(probes.Load()-before) / time.Since(begin).Seconds()
		select {
		case <-stop:
			return
		default:
			g.adjust(without, took, rate, limited, others)
		}
	}
}

// adjust changes the speed after a phase of work.
func (g *governor) adjust(without []float64, took, rate float64, limited bool, others float64) {
	g.mu.Lock()
	defer g.mu.Unlock()
	was, slower, allowed := g.rate, 0.0, g.allowed
	if !math.IsInf(allowed, 1) {
		if slower = math.Inf(1); took > 0 && len(without) > 0 {
			usual := slices.Min(without)
			slower = took/usual - 1
			allowed /= min(max(others*usual, 0.001), 1)
		}
	}
	switch {
	case limited:
		g.rate /= 2
	case slower > allowed:
		g.rate *= max(allowed/slower, 0.5)
	default:
		g.rate = max(g.rate, min(2*g.rate, 4*rate)) // it does not help to allow more than what is possible
	}
	g.rate = max(g.rate, minStep, g.least)
	slog.Debug("speed of background work", "was", int64(was), "is", int64(g.rate), "real", int64(rate), "slower", slower, "allowed", allowed, "limited", limited)
}
