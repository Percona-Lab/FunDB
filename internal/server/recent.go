package server

import (
	"sync"
	"time"
)

// recent keeps what the database said a moment ago, so that nobody who asks for
// metrics often, or while the database does not answer, makes much work.
type recent[T any] struct {
	mu      sync.Mutex // for the rest
	pending chan struct{}
	value   T
	read    time.Time // when value was
	took    time.Duration
}

const (
	metricsEvery = 5 * time.Second // as often as servers account for usage, and FoundationDB's processes measure
	metricsWait  = 4 * time.Second // for the database
)

// get returns the value, how long it took to read it, and false if the database does not
// answer in time.
func (r *recent[T]) get(read func() (T, error)) (value T, took time.Duration, answered bool) {
	r.mu.Lock()
	if r.pending == nil && time.Since(r.read) > metricsEvery {
		r.pending = make(chan struct{})
		go func() {
			begin := time.Now()
			value, err := read()
			r.mu.Lock()
			defer r.mu.Unlock()
			if err == nil {
				r.value, r.read, r.took = value, time.Now(), time.Since(begin)
			}
			close(r.pending)
			r.pending = nil
		}()
	}
	pending := r.pending
	r.mu.Unlock()
	if pending != nil {
		select {
		case <-pending:
		case <-time.After(metricsWait):
		}
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.value, r.took, time.Since(r.read) <= metricsEvery+metricsWait
}
