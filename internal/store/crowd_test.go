package store

import (
	"errors"
	"sync/atomic"
	"testing"
	"time"
)

// TestCrowd has work that is not faster with more than so many workers, and looks how many
// there are.
func TestCrowd(t *testing.T) {
	for _, useful := range []int{1, 8} {
		var now, peak, steps atomic.Int64
		room := make(chan struct{}, useful)
		c := NewCrowd(64)
		begin := time.Now()
		sum, n := int64(0), int64(0)
		err := c.Run(func(int) (bool, error) {
			k := now.Add(1)
			defer now.Add(-1)
			peak.Store(max(peak.Load(), k))
			room <- struct{}{}
			time.Sleep(2 * time.Millisecond)
			<-room
			c.Did.Add(1)
			steps.Add(1)
			if time.Since(begin) > 6*time.Second {
				atomic.AddInt64(&sum, k)
				atomic.AddInt64(&n, 1)
			}
			return time.Since(begin) < 8*time.Second, nil
		})
		if err != nil || now.Load() != 0 {
			t.Fatal(err, now.Load())
		}
		average := float64(sum) / float64(n)
		t.Logf("%d useful: %.1f workers in the end, %d at most, %d steps", useful, average, peak.Load(), steps.Load())
		if average < 0.9*float64(useful) || average > 2.5*float64(useful)+1 {
			t.Errorf("%d useful workers, but %.1f", useful, average)
		}
	}
	fails := errors.New("no")
	var calls atomic.Int64
	if err := NewCrowd(4).Run(func(int) (bool, error) {
		if calls.Add(1) == 10 {
			return true, fails
		}
		return true, nil
	}); err != fails {
		t.Error(err)
	}
	// What the last workers have begun is finished.
	left, done := atomic.Int64{}, atomic.Int64{}
	left.Store(100)
	if err := NewCrowd(4).Run(func(int) (bool, error) {
		if left.Add(-1) < 0 {
			return false, nil
		}
		time.Sleep(time.Millisecond)
		done.Add(1)
		return true, nil
	}); err != nil || done.Load() != 100 {
		t.Error(err, done.Load())
	}
}
