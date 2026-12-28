package store

import (
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"slices"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
)

// Errors returned by DDL operations.
var (
	ErrSchemaExists = errors.New("schema exists")
	ErrNoSchema     = errors.New("no such schema")
	ErrTableExists  = errors.New("table exists")
	ErrNoTable      = errors.New("no such table")
	ErrIndexExists  = errors.New("index exists")
	ErrNoIndex      = errors.New("no such index")
	ErrTableChanged = errors.New("table was changed by another DDL statement")
)

const (
	maxRetries = 30

	// Rows indexed per backfill transaction. Batches shrink when they
	// conflict with concurrent writers and grow again when they do not.
	minBackfill = 50
	maxBackfill = 2000
)

// update runs fn in a transaction, retrying conflicts and other transient errors.
func (d *DB) update(fn func(*Txn) error) error {
	t, err := d.Begin()
	if err != nil {
		return err
	}
	defer t.Rollback()
	for try := 1; ; try++ {
		if err = fn(t); err == nil {
			err = t.Commit()
		}
		var fe fdb.Error
		if err == nil || !errors.As(err, &fe) || fe.Code == ErrCommitUnknownResult || try == maxRetries {
			return err
		}
		if t.Retry(fe) != nil {
			return err
		}
	}
}

// ddl runs fn in a transaction that also changes the metadata version. Every
// other transaction reads that version, so writers that started under the old
// schema cannot commit after the change.
func (d *DB) ddl(fn func(*Txn, *Catalog) error) error {
	return d.update(func(t *Txn) error {
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		if err := fn(t, c); err != nil {
			return err
		}
		if t.dirty {
			// A versionstamp of 10 bytes at offset 0, then the 4-byte offset.
			t.tr.SetVersionstampedValue(metadataVersionKey, make([]byte, 14))
		}
		return nil
	})
}

func (t *Txn) putTable(schema, name string, def *Table) error {
	b, err := json.Marshal(def)
	if err != nil {
		return err
	}
	t.set(t.db.ks.table(schema, name), b)
	return nil
}

// CreateSchema creates a MySQL database.
func (d *DB) CreateSchema(name string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Schemas[name] != nil {
			return ErrSchemaExists
		}
		t.set(d.ks.schema(name), nil)
		return nil
	})
}

// DropSchema drops a database with its tables and returns how many there were.
func (d *DB) DropSchema(name string) (n int, err error) {
	err = d.ddl(func(t *Txn, c *Catalog) error {
		s := c.Schemas[name]
		if s == nil {
			return ErrNoSchema
		}
		n = len(s.Tables)
		for _, tab := range s.Tables {
			t.dropTable(tab)
		}
		t.clear(d.ks.schema(name))
		return nil
	})
	return n, err
}

// CreateTable stores def, assigning its id. autoStart > 1 sets the first
// AUTO_INCREMENT value.
func (d *DB) CreateTable(schema, name string, def Table, autoStart uint64) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		s := c.Schemas[schema]
		if s == nil {
			return ErrNoSchema
		}
		if s.Tables[name] != nil {
			return ErrTableExists
		}
		b, err := t.tr.Get(d.ks.nextID()).Get()
		if err != nil {
			return err
		}
		id := uint64(1)
		if len(b) == 8 {
			id = binary.BigEndian.Uint64(b)
		}
		t.set(d.ks.nextID(), binary.BigEndian.AppendUint64(nil, id+1))
		def.ID = int64(id)
		if autoStart > 1 {
			t.set(d.ks.autoIncrement(def.ID), binary.BigEndian.AppendUint64(nil, autoStart))
		}
		return t.putTable(schema, name, &def)
	})
}

func (t *Txn) dropTable(tab *Table) {
	ks := t.db.ks
	t.clear(ks.table(tab.Schema, tab.Name))
	t.clear(ks.autoIncrement(tab.ID))
	t.clearRange(prefixRange(ks.rows(tab.ID)))
	t.clearRange(prefixRange(ks.indexes(tab.ID)))
}

// DropTables drops the named tables that exist, all or none, and returns the
// missing ones. Unless ifExists, a missing table fails the whole call.
func (d *DB) DropTables(names [][2]string, ifExists bool) (missing [][2]string, err error) {
	err = d.ddl(func(t *Txn, c *Catalog) error {
		missing = nil
		var found []*Table
		for _, n := range names {
			if tab := c.Table(n[0], n[1]); tab != nil {
				found = append(found, tab)
			} else {
				missing = append(missing, n)
			}
		}
		if len(missing) > 0 && !ifExists {
			return ErrNoTable
		}
		for _, tab := range found {
			t.dropTable(tab)
		}
		return nil
	})
	return missing, err
}

// alter replaces the definition of the table with the given id. fn receives a
// copy whose Indexes it may modify.
func (d *DB) alter(schema, name string, id int64, fn func(*Txn, *Table) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		cur := c.Table(schema, name)
		if cur == nil {
			return ErrNoTable
		}
		if id != 0 && cur.ID != id {
			return ErrTableChanged
		}
		def := *cur
		def.Indexes = make([]*Index, len(cur.Indexes))
		for i, ix := range cur.Indexes {
			c := *ix
			def.Indexes[i] = &c
		}
		if err := fn(t, &def); err != nil {
			return err
		}
		return t.putTable(schema, name, &def)
	})
}

// CreateIndex adds an index while the table stays readable and writable:
// writers maintain the index from the first step on, then existing rows are
// indexed in small transactions, and finally the index becomes public.
func (d *DB) CreateIndex(schema, name string, tableID int64, ix Index) error {
	err := d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
		if def.Index(ix.Name) != nil {
			return ErrIndexExists
		}
		ix.ID, ix.State = def.NextIndexID, IndexBuilding
		def.NextIndexID++
		def.Indexes = append(def.Indexes, &ix)
		return nil
	})
	if err != nil {
		return err
	}
	if err = d.backfill(schema, name, tableID, ix.ID); err == nil {
		err = d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
			for _, x := range def.Indexes {
				if x.ID == ix.ID {
					x.State = IndexPublic
					return nil
				}
			}
			return ErrTableChanged
		})
	}
	if err != nil {
		if e := d.dropIndex(schema, name, tableID, ix.Name); e != nil && !errors.Is(e, ErrNoTable) &&
			!errors.Is(e, ErrNoIndex) && !errors.Is(e, ErrTableChanged) {
			err = fmt.Errorf("%w (and index %s could not be removed: %v)", err, ix.Name, e)
		}
	}
	return err
}

func (d *DB) backfill(schema, name string, tableID, indexID int64) error {
	var next fdb.Key // resume point; nil: start of table
	limit := maxBackfill
	for done := false; !done; {
		var last fdb.Key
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
			i := slices.IndexFunc(tab.Indexes, func(x *Index) bool { return x.ID == indexID })
			if i < 0 {
				return ErrTableChanged
			}
			ix := tab.Indexes[i]
			r := prefixRange(tab.rowPrefix)
			if next != nil {
				r.Begin = next
			}
			// Not a snapshot read: a concurrent write to these rows must
			// make one of the two transactions retry.
			kvs, err := t.tr.GetRange(r, fdb.RangeOptions{
				Limit: limit, Mode: fdb.StreamingModeWantAll,
			}).GetSliceWithError()
			if err != nil {
				return err
			}
			b := t.NewBatch()
			var checks []uniqueCheck
			var rows []Row
			for _, kv := range kvs {
				row, err := tab.DecodeRow(kv.Key, kv.Value)
				if err != nil {
					return err
				}
				k, v, unique := tab.indexEntry(ix, row)
				if unique {
					checks = append(checks, b.check(ix, k))
					rows = append(rows, row)
				} else {
					b.putIndex(k, v)
				}
			}
			for i, c := range checks {
				pk := packValues(nil, rows[i], tab.PrimaryKey)
				stored, seen := b.overlay[string(c.key)]
				if !seen {
					if stored, err = c.val.Get(); err != nil {
						return err
					}
				}
				// A writer may have indexed this very row already.
				if stored != nil && string(stored) != string(pk) {
					return tab.duplicate(ix, rows[i])
				}
				b.putIndex(c.key, pk)
			}
			b.Apply()
			last, done = nil, len(kvs) < limit
			if len(kvs) > 0 {
				last = appendKey(kvs[len(kvs)-1].Key, 0x00)
			}
			return nil
		})
		if err != nil {
			return err
		}
		next = last
		if attempts == 1 {
			limit = min(limit*2, maxBackfill)
		}
	}
	return nil
}

// DropIndex removes a secondary index.
func (d *DB) DropIndex(schema, name, index string) error {
	return d.dropIndex(schema, name, 0, index)
}

func (d *DB) dropIndex(schema, name string, tableID int64, index string) error {
	return d.alter(schema, name, tableID, func(t *Txn, def *Table) error {
		ix := def.Index(index)
		if ix == nil {
			return ErrNoIndex
		}
		def.Indexes = slices.DeleteFunc(def.Indexes, func(x *Index) bool { return x == ix })
		t.clearRange(prefixRange(d.ks.index(def.ID, ix.ID)))
		return nil
	})
}
