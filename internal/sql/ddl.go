package sql

import (
	"errors"
	"fmt"
	"slices"
	"strings"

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
			if !strings.HasPrefix(strings.ToLower(o.Value), "utf8mb4") {
				return nil, unsupported("database options other than utf8mb4 character sets")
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
		if x.IsView || x.TemporaryKeyword != ast.TemporaryNone {
			return nil, unsupported("views and temporary tables")
		}
		var names [][2]string
		for _, t := range x.Tables {
			schema, name, err := s.tableName(t)
			if err != nil {
				return nil, err
			}
			names = append(names, [2]string{schema, name})
		}
		missing, err := s.db.DropTables(names, x.IfExists)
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
		if err := s.db.DropIndex(schema, name, x.IndexName); err != nil {
			if errors.Is(err, store.ErrNoIndex) {
				return nil, ddlError(err, schema, x.IndexName)
			}
			return nil, ddlError(err, schema, name)
		}
		return ok(0, 0), nil
	}
	return nil, unsupported("this DDL statement")
}

var columnTypes = map[byte]store.ColumnType{
	pmysql.TypeTiny: store.TinyInt, pmysql.TypeShort: store.SmallInt, pmysql.TypeInt24: store.MediumInt,
	pmysql.TypeLong: store.IntType, pmysql.TypeLonglong: store.BigInt,
	pmysql.TypeString: store.Char, pmysql.TypeVarchar: store.Varchar, pmysql.TypeBlob: store.Text,
	pmysql.TypeNewDecimal: store.DecimalType, pmysql.TypeDatetime: store.DatetimeType, pmysql.TypeTimestamp: store.TimestampType,
}

func isUTF8MB4(charsetOrCollation string) bool {
	return charsetOrCollation == "" || strings.HasPrefix(strings.ToLower(charsetOrCollation), "utf8mb4")
}

func (s *Session) createTable(x *ast.CreateTableStmt) (*mysql.Result, error) {
	switch {
	case x.TemporaryKeyword != ast.TemporaryNone:
		return nil, unsupported("temporary tables")
	case x.ReferTable != nil || x.Select != nil:
		return nil, unsupported("CREATE TABLE ... LIKE and CREATE TABLE ... SELECT")
	case x.Partition != nil:
		return nil, unsupported("partitioning")
	}
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	def := store.Table{NextIndexID: 1}
	autoStart := uint64(0)
	for _, o := range x.Options {
		switch o.Tp {
		case ast.TableOptionEngine, ast.TableOptionComment, ast.TableOptionRowFormat,
			ast.TableOptionStatsPersistent, ast.TableOptionStatsAutoRecalc,
			ast.TableOptionAvgRowLength, ast.TableOptionMaxRows, ast.TableOptionMinRows:
			// Hints for other storage engines; there is only one here.
		case ast.TableOptionCharset, ast.TableOptionCollate:
			if !isUTF8MB4(o.StrValue) {
				return nil, unsupported("the character set or collation " + o.StrValue)
			}
		case ast.TableOptionAutoIncrement:
			autoStart = o.UintValue
		default:
			return nil, unsupported("this table option")
		}
	}

	primary := []string(nil)
	type key struct {
		name   string
		unique bool
		cols   []string
	}
	var keys []key
	addPrimary := func(cols []string) error {
		if primary != nil {
			return mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
		}
		primary = cols
		return nil
	}
	seen := map[string]int{}
	for i, d := range x.Cols {
		lower := strings.ToLower(d.Name.Name.O)
		if _, dup := seen[lower]; dup {
			return nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, d.Name.Name.O)
		}
		seen[lower] = i
		c, isPrimary, isUnique, err := s.columnDef(d)
		if err != nil {
			return nil, err
		}
		c.ID = i + 1
		def.Columns = append(def.Columns, c)
		if isPrimary {
			if err := addPrimary([]string{c.Name}); err != nil {
				return nil, err
			}
		}
		if isUnique {
			keys = append(keys, key{unique: true, cols: []string{c.Name}})
		}
	}
	for _, k := range x.Constraints {
		cols, err := keyColumns(k.Keys)
		if err != nil {
			return nil, err
		}
		switch k.Tp {
		case ast.ConstraintPrimaryKey:
			err = addPrimary(cols)
		case ast.ConstraintKey, ast.ConstraintIndex:
			keys = append(keys, key{k.Name, false, cols})
		case ast.ConstraintUniq, ast.ConstraintUniqKey, ast.ConstraintUniqIndex:
			keys = append(keys, key{k.Name, true, cols})
		case ast.ConstraintForeignKey:
			err = unsupported("foreign keys")
		default:
			err = unsupported("this kind of constraint")
		}
		if err != nil {
			return nil, err
		}
	}
	if primary == nil {
		// Rows are found by primary key, so a table without one gets a
		// generated key that clients do not see.
		if slices.ContainsFunc(def.Columns, func(c *store.Column) bool { return c.AutoInc }) {
			return nil, unsupported("AUTO_INCREMENT in a table without a primary key")
		}
		primary = []string{hiddenKey}
		def.Columns = append(def.Columns, &store.Column{ID: len(def.Columns) + 1, Name: hiddenKey, Type: store.BigInt,
			Unsigned: true, NotNull: true, AutoInc: true, Hidden: true})
	}
	if def.PrimaryKey, err = positions(&def, primary); err != nil {
		return nil, err
	}
	for _, i := range def.PrimaryKey {
		def.Columns[i].NotNull = true
	}
	for _, k := range keys {
		ix := &store.Index{ID: def.NextIndexID, Unique: k.unique, State: store.IndexPublic}
		def.NextIndexID++
		if ix.Columns, err = positions(&def, k.cols); err != nil {
			return nil, err
		}
		ix.Name = k.name
		for n := 1; ix.Name == ""; n++ { // named after the first column, then _2, _3, ...
			ix.Name = def.Columns[ix.Columns[0]].Name
			if n > 1 {
				ix.Name = fmt.Sprintf("%s_%d", ix.Name, n)
			}
			if def.Index(ix.Name) != nil {
				ix.Name = ""
			}
		}
		if err := checkIndexName(&def, ix.Name); err != nil {
			return nil, err
		}
		def.Indexes = append(def.Indexes, ix)
	}
	if err := checkAutoIncrement(&def); err != nil {
		return nil, err
	}
	err = s.db.CreateTable(schema, name, def, autoStart)
	if errors.Is(err, store.ErrTableExists) && x.IfNotExists {
		return ok(0, 0), nil
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	return ok(0, 0), nil
}

const hiddenKey = "(row id)"

func checkIndexName(def *store.Table, name string) error {
	if strings.EqualFold(name, "PRIMARY") {
		return mysql.NewDefaultError(mysql.ER_WRONG_NAME_FOR_INDEX, name)
	}
	if def.Index(name) != nil {
		return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, name)
	}
	return nil
}

func checkAutoIncrement(def *store.Table) error {
	auto := -1
	for i, c := range def.Columns {
		if !c.AutoInc {
			continue
		}
		if auto >= 0 || !c.Type.IsInteger() || c.Default != nil {
			return mysql.NewDefaultError(mysql.ER_WRONG_AUTO_KEY)
		}
		auto = i
	}
	if auto < 0 || def.PrimaryKey[0] == auto {
		return nil
	}
	for _, ix := range def.Indexes {
		if ix.Columns[0] == auto {
			return nil
		}
	}
	return mysql.NewDefaultError(mysql.ER_WRONG_AUTO_KEY)
}

func (s *Session) columnDef(d *ast.ColumnDef) (c *store.Column, primary, unique bool, err error) {
	c = &store.Column{Name: d.Name.Name.O}
	t := d.Tp
	typ, known := columnTypes[t.GetType()]
	if !known || pmysql.HasZerofillFlag(t.GetFlag()) || typ.IsText() && strings.EqualFold(t.GetCharset(), "binary") ||
		!typ.IsInteger() && pmysql.HasUnsignedFlag(t.GetFlag()) {
		return nil, false, false, unsupported("the type of column '" + c.Name + "'")
	}
	c.Type = typ
	switch {
	case typ.IsInteger():
		c.Unsigned = pmysql.HasUnsignedFlag(t.GetFlag())
	case typ == store.DecimalType:
		if c.Length, c.Scale = t.GetFlen(), max(t.GetDecimal(), 0); c.Length <= 0 {
			c.Length = 10
		}
		switch {
		case c.Length > store.MaxDecimalDigits:
			return nil, false, false, mysql.NewDefaultError(mysql.ER_TOO_BIG_PRECISION, c.Length, c.Name, store.MaxDecimalDigits)
		case c.Scale > store.MaxDecimalScale:
			return nil, false, false, mysql.NewDefaultError(mysql.ER_TOO_BIG_SCALE, c.Scale, c.Name, store.MaxDecimalScale)
		case c.Scale > c.Length:
			return nil, false, false, mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, c.Name)
		}
	case typ.IsTime():
		if c.Scale = max(t.GetDecimal(), 0); c.Scale > 6 {
			return nil, false, false, mysql.NewDefaultError(mysql.ER_TOO_BIG_PRECISION, c.Scale, c.Name, 6)
		}
	default:
		if !isUTF8MB4(t.GetCharset()) || !isUTF8MB4(t.GetCollate()) {
			return nil, false, false, unsupported("the character set of column '" + c.Name + "'")
		}
		c.Length = t.GetFlen()
		limit := 255
		if typ == store.Varchar {
			limit = 16383
		}
		if typ == store.Text {
			c.Length, limit = 65535, 65535
		}
		if c.Length < 0 {
			c.Length = 1 // CHAR means CHAR(1)
		}
		if c.Length > limit {
			return nil, false, false, mysql.NewDefaultError(mysql.ER_TOO_BIG_FIELDLENGTH, c.Name, limit)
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
			if !isUTF8MB4(o.StrValue) {
				return nil, false, false, unsupported("the collation " + o.StrValue)
			}
		case ast.ColumnOptionDefaultValue:
			var v store.Value
			switch x := o.Expr.(type) {
			case *driver.ValueExpr:
				v, err = literal(x)
			case *ast.UnaryOperationExpr:
				v, err = s.evaluate(x)
			default:
				err = unsupported("DEFAULT values other than constants")
			}
			if err != nil {
				return nil, false, false, err
			}
			c.Default = &v
		default:
			return nil, false, false, unsupported("an option of column '" + c.Name + "'")
		}
	}
	if c.Default != nil {
		v, err := assign(c, *c.Default, 1)
		if err != nil {
			return nil, false, false, mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
		}
		c.Default = &v
	}
	return c, primary, unique, nil
}

func keyColumns(parts []*ast.IndexPartSpecification) ([]string, error) {
	var cols []string
	for _, p := range parts {
		if p.Expr != nil || p.Column == nil || p.Desc || p.Length > 0 {
			return nil, unsupported("expression, prefix and descending index columns")
		}
		cols = append(cols, p.Column.Name.O)
	}
	return cols, nil
}

// maxKeyBytes is MySQL's limit for the size of an index entry.
const maxKeyBytes = 3072

// positions resolves the columns of a key.
func positions(def *store.Table, names []string) ([]int, error) {
	var out []int
	size := 0
next:
	for _, n := range names {
		for i, c := range def.Columns {
			if !strings.EqualFold(c.Name, n) {
				continue
			}
			if slices.Contains(out, i) {
				return nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, n)
			}
			switch {
			case c.Type == store.Text:
				return nil, mysql.NewDefaultError(mysql.ER_BLOB_KEY_WITHOUT_LENGTH, n)
			case c.Type == store.DecimalType && c.Length > 18:
				return nil, unsupported("keys on DECIMAL columns with more than 18 digits")
			case c.Type.IsText():
				size += c.Length * 4
			default:
				size += 8
			}
			if size > maxKeyBytes {
				return nil, mysql.NewDefaultError(mysql.ER_TOO_LONG_KEY, maxKeyBytes)
			}
			out = append(out, i)
			continue next
		}
		return nil, mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, n)
	}
	return out, nil
}

func (s *Session) createIndex(x *ast.CreateIndexStmt) (*mysql.Result, error) {
	if x.KeyType != ast.IndexKeyTypeNone && x.KeyType != ast.IndexKeyTypeUnique {
		return nil, unsupported("this kind of index")
	}
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	cols, err := keyColumns(x.IndexPartSpecifications)
	if err != nil {
		return nil, err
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
	t := c.Table(schema, name)
	if t == nil {
		return nil, mysql.NewDefaultError(mysql.ER_NO_SUCH_TABLE, schema, name)
	}
	if err := checkIndexName(t, x.IndexName); err != nil {
		if x.IfNotExists && t.Index(x.IndexName) != nil {
			return ok(0, 0), nil
		}
		return nil, err
	}
	ix := store.Index{Name: x.IndexName, Unique: x.KeyType == ast.IndexKeyTypeUnique}
	if ix.Columns, err = positions(t, cols); err != nil {
		return nil, err
	}
	// Column positions stay valid: no statement changes a table's columns, and
	// CreateIndex fails if another table takes this one's name.
	if err := s.db.CreateIndex(schema, name, t.ID, ix); err != nil {
		return nil, ddlError(err, schema, x.IndexName)
	}
	return ok(0, 0), nil
}
