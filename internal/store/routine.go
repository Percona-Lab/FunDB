package store

import (
	"encoding/json"
	"errors"
	"fmt"
	"hash/fnv"
	"slices"
	"strings"
	"time"

	"github.com/apple/foundationdb/bindings/go/src/fdb/tuple"

	"github.com/Percona-Lab/FunDB/internal/fdb"
)

// Errors about stored programs.
var (
	ErrRoutineExists = errors.New("routine exists")
	ErrNoRoutine     = errors.New("no such routine")
	ErrTriggerExists = errors.New("trigger exists")
	ErrNoTrigger     = errors.New("no such trigger")
)

// Kinds of routines.
const (
	Procedure = "PROCEDURE"
	Function  = "FUNCTION"
	Library   = "LIBRARY" // of JavaScript, for routines

	Package     = "PACKAGE"
	PackageBody = "PACKAGE BODY"
)

// Routine is a stored procedure or function, or a library. Its parts are kept as
// they were written.
type Routine struct {
	Schema string `json:"-"`
	Kind   string `json:"-"`
	Name   string `json:"name"`

	Params          string    `json:"params"`
	Returns         string    `json:"returns,omitempty"`
	Characteristics string    `json:"characteristics,omitempty"`
	Body            string    `json:"body"`
	Deterministic   bool      `json:"deterministic,omitempty"`
	Access          string    `json:"access,omitempty"` // such as READS SQL DATA
	Security        string    `json:"security"`
	Comment         string    `json:"comment,omitempty"`
	Definer         string    `json:"definer"`
	Mode            string    `json:"sql_mode"`
	Collation       string    `json:"collation,omitempty"` // of the connection that created it
	Created         time.Time `json:"created"`
	Altered         time.Time `json:"altered"`

	Language  string       `json:"language,omitempty"` // "" for SQL
	Libraries []LibraryUse `json:"libraries,omitempty"`

	Closed bool `json:"-"` // the reader may know that it exists, but not its body
}

// LibraryUse is a library that a routine imports, and what it calls it if that is not
// its name.
type LibraryUse struct {
	Schema string `json:"schema"`
	Name   string `json:"name"`
	Alias  string `json:"alias,omitempty"`
}

// Version is another number after a change of the text.
func (r *Routine) Version() uint64 {
	h := fnv.New64a()
	_, _ = h.Write([]byte(r.Body))
	return h.Sum64()
}

// Trigger is run for each row that a statement changes.
type Trigger struct {
	Name      string    `json:"name"`
	Timing    string    `json:"timing"`            // BEFORE or AFTER
	Event     string    `json:"event"`             // INSERT, UPDATE or DELETE
	Columns   []string  `json:"columns,omitempty"` // of UPDATE OF
	Body      string    `json:"body"`
	Definer   string    `json:"definer"`
	Mode      string    `json:"sql_mode"`
	Collation string    `json:"collation,omitempty"`
	Created   time.Time `json:"created"`
}

func routineKey(kind, name string) string { return kind + " " + strings.ToLower(name) }

// Routine looks up a stored procedure or function, whose names ignore case.
func (c *Catalog) Routine(schema, kind, name string) *Routine {
	if s := c.Schemas[schema]; s != nil {
		return s.Routines[routineKey(kind, name)]
	}
	return nil
}

// Trigger looks up a trigger and its table.
func (c *Catalog) Trigger(schema, name string) (*Table, *Trigger) {
	if s := c.Schemas[schema]; s != nil {
		for _, t := range s.Tables {
			for _, g := range t.Triggers {
				if g.Name == name {
					return t, g
				}
			}
		}
	}
	return nil, nil
}

func (k keyspace) routines() fdb.Key { return k.key("m", "p") }
func (k keyspace) routine(schema, kind, name string) fdb.Key {
	return k.key("m", "p", schema, routineKey(kind, name))
}

func (d *DB) loadRoutines(c *Catalog, kvs []fdb.KeyValue) error {
	for _, kv := range kvs {
		t, err := tuple.Unpack(kv.Key[len(d.ks.routines()):])
		if err != nil {
			return err
		}
		schema, key := t[0].(string), t[1].(string)
		r := &Routine{Schema: schema, Kind: Procedure}
		for _, kind := range []string{Function, Package, PackageBody, Library} { // names are in lower case
			if strings.HasPrefix(key, kind+" ") {
				r.Kind = kind
			}
		}
		if err := json.Unmarshal(kv.Value, r); err != nil {
			return fmt.Errorf("definition of %s in %s: %w", key, schema, err)
		}
		s := c.Schemas[schema]
		if s == nil {
			return fmt.Errorf("%s has no schema %s", key, schema)
		}
		if s.Routines == nil {
			s.Routines = map[string]*Routine{}
		}
		s.Routines[key] = r
	}
	return nil
}

// PutRoutine creates a routine, or changes one if alter is set. The account of
// whoever creates one may use and change it.
// With replace set, there may or may not be an old one.
func (d *DB) PutRoutine(r Routine, alter, replace bool, creator AccountName) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.Schemas[r.Schema] == nil {
			return ErrNoSchema
		}
		switch old := c.Routine(r.Schema, r.Kind, r.Name); {
		case old == nil && alter && !replace:
			return ErrNoRoutine
		case old != nil && !alter && !replace:
			return ErrRoutineExists
		}
		b, err := json.Marshal(r)
		if err != nil {
			return err
		}
		if r.Kind == Package && replace {
			if err := t.dropBody(c, r.Schema, r.Name); err != nil {
				return err
			}
		}
		t.set(d.ks.routine(r.Schema, r.Kind, r.Name), b)
		t.define(Definition{Kind: RoutineCreated, Schema: r.Schema, Name: r.Name, Routine: &r, Replace: c.Routine(r.Schema, r.Kind, r.Name) != nil})
		if by := c.Account(creator); alter || by == nil || (by.Global|by.OnSchema(r.Schema))&RoutinePrivileges == RoutinePrivileges {
			return nil
		}
		return t.changeAccounts(c, func(_ *Catalog, a *Accounts) error {
			a.Edit(creator).GrantRoutine(r.Schema, r.Kind, r.Name, RoutinePrivileges)
			return nil
		})
	})
}

// DropRoutine removes a routine.
func (d *DB) DropRoutine(schema, kind, name string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		r := c.Routine(schema, kind, name)
		if r == nil {
			return ErrNoRoutine
		}
		if kind == Package {
			if err := t.dropBody(c, schema, name); err != nil {
				return err
			}
		}
		t.define(Definition{Kind: RoutineDropped, Schema: schema, Name: name, Routine: r})
		t.clear(d.ks.routine(schema, kind, name))
		return t.forgetRoutines(c, schema, routineKey(kind, name))
	})
}

// dropBody removes the body of a package, which does not stay without its
// specification or with a new one.
func (t *Txn) dropBody(c *Catalog, schema, name string) error {
	if c.Routine(schema, PackageBody, name) == nil {
		return nil
	}
	t.clear(t.db.ks.routine(schema, PackageBody, name))
	return t.forgetRoutines(c, schema, routineKey(PackageBody, name))
}

// CreateTrigger adds a trigger to a table. at gives its position among the
// others of the table, given their names.
// With replace set, it takes the place of one with the same name.
func (d *DB) CreateTrigger(schema, table string, g Trigger, replace bool, at func([]*Trigger) (int, error)) error {
	return d.changeTriggers(schema, table, func(t *Txn, c *Catalog, def *Table) error {
		replaced := false
		if tab, old := c.Trigger(schema, g.Name); old != nil {
			if !replace || tab.Name != table {
				return ErrTriggerExists
			}
			def.Triggers = slices.DeleteFunc(slices.Clone(def.Triggers), func(o *Trigger) bool { return o.Name == old.Name })
			replaced = true
		}
		i, err := at(def.Triggers)
		if err != nil {
			return err
		}
		def.Triggers = slices.Insert(slices.Clone(def.Triggers), i, &g)
		t.define(Definition{Kind: TriggerCreated, Schema: schema, Name: g.Name, Old: def, Trigger: &g, Replace: replaced})
		return nil
	})
}

// DropTrigger removes a trigger.
func (d *DB) DropTrigger(schema, name string) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		tab, g := c.Trigger(schema, name)
		if g == nil {
			return ErrNoTrigger
		}
		def := *tab
		def.Triggers = slices.DeleteFunc(slices.Clone(tab.Triggers), func(o *Trigger) bool { return o == g })
		t.define(Definition{Kind: TriggerDropped, Schema: schema, Name: name, Old: tab, Trigger: g})
		return t.putTable(schema, tab.Name, &def)
	})
}

func (d *DB) changeTriggers(schema, table string, fn func(*Txn, *Catalog, *Table) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		tab := c.Table(schema, table)
		switch {
		case tab == nil:
			return ErrNoTable
		case tab.View != nil:
			return ErrNotView
		}
		def := *tab
		if err := fn(t, c, &def); err != nil {
			return err
		}
		return t.putTable(schema, table, &def)
	})
}
