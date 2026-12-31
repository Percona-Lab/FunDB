package store

import (
	"runtime"
	"sync"
	"sync/atomic"
	"time"
)

// A crowd does work in many small steps, with as many workers as make it faster. It
// begins with few, and adds more while that pays: half as many again have to give a good
// part of what they could. So it does not need to know how fast the disks and the
// network are, and it stops before it only makes others wait.
type crowd struct {
	most int // workers
	// did counts what has been done, in any unit.
	did atomic.Int64

	target  atomic.Int32
	mu      sync.Mutex
	running int
	err     error
	over    bool
	idle    *sync.Cond
}

const (
	crowdFirst = 2
	crowdPhase = 500 * time.Millisecond // how long a number of workers is tried
	crowdHolds = 20                     // phases without another try
	crowdGain  = 0.4                    // of what more workers could give
)

// newCrowd returns a crowd of at most so many workers, or as many as the cores may be able
// to keep busy if that is 0.
func newCrowd(most int) *crowd {
	if most == 0 {
		most = 4 * runtime.GOMAXPROCS(0)
	}
	c := &crowd{most: most}
	c.idle = sync.NewCond(&c.mu)
	return c
}

// run has workers that call step until it returns false, as there is nothing left to begin,
// or until one of them gets an error. step gets the number of the worker. When run returns,
// all have ended.
func (c *crowd) run(step func(worker int) (more bool, err error)) error {
	stop := make(chan struct{})
	c.raise(min(crowdFirst, c.most), step)
	go func() {
		t := time.NewTicker(crowdPhase)
		defer t.Stop()
		c.steer(t.C, stop, func(n int) { c.raise(n, step) })
	}()
	c.mu.Lock()
	for c.running > 0 {
		c.idle.Wait()
	}
	c.over = true
	err := c.err
	c.mu.Unlock()
	close(stop)
	return err
}

// raise sets the number of workers. Those that are too many end after their step.
func (c *crowd) raise(n int, step func(int) (bool, error)) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.over || c.err != nil {
		return
	}
	c.target.Store(int32(n))
	for c.running < n {
		worker := c.running
		c.running++
		go c.work(worker, step)
	}
}

func (c *crowd) work(worker int, step func(int) (bool, error)) {
	for {
		more, err := step(worker)
		c.mu.Lock()
		if err != nil && c.err == nil {
			c.err = err
		}
		c.over = c.over || !more || err != nil // nobody is added any more
		// The last one goes first, so that the numbers of the others stay without gaps.
		if !more || c.err != nil || c.running > int(c.target.Load()) && worker == c.running-1 {
			c.running--
			c.idle.Broadcast()
			c.mu.Unlock()
			return
		}
		c.mu.Unlock()
	}
}

// steer looks how much is done in each phase and changes the number of workers.
func (c *crowd) steer(tick <-chan time.Time, stop <-chan struct{}, set func(int)) {
	rate := func() (float64, bool) {
		before, begin := c.did.Load(), time.Now()
		select {
		case <-stop:
			return 0, false
		case <-tick:
		}
		return float64(c.did.Load()-before) / time.Since(begin).Seconds(), true
	}
	if _, ok := rate(); !ok { // the first moments tell nothing
		return
	}
	for n := min(crowdFirst, c.most); ; {
		before, ok := rate()
		if !ok {
			return
		}
		more := min(n+(n+1)/2, c.most)
		if more > n {
			set(more)
			if _, ok = rate(); !ok { // they begin
				return
			}
			after, ok := rate()
			if !ok {
				return
			}
			if after > before*(1+crowdGain*float64(more-n)/float64(n)) {
				n = more
				continue
			}
			set(n)
		}
		for range crowdHolds {
			if _, ok := rate(); !ok {
				return
			}
		}
	}
}
