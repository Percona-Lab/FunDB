package sql

import (
	"cmp"
	"fmt"
	"slices"
	"strings"

	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/charset"

	"github.com/Percona-Lab/FunDB/internal/binlog"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// What the binary log says about changes of definitions is not what the client
// has written, which MySQL may not understand, but follows from what has changed.

// logged implements store.Describe.
func (s *Session) logged(d store.Definition) (out []store.Statement) {
	if s.unlogged {
		return nil
	}
	now := s.now()
	collation, zone := s.collation, "+00:00"
	add := func(schema, text string, modes uint64) {
		id := 255
		if c, err := charset.GetCollationByName(cmp.Or(collation, collationName)); err == nil && c.CharsetName == charsetName && c.ID < 2048 { // others are MariaDB's
			id = c.ID
		}
		out = append(out, store.Statement{Body: binlog.QueryBody(schema, text, modes, id, false, now.Nanosecond()/1000, zone), Server: s.source})
	}
	called := func(text string) string {
		if s.maria() {
			return calledInMySQL(text)
		}
		return text
	}
	table := func(schema, name string) string { return quoteName(schema) + "." + quoteName(name) }
	names := func(list [][2]string) string {
		var q []string
		for _, n := range list {
			q = append(q, table(n[0], n[1]))
		}
		return strings.Join(q, ", ")
	}
	plain := modeNumber(s.modes.text) &^ readingModes
	switch d.Kind {
	case store.SchemaCreated, store.SchemaAltered:
		verb := "CREATE"
		if d.Kind == store.SchemaAltered {
			verb = "ALTER"
		}
		add(d.Schema, verb+" DATABASE "+quoteName(d.Schema)+" DEFAULT CHARACTER SET "+charsetName+" COLLATE "+loggedCollation(d.Collation), plain)
	case store.SchemaDropped:
		add(d.Schema, "DROP DATABASE "+quoteName(d.Schema), plain)
	case store.TableCreated:
		if d.Replace {
			add(d.Schema, "DROP TABLE IF EXISTS "+quoteName(d.Name), plain)
		}
		if d.New.Sequence != nil {
			break
		}
		text := s.logTable(d.New)
		if d.Start > 1 && d.New.Partitioning != nil {
			text = strings.Replace(text, "\n) ENGINE=InnoDB ", fmt.Sprintf("\n) ENGINE=InnoDB AUTO_INCREMENT=%d ", d.Start), 1)
		} else if d.Start > 1 {
			text += fmt.Sprintf(" AUTO_INCREMENT=%d", d.Start)
		}
		add(d.Schema, text, plain)
	case store.TableAltered:
		old, new := forMySQL(d.Old), forMySQL(d.New)
		if d.Clause != "" {
			if old.Partitioning != nil && new.Partitioning != nil {
				add(d.Schema, "ALTER TABLE "+quoteName(d.Name)+" "+d.Clause, plain)
			}
			break
		}
		changes := strings.Join(tableChanges(s.logTable(d.Old), s.logTable(d.New), old, new), ", ")
		if divided := s.partitionChanges(old, new); divided != "" {
			changes += divided
		}
		if changes != "" {
			add(d.Schema, "ALTER TABLE "+quoteName(d.Name)+" "+strings.TrimPrefix(changes, " "), plain)
		}
	case store.SystemChanged:
		add("", systemText(d.System), plain)
	case store.TableTruncated:
		add(d.Schema, "TRUNCATE TABLE "+quoteName(d.Name), plain)
	case store.TablesDropped:
		add(d.Names[0][0], "DROP TABLE IF EXISTS "+names(d.Names), plain)
	case store.ViewsDropped:
		add(d.Names[0][0], "DROP VIEW IF EXISTS "+names(d.Names), plain)
	case store.TablesRenamed:
		var list []string
		for _, r := range d.Renames {
			list = append(list, table(r[0], r[1])+" TO "+table(r[2], r[3]))
		}
		add(d.Renames[0][0], "RENAME TABLE "+strings.Join(list, ", "), plain)
	case store.ViewCreated:
		collation = d.New.View.Collation
		add(d.Schema, strings.Replace(s.inMySQL().viewText(d.New), "CREATE ", "CREATE OR REPLACE ", 1), plain)
	case store.RoutineCreated, store.RoutineDropped:
		r := *d.Routine
		collation = r.Collation
		r.Returns = strings.Replace(r.Returns, mariaCollation, collationName, 1)
		if r.Kind == store.Function && !r.Deterministic && r.Access != "NO SQL" {
			// MySQL refuses others while it has a binary log itself. It makes no
			// difference to what the function does.
			r.Access = "READS SQL DATA"
		}
		if d.Replace || d.Kind == store.RoutineDropped {
			if text := "DROP " + r.Kind + " IF EXISTS " + quoteName(r.Name); r.Language != "" && s.global.value(logScripts).Int() == 0 {
				add(d.Schema, hidden(text), plain)
			} else {
				add(d.Schema, text, plain)
			}
		}
		if d.Kind == store.RoutineCreated {
			text, mode := called(routineText(&r)), modeNumber(r.Mode)
			if r.Language != "" {
				text, mode = s.scriptInLog(routineText(&r), &r), mode&^readingModes
			}
			add(d.Schema, text, mode)
		}
	case store.EventCreated, store.EventDropped:
		// All versions of MySQL and MariaDB understand the text for 8.0.
		collation = d.Event.Collation
		if add(d.Schema, "DROP EVENT IF EXISTS "+quoteName(d.Name), plain); d.Kind == store.EventCreated {
			if d.Event.Zone != "SYSTEM" {
				zone = d.Event.Zone
			}
			add(d.Schema, eventText(d.Event, true), modeNumber(d.Event.Mode))
		}
	case store.TriggerCreated, store.TriggerDropped:
		collation = d.Trigger.Collation
		if d.Replace || d.Kind == store.TriggerDropped {
			add(d.Schema, "DROP TRIGGER IF EXISTS "+quoteName(d.Name), plain)
		}
		if d.Kind == store.TriggerCreated {
			add(d.Schema, called(placedTriggerText(d.Old, d.Trigger)), modeNumber(d.Trigger.Mode))
		}
	}
	return out
}

// loggedCollation names a collation so that MySQL, MariaDB and FunDB each read one that they have.
func loggedCollation(c store.Collation) string {
	if like := c.InMySQL(); like != c.String() {
		return "/*!80000 " + like + " *//*M! " + c.String() + " */"
	}
	return c.String()
}

// inMySQL returns a session that shows definitions as MySQL does.
func (s *Session) inMySQL() *Session {
	return &Session{logging: true, modes: s.modes, settings: s.settings, zone: s.zone}
}

// logTable returns CREATE TABLE as MySQL needs it.
func (s *Session) logTable(t *store.Table) string {
	return strings.Replace(s.inMySQL().createTableText(forMySQL(t)), "\n) ENGINE="+engineName+" ", "\n) ENGINE=InnoDB ", 1)
}

// readingModes change how a statement is read. What the log says is written
// without them.
const readingModes = 1<<1 | 1<<2 | 1<<3 | 1<<20 | 1<<9 | 1<<13 | 1<<14 | 1<<15 // PIPES_AS_CONCAT, ANSI_QUOTES, IGNORE_SPACE, NO_BACKSLASH_ESCAPES, ORACLE and what belongs to it

func modeNumber(text string) (n uint64) {
	for _, m := range strings.Split(text, ",") {
		if i := slices.Index(modeBits[:], m); m != "" && i >= 0 {
			n |= 1 << i
		}
	}
	return n
}

// placedTriggerText puts a trigger behind the one that it follows in FunDB.
func placedTriggerText(t *store.Table, g *store.Trigger) string {
	text := triggerText(t, g)
	before := ""
	for _, o := range t.Triggers {
		if o.Name == g.Name {
			break
		}
		if o.Timing == g.Timing && o.Event == g.Event {
			before = o.Name
		}
	}
	after := " FOR EACH ROW "
	switch next := followingTrigger(t, g); {
	case before != "":
		return strings.Replace(text, after, after+"FOLLOWS "+quoteName(before)+" ", 1)
	case next != "":
		return strings.Replace(text, after, after+"PRECEDES "+quoteName(next)+" ", 1)
	}
	return text
}

// followingTrigger returns the next one with the same time and event.
func followingTrigger(t *store.Table, g *store.Trigger) string {
	seen := false
	for _, o := range t.Triggers {
		if o.Name == g.Name {
			seen = true
		} else if seen && o.Timing == g.Timing && o.Event == g.Event {
			return o.Name
		}
	}
	return ""
}

// tableChanges returns the parts of an ALTER TABLE that turns old into new, given
// CREATE TABLE for both.
func tableChanges(oldText, newText string, old, new *store.Table) (out []string) {
	a, b := tableParts(oldText), tableParts(newText)
	names := func(t *store.Table, ix *store.Index) string {
		// By number, so that renaming a column does not count.
		key := fmt.Sprint(ix.Unique, ix.Prefixes, ix.Desc, ix.Comment, t.LacksTexts(ix))
		for _, c := range ix.Include {
			key += fmt.Sprint(" +", t.Columns[c].ID)
		}
		for _, c := range ix.Columns {
			if key += fmt.Sprint(" ", t.Columns[c].ID); t.Columns[c].Hidden {
				key += t.Columns[c].Generated
			}
		}
		return key
	}
	primary := func(t *store.Table) string {
		if t.Columns[t.PrimaryKey[0]].Hidden {
			return ""
		}
		return names(t, &store.Index{Columns: t.PrimaryKey})
	}
	keyColumns := func(t *store.Table, k *store.ForeignKey) string {
		key := strings.Join([]string{k.Name, k.Schema, k.Table, strings.Join(k.Parent, "\x00"), k.OnDelete, k.OnUpdate}, "\x00")
		for _, c := range k.Columns {
			key += fmt.Sprint(" ", t.Columns[c].ID)
		}
		return key
	}
	var adds []string

	// Constraints and keys that go
	for _, k := range old.ForeignKeys {
		if !slices.ContainsFunc(new.ForeignKeys, func(o *store.ForeignKey) bool { return keyColumns(old, k) == keyColumns(new, o) }) {
			out = append(out, "DROP FOREIGN KEY "+quoteName(k.Name))
		}
	}
	for _, k := range new.ForeignKeys {
		if !slices.ContainsFunc(old.ForeignKeys, func(o *store.ForeignKey) bool { return keyColumns(new, k) == keyColumns(old, o) }) {
			adds = append(adds, "ADD "+b.named("CONSTRAINT", k.Name))
		}
	}
	for _, k := range old.Checks {
		i := slices.IndexFunc(new.Checks, func(o *store.Check) bool { return strings.EqualFold(o.Name, k.Name) && o.Expr == k.Expr })
		if i < 0 {
			out = append(out, "DROP CHECK "+quoteName(k.Name))
		} else if n := new.Checks[i]; n.NotEnforced != k.NotEnforced {
			state := " ENFORCED"
			if n.NotEnforced {
				state = " NOT ENFORCED"
			}
			adds = append(adds, "ALTER CHECK "+quoteName(k.Name)+state)
		}
	}
	for _, k := range new.Checks {
		if !slices.ContainsFunc(old.Checks, func(o *store.Check) bool { return strings.EqualFold(o.Name, k.Name) && o.Expr == k.Expr }) {
			adds = append(adds, "ADD "+b.named("CONSTRAINT", k.Name))
		}
	}
	if x, y := primary(old), primary(new); x != y {
		if x != "" {
			out = append(out, "DROP PRIMARY KEY")
		}
		if y != "" {
			adds = append(adds, "ADD "+b.primary)
		}
	}
	type key struct {
		t  *store.Table
		ix *store.Index
	}
	var keys [2][]key
	for i, t := range []*store.Table{old, new} {
		for _, ix := range slices.Concat(t.Indexes, t.FullText) {
			if ix.Name != "PRIMARY" {
				keys[i] = append(keys[i], key{t, ix})
			}
		}
	}
	fullText := func(k key) bool { return slices.Contains(k.t.FullText, k.ix) }
	same := func(k, o key) bool { return fullText(k) == fullText(o) && names(k.t, k.ix) == names(o.t, o.ix) }
	kept := map[*store.Index]bool{}
	for _, k := range keys[0] {
		i := slices.IndexFunc(keys[1], func(o key) bool { return strings.EqualFold(o.ix.Name, k.ix.Name) })
		if i >= 0 && same(k, keys[1][i]) {
			n := keys[1][i].ix
			if kept[n] = true; n.Name != k.ix.Name {
				out = append(out, "RENAME INDEX "+quoteName(k.ix.Name)+" TO "+quoteName(n.Name))
			}
			if n.Invisible != k.ix.Invisible {
				adds = append(adds, "ALTER INDEX "+quoteName(n.Name)+map[bool]string{true: " INVISIBLE", false: " VISIBLE"}[n.Invisible])
			}
			continue
		}
		if i = slices.IndexFunc(keys[1], func(o key) bool {
			return same(k, o) && !kept[o.ix] && o.ix.Invisible == k.ix.Invisible && !slices.ContainsFunc(keys[0], func(x key) bool { return strings.EqualFold(x.ix.Name, o.ix.Name) })
		}); i >= 0 {
			kept[keys[1][i].ix] = true
			out = append(out, "RENAME INDEX "+quoteName(k.ix.Name)+" TO "+quoteName(keys[1][i].ix.Name))
			continue
		}
		out = append(out, "DROP INDEX "+quoteName(k.ix.Name))
	}
	for _, k := range keys[1] {
		if !kept[k.ix] {
			adds = append(adds, "ADD "+cmp.Or(b.named("UNIQUE KEY", k.ix.Name), b.named("KEY", k.ix.Name), b.named("FULLTEXT KEY", k.ix.Name), b.named("SPATIAL KEY", k.ix.Name)))
		}
	}

	// Columns
	visible := func(t *store.Table) (list []*store.Column) {
		for _, c := range t.Columns {
			if !c.Hidden {
				list = append(list, c)
			}
		}
		return list
	}
	from, to := visible(old), visible(new)
	at := func(list []*store.Column, id int) int {
		return slices.IndexFunc(list, func(c *store.Column) bool { return c.ID == id })
	}
	var now []*store.Column // the columns while the changes take place
	for _, c := range from {
		if at(to, c.ID) < 0 {
			out = append(out, "DROP COLUMN "+quoteName(c.Name))
		} else {
			now = append(now, c)
		}
	}
	for i, c := range to {
		def := b.column(c.Name)
		was := at(from, c.ID)
		if j := at(now, c.ID); j != i { // new, or moved
			place := " FIRST"
			if i > 0 {
				place = " AFTER " + quoteName(to[i-1].Name)
			}
			if was < 0 {
				if i == len(now) {
					place = ""
				}
				out = append(out, "ADD COLUMN "+def+place)
			} else {
				out = append(out, "CHANGE COLUMN "+quoteName(from[was].Name)+" "+def+place)
				now = slices.Delete(now, j, j+1)
			}
			now = slices.Insert(now, i, c)
			continue
		}
		if a.column(from[was].Name) != def {
			out = append(out, "CHANGE COLUMN "+quoteName(from[was].Name)+" "+def)
		}
	}
	out = append(out, adds...)
	if old.Collation != new.Collation {
		out = append(out, "DEFAULT CHARACTER SET "+charsetName+" COLLATE "+loggedCollation(new.Collation))
	}
	if old.Comment != new.Comment {
		out = append(out, "COMMENT="+quoteText(new.Comment))
	}
	return out
}

// tableText are the lines of a CREATE TABLE.
type tableText struct {
	lines   []string
	primary string
}

func tableParts(text string) (t tableText) {
	begin, end := strings.Index(text, " (\n"), strings.LastIndex(text, "\n) ")
	for _, l := range splitLines(text[begin+3 : end]) {
		if l = strings.TrimPrefix(l, "  "); strings.HasPrefix(l, "PRIMARY KEY ") {
			t.primary = l
		}
		t.lines = append(t.lines, l)
	}
	return t
}

// splitLines splits the definitions in a CREATE TABLE, whose texts may contain
// line ends themselves.
func splitLines(text string) (list []string) {
	quote := byte(0)
	from := 0
	for i := 0; i < len(text); i++ {
		switch c := text[i]; {
		case quote != 0:
			if c == '\\' && quote == '\'' {
				i++
			} else if c == quote {
				quote = 0
			}
		case c == '\'' || c == '`' || c == '"':
			quote = c
		case c == ',' && i+1 < len(text) && text[i+1] == '\n':
			list = append(list, text[from:i])
			from = i + 2
		}
	}
	return append(list, text[from:])
}

func (t *tableText) named(kind, name string) string {
	for _, l := range t.lines {
		if strings.HasPrefix(l, kind+" "+quoteName(name)+" ") {
			return l
		}
	}
	return ""
}

func (t *tableText) column(name string) string {
	for _, l := range t.lines {
		if strings.HasPrefix(l, quoteName(name)+" ") {
			return l
		}
	}
	return ""
}

// orderedViews sorts views so that each follows those that it reads.
func orderedViews(c *store.Catalog, views []*store.Table) (out []*store.Table) {
	slices.SortFunc(views, func(a, b *store.Table) int { return cmp.Compare(a.ID, b.ID) })
	state := map[*store.Table]bool{}
	var visit func(v *store.Table)
	visit = func(v *store.Table) {
		if state[v] {
			return
		}
		state[v] = true
		if n, err := parser.New().ParseOneStmt(v.View.Query, "", ""); err == nil {
			names := &tableNames{}
			n.Accept(names)
			for _, x := range names.list {
				if t := c.Table(cmp.Or(x.Schema.O, v.View.Schema), x.Name.O); t != nil && slices.Contains(views, t) {
					visit(t)
				}
			}
		}
		out = append(out, v)
	}
	for _, v := range views {
		visit(v)
	}
	return out
}
