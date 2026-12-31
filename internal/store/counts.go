package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"math/rand/v2"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The number of rows of a table is kept in FoundationDB. Transactions change it
// by adding to it, which FoundationDB does without a conflict, so inserts into
// one table do not wait for each other. The number is the sum over several keys,
// of which a transaction picks one, so that no single key has to take all of it.

// Counting tells whether the number of a table's rows is known.
type Counting int

const (
	NotCounted Counting = iota // tables from before there was a count
	// CountBuilding tables have the count of the rows before some key, see
	// CountRows.
	CountBuilding
	Counted
)

const (
	countSlots = 16
	maxCounted = 20000 // rows at a time
)

func (k keyspace) counts(id int64) []byte           { return k.key("c", id) }
func (k keyspace) count(id int64, slot int) fdb.Key { return k.key("c", id, slot) }

// counted is the key up to which the rows have been counted.
func (k keyspace) counted(id int64) fdb.Key { return k.key("p", id) }

// tally is what a transaction adds to the number of a table's rows.
type tally struct {
	table *Table
	rows  int64
	// single has the rows themselves while the table is being counted.
	single []rowChange
}

// tally counts the rows that changes add or remove, or with sign -1 takes that back.
func (t *Txn) tally(changes []rowChange, sign int64) {
	for i := range changes {
		c := &changes[i]
		if c.added == 0 || c.table.Temporary || c.table.Counting == NotCounted {
			continue
		}
		at := len(t.tallies) - 1
		for at >= 0 && t.tallies[at].table != c.table {
			at--
		}
		if at < 0 {
			at = len(t.tallies)
			t.tallies = append(t.tallies, tally{table: c.table})
		}
		n := &t.tallies[at]
		if c.table.Counting == Counted {
			n.rows += sign * int64(c.added)
		} else {
			n.single = append(n.single, rowChange{table: c.table, key: c.key, added: int(sign) * c.added})
		}
	}
}

// addTallies adds them to what is stored, as part of the commit.
func (t *Txn) addTallies() error {
	for _, n := range t.tallies {
		rows := n.rows
		if len(n.single) > 0 {
			var err error
			if rows, err = t.beforeCounted(n); err != nil {
				return err
			}
		}
		if rows != 0 {
			if err := t.addCount(n.table.ID, rand.IntN(countSlots), rows); err != nil {
				return err
			}
		}
	}
	return nil
}

// beforeCounted returns by how much a transaction changes the number of the rows
// that CountRows has already seen. It is going to see the others itself, so the
// commit must fail if it does so in the meantime.
func (t *Txn) beforeCounted(n tally) (rows int64, err error) {
	end, err := t.tr.Snapshot().Get(t.db.ks.counted(n.table.ID)).Get()
	if err != nil {
		return 0, err
	}
	for _, c := range n.single {
		if bytes.Compare(c.key, end) < 0 {
			rows += int64(c.added)
		} else if err := t.tr.AddReadConflictKey(c.key); err != nil {
			return 0, err
		}
	}
	return rows, nil
}

// Count returns the number of rows that a scan of the table would find that is
// not locking. ok is false if only a scan can tell.
func (t *Txn) Count(tab *Table) (rows int64, ok bool, err error) { return t.CountOf(tab, nil) }

// CountOf is Count for some of the parts of a table, nil for all.
func (t *Txn) CountOf(tab *Table, parts []int) (rows int64, ok bool, err error) {
	if tab.Temporary || tab.Counting != Counted {
		return 0, false, nil
	}
	t.use(tab)
	view, err := t.snapshot()
	if err != nil {
		return 0, false, err
	}
	// After Refresh there is no telling which of the transaction's changes
	// make a difference to the older snapshot.
	if t.split {
		return 0, false, nil
	}
	if rows, err = t.db.stored(view, tab, parts); err != nil {
		var fe fdb.Error
		if t.tr.Kept() && errors.As(err, &fe) && fe.Code == ErrTransactionTooOld {
			return 0, false, nil // the history does not have the counts
		}
		return 0, false, err
	}
	for _, n := range t.tallies {
		if n.table.ID == tab.ID || tab.counts(n.table.ID, parts) {
			rows += n.rows
		}
	}
	return rows, true, nil
}

func (d *DB) stored(view fdb.Snapshot, tab *Table, parts []int) (rows int64, err error) {
	if tab.divided != nil {
		counts, err := d.storedParts(view, tab, parts)
		for _, n := range counts {
			rows += n
		}
		return rows, err
	}
	kvs, err := view.GetRange(prefixRange(d.ks.counts(tab.ID)), fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
	for _, kv := range kvs {
		n, err := countOf(kv.Value)
		if err != nil {
			return 0, err
		}
		rows += n
	}
	return rows, err
}

func countOf(b []byte) (int64, error) {
	if len(b) != 8 {
		return 0, errCorruptRow
	}
	return int64(binary.LittleEndian.Uint64(b)), nil
}

// CountRows makes the number of rows known for a table from before there was
// one. The table stays readable and writable. Those with partitions always have it.
func (d *DB) CountRows(schema, name string) error {
	var tableID int64
	err := d.alter(schema, name, 0, func(t *Txn, def *Table) error {
		if tableID = def.ID; def.Counting == Counted {
			return errCounted
		}
		// Also if it is being counted: whoever did that may have stopped.
		def.Counting = CountBuilding
		t.set(d.ks.counted(def.ID), prefixRange(def.rowPrefix).Begin.FDBKey())
		return t.clearEach(prefixRange(d.ks.counts(def.ID)))
	})
	if err == errCounted {
		return nil
	} else if err != nil {
		return err
	}
	limit := maxCounted
	for done := false; !done; {
		attempts := 0
		err := d.update(func(t *Txn) error {
			if attempts++; attempts > 1 {
				limit = max(limit/2, minBackfill)
			}
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			tab := c.Table(schema, name)
			if tab == nil || tab.ID != tableID {
				return ErrTableChanged
			}
			if tab.Counting == Counted { // by somebody else
				done = true
				return nil
			}
			t.use(tab)
			if err := t.KeepReads(); err != nil {
				return err
			}
			r := prefixRange(tab.rowPrefix)
			from, err := t.tr.Get(d.ks.counted(tableID)).Get()
			if err != nil {
				return err
			}
			if from != nil {
				r.Begin = fdb.Key(from)
			}
			kvs, err := t.tr.GetRange(r, fdb.RangeOptions{Limit: limit, Mode: fdb.StreamingModeWantAll}).GetSliceWithError()
			if err != nil {
				return err
			}
			to := r.End.FDBKey()
			if done = len(kvs) < limit; !done {
				to = after(kvs[len(kvs)-1].Key)
			}
			// See beforeCounted.
			if err := t.tr.AddWriteConflictRange(fdb.KeyRange{Begin: r.Begin, End: to}); err != nil {
				return err
			}
			t.set(d.ks.counted(tableID), to)
			return t.addCount(tableID, 0, int64(len(kvs)))
		})
		if err != nil {
			return err
		}
		if attempts == 1 {
			limit = min(limit*2, maxCounted)
		}
	}
	return d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
		if def.Counting == CountBuilding {
			// If it was started again in the meantime, that one goes on.
			end, err := t.tr.Get(d.ks.counted(tableID)).Get()
			if err != nil || !bytes.Equal(end, prefixRange(def.rowPrefix).End.FDBKey()) {
				return err
			}
			def.Counting = Counted
			t.clear(d.ks.counted(tableID))
		}
		return nil
	})
}

// Uncount turns a table into one from before rows were counted, for tests.
func (d *DB) Uncount(schema, name string) error {
	return d.alter(schema, name, 0, func(t *Txn, def *Table) error {
		def.Counting = NotCounted
		return t.clearEach(prefixRange(d.ks.counts(def.ID)))
	})
}

var errCounted = errors.New("the rows are counted already")

// added tells whether a write adds a row (1), removes one (-1) or neither.
func added(old, row Row) int {
	switch {
	case old == nil && row != nil:
		return 1
	case old != nil && row == nil:
		return -1
	}
	return 0
}

// checkCount compares the stored number of rows with the real one.
func (t *Txn) checkCount(tab *Table, rows int) (bad []Violation, err error) {
	n, ok, err := t.Count(tab)
	if ok && n != int64(rows) {
		bad = append(bad, Violation(fmt.Sprintf("the table has %d rows, but its count is %d", rows, n)))
	}
	return bad, err
}
