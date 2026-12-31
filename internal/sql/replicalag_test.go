package sql

import (
	"testing"
	"time"
)

func TestReplicaLag(t *testing.T) {
	start := time.Unix(1_800_000_000, 0)
	at := func(s float64) time.Time { return start.Add(time.Duration(s * float64(time.Second))) }
	check := func(name string, p *progress, now, want float64) {
		t.Helper()
		lag, known := p.lag(at(now))
		if !known {
			lag = -time.Second
		}
		if lag != time.Duration(want*float64(time.Second)) {
			t.Errorf("%s: %v, not %v s", name, lag, want)
		}
	}
	p := &progress{}
	check("not connected", p, 0, -1)
	p.connected = true
	check("nothing heard yet", p, 0, -1)
	p.waiting = at(-100)
	check("an old transaction is being applied", p, 5, 105)
	p.waiting, p.last = time.Time{}, at(-100)
	check("it is applied, and there may be more", p, 6, 106)
	p.nothingLeft(at(6), false)
	check("a pause can come from a slow network", p, 6.5, 106.5)
	check("after a second it is the end", p, 7.5, 0)
	check("an idle source", p, 100000, 0)

	p.quiet, p.waiting = time.Time{}, at(100000)
	check("a statement that takes long", p, 100060, 60)
	p.waiting, p.last = time.Time{}, at(100060)
	p.nothingLeft(at(100060.1), false)
	check("up to date at once", p, 100060.2, 0)
	p.nothingLeft(at(100070), false)
	if p.quiet != at(100060.1) {
		t.Error("it has been quiet since", p.quiet)
	}

	p = &progress{connected: true}
	p.nothingLeft(at(0), true)
	check("the source said so", p, 0.5, 0)
	p.waiting = at(100)
	check("its clock is ahead", p, 99, 0)
}
