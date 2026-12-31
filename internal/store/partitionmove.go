package store

import (
	"bytes"
	"encoding/binary"
	"errors"
	"slices"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// PartMove has a partition and a table change places, or makes one of them the other. No
// row is copied: the definitions exchange the ids that their keys have.
type PartMove struct {
	// Part is the partition of the table, or of Def if a table becomes a partition.
	Part int
	// Def is the new definition of the partitioned table if it gets or loses a partition.
	Def *Table
	// Table is the definition for a partition that becomes a table.
	Table *Table
	// Check, if not nil, is what all rows of the table have to pass first, and CheckPart
	// those of the partition.
	Check, CheckPart func(Row) error
	// Unchecked tells that there was no check.
	Unchecked bool
	// Clause is the change as part of ALTER TABLE, for the binary log. If a partition
	// becomes a table or the reverse, it is EXCHANGE PARTITION with an empty one, and Other
	// drops or adds the partition.
	Clause, Other string
}

// MovePartition does what plan says, given a partitioned table and another one, which is
// nil if it does not exist.
func (d *DB) MovePartition(whole, other [2]string, plan func(whole, other *Table) (*PartMove, error)) error {
	var checks []*rewriter // of the table and of the partition
	err := d.ddl(func(t *Txn, c *Catalog) error {
		checks = nil
		w, o := c.Table(whole[0], whole[1]), c.Table(other[0], other[1])
		m, err := plan(w, o)
		if err != nil {
			return err
		}
		if m.Check != nil {
			checks = append(checks, &rewriter{d: d, check: m.Check, old: o, ranges: o.rowRanges()})
		}
		if m.CheckPart != nil {
			leaf := w.Leaves()[m.Part]
			checks = append(checks, &rewriter{d: d, check: m.CheckPart, old: w, ranges: leaf.rowRanges(), from: idRuns([]int64{leaf.ID})})
		}
		if checks != nil {
			return nil
		}
		return t.movePartition(w, o, m, other)
	})
	if err != nil || checks == nil {
		return err
	}
	// The rows are checked while the tables stay in use, in the same way as they are
	// rewritten: those that change in the meantime are checked again.
	err = d.quiet().ddl(func(t *Txn, c *Catalog) error {
		for _, w := range checks {
			cur := c.byID(w.old.ID)
			if cur == nil {
				return ErrTableChanged
			}
			if cur.Rewrite != nil || cur.building() {
				return errTableBusy
			}
			job, err := t.allocateIDs(1)
			if err != nil {
				return err
			}
			w.new = &Table{ID: job}
			if w.old, err = t.remark(cur, &Rewrite{ID: job, From: w.from}); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return err
	}
	if err = d.finishChecks(checks, func(t *Txn, c *Catalog) error {
		w, o := c.Table(whole[0], whole[1]), c.Table(other[0], other[1])
		m, err := plan(w, o)
		if err != nil {
			return err
		}
		return t.movePartition(w, o, m, other)
	}); err != nil {
		for _, w := range checks {
			_ = d.abandon(w.old.ID, w.new.ID)
		}
	}
	return err
}

func (t *Txn) movePartition(w, o *Table, m *PartMove, other [2]string) error {
	if w.building() || w.Rewrite != nil && !t.working || o != nil && (o.building() || o.Rewrite != nil && !t.working) {
		return errTableBusy
	}
	if w.LogCopy == LogCopying || o != nil && (o.LogCopy == LogCopying || (o.LogCopy == LogWaiting) != (w.LogCopy == LogWaiting)) {
		return ErrLogCopying
	}
	def := *w
	if m.Def != nil {
		def = *m.Def
	}
	def.Partitioning, def.Rewrite = def.Partitioning.Copy(), nil
	nextColumn, nextIndex := w.nextColumn(), w.NextIndexID
	if o != nil {
		nextColumn, nextIndex = max(nextColumn, o.nextColumn()), max(nextIndex, o.NextIndexID)
	}
	def.NextColumnID, def.NextIndexID = nextColumn, nextIndex
	next, err := t.nextOfBoth(w, o)
	if err != nil {
		return err
	}
	// The table gets another id for its counters. Servers may have reserved values of the
	// old ones that rows of the new partition have already.
	if err := t.renew(&def); err != nil {
		return err
	}
	t.clearID(w.ID)
	t.countFrom(def.ID, next)
	var table *Table
	if m.Def == nil || m.Table != nil { // the partition becomes a table
		leaf := w.Leaves()[m.Part]
		if m.Table != nil {
			table = m.Table.copied()
			table.Created, table.Counting = w.Created, w.Counting
		} else {
			table = o.copied()
		}
		table.adopt(leaf)
		table.NextColumnID, table.NextIndexID, table.Rewrite = nextColumn, nextIndex, nil
	}
	if m.Table == nil { // the table becomes a partition
		if o.Counting != Counted {
			return errNotCounted
		}
		p := def.Partitioning.Leaves()[m.Part]
		def.bind(t.db.ks, w.Schema, w.Name)
		p.ID, p.Layout, p.Unchecked = o.ID, layoutOf(&def, o), m.Unchecked
		for _, k := range t.counters(o.ID) {
			t.clear(k)
		}
		if table == nil {
			t.clear(t.db.ks.table(o.Schema, o.Name))
		}
	}
	altered := func(clause string) {
		t.define(Definition{Kind: TableAltered, Schema: w.Schema, Name: w.Name, Old: w, New: def.Bound(w.Schema, w.Name), Clause: clause})
	}
	switch {
	case m.Table != nil:
		if w.LogCopy != LogWaiting {
			t.define(Definition{Kind: TableCreated, Schema: other[0], Name: other[1], New: table.Bound(other[0], other[1])})
		}
		altered(m.Clause)
		altered(m.Other)
	case m.Def != nil:
		altered(m.Other)
		altered(m.Clause)
		t.define(Definition{Kind: TablesDropped, Names: [][2]string{other}})
	default:
		altered(m.Clause)
	}
	if table != nil {
		t.countFrom(table.ID, next)
		if err := t.putTable(other[0], other[1], table); err != nil {
			return err
		}
	}
	return t.putTable(w.Schema, w.Name, &def)
}

var errNotCounted = errors.New("the rows of the table have not been counted")

func (t *Table) nextColumn() int {
	next := t.NextColumnID
	for _, c := range t.Columns {
		next = max(next, c.ID+1)
	}
	return next
}

// adopt has a table use the keys of a part. Columns and indexes get the numbers that they
// have there.
func (t *Table) adopt(leaf *Table) {
	t.ID = leaf.ID
	t.Columns = slices.Clone(t.Columns)
	for i, c := range t.Columns {
		own := *c
		own.ID, own.Initial = leaf.Columns[i].ID, leaf.Columns[i].Initial
		t.Columns[i] = &own
	}
	for _, ix := range t.Indexes { // copied has made them its own
		from := leaf.Index(ix.Name)
		ix.ID, ix.Epoch = from.ID, from.Epoch
	}
}

// counters are the keys of the automatic values of a table and of its hidden key.
func (t *Txn) counters(id int64) (out [2]fdb.Key) {
	return [2]fdb.Key{t.db.ks.autoIncrement(id), t.db.ks.autoIncrement(-id)}
}

// nextOfBoth returns the automatic values from which on both tables have none, for the
// columns and the hidden keys.
func (t *Txn) nextOfBoth(w, o *Table) (next [2]uint64, err error) {
	for _, tab := range []*Table{w, o} {
		if tab == nil {
			continue
		}
		for i, k := range t.counters(tab.ID) {
			b, err := t.tr.Get(k).Get()
			if err != nil {
				return next, err
			}
			if len(b) == 8 {
				id := tab.ID
				if i == 1 {
					id = -id
				}
				next[i] = max(next[i], t.db.allocator(id).release(binary.BigEndian.Uint64(b)))
			}
		}
	}
	return next, nil
}

func (t *Txn) countFrom(id int64, next [2]uint64) {
	for i, k := range t.counters(id) {
		if next[i] > 0 {
			t.set(k, binary.BigEndian.AppendUint64(nil, next[i]))
		}
	}
}

// checkRows is what a rewriter does instead of copying rows if it only has to check them.
func (w *rewriter) checkRows(rows []oldRow) error {
	for _, r := range rows {
		if r.row != nil {
			if err := w.check(r.row); err != nil {
				return err
			}
		}
	}
	return nil
}

// finishChecks reads the rows of all jobs and calls swap in a transaction in which every
// row has passed.
func (d *DB) finishChecks(jobs []*rewriter, swap func(*Txn, *Catalog) error) error {
	for _, w := range jobs {
		if err := w.prepare(); err != nil {
			return err
		}
	}
	for _, w := range jobs {
		if err := w.close(); err != nil {
			return err
		}
	}
	for _, w := range jobs {
		for n := 1; n > 0; {
			var err error
			if n, err = w.catchUp(); err != nil {
				return err
			}
		}
	}
	return d.persist(func() error {
		return d.ddl(func(t *Txn, c *Catalog) error {
			for _, w := range jobs {
				cur := c.byID(w.old.ID)
				if cur == nil && (c.holder(w.old.ID) != nil || w.from != nil && c.byID(w.from[0][0]) != nil) {
					return nil // the last attempt has succeeded after all
				}
				if cur == nil || !bytes.Equal(cur.encoded, w.old.encoded) {
					return ErrTableChanged
				}
				t.clearRange(prefixRange(d.ks.job(w.new.ID)))
			}
			t.working = true
			return swap(t, c)
		})
	})
}
