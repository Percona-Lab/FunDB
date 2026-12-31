// Package memory tells how much memory the server uses, and how much it may.
//
// What counts is the memory of the process: besides Go's heap there is what FoundationDB's
// client and DuckDB need, of which Go does not know.
package memory

import (
	"bytes"
	"fmt"
	"math"
	"os"
	"path"
	"runtime"
	"runtime/debug"
	"runtime/metrics"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Machine returns how much memory the machine or the control group of the process has, and
// how much of it is available now. Both are 0 if that is not known.
func Machine() (total, available int64) {
	if b, err := os.ReadFile("/proc/meminfo"); err == nil {
		for line := range strings.Lines(string(b)) {
			var name string
			var n int64
			if _, err := fmt.Sscanf(line, "%s %d kB", &name, &n); err != nil {
				continue
			}
			switch name {
			case "MemTotal:":
				total = n << 10
			case "MemAvailable:":
				available = n << 10
			}
		}
	}
	b, err := os.ReadFile("/proc/self/cgroup")
	if err != nil {
		return total, available
	}
	limit := func(most, used string) {
		n := number(most)
		if n == 0 || total > 0 && n >= total {
			return
		}
		total = n
		available = min(available, max(n-number(used), 0))
	}
	for line := range strings.Lines(string(b)) {
		// hierarchy:controllers:path
		f := strings.SplitN(strings.TrimSpace(line), ":", 3)
		if len(f) != 3 {
			continue
		}
		// Each group above limits it too. In a container only the last one is there.
		for dir := path.Clean("/" + f[2]); ; dir = path.Dir(dir) {
			if f[0] == "0" {
				limit("/sys/fs/cgroup"+dir+"/memory.max", "/sys/fs/cgroup"+dir+"/memory.current")
			} else if strings.Contains(","+f[1]+",", ",memory,") {
				limit("/sys/fs/cgroup/memory"+dir+"/memory.limit_in_bytes", "/sys/fs/cgroup/memory"+dir+"/memory.usage_in_bytes")
			}
			if dir == "/" {
				break
			}
		}
	}
	return total, available
}

// number reads a file with one, 0 if there is none.
func number(file string) int64 {
	b, err := os.ReadFile(file)
	if err != nil {
		return 0
	}
	n, err := strconv.ParseInt(strings.TrimSpace(string(b)), 10, 64)
	if err != nil {
		return 0 // "max"
	}
	return n
}

// Automatic returns the limit for a server that nobody has given one: a part of the
// machine's memory, so that there is room for what the system and others need, and for
// what the server has not noticed yet. If others use much of it already, it is less.
func Automatic(total, available int64) int64 {
	limit := total / 10 * 6
	if available > 0 {
		limit = min(limit, available/10*8)
	}
	return limit
}

// Use is what the process has of the machine's memory.
type Use struct {
	Used  int64 // without what Go has ready for reuse, but with garbage
	Heap  int64 // that of Go, with garbage
	Other int64 // what Go does not know of
}

// Now returns the current use.
func Now() Use {
	s := []metrics.Sample{
		{Name: "/memory/classes/total:bytes"},
		{Name: "/memory/classes/heap/released:bytes"},
		{Name: "/memory/classes/heap/free:bytes"},
		{Name: "/memory/classes/heap/objects:bytes"},
	}
	metrics.Read(s)
	get := func(i int) int64 { return int64(s[i].Value.Uint64()) }
	mine := get(0) - get(1)
	u := Use{Heap: get(3)}
	if rss := resident(); rss > 0 {
		u.Other = max(rss-mine, 0)
	}
	u.Used = mine - get(2) + u.Other
	return u
}

// Look returns whether the process uses more than the limit, and whether it is close to it.
// Before it says so it collects garbage, which takes the given time.
//
// Libraries do not return all memory that they have once used, but use it again. If that
// were counted like the rest, a server whose libraries once needed much could do nothing
// any more. So there is always a quarter of the limit for statements on top of it.
func Look(limit int64) (over, short bool, took time.Duration) {
	look := func() {
		u := Now()
		most := max(limit, min(idle(u.Other), limit)+limit/4)
		over, short = u.Used > most, u.Used > most/10*9
	}
	if look(); !short {
		return over, short, 0
	}
	begin := time.Now()
	runtime.GC()
	took = time.Since(begin)
	look()
	return over, short, took
}

// These are for idle.
var (
	lowest [2]int64  // of Use.Other, in this minute and the one before
	since  time.Time // when this one began
)

var idleMu sync.Mutex

// idle returns the least that libraries have used for one or two minutes.
func idle(other int64) int64 {
	idleMu.Lock()
	defer idleMu.Unlock()
	if now := time.Now(); now.Sub(since) > time.Minute {
		if now.Sub(since) > 2*time.Minute {
			lowest[0] = 0 // nobody has looked
		}
		lowest[1], lowest[0], since = lowest[0], other, now
	}
	lowest[0] = min(lowest[0], other)
	return min(lowest[0], lowest[1])
}

// Trim gives memory back to the system that is not in use any more. It is not called more
// often than is reasonable.
func Trim() {
	trimMu.Lock()
	defer trimMu.Unlock()
	if now := time.Now(); now.Sub(trimmed) > 10*time.Second {
		trimmed = now
		debug.FreeOSMemory()
		trim()
	}
}

var (
	trimMu  sync.Mutex
	trimmed time.Time
)

// resident returns how much of the process is in memory, 0 if that is not known.
func resident() int64 {
	b, err := os.ReadFile("/proc/self/statm")
	if err != nil {
		return 0
	}
	f := bytes.Fields(b)
	if len(f) < 2 {
		return 0
	}
	n, _ := strconv.ParseInt(string(f[1]), 10, 64)
	return n * int64(os.Getpagesize())
}

// Go's own heap is small, so its default would collect it many times a second. Each cycle
// releases the handles of FoundationDB that were used since the last one at once, which
// stalls the client network threads and shows as tail latency. So there should be few
// cycles, but also not too much for each, and no more garbage than fits the memory.
const (
	rareGC  = 400 // percent of the heap in use
	oftenGC = 50
	// Garbage may be this part of the limit, unless that needs more cycles than oftenGC.
	garbageShare = 100
	leastGarbage = 64 << 20
)

// Adapt keeps adjusting Go's collection of garbage to the heap in use and to the limit,
// 0 for none.
func Adapt(limit int64) {
	percent, total := os.Getenv("GOGC") == "", os.Getenv("GOMEMLIMIT") == "" && limit > 0
	if percent {
		debug.SetGCPercent(rareGC)
		most := uint64(max(limit/garbageShare, leastGarbage))
		if limit == 0 {
			most = 1 << 30
		}
		now := rareGC
		eachCycle(func() {
			live := []metrics.Sample{{Name: "/gc/heap/live:bytes"}}
			metrics.Read(live)
			want := int(min(max(most*100/max(live[0].Value.Uint64(), 1), oftenGC), rareGC))
			if want < now*9/10 || want > now*11/10 || want == rareGC && now != rareGC {
				now = want
				debug.SetGCPercent(want)
			}
		})
	}
	if !total {
		return
	}
	go func() {
		// Near the limit Go collects garbage more often.
		for last := int64(math.MaxInt64); ; time.Sleep(time.Second) {
			if rest := max(limit-Now().Other, limit/8); rest < last*99/100 || rest > last/99*100 {
				debug.SetMemoryLimit(rest)
				last = rest
			}
		}
	}()
}

// eachCycle calls fn after each collection of garbage.
func eachCycle(fn func()) {
	type sign struct{ _ [16]byte }
	var again func(*sign)
	again = func(*sign) {
		fn()
		runtime.SetFinalizer(&sign{}, again)
	}
	runtime.SetFinalizer(&sign{}, again)
}
