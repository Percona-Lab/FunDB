package store

import (
	"encoding/binary"
	"math"
	"sync"
)

// autoIncrementBlock is how many ids a server reserves at a time. Ids left in
// a block when the server stops are lost, as MySQL also allows.
const autoIncrementBlock = 1000

// allocator hands out AUTO_INCREMENT values of one table from the block
// [next, end) that this server has reserved in FoundationDB.
type allocator struct {
	mu        sync.Mutex
	next, end uint64
}

func (t *Table) idBlock() uint64 {
	if t.Sequence != nil {
		return uint64(max(t.Sequence.Cache, 1))
	}
	return autoIncrementBlock
}

func (d *DB) allocator(tableID int64) *allocator {
	d.autoMu.Lock()
	defer d.autoMu.Unlock()
	a := d.auto[tableID]
	if a == nil {
		a = &allocator{}
		d.auto[tableID] = a
	}
	return a
}

// release gives up what is left of the block if it is the last one that was
// reserved. It returns from where on values are free if stored is the counter.
func (a *allocator) release(stored uint64) uint64 {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.end != stored || a.next == 0 {
		return stored
	}
	free := a.next
	a.next, a.end = 0, 0
	return free
}

// AllocateIDs reserves n consecutive AUTO_INCREMENT values and returns the
// first. Reservations are not undone when the statement fails.
func (d *DB) AllocateIDs(t *Table, n uint64) (uint64, error) {
	a := d.allocator(t.ID)
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.end-a.next < n {
		first, end, err := d.reserveIDs(t, 0, max(n-(a.end-a.next), t.idBlock()), n)
		if err != nil {
			return 0, err
		}
		// Keep the rest of the old block only if the new one continues it.
		if first != a.end || a.end == 0 {
			a.next = first
		}
		a.end = end
	}
	first := a.next
	a.next += n
	return first, nil
}

// NoteID makes later automatic values larger than an explicitly inserted one.
func (d *DB) NoteID(t *Table, id uint64) error {
	a := d.allocator(t.ID)
	a.mu.Lock()
	defer a.mu.Unlock()
	switch {
	case id < a.next:
		return nil
	case id < a.end:
		a.next = id + 1
		return nil
	case id == math.MaxUint64:
		return nil // no larger value exists; allocation reports exhaustion
	}
	next, end, err := d.reserveIDs(t, id+1, t.idBlock(), 0)
	if err != nil {
		return err
	}
	a.next, a.end = next, end
	return nil
}

// reserveIDs moves the table's stored counter past a block starting at or
// after atLeast. If the block may not adjoin the caller's, whole is the
// smallest block that serves the caller on its own.
func (d *DB) reserveIDs(t *Table, atLeast, size, whole uint64) (first, end uint64, err error) {
	size = max(size, whole)
	key := d.ks.autoIncrement(t.ID) // t may be a new definition without its keys
	err = d.update(func(tx *Txn) error {
		b, err := tx.tr.Get(key).Get()
		if err != nil {
			return err
		}
		first = 1
		if len(b) == 8 {
			first = binary.BigEndian.Uint64(b)
		}
		first = max(first, atLeast, 1)
		if end = first + size; end < first {
			end = math.MaxUint64
		}
		tx.set(key, binary.BigEndian.AppendUint64(nil, end))
		return nil
	})
	return first, end, err
}

// NextID returns the value that an insert through this server would get next.
func (t *Txn) NextID(tab *Table) (uint64, error) {
	a := t.db.allocator(tab.ID)
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.next < a.end {
		return a.next, nil
	}
	b, err := t.tr.Snapshot().Get(tab.autoKey).Get()
	if err != nil || len(b) != 8 {
		return 1, err
	}
	return binary.BigEndian.Uint64(b), nil
}
