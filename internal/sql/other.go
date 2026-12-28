package sql

import (
	"errors"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Version is what FunDB reports as its version. Clients use the leading
// MySQL version to decide which protocol features they can rely on.
const Version = "8.4.0-FunDB-0.1.0"

// numberParams numbers the parameter markers from left to right.
func numberParams(n ast.Node) int {
	c := &paramCollector{}
	n.Accept(c)
	slices.SortFunc(c.found, func(a, b *driver.ParamMarkerExpr) int { return a.Offset - b.Offset })
	for i, p := range c.found {
		p.Order = i
	}
	return len(c.found)
}

type paramCollector struct{ found []*driver.ParamMarkerExpr }

func (c *paramCollector) Enter(n ast.Node) (ast.Node, bool) {
	if p, isParam := n.(*driver.ParamMarkerExpr); isParam {
		c.found = append(c.found, p)
	}
	return n, false
}

func (c *paramCollector) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// other executes everything that is not DML on a table.
func (s *Session) other(n ast.StmtNode, binary bool) (*mysql.Result, error) {
	switch x := n.(type) {
	case *ast.SelectStmt:
		return s.selectValues(x, binary)
	case *ast.UseStmt:
		return ok(0, 0), s.UseDB(x.DBName)
	case *ast.SetStmt:
		return ok(0, 0), s.set(x)
	case *ast.BeginStmt:
		if err := s.endTxn(true); err != nil {
			return nil, err
		}
		return ok(0, 0), s.begin()
	case *ast.CommitStmt:
		return ok(0, 0), s.endTxn(true)
	case *ast.RollbackStmt:
		if x.SavepointName != "" {
			return nil, unsupported("savepoints")
		}
		return ok(0, 0), s.endTxn(false)
	case *ast.ShowStmt:
		return s.show(x, binary)
	case ast.DDLNode:
		if err := s.endTxn(true); err != nil { // DDL commits implicitly
			return nil, err
		}
		return s.ddl(x)
	}
	return nil, unsupported("this statement")
}

// variables are the system variables clients commonly read. FunDB has no
// other settings, so changing any but the session ones below is an error.
func (s *Session) variables() map[string]store.Value {
	isolation := "REPEATABLE-READ"
	if s.serializable {
		isolation = "SERIALIZABLE"
	}
	autocommit := int64(0)
	if s.autocommit {
		autocommit = 1
	}
	str, num := store.StringValue, store.IntValue
	return map[string]store.Value{
		"version": str(Version), "version_comment": str("FunDB, a MySQL-compatible layer on FoundationDB"),
		"autocommit": num(autocommit), "transaction_isolation": str(isolation), "tx_isolation": str(isolation),
		"transaction_read_only": num(0), "tx_read_only": num(0),
		"character_set_client": str("utf8mb4"), "character_set_connection": str("utf8mb4"),
		"character_set_results": str("utf8mb4"), "character_set_server": str("utf8mb4"),
		"character_set_database": str("utf8mb4"), "character_set_system": str("utf8mb3"),
		"collation_connection": str("utf8mb4_0900_ai_ci"), "collation_server": str("utf8mb4_0900_ai_ci"),
		"collation_database": str("utf8mb4_0900_ai_ci"),
		"sql_mode":           str("ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION"),
		"max_allowed_packet": num(MaxAllowedPacket), "lower_case_table_names": num(0),
		"wait_timeout": num(28800), "interactive_timeout": num(28800),
		"net_write_timeout": num(60), "net_read_timeout": num(30), "net_buffer_length": num(16384),
		"auto_increment_increment": num(1), "auto_increment_offset": num(1),
		"time_zone": str("SYSTEM"), "system_time_zone": str("UTC"),
		"init_connect": str(""), "license": str("Apache-2.0"), "default_storage_engine": str("FoundationDB"),
	}
}

// MaxAllowedPacket is the largest statement a client may send.
const MaxAllowedPacket = 64 << 20

// selectValues executes a SELECT without a table.
func (s *Session) selectValues(x *ast.SelectStmt, binary bool) (*mysql.Result, error) {
	if x.Where != nil || x.GroupBy != nil || x.Having != nil || x.OrderBy != nil || x.Kind != ast.SelectStmtKindSelect {
		return nil, unsupported("this form of SELECT")
	}
	b := &resultBuilder{binary: binary}
	var vals []store.Value
	for _, f := range x.Fields.Fields {
		if f.WildCard != nil {
			return nil, mysql.NewDefaultError(mysql.ER_NO_TABLES_USED)
		}
		v, err := s.value(f.Expr)
		if err != nil {
			return nil, err
		}
		vals = append(vals, v)
		b.fields = append(b.fields, valueField(fieldName(f), v))
	}
	limit := uint64(1)
	if x.Limit != nil {
		n, err := constant(x.Limit.Count)
		if err != nil {
			return nil, err
		}
		if n.param >= 0 || x.Limit.Offset != nil {
			return nil, unsupported("this LIMIT without a table")
		}
		if limit, err = rowCount(&n, nil, 1); err != nil {
			return nil, err
		}
	}
	if limit > 0 {
		b.add(func(i int) store.Value { return vals[i] })
	}
	return b.result(), nil
}

func (s *Session) value(e ast.ExprNode) (store.Value, error) {
	switch x := e.(type) {
	case *ast.VariableExpr:
		if !x.IsSystem {
			return store.Value{}, unsupported("user variables")
		}
		if v, known := s.variables()[strings.ToLower(x.Name)]; known {
			return v, nil
		}
		return store.Value{}, mysql.NewDefaultError(mysql.ER_UNKNOWN_SYSTEM_VARIABLE, x.Name)
	case *ast.FuncCallExpr:
		if len(x.Args) == 0 {
			switch x.FnName.L {
			case "version":
				return store.StringValue(Version), nil
			case "database", "schema":
				if s.schema == "" {
					return store.Value{}, nil
				}
				return store.StringValue(s.schema), nil
			case "user", "current_user", "session_user", "system_user":
				return store.StringValue(s.conn.GetUser() + "@%"), nil
			case "connection_id":
				return store.UintValue(uint64(s.conn.ConnectionID())), nil
			case "last_insert_id":
				return store.UintValue(s.lastInsertID), nil
			}
		}
		return store.Value{}, unsupported("the function " + x.FnName.O + "()")
	}
	c, err := constant(e)
	if err == nil && c.param >= 0 {
		err = unsupported("parameters in the select list")
	}
	return c.val, err
}

func (s *Session) set(x *ast.SetStmt) error {
	for _, v := range x.Variables {
		name := strings.ToLower(v.Name)
		if v.Name == ast.SetNames || v.Name == ast.SetCharset {
			charset := ""
			if c, isValue := v.Value.(*driver.ValueExpr); isValue {
				charset = strings.ToLower(c.GetString())
			}
			switch charset {
			case "utf8mb4", "utf8", "utf8mb3", "":
				continue
			}
			return unsupported("the character set " + charset)
		}
		if !v.IsSystem {
			return unsupported("user variables")
		}
		if v.IsGlobal || v.IsInstance {
			return unsupported("changing global variables")
		}
		val, err := s.setting(v.Value)
		if err != nil {
			return err
		}
		if err := s.setVariable(name, val); err != nil {
			return err
		}
	}
	return nil
}

// setting evaluates the right side of SET, where words like ON are text.
func (s *Session) setting(e ast.ExprNode) (string, error) {
	switch x := e.(type) {
	case *ast.ColumnNameExpr:
		return x.Name.Name.O, nil
	case *ast.DefaultExpr:
		return "DEFAULT", nil
	}
	v, err := s.value(e)
	return v.String(), err
}

func (s *Session) setVariable(name, val string) error {
	bad := mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val)
	switch name {
	case "autocommit":
		switch strings.ToUpper(val) {
		case "1", "ON", "TRUE", "DEFAULT":
			if !s.autocommit {
				if err := s.endTxn(true); err != nil {
					return err
				}
			}
			s.autocommit = true
			s.conn.SetStatus(mysql.SERVER_STATUS_AUTOCOMMIT)
		case "0", "OFF", "FALSE":
			s.autocommit = false
			s.conn.UnsetStatus(mysql.SERVER_STATUS_AUTOCOMMIT)
		default:
			return bad
		}
		return nil
	case "transaction_isolation", "tx_isolation", "tx_isolation_one_shot":
		if s.txn != nil {
			return mysql.NewDefaultError(mysql.ER_CANT_CHANGE_TX_CHARACTERISTICS)
		}
		if name == "tx_isolation_one_shot" {
			return unsupported("SET TRANSACTION for a single transaction; use SET SESSION TRANSACTION")
		}
		switch strings.ToUpper(val) {
		case "REPEATABLE-READ", "DEFAULT":
			s.serializable = false
		case "SERIALIZABLE":
			s.serializable = true
		case "READ-COMMITTED", "READ-UNCOMMITTED":
			return unsupported("isolation levels below REPEATABLE READ")
		default:
			return bad
		}
		return nil
	}
	cur, known := s.variables()[name]
	if !known {
		return mysql.NewDefaultError(mysql.ER_UNKNOWN_SYSTEM_VARIABLE, name)
	}
	// Clients often set what is already the case.
	if strings.EqualFold(cur.String(), val) || strings.EqualFold(val, "DEFAULT") {
		return nil
	}
	switch name {
	case "character_set_client", "character_set_connection", "character_set_results", "collation_connection":
		if strings.HasPrefix(strings.ToLower(val), "utf8") || val == "NULL" {
			return nil
		}
	case "wait_timeout", "interactive_timeout", "net_write_timeout", "net_read_timeout":
		return nil // connections do not time out
	}
	return unsupported("changing the variable " + name)
}

func (s *Session) show(x *ast.ShowStmt, binary bool) (*mysql.Result, error) {
	if x.Where != nil {
		return nil, unsupported("SHOW ... WHERE")
	}
	match := func(string) bool { return true }
	if x.Pattern != nil {
		p, err := constant(x.Pattern.Pattern)
		if err != nil {
			return nil, err
		}
		match = func(name string) bool { return like(strings.ToLower(p.val.S), strings.ToLower(name)) }
	}
	switch x.Tp {
	case ast.ShowWarnings, ast.ShowErrors:
		return stringResult(binary, []string{"Level", "Code", "Message"}), nil
	case ast.ShowVariables:
		var rows [][]string
		for name, v := range s.variables() {
			if match(name) {
				rows = append(rows, []string{name, v.String()})
			}
		}
		slices.SortFunc(rows, func(a, b []string) int { return strings.Compare(a[0], b[0]) })
		return stringResult(binary, []string{"Variable_name", "Value"}, rows...), nil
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
	var rows [][]string
	switch x.Tp {
	case ast.ShowDatabases:
		for name := range c.Schemas {
			if match(name) {
				rows = append(rows, []string{name})
			}
		}
		slices.SortFunc(rows, slices.Compare)
		return stringResult(binary, []string{"Database"}, rows...), nil
	case ast.ShowTables:
		if x.Full {
			return nil, unsupported("SHOW FULL TABLES")
		}
		schema := x.DBName
		if schema == "" {
			schema = s.schema
		}
		if schema == "" {
			return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
		}
		if c.Schemas[schema] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
		}
		for name := range c.Schemas[schema].Tables {
			if match(name) {
				rows = append(rows, []string{name})
			}
		}
		slices.SortFunc(rows, slices.Compare)
		return stringResult(binary, []string{"Tables_in_" + schema}, rows...), nil
	case ast.ShowCreateTable:
		t, err := (&planner{catalog: c, schema: s.schema}).resolve(x.Table)
		if err != nil {
			return nil, err
		}
		return stringResult(binary, []string{"Table", "Create Table"}, []string{t.Name, createTableText(t)}), nil
	}
	return nil, unsupported("this SHOW statement")
}

// like matches a LIKE pattern with % and _ wildcards and \ escapes.
func like(p, s string) bool {
	for len(p) > 0 {
		switch {
		case p[0] == '%':
			for i := 0; i <= len(s); i++ {
				if like(p[1:], s[i:]) {
					return true
				}
			}
			return false
		case s == "":
			return false
		case p[0] == '\\' && len(p) > 1:
			p = p[1:]
			if p[0] != s[0] {
				return false
			}
		case p[0] != '_' && p[0] != s[0]:
			return false
		}
		p, s = p[1:], s[1:]
	}
	return s == ""
}

func quoteName(s string) string { return "`" + strings.ReplaceAll(s, "`", "``") + "`" }

func quoteText(s string) string {
	return "'" + strings.NewReplacer(`\`, `\\`, `'`, `''`).Replace(s) + "'"
}

func createTableText(t *store.Table) string {
	var lines []string
	names := func(cols []int) string {
		var q []string
		for _, c := range cols {
			q = append(q, quoteName(t.Columns[c].Name))
		}
		return "(" + strings.Join(q, ",") + ")"
	}
	for _, c := range t.Columns {
		l := "  " + quoteName(c.Name) + " " + string(c.Type)
		if !c.Type.IsInteger() {
			l += "(" + strconv.Itoa(c.Length) + ")"
		}
		if c.Unsigned {
			l += " unsigned"
		}
		if c.NotNull {
			l += " NOT NULL"
		}
		switch {
		case c.AutoInc:
			l += " AUTO_INCREMENT"
		case c.Default != nil && !c.Default.IsNull():
			l += " DEFAULT " + quoteText(c.Default.String())
		case !c.NotNull:
			l += " DEFAULT NULL"
		}
		lines = append(lines, l)
	}
	lines = append(lines, "  PRIMARY KEY "+names(t.PrimaryKey))
	for _, ix := range t.Indexes {
		l := "  KEY "
		if ix.Unique {
			l = "  UNIQUE KEY "
		}
		l += quoteName(ix.Name) + " " + names(ix.Columns)
		if ix.State != store.IndexPublic {
			l += " /* being built */"
		}
		lines = append(lines, l)
	}
	return "CREATE TABLE " + quoteName(t.Name) + " (\n" + strings.Join(lines, ",\n") +
		"\n) ENGINE=FoundationDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci"
}

// ddlError maps storage DDL errors to MySQL ones.
func ddlError(err error, schema, name string) error {
	switch {
	case errors.Is(err, store.ErrSchemaExists):
		return mysql.NewDefaultError(mysql.ER_DB_CREATE_EXISTS, name)
	case errors.Is(err, store.ErrNoSchema):
		return mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
	case errors.Is(err, store.ErrTableExists):
		return mysql.NewDefaultError(mysql.ER_TABLE_EXISTS_ERROR, name)
	case errors.Is(err, store.ErrNoTable):
		return mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
	case errors.Is(err, store.ErrIndexExists):
		return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, name)
	case errors.Is(err, store.ErrNoIndex):
		return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name)
	}
	return toMySQL(err)
}
