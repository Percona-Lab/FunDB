package store

import (
	"maps"
	"sync"
	"sync/atomic"
)

// Parts is how many places there are for one count, so that processors do not take
// the same memory from each other all the time. A session uses one of them.
const Parts = 8

// Use tells what this server has done with a table since it started, or, for an
// index, only what was read through it. Work that had to be done again after a
// conflict counts each time.
type Use struct {
	Read, Inserted, Updated, Deleted int64
}

func (u *Use) Add(o Use) {
	u.Read += o.Read
	u.Inserted += o.Inserted
	u.Updated += o.Updated
	u.Deleted += o.Deleted
}

type usePart struct {
	read, inserted, updated, deleted atomic.Int64

	_ [32]byte // to the end of what a processor takes at once
}

type useParts [Parts]usePart

func (p *useParts) sum() (u Use) {
	for i := range p {
		u.Add(Use{p[i].read.Load(), p[i].inserted.Load(), p[i].updated.Load(), p[i].deleted.Load()})
	}
	return u
}

// useKey names a table and the id of an index, which is 0 for the primary key.
type useKey struct{ table, index int64 }

// uses has a map that never changes, but is exchanged for one with more tables.
type uses struct {
	of     atomic.Pointer[map[useKey]*useParts]
	mu     sync.Mutex // for changes
	before Use        // ForgetUses
}

func (u *uses) get(k useKey) *useParts {
	if m := u.of.Load(); m != nil {
		return (*m)[k]
	}
	return nil
}

// usePart returns the counters of a table's primary key, or of its index ix.
func (t *Txn) usePart(tab *Table, ix *Index) *usePart {
	k := useKey{table: tab.Whole().ID}
	if ix != nil {
		k.index = tab.ofWhole(ix).ID
	}
	u := &t.db.uses
	p := u.get(k)
	if p == nil {
		u.mu.Lock()
		defer u.mu.Unlock()
		if p = u.get(k); p == nil {
			more := map[useKey]*useParts{}
			if m := u.of.Load(); m != nil {
				more = maps.Clone(*m)
			}
			p = &useParts{}
			more[k] = p
			u.of.Store(&more)
		}
	}
	return &p[t.Session%Parts]
}

// Uses returns what was done with all tables together.
func (d *DB) Uses() Use {
	d.uses.mu.Lock()
	defer d.uses.mu.Unlock()
	u := d.uses.before
	if m := d.uses.of.Load(); m != nil {
		for _, p := range *m {
			u.Add(p.sum())
		}
	}
	return u
}

// UseOf returns what was done with a table by way of its primary key, for ix nil,
// or of an index.
func (d *DB) UseOf(tab *Table, ix *Index) (u Use) {
	k := useKey{table: tab.ID}
	if ix != nil {
		k.index = ix.ID
	}
	if p := d.uses.get(k); p != nil {
		u = p.sum()
	}
	return u
}

// ForgetUses starts counting the use of each table anew.
func (d *DB) ForgetUses() {
	all := d.Uses()
	d.uses.mu.Lock()
	defer d.uses.mu.Unlock()
	d.uses.before = all
	d.uses.of.Store(nil)
}
