package sql

import (
	"errors"
	"fmt"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"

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
	pmysql.TypeString: store.Char, pmysql.TypeVarchar: store.Varchar,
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
		c, isPrimary, isUnique, err := columnDef(d)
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
		default:
			err = unsupported("this kind of constraint")
		}
		if err != nil {
			return nil, err
		}
	}
	if primary == nil {
		return nil, mysql.NewDefaultError(mysql.ER_REQUIRES_PRIMARY_KEY)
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

func columnDef(d *ast.ColumnDef) (c *store.Column, primary, unique bool, err error) {
	c = &store.Column{Name: d.Name.Name.O}
	typ, known := columnTypes[d.Tp.GetType()]
	if !known || pmysql.HasZerofillFlag(d.Tp.GetFlag()) || strings.EqualFold(d.Tp.GetCharset(), "binary") && !typ.IsInteger() {
		return nil, false, false, unsupported("the type of column '" + c.Name + "'")
	}
	c.Type = typ
	if typ.IsInteger() {
		c.Unsigned = pmysql.HasUnsignedFlag(d.Tp.GetFlag())
	} else {
		if !isUTF8MB4(d.Tp.GetCharset()) || !isUTF8MB4(d.Tp.GetCollate()) {
			return nil, false, false, unsupported("the character set of column '" + c.Name + "'")
		}
		c.Length = d.Tp.GetFlen()
		limit := 255
		if typ == store.Varchar {
			limit = 16383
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
			v, err := constant(o.Expr)
			if err != nil || v.param >= 0 {
				return nil, false, false, unsupported("DEFAULT values other than constants")
			}
			c.Default = &v.val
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

// positions resolves key columns, which must be integers for now: ordering
// text needs collation support in keys.
func positions(def *store.Table, names []string) ([]int, error) {
	var out []int
next:
	for _, n := range names {
		for i, c := range def.Columns {
			if !strings.EqualFold(c.Name, n) {
				continue
			}
			for _, o := range out {
				if o == i {
					return nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, n)
				}
			}
			if !c.Type.IsInteger() {
				return nil, unsupported("keys on string columns")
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
