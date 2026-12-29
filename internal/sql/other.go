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
	case *ast.DoStmt:
		return ok(0, 0), s.compute(x.Exprs, func([]store.Value) {})
	case *ast.PrepareStmt:
		return ok(0, 0), s.prepare(x)
	case *ast.ExecuteStmt:
		return s.executeNamed(x, binary)
	case *ast.DeallocateStmt:
		if s.named[strings.ToLower(x.Name)] == nil {
			return nil, unknownStatement(x.Name, "DEALLOCATE PREPARE")
		}
		delete(s.named, strings.ToLower(x.Name))
		return ok(0, 0), nil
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
	case errors.Is(err, store.ErrNotView):
		return mysql.NewError(1347, "'"+schema+"."+name+"' is not BASE TABLE")
	case errors.Is(err, store.ErrIndexExists):
		return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, name)
	case errors.Is(err, store.ErrTableTooBig):
		return unsupported("this change of a table with more than a few megabytes of data")
	case errors.Is(err, store.ErrNoIndex):
		return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name)
	}
	return toMySQL(err)
}
