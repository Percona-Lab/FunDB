package sql

import (
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// changer changes the rows of one table for a statement, together with what
// foreign keys and triggers do.
type changer struct {
	x *execution
	b *store.Batch
	t *store.Table
	// active tells that there are foreign keys or triggers. The changes then
	// go to the transaction at once, since the reads of these must see them.
	active  bool
	parents bool
	// steady tells that the statement only adds rows to a table without triggers, so that no
	// parent that it has found goes away.
	steady  bool
	kids    []store.Child
	catalog *store.Catalog
	size    int // of b, as of the last look
	// found are the parents of rows that the statement has inserted, by foreign key.
	found []map[string]bool
	// set are the assignments of the statement, for triggers with UPDATE OF.
	set []assignment
	// portion is set if only a part of the period of each row changes.
	portion *runningPortion
	// lenient is set if what foreign keys do is done again, perhaps with rows from another
	// time. They then refuse nothing. It tells which tables to leave alone.
	lenient func(*store.Table) bool
}

// maxFound is how many parents a statement remembers.
const maxFound = 10000

// parentsAtOnce is how many parents a statement looks for at the same time.
const parentsAtOnce = 1000

func (x *execution) changer(b *store.Batch, t *store.Table) (*changer, error) {
	c := &changer{x: x, b: b, t: t}
	var err error
	if c.catalog, err = x.tx.Catalog(); err != nil {
		return nil, err
	}
	if !t.Temporary && x.session.isOn("foreign_key_checks") {
		c.parents, c.kids = len(t.ForeignKeys) > 0, c.catalog.Children(t.Schema, t.Name)
	}
	c.active = len(t.Triggers) > 0 || c.parents || len(c.kids) > 0
	return c, nil
}

// replaces tells whether REPLACE leaves the row old as it is because the new one is the same.
// MySQL then counts one row instead of two. It does so only where it may change a row in place:
// if the table has a single unique key, no other table refers to it and no trigger waits for
// the DELETE.
func (c *changer) replaces(old, row store.Row) bool {
	hidden, keys := -1, 0
	if pk := c.t.PrimaryKey[0]; c.t.Columns[pk].Hidden {
		hidden = pk
	}
	if hidden < 0 {
		keys = 1
	}
	for _, ix := range c.t.Indexes {
		if ix.Unique {
			keys++
		}
	}
	if keys != 1 || c.t.Versioning != nil || len(c.kids) > 0 || c.has("BEFORE", "DELETE") || c.has("AFTER", "DELETE") {
		return false
	}
	if hidden >= 0 { // which is new each time
		row = slices.Clone(row)
		row[hidden] = old[hidden]
	}
	return slices.Equal(old, row)
}

// alone lets an INSERT keep its changes together: without triggers, references to the table
// itself and, unless it only adds rows, references of others to it, nothing that the
// statement reads depends on them.
func (c *changer) alone(adds bool) {
	if len(c.t.Triggers) > 0 || len(c.kids) > 0 && !adds {
		return
	}
	for _, k := range c.t.ForeignKeys {
		if p := c.catalog.Table(k.Schema, k.Table); p == nil || p.ID == c.t.ID {
			return
		}
	}
	c.active, c.steady = false, true
}

func (c *changer) has(timing, event string) bool {
	return slices.ContainsFunc(c.t.Triggers, func(g *store.Trigger) bool { return c.concerns(g, timing, event) })
}

// concerns tells whether a trigger runs for a row that the statement changes.
func (c *changer) concerns(g *store.Trigger, timing, event string) bool {
	if g.Timing != timing || g.Event != event {
		return false
	}
	return len(g.Columns) == 0 || slices.ContainsFunc(c.set, func(a assignment) bool {
		return slices.ContainsFunc(g.Columns, func(name string) bool { return strings.EqualFold(c.t.Columns[a.col].Name, name) })
	})
}

// fire runs the triggers for a row.
func (c *changer) fire(timing, event string, old, new store.Row) error {
	s := c.x.session
	for _, g := range c.t.Triggers {
		if !c.concerns(g, timing, event) {
			continue
		}
		p, err := s.trigger(c.t, g)
		if err != nil {
			return err
		}
		known, err := c.x.tx.Catalog()
		if err != nil {
			return err
		}
		if by, err := s.definer(known, g.Definer); err != nil {
			return err
		} else if err := by.needTable(store.TriggerPrivilege, c.t.Schema, c.t.Name); err != nil {
			return err
		}
		f := &spFrame{spProgram: p, old: old, new: new}
		f.start()
		if _, err := c.x.program(f, c.t.Schema, g.Mode, g.Definer); err != nil {
			return err
		}
	}
	return nil
}

func (s *Session) trigger(t *store.Table, g *store.Trigger) (*spProgram, error) {
	return s.programOf(g, func() (*spProgram, error) {
		p := newSpParser(s, g.Body)
		p.prog = &spProgram{name: t.Schema + "." + g.Name, kind: "TRIGGER", table: t, timing: g.Timing, event: g.Event}
		return p.prog, s.under(t.Schema, g.Mode, func() error {
			return p.parse(func() {
				p.push()
				p.body()
			})
		})
	})
}

// full fails if the statement has changed more than is allowed or the server can keep.
func (c *changer) full() error {
	n := c.b.Size() - c.size
	if c.size += n; n > 0 {
		if err := c.x.changed(c.b); err != nil {
			return err
		}
		if err := c.x.grow(n); err != nil {
			return err
		}
	}
	return c.b.Full()
}

func (c *changer) insert(row store.Row) error {
	if err := c.needParents(nil, row); err != nil {
		return err
	}
	if err := c.b.Insert(c.t, []store.Row{row}); err != nil {
		return err
	}
	if err := c.full(); err != nil || !c.active {
		return err
	}
	c.b.Flush()
	return c.fire("AFTER", "INSERT", nil, row)
}

func (c *changer) update(old, row store.Row) error {
	if err := c.needParents(old, row); err != nil {
		return err
	}
	if err := c.follow(old, row, 0); err != nil {
		return err
	}
	if err := c.b.Update(c.t, old, row); err != nil {
		return err
	}
	if err := c.full(); err != nil || !c.active {
		return err
	}
	c.b.Flush()
	return nil
}

func (c *changer) delete(row store.Row) error {
	if !c.active {
		c.b.Delete(c.t, row)
		if err := c.portion.leave(c, row); err != nil {
			return err
		}
		return c.full()
	}
	if err := c.fire("BEFORE", "DELETE", row, nil); err != nil {
		return err
	}
	if err := c.follow(row, nil, 0); err != nil {
		return err
	}
	c.b.Delete(c.t, row)
	c.b.Flush()
	if err := c.portion.leave(c, row); err != nil {
		return err
	}
	return c.fire("AFTER", "DELETE", row, nil)
}

// keyOf returns the values of columns, or nil if one of them is NULL.
func keyOf(row store.Row, cols []int) []store.Value {
	out := make([]store.Value, len(cols))
	for i, c := range cols {
		if out[i] = row[c]; out[i].IsNull() {
			return nil
		}
	}
	return out
}

func sameKey(a, b []store.Value) bool {
	return slices.EqualFunc(a, b, func(x, y store.Value) bool {
		c, err := compare(x, y)
		return err == nil && c == 0
	})
}

func parentColumns(t *store.Table, names []string) []int {
	out := make([]int, len(names))
	for i, n := range names {
		out[i] = t.Column(n)
	}
	return out
}

func foreignKeyText(k *store.ForeignKey, columns []*store.Column, schema string) string {
	var own, parent []string
	for _, c := range k.Columns {
		own = append(own, quoteName(columns[c].Name))
	}
	for _, n := range k.Parent {
		parent = append(parent, quoteName(n))
	}
	table := quoteName(k.Table)
	if k.Schema != schema {
		table = quoteName(k.Schema) + "." + table
	}
	text := "CONSTRAINT " + quoteName(k.Name) + " FOREIGN KEY (" + strings.Join(own, ", ") + ") REFERENCES " + table + " (" + strings.Join(parent, ", ") + ")"
	if k.OnDelete != "" && k.OnDelete != "NO ACTION" {
		text += " ON DELETE " + k.OnDelete
	}
	if k.OnUpdate != "" && k.OnUpdate != "NO ACTION" {
		text += " ON UPDATE " + k.OnUpdate
	}
	return text
}

func violated(code uint16, what string, t *store.Table, k *store.ForeignKey) error {
	return mysql.NewError(code, "Cannot "+what+" row: a foreign key constraint fails ("+quoteName(t.Schema)+"."+quoteName(t.Name)+", "+foreignKeyText(k, t.Columns, t.Schema)+")")
}

// needParents checks that the rows exist that row refers to.
func (c *changer) needParents(old, row store.Row) error {
	if !c.parents {
		return nil
	}
	for i, k := range c.t.ForeignKeys {
		key := keyOf(row, k.Columns)
		if key == nil || old != nil && sameKey(key, keyOf(old, k.Columns)) {
			continue
		}
		p := c.catalog.Table(k.Schema, k.Table)
		if p == nil {
			return violated(mysql.ER_NO_REFERENCED_ROW_2, "add or update a child", c.t, k)
		}
		if p.Schema == c.t.Schema && p.Name == c.t.Name && sameKey(key, keyOf(row, parentColumns(p, k.Parent))) {
			continue // refers to itself
		}
		// Only triggers could remove a parent while rows are inserted.
		var known map[string]bool
		var name []byte
		if (old == nil || c.steady) && len(c.t.Triggers) == 0 && p.ID != c.t.ID {
			if c.found == nil {
				c.found = make([]map[string]bool, len(c.t.ForeignKeys))
			}
			if known = c.found[i]; known == nil || len(known) >= maxFound {
				known = map[string]bool{}
				c.found[i] = known
			}
			for _, v := range key {
				name = appendWeight(name, v, false)
			}
			if known[string(name)] {
				continue
			}
		}
		found, err := c.x.withKey(p, parentColumns(p, k.Parent), key, 1)
		if err != nil {
			return err
		}
		if len(found) == 0 {
			return violated(mysql.ER_NO_REFERENCED_ROW_2, "add or update a child", c.t, k)
		}
		if known != nil {
			known[string(name)] = true
		}
	}
	return nil
}

// expectParents looks for the parents of all rows at once, so that needParents does not have
// to wait for each of them. It leaves those that are missing to it.
func (c *changer) expectParents(rows []store.Row) error {
	if !c.steady || !c.parents || len(rows) < 2 {
		return nil
	}
	if c.found == nil {
		c.found = make([]map[string]bool, len(c.t.ForeignKeys))
	}
	type search struct {
		name string
		rows *store.Rows
	}
	for i, k := range c.t.ForeignKeys {
		p := c.catalog.Table(k.Schema, k.Table)
		if p == nil {
			continue
		}
		cols := parentColumns(p, k.Parent)
		ix, found := p.Leading(cols)
		if !found {
			continue
		}
		known := c.found[i]
		if known == nil {
			known = map[string]bool{}
			c.found[i] = known
		}
		var open []search
		finish := func() error {
			for _, s := range open {
				row, err := s.rows.Next()
				if err != nil {
					return err
				}
				if row != nil {
					known[s.name] = true
				}
			}
			open = open[:0]
			return nil
		}
		asked := map[string]bool{}
		for _, row := range rows {
			key := keyOf(row, k.Columns)
			if key == nil {
				continue
			}
			name := rowKey(key)
			if known[name] || asked[name] {
				continue
			}
			if len(known)+len(open) >= maxFound {
				break
			}
			asked[name] = true
			vals, err := keyIn(p, cols, key)
			if err != nil {
				continue // no row can have it
			}
			o := store.ScanOptions{Locking: true, Firm: true, Limit: 1}
			if open = append(open, search{name, c.x.tx.Scan(p, ix, p.ScanRange(ix, vals, nil, nil), o)}); len(open) == parentsAtOnce {
				if err := finish(); err != nil {
					return err
				}
			}
		}
		if err := finish(); err != nil {
			return err
		}
	}
	return nil
}

// keyIn converts a key to the types of the columns of another table, which can differ in
// details such as the length.
func keyIn(t *store.Table, cols []int, key []store.Value) (vals []store.Value, err error) {
	vals = make([]store.Value, len(key))
	for i, v := range key {
		if vals[i], err = assign(t.Columns[cols[i]], v, 1); err != nil {
			return nil, err
		}
	}
	return vals, nil
}

// withKey returns up to limit rows (0: all) with the values key in cols.
func (x *execution) withKey(t *store.Table, cols []int, key []store.Value, limit int) (out []store.Row, err error) {
	vals, err := keyIn(t, cols, key)
	if err != nil {
		return nil, nil // no row can have it
	}
	ix, found := t.Leading(cols)
	o := store.ScanOptions{Locking: true, Firm: true, Limit: limit}
	r := t.ScanRange(ix, vals, nil, nil)
	if !found {
		r, o.Limit = t.ScanRange(nil, nil, nil, nil), 0
	}
	rows := x.tx.Scan(t, ix, r, o)
	for {
		row, err := rows.Next()
		if err != nil || row == nil {
			return out, err
		}
		if found || sameKey(keyOf(row, cols), vals) {
			out = append(out, row)
			if err := x.keep(row); err != nil {
				return nil, err
			}
		}
		if limit > 0 && len(out) == limit {
			return out, nil
		}
	}
}

// follow does what the foreign keys that refer to old demand when it becomes
// row or, if that is nil, is deleted.
func (c *changer) follow(old, row store.Row, depth int) error {
	if len(c.kids) == 0 {
		return nil
	}
	if depth > 15 {
		return mysql.NewError(3008, "Foreign key cascade delete/update exceeds max depth of 15.")
	}
	for _, kid := range c.kids {
		k := kid.Key
		if c.lenient != nil && c.lenient(kid.Table) {
			continue
		}
		cols := parentColumns(c.t, k.Parent)
		key := keyOf(old, cols)
		if key == nil || row != nil && slices.Equal(key, keyOf(row, cols)) {
			continue
		}
		c.b.Flush()
		rows, err := c.x.withKey(kid.Table, k.Columns, key, 0)
		if err != nil {
			return err
		}
		self := kid.Table.Schema == c.t.Schema && kid.Table.Name == c.t.Name
		if self {
			rows = slices.DeleteFunc(rows, func(r store.Row) bool { return slices.Equal(r, old) })
		}
		if len(rows) == 0 {
			continue
		}
		action := k.OnDelete
		if row != nil {
			action = k.OnUpdate
		}
		if action != "CASCADE" && action != "SET NULL" || row != nil && self {
			if c.lenient != nil {
				continue
			}
			return violated(mysql.ER_ROW_IS_REFERENCED_2, "delete or update a parent", kid.Table, k)
		}
		child, err := c.x.changer(c.b, kid.Table)
		if err != nil {
			return err
		}
		child.lenient = c.lenient
		program, err := c.x.session.programFor(kid.Table)
		if err != nil {
			return err
		}
		for _, r := range rows {
			if action == "CASCADE" && row == nil {
				if err := child.follow(r, nil, depth+1); err != nil {
					return err
				}
				child.b.Delete(kid.Table, r)
				child.b.Flush()
				continue
			}
			now := slices.Clone(r)
			for i, col := range k.Columns {
				if now[col] = (store.Value{}); action == "CASCADE" {
					if now[col], err = assign(kid.Table.Columns[col], row[cols[i]], 1); err != nil {
						return err
					}
				}
			}
			if err := program.finish(c.x, now, 1, false); err != nil {
				return err
			}
			if err := child.follow(r, now, depth+1); err != nil {
				return err
			}
			if err := child.b.Update(kid.Table, r, now); err != nil {
				return err
			}
			child.b.Flush()
		}
	}
	return nil
}

// checkNulls is for rows whose NULLs were let pass because a trigger could
// still replace them.
func checkNulls(t *store.Table, row store.Row, set []bool) error {
	for i, c := range t.Columns {
		if row[i].IsNull() && c.NotNull && c.Generated == "" && c.RowTime == "" {
			if set == nil || set[i] {
				return badNull(c)
			}
			return noDefault(c)
		}
	}
	return nil
}
