package sql

import (
	"errors"
	"fmt"
	"regexp"
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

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
	columns []*ast.ColumnName
	params  []*driver.ParamMarkerExpr
	limits  []*driver.ParamMarkerExpr // those of LIMIT and OFFSET
	tables  bool
}

func (c *collector) Enter(n ast.Node) (ast.Node, bool) {
	switch x := n.(type) {
	case *driver.ParamMarkerExpr:
		c.params = append(c.params, x)
	case *ast.Limit:
		for _, e := range []ast.ExprNode{x.Count, x.Offset} {
			if p, ok := e.(*driver.ParamMarkerExpr); ok {
				c.limits = append(c.limits, p)
			}
		}
	case *ast.ColumnName:
		c.columns = append(c.columns, x)
	case *ast.TableName:
		c.tables = true
	case *ast.FuncCallExpr:
		c.tables = c.tables || x.Schema.O != "" || !isFunction(x.FnName.L) || onlyInMariaDB(x.FnName.L) // perhaps a stored function
	}
	return n, false
}

func (c *collector) Leave(n ast.Node) (ast.Node, bool) { return n, true }

// other executes everything that is not DML on a table.
func (s *Session) other(n ast.StmtNode, binary bool) (*mysql.Result, error) {
	if err := s.forbidden(n); err != nil {
		return nil, err
	}
	if err := s.authorize(n); err != nil {
		return nil, err
	}
	switch x := n.(type) {
	case *custom:
		if err := s.lockedOut(x); err != nil {
			return nil, err
		}
		if x.ddl && (s.locked == nil || x.kind == "TRIGGER") {
			if err := s.endTxn(true); err != nil {
				return nil, err
			}
		}
		return x.run(s, binary)
	case *ast.LoadDataStmt:
		return s.loadData(x)
	case *ast.CallStmt:
		return s.call(x)
	case *ast.KillStmt:
		return s.kill(x)
	case *ast.UseStmt:
		return ok(0, 0), s.UseDB(x.DBName)
	case *ast.SetStmt:
		s.once = oneTransaction.MatchString(x.Text())
		defer func() { s.once = false }()
		return ok(0, 0), s.set(x)
	case *ast.BeginStmt:
		if err := s.endTxn(true); err != nil {
			return nil, err
		}
		s.unlockTables()
		if err := s.begin(); err != nil {
			return nil, err
		}
		s.noWrites = s.noWrites || x.ReadOnly
		if atOnce.MatchString(x.Text()) && s.level == "REPEATABLE-READ" {
			if err := s.txn.Snapshot(); err != nil {
				return nil, toMySQL(err)
			}
		}
		return ok(0, 0), nil
	case *ast.SavepointStmt:
		return ok(0, 0), s.savepoint(x.Name)
	case *ast.ReleaseSavepointStmt:
		return ok(0, 0), s.backTo(x.Name, true)
	case *ast.FlushStmt:
		if x.ReadLock {
			return nil, unsupported("FLUSH TABLES WITH READ LOCK")
		}
		return ok(0, 0), nil
	case *ast.CommitStmt:
		return ok(0, 0), s.chain(true, s.completion(x.CompletionType, x.Text()))
	case *ast.RollbackStmt:
		if x.SavepointName != "" {
			return ok(0, 0), s.backTo(x.SavepointName, false)
		}
		return ok(0, 0), s.chain(false, s.completion(x.CompletionType, x.Text()))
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
	case *ast.AnalyzeTableStmt: // ALTER TABLE ... ANALYZE PARTITION
		if err := s.endTxn(true); err != nil {
			return nil, err
		}
		return s.partitionUpkeep(x.TableNames[0], "analyze", partitionNames(namesOf(x.PartitionNames)), binary)
	case ast.DDLNode:
		if err := s.lockedOut(n); err != nil {
			return nil, err
		}
		if temporary(n) {
			return s.ddl(x)
		}
		if err := s.endTxn(true); err != nil { // DDL commits implicitly
			return nil, err
		}
		if alter, is := x.(*ast.AlterTableStmt); is {
			if r, done, err := s.partitionStatement(alter, binary); done {
				return r, err
			}
		}
		return s.ddl(x)
	}
	return nil, unsupported("this statement")
}

var (
	oneTransaction = regexp.MustCompile(`(?is)^\s*set\s+transaction\b`)
	noChain        = regexp.MustCompile(`(?is)\bno\s+(chain|release)\b`)
)

// completion applies the variable completion_type.
func (s *Session) completion(given ast.CompletionType, text string) ast.CompletionType {
	if n, _ := s.systemVar("completion_type", false); given == ast.CompletionTypeDefault && !noChain.MatchString(text) {
		switch strings.ToUpper(n.String()) {
		case "1", "CHAIN":
			return ast.CompletionTypeChain
		}
	}
	return given
}

// forbidden checks that a statement may run in a stored function or trigger,
// and whether a read-only transaction allows it.
func (s *Session) forbidden(n ast.StmtNode) error {
	_, isDDL := n.(ast.DDLNode)
	c, isCustom := n.(*custom)
	isDDL = isDDL || isCustom && c.ddl
	if isDDL && (s.txn != nil && s.noWrites || s.txn == nil && (s.readOnly || s.nextReadOnly)) {
		return mysql.NewDefaultError(mysql.ER_CANT_EXECUTE_IN_READ_ONLY_TRANSACTION)
	}
	if s.inner == nil {
		return nil
	}
	switch x := n.(type) {
	case *ast.PrepareStmt, *ast.ExecuteStmt, *ast.DeallocateStmt:
		return mysql.NewError(1336, "Dynamic SQL is not allowed in stored function or trigger")
	case *ast.FlushStmt:
		return mysql.NewError(1336, "FLUSH is not allowed in stored function or trigger")
	case *ast.BeginStmt, *ast.CommitStmt:
		isDDL = true
	case *ast.RollbackStmt:
		isDDL = x.SavepointName == ""
	}
	if isDDL && !temporary(n) {
		return mysql.NewError(1422, "Explicit or implicit commit is not allowed in stored function or trigger.")
	}
	return nil
}

// chain ends the transaction and, for AND CHAIN, begins one like it.
func (s *Session) chain(commit bool, then ast.CompletionType) error {
	level, noWrites := s.level, s.noWrites
	if err := s.endTxn(commit); err != nil || then != ast.CompletionTypeChain {
		return err
	}
	if err := s.begin(); err != nil {
		return err
	}
	if level != "" {
		s.level, s.noWrites = level, noWrites
	}
	return nil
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
	return "'" + strings.NewReplacer(`\`, `\\`, `'`, `''`, "\n", `\n`, "\r", `\r`, "\x00", `\0`).Replace(s) + "'"
}

// indexNotes is what follows the columns of an index in SHOW CREATE TABLE.
func (s *Session) indexNotes(ix *store.Index) (l string) {
	if ix.Comment != "" {
		l += " COMMENT " + quoteText(ix.Comment)
	}
	if ix.Invisible && s.maria() {
		l += " IGNORED"
	} else if ix.Invisible {
		l += " /*!80000 INVISIBLE */"
	}
	return l
}

// collationText returns the name of a collation, in the binary log also one that MySQL has.
func (s *Session) collationText(c store.Collation) string {
	if s.logging {
		return loggedCollation(c)
	}
	return c.String()
}

func (s *Session) createTableText(t *store.Table) string {
	var lines []string
	names := func(ix *store.Index, cols []int) string {
		var q []string
		for i, c := range cols {
			name := quoteName(t.Columns[c].Name)
			if t.Columns[c].Hidden {
				name = "(" + s.expression(t.Columns[c].Generated) + ")"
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
		if c.Hidden || c.Implicit {
			continue
		}
		l := "  " + quoteName(c.Name) + " " + s.typeName(c)
		if c.RowTime != "" {
			l += " GENERATED ALWAYS AS ROW " + strings.ToUpper(c.RowTime)
			if c.Invisible {
				l += " INVISIBLE"
			}
			if c.Comment != "" {
				l += " COMMENT " + quoteText(c.Comment)
			}
			lines = append(lines, l)
			continue
		}
		if s.maria() {
			l += s.compressionText(c)
		}
		if c.Type.IsText() && !c.Binary || c.Type.IsList() {
			if c.Collation != t.Collation {
				l += " CHARACTER SET " + charsetName
			}
			if c.Collation != t.Collation || c.Collation != store.IgnoreCase && !s.maria() {
				l += " COLLATE " + s.collationText(c.Collation)
			}
		}
		if c.Generated != "" {
			l += " GENERATED ALWAYS AS (" + s.expression(c.Generated) + ") " + map[bool]string{true: "STORED", false: "VIRTUAL"}[c.Stored]
		}
		if c.NotNull {
			l += " NOT NULL"
		} else if c.Type == store.TimestampType {
			l += " NULL"
		}
		if c.SRID != nil && !s.maria() {
			l += fmt.Sprintf(" /*!80003 SRID %d */", *c.SRID)
		}
		if !s.maria() {
			l += s.compressionText(c)
		}
		switch {
		case c.Generated != "":
		case c.AutoInc && c.DefaultExpr == "":
			l += " AUTO_INCREMENT"
		case s.defaultClause(c) != "":
			l += " DEFAULT " + s.defaultClause(c)
		case !c.NotNull && (c.Type != store.Text || s.maria()):
			l += " DEFAULT NULL"
		}
		if c.UpdateNow {
			l += " ON UPDATE " + s.nowText(c)
		}
		if c.Storage != "" {
			l += " " + ownComment + " STORAGE " + strings.ToUpper(c.Storage) + " */"
		}
		if c.Unversioned {
			l += " WITHOUT SYSTEM VERSIONING"
		}
		if c.Invisible && s.maria() {
			l += " INVISIBLE"
		} else if c.Invisible {
			l += " /*!80023 INVISIBLE */"
		}
		if c.Comment != "" {
			l += " COMMENT " + quoteText(c.Comment)
		}
		for _, k := range t.Checks {
			if s.maria() && k.Column != "" && strings.EqualFold(k.Column, c.Name) {
				l += " CHECK (" + s.expression(k.Expr) + ")"
			}
		}
		lines = append(lines, l)
	}
	if p := t.Period; p != nil {
		lines = append(lines, "  PERIOD FOR "+quoteName(p.Name)+" ("+quoteName(t.Columns[p.Start].Name)+", "+quoteName(t.Columns[p.End].Name)+")")
	}
	key := func(ix *store.Index, cols []int, unique, ofPeriod bool) string {
		if ofPeriod {
			text := names(ix, cols[:len(cols)-2])
			return text[:len(text)-1] + "," + quoteName(t.Period.Name) + " WITHOUT OVERLAPS)"
		}
		return names(ix, withRowEnd(t, cols, unique))
	}
	if !t.Columns[t.PrimaryKey[0]].Hidden {
		lines = append(lines, "  PRIMARY KEY "+key(nil, t.PrimaryKey, true, t.KeyPeriod))
	}
	for _, ix := range sortedIndexes(t) {
		if ix.Spatial != nil {
			lines = append(lines, "  SPATIAL KEY "+quoteName(ix.Name)+" "+names(nil, ix.Columns)+s.indexNotes(ix))
			continue
		}
		l := "  KEY "
		if ix.Unique {
			l = "  UNIQUE KEY "
		}
		if ix.Name == "PRIMARY" {
			l = "  PRIMARY KEY " + key(ix, ix.Columns, true, false)
		} else {
			l += quoteName(ix.Name) + " " + key(ix, ix.Columns, ix.Unique, ix.Period)
		}
		l += includeText(t, ix)
		if ix.State != store.IndexPublic {
			l += " /* being built */"
		}
		lines = append(lines, l+s.indexNotes(ix))
	}
	for _, ix := range t.FullText {
		if ix.Vector != nil {
			lines = append(lines, s.vectorKeyText(ix, t.Columns[ix.Columns[0]]))
			continue
		}
		if ix.Spatial != nil {
			continue
		}
		l := "  FULLTEXT KEY " + quoteName(ix.Name) + " " + names(nil, ix.Columns)
		if ix.Text != nil && ix.Text.Ngram {
			l += " /*!50100 WITH PARSER `ngram` */ "
		}
		lines = append(lines, l)
	}
	keys := slices.Clone(t.ForeignKeys)
	slices.SortFunc(keys, func(a, b *store.ForeignKey) int { return strings.Compare(a.Name, b.Name) })
	for _, k := range keys {
		lines = append(lines, "  "+s.keyText(k, t.Columns, t.Schema))
	}
	if t.Versioning != nil && !t.Versioning.Implicit {
		start, end := t.RowTimes()
		lines = append(lines, "  PERIOD FOR SYSTEM_TIME ("+quoteName(t.Columns[start].Name)+", "+quoteName(t.Columns[end].Name)+")")
	}
	for _, c := range sortedChecks(t) {
		if s.maria() && c.Column != "" || c.Period && t.Period != nil {
			continue
		}
		l := "  CONSTRAINT " + quoteName(c.Name) + " CHECK (" + s.expression(c.Expr) + ")"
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
	if t.Versioning != nil {
		comment += " WITH SYSTEM VERSIONING"
	}
	partitions := ""
	if t.Partitioning != nil {
		partitions = s.partitionText(t.Partitioning)
	}
	return "CREATE " + kind + quoteName(t.Name) + " (\n" + strings.Join(lines, ",\n") +
		"\n) ENGINE=" + engineName + " DEFAULT CHARSET=" + charsetName + " COLLATE=" + s.collationText(t.Collation) + comment + partitions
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
	case errors.Is(err, store.ErrLogCopying):
		return mysql.NewError(mysql.ER_LOCK_WAIT_TIMEOUT, "Table '"+name+"' is being copied to the binary log; try again when @@fundb_binlog is ON")
	case errors.Is(err, store.ErrNoIndex):
		return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name)
	}
	return toMySQL(err)
}
