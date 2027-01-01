package sql

import (
	"cmp"
	"encoding/hex"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	charsetName   = "utf8mb4"
	collationName = "utf8mb4_0900_ai_ci"
	engineName    = "FoundationDB"
)

// listing is a table computed from the catalog or from settings, for SHOW and
// information_schema.
type listing struct {
	cols []sourceColumn
	rows func(x *execution, used []bool) ([]store.Row, error)
	// some returns at least the rows of the tables that wanted is true for, if the others take time to
	// compute, else nil.
	some func(x *execution, used []bool, wanted func(*store.Table) bool) ([]store.Row, error)
	like int // the column that LIKE is about
}

func textColumn(name string) sourceColumn {
	return sourceColumn{typ: typ{kind: store.String, length: 64}, name: name}
}

// columnsNamed makes text columns, and columns of integers, numbers with a fraction
// and times of names ending in #, ~ and @.
func columnsNamed(names string) (cols []sourceColumn) {
	for _, n := range strings.Fields(names) {
		name := strings.TrimRight(n, "#~@")
		c := textColumn(name)
		switch n[len(name):] {
		case "#":
			c.typ = typ{kind: store.Int}
		case "~":
			c.typ = typ{kind: store.Float}
		case "@":
			c.typ = typ{kind: store.Datetime, scale: 6}
		}
		cols = append(cols, c)
	}
	return cols
}

// fixed returns a listing of rows that are already known.
func fixed(names string, rows []store.Row) *listing {
	l := &listing{cols: columnsNamed(names), rows: func(*execution, []bool) ([]store.Row, error) { return rows, nil }}
	for i, c := range l.cols {
		for _, r := range rows {
			if c.kind == store.String {
				l.cols[i].length = max(l.cols[i].length, len(r[i].S))
			}
		}
	}
	return l
}

// listed converts strings, integers and nil.
func listed(vals ...any) store.Row {
	r := make(store.Row, len(vals))
	for i, v := range vals {
		switch x := v.(type) {
		case string:
			r[i] = store.StringValue(x)
		case int:
			r[i] = store.IntValue(int64(x))
		case int64:
			r[i] = store.IntValue(x)
		case float64:
			r[i] = store.FloatValue(x)
		case time.Time:
			r[i] = store.DatetimeValue(x, 6)
		case store.Value:
			r[i] = x
		}
	}
	return r
}

// list returns the rows of l that match the statement's LIKE, which is about one
// of the columns, and its WHERE.
func (s *Session) list(l *listing, x *ast.ShowStmt, tx *store.Txn, binary bool) (*mysql.Result, error) {
	src := &source{virtual: l.rows, cols: l.cols, used: make([]bool, len(l.cols))}
	b := &block{sources: []*source{src}, order: []int{0}}
	c := &scope{planner: &planner{session: s, catalog: &store.Catalog{}, schema: s.schema}, block: b, clause: "where clause"}
	var conds []*cond
	if x.Pattern != nil && x.Pattern.Pattern != nil {
		p, err := s.evaluate(x.Pattern.Pattern)
		if err != nil {
			return nil, err
		}
		match := store.LikePattern(p.String(), '\\', store.IgnoreCase)
		conds = append(conds, &cond{expr: &expr{typ: intType, deps: 1, src: -1, eval: func(e *env) (store.Value, error) {
			return boolean(match(e.rows[0][l.like].String())), nil
		}}})
	}
	if x.Where != nil && hasSubquery(x.Where) { // tables, too
		var (
			catalog *store.Catalog
			err     error
		)
		if tx == nil {
			if tx, catalog, err = s.snapshot(); err == nil {
				defer tx.Rollback()
			}
		} else {
			catalog, err = tx.Catalog()
		}
		if err != nil {
			return nil, toMySQL(err)
		}
		c.catalog, c.access = s.temps.View(catalog), s.accessIn(catalog)
	}
	if x.Where != nil {
		var err error
		if conds, err = c.conjuncts(conds, x.Where); err != nil {
			return nil, err
		}
	}
	if err := c.selectList([]*ast.SelectField{{WildCard: &ast.WildCardField{}}}); err != nil {
		return nil, err
	}
	b.join(conds, true)
	pl := &selectPlan{block: b}
	for _, o := range b.out {
		pl.fields = append(pl.fields, typeField(o.name, o.typ))
	}
	res, _, err := pl.run(s.execution(tx, nil), nil, binary)
	return res, toMySQL(err)
}

func (s *Session) show(x *ast.ShowStmt, binary bool) (*mysql.Result, error) {
	switch x.Tp {
	case ast.ShowWarnings, ast.ShowErrors:
		var rows []store.Row
		for _, d := range s.diag {
			if x.Tp == ast.ShowWarnings || d.level == "Error" {
				rows = append(rows, listed(d.level, int(d.code), d.message))
			}
		}
		if x.CountWarningsOrErrors {
			name := "@@session.warning_count#"
			if x.Tp == ast.ShowErrors {
				name = "@@session.error_count#"
			}
			return s.list(fixed(name, []store.Row{listed(len(rows))}), x, nil, binary)
		}
		return s.list(fixed("Level Code# Message", rows), x, nil, binary)
	case ast.ShowVariables:
		var rows []store.Row
		for name, v := range s.variables(x.GlobalScope) {
			rows = append(rows, listed(name, v.String()))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
		return s.list(fixed("Variable_name Value", rows), x, nil, binary)
	case ast.ShowStatus:
		return s.list(fixed("Variable_name Value", s.statusRows(x.GlobalScope)), x, nil, binary)
	case ast.ShowProcessList:
		return s.list(fixed("Id# User Host db Command Time# State Info", s.processes(x.Full)), x, nil, binary)
	case ast.ShowEngines:
		return s.list(fixed("Engine Support Comment Transactions XA Savepoints", []store.Row{
			listed(engineName, "DEFAULT", "Distributed key-value store", "YES", "YES", "YES")}), x, nil, binary)
	case ast.ShowOpenTables:
		return s.list(fixed("Database Table In_use# Name_locked#", nil), x, nil, binary)
	case ast.ShowPlugins:
		return s.list(fixed("Name Status Type Library License", nil), x, nil, binary)
	case ast.ShowEvents:
		return s.showEvents(x, binary)
	case ast.ShowCharset:
		return s.list(fixed("Charset Description Default_collation Maxlen#", []store.Row{
			listed(charsetName, "UTF-8 Unicode", s.defaultCollation().String(), 4)}).rename(2, "Default collation"), x, nil, binary)
	case ast.ShowCollation:
		return s.list(fixed("Collation Charset Id# Default Compiled Sortlen# Pad_attribute", s.collationRows()), x, nil, binary)
	}

	tx, c, err := s.snapshot()
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	schema := cmp.Or(x.DBName, s.schema)
	a, whole := s.accessIn(c), c
	c = a.visible(c.Shared())
	switch x.Tp {
	case ast.ShowTriggers, ast.ShowTables, ast.ShowTableStatus, ast.ShowCreateDatabase:
		if schema != "" {
			if err := a.needAny(schema); err != nil {
				return nil, err
			}
		}
	}
	switch x.Tp {
	case ast.ShowTriggers:
		if schema == "" {
			return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
		}
		return s.list(showTriggers(tablesOf(c, schema)), x, tx, binary)
	case ast.ShowProcedureStatus:
		return s.list(routineStatus(c, store.Procedure, s.compat), x, tx, binary)
	case ast.ShowFunctionStatus:
		return s.list(routineStatus(c, store.Function, s.compat), x, tx, binary)
	case ast.ShowDatabases:
		rows := []store.Row{listed("information_schema")}
		for name := range c.Schemas {
			rows = append(rows, listed(name))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
		return s.list(fixed("Database", rows), x, tx, binary)
	case ast.ShowTables, ast.ShowTableStatus:
		if schema == "" {
			return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
		}
		var views []string
		if strings.EqualFold(schema, "information_schema") {
			schema, views = "information_schema", s.systemViews()
		} else if c.Schemas[schema] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
		}
		tables := tablesOf(c, schema)
		if x.Tp == ast.ShowTableStatus {
			return s.list(tableStatus(tables), x, tx, binary)
		}
		var rows []store.Row
		if s.maria() { // the temporary ones first
			for _, name := range s.temps.Names(schema) {
				if rows = append(rows, listed(name)); x.Full {
					rows[len(rows)-1] = listed(name, "TEMPORARY TABLE")
				}
			}
		}
		for _, t := range tables {
			rows = append(rows, listed(t.Name))
			if x.Full {
				kind := "BASE TABLE"
				if t.View != nil {
					kind = "VIEW"
				} else if t.Sequence != nil {
					kind = "SEQUENCE"
				}
				rows[len(rows)-1] = listed(t.Name, kind)
			}
		}
		for _, v := range views {
			if rows = append(rows, listed(v)); x.Full {
				rows[len(rows)-1] = listed(v, "SYSTEM VIEW")
			}
		}
		names, title := "name", "Tables_in_"+schema
		if x.Pattern != nil && x.Pattern.Pattern != nil {
			p, err := s.evaluate(x.Pattern.Pattern)
			if err != nil {
				return nil, err
			}
			if views != nil && !s.maria() {
				p = store.StringValue(strings.ToUpper(p.String()))
			}
			title += " (" + p.String() + ")"
		}
		if x.Full {
			names += " Table_type"
		}
		return s.list(fixed(names, rows).rename(0, title), x, tx, binary)
	case ast.ShowCreateDatabase:
		if c.Schemas[x.DBName] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, x.DBName)
		}
		return s.list(fixed("Database Create", []store.Row{listed(x.DBName, s.quotesOf("CREATE DATABASE "+quoteName(x.DBName)+
			s.databaseText(c.Schemas[x.DBName].Collation)))}).rename(1, "Create Database"), x, tx, binary)
	case ast.ShowCreateTable, ast.ShowCreateView, ast.ShowCreateSequence, ast.ShowColumns, ast.ShowIndex:
		name := *x.Table
		if name.Schema.O == "" {
			name.Schema = ast.NewCIStr(schema)
		}
		t, err := (&planner{catalog: s.temps.View(whole.Shared()), schema: s.schema}).resolve(&name)
		if err != nil {
			if x.Tp == ast.ShowCreateTable || x.Tp == ast.ShowCreateView {
				if have, _ := a.table(name.Schema.O, name.Name.O); have&store.TablePrivileges == 0 {
					return nil, a.deniedTable("SHOW", name.Name.O)
				}
			}
			return nil, cmp.Or(a.guard(name.Schema.O, name.Name.O, nil).need(store.Select), err)
		}
		if g := a.guard(t.Schema, t.Name, t); g != nil {
			full := g.all&store.TablePrivileges != 0
			isCreate := x.Tp == ast.ShowCreateTable || x.Tp == ast.ShowCreateView
			switch t = a.shownTable(t); {
			case isCreate && !full:
				return nil, a.deniedTable("SHOW", name.Name.O)
			case t == nil:
				return nil, a.deniedTable("SELECT", name.Name.O)
			case isCreate && t.View != nil && g.all&(store.ShowView|store.Select) != store.ShowView|store.Select:
				return nil, a.deniedTable(((store.ShowView | store.Select) &^ g.all).String(), name.Name.O)
			}
		}
		if t.View == nil && !s.isOn("show_gipk_in_create_table_and_information_schema") {
			t = withoutGenerated(t)
		}
		switch x.Tp {
		case ast.ShowCreateTable, ast.ShowCreateView, ast.ShowCreateSequence:
			if t.View != nil {
				l := fixed("View Create character_set_client collation_connection", []store.Row{listed(t.Name, s.shownFor(s.viewText(t)), charsetName, cmp.Or(t.View.Collation, collationName))})
				return s.list(l.rename(1, "Create View"), x, tx, binary)
			}
			if t.Sequence != nil {
				return s.list(fixed("Table Create", []store.Row{listed(t.Name, s.shownFor(s.sequenceText(t)))}).rename(1, "Create Table"), x, tx, binary)
			}
			if x.Tp == ast.ShowCreateSequence {
				return nil, mysql.NewError(4089, "'"+t.Schema+"."+t.Name+"' is not a SEQUENCE")
			}
			if x.Tp == ast.ShowCreateView {
				return nil, mysql.NewError(mysql.ER_WRONG_OBJECT, "'"+t.Schema+"."+t.Name+"' is not VIEW")
			}
			return s.list(fixed("Table Create", []store.Row{listed(t.Name, s.shownFor(s.createTableText(t)))}).rename(1, "Create Table"), x, tx, binary)
		case ast.ShowIndex:
			return s.list(s.showIndexes(t), x, tx, binary)
		}
		return s.list(s.showColumns(t, x, a), x, tx, binary)
	}
	return nil, unsupported("this SHOW statement")
}

func (l *listing) rename(i int, name string) *listing {
	l.cols[i].name = name
	return l
}

// tablesShown lists all tables as information_schema shows them.
func (s *Session) tablesShown(c *store.Catalog) []*store.Table {
	out := tablesOf(c, "")
	if !s.isOn("show_gipk_in_create_table_and_information_schema") {
		for i, t := range out {
			if t.View == nil {
				out[i] = withoutGenerated(t)
			}
		}
	}
	return out
}

func tablesOf(c *store.Catalog, schema string) (out []*store.Table) {
	for name, s := range c.Schemas {
		if schema != "" && name != schema {
			continue
		}
		for _, t := range s.Tables {
			out = append(out, t)
		}
	}
	slices.SortFunc(out, func(a, b *store.Table) int {
		return cmp.Or(strings.Compare(a.Schema, b.Schema), strings.Compare(a.Name, b.Name))
	})
	return out
}

func (s *Session) collationRows() (rows []store.Row) {
	own := s.defaultCollation()
	for _, c := range store.Collations() {
		isDefault, pad, weights := "", "NO PAD", 0
		if c == own {
			isDefault = "Yes"
		}
		if c == store.BinaryPad || c == store.Binary {
			weights = 1
		}
		if c == store.BinaryPad || c == store.IgnoreCasePad {
			pad = "PAD SPACE"
		}
		rows = append(rows, listed(c.String(), charsetName, c.ID(), isDefault, "Yes", weights, pad))
	}
	slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
	return rows
}

func columnTypeName(c *store.Column) string {
	if c.Type.IsInteger() && c.Display > 0 && !c.ZeroFill && (c.Type != store.TinyInt || c.Display != 1 || c.Unsigned) { // MySQL no longer shows it
		own := *c
		own.Display = 0
		c = &own
	}
	return fullTypeName(c)
}

func fullTypeName(c *store.Column) string {
	name := string(c.Type)
	switch {
	case c.Type == store.DecimalType:
		name += fmt.Sprintf("(%d,%d)", c.Length, c.Scale)
	case c.Type == store.Char || c.Type == store.Varchar:
		if c.Binary {
			name = map[store.ColumnType]string{store.Char: "binary", store.Varchar: "varbinary"}[c.Type]
		}
		name += fmt.Sprintf("(%d)", c.Length)
	case c.Type == store.Text:
		name = textTypeName(c)
	case c.Type == store.GeometryType:
		return geometryName(c, c.Exact)
	case c.Type == store.VectorType:
		return fmt.Sprintf("vector(%d)", c.Length)
	case (c.Type.IsTime() || c.Type == store.TimeType) && c.Scale > 0:
		name += fmt.Sprintf("(%d)", c.Scale)
	case c.Type.IsFloat() && c.Length > 0:
		name += fmt.Sprintf("(%d,%d)", c.Length, c.Scale)
	case c.Type == store.BitType:
		return fmt.Sprintf("bit(%d)", c.Length)
	case c.Type == store.YearType:
		return name
	case c.Type.IsList():
		var q []string
		for _, m := range c.Members {
			q = append(q, quoteText(m))
		}
		name += "(" + strings.Join(q, ",") + ")"
	case c.Type.IsInteger() && c.Display > 0:
		name += fmt.Sprintf("(%d)", c.Display)
	}
	if c.Unsigned {
		name += " unsigned"
	}
	if c.ZeroFill {
		name += " zerofill"
	}
	return name
}

func textTypeName(c *store.Column) string {
	for _, t := range textSizes {
		if c.Length <= t.size {
			if c.Binary {
				return strings.Replace(t.name, "text", "blob", 1)
			}
			return t.name
		}
	}
	return "longtext"
}

func currentTimestampText(c *store.Column) string {
	if c.Scale > 0 {
		return fmt.Sprintf("CURRENT_TIMESTAMP(%d)", c.Scale)
	}
	return "CURRENT_TIMESTAMP"
}

// ignoredKeys turns the column at of a listing, if an index is visible, into
// MariaDB's about whether it is ignored.
func ignoredKeys(rows []store.Row, at int) []store.Row {
	for i, r := range rows {
		rows[i] = append(slices.Clone(r[:at]), store.StringValue(yesNo(r[at].S == "NO")))
	}
	return rows
}

// databaseText is the end of CREATE DATABASE.
func (s *Session) databaseText(c store.Collation) string {
	text := "DEFAULT CHARACTER SET " + charsetName + " COLLATE " + c.String()
	if s.maria() {
		return " /*!40100 " + text + " */"
	}
	return " /*!40100 " + text + " */ /*!80016 DEFAULT ENCRYPTION='N' */"
}

func (s *Session) columnDefault(c *store.Column) any {
	switch {
	case c.DefaultNow:
		return s.nowText(c)
	case c.DefaultExpr != "" && s.maria():
		return s.defaultExpression(c.DefaultExpr)
	case c.DefaultExpr != "":
		return c.DefaultExpr
	case c.Default != nil && !c.Default.IsNull():
		return s.defaultText(c)
	}
	return nil
}

// quotedDefault is columnDefault for information_schema, where MariaDB's are
// as in CREATE TABLE.
func (s *Session) quotedDefault(c *store.Column) any {
	if s.maria() && c.Generated == "" {
		if text := s.defaultClause(c); text != "" {
			return text
		} else if !c.NotNull {
			return "NULL"
		}
	}
	return s.columnDefault(c)
}

// defaultClause is what CREATE TABLE has after DEFAULT, if it is not NULL.
func (s *Session) defaultClause(c *store.Column) string {
	switch {
	case c.DefaultExpr != "":
		return s.defaultExpression(c.DefaultExpr)
	case c.DefaultNow:
		return s.nowText(c)
	case c.Default == nil || c.Default.IsNull():
		return ""
	}
	text := s.defaultText(c)
	if number := c.Type.IsInteger() || c.Type.IsFloat() || c.Type == store.DecimalType || c.Type == store.YearType; c.Type == store.BitType || number && s.maria() {
		return text
	}
	if c.Type == store.VectorType {
		return "x'" + strings.ToUpper(hex.EncodeToString([]byte(text))) + "'"
	}
	return quoteText(text)
}

// defaultText returns a constant default as it is shown.
func (s *Session) defaultText(c *store.Column) string {
	v := *c.Default
	if c.Type == store.TimestampType {
		v = s.local(v)
	}
	text := v.String()
	switch {
	case c.Type == store.BitType:
		return "b'" + strconv.FormatUint(c.Default.N, 2) + "'"
	case c.Type == store.YearType:
		return fmt.Sprintf("%04d", c.Default.N)
	case c.ZeroFill && len(text) < c.Display:
		return strings.Repeat("0", c.Display-len(text)) + text
	case c.Binary && c.Type == store.Char:
		return strings.TrimRight(text, "\x00")
	}
	return text
}

func (s *Session) columnExtra(c *store.Column) string {
	var extra []string
	if c.AutoInc {
		extra = append(extra, "auto_increment")
	}
	if (c.DefaultNow || c.DefaultExpr != "") && !s.maria() {
		extra = append(extra, "DEFAULT_GENERATED")
	}
	if c.UpdateNow {
		extra = append(extra, "on update "+s.nowText(c))
	}
	if c.RowTime != "" {
		extra = append(extra, "STORED GENERATED")
	}
	if c.Generated != "" {
		extra = append(extra, map[bool]string{true: "STORED GENERATED", false: "VIRTUAL GENERATED"}[c.Stored])
	}
	if c.Invisible {
		extra = append(extra, "INVISIBLE")
	}
	if c.Unversioned {
		extra = append(extra, "WITHOUT SYSTEM VERSIONING")
	}
	if s.maria() {
		return strings.Join(extra, ", ")
	}
	return strings.Join(extra, " ")
}

// columnKey tells how column i is indexed, as SHOW COLUMNS does.
func columnKey(t *store.Table, i int) string {
	if _, end := t.RowTimes(); t.InPrimaryKey(i) || i == end && t.Versioning != nil && !t.Versioning.Implicit && !t.Columns[t.PrimaryKey[0]].Hidden {
		return "PRI"
	}
	key := ""
	for _, ix := range t.Indexes {
		if ix.Columns[0] != i {
			continue
		}
		if ix.Name == "PRIMARY" {
			return "PRI"
		}
		if ix.Unique && len(withRowEnd(t, ix.Columns, true)) == 1 {
			return "UNI"
		}
		key = "MUL"
	}
	if slices.ContainsFunc(t.FullText, func(ix *store.Index) bool { return ix.Spatial != nil && ix.Columns[0] == i }) {
		key = "MUL"
	}
	return key
}

func yesNo(b bool) string {
	if b {
		return "YES"
	}
	return "NO"
}

func (s *Session) showColumns(t *store.Table, x *ast.ShowStmt, a *rights) *listing {
	var rows []store.Row
	allowed := a.columnPrivileges(t)
	for i, c := range t.Columns {
		if c.Hidden || c.Implicit || x.Column != nil && !strings.EqualFold(x.Column.Name.O, c.Name) {
			continue
		}
		null, key := yesNo(!c.NotNull), columnKey(t, i)
		if !x.Full {
			rows = append(rows, listed(c.Name, s.shownType(c), null, key, s.columnDefault(c), s.columnExtra(c)))
			continue
		}
		var collation any
		if c.Type.IsText() && !c.Binary || c.Type.IsList() {
			collation = c.Collation.String()
		}
		rows = append(rows, listed(c.Name, s.shownType(c), collation, null, key, s.columnDefault(c), s.columnExtra(c), allowed(c.Name), c.Comment))
	}
	if x.Full {
		return fixed("Field Type Collation Null Key Default Extra Privileges Comment", rows)
	}
	return fixed("Field Type Null Key Default Extra", rows)
}

// sortedIndexes returns the ordinary and the SPATIAL indexes in the order MySQL has them.
func sortedIndexes(t *store.Table) []*store.Index {
	out := t.Indexes
	for _, ix := range t.FullText {
		if ix.Spatial != nil {
			at := len(out)
			for at > 0 && !out[at-1].Unique && out[at-1].ID > ix.ID {
				at--
			}
			out = slices.Insert(slices.Clip(out), at, ix)
		}
	}
	return out
}

// indexParts lists the columns of all keys of a table.
func indexParts(t *store.Table, emit func(kind string, ix *store.Index, seq int, c *store.Column, prefix any)) {
	if t.View == nil && !t.Columns[t.PrimaryKey[0]].Hidden {
		for i, c := range withRowEnd(t, t.PrimaryKey, true) {
			emit("BTREE", &store.Index{Name: "PRIMARY", Unique: true}, i+1, t.Columns[c], nil)
		}
	}
	for _, ix := range sortedIndexes(t) {
		if ix.Spatial != nil {
			emit("SPATIAL", ix, 1, t.Columns[ix.Columns[0]], 32)
			continue
		}
		for i, c := range withRowEnd(t, ix.Columns, ix.Unique) {
			var prefix any
			if n := ix.Prefix(i); n > 0 {
				prefix = n
			}
			emit("BTREE", ix, i+1, t.Columns[c], prefix)
		}
	}
	for _, ix := range t.FullText {
		for i, c := range ix.Columns {
			kind := "FULLTEXT"
			if ix.Vector != nil {
				kind = "VECTOR"
			}
			if ix.Spatial == nil {
				emit(kind, ix, i+1, t.Columns[c], nil)
			}
		}
	}
}

func (s *Session) showIndexes(t *store.Table) *listing {
	var rows []store.Row
	indexParts(t, func(kind string, ix *store.Index, seq int, c *store.Column, prefix any) {
		nonUnique, null := 1, ""
		if ix.Unique {
			nonUnique = 0
		}
		if !c.NotNull {
			null = "YES"
		}
		rows = append(rows, listed(t.Name, nonUnique, ix.Name, seq, partName(c), directionOf(kind, ix, seq), nil, prefix, nil, null, kind, "", ix.Comment, yesNo(!ix.Invisible), partExpr(c)))
	})
	l := fixed("Table Non_unique# Key_name Seq_in_index# Column_name Collation Cardinality# Sub_part# Packed Null Index_type Comment Index_comment Visible Expression", rows)
	if s.maria() { // "Ignored" instead of "Visible"
		l = fixed("Table Non_unique# Key_name Seq_in_index# Column_name Collation Cardinality# Sub_part# Packed Null Index_type Comment Index_comment Ignored", ignoredKeys(rows, 13))
	}
	return withCardinality(l, 1, 3, 6, 10, map[string]*store.Table{t.Name: t}, func(r store.Row) string { return r[0].S })
}

// withCardinality fills in the estimated number of different values where the
// size of the table tells it: for unique keys and empty tables.
func withCardinality(l *listing, unique, seq, col, kind int, tables map[string]*store.Table, name func(store.Row) string) *listing {
	all := l.rows
	l.rows = func(x *execution, used []bool) ([]store.Row, error) {
		rows, err := all(x, used)
		if err != nil || !used[col] {
			return rows, err
		}
		size := map[string]int64{}
		var out []store.Row
		for i, r := range rows {
			at := name(r)
			n, known := size[at]
			if !known {
				if n, _, _, err = x.tx.Stats(tables[at]); err != nil {
					return nil, err
				}
				size[at] = n
			}
			last := i+1 == len(rows) || name(rows[i+1]) != at || rows[i+1][seq].N <= r[seq].N
			r = slices.Clone(r)
			if r[col] = (store.Value{}); n == 0 || r[kind].S == "SPATIAL" && !x.session.maria() || last && r[unique].N == 0 {
				r[col] = store.IntValue(n)
			}
			out = append(out, r)
		}
		return out, nil
	}
	return l
}

// tableStatus lists tables with estimates of their size, which take a few reads
// per table and are left out if nothing uses them.
func tableStatus(tables []*store.Table) *listing {
	l := &listing{cols: columnsNamed("Name Engine Version# Row_format Rows# Avg_row_length# Data_length# Max_data_length# Index_length# " +
		"Data_free# Auto_increment# Create_time Update_time Check_time Collation Checksum# Create_options Comment")}
	for _, i := range []int{11, 12, 13} {
		l.cols[i].typ = typ{kind: store.Datetime}
	}
	l.rows = func(x *execution, used []bool) ([]store.Row, error) { return l.some(x, used, nil) }
	l.some = func(x *execution, used []bool, wanted func(*store.Table) bool) (rows []store.Row, err error) {
		for _, t := range tables {
			if wanted != nil && !wanted(t) {
				rows = append(rows, nil)
				continue
			}
			if t.View != nil {
				rows = append(rows, listed(t.Name, nil, nil, nil, nil, nil, nil, nil, nil, nil, nil, store.DatetimeValue(t.Created, 0), nil, nil, nil, nil, nil, "VIEW"))
				continue
			}
			var n, data, indexes, average int64
			if slices.Contains(used[4:9], true) {
				if n, data, indexes, err = x.tx.Stats(t); err != nil {
					return nil, err
				}
				if n > 0 {
					average = data / n
				}
			}
			var created, next store.Value
			if auto := t.AutoIncrement(); used[10] && auto >= 0 && !t.Columns[auto].Hidden {
				id, err := x.tx.NextID(t)
				if err != nil {
					return nil, err
				}
				next = store.UintValue(id)
			}
			if !t.Created.IsZero() {
				created = store.DatetimeValue(t.Created, 0)
			}
			options := ""
			if t.Partitioning != nil {
				options = "partitioned"
			}
			rows = append(rows, listed(t.Name, engineName, 10, "Dynamic", n, average, data, 0, indexes,
				0, next, created, nil, nil, t.Collation.String(), nil, options, t.Comment))
		}
		return rows, nil
	}
	return l
}

// informationSchema returns a table of information_schema.
func (s *scope) informationSchema(name string) (*listing, error) {
	const catalog = "def"
	c := s.access.visible(s.catalog.Shared())
	switch strings.ToUpper(name) {
	case "SCHEMATA":
		rows := []store.Row{listed(catalog, "information_schema", charsetName, collationName, nil, "NO")}
		for name := range c.Schemas {
			rows = append(rows, listed(catalog, name, charsetName, c.Schemas[name].Collation.String(), nil, "NO"))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[1].S, b[1].S) })
		return fixed("CATALOG_NAME SCHEMA_NAME DEFAULT_CHARACTER_SET_NAME DEFAULT_COLLATION_NAME SQL_PATH DEFAULT_ENCRYPTION", rows), nil
	case "VIEWS":
		var rows []store.Row
		for _, t := range s.session.tablesShown(c) {
			if v := t.View; v != nil {
				changeable := "NO"
				if s.updatable(t) {
					changeable = "YES"
				}
				rows = append(rows, listed(catalog, t.Schema, t.Name, s.session.viewQuery(v), cmp.Or(v.Check, "NONE"), changeable, v.Definer, v.Security, charsetName, cmp.Or(v.Collation, collationName)))
			}
		}
		return fixed(emptyInformation["VIEWS"], rows), nil
	case "FUNDB_TENANTS":
		return s.session.tenantList()
	case "FUNDB_SNAPSHOTS":
		return s.session.snapshotList()
	case "FUNDB_BRANCHES":
		return s.session.branchList()
	case "FUNDB_TENANT_USAGE":
		return s.session.tenantUsage()
	case "FUNDB_ACCOUNTS":
		return s.session.accountList()
	case "FUNDB_ACCOUNT_USAGE":
		return s.session.accountUsage()
	case "FUNDB_STATEMENTS":
		return s.session.statementList()
	case "COMPRESSION_DICTIONARY":
		return dictionaryRows(c), nil
	case "COMPRESSION_DICTIONARY_TABLES":
		return s.session.dictionaryUses(c), nil
	case "EVENTS":
		return s.session.eventList(s.access, s.catalog.Shared())
	case "FUNDB_EVENTS":
		return s.session.eventRuns(s.access, s.catalog.Shared())
	case "FUNDB_PREPARED_TRANSACTIONS":
		return s.session.preparedList()
	case "FUNDB_LOCK_WAITS":
		return s.session.lockWaits()
	case "PROCESSLIST":
		return fixed("ID# USER HOST DB COMMAND TIME# STATE INFO", s.session.processes(true)), nil
	case "GLOBAL_STATUS", "SESSION_STATUS", "GLOBAL_VARIABLES", "SESSION_VARIABLES":
		if s.session.maria() {
			return s.session.settingRows(name, true), nil
		}
	case "ENGINES":
		return fixed("ENGINE SUPPORT COMMENT TRANSACTIONS XA SAVEPOINTS", []store.Row{
			listed(engineName, "DEFAULT", "Distributed key-value store", "YES", "YES", "YES")}), nil
	case "TABLES":
		tables := s.session.tablesShown(c)
		status := tableStatus(tables)
		l := &listing{cols: append(columnsNamed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME TABLE_TYPE"), status.cols[1:]...)}
		for i, name := range strings.Fields("ENGINE VERSION ROW_FORMAT TABLE_ROWS AVG_ROW_LENGTH DATA_LENGTH MAX_DATA_LENGTH INDEX_LENGTH " +
			"DATA_FREE AUTO_INCREMENT CREATE_TIME UPDATE_TIME CHECK_TIME TABLE_COLLATION CHECKSUM CREATE_OPTIONS TABLE_COMMENT") {
			l.cols[4+i].name = name
		}
		l.rows = func(x *execution, used []bool) ([]store.Row, error) { return l.some(x, used, nil) }
		l.some = func(x *execution, used []bool, wanted func(*store.Table) bool) ([]store.Row, error) {
			all, err := status.some(x, used[3:], wanted)
			var rows []store.Row
			for i := range all {
				if all[i] == nil {
					continue
				}
				kind := "BASE TABLE"
				if tables[i].Versioning != nil {
					kind = "SYSTEM VERSIONED"
				} else if tables[i].View != nil {
					kind = "VIEW"
				} else if tables[i].Sequence != nil {
					kind = "SEQUENCE"
				}
				rows = append(rows, append(listed(catalog, tables[i].Schema, tables[i].Name, kind), all[i][1:]...))
			}
			for _, v := range s.session.systemViews() {
				if s.session.maria() {
					rows = append(rows, listed(catalog, "information_schema", v, "SYSTEM VIEW", "MEMORY", 11, "Fixed", nil, 0, 0, 0, 0, 0, nil, nil, nil, nil, nil, nil, "", ""))
					continue
				}
				rows = append(rows, listed(catalog, "information_schema", v, "SYSTEM VIEW", nil, 10, nil, 0, 0, 0, 0, 0, 0, nil, nil, nil, nil, nil, nil, "", ""))
			}
			return rows, err
		}
		return l, nil
	case "COLUMNS":
		var rows []store.Row
		var more []any
		maria := s.session.maria()
		names := "GENERATION_EXPRESSION SRS_ID#"
		if maria {
			names = "IS_GENERATED GENERATION_EXPRESSION IS_SYSTEM_TIME_PERIOD_START IS_SYSTEM_TIME_PERIOD_END"
		}
		generated := func(c *store.Column) any {
			if c.RowTime != "" {
				return "ROW " + strings.ToUpper(c.RowTime)
			}
			if c.Generated == "" && maria {
				return nil
			}
			return s.session.expression(c.Generated)
		}
		for _, t := range s.session.tablesShown(c) {
			position, allowed := 0, s.access.columnPrivileges(t)
			for i, col := range t.Columns {
				if col.Hidden || col.Implicit {
					continue
				}
				position++
				if maria {
					more = []any{map[bool]string{true: "ALWAYS", false: "NEVER"}[col.Generated != "" || col.RowTime != ""], generated(col), yesNo(col.RowTime == store.RowStart), yesNo(col.RowTime == store.RowEnd)}
				} else {
					more = []any{generated(col), systemShown(col)}
				}
				rows = append(rows, listed(append(append(append([]any{catalog, t.Schema, t.Name, col.Name, position, s.session.quotedDefault(col), yesNo(!col.NotNull)}, typeRow(col)...),
					s.session.shownType(col), columnKey(t, i), s.session.columnExtra(col), allowed(col.Name), col.Comment), more...)...))
			}
		}
		return fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME ORDINAL_POSITION# COLUMN_DEFAULT IS_NULLABLE DATA_TYPE "+
			"CHARACTER_MAXIMUM_LENGTH# CHARACTER_OCTET_LENGTH# NUMERIC_PRECISION# NUMERIC_SCALE# DATETIME_PRECISION# CHARACTER_SET_NAME "+
			"COLLATION_NAME COLUMN_TYPE COLUMN_KEY EXTRA PRIVILEGES COLUMN_COMMENT "+names, rows), nil
	case "STATISTICS":
		var rows []store.Row
		tables := map[string]*store.Table{}
		for _, t := range s.session.tablesShown(c) {
			tables[t.Schema+"."+t.Name] = t
			indexParts(t, func(kind string, ix *store.Index, seq int, col *store.Column, prefix any) {
				nonUnique, null := 1, ""
				if ix.Unique {
					nonUnique = 0
				}
				if !col.NotNull {
					null = "YES"
				}
				rows = append(rows, listed(catalog, t.Schema, t.Name, nonUnique, t.Schema, ix.Name, seq, partName(col), directionOf(kind, ix, seq), nil, prefix, nil, null,
					kind, "", ix.Comment, yesNo(!ix.Invisible), partExpr(col)))
			})
		}
		l := fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME NON_UNIQUE# INDEX_SCHEMA INDEX_NAME SEQ_IN_INDEX# COLUMN_NAME COLLATION CARDINALITY# "+
			"SUB_PART# PACKED NULLABLE INDEX_TYPE COMMENT INDEX_COMMENT IS_VISIBLE EXPRESSION", rows)
		if s.session.maria() {
			l = fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME NON_UNIQUE# INDEX_SCHEMA INDEX_NAME SEQ_IN_INDEX# COLUMN_NAME COLLATION CARDINALITY# "+
				"SUB_PART# PACKED NULLABLE INDEX_TYPE COMMENT INDEX_COMMENT IGNORED", ignoredKeys(rows, 16))
		}
		return withCardinality(l, 3, 6, 9, 13, tables, func(r store.Row) string { return r[1].S + "." + r[2].S }), nil
	}
	name = strings.ToUpper(name)
	if l := cmp.Or(s.moreInformation(name, c), s.privilegeInformation(name)); l != nil {
		return l, nil
	}
	if l := s.serverInformation(name, c); l != nil {
		return l, nil
	}
	return nil, mysql.NewDefaultError(mysql.ER_UNKNOWN_TABLE, strings.ToUpper(name), "information_schema")
}

func integerDigits(c *store.Column) int {
	switch n := intBits[c.Type]; {
	case n == 64 && c.Unsigned:
		return 20
	case n == 64:
		return 19
	case n == 32:
		return 10
	case n == 24:
		return 7
	case n == 16:
		return 5
	}
	return 3
}

// directionOf tells how a part of an index is sorted, if it is.
func directionOf(kind string, ix *store.Index, seq int) any {
	switch {
	case kind == "FULLTEXT":
		return nil
	case seq <= len(ix.Desc) && ix.Desc[seq-1]:
		return "D"
	}
	return "A"
}

func partName(c *store.Column) any {
	if c.Hidden {
		return nil
	}
	return c.Name
}

func partExpr(c *store.Column) any {
	if c.Hidden {
		return c.Generated
	}
	return nil
}

// moreInformation returns further tables of information_schema, or nil.
func (s *scope) moreInformation(name string, c *store.Catalog) *listing {
	const catalog = "def"
	if l := s.spatialInformation(name, c); l != nil {
		return l
	}
	switch name {
	case "CHARACTER_SETS":
		return fixed("CHARACTER_SET_NAME DEFAULT_COLLATE_NAME DESCRIPTION MAXLEN#", []store.Row{listed(charsetName, s.session.defaultCollation().String(), "UTF-8 Unicode", 4)})
	case "COLLATIONS":
		return fixed("COLLATION_NAME CHARACTER_SET_NAME ID# IS_DEFAULT IS_COMPILED SORTLEN# PAD_ATTRIBUTE", s.session.collationRows())
	case "COLLATION_CHARACTER_SET_APPLICABILITY":
		var rows []store.Row
		for _, r := range s.session.collationRows() {
			rows = append(rows, r[:2])
		}
		return fixed("COLLATION_NAME CHARACTER_SET_NAME", rows)
	case "TABLE_CONSTRAINTS", "KEY_COLUMN_USAGE", "CHECK_CONSTRAINTS":
		maria := s.session.maria()
		var constraints, columns, checks []store.Row
		for _, t := range s.session.tablesShown(c) {
			indexParts(t, func(_ string, ix *store.Index, seq int, col *store.Column, _ any) {
				if !ix.Unique {
					return
				}
				kind := "UNIQUE"
				if ix.Name == "PRIMARY" {
					kind = "PRIMARY KEY"
				}
				if seq == 1 {
					constraints = append(constraints, listed(catalog, t.Schema, ix.Name, t.Schema, t.Name, kind, "YES"))
				}
				columns = append(columns, listed(catalog, t.Schema, ix.Name, catalog, t.Schema, t.Name, partName(col), seq, nil, nil, nil, nil))
			})
			for _, k := range t.ForeignKeys {
				constraints = append(constraints, listed(catalog, t.Schema, k.Name, t.Schema, t.Name, "FOREIGN KEY", "YES"))
				for i, col := range k.Columns {
					columns = append(columns, listed(catalog, t.Schema, k.Name, catalog, t.Schema, t.Name, t.Columns[col].Name, i+1, i+1, k.Schema, k.Table, k.Parent[i]))
				}
			}
			for _, k := range sortedChecks(t) {
				constraints = append(constraints, listed(catalog, t.Schema, k.Name, t.Schema, t.Name, "CHECK", yesNo(!k.NotEnforced)))
				row := listed(catalog, t.Schema, k.Name, s.session.expression(k.Expr))
				if maria {
					level := "Table"
					if k.Column != "" {
						level = "Column"
					}
					row = listed(catalog, t.Schema, t.Name, k.Name, level, s.session.expression(k.Expr))
				}
				checks = append(checks, row)
			}
		}
		switch name {
		case "TABLE_CONSTRAINTS":
			return fixed("CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME TABLE_SCHEMA TABLE_NAME CONSTRAINT_TYPE ENFORCED", constraints)
		case "CHECK_CONSTRAINTS":
			if maria {
				return fixed("CONSTRAINT_CATALOG CONSTRAINT_SCHEMA TABLE_NAME CONSTRAINT_NAME LEVEL CHECK_CLAUSE", checks)
			}
			return fixed("CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME CHECK_CLAUSE", checks)
		}
		return fixed("CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME ORDINAL_POSITION# "+
			"POSITION_IN_UNIQUE_CONSTRAINT# REFERENCED_TABLE_SCHEMA REFERENCED_TABLE_NAME REFERENCED_COLUMN_NAME", columns)
	case "PERIODS", "KEY_PERIOD_USAGE":
		if !s.session.maria() {
			return nil
		}
		return fixed(periodInformation(s.session, name, c, catalog))
	case "REFERENTIAL_CONSTRAINTS":
		return fixed(emptyInformation[name], s.session.referentialConstraints(c, catalog))
	case "TRIGGERS":
		var rows []store.Row
		for _, t := range s.session.tablesShown(c) {
			for _, g := range sortedTriggers(t) {
				rows = append(rows, listed(catalog, t.Schema, g.Name, g.Event, catalog, t.Schema, t.Name, orderOf(t, g), nil, g.Body, "ROW", g.Timing, nil, nil, "OLD", "NEW",
					clockText(g.Created), g.Mode, g.Definer, charsetName, cmp.Or(g.Collation, collationName), collationName))
			}
		}
		return fixed(emptyInformation[name], rows)
	case "ROUTINES":
		return fixed(emptyInformation[name], s.routineRows(c, catalog))
	case "LIBRARIES":
		return fixed(emptyInformation[name], libraryRows(c, catalog))
	case "ROUTINE_LIBRARIES":
		return fixed(emptyInformation[name], routineLibraryRows(c, catalog))
	case "PARAMETERS":
		if !s.session.maria() {
			rows := s.parameterRows(c, catalog)
			for i := range rows {
				rows[i] = rows[i][:len(rows[i])-1]
			}
			return fixed(emptyInformation[name], rows)
		}
		return fixed(emptyInformation[name]+" PARAMETER_DEFAULT", s.parameterRows(c, catalog))
	case "TRIGGERED_UPDATE_COLUMNS":
		if !s.session.maria() {
			return nil
		}
		var rows []store.Row
		for _, t := range s.session.tablesShown(c) {
			for _, g := range sortedTriggers(t) {
				for _, name := range g.Columns {
					rows = append(rows, listed(catalog, t.Schema, g.Name, catalog, t.Schema, t.Name, name))
				}
			}
		}
		return fixed("TRIGGER_CATALOG TRIGGER_SCHEMA TRIGGER_NAME EVENT_OBJECT_CATALOG EVENT_OBJECT_SCHEMA EVENT_OBJECT_TABLE EVENT_OBJECT_COLUMN", rows)
	case "PARTITIONS":
		return s.session.partitionRows(s.session.tablesShown(c))
	case "PLUGINS", "FILES":
		return fixed(emptyInformation[name], nil)
	case "COLUMN_STATISTICS":
		if s.session.maria() {
			return nil
		}
		return fixed(emptyInformation[name], nil)
	}
	return nil
}

// emptyInformation are the columns of tables about things that do not exist here.
var emptyInformation = map[string]string{
	"TRIGGERS": "TRIGGER_CATALOG TRIGGER_SCHEMA TRIGGER_NAME EVENT_MANIPULATION EVENT_OBJECT_CATALOG EVENT_OBJECT_SCHEMA EVENT_OBJECT_TABLE ACTION_ORDER# " +
		"ACTION_CONDITION ACTION_STATEMENT ACTION_ORIENTATION ACTION_TIMING ACTION_REFERENCE_OLD_TABLE ACTION_REFERENCE_NEW_TABLE ACTION_REFERENCE_OLD_ROW " +
		"ACTION_REFERENCE_NEW_ROW CREATED SQL_MODE DEFINER CHARACTER_SET_CLIENT COLLATION_CONNECTION DATABASE_COLLATION",
	"EVENTS": "EVENT_CATALOG EVENT_SCHEMA EVENT_NAME DEFINER TIME_ZONE EVENT_BODY EVENT_DEFINITION EVENT_TYPE EXECUTE_AT@ INTERVAL_VALUE INTERVAL_FIELD SQL_MODE " +
		"STARTS@ ENDS@ STATUS ON_COMPLETION CREATED@ LAST_ALTERED@ LAST_EXECUTED@ EVENT_COMMENT ORIGINATOR# CHARACTER_SET_CLIENT COLLATION_CONNECTION DATABASE_COLLATION",
	"ROUTINES": "SPECIFIC_NAME ROUTINE_CATALOG ROUTINE_SCHEMA ROUTINE_NAME ROUTINE_TYPE DATA_TYPE CHARACTER_MAXIMUM_LENGTH# CHARACTER_OCTET_LENGTH# NUMERIC_PRECISION# " +
		"NUMERIC_SCALE# DATETIME_PRECISION# CHARACTER_SET_NAME COLLATION_NAME DTD_IDENTIFIER ROUTINE_BODY ROUTINE_DEFINITION EXTERNAL_NAME EXTERNAL_LANGUAGE " +
		"PARAMETER_STYLE IS_DETERMINISTIC SQL_DATA_ACCESS SQL_PATH SECURITY_TYPE CREATED LAST_ALTERED SQL_MODE ROUTINE_COMMENT DEFINER CHARACTER_SET_CLIENT " +
		"COLLATION_CONNECTION DATABASE_COLLATION",
	"PARTITIONS": "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME PARTITION_NAME SUBPARTITION_NAME PARTITION_ORDINAL_POSITION# SUBPARTITION_ORDINAL_POSITION# PARTITION_METHOD " +
		"SUBPARTITION_METHOD PARTITION_EXPRESSION SUBPARTITION_EXPRESSION PARTITION_DESCRIPTION TABLE_ROWS# AVG_ROW_LENGTH# DATA_LENGTH# MAX_DATA_LENGTH# INDEX_LENGTH# " +
		"DATA_FREE# CREATE_TIME UPDATE_TIME CHECK_TIME CHECKSUM# PARTITION_COMMENT NODEGROUP TABLESPACE_NAME",
	"PLUGINS": "PLUGIN_NAME PLUGIN_VERSION PLUGIN_STATUS PLUGIN_TYPE PLUGIN_TYPE_VERSION PLUGIN_LIBRARY PLUGIN_LIBRARY_VERSION PLUGIN_AUTHOR PLUGIN_DESCRIPTION " +
		"PLUGIN_LICENSE LOAD_OPTION",
	"COLUMN_STATISTICS": "SCHEMA_NAME TABLE_NAME COLUMN_NAME HISTOGRAM",
	"FILES": "FILE_ID# FILE_NAME FILE_TYPE TABLESPACE_NAME TABLE_CATALOG TABLE_SCHEMA TABLE_NAME LOGFILE_GROUP_NAME LOGFILE_GROUP_NUMBER# ENGINE FULLTEXT_KEYS " +
		"DELETED_ROWS# UPDATE_COUNT# FREE_EXTENTS# TOTAL_EXTENTS# EXTENT_SIZE# INITIAL_SIZE# MAXIMUM_SIZE# AUTOEXTEND_SIZE# CREATION_TIME LAST_UPDATE_TIME " +
		"LAST_ACCESS_TIME RECOVER_TIME# TRANSACTION_COUNTER# VERSION# ROW_FORMAT TABLE_ROWS# AVG_ROW_LENGTH# DATA_LENGTH# MAX_DATA_LENGTH# INDEX_LENGTH# " +
		"DATA_FREE# CREATE_TIME UPDATE_TIME CHECK_TIME CHECKSUM# STATUS EXTRA",
	"LIBRARIES":         libraryColumns,
	"ROUTINE_LIBRARIES": routineLibraryColumns,
	"REFERENTIAL_CONSTRAINTS": "CONSTRAINT_CATALOG CONSTRAINT_SCHEMA CONSTRAINT_NAME UNIQUE_CONSTRAINT_CATALOG UNIQUE_CONSTRAINT_SCHEMA UNIQUE_CONSTRAINT_NAME " +
		"MATCH_OPTION UPDATE_RULE DELETE_RULE TABLE_NAME REFERENCED_TABLE_NAME",
	"PARAMETERS": "SPECIFIC_CATALOG SPECIFIC_SCHEMA SPECIFIC_NAME ORDINAL_POSITION# PARAMETER_MODE PARAMETER_NAME DATA_TYPE CHARACTER_MAXIMUM_LENGTH# " +
		"CHARACTER_OCTET_LENGTH# NUMERIC_PRECISION# NUMERIC_SCALE# DATETIME_PRECISION# CHARACTER_SET_NAME COLLATION_NAME DTD_IDENTIFIER ROUTINE_TYPE",
	"VIEWS": "TABLE_CATALOG TABLE_SCHEMA TABLE_NAME VIEW_DEFINITION CHECK_OPTION IS_UPDATABLE DEFINER SECURITY_TYPE CHARACTER_SET_CLIENT COLLATION_CONNECTION",
}

// settingRows returns the tables {GLOBAL|SESSION}_{STATUS|VARIABLES}, which are
// in performance_schema and, for MariaDB, in information_schema.
func (s *Session) settingRows(table string, upper bool) *listing {
	global, what := strings.EqualFold(table[:6], "global"), strings.ToUpper(table[strings.IndexByte(table, '_')+1:])
	var rows []store.Row
	if what == "STATUS" {
		rows = s.statusRows(global)
	} else {
		for name, v := range s.variables(global) {
			rows = append(rows, listed(name, v.String()))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
	}
	if upper {
		for _, r := range rows {
			r[0] = store.StringValue(strings.ToUpper(r[0].S))
		}
	}
	return fixed("VARIABLE_NAME VARIABLE_VALUE", rows)
}
