package sql

import (
	"cmp"
	"errors"
	"log/slog"
	"regexp"
	"slices"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/replication"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// After its tables were copied, a channel applies what the source has logged since the copy
// began. A piece of a table may have a change already, or that of a later one. So up to the
// position at which the copy was complete, a change does not say what to do but how the row
// is afterwards:
//
//   - A new or changed row is stored whatever is there. If another row has a unique key of
//     it, that is from an earlier or a later time and a later change will bring it again, so
//     it goes.
//   - A row that is to be deleted need not be there. What foreign keys do then, they do
//     nevertheless, as the source may not log it.
//   - A statement that defines something is not executed. Its tables are copied again.

// at returns what is known about a table, or nil if this copy has nothing to do with it.
func (k *copying) at(schema, name string) *store.CopiedTable {
	return k.tables[[2]string{schema, name}]
}

// unsettled tells whether the change of a table's definition at a position may be in the
// copy already.
func (k *copying) unsettled(schema, name string, at store.LogPlace) bool {
	if t := k.at(schema, name); t != nil {
		return t.Again || at.Compare(t.Until) <= 0
	}
	return at.Compare(k.state.First) <= 0
}

// copyRounds is how often tables are copied again because a change of a row did not fit.
const copyRounds = 10

// changeCopied is change while the copy is not complete.
func (a *applier) changeCopied(t *store.Txn, c *store.Catalog, list []rowEvent) error {
	k := a.copying
	x := a.session.execution(t, nil)
	t.Several()
	b := t.NewBatch()
	images := map[*replication.TableMapEvent]*rowImage{}
	largest := map[*store.Table]uint64{}
	// latest has how rows are to be, by their tables and keys: only the last change counts.
	type latest struct {
		*rowImage
		rows  map[string]store.Row
		keys  map[string][]store.Value
		order []string
	}
	var tables []*latest
	settle := func() error {
		for _, l := range tables {
			var rows []store.Row
			var gone []*store.Rows
			for _, key := range l.order {
				if row := l.rows[key]; row != nil {
					rows = append(rows, row)
				} else {
					gone = append(gone, t.Point(l.table, l.keys[key], store.ScanOptions{Locking: true}))
				}
			}
			for _, r := range gone {
				if old, err := r.Next(); err != nil {
					return err
				} else if old != nil {
					b.Delete(l.table, old)
				}
			}
			if len(rows) > 0 {
				if err := putRows(b, l.table, rows); err != nil {
					return err
				}
			}
			b.Flush()
		}
		tables = nil
		return nil
	}
	note := func(m *rowImage, of, row store.Row) {
		i := slices.IndexFunc(tables, func(l *latest) bool { return l.table == m.table })
		if i < 0 {
			i = len(tables)
			tables = append(tables, &latest{rowImage: m, rows: map[string]store.Row{}, keys: map[string][]store.Value{}})
		}
		l := tables[i]
		at := m.at(of)
		if _, known := l.rows[at]; !known {
			l.order = append(l.order, at)
		}
		l.rows[at], l.keys[at] = row, m.key(of, nil)
	}
	// broken is called if a change does not fit the table: it is from before a change of the
	// definition that the copy has already.
	broken := func(r rowEvent, err error) error {
		var fe fdb.Error
		if errors.As(err, &fe) || k.state.Round >= copyRounds {
			return err
		}
		slog.Info("a table has changed while it was copied", "channel", a.channel.Name, "table", string(r.table.Schema)+"."+string(r.table.Table), "error", err.Error())
		return a.copyAgain([][2]string{{string(r.table.Schema), string(r.table.Table)}})
	}
	for i := 0; i < len(list); i++ {
		r := list[i]
		schema, name := string(r.table.Schema), string(r.table.Table)
		rec := k.at(schema, name)
		if rec == nil && !k.unsettled(schema, name, r.at) || rec != nil && !rec.Again && r.at.Compare(rec.Until) > 0 { // as usual
			if err := settle(); err != nil {
				return err
			}
			n := i + 1
			for n < len(list) && list[n].table == r.table && list[n].at.Compare(r.at) >= 0 {
				n++
			}
			if err := a.changeUsual(t, c, list[i:n], nil); err != nil {
				return err
			}
			i = n - 1
			continue
		}
		if rec == nil || rec.Again {
			continue // the log has a statement about it, and then it is copied
		}
		m := images[r.table]
		if m == nil {
			var err error
			if m, err = a.image(c, r.table); err != nil {
				if err := broken(r, err); err != nil {
					return err
				}
				continue
			}
			images[r.table] = m
		}
		if !m.hasKey || rec.At != (store.LogPlace{}) { // it was read at once
			if r.at.Compare(rec.At) <= 0 {
				continue
			}
			if err := settle(); err != nil {
				return err
			}
			if err := a.changeUsual(t, c, list[i:i+1], nil); err != nil {
				return err
			}
			continue
		}
		if len(r.withoutBefore)+len(r.withoutAfter) > 0 {
			return mysql.NewError(1105, "the source has logged a change without all columns; it needs binlog_row_image=FULL while its tables are copied")
		}
		var before, after store.Row
		var err error
		if r.before != nil {
			before, err = m.row(r.before, nil)
		}
		if r.after != nil && err == nil {
			if after, err = m.row(r.after, nil); err == nil {
				after, err = m.complete(x, after, m.lacks)
			}
		}
		if err != nil {
			if err := broken(r, err); err != nil {
				return err
			}
			continue
		}
		if after != nil {
			if id := m.table.AutoIncrement(); id >= 0 && !m.lacks[id] {
				if v := after[id]; v.K == store.Uint || v.K == store.Int && v.Int() > 0 {
					largest[m.table] = max(largest[m.table], v.N)
				}
			}
		}
		if before != nil {
			if r.keys && m.leads(before, after) {
				if err := settle(); err != nil {
					return err
				}
				if err := m.program.finish(x, before, 1, false); err != nil {
					return err
				}
				w := &changer{x: x, b: b, t: m.table, kids: m.kids, catalog: c, lenient: func(kid *store.Table) bool {
					r2 := k.at(kid.Schema, kid.Name)
					return r2 != nil && (r2.Again || r.at.Compare(r2.At) <= 0)
				}}
				if err := w.follow(before, after, 0); err != nil {
					return err
				}
				b.Flush()
			}
			note(m, before, nil)
		}
		if after != nil {
			note(m, after, after)
		}
	}
	for t, id := range largest {
		if err := a.r.db.NoteID(t, id); err != nil {
			return err
		}
	}
	return settle()
}

// leads tells whether foreign keys may change other rows when old becomes row.
func (m *rowImage) leads(old, row store.Row) bool {
	return slices.ContainsFunc(m.kids, func(kid store.Child) bool {
		cols := parentColumns(m.table, kid.Key.Parent)
		key := keyOf(old, cols)
		return key != nil && (row == nil || !slices.Equal(key, keyOf(row, cols)))
	})
}

// definesTable are statements that change tables, whether or not they can be parsed.
var definesTable = regexp.MustCompile(`(?is)^\s*(/\*.*?\*/\s*)*(create|alter|drop|rename|truncate)\b[^(]*?\b(table|index)\b`)

// redefined looks whether a statement of the log concerns something whose copy may have it
// already. It notes then that this has to be copied again.
func (a *applier) redefined(schema, text string, at store.LogPlace) (bool, error) {
	k := a.copying
	var names [][2]string
	add := func(t *ast.TableName) { names = append(names, [2]string{cmp.Or(t.Schema.O, schema), t.Name.O}) }
	nodes, _, err := a.session.parser.ParseSQL(text)
	if err != nil || len(nodes) != 1 {
		if definesTable.MatchString(text) {
			return false, applyError{mysql.NewError(1105, "the source has changed a table while it was copied, with a statement that FunDB does not know: "+printable(text))}
		}
		names = append(names, others)
	} else {
		switch x := nodes[0].(type) {
		case *ast.CreateTableStmt:
			if x.TemporaryKeyword != ast.TemporaryNone {
				return true, nil
			}
			add(x.Table)
		case *ast.DropTableStmt:
			if x.TemporaryKeyword != ast.TemporaryNone {
				return true, nil
			}
			if x.IsView {
				names = append(names, others)
				break
			}
			for _, t := range x.Tables {
				add(t)
			}
		case *ast.TruncateTableStmt:
			add(x.Table)
		case *ast.CreateIndexStmt:
			add(x.Table)
		case *ast.DropIndexStmt:
			add(x.Table)
		case *ast.RenameTableStmt:
			for _, t := range x.TableToTables {
				add(t.OldTable)
				add(t.NewTable)
			}
			names = append(names, others) // it may be a view
		case *ast.AlterTableStmt:
			add(x.Table)
			for _, s := range x.Specs {
				if s.NewTable != nil && (s.Tp == ast.AlterTableRenameTable || s.Tp == ast.AlterTableExchangePartition) {
					add(s.NewTable)
				}
			}
		case *ast.CreateDatabaseStmt:
			names = k.schema(x.Name.O)
		case *ast.AlterDatabaseStmt:
			names = k.schema(cmp.Or(x.Name.O, schema))
		case *ast.DropDatabaseStmt:
			names = k.schema(x.Name.O)
		default:
			names = append(names, others)
		}
	}
	if !slices.ContainsFunc(names, func(n [2]string) bool { return k.unsettled(n[0], n[1], at) }) {
		return false, nil
	}
	slog.Info("a definition has changed while tables were copied", "channel", a.channel.Name, "statement", printable(text), "tables", len(names))
	return true, a.copyAgain(names)
}

// schema returns the tables that a copy has of one, and others.
func (k *copying) schema(name string) [][2]string {
	names := [][2]string{others}
	for n := range k.tables {
		if n[0] == name && n != others {
			names = append(names, n)
		}
	}
	return names
}

// copyAgain notes that tables have to be copied again, with those whose rows change along
// with them because of foreign keys.
func (a *applier) copyAgain(names [][2]string) error {
	k := a.copying
	return a.r.db.Update(func(t *store.Txn) error {
		if err := t.HoldClaim(&a.channel); err != nil {
			return err
		}
		c, err := t.Catalog()
		if err != nil {
			return err
		}
		names := append(slices.Clone(names), others) // triggers go along with their tables
		for i := 0; i < len(names); i++ {
			for _, kid := range c.Children(names[i][0], names[i][1]) {
				n := [2]string{kid.Table.Schema, kid.Table.Name}
				acts := func(s string) bool { return s == "CASCADE" || s == "SET NULL" }
				if (acts(kid.Key.OnDelete) || acts(kid.Key.OnUpdate)) && !slices.Contains(names, n) {
					names = append(names, n)
				}
			}
		}
		for _, n := range names {
			rec := k.tables[n]
			if rec == nil {
				rec = &store.CopiedTable{Schema: n[0], Name: n[1]}
				k.tables[n] = rec
			}
			rec.Again = true
			if err := t.PutCopied(a.channel.Name, rec); err != nil {
				return err
			}
		}
		return nil
	})
}

// copied ends the copy if everything that it can have has been applied, or has tables copied
// again.
func (a *applier) copied() error {
	k := a.copying
	if k == nil || a.inside || a.branch != nil || len(a.group)+len(a.ends) > 0 {
		return nil
	}
	pos := a.channel.Position
	if (store.LogPlace{File: pos.File, Pos: pos.Pos}).Compare(k.state.Until) < 0 && a.sent.Compare(k.state.Until) < 0 {
		return nil
	}
	next, again := k.state, false
	for _, t := range k.tables {
		again = again || t.Again
	}
	if next.Phase = store.CopyDone; again {
		next.Phase = store.CopyReads
		next.Round++
	}
	err := a.commit(pos, func(t *store.Txn) error {
		if !again {
			t.ForgetCopied(a.channel.Name)
		}
		return t.PutCopy(a.channel.Name, &next)
	})
	if err != nil {
		return err
	}
	if again {
		slog.Info("tables have changed while they were copied and are copied again", "channel", a.channel.Name)
		return errCopyAgain
	}
	a.copying = nil
	slog.Info("the copy is complete", "channel", a.channel.Name, "rows", next.Rows, "skipped", len(next.Skipped))
	a.say(func(s *store.ReplicaStatus) { s.State = waitsForEvents })
	return nil
}

const waitsForEvents = "Waiting for source to send event"

// numberRows gives rows their hidden keys.
func numberRows(db *store.DB, t *store.Table, rows []store.Row) error {
	hidden, ids := t.RowIDs()
	if auto := t.AutoIncrement(); hidden < 0 && auto >= 0 && t.Columns[auto].Hidden {
		hidden, ids = auto, t
	}
	if hidden < 0 || len(rows) == 0 {
		return nil
	}
	first, err := db.AllocateIDs(ids, uint64(len(rows)))
	if err != nil {
		return err
	}
	for i, row := range rows {
		if row[hidden], err = assign(t.Columns[hidden], store.UintValue(first+uint64(i)), 1); err != nil {
			return err
		}
	}
	return nil
}
