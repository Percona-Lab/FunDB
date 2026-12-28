package sql

import (
	"errors"
	"strings"
	"unicode/utf8"

	"github.com/apple/foundationdb/bindings/go/src/fdb"
	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/store"
)

func (s *Session) tableName(n *ast.TableName) (schema, name string, err error) {
	schema = n.Schema.O
	if schema == "" {
		schema = s.schema
	}
	if schema == "" {
		return "", "", mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
	}
	return schema, n.Name.O, nil
}

func (s *Session) ddl(n ast.DDLNode) (*mysql.Result, error) {
	switch x := n.(type) {
	case *ast.CreateDatabaseStmt:
		for _, o := range x.Options {
			if !accepted(o.Value) {
				return nil, unsupported("the character set or collation " + o.Value)
			}
		}
		err := s.db.CreateSchema(x.Name.O)
		if errors.Is(err, store.ErrSchemaExists) && x.IfNotExists {
			return ok(1, 0), nil
		}
		if err != nil {
			return nil, ddlError(err, x.Name.O, x.Name.O)
		}
		return ok(1, 0), nil
	case *ast.DropDatabaseStmt:
		tables, err := s.db.DropSchema(x.Name.O)
		if errors.Is(err, store.ErrNoSchema) {
			if x.IfExists {
				return ok(0, 0), nil
			}
			return nil, mysql.NewDefaultError(mysql.ER_DB_DROP_EXISTS, x.Name.O)
		}
		if err != nil {
			return nil, ddlError(err, x.Name.O, x.Name.O)
		}
		if s.schema == x.Name.O {
			s.schema = ""
		}
		return ok(uint64(tables), 0), nil
	case *ast.CreateTableStmt:
		return s.createTable(x)
	case *ast.DropTableStmt:
		if x.IsView {
			return nil, unsupported("views")
		}
		temporaryOnly := x.TemporaryKeyword != ast.TemporaryNone
		var names [][2]string
		for _, t := range x.Tables {
			schema, name, err := s.tableName(t)
			if err != nil {
				return nil, err
			}
			if !s.temps.Drop(schema, name) {
				names = append(names, [2]string{schema, name})
			}
		}
		if s.txn == nil {
			if err := s.temps.Clean(); err != nil {
				return nil, toMySQL(err)
			}
		}
		if len(names) == 0 || temporaryOnly && x.IfExists {
			return ok(0, 0), nil
		}
		missing, err := names, store.ErrNoTable
		if !temporaryOnly {
			missing, err = s.db.DropTables(names, x.IfExists)
		}
		if errors.Is(err, store.ErrNoTable) {
			var q []string
			for _, m := range missing {
				q = append(q, m[0]+"."+m[1])
			}
			return nil, mysql.NewDefaultError(mysql.ER_BAD_TABLE_ERROR, strings.Join(q, ","))
		}
		if err != nil {
			return nil, toMySQL(err)
		}
		return ok(0, 0), nil
	case *ast.CreateIndexStmt:
		return s.createIndex(x)
	case *ast.DropIndexStmt:
		schema, name, err := s.tableName(x.Table)
		if err != nil {
			return nil, err
		}
		if s.temps.Table(schema, name) != nil {
			return s.alterTable(&ast.AlterTableStmt{Table: x.Table, Specs: []*ast.AlterTableSpec{{Tp: ast.AlterTableDropIndex, Name: x.IndexName}}})
		}
		if err := s.db.DropIndex(schema, name, x.IndexName); err != nil {
			if errors.Is(err, store.ErrNoIndex) {
				return nil, ddlError(err, schema, x.IndexName)
			}
			return nil, ddlError(err, schema, name)
		}
		return ok(0, 0), nil
	case *ast.AlterDatabaseStmt: // only the character set can change, and it does not
		for _, o := range x.Options {
			if !accepted(o.Value) {
				return nil, unsupported("the character set or collation " + o.Value)
			}
		}
		return ok(1, 0), nil
	case *ast.AlterTableStmt:
		return s.alterTable(x)
	case *ast.TruncateTableStmt:
		schema, name, err := s.tableName(x.Table)
		if err != nil {
			return nil, err
		}
		if s.temps.Table(schema, name) != nil {
			if err = s.temps.Truncate(schema, name); err == nil {
				err = s.temps.Clean()
			}
		} else {
			err = s.db.TruncateTable(schema, name)
		}
		if err != nil {
			return nil, ddlError(err, schema, name)
		}
		return ok(0, 0), nil
	case *ast.RenameTableStmt:
		var renames [][4]string
		for _, r := range x.TableToTables {
			if err := s.rename(&renames, r.OldTable, r.NewTable); err != nil {
				return nil, err
			}
		}
		if err := s.db.RenameTables(renames); err != nil {
			return nil, renameError(err, renames)
		}
		return ok(0, 0), nil
	}
	return nil, unsupported("this DDL statement")
}

func (s *Session) rename(list *[][4]string, from, to *ast.TableName) error {
	schema, name, err := s.tableName(from)
	if err != nil {
		return err
	}
	newSchema, newName, err := s.tableName(to)
	*list = append(*list, [4]string{schema, name, newSchema, newName})
	return err
}

func renameError(err error, renames [][4]string) error {
	r := renames[0]
	if errors.Is(err, store.ErrTableExists) {
		return ddlError(err, r[2], r[3])
	}
	return ddlError(err, r[0], r[1])
}

var columnTypes = map[byte]store.ColumnType{
	pmysql.TypeTiny: store.TinyInt, pmysql.TypeShort: store.SmallInt, pmysql.TypeInt24: store.MediumInt,
	pmysql.TypeLong: store.IntType, pmysql.TypeLonglong: store.BigInt,
	pmysql.TypeString: store.Char, pmysql.TypeVarchar: store.Varchar,
	pmysql.TypeTinyBlob: store.Text, pmysql.TypeBlob: store.Text, pmysql.TypeMediumBlob: store.Text, pmysql.TypeLongBlob: store.Text,
	pmysql.TypeNewDecimal: store.DecimalType, pmysql.TypeDatetime: store.DatetimeType, pmysql.TypeTimestamp: store.TimestampType,
	pmysql.TypeDate: store.DateType, pmysql.TypeFloat: store.FloatType, pmysql.TypeDouble: store.DoubleType,
}

// textSizes are the lengths of the TEXT types in bytes.
var textSizes = []struct {
	typ  byte
	name string
	size int
}{
	{pmysql.TypeTinyBlob, "tinytext", 1<<8 - 1}, {pmysql.TypeBlob, "text", 1<<16 - 1},
	{pmysql.TypeMediumBlob, "mediumtext", 1<<24 - 1}, {pmysql.TypeLongBlob, "longtext", 1<<32 - 1},
}

// accepted reports whether a character set or collation may be named in a
// statement. There is only one collation, utf8mb4_0900_ai_ci, which stands in
// for others that ignore case and accents too.
func accepted(charsetOrCollation string) bool {
	switch strings.ToLower(charsetOrCollation) {
	case "", "utf8mb4", "utf8mb4_0900_ai_ci", "utf8mb4_unicode_520_ci", "utf8mb4_unicode_ci", "utf8mb4_general_ci",
		"utf8", "utf8_unicode_520_ci", "utf8_unicode_ci", "utf8_general_ci",
		"utf8mb3", "utf8mb3_unicode_520_ci", "utf8mb3_unicode_ci", "utf8mb3_general_ci":
		return true
	}
	return false
}

// tableOptions checks the options of a table and returns the AUTO_INCREMENT
// value to start from, or 0.
func tableOptions(options []*ast.TableOption) (autoStart uint64, err error) {
	for _, o := range options {
		switch o.Tp {
		case ast.TableOptionEngine, ast.TableOptionComment, ast.TableOptionRowFormat,
			ast.TableOptionStatsPersistent, ast.TableOptionStatsAutoRecalc,
			ast.TableOptionAvgRowLength, ast.TableOptionMaxRows, ast.TableOptionMinRows:
			// Hints for other storage engines; there is only one here.
		case ast.TableOptionCharset, ast.TableOptionCollate:
			if !accepted(o.StrValue) {
				return 0, unsupported("the character set or collation " + o.StrValue)
			}
		case ast.TableOptionAutoIncrement:
			autoStart = o.UintValue
		default:
			return 0, unsupported("this table option")
		}
	}
	return autoStart, nil
}

func (s *Session) createTable(x *ast.CreateTableStmt) (*mysql.Result, error) {
	switch {
	case x.Select != nil:
		return nil, unsupported("CREATE TABLE ... SELECT")
	case x.Partition != nil:
		return nil, unsupported("partitioning")
	}
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	autoStart, err := tableOptions(x.Options)
	if err != nil {
		return nil, err
	}
	var def *store.Table
	if x.ReferTable != nil {
		def, err = s.copyOf(x.ReferTable)
	} else {
		def, err = s.newTable(x)
	}
	if err != nil {
		return nil, err
	}
	create := s.db.CreateTable
	if x.TemporaryKeyword != ast.TemporaryNone {
		create = s.temps.Create
	}
	err = create(schema, name, *def, autoStart)
	if errors.Is(err, store.ErrTableExists) && x.IfNotExists {
		return ok(0, 0), nil
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	return ok(0, 0), nil
}

func (s *Session) newTable(x *ast.CreateTableStmt) (*store.Table, error) {
	d := &design{}
	var primary []keyPart
	var keys []keyDef
	for _, col := range x.Cols {
		c, isPrimary, isUnique, err := s.columnDef(col)
		if err != nil {
			return nil, err
		}
		if err := d.add(c, nil); err != nil {
			return nil, err
		}
		if isPrimary {
			if primary != nil {
				return nil, mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
			}
			primary = []keyPart{{name: c.Name}}
		}
		if isUnique {
			keys = append(keys, keyDef{unique: true, parts: []keyPart{{name: c.Name}}})
		}
	}
	for _, k := range x.Constraints {
		key, isPrimary, err := constraint(k)
		switch {
		case err != nil:
			return nil, err
		case !isPrimary:
			keys = append(keys, key)
		case primary != nil:
			return nil, mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
		default:
			primary = key.parts
		}
	}
	var err error
	if primary != nil {
		err = d.setPrimary(primary)
	} else {
		err = d.hide()
	}
	if err != nil {
		return nil, err
	}
	for _, k := range keys {
		if err := d.addIndex(k); err != nil {
			return nil, err
		}
	}
	return d.table()
}

func constraint(k *ast.Constraint) (key keyDef, primary bool, err error) {
	switch k.Tp {
	case ast.ConstraintPrimaryKey:
		primary = true
	case ast.ConstraintKey, ast.ConstraintIndex:
	case ast.ConstraintUniq, ast.ConstraintUniqKey, ast.ConstraintUniqIndex:
		key.unique = true
	case ast.ConstraintFulltext:
		key.fullText = true
	case ast.ConstraintForeignKey:
		return key, false, unsupported("foreign keys")
	default:
		return key, false, unsupported("this kind of constraint")
	}
	key.name = k.Name
	key.parts, err = keyParts(k.Keys)
	return key, primary, err
}

// catalog reads the current definitions of all tables.
func (s *Session) catalog() (*store.Catalog, error) {
	tx, c, err := s.snapshot()
	if err != nil {
		return nil, err
	}
	tx.Rollback()
	return s.temps.View(c), nil
}

// snapshot begins a transaction for reading and returns the current catalog
// with it. It waits for storage servers that are catching up.
func (s *Session) snapshot() (*store.Txn, *store.Catalog, error) {
	tx, err := s.db.Begin()
	if err != nil {
		return nil, nil, toMySQL(err)
	}
	for try := 1; ; try++ {
		c, err := tx.Catalog()
		if err == nil {
			return tx, c, nil
		}
		var fe fdb.Error
		if !errors.As(err, &fe) || !retryable(fe) || try == maxStatementRetries || tx.Retry(fe) != nil {
			tx.Rollback()
			return nil, nil, toMySQL(err)
		}
	}
}

// copyOf returns a new definition like that of an existing table.
func (s *Session) copyOf(n *ast.TableName) (*store.Table, error) {
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	t, err := (&planner{catalog: c, schema: s.schema}).resolve(n)
	if err != nil {
		return nil, err
	}
	d := designOf(t)
	for _, c := range d.columns {
		c.Initial = nil
	}
	for _, ix := range d.indexes {
		ix.State = store.IndexPublic // there is nothing to build
	}
	return d.table()
}

func (s *Session) columnDef(d *ast.ColumnDef) (c *store.Column, primary, unique bool, err error) {
	c = &store.Column{Name: d.Name.Name.O}
	fail := func(err error) (*store.Column, bool, bool, error) { return nil, false, false, err }
	t := d.Tp
	typ, known := columnTypes[t.GetType()]
	if !known || pmysql.HasZerofillFlag(t.GetFlag()) || typ.IsFloat() && t.GetDecimal() >= 0 ||
		!typ.IsInteger() && !typ.IsFloat() && pmysql.HasUnsignedFlag(t.GetFlag()) {
		return fail(unsupported("the type of column '" + c.Name + "'"))
	}
	c.Type = typ
	switch {
	case typ.IsInteger(), typ.IsFloat(): // a display width means nothing
		c.Unsigned = pmysql.HasUnsignedFlag(t.GetFlag())
	case typ == store.DecimalType:
		if c.Length, c.Scale = t.GetFlen(), max(t.GetDecimal(), 0); c.Length <= 0 {
			c.Length = 10
		}
		switch {
		case c.Length > store.MaxDecimalDigits:
			return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_PRECISION, c.Length, c.Name, store.MaxDecimalDigits))
		case c.Scale > store.MaxDecimalScale:
			return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_SCALE, c.Scale, c.Name, store.MaxDecimalScale))
		case c.Scale > c.Length:
			return fail(mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, c.Name))
		}
	case typ == store.DateType:
	case typ.IsTime():
		if c.Scale = max(t.GetDecimal(), 0); c.Scale > 6 {
			return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_PRECISION, c.Scale, c.Name, 6))
		}
	default:
		c.Binary = strings.EqualFold(t.GetCharset(), "binary")
		if !c.Binary && (!accepted(t.GetCharset()) || !accepted(t.GetCollate())) {
			return fail(unsupported("the character set or collation of column '" + c.Name + "'"))
		}
		c.Length = t.GetFlen()
		if typ == store.Text {
			for _, size := range textSizes { // TEXT(n) is the smallest type that holds n characters
				if t.GetType() == size.typ && (size.typ != pmysql.TypeBlob || c.Length <= 0) ||
					t.GetType() == pmysql.TypeBlob && c.Length > 0 && (c.Length*4 <= size.size || c.Binary && c.Length <= size.size) {
					c.Length = size.size
					break
				}
			}
			break
		}
		limit := 255
		if typ == store.Varchar {
			if limit = 16383; c.Binary {
				limit = 65535
			}
		}
		if c.Length < 0 {
			c.Length = 1 // CHAR means CHAR(1)
		}
		if c.Length > limit {
			return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_FIELDLENGTH, c.Name, limit))
		}
	}
	for _, o := range d.Options {
		switch o.Tp {
		case ast.ColumnOptionPrimaryKey:
			primary = true
		case ast.ColumnOptionUniqKey:
			unique = true
		case ast.ColumnOptionNotNull:
			c.NotNull = true
		case ast.ColumnOptionNull:
			c.NotNull = false
		case ast.ColumnOptionAutoIncrement:
			c.AutoInc, c.NotNull = true, true
		case ast.ColumnOptionComment:
		case ast.ColumnOptionCollate:
			if !accepted(o.StrValue) {
				return fail(unsupported("the collation " + o.StrValue))
			}
		case ast.ColumnOptionDefaultValue:
			if err := s.setDefault(c, o.Expr); err != nil {
				return fail(err)
			}
		case ast.ColumnOptionOnUpdate:
			if !currentTime(o.Expr) || !c.Type.IsTime() || c.Type == store.DateType {
				return fail(mysql.NewDefaultError(mysql.ER_INVALID_ON_UPDATE, c.Name))
			}
			c.UpdateNow = true
		default:
			return fail(unsupported("an option of column '" + c.Name + "'"))
		}
	}
	if c.Default != nil && c.Default.IsNull() {
		if c.NotNull {
			return fail(mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name))
		}
		c.Default = nil // the same as no default
	}
	return c, primary, unique, nil
}

func currentTime(e ast.ExprNode) bool {
	f, isCall := e.(*ast.FuncCallExpr)
	return isCall && (f.FnName.L == "current_timestamp" || f.FnName.L == "now")
}

// setDefault gives c a default value.
func (s *Session) setDefault(c *store.Column, e ast.ExprNode) error {
	c.Default, c.DefaultNow = nil, false
	var v store.Value
	var err error
	switch x := e.(type) {
	case *driver.ValueExpr:
		v, err = literal(x)
	case *ast.UnaryOperationExpr:
		v, err = s.evaluate(x)
	default:
		if currentTime(e) && c.Type.IsTime() && c.Type != store.DateType {
			c.DefaultNow = true
			return nil
		}
		err = unsupported("DEFAULT values other than constants and CURRENT_TIMESTAMP")
	}
	if err != nil {
		return err
	}
	if !v.IsNull() {
		if c.Type == store.Text {
			if s.modes.strict || v.String() != "" {
				return mysql.NewDefaultError(mysql.ER_BLOB_CANT_HAVE_DEFAULT, c.Name)
			}
			return nil
		}
		// Constants must fit in any mode; only the zero date depends on it.
		zero := v.K == store.String && c.Type.IsTime()
		if v, err = assign(c, v, 1); err != nil || !utf8.ValidString(v.S) || zero && v.IsZeroDate() && s.modes.noZeroDate && s.modes.strict {
			return mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
		}
	}
	c.Default = &v
	return nil
}

func keyParts(list []*ast.IndexPartSpecification) (parts []keyPart, err error) {
	for _, p := range list {
		if p.Expr != nil || p.Column == nil || p.Desc {
			return nil, unsupported("expression and descending index columns")
		}
		parts = append(parts, keyPart{p.Column.Name.O, max(p.Length, 0)})
	}
	return parts, nil
}

func (s *Session) createIndex(x *ast.CreateIndexStmt) (*mysql.Result, error) {
	if x.KeyType != ast.IndexKeyTypeNone && x.KeyType != ast.IndexKeyTypeUnique {
		return nil, unsupported("this kind of index in CREATE INDEX")
	}
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	parts, err := keyParts(x.IndexPartSpecifications)
	if err != nil {
		return nil, err
	}
	err = s.buildIndex(schema, name, keyDef{name: x.IndexName, unique: x.KeyType == ast.IndexKeyTypeUnique, parts: parts}, x.IfNotExists)
	return ok(0, 0), err
}

// buildIndex adds an index to a table that may be in use.
func (s *Session) buildIndex(schema, name string, k keyDef, ifNotExists bool) error {
	if s.temps.Table(schema, name) != nil {
		return s.temps.Alter(schema, name, func(t *store.Table) (*store.Change, error) {
			a := &alteration{design: designOf(t), session: s, old: t, rewrite: true, keys: []keyDef{k}}
			if ifNotExists && a.index(k.name) != nil {
				a.rewrite, a.keys = false, nil
			}
			return a.finish()
		})
	}
	exists := false
	err := s.db.CreateIndex(schema, name, func(t *store.Table) (store.Index, error) {
		if exists = ifNotExists && t.Index(k.name) != nil; exists {
			return store.Index{}, store.ErrIndexExists
		}
		d := designOf(t)
		if err := d.addIndex(k); err != nil {
			return store.Index{}, err
		}
		def, err := d.table()
		if err != nil {
			return store.Index{}, err
		}
		return *def.Indexes[len(def.Indexes)-1], nil
	})
	if exists {
		return nil
	}
	if errors.Is(err, store.ErrIndexExists) {
		return ddlError(err, schema, k.name)
	}
	return ddlError(err, schema, name)
}
