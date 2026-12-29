package store

import (
	"slices"
	"strings"
)

// ForeignKey tells that each row needs one with the same values in another
// table, unless one of them is NULL.
type ForeignKey struct {
	Name     string   `json:"name"`
	Columns  []int    `json:"columns"` // positions in Table.Columns
	Schema   string   `json:"schema"`  // of the table referred to
	Table    string   `json:"table"`
	Parent   []string `json:"parent"`              // its columns
	OnDelete string   `json:"on_delete,omitempty"` // CASCADE, SET NULL, RESTRICT, NO ACTION or nothing
	OnUpdate string   `json:"on_update,omitempty"`
}

// Child is a foreign key and the table it belongs to.
type Child struct {
	Table *Table
	Key   *ForeignKey
}

// Children returns the foreign keys that refer to a table.
func (c *Catalog) Children(schema, name string) (out []Child) {
	c = c.Shared()
	c.childOnce.Do(func() {
		c.children = map[[2]string][]Child{}
		for _, s := range c.Schemas {
			for _, t := range s.Tables {
				for _, k := range t.ForeignKeys {
					at := [2]string{k.Schema, k.Table}
					c.children[at] = append(c.children[at], Child{t, k})
				}
			}
		}
		for _, list := range c.children {
			slices.SortFunc(list, func(a, b Child) int {
				return strings.Compare(a.Table.Schema+"\x00"+a.Table.Name+"\x00"+a.Key.Name, b.Table.Schema+"\x00"+b.Table.Name+"\x00"+b.Key.Name)
			})
		}
	})
	return c.children[[2]string{schema, name}]
}

// Leading returns an index whose first columns are cols, in this order, and
// whether there is one. A nil index is the primary key.
func (t *Table) Leading(cols []int) (*Index, bool) {
	begins := func(key []int) bool { return len(key) >= len(cols) && slices.Equal(key[:len(cols)], cols) }
	if begins(t.PrimaryKey) {
		return nil, true
	}
	for _, ix := range t.Indexes {
		if ix.State == IndexPublic && len(ix.Prefixes) == 0 && begins(ix.Columns) {
			return ix, true
		}
	}
	return nil, false
}

// touch writes the definition of a table again, so that no transaction that has
// used it can commit without knowing about a new foreign key.
func (t *Txn) touch(c *Catalog, keys []*ForeignKey) error {
	for _, k := range keys {
		if tab := c.Table(k.Schema, k.Table); tab != nil {
			if err := t.putTable(k.Schema, k.Table, tab); err != nil {
				return err
			}
		}
	}
	return nil
}

// AlterForeignKeys changes the foreign keys of a table.
func (d *DB) AlterForeignKeys(schema, name string, fn func(*Txn, *Catalog, *Table) ([]*ForeignKey, error)) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		tab := c.Table(schema, name)
		if tab == nil {
			return ErrNoTable
		}
		keys, err := fn(t, c, tab)
		if err != nil {
			return err
		}
		def := *tab
		def.ForeignKeys = keys
		if err := t.touch(c, keys); err != nil {
			return err
		}
		return t.putTable(schema, name, &def)
	})
}
