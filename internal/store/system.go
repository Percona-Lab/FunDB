package store

import (
	"encoding/json"
	"errors"
	"sync"

	"github.com/apple/foundationdb/bindings/go/src/fdb"

	"github.com/Percona-Lab/FunDB/internal/geo/srs"
)

// SpatialSystem is a spatial reference system that a user has defined, or a mark that one
// of those that are built in was dropped. It is at
//
//	(ks, "m", "g", SRID)    SpatialSystem (JSON)
type SpatialSystem struct {
	ID             uint32  `json:"id"`
	Name           string  `json:"name,omitempty"`
	Organization   *string `json:"organization,omitempty"`
	OrganizationID uint32  `json:"organization_id,omitempty"`
	Definition     string  `json:"definition,omitempty"`
	Description    *string `json:"description,omitempty"`
	Dropped        bool    `json:"dropped,omitempty"`

	once  sync.Once
	known any
}

// Known returns what f makes of the system. It is called once.
func (y *SpatialSystem) Known(f func() any) any {
	y.once.Do(func() { y.known = f() })
	return y.known
}

var (
	// ErrSystemExists and the others are errors about spatial reference systems.
	ErrSystemExists = errors.New("spatial reference system exists")
	ErrNoSystem     = errors.New("no such spatial reference system")
	ErrSystemUsed   = errors.New("spatial reference system is in use")
)

func (k keyspace) systems() fdb.Key         { return k.key("m", "g") }
func (k keyspace) system(id uint32) fdb.Key { return k.key("m", "g", int64(id)) }

func (c *Catalog) loadSystems(kvs []fdb.KeyValue) error {
	for _, kv := range kvs {
		y := &SpatialSystem{}
		if err := json.Unmarshal(kv.Value, y); err != nil {
			return err
		}
		if c.Systems == nil {
			c.Systems = map[uint32]*SpatialSystem{}
		}
		c.Systems[y.ID] = y
	}
	return nil
}

// HasSystem tells whether there is a spatial reference system with an SRID.
func (c *Catalog) HasSystem(id uint32) bool {
	if y := c.Systems[id]; y != nil {
		return !y.Dropped
	}
	return srs.Exists(id)
}

// uses finds out whether a column has the SRID id.
func (c *Catalog) uses(id uint32) (bool, error) {
	for _, s := range c.Schemas {
		for _, t := range s.Tables {
			if t.Rewrite != nil { // the new definition is not here
				return false, errTableBusy
			}
			for _, col := range t.Columns {
				if col.SRID != nil && *col.SRID == id {
					return true, nil
				}
			}
		}
	}
	return false, nil
}

// PutSystem stores a definition. replace allows one with the same SRID, and same tells
// whether the new one means the same, which it has to if a column uses it. check looks for
// other reasons against it.
func (d *DB) PutSystem(y *SpatialSystem, replace bool, same func(*Catalog) bool, check func(*Catalog) error) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if c.HasSystem(y.ID) {
			if !replace {
				return ErrSystemExists
			}
			if !same(c) {
				if used, err := c.uses(y.ID); err != nil {
					return err
				} else if used {
					return ErrSystemUsed
				}
			}
		}
		if err := check(c); err != nil {
			return err
		}
		b, err := json.Marshal(y)
		if err == nil {
			t.set(d.ks.system(y.ID), b)
			t.define(Definition{Kind: SystemChanged, System: y})
		}
		return err
	})
}

// DropSystem removes a definition that no column uses.
func (d *DB) DropSystem(id uint32) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		if !c.HasSystem(id) {
			return ErrNoSystem
		}
		if used, err := c.uses(id); err != nil {
			return err
		} else if used {
			return ErrSystemUsed
		}
		gone := &SpatialSystem{ID: id, Dropped: true}
		t.define(Definition{Kind: SystemChanged, System: gone})
		if !srs.Exists(id) {
			t.clear(d.ks.system(id))
			return nil
		}
		b, err := json.Marshal(gone)
		if err == nil {
			t.set(d.ks.system(id), b)
		}
		return err
	})
}

// systemsOf checks that the spatial reference systems of a definition are still there.
func (c *Catalog) systemsOf(def *Table) error {
	for _, col := range def.Columns {
		if col.SRID != nil && !col.Exact && !c.HasSystem(*col.SRID) {
			return ErrNoSystem
		}
	}
	return nil
}
