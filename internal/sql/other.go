package sql

import (
	"errors"
	"fmt"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Version is what FunDB reports as its version. Clients use the leading
// MySQL version to decide which protocol features they can rely on.
const Version = "8.4.0-FunDB-0.1.0"

// inspect numbers the parameter markers from left to right and reports
// whether the statement names a table.
func inspect(n ast.Node) (params int, tables bool) {
	c := &collector{}
	n.Accept(c)
	slices.SortFunc(c.params, func(a, b *driver.ParamMarkerExpr) int { return a.Offset - b.Offset })
	for i, p := range c.params {
		p.Order = i
	}
	return len(c.params), c.tables
}

type collector struct {
	params []*driver.ParamMarkerExpr
	tables bool
}

func (c *collector) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *driver.ParamMarkerExpr:
		c.params = append(c.params, x)
	case *ast.TableName:
		c.tables = true
	}
	return n, false
}

func (c *collector) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// other executes everything that is not DML on a table.
func (s *Session) other(n ast.StmtNode, binary bool) (*mysql.Result, error) {
	switch x := n.(type) {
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
	case *ast.ExplainStmt:
		if describe, isShow := x.Stmt.(*ast.ShowStmt); isShow { // DESCRIBE table
			return s.show(describe, binary)
		}
		return nil, unsupported("EXPLAIN")
	case ast.DDLNode:
		if temporary(n) {
			return s.ddl(x)
		}
		if err := s.endTxn(true); err != nil { // DDL commits implicitly
			return nil, err
		}
		return s.ddl(x)
	}
	return nil, unsupported("this statement")
}

// temporary reports whether n creates or drops temporary tables only, which
// does not end the transaction.
func temporary(n ast.StmtNode) bool {
	switch x := n.(type) {
	case *ast.CreateTableStmt:
		return x.TemporaryKeyword != ast.TemporaryNone
	case *ast.DropTableStmt:
		return x.TemporaryKeyword != ast.TemporaryNone
	}
	return false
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
	vars := map[string]store.Value{
		"version": str(Version), "version_comment": str("FunDB, a MySQL-compatible layer on FoundationDB"),
		"autocommit": num(autocommit), "transaction_isolation": str(isolation), "tx_isolation": str(isolation),
		"transaction_read_only": num(0), "tx_read_only": num(0),
		"character_set_client": str("utf8mb4"), "character_set_connection": str("utf8mb4"),
		"character_set_results": str("utf8mb4"), "character_set_server": str("utf8mb4"),
		"character_set_database": str("utf8mb4"), "character_set_system": str("utf8mb3"),
		"collation_connection": str(s.collation), "collation_server": str("utf8mb4_0900_ai_ci"),
		"collation_database": str("utf8mb4_0900_ai_ci"),
		"sql_mode":           str(s.modes.text), "group_concat_max_len": num(maxGroupConcat),
		"max_allowed_packet": num(MaxAllowedPacket), "lower_case_table_names": num(0),
		"information_schema_stats_expiry": num(0), "sql_quote_show_create": num(1), "wait_timeout": num(28800), "interactive_timeout": num(28800),
		"net_write_timeout": num(60), "net_read_timeout": num(30), "net_buffer_length": num(16384),
		"auto_increment_increment": num(1), "auto_increment_offset": num(1),
		"time_zone": str("SYSTEM"), "system_time_zone": str("UTC"),
		"init_connect": str(""), "license": str("Apache-2.0"), "default_storage_engine": str(engineName), "default_tmp_storage_engine": str(engineName),
	}
	vars[bulkLoad] = num(0)
	if s.bulkLoad {
		vars[bulkLoad] = num(1)
	}
	for name, v := range s.switches {
		vars[name] = num(v)
	}
	return vars
}

// bulkLoad is the setting that lets FunDB commit a transaction in parts when it
// gets near FoundationDB's limits, for loading data with programs that use few
// large transactions. ROLLBACK then undoes only the last part.
const bulkLoad = "fundb_bulk_load"

// MaxAllowedPacket is the largest statement a client may send.
const MaxAllowedPacket = 64 << 20

// evaluate computes an expression outside a DML statement.
func (s *Session) evaluate(n ast.ExprNode) (store.Value, error) {
	c := &scope{planner: &planner{session: s, catalog: &store.Catalog{}, schema: s.schema}, block: &block{}, clause: "field list"}
	e, err := c.compile(n)
	if err != nil {
		return store.Value{}, err
	}
	return e.eval(&env{execution: s.execution(nil, nil)})
}

func (s *Session) set(x *ast.SetStmt) error {
	for _, v := range x.Variables {
		name := strings.ToLower(v.Name)
		if v.Name == ast.SetNames || v.Name == ast.SetCharset {
			charset := ""
			if c, isValue := v.Value.(*driver.ValueExpr); isValue {
				charset = strings.ToLower(c.GetString())
			}
			if !accepted(charset) {
				return unsupported("the character set " + charset)
			}
			name := collationName
			if v.ExtendValue != nil {
				name = strings.ToLower(v.ExtendValue.GetString())
			}
			c, known := collationFor(name)
			if !known {
				return unsupported("the collation " + name)
			}
			s.collation, s.text = name, c
			continue
		}
		if !v.IsSystem {
			val, err := s.evaluate(v.Value)
			if err != nil {
				return err
			}
			s.setUserVar(name, val)
			continue
		}
		val, err := s.setting(v.Value)
		if err != nil {
			return err
		}
		if v.IsGlobal || v.IsInstance {
			if name != bulkLoad {
				return unsupported("changing the global variable " + name)
			}
			on, err := parseSwitch(name, val)
			if err != nil {
				return err
			}
			s.global.BulkLoad.Store(on)
			continue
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
	v, err := s.evaluate(e)
	return v.String(), err
}

func parseSwitch(name, val string) (bool, error) {
	switch strings.ToUpper(val) {
	case "1", "ON", "TRUE":
		return true, nil
	case "0", "OFF", "FALSE":
		return false, nil
	}
	return false, mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val)
}

func (s *Session) setVariable(name, val string) error {
	bad := mysql.NewDefaultError(mysql.ER_WRONG_VALUE_FOR_VAR, name, val)
	switch name {
	case "sql_mode":
		return s.setModes(val)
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
	if _, known := s.switches[name]; known {
		on, err := parseSwitch(name, val)
		if s.switches[name] = 0; on || strings.EqualFold(val, "DEFAULT") {
			s.switches[name], err = 1, nil
		}
		return err
	}
	if name == bulkLoad {
		on, err := parseSwitch(name, val)
		s.bulkLoad = on
		return err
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
	case "collation_connection":
		if c, known := collationFor(val); known {
			s.collation, s.text = strings.ToLower(val), c
			return nil
		}
	case "character_set_client", "character_set_connection", "character_set_results":
		if strings.HasPrefix(strings.ToLower(val), "utf8") || val == "NULL" {
			return nil
		}
		if name == "character_set_results" && strings.EqualFold(val, "binary") {
			return nil // text as it is stored, which is utf8mb4 (mysqldump)
		}
	case "time_zone":
		if strings.EqualFold(val, "UTC") || val == "+00:00" || val == "-00:00" {
			return nil
		}
	case "default_storage_engine", "default_tmp_storage_engine":
		return nil // there is only one, whatever CREATE TABLE says
	case "sql_quote_show_create":
		if val == "1" || strings.EqualFold(val, "ON") {
			return nil
		}
	case "information_schema_stats_expiry":
		return nil // statistics are not cached
	case "wait_timeout", "interactive_timeout", "net_write_timeout", "net_read_timeout":
		return nil // connections do not time out
	}
	return unsupported("changing the variable " + name)
}

func quoteName(s string) string { return "`" + strings.ReplaceAll(s, "`", "``") + "`" }

func quoteText(s string) string {
	return "'" + strings.NewReplacer(`\`, `\\`, `'`, `''`).Replace(s) + "'"
}

func createTableText(t *store.Table) string {
	var lines []string
	names := func(ix *store.Index, cols []int) string {
		var q []string
		for i, c := range cols {
			name := quoteName(t.Columns[c].Name)
			if t.Columns[c].Hidden {
				name = "(" + t.Columns[c].Generated + ")"
			}
			if n := ix.Prefix(i); n > 0 {
				name += fmt.Sprintf("(%d)", n)
			}
			if ix != nil && i < len(ix.Desc) && ix.Desc[i] {
				name += " DESC"
			}
			q = append(q, name)
		}
		return "(" + strings.Join(q, ",") + ")"
	}
	for _, c := range t.Columns {
		if c.Hidden {
			continue
		}
		l := "  " + quoteName(c.Name) + " " + columnTypeName(c)
		if c.Type.IsText() && !c.Binary || c.Type.IsList() {
			if c.Collation != t.Collation {
				l += " CHARACTER SET " + charsetName
			}
			if c.Collation != t.Collation || c.Collation != store.IgnoreCase {
				l += " COLLATE " + c.Collation.String()
			}
		}
		if c.Generated != "" {
			l += " GENERATED ALWAYS AS (" + c.Generated + ") " + map[bool]string{true: "STORED", false: "VIRTUAL"}[c.Stored]
		}
		if c.NotNull {
			l += " NOT NULL"
		} else if c.Type == store.TimestampType {
			l += " NULL"
		}
		switch {
		case c.Generated != "":
		case c.DefaultExpr != "":
			l += " DEFAULT (" + c.DefaultExpr + ")"
		case c.AutoInc:
			l += " AUTO_INCREMENT"
		case c.DefaultNow:
			l += " DEFAULT " + currentTimestampText(c)
		case c.Default != nil && !c.Default.IsNull():
			if text := defaultText(c); c.Type == store.BitType {
				l += " DEFAULT " + text
			} else {
				l += " DEFAULT " + quoteText(text)
			}
		case !c.NotNull && c.Type != store.Text:
			l += " DEFAULT NULL"
		}
		if c.UpdateNow {
			l += " ON UPDATE " + currentTimestampText(c)
		}
		if c.Comment != "" {
			l += " COMMENT " + quoteText(c.Comment)
		}
		if c.Invisible {
			l += " /*!80023 INVISIBLE */"
		}
		lines = append(lines, l)
	}
	if !t.Columns[t.PrimaryKey[0]].Hidden {
		lines = append(lines, "  PRIMARY KEY "+names(nil, t.PrimaryKey))
	}
	for _, ix := range t.Indexes {
		l := "  KEY "
		if ix.Unique {
			l = "  UNIQUE KEY "
		}
		l += quoteName(ix.Name) + " " + names(ix, ix.Columns)
		if ix.State != store.IndexPublic {
			l += " /* being built */"
		}
		if ix.Comment != "" {
			l += " COMMENT " + quoteText(ix.Comment)
		}
		if ix.Invisible {
			l += " /*!80000 INVISIBLE */"
		}
		lines = append(lines, l)
	}
	for _, ix := range t.FullText {
		lines = append(lines, "  FULLTEXT KEY "+quoteName(ix.Name)+" "+names(nil, ix.Columns))
	}
	for _, c := range t.Checks {
		l := "  CONSTRAINT " + quoteName(c.Name) + " CHECK (" + c.Expr + ")"
		if c.NotEnforced {
			l += " /*!80016 NOT ENFORCED */"
		}
		lines = append(lines, l)
	}
	comment := ""
	if t.Comment != "" {
		comment = " COMMENT=" + quoteText(t.Comment)
	}
	kind := "TABLE "
	if t.Temporary {
		kind = "TEMPORARY TABLE "
	}
	return "CREATE " + kind + quoteName(t.Name) + " (\n" + strings.Join(lines, ",\n") +
		"\n) ENGINE=" + engineName + " DEFAULT CHARSET=" + charsetName + " COLLATE=" + t.Collation.String() + comment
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
	case errors.Is(err, store.ErrTableTooBig):
		return unsupported("this change of a table with more than a few megabytes of data")
	case errors.Is(err, store.ErrNoIndex):
		return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name)
	}
	return toMySQL(err)
}
