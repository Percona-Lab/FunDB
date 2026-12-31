package sql

import (
	"cmp"
	_ "embed"
	"slices"
	"strings"

	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

//go:embed information.txt
var informationText string

// informationOf has for each mode what information_schema of the real server contains.
// Tools expect its tables even if they are about something that does not exist here.
var informationOf = func() map[store.Compat]*information {
	modes := map[string]*information{}
	for _, name := range []string{"mysql97", "mysql80", "mariadb"} {
		modes[name] = &information{columns: map[string]string{}, reserved: map[string]bool{}}
	}
	var what string
	var mode *information
	for line := range strings.Lines(informationText) {
		line = strings.TrimSpace(line)
		if rest, ok := strings.CutPrefix(line, "== "); ok {
			var name string
			what, name, _ = strings.Cut(rest, " ")
			mode = modes[name]
			continue
		}
		switch what {
		case "tables":
			name, columns, _ := strings.Cut(line, " ")
			mode.columns[name] = columns
		case "words":
			for _, w := range strings.Fields(line) {
				word, reserved := strings.CutSuffix(w, "*")
				mode.words = append(mode.words, word)
				mode.reserved[word] = reserved
			}
		}
	}
	return map[store.Compat]*information{store.MySQL97: modes["mysql97"], store.MySQL80: modes["mysql80"], store.MariaDB: modes["mariadb"]}
}()

type information struct {
	columns  map[string]string // of each table
	words    []string          // of the syntax
	reserved map[string]bool   // for each word
}

// isKeyword reports whether a name is one of the words of MySQL's syntax, reserved or not.
func isKeyword(name string) bool {
	_, ok := informationOf[store.MySQL97].reserved[strings.ToUpper(name)]
	return ok
}

// systemViews lists the tables of information_schema, sorted: those of the real server
// and those that only FunDB has.
func (s *Session) systemViews() []string {
	names := sortedKeys(informationOf[s.compat].columns)
	for _, n := range ownInformation {
		if _, ok := informationOf[s.compat].columns[n]; !ok {
			names = append(names, n)
		}
	}
	slices.Sort(names)
	return names
}

var ownInformation = strings.Fields(`COMPRESSION_DICTIONARY COMPRESSION_DICTIONARY_TABLES FUNDB_ACCOUNTS FUNDB_ACCOUNT_USAGE FUNDB_BRANCHES FUNDB_EVENTS
	FUNDB_LOCK_WAITS FUNDB_PREPARED_TRANSACTIONS FUNDB_SNAPSHOTS FUNDB_STATEMENTS FUNDB_TENANTS FUNDB_TENANT_USAGE`)

// serverInformation returns the tables of information_schema that say little or nothing
// about FunDB, or nil if the mode's server does not have the table.
func (s *scope) serverInformation(name string, c *store.Catalog) *listing {
	const catalog = "def"
	of := informationOf[s.session.compat]
	columns, ok := of.columns[name]
	if !ok {
		return nil
	}
	var rows []store.Row
	add := func(vals ...any) { rows = append(rows, listed(vals...)) }
	shown := func() []*store.Table { return s.session.tablesShown(c) }
	switch name {
	case "KEYWORDS":
		for _, w := range of.words {
			if s.session.maria() {
				add(w)
			} else {
				add(w, yn01(of.reserved[w]))
			}
		}
	case "INNODB_FT_DEFAULT_STOPWORD":
		for _, w := range store.Stopwords {
			add(w)
		}
	case "SCHEMATA_EXTENSIONS":
		for _, n := range append([]string{"information_schema"}, sortedKeys(c.Schemas)...) {
			add(catalog, n, "")
		}
	case "TABLES_EXTENSIONS":
		for _, t := range shown() {
			add(catalog, t.Schema, t.Name, nil, nil)
		}
	case "COLUMNS_EXTENSIONS":
		for _, t := range shown() {
			for _, col := range t.Columns {
				if !col.Hidden {
					add(catalog, t.Schema, t.Name, col.Name, nil, nil)
				}
			}
		}
	case "TABLE_CONSTRAINTS_EXTENSIONS":
		for _, t := range shown() {
			indexParts(t, func(_ string, ix *store.Index, seq int, _ *store.Column, _ any) {
				if ix.Unique && seq == 1 {
					add(catalog, t.Schema, ix.Name, t.Name, nil, nil)
				}
			})
		}
	case "VIEW_TABLE_USAGE", "VIEW_ROUTINE_USAGE":
		for _, t := range shown() {
			if t.View == nil {
				continue
			}
			tables, routines := usedBy(s.catalog.Shared(), t.View)
			if name == "VIEW_ROUTINE_USAGE" {
				tables = routines
			}
			for _, u := range tables {
				add(catalog, t.Schema, t.Name, catalog, u[0], u[1])
			}
		}
	case "SEQUENCES":
		for _, t := range shown() {
			if q := t.Sequence; q != nil {
				add(catalog, t.Schema, t.Name, "bigint", 64, 2, 0, q.Start, q.Min, q.Max, q.Increment, yn01(q.Cycle))
			}
		}
	case "SYSTEM_VARIABLES":
		rows = s.session.describedVariables()
	case "SQL_FUNCTIONS":
		for _, n := range sortedKeys(functions) {
			add(strings.ToUpper(n))
		}
	case "SLAVE_STATUS":
		l, err := s.session.channelStatus("", false)
		if err != nil {
			return listingError(columns, err)
		}
		known := map[string]int{}
		for i, col := range l.cols {
			known[strings.NewReplacer("replica", "slave", "source", "master", "channel_name", "connection_name").Replace(strings.ToLower(col.name))] = i
		}
		list, err := l.rows(nil, nil)
		if err != nil {
			return listingError(columns, err)
		}
		for _, r := range list {
			row := make(store.Row, 0, len(columns))
			for _, col := range columnsNamed(columns) {
				if i, ok := known[strings.ToLower(col.name)]; ok {
					row = append(row, r[i])
				} else {
					row = append(row, store.Value{})
				}
			}
			rows = append(rows, row)
		}
	}
	return fixed(columns, rows)
}

func listingError(columns string, err error) *listing {
	l := fixed(columns, nil)
	l.rows = func(*execution, []bool) ([]store.Row, error) { return nil, err }
	return l
}

// describedVariables is SYSTEM_VARIABLES of MariaDB.
func (s *Session) describedVariables() (rows []store.Row) {
	global, session := s.variables(true), s.variables(false)
	for _, name := range sortedKeys(session) {
		d := sysVars[name]
		text := func(v store.Value) any {
			if v.IsNull() {
				return nil
			}
			return v.String()
		}
		var own, shared, low, high, step, list any
		scope, kind, fixed := "SESSION", "VARCHAR", "NO"
		if v, ok := global[name]; ok {
			shared = text(v)
		}
		if d.scope == 'g' {
			scope = "GLOBAL"
		} else {
			own = text(session[name])
		}
		if d.scope == 's' {
			scope = "SESSION ONLY"
		}
		usual := s.global.dflt(name)
		standard := text(usual)
		switch {
		case d.kind == 'b':
			kind, list = "BOOLEAN", "OFF,ON"
			standard = map[bool]string{true: "ON", false: "OFF"}[usual.N != 0]
		case len(d.one) > 0:
			kind, list = "ENUM", strings.Join(d.one, ",")
		case d.kind == 'n':
			kind, low, high, step = "BIGINT UNSIGNED", store.UintValue(d.low), store.UintValue(d.high), int(max(d.step, 1))
		case d.kind == 'f':
			kind = "DOUBLE"
		case usual.K == store.Int:
			kind = "BIGINT"
		}
		if d.fixed {
			fixed = "YES"
		}
		asText := func(v any) any {
			switch x := v.(type) {
			case store.Value:
				return x.String()
			case int:
				return store.IntValue(int64(x)).String()
			}
			return v
		}
		rows = append(rows, listed(strings.ToUpper(name), own, shared, nil, standard, scope, kind, "", asText(low), asText(high), asText(step), list, fixed, nil, nil))
	}
	return rows
}

// usedBy lists the tables and the functions that a view uses, by their schemas and names.
func usedBy(c *store.Catalog, v *store.View) (tables, routines [][2]string) {
	n, err := parser.New().ParseOneStmt(v.Query, "", "")
	if err != nil {
		return nil, nil
	}
	f := &usedNames{}
	n.Accept(f)
	for _, x := range f.tables {
		if t := c.Table(cmp.Or(x[0], v.Schema), x[1]); t != nil {
			tables = append(tables, [2]string{t.Schema, t.Name})
		}
	}
	for _, x := range f.routines {
		schema := cmp.Or(x[0], v.Schema)
		if c.Schemas[schema] == nil {
			continue
		}
		if r := c.Routine(schema, store.Function, x[1]); r != nil {
			routines = append(routines, [2]string{schema, r.Name})
		}
	}
	for _, list := range []*[][2]string{&tables, &routines} {
		slices.SortFunc(*list, func(a, b [2]string) int { return strings.Compare(a[0]+"\x00"+a[1], b[0]+"\x00"+b[1]) })
		*list = slices.Compact(*list)
	}
	return tables, routines
}

type usedNames struct {
	tables, routines [][2]string
	with             map[string]bool
}

func (f *usedNames) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *ast.CommonTableExpression:
		if f.with == nil {
			f.with = map[string]bool{}
		}
		f.with[x.Name.L] = true
	case *ast.TableName:
		if x.Schema.O != "" || !f.with[x.Name.L] {
			f.tables = append(f.tables, [2]string{x.Schema.O, x.Name.O})
		}
	case *ast.FuncCallExpr:
		f.routines = append(f.routines, [2]string{x.Schema.O, x.FnName.O})
	}
	return n, false
}

func (f *usedNames) Leave(n ast.Node) (ast.Node, bool) { return n, true }
