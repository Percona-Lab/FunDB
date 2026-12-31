package store

import (
	"bytes"
	"errors"
	"slices"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// The binary log can begin with the data that exists already, so that an empty
// MySQL server becomes a replica just by reading the log. The rows are copied in
// key order while the tables stay in use. What transactions change is logged up
// to the row that has been copied last; the copy gets to the rest later.

// LogCopy tells how much of a table or view replicas know from the log.
type LogCopy int

const (
	LogComplete LogCopy = iota
	LogWaiting          // nothing yet, not even that it exists
	LogCopying          // the rows up to a key
)

const maxLogCopy = 1 << 20 // bytes of rows in one transaction

// ErrLogCopying is returned for changes of a table that is being copied.
var ErrLogCopying = errors.New("the table is being copied to the binary log")

// errMoreParts tells that a table has got more partitions while it was copied.
var errMoreParts = errors.New("there are partitions that have not been copied")

func (k keyspace) copied(epoch, table int64) fdb.Key { return k.epoch(epoch, "c", table) }

// CopyToLog copies the tables and views that are waiting. order returns the views
// so that each follows those that it needs. progress is told how many rows are done.
func (d *DB) CopyToLog(epoch int64, order func(*Catalog, []*Table) []*Table, progress func(rows int) error) error {
	total := 0
	for {
		var tab *Table
		err := d.update(func(t *Txn) error {
			c, err := t.Catalog()
			if err != nil {
				return err
			}
			if c.Binlog.Epoch != epoch {
				return ErrLogRestart
			}
			tab = nextToCopy(c, order)
			return nil
		})
		if err != nil {
			return err
		}
		if tab == nil {
			break
		}
		if tab.View != nil {
			err = d.copyStep(epoch, tab.ID, func(t *Txn, def *Table) error {
				def.LogCopy = LogComplete
				t.define(Definition{Kind: ViewCreated, Schema: def.Schema, Name: def.Name, New: def})
				return nil
			})
		} else {
			if tab.LogCopy == LogWaiting {
				err = d.copyStep(epoch, tab.ID, func(t *Txn, def *Table) error {
					start, err := t.StoredID(def)
					if err != nil {
						return err
					}
					def.LogCopy = LogCopying
					_, r, _ := def.rowsFrom(nil)
					t.set(d.ks.copied(epoch, def.ID), r.Begin.FDBKey())
					// An index that is not complete is logged when it is.
					known := *def
					known.Indexes, known.FullText = complete(def.Indexes), complete(def.FullText)
					t.define(Definition{Kind: TableCreated, Schema: def.Schema, Name: def.Name, New: known.Bound(def.Schema, def.Name), Start: start})
					return nil
				})
			}
			for done := false; !done && err == nil; {
				var n int
				if n, done, err = d.copyRows(epoch, tab.ID); err == nil {
					total += n
					err = progress(total)
				}
			}
			if err == nil {
				err = d.copyStep(epoch, tab.ID, func(t *Txn, def *Table) error {
					if to, err := t.tr.Get(d.ks.copied(epoch, def.ID)).Get(); err != nil {
						return err
					} else if _, r, then := def.rowsFrom(to); then != nil || bytes.Compare(to, r.End.FDBKey()) < 0 {
						return errMoreParts
					}
					def.LogCopy = LogComplete
					t.clear(d.ks.copied(epoch, def.ID))
					for i, g := range def.Triggers {
						t.define(Definition{Kind: TriggerCreated, Schema: def.Schema, Name: g.Name, Old: &Table{Schema: def.Schema, Name: def.Name, Triggers: def.Triggers[:i+1]}, Trigger: g})
					}
					return nil
				})
			}
		}
		if err != nil && !errors.Is(err, ErrNoTable) && !errors.Is(err, errMoreParts) { // else it was dropped, or got partitions
			return err
		}
	}
	more := false
	err := d.quiet().ddl(func(t *Txn, c *Catalog) error {
		s := c.Binlog
		if s.Epoch != epoch {
			return ErrLogRestart
		}
		if more = nextToCopy(c, order) != nil; more {
			return nil // a view that was created in the meantime
		}
		s.Copying = false
		return t.putBinlog(s)
	})
	if err != nil || !more {
		return err
	}
	return d.CopyToLog(epoch, order, progress)
}

func nextToCopy(c *Catalog, order func(*Catalog, []*Table) []*Table) *Table {
	var views, tables []*Table
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			switch {
			case t.LogCopy == LogComplete:
			case t.View != nil:
				views = append(views, t)
			default:
				tables = append(tables, t)
			}
		}
	}
	list := tables
	if len(list) == 0 {
		list = order(c, views)
	} else {
		slices.SortFunc(list, func(a, b *Table) int { return int(a.ID - b.ID) })
	}
	if len(list) == 0 {
		return nil
	}
	return list[0]
}

// holder returns the table or the part of one that has keys with an id.
func (c *Catalog) holder(id int64) *Table {
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			if t.ID == id {
				return t
			}
			if t.divided != nil {
				if i, known := t.division().at[id]; known {
					return t.divided.leaves[i]
				}
			}
		}
	}
	return nil
}

func (c *Catalog) byID(id int64) *Table {
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			if t.ID == id {
				return t
			}
		}
	}
	return nil
}

// copyStep changes how much of a table is copied.
func (d *DB) copyStep(epoch, id int64, fn func(*Txn, *Table) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		tab := c.byID(id)
		if tab == nil {
			return ErrNoTable
		}
		if c.Binlog.Epoch != epoch {
			return ErrLogRestart
		}
		def := *tab
		if err := fn(t, &def); err != nil {
			return err
		}
		return t.putTable(tab.Schema, tab.Name, &def)
	})
}

// copyRows logs the next rows of a table as if they had just been inserted.
func (d *DB) copyRows(epoch, id int64) (n int, done bool, err error) {
	limit := maxLogCopy
	err = d.update(func(t *Txn) error {
		n, done = 0, false
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		tab := c.byID(id)
		if tab == nil || tab.LogCopy != LogCopying {
			return ErrNoTable
		}
		if c.Binlog.Epoch != epoch {
			return ErrLogRestart
		}
		t.use(tab)
		if err := t.KeepReads(); err != nil {
			return err
		}
		key := d.ks.copied(epoch, id)
		from, err := t.tr.Get(key).Get()
		if err != nil {
			return err
		}
		leaf, r, then := tab.rowsFrom(from)
		it := t.tr.GetRange(r, fdb.RangeOptions{Mode: fdb.StreamingModeWantAll}).Iterator()
		var item LogItem
		var rows rowsBuilder
		size, to := 0, r.End.FDBKey()
		plain := *tab // logged without regard to how much is copied
		for done = then == nil; it.Advance(); {
			kv, err := it.Get()
			if err != nil {
				return err
			}
			enc, err := leaf.complete(t.tr.Snapshot(), kv.Key, kv.Value)
			if err != nil {
				return err
			}
			row, err := leaf.DecodeRow(kv.Key, enc)
			if err != nil {
				return err
			}
			rows.add(&rowChange{table: &plain, key: kv.Key, row: row})
			n++
			if size += len(kv.Key) + max(len(enc), row.textBytes()); size > limit {
				done, to = false, after(kv.Key)
				break
			}
		}
		limit = max(limit/2, 1) // if this has to be done again
		// See logChanges.
		if err := t.tr.AddWriteConflictRange(fdb.KeyRange{Begin: r.Begin, End: to}); err != nil {
			return err
		}
		t.set(key, to)
		rows.close(true)
		item.Events, item.Alone = rows.events, true
		if n > 0 {
			t.ready = append(t.ready, item)
		}
		return nil
	})
	return n, done, err
}

// complete returns the indexes in list that are not being built.
func complete(list []*Index) []*Index {
	return slices.DeleteFunc(slices.Clone(list), func(x *Index) bool { return x.State == IndexBuilding })
}
