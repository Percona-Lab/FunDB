package store

import "errors"

// ErrNotView is returned for a table where a view is wanted, or the reverse.
var ErrNotView = errors.New("not a view")

// View is the definition of a view. Its Table has the types that the columns had
// when the view was created, but no rows.
type View struct {
	Query     string   `json:"query"`
	Schema    string   `json:"schema"` // of tables that Query names without one
	Columns   []string `json:"columns"`
	Listed    bool     `json:"listed,omitempty"` // the names were given, not taken from Query
	Algorithm string   `json:"algorithm,omitempty"`
	Security  string   `json:"security,omitempty"`
	Definer   string   `json:"definer,omitempty"`
	Collation string   `json:"collation,omitempty"` // of the connection that created it
	Check     string   `json:"check,omitempty"`     // LOCAL, CASCADED or nothing
}

// PutView creates a view, or replaces one.
func (d *DB) PutView(schema, name string, def Table, replace bool) error {
	return d.ddl(func(t *Txn, c *Catalog) error {
		s := c.Schemas[schema]
		if s == nil {
			return ErrNoSchema
		}
		switch old := s.Tables[name]; {
		case old != nil && !replace:
			return ErrTableExists
		case old != nil && old.View == nil:
			return ErrNotView
		}
		if err := t.newTableID(&def); err != nil {
			return err
		}
		if c.Binlog.Copying {
			def.LogCopy = LogWaiting // it may need tables that are not there yet
		}
		t.define(Definition{Kind: ViewCreated, Schema: schema, Name: name, New: def.Bound(schema, name)})
		return t.putTable(schema, name, &def)
	})
}

// DropViews drops the named views that exist, all or none, like DropTables. If
// one is a table, it is returned with ErrNotView.
func (d *DB) DropViews(names [][2]string, ifExists bool) (missing [][2]string, err error) {
	err = d.ddl(func(t *Txn, c *Catalog) error {
		missing = nil
		for _, n := range names {
			tab := c.Table(n[0], n[1])
			switch {
			case tab == nil:
				missing = append(missing, n)
			case tab.View == nil:
				missing = [][2]string{n}
				return ErrNotView
			}
		}
		if len(missing) > 0 && !ifExists {
			return ErrNoTable
		}
		var gone [][2]string
		for _, n := range names {
			if tab := c.Table(n[0], n[1]); tab != nil {
				t.dropTable(tab)
				gone = append(gone, n)
			}
		}
		if len(gone) > 0 {
			t.define(Definition{Kind: ViewsDropped, Names: gone})
		}
		return nil
	})
	return missing, err
}
