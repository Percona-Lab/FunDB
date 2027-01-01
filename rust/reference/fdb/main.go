// Measures the Go layer over FoundationDB, as ../../crates/fdb/examples/bench.rs does the one in Rust.
// Both print the same lines. SECONDS is for how long each part runs.
package main

import (
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

const (
	rows  = 200_000
	size  = 100
	tasks = 64
)

var prefix = fmt.Sprintf("bench-go/%d/", os.Getpid())

func key(i int) fdb.Key { return fmt.Appendf(nil, "%s%08d", prefix, i) }

func all() fdb.KeyRange { return fdb.KeyRange{Begin: fdb.Key(prefix), End: fdb.Key(prefix + "\xff")} }

func must[T any](v T, err error) T {
	if err != nil {
		panic(err)
	}
	return v
}

// network is the thread of the C library, which has done most when the rows were written.
var network string

// threads returns the CPU time in ns of the C library's thread, and of the others.
func threads() (library, others int64) {
	dir := must(os.ReadDir("/proc/self/task"))
	var all, busiest int64
	var name string
	for _, d := range dir {
		s, err := os.ReadFile("/proc/self/task/" + d.Name() + "/schedstat")
		if err != nil {
			continue
		}
		n, _ := strconv.ParseInt(strings.Fields(string(s))[0], 10, 64)
		if n > busiest {
			busiest, name = n, d.Name()
		}
		if d.Name() == network {
			library = n
		}
		all += n
	}
	if network == "" {
		network, library = name, busiest
	}
	return library, all - library
}

func resident() float64 {
	s := strings.Fields(string(must(os.ReadFile("/proc/self/statm"))))
	n, _ := strconv.ParseInt(s[1], 10, 64)
	return float64(n) * 4096 / 1e6
}

func cpu() int64 {
	var u syscall.Rusage
	syscall.Getrusage(syscall.RUSAGE_SELF, &u)
	return u.Utime.Nano() + u.Stime.Nano()
}

// measure runs f in n tasks until the time is over. f returns how many things it did.
func measure(name string, n int, f func(r *uint64) int) {
	seconds := 4.0
	if s := os.Getenv("SECONDS"); s != "" {
		seconds, _ = strconv.ParseFloat(s, 64)
	}
	var m0, m1 runtime.MemStats
	var done atomic.Int64
	var w sync.WaitGroup
	runtime.ReadMemStats(&m0)
	n0, o0 := threads()
	c0, begun := cpu(), time.Now()
	for i := range n {
		w.Go(func() {
			r := uint64(i)*7919 + 1
			for time.Since(begun).Seconds() < seconds {
				done.Add(int64(f(&r)))
			}
		})
	}
	w.Wait()
	took, c1 := time.Since(begun).Seconds(), cpu()
	n1, o1 := threads()
	runtime.ReadMemStats(&m1)
	d := float64(done.Load())
	fmt.Printf("%-24s %10.0f/s  cpu %7.3f us (network %7.3f, others %7.3f)  %7.4f allocations %8.1f bytes  %6.1f MB resident\n",
		name, d/took, float64(c1-c0)/1e3/d, float64(n1-n0)/1e3/d, float64(o1-o0)/1e3/d,
		float64(m1.Mallocs-m0.Mallocs)/d, float64(m1.TotalAlloc-m0.TotalAlloc)/d, resident())
}

func random(r *uint64) int {
	*r ^= *r << 13
	*r ^= *r >> 7
	*r ^= *r << 17
	return int(*r % rows)
}

func main() {
	if err := fdb.APIVersion(900); err != nil {
		panic(err)
	}
	d := must(fdb.OpenDatabase(os.Getenv("FDB_CLUSTER_FILE")))
	for i := 0; i < rows; i += 2000 {
		t := must(d.CreateTransaction())
		for j := i; j < i+2000; j++ {
			t.Set(key(j), make([]byte, size))
		}
		if err := t.Commit().Get(); err != nil {
			panic(err)
		}
	}
	threads()
	points := func(n int, once bool) func(r *uint64) int {
		return func(r *uint64) int {
			t := must(d.CreateTransaction())
			defer t.Cancel()
			s := t.Snapshot().Once()
			var all [100]fdb.FutureByteSlice
			for i := range n {
				if once {
					all[i] = s.Get(key(random(r)))
				} else {
					all[i] = t.Get(key(random(r)))
				}
			}
			for i := range n {
				if len(must(all[i].Get())) != size {
					panic("value")
				}
			}
			return n
		}
	}
	measure("1 read, strict", tasks, points(1, false))
	measure("10 reads, strict", tasks, points(10, false))
	measure("100 reads, strict", tasks, points(100, false))
	measure("100 reads, once", tasks, points(100, true))
	var sum atomic.Int64
	measure("rows one by one", 4, func(*uint64) int {
		t := must(d.CreateTransaction())
		defer t.Cancel()
		n, bytes := 0, 0
		i := t.Snapshot().Once().GetRange(all(), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator()
		for i.Advance() {
			kv := must(i.Get())
			n++
			bytes += len(kv.Key) + len(kv.Value)
		}
		sum.Add(int64(bytes))
		if n != rows {
			panic(n)
		}
		return n
	})
	measure("10 rows of a range", tasks, func(r *uint64) int {
		t := must(d.CreateTransaction())
		defer t.Cancel()
		at := random(r) % (rows - 10)
		kv := must(t.GetRange(fdb.KeyRange{Begin: key(at), End: key(at + 10)}, fdb.RangeOptions{}).GetSliceWithError())
		if len(kv) != 10 {
			panic(len(kv))
		}
		return 1
	})
	measure("2 changes and a commit", tasks, func(r *uint64) int {
		t := must(d.CreateTransaction())
		defer t.Cancel()
		t.Set(key(random(r)), make([]byte, size))
		t.Set(key(random(r)), make([]byte, size))
		if err := t.Commit().Get(); err != nil {
			panic(err)
		}
		return 1
	})
	for _, n := range []int{0, 1000, 10000, 10000} {
		var all []fdb.Transaction
		r := uint64(5)
		for range n {
			t := must(d.CreateTransaction())
			var reads [10]fdb.FutureByteSlice
			for i := range reads {
				reads[i] = t.Get(key(random(&r)))
			}
			for _, f := range reads {
				must(f.Get())
			}
			all = append(all, t)
		}
		runtime.GC()
		fmt.Printf("%6d open transactions of 10 reads: %.1f MB resident\n", n, resident())
		for _, t := range all {
			t.Cancel()
		}
	}
	time.Sleep(time.Second)
	runtime.GC()
	fmt.Printf("after they have ended: %.1f MB resident\n", resident())
	t := must(d.CreateTransaction())
	t.ClearRange(all())
	if err := t.Commit().Get(); err != nil {
		panic(err)
	}
	status := string(must(os.ReadFile("/proc/self/status")))
	_, peak, _ := strings.Cut(status, "VmHWM:")
	peak, _, _ = strings.Cut(peak, "\n")
	fmt.Println("most resident memory:", strings.TrimSpace(peak))
}
