package store

import (
	"encoding/binary"
	"maps"
	"slices"
)

// Temporaries are the temporary tables of one session. Only the session knows
// their definitions; their rows are stored like those of other tables.
type Temporaries struct {
	db      *DB
	tables  map[[2]string]*Table
	dropped []*Table // still to be removed from FoundationDB

	base, view *Catalog
}

// Temporaries returns an empty set of temporary tables.
func (d *DB) Temporaries() *Temporaries {
	return &Temporaries{db: d, tables: map[[2]string]*Table{}}
}

// Table returns a temporary table, or nil.
func (x *Temporaries) Table(schema, name string) *Table { return x.tables[[2]string{schema, name}] }

// Names lists the temporary tables in a schema.
func (x *Temporaries) Names(schema string) (names []string) {
	for n := range x.tables {
		if n[0] == schema {
			names = append(names, n[1])
		}
	}
	slices.Sort(names)
	return names
}

// View returns c as the session sees it: with its temporary tables, which hide
// others of the same name.
func (x *Temporaries) View(c *Catalog) *Catalog {
	if len(x.tables) == 0 || c == nil {
		return c
	}
	if x.base == c {
		return x.view
	}
	v := &Catalog{Schemas: maps.Clone(c.Schemas), Accounts: c.Accounts, Binlog: c.Binlog, Compat: c.Compat, Dictionaries: c.Dictionaries, Systems: c.Systems, snapshots: c.snapshots, long: c.long, shared: c}
	own := map[string]bool{}
	for n, t := range x.tables {
		if !own[n[0]] {
			s := &Schema{Name: n[0], Tables: map[string]*Table{}}
			if c.Schemas[n[0]] != nil {
				o := c.Schemas[n[0]]
				s.Tables, s.Collation, s.Routines, s.Events = maps.Clone(o.Tables), o.Collation, o.Routines, o.Events
			}
			v.Schemas[n[0]], own[n[0]] = s, true
		}
		v.Schemas[n[0]].Tables[n[1]] = t
	}
	x.base, x.view = c, v
	return v
}

func (x *Temporaries) put(schema, name string, t *Table) {
	x.base, x.view = nil, nil
	if t == nil {
		delete(x.tables, [2]string{schema, name})
		return
	}
	t.Temporary = true
	t.bind(x.db.ks, schema, name)
	x.tables[[2]string{schema, name}] = t
}

// Create adds an empty table.
func (x *Temporaries) Create(schema, name string, def Table, autoStart uint64) error {
	if x.Table(schema, name) != nil {
		return ErrTableExists
	}
	err := x.db.update(func(t *Txn) error {
		if err := t.newTableID(&def); err != nil {
			return err
		}
		if autoStart > 1 {
			t.set(x.db.ks.autoIncrement(def.ID), binary.BigEndian.AppendUint64(nil, autoStart))
		}
		return nil
	})
	if err == nil {
		x.put(schema, name, &def)
	}
	return err
}

// Drop forgets a table and reports whether it existed.
func (x *Temporaries) Drop(schema, name string) bool {
	t := x.Table(schema, name)
	if t == nil {
		return false
	}
	x.dropped = append(x.dropped, t)
	x.put(schema, name, nil)
	return true
}

// Truncate replaces a table by an empty one.
func (x *Temporaries) Truncate(schema, name string) error {
	def := *x.Table(schema, name)
	x.Drop(schema, name)
	return x.Create(schema, name, def, 0)
}

// Alter is AlterTable for a temporary table.
func (x *Temporaries) Alter(schema, name string, fn func(*Table) (*Change, error)) error {
	cur := x.Table(schema, name)
	var def *Table
	err := x.db.update(func(t *Txn) error {
		ch, err := fn(cur)
		if err != nil {
			return err
		}
		def = ch.Def
		return t.change(cur, ch)
	})
	if err == nil {
		x.put(schema, name, def)
	}
	return err
}

// Rename gives a table another name.
func (x *Temporaries) Rename(r [4]string) error {
	if x.Table(r[2], r[3]) != nil {
		return ErrTableExists
	}
	def := *x.Table(r[0], r[1])
	def.Checks = RenamedChecks(def.Checks, r[1], r[3])
	x.put(r[0], r[1], nil)
	x.put(r[2], r[3], &def)
	return nil
}

// Clean removes the rows of dropped tables. No transaction that wrote to them
// may be open.
func (x *Temporaries) Clean() error {
	if len(x.dropped) == 0 {
		return nil
	}
	err := x.db.update(func(t *Txn) error {
		for _, tab := range x.dropped {
			t.clearTable(tab)
		}
		return nil
	})
	if err == nil {
		x.dropped = nil
	}
	return err
}

// Close drops all tables.
func (x *Temporaries) Close() error {
	for n := range x.tables {
		x.Drop(n[0], n[1])
	}
	return x.Clean()
}
