package store

import (
	"encoding/binary"
	"math"
)

// Sequence is what makes a table definition one of a sequence. The numbers that
// it hands out are counted like AUTO_INCREMENT values of the table, from 1, and
// Value turns that count into the sequence's value.
type Sequence struct {
	Origin    int64 `json:"origin"` // first value since the sequence was created or changed
	Start     int64 `json:"start"`
	Min       int64 `json:"min"`
	Max       int64 `json:"max"`
	Increment int64 `json:"increment"`
	Cache     int64 `json:"cache"` // how many values a server reserves at a time
	Cycle     bool  `json:"cycle,omitempty"`
}

// Steps is how often the sequence can go on from a value until it reaches the end.
func (q *Sequence) Steps(from int64) uint64 {
	if q.Increment > 0 {
		return (uint64(q.Max) - uint64(from)) / uint64(q.Increment)
	}
	return (uint64(from) - uint64(q.Min)) / uint64(-q.Increment)
}

// Value returns value number id, or false if the sequence has run out by then.
func (q *Sequence) Value(id uint64) (int64, bool) {
	n := id - 1
	if q.Origin >= q.Min && q.Origin <= q.Max { // or it had run out when it was changed
		first := q.Steps(q.Origin)
		if n <= first {
			return q.Origin + int64(n)*q.Increment, true
		}
		n -= first + 1
	}
	if !q.Cycle {
		return 0, false
	}
	begin := q.Min
	if q.Increment < 0 {
		begin = q.Max
	}
	if all := q.Steps(begin); all < math.MaxUint64 {
		n %= all + 1
	}
	return begin + int64(n)*q.Increment, true
}

// After returns the number of the first value that comes after v, or with
// itself set, that is not before it. It is false if v is outside the range.
func (q *Sequence) After(v int64, itself bool) (uint64, bool) {
	if v < q.Min || v > q.Max {
		return 0, false
	}
	var distance uint64
	switch {
	case q.Increment > 0 && v >= q.Origin:
		distance = uint64(v) - uint64(q.Origin)
	case q.Increment < 0 && v <= q.Origin:
		distance = uint64(q.Origin) - uint64(v)
	default:
		return 1, true
	}
	step := uint64(q.Increment)
	if q.Increment < 0 {
		step = uint64(-q.Increment)
	}
	n := distance / step
	if distance%step != 0 || !itself {
		n++
	}
	return n + 1, true
}

// AdvanceIDs makes id the next one that the table gets, on this server at once
// and on others when they have used what they reserved. It returns false if
// that one was already handed out or reserved.
func (d *DB) AdvanceIDs(t *Table, id uint64) (moved bool, err error) {
	a := d.allocator(t.ID)
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.next < a.end {
		if id < a.next {
			return false, nil
		} else if id <= a.end {
			a.next = id
			return true, nil
		}
	}
	err = d.update(func(tx *Txn) error {
		b, err := tx.tr.Get(t.autoKey).Get()
		if err != nil {
			return err
		}
		stored := uint64(1)
		if len(b) == 8 {
			stored = binary.BigEndian.Uint64(b)
		}
		if moved = id >= stored; moved {
			tx.set(t.autoKey, binary.BigEndian.AppendUint64(nil, id))
		}
		return nil
	})
	if err == nil && moved {
		a.next, a.end = 0, 0
	}
	return moved, err
}

// StoredID returns the first id that no server has reserved.
func (t *Txn) StoredID(tab *Table) (uint64, error) {
	b, err := t.tr.Snapshot().Get(tab.autoKey).Get()
	if err != nil || len(b) != 8 {
		return 1, err
	}
	return binary.BigEndian.Uint64(b), nil
}

// AlterSequence replaces the definition of a sequence, which starts counting
// anew. fn gets the first id that is still free.
func (d *DB) AlterSequence(schema, name string, fn func(old *Sequence, next uint64) (*Sequence, error)) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		cur := c.Table(schema, name)
		if cur == nil || cur.Sequence == nil {
			return ErrNoTable
		}
		b, err := t.tr.Get(cur.autoKey).Get()
		if err != nil {
			return err
		}
		next := uint64(1)
		if len(b) == 8 {
			next = binary.BigEndian.Uint64(b)
		}
		def := *cur
		if def.Sequence, err = fn(cur.Sequence, next); err != nil {
			return err
		}
		t.dropTable(cur)
		if err := t.newTableID(&def); err != nil {
			return err
		}
		return t.putTable(schema, name, &def)
	})
}

// ReplaceTable gives table from the name to and drops the table that had it.
func (d *DB) ReplaceTable(schema, from, to string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		tab, old := c.Table(schema, from), c.Table(schema, to)
		if tab == nil {
			return ErrNoTable
		}
		now := map[[2]string]*Table{{schema, from}: nil, {schema, to}: tab}
		if err := followRenames(c, [][4]string{{schema, from, schema, to}}, now); err != nil {
			return err
		}
		if old != nil {
			if old.View != nil {
				return ErrTableExists
			}
			t.dropTable(old)
			t.define(Definition{Kind: TablesDropped, Names: [][2]string{{schema, to}}})
		}
		t.define(Definition{Kind: TablesRenamed, Renames: [][4]string{{schema, from, schema, to}}})
		for n, tab := range now {
			if tab == nil {
				t.clear(d.ks.table(n[0], n[1]))
			} else if err := t.putTable(n[0], n[1], tab); err != nil {
				return err
			}
		}
		return nil
	})
}
