package sql

import (
	"cmp"
	"fmt"
	"slices"
	"strings"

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
}

func textColumn(name string) sourceColumn {
	return sourceColumn{typ: typ{kind: store.String, length: 64}, name: name}
}

// columnsNamed makes text columns, and integer columns of names ending in #.
func columnsNamed(names string) (cols []sourceColumn) {
	for _, n := range strings.Fields(names) {
		name, isNumber := strings.CutSuffix(n, "#")
		c := textColumn(name)
		if isNumber {
			c.typ = typ{kind: store.Int}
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
		case store.Value:
			r[i] = x
		}
	}
	return r
}

// list returns the rows of l that match the statement's LIKE, which is about the
// first column, and its WHERE.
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
		match := store.LikePattern(p.String(), '\\', false)
		conds = append(conds, &cond{expr: &expr{typ: intType, deps: 1, src: -1, eval: func(e *env) (store.Value, error) {
			return boolean(match(e.rows[0][0].String())), nil
		}}})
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
		if x.CountWarningsOrErrors {
			return s.list(fixed("@@session.warning_count#", []store.Row{listed(0)}), x, nil, binary)
		}
		return s.list(fixed("Level Code# Message", nil), x, nil, binary)
	case ast.ShowVariables:
		var rows []store.Row
		for name, v := range s.variables() {
			rows = append(rows, listed(name, v.String()))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[0].S, b[0].S) })
		return s.list(fixed("Variable_name Value", rows), x, nil, binary)
	case ast.ShowStatus:
		return s.list(fixed("Variable_name Value", nil), x, nil, binary)
	case ast.ShowEngines:
		return s.list(fixed("Engine Support Comment Transactions XA Savepoints", []store.Row{
			listed(engineName, "DEFAULT", "Distributed key-value store", "YES", "NO", "NO")}), x, nil, binary)
	case ast.ShowCharset:
		return s.list(fixed("Charset Description Default_collation Maxlen#", []store.Row{
			listed(charsetName, "UTF-8 Unicode", collationName, 4)}).rename(2, "Default collation"), x, nil, binary)
	case ast.ShowCollation:
		return s.list(fixed("Collation Charset Id# Default Compiled Sortlen# Pad_attribute", []store.Row{
			listed(collationName, charsetName, store.CollationID, "Yes", "Yes", 0, "NO PAD")}), x, nil, binary)
	case ast.ShowTriggers:
		return s.list(fixed("Trigger Event Table Statement Timing Created sql_mode Definer character_set_client collation_connection", nil), x, nil, binary)
	}

	tx, err := s.db.Begin()
	if err != nil {
		return nil, toMySQL(err)
	}
	defer tx.Rollback()
	c, err := tx.Catalog()
	if err != nil {
		return nil, toMySQL(err)
	}
	schema := cmp.Or(x.DBName, s.schema)
	switch x.Tp {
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
		if c.Schemas[schema] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
		}
		tables := tablesOf(c, schema)
		if x.Tp == ast.ShowTableStatus {
			return s.list(tableStatus(tables), x, tx, binary)
		}
		var rows []store.Row
		for _, t := range tables {
			rows = append(rows, listed(t.Name))
			if x.Full {
				rows[len(rows)-1] = listed(t.Name, "BASE TABLE")
			}
		}
		names, title := "name", "Tables_in_"+schema
		if x.Pattern != nil && x.Pattern.Pattern != nil {
			p, err := s.evaluate(x.Pattern.Pattern)
			if err != nil {
				return nil, err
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
		return s.list(fixed("Database Create", []store.Row{listed(x.DBName, "CREATE DATABASE "+quoteName(x.DBName)+
			" /*!40100 DEFAULT CHARACTER SET "+charsetName+" COLLATE "+collationName+" */")}).rename(1, "Create Database"), x, tx, binary)
	case ast.ShowCreateTable, ast.ShowColumns, ast.ShowIndex:
		name := *x.Table
		if name.Schema.O == "" {
			name.Schema = ast.NewCIStr(schema)
		}
		t, err := (&planner{catalog: s.temps.View(c), schema: s.schema}).resolve(&name)
		if err != nil {
			return nil, err
		}
		switch x.Tp {
		case ast.ShowCreateTable:
			return s.list(fixed("Table Create", []store.Row{listed(t.Name, createTableText(t))}).rename(1, "Create Table"), x, tx, binary)
		case ast.ShowIndex:
			return s.list(showIndexes(t), x, tx, binary)
		}
		return s.list(showColumns(t, x), x, tx, binary)
	}
	return nil, unsupported("this SHOW statement")
}

func (l *listing) rename(i int, name string) *listing {
	l.cols[i].name = name
	return l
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

func columnTypeName(c *store.Column) string {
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
	case c.Type.IsTime() && c.Scale > 0:
		name += fmt.Sprintf("(%d)", c.Scale)
	}
	if c.Unsigned {
		name += " unsigned"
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

func columnDefault(c *store.Column) any {
	switch {
	case c.DefaultNow:
		return currentTimestampText(c)
	case c.Default != nil && !c.Default.IsNull():
		return c.Default.String()
	}
	return nil
}

func columnExtra(c *store.Column) string {
	var extra []string
	if c.AutoInc {
		extra = append(extra, "auto_increment")
	}
	if c.DefaultNow {
		extra = append(extra, "DEFAULT_GENERATED")
	}
	if c.UpdateNow {
		extra = append(extra, "on update "+currentTimestampText(c))
	}
	return strings.Join(extra, " ")
}

// columnKey tells how column i is indexed, as SHOW COLUMNS does.
func columnKey(t *store.Table, i int) string {
	if t.InPrimaryKey(i) {
		return "PRI"
	}
	key := ""
	for _, ix := range t.Indexes {
		if ix.Columns[0] != i {
			continue
		}
		if ix.Unique && len(ix.Columns) == 1 {
			return "UNI"
		}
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

const privileges = "select,insert,update,references"

func showColumns(t *store.Table, x *ast.ShowStmt) *listing {
	var rows []store.Row
	for i, c := range t.Columns {
		if c.Hidden || x.Column != nil && !strings.EqualFold(x.Column.Name.O, c.Name) {
			continue
		}
		null, key := yesNo(!c.NotNull), columnKey(t, i)
		if !x.Full {
			rows = append(rows, listed(c.Name, columnTypeName(c), null, key, columnDefault(c), columnExtra(c)))
			continue
		}
		var collation any
		if c.Type.IsText() && !c.Binary {
			collation = collationName
		}
		rows = append(rows, listed(c.Name, columnTypeName(c), collation, null, key, columnDefault(c), columnExtra(c), privileges, ""))
	}
	if x.Full {
		return fixed("Field Type Collation Null Key Default Extra Privileges Comment", rows)
	}
	return fixed("Field Type Null Key Default Extra", rows)
}

// indexParts lists the columns of all keys of a table.
func indexParts(t *store.Table, emit func(kind, name string, unique bool, seq int, c *store.Column, prefix any)) {
	if !t.Columns[t.PrimaryKey[0]].Hidden {
		for i, c := range t.PrimaryKey {
			emit("BTREE", "PRIMARY", true, i+1, t.Columns[c], nil)
		}
	}
	for _, ix := range t.Indexes {
		for i, c := range ix.Columns {
			var prefix any
			if n := ix.Prefix(i); n > 0 {
				prefix = n
			}
			emit("BTREE", ix.Name, ix.Unique, i+1, t.Columns[c], prefix)
		}
	}
	for _, ix := range t.FullText {
		for i, c := range ix.Columns {
			emit("FULLTEXT", ix.Name, false, i+1, t.Columns[c], nil)
		}
	}
}

func showIndexes(t *store.Table) *listing {
	var rows []store.Row
	indexParts(t, func(kind, name string, unique bool, seq int, c *store.Column, prefix any) {
		nonUnique, null := 1, ""
		if unique {
			nonUnique = 0
		}
		if !c.NotNull {
			null = "YES"
		}
		rows = append(rows, listed(t.Name, nonUnique, name, seq, c.Name, collationOf(kind), nil, prefix, nil, null, kind, "", "", "YES", nil))
	})
	return fixed("Table Non_unique# Key_name Seq_in_index# Column_name Collation Cardinality# Sub_part# Packed Null Index_type Comment Index_comment Visible Expression", rows)
}

// tableStatus lists tables with estimates of their size, which take a few reads
// per table and are left out if nothing uses them.
func tableStatus(tables []*store.Table) *listing {
	l := &listing{cols: columnsNamed("Name Engine Version# Row_format Rows# Avg_row_length# Data_length# Max_data_length# Index_length# " +
		"Data_free# Auto_increment# Create_time Update_time Check_time Collation Checksum# Create_options Comment")}
	for _, i := range []int{11, 12, 13} {
		l.cols[i].typ = typ{kind: store.Datetime}
	}
	l.rows = func(x *execution, used []bool) (rows []store.Row, err error) {
		for _, t := range tables {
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
			rows = append(rows, listed(t.Name, engineName, 10, "Dynamic", n, average, data, 0, indexes,
				0, next, created, nil, nil, collationName, nil, "", ""))
		}
		return rows, nil
	}
	return l
}

// informationSchema returns a table of information_schema.
func (s *scope) informationSchema(name string) (*listing, error) {
	const catalog = "def"
	c := s.catalog.Shared()
	switch strings.ToUpper(name) {
	case "SCHEMATA":
		rows := []store.Row{listed(catalog, "information_schema", charsetName, collationName, nil, "NO")}
		for name := range c.Schemas {
			rows = append(rows, listed(catalog, name, charsetName, collationName, nil, "NO"))
		}
		slices.SortFunc(rows, func(a, b store.Row) int { return strings.Compare(a[1].S, b[1].S) })
		return fixed("CATALOG_NAME SCHEMA_NAME DEFAULT_CHARACTER_SET_NAME DEFAULT_COLLATION_NAME SQL_PATH DEFAULT_ENCRYPTION", rows), nil
	case "ENGINES":
		return fixed("ENGINE SUPPORT COMMENT TRANSACTIONS XA SAVEPOINTS", []store.Row{
			listed(engineName, "DEFAULT", "Distributed key-value store", "YES", "NO", "NO")}), nil
	case "TABLES":
		tables := tablesOf(c, "")
		status := tableStatus(tables)
		l := &listing{cols: append(columnsNamed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME TABLE_TYPE"), status.cols[1:]...)}
		for i, name := range strings.Fields("ENGINE VERSION ROW_FORMAT TABLE_ROWS AVG_ROW_LENGTH DATA_LENGTH MAX_DATA_LENGTH INDEX_LENGTH " +
			"DATA_FREE AUTO_INCREMENT CREATE_TIME UPDATE_TIME CHECK_TIME TABLE_COLLATION CHECKSUM CREATE_OPTIONS TABLE_COMMENT") {
			l.cols[4+i].name = name
		}
		l.rows = func(x *execution, used []bool) ([]store.Row, error) {
			rows, err := status.rows(x, used[3:])
			for i := range rows {
				rows[i] = append(listed(catalog, tables[i].Schema, tables[i].Name, "BASE TABLE"), rows[i][1:]...)
			}
			return rows, err
		}
		return l, nil
	case "COLUMNS":
		var rows []store.Row
		for _, t := range tablesOf(c, "") {
			position := 0
			for i, col := range t.Columns {
				if col.Hidden {
					continue
				}
				position++
				var chars, bytes, precision, scale, fraction, charset, collation any
				dataType := string(col.Type)
				switch {
				case col.Type.IsText():
					chars, bytes, charset, collation = col.Length, col.Length*4, charsetName, collationName
					if col.Type == store.Text {
						bytes, dataType = col.Length, textTypeName(col)
					}
					if col.Binary {
						bytes, charset, collation = col.Length, nil, nil
						dataType, _, _ = strings.Cut(columnTypeName(col), "(")
					}
				case col.Type == store.DecimalType:
					precision, scale = col.Length, col.Scale
				case col.Type == store.FloatType:
					precision = 12
				case col.Type == store.DoubleType:
					precision = 22
				case col.Type == store.DateType:
				case col.Type.IsTime():
					fraction = col.Scale
				default:
					precision, scale = integerDigits(col), 0
				}
				rows = append(rows, listed(catalog, t.Schema, t.Name, col.Name, position, columnDefault(col), yesNo(!col.NotNull), dataType,
					chars, bytes, precision, scale, fraction, charset, collation, columnTypeName(col), columnKey(t, i), columnExtra(col), privileges, "", ""))
			}
		}
		return fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME ORDINAL_POSITION# COLUMN_DEFAULT IS_NULLABLE DATA_TYPE "+
			"CHARACTER_MAXIMUM_LENGTH# CHARACTER_OCTET_LENGTH# NUMERIC_PRECISION# NUMERIC_SCALE# DATETIME_PRECISION# CHARACTER_SET_NAME "+
			"COLLATION_NAME COLUMN_TYPE COLUMN_KEY EXTRA PRIVILEGES COLUMN_COMMENT GENERATION_EXPRESSION", rows), nil
	case "STATISTICS":
		var rows []store.Row
		for _, t := range tablesOf(c, "") {
			indexParts(t, func(kind, name string, unique bool, seq int, col *store.Column, prefix any) {
				nonUnique, null := 1, ""
				if unique {
					nonUnique = 0
				}
				if !col.NotNull {
					null = "YES"
				}
				rows = append(rows, listed(catalog, t.Schema, t.Name, nonUnique, t.Schema, name, seq, col.Name, collationOf(kind), nil, prefix, nil, null,
					kind, "", "", "YES", nil))
			})
		}
		return fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME NON_UNIQUE# INDEX_SCHEMA INDEX_NAME SEQ_IN_INDEX# COLUMN_NAME COLLATION CARDINALITY# "+
			"SUB_PART# PACKED NULLABLE INDEX_TYPE COMMENT INDEX_COMMENT IS_VISIBLE EXPRESSION", rows), nil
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

// collationOf tells that an index is sorted, if it is.
func collationOf(kind string) any {
	if kind == "FULLTEXT" {
		return nil
	}
	return "A"
}
