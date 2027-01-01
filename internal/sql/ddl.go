package sql

import (
	"cmp"
	"encoding/hex"
	"errors"
	"fmt"
	"regexp"
	"slices"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	driver "github.com/pingcap/tidb/pkg/parser/test_driver"

	"github.com/Percona-Lab/FunDB/internal/fdb"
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
	return schema, n.Name.O, checkTableName(schema, n.Name.O)
}

func tooLong(name string) bool { return len(name) > 64 && utf8.RuneCountInString(name) > 64 }

func checkTableName(schema, name string) error {
	for i, n := range []string{schema, name} {
		switch {
		case tooLong(n):
			return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, n)
		case (n == "" || strings.HasSuffix(n, " ")) && i == 0:
			return mysql.NewDefaultError(mysql.ER_WRONG_DB_NAME, n)
		case n == "" || strings.HasSuffix(n, " "):
			return mysql.NewDefaultError(mysql.ER_WRONG_TABLE_NAME, n)
		}
	}
	return nil
}

// checkNames checks the names of what a table consists of.
func checkNames(t *store.Table) error {
	var names []string
	for _, c := range t.Columns {
		if c.Name == "" || strings.HasSuffix(c.Name, " ") {
			return mysql.NewDefaultError(mysql.ER_WRONG_COLUMN_NAME, c.Name)
		}
		names = append(names, c.Name)
	}
	for _, x := range t.Indexes {
		if x.Name == "" || strings.HasSuffix(x.Name, " ") {
			return mysql.NewDefaultError(mysql.ER_WRONG_NAME_FOR_INDEX, x.Name)
		}
		names = append(names, x.Name)
	}
	for _, k := range t.ForeignKeys {
		names = append(names, k.Name)
	}
	for _, k := range t.Checks {
		names = append(names, k.Name)
	}
	for _, n := range names {
		if tooLong(n) {
			return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, n)
		}
	}
	return nil
}

func (s *Session) ddl(n ast.DDLNode) (*mysql.Result, error) {
	switch x := n.(type) {
	case *ast.CreateDatabaseStmt:
		if err := checkTableName(x.Name.O, "-"); err != nil {
			return nil, err
		}
		coll, err := s.databaseCollation(x.Options)
		if err != nil {
			return nil, err
		}
		err = s.db.CreateSchema(x.Name.O, coll)
		if errors.Is(err, store.ErrSchemaExists) && x.IfNotExists {
			s.note("Note", mysql.ER_DB_CREATE_EXISTS, "Can't create database '"+x.Name.O+"'; database exists")
			return ok(1, 0), nil
		}
		if err != nil {
			return nil, ddlError(err, x.Name.O, x.Name.O)
		}
		return ok(1, 0), nil
	case *ast.DropDatabaseStmt:
		if err := checkTableName(x.Name.O, "-"); err != nil {
			return nil, err
		}
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		var all [][2]string
		for _, t := range tablesOf(c, x.Name.O) {
			all = append(all, [2]string{t.Schema, t.Name})
		}
		if err := s.referenced(all); err != nil {
			return nil, err
		}
		tables, err := s.db.DropSchema(x.Name.O)
		if errors.Is(err, store.ErrNoSchema) {
			if x.IfExists {
				s.note("Note", mysql.ER_DB_DROP_EXISTS, "Can't drop database '"+x.Name.O+"'; database doesn't exist")
				return ok(0, 0), nil
			}
			return nil, mysql.NewDefaultError(mysql.ER_DB_DROP_EXISTS, x.Name.O)
		}
		if err != nil {
			return nil, ddlError(err, x.Name.O, x.Name.O)
		}
		for _, outer := range s.schemas {
			if *outer == x.Name.O {
				*outer = ""
			}
		}
		if s.schema == x.Name.O {
			s.useSchema("")
		}
		return ok(uint64(tables), 0), nil
	case *ast.CreateTableStmt:
		return s.createTable(x)
	case *ast.DropTableStmt:
		if x.IsView {
			return s.dropViews(x)
		}
		temporaryOnly := x.TemporaryKeyword != ast.TemporaryNone
		var names [][2]string
		for _, t := range x.Tables {
			schema, name, err := s.tableName(t)
			if err != nil {
				return nil, err
			}
			if err := s.changeLocked(schema, name); err != nil && !(x.IfExists || temporaryOnly) {
				return nil, err
			}
			if !s.temps.Drop(schema, name) {
				names = append(names, [2]string{schema, name})
			}
		}
		if err := s.cleanTemporaries(); err != nil {
			return nil, err
		}
		if len(names) == 0 || temporaryOnly && x.IfExists {
			for _, n := range names {
				s.note("Note", mysql.ER_BAD_TABLE_ERROR, "Unknown table '"+n[0]+"."+n[1]+"'")
			}
			return ok(0, 0), nil
		}
		missing, err := names, store.ErrNoTable
		if !temporaryOnly {
			if err := s.referenced(names); err != nil {
				return nil, err
			}
			missing, err = s.db.DropTables(names, x.IfExists)
		}
		if errors.Is(err, store.ErrNoTable) {
			return nil, unknownTables(missing)
		}
		if err != nil {
			return nil, toMySQL(err)
		}
		for _, n := range missing {
			s.note("Note", mysql.ER_BAD_TABLE_ERROR, "Unknown table '"+n[0]+"."+n[1]+"'")
		}
		if s.locked != nil {
			s.unlock(names)
		}
		return ok(0, 0), nil
	case *ast.CreateViewStmt:
		return s.createView(x)
	case *ast.CreateSequenceStmt:
		return s.createSequence(x)
	case *ast.AlterSequenceStmt:
		return s.alterSequence(x)
	case *ast.DropSequenceStmt:
		return s.dropSequences(x)
	case *ast.CreateIndexStmt:
		res, err := s.createIndex(x)
		return rebuilt(res), err
	case *ast.DropIndexStmt:
		schema, name, err := s.tableName(x.Table)
		if err != nil {
			return nil, err
		}
		if primary := strings.EqualFold(x.IndexName, "PRIMARY"); primary || s.temps.Table(schema, name) != nil {
			spec := &ast.AlterTableSpec{Tp: ast.AlterTableDropIndex, Name: x.IndexName, IfExists: x.IfExists}
			if primary {
				spec.Tp = ast.AlterTableDropPrimaryKey
			}
			return s.alterTable(&ast.AlterTableStmt{Table: x.Table, Specs: []*ast.AlterTableSpec{spec}})
		}
		if c, err := s.catalog(); err != nil {
			return nil, err
		} else if t := c.Table(schema, name); t != nil && t.View == nil {
			a := &alteration{design: s.designOf(t), session: s, old: t, catalog: c}
			if ix := a.index(x.IndexName); ix != nil {
				if err := a.needed(ix); err != nil {
					return nil, err
				}
			}
		}
		if err := s.db.DropIndex(schema, name, x.IndexName); err != nil {
			if errors.Is(err, store.ErrNoIndex) {
				if err = ddlError(err, schema, x.IndexName); x.IfExists {
					s.noteError("Note", err)
					return ok(0, 0), nil
				}
				return nil, err
			}
			return nil, ddlError(err, schema, name)
		}
		return rebuilt(ok(0, 0)), nil
	case *ast.AlterDatabaseStmt:
		coll, err := s.databaseCollation(x.Options)
		if err != nil {
			return nil, err
		}
		name := x.Name.O
		if x.AlterDefaultDatabase {
			name = s.schema
		}
		if name == "" {
			return nil, mysql.NewDefaultError(mysql.ER_NO_DB_ERROR)
		}
		if err := s.db.AlterSchema(name, coll); err != nil {
			return nil, ddlError(err, name, name)
		}
		return ok(1, 0), nil
	case *ast.AlterTableStmt:
		res, err := s.alterTable(x)
		if len(x.Specs) == 1 && x.Specs[0].Tp == ast.AlterTableRenameTable {
			return res, err
		}
		return rebuilt(res), err
	case *ast.TruncateTableStmt:
		if strings.EqualFold(cmp.Or(x.Table.Schema.O, s.schema), "performance_schema") {
			if known, err := s.forgetStatistics(x.Table.Name.O); known {
				return ok(0, 0), err
			}
		}
		schema, name, err := s.tableName(x.Table)
		if err != nil {
			return nil, err
		}
		if s.temps.Table(schema, name) != nil {
			if err = s.temps.Truncate(schema, name); err == nil {
				err = s.cleanTemporaries()
			}
		} else {
			c, err2 := s.catalog()
			if err2 != nil {
				return nil, err2
			}
			for _, kid := range c.Children(schema, name) {
				if s.isOn("foreign_key_checks") && (kid.Table.Schema != schema || kid.Table.Name != name) {
					return nil, mysql.NewError(1701, "Cannot truncate a table referenced in a foreign key constraint ("+quoteName(kid.Table.Schema)+"."+quoteName(kid.Table.Name)+", CONSTRAINT "+quoteName(kid.Key.Name)+")")
				}
			}
			if t := c.Table(schema, name); t != nil && t.Versioning != nil {
				return nil, noVersions("TRUNCATE TABLE")
			}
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
		if c, err := s.catalog(); err == nil {
			for _, r := range renames {
				if t := c.Table(r[0], r[1]); t != nil && t.View != nil && r[0] != r[2] {
					return nil, mysql.NewError(1450, "Changing schema from '"+r[0]+"' to '"+r[2]+"' is not allowed.")
				}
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

func checkNameError(err error) error {
	var bad *store.CheckNameError
	if !errors.As(err, &bad) {
		return err
	}
	if bad.Long {
		return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, bad.Name)
	}
	return mysql.NewError(erCheckDuplicate, "Duplicate check constraint name '"+bad.Name+"'.")
}

func renameError(err error, renames [][4]string) error {
	if own := checkNameError(err); own != err {
		return own
	}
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
	pmysql.TypeDuration: store.TimeType, pmysql.TypeYear: store.YearType, pmysql.TypeBit: store.BitType,
	pmysql.TypeEnum: store.EnumType, pmysql.TypeSet: store.SetType, pmysql.TypeJSON: store.JSONType,
	pmysql.TypeTiDBVectorFloat32: store.VectorType, pmysql.TypeGeometry: store.GeometryType,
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

// collationFor returns the collation that a statement means by the name of a
// character set or collation. utf8mb4_0900_ai_ci stands in for others that
// ignore case and accents too, and utf8mb4_bin for that of utf8mb3.
func (s *Session) collationFor(name string) (store.Collation, bool) {
	name = strings.ToLower(name)
	if own := s.defaultCollation(); accepted(name) && (own == store.IgnoreCase || name != collationName) {
		return own, true
	}
	if strings.Contains(name, "uca1400") { // of MariaDB, also for what a MySQL mode takes over from there
		name = strings.Replace(name, "utf8mb3_", "utf8mb4_", 1)
		if !strings.HasPrefix(name, "utf8mb4_") {
			name = "utf8mb4_" + name
		}
		switch strings.Replace(name, "_nopad", "", 1) {
		case "utf8mb4_uca1400_ai_ci":
			if strings.Contains(name, "_nopad") {
				return store.IgnoreCase, true
			}
			return store.IgnoreCasePad, true
		case "utf8mb4_uca1400_as_ci":
			return store.IgnoreCaseOnly, true
		case "utf8mb4_uca1400_as_cs":
			return store.CaseSensitive, true
		}
	}
	if name == "utf8mb3_bin" || name == "utf8_bin" {
		return store.BinaryPad, true
	}
	return store.CollationNamed(name)
}

// defaultCollation is that of new databases and of text in statements.
func (s *Session) defaultCollation() store.Collation {
	if s.maria() {
		return store.IgnoreCasePad
	}
	return store.IgnoreCase
}

// storedAs is collationFor for new databases, tables and columns. All that
// latin1 and ascii have fits into utf8mb4, which stands in for them there.
func (s *Session) storedAs(name string) (store.Collation, bool) {
	if c, known := s.collationFor(name); known {
		return c, true
	}
	c, instead := s.defaultCollation(), s.defaultCollation().String()
	switch strings.ToLower(name) {
	case "latin1", "latin1_swedish_ci", "latin1_general_ci", "ascii", "ascii_general_ci":
	case "latin1_bin", "ascii_bin":
		c, instead = store.BinaryPad, "utf8mb4_bin"
	default:
		return 0, false
	}
	s.note("Warning", mysql.ER_UNKNOWN_ERROR, "FunDB uses "+instead+" instead of "+name)
	return c, true
}

func (s *Session) databaseCollation(options []*ast.DatabaseOption) (coll store.Collation, err error) {
	server, err := s.systemVar("collation_server", false)
	if err != nil {
		return 0, err
	}
	coll, _ = s.collationFor(server.String())
	for _, o := range options {
		if o.Tp != ast.DatabaseOptionCharset && o.Tp != ast.DatabaseOptionCollate {
			continue // encryption and the like
		}
		c, known := s.storedAs(o.Value)
		if !known {
			return 0, unsupported("the character set or collation " + o.Value)
		}
		coll = c
	}
	return coll, nil
}

// accepted reports whether a character set or collation is one that
// utf8mb4_0900_ai_ci stands for.
func accepted(charsetOrCollation string) bool {
	switch strings.ToLower(charsetOrCollation) {
	case "", "utf8mb4", "utf8mb4_0900_ai_ci", "utf8mb4_unicode_520_ci", "utf8mb4_unicode_ci", "utf8mb4_general_ci",
		"utf8", "utf8_unicode_520_ci", "utf8_unicode_ci", "utf8_general_ci",
		"utf8mb3", "utf8mb3_unicode_520_ci", "utf8mb3_unicode_ci", "utf8mb3_general_ci":
		return true
	}
	return false
}

// knownEngine reports whether name is a storage engine that MySQL or one of its
// relatives has. FunDB stores all tables itself.
func knownEngine(name string) bool {
	switch strings.ToLower(name) {
	case "", "default", "innodb", "myisam", "memory", "heap", "merge", "mrg_myisam", "csv", "archive", "blackhole", "federated", "performance_schema",
		"ndb", "ndbcluster", "rocksdb", "tokudb", "aria", "maria", "xtradb", strings.ToLower(engineName):
		return true
	}
	return false
}

// substitution lets settings accept unknown storage engines if the SQL mode
// allows that.
func (s *Session) substitution(o *tableSettings, table string) {
	o.session = s
	if !strings.Contains(s.modes.text, "NO_ENGINE_SUBSTITUTION") {
		o.substitute = func(engine string) {
			s.note("Warning", mysql.ER_UNKNOWN_STORAGE_ENGINE, "Unknown storage engine '"+engine+"'")
			s.note("Warning", 1266, "Using storage engine InnoDB for table '"+table+"'")
		}
	}
}

// tableSettings are what the options of a table say.
type tableSettings struct {
	session    *Session
	schema     string           // of the table
	autoStart  uint64           // for AUTO_INCREMENT, or 0
	collation  *store.Collation // nil: not given
	comment    *string
	convert    bool            // CONVERT TO CHARACTER SET
	engine     string          // its name in lower case, if there is one
	extra      []*store.Column // of CREATE TABLE ... SELECT
	versioning versioningOf
	// substitute notes that a storage engine is unknown; nil: that is an error.
	substitute func(engine string)
}

func (o *tableSettings) read(options []*ast.TableOption) error {
	for _, x := range options {
		switch x.Tp {
		case ast.TableOptionEngine:
			o.engine = strings.ToLower(x.StrValue)
			if !knownEngine(x.StrValue) {
				if o.substitute == nil {
					return mysql.NewDefaultError(mysql.ER_UNKNOWN_STORAGE_ENGINE, x.StrValue)
				}
				o.substitute(x.StrValue)
			}
		case ast.TableOptionRowFormat, ast.TableOptionStatsPersistent, ast.TableOptionStatsAutoRecalc,
			ast.TableOptionAvgRowLength, ast.TableOptionMaxRows, ast.TableOptionMinRows, ast.TableOptionCheckSum,
			ast.TableOptionPackKeys, ast.TableOptionDelayKeyWrite, ast.TableOptionKeyBlockSize, ast.TableOptionStatsSamplePages,
			ast.TableOptionInsertMethod, ast.TableOptionCompression, ast.TableOptionSecondaryEngine, ast.TableOptionSecondaryEngineNull, ast.TableOptionAutoextendSize,
			ast.TableOptionTransactional, ast.TableOptionPageChecksum, ast.TableOptionTableCheckSum:
			// Hints for other storage engines; there is only one here.
		case ast.TableOptionSecondaryEngineAttribute:
			switch what, _ := strings.CutPrefix(x.StrValue, versionMark); what {
			case "WITH":
				o.versioning.table = true
			case "ADD":
				o.versioning.add = true
			case "DROP":
				o.versioning.drop = true
			}
		case ast.TableOptionEngineAttribute:
			if x.StrValue != "" {
				return mysql.NewError(3981, "Storage engine 'InnoDB' does not support ENGINE_ATTRIBUTE.")
			}
		case ast.TableOptionComment:
			if len(x.StrValue) > 2048 {
				return mysql.NewError(1628, "Comment for table is too long (max = 2048)")
			}
			o.comment = &x.StrValue
		case ast.TableOptionCharset, ast.TableOptionCollate:
			c, known := o.session.storedAs(x.StrValue)
			if !known {
				return unsupported("the character set or collation " + x.StrValue)
			}
			if x.Tp == ast.TableOptionCollate || o.collation == nil {
				o.collation = &c
			}
			o.convert = o.convert || x.UintValue == ast.TableOptionCharsetWithConvertTo
		case ast.TableOptionAutoIncrement:
			o.autoStart = x.UintValue
		default:
			return unsupported("this table option")
		}
	}
	return nil
}

func (o *tableSettings) apply(d *design) {
	if o.collation != nil {
		d.collation = *o.collation
	}
	if o.comment != nil {
		d.comment = *o.comment
	}
}

// keyRequired returns an error if t needs a primary key but has none.
func (s *Session) keyRequired(t *store.Table) error {
	if s.isOn("sql_require_primary_key") && t.Columns[t.PrimaryKey[0]].Hidden {
		return mysql.NewError(3750, "Unable to create or change a table without a primary key, when the system variable 'sql_require_primary_key' is set. "+
			"Add a primary key to the table or unset this variable to avoid this message. Note that tables without a primary key can cause performance problems "+
			"in row-based replication, so please consult your DBA before changing this setting.")
	}
	return nil
}

func (s *Session) createTable(x *ast.CreateTableStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	if x.IfNotExists {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		if x.TemporaryKeyword == ast.TemporaryNone && c.Table(schema, name) != nil || x.TemporaryKeyword != ast.TemporaryNone && s.temps.Table(schema, name) != nil {
			s.note("Note", mysql.ER_TABLE_EXISTS_ERROR, "Table '"+name+"' already exists")
			return ok(0, 0), nil
		}
	}
	if s.replacing {
		if x.TemporaryKeyword != ast.TemporaryNone {
			s.temps.Drop(schema, name)
		} else if err := s.mayReplace(schema, name); err != nil {
			return nil, err
		} else if x.Select != nil {
			return s.replaceFrom(x, schema, name)
		}
	}
	settings := tableSettings{schema: schema}
	s.substitution(&settings, x.Table.Name.O)
	if err := settings.read(x.Options); err != nil {
		return nil, err
	}
	if settings.collation == nil {
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		if in := c.Schemas[schema]; in != nil {
			settings.collation = &in.Collation
		}
	}
	var def *store.Table
	var fill *ast.InsertStmt
	if x.Select != nil {
		def, fill, err = s.tableFrom(x, &settings)
	} else if x.ReferTable != nil {
		if def, err = s.copyOf(x.ReferTable, name, x.TemporaryKeyword != ast.TemporaryNone); err == nil && def.Partitioning != nil && x.TemporaryKeyword != ast.TemporaryNone {
			err = s.temporaryPartitions()
		}
	} else {
		def, err = s.newTable(x, &settings)
	}
	if err != nil {
		return nil, err
	}
	if err := checkNames(def); err != nil {
		return nil, err
	}
	if err := s.keyRequired(def); err != nil {
		return nil, err
	}
	if c, err := s.catalog(); err == nil && x.TemporaryKeyword == ast.TemporaryNone && c.Table(schema, name) == nil {
		if err := c.FreeChecks(schema, name, def.Checks); err != nil {
			return nil, checkNameError(err)
		}
	}
	create := s.db.CreateTable
	if s.replacing {
		create = s.db.CreateOrReplaceTable
	}
	if x.TemporaryKeyword != ast.TemporaryNone {
		create = s.temps.Create
		if c, err := s.catalog(); err == nil && c.Schemas[schema] == nil {
			return nil, mysql.NewDefaultError(mysql.ER_BAD_DB_ERROR, schema)
		}
	}
	err = create(schema, name, *def, settings.autoStart)
	if errors.Is(err, store.ErrTableExists) && x.IfNotExists {
		s.note("Note", mysql.ER_TABLE_EXISTS_ERROR, "Table '"+name+"' already exists")
		return ok(0, 0), nil
	}
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	if fill == nil {
		return ok(0, 0), nil
	}
	if x.TemporaryKeyword == ast.TemporaryNone {
		s.filling = x.Table
		defer func() { s.filling = nil }()
	}
	res, err := s.dml(&statement{node: fill, tables: true, schema: s.schema, names: s.names}, s.bound, false)
	if x.TemporaryKeyword == ast.TemporaryNone {
		if e := s.endTxn(err == nil); err == nil {
			err = e
		}
		if err != nil {
			_, e := s.db.DropTables([][2]string{{schema, name}}, true)
			err = errors.Join(err, e)
		}
	} else if err != nil {
		s.temps.Drop(schema, name)
	}
	return res, toMySQL(err)
}

// tableFrom returns the definition of a table for the result of a query, and the
// statement that fills it.
func (s *Session) tableFrom(x *ast.CreateTableStmt, settings *tableSettings) (*store.Table, *ast.InsertStmt, error) {
	c, err := s.catalog()
	if err != nil {
		return nil, nil, err
	}
	p := &planner{session: s, catalog: c, access: s.accessIn(c), schema: s.schema, names: s.names, present: true}
	b, err := p.query(x.Select, nil)
	if err != nil {
		return nil, nil, err
	}
	fill := &ast.InsertStmt{Table: &ast.TableRefsClause{TableRefs: &ast.Join{Left: &ast.TableSource{Source: x.Table}}},
		Select: x.Select.(ast.ResultSetNode), IgnoreErr: x.OnDuplicate == ast.OnDuplicateKeyHandlingIgnore, IsReplace: x.OnDuplicate == ast.OnDuplicateKeyHandlingReplace}
	src := &source{}
	if err := src.columnsOf(b, nil); err != nil {
		return nil, nil, err
	}
	settings.extra = nil
	for i, o := range b.out {
		fill.Columns = append(fill.Columns, &ast.ColumnName{Name: ast.NewCIStr(o.name)})
		col := columnFor(o.name, o.typ)
		if col.Type == store.Varchar && col.Length > 512 {
			col.Type, col.Length = store.Text, textSizes[1].size // unless it is the column of a table
		} else if col.Type == store.Text && col.Length == textSizes[2].size {
			col.Length = textSizes[3].size
		}
		if o.src >= 0 && b.sources[o.src].table != nil {
			from := b.sources[o.src].table.Columns[o.col]
			col.Type, col.Length, col.Unsigned, col.Members, col.Comment = from.Type, from.Length, from.Unsigned, from.Members, from.Comment
			col.Default, col.DefaultNow, col.UpdateNow, col.DefaultExpr = from.Default, from.DefaultNow, from.UpdateNow, from.DefaultExpr
			col.Scale, col.Display, col.ZeroFill = from.Scale, from.Display, from.ZeroFill
			if col.SRID = from.SRID; s.maria() {
				col.SRID = nil
			}
			if s.maria() {
				col.Compression = from.Compression
			}
			if !col.NotNull && from.NotNull && col.Default != nil { // of an outer join
				col.Default = nil
			}
		} else {
			withDefault(s.modes, col)
		}
		if col.Type.IsText() && !col.Binary && settings.collation != nil && o.firm == pliable {
			col.Collation = o.coll
		}
		if len(col.Name) == 0 {
			col.Name = s.unnamed() + itoa(i+1)
		}
		if col.Type == store.GeometryType {
			col.Exact = s.maria()
		}
		settings.extra = append(settings.extra, col)
	}
	def, err := s.newTable(x, settings)
	return def, fill, err
}

func (s *Session) newTable(x *ast.CreateTableStmt, settings *tableSettings) (*store.Table, error) {
	d := &design{name: x.Table.Name.O, maria: s.maria(), systems: s.systems(), now: s.now().UTC(), bare: !s.isOn(indexTexts)}
	settings.apply(d)
	var primary []keyPart
	var keys []keyDef
	var foreign []*ast.Constraint
	for _, col := range x.Cols {
		c, isPrimary, isUnique, err := s.columnDef(col, d)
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
		foreign = append(foreign, s.references(col)...)
	}
	for _, c := range settings.extra {
		if own := d.find(c.Name); own != nil { // goes to where the query has it
			d.columns = slices.DeleteFunc(d.columns, func(o *store.Column) bool { return o == own })
			c = own
		}
		if err := d.add(c, nil); err != nil {
			return nil, err
		}
	}
	constraints, periods := takePeriods(x.Constraints)
	if err := d.setPeriods(periods, &settings.versioning); err != nil {
		return nil, err
	}
	if err := d.finishVersioning(&settings.versioning); err != nil {
		return nil, err
	}
	if d.versioning == nil {
		for _, c := range d.columns {
			c.Unversioned = false
		}
	}
	if d.versioning != nil && x.TemporaryKeyword != ast.TemporaryNone {
		return nil, noVersions("CREATE TEMPORARY TABLE")
	}
	if d.period != nil && x.TemporaryKeyword != ast.TemporaryNone {
		return nil, mysql.NewError(erPeriodTemporary, "Application-time period table cannot be temporary")
	}
	for _, k := range constraints {
		if k.Tp == ast.ConstraintCheck {
			if err := d.addCheck(k.Name, k.Expr, k.Enforced, ""); err != nil {
				return nil, err
			}
			continue
		}
		if k.Tp == ast.ConstraintForeignKey {
			foreign = append(foreign, k)
			continue
		}
		key, isPrimary, err := constraint(k)
		s.completeKey(&key)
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
	if len(d.checks) > 1 {
		d.orderChecks(x.Text())
	}
	d.addPeriodCheck()
	var err error
	if primary != nil {
		err = d.setPrimary(primary)
	}
	keyed := s.compat == store.MySQL97 && slices.ContainsFunc(keys, d.identifies)
	if err == nil && d.primary == nil && d.index("PRIMARY") == nil && s.isOn("sql_generate_invisible_primary_key") &&
		!keyed {
		if err = d.generateKey(); x.Partition != nil {
			err = mysql.NewError(1235, "This version of MySQL doesn't yet support 'generating invisible primary key for the partitioned tables'")
		}
	}
	if err == nil && d.primary == nil {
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
	for _, k := range foreign {
		if err := s.wholeReference(k, d, settings.schema); err != nil {
			return nil, err
		}
		if err := d.addForeign(k, settings.schema); err != nil {
			return nil, err
		}
		if key, needed := d.foreignIndex(k, d.foreign[len(d.foreign)-1]); needed {
			if err := d.addIndex(key); err != nil {
				return nil, err
			}
		}
	}
	if x.Partition != nil {
		if x.TemporaryKeyword != ast.TemporaryNone {
			return nil, s.temporaryPartitions()
		}
		if d.partitioning, err = s.partitioned(x.Partition, d, settings.engine, x.Text()); err != nil {
			return nil, err
		}
	}
	t, err := d.table()
	if err != nil {
		return nil, err
	}
	s.noteUnused(d.unused)
	if len(t.ForeignKeys) > 0 {
		if x.TemporaryKeyword != ast.TemporaryNone {
			return nil, mysql.NewDefaultError(mysql.ER_CANNOT_ADD_FOREIGN)
		}
		c, err := s.catalog()
		if err != nil {
			return nil, err
		}
		def := *t
		if def = *def.Bound(settings.schema, x.Table.Name.O); c.Schemas[settings.schema] != nil {
			if err := s.checkForeign(c, &def, settings.schema, x.Table.Name.O, t.ForeignKeys); err != nil {
				return nil, err
			}
		}
	}
	_, err = s.programFor(t)
	return t, err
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
	case ast.ConstraintSpatial:
		key.fullText, key.spatial = true, true
	case ast.ConstraintForeignKey:
		return key, false, unsupported("foreign keys")
	default:
		return key, false, unsupported("this kind of constraint")
	}
	if k.IsEmptyIndex {
		return key, false, mysql.NewDefaultError(mysql.ER_WRONG_NAME_FOR_INDEX, "")
	}
	key.name = k.Name
	key.options(k.Option)
	if key.parts, err = keyParts(k.Keys); err == nil && primary && (key.includes != nil || key.bare) {
		err = mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of INCLUDE and PRIMARY KEY, whose entries are the rows")
	}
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
func (s *Session) copyOf(n *ast.TableName, name string, temporary bool) (*store.Table, error) {
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	t, err := (&planner{catalog: c, schema: s.schema}).resolve(n)
	if err != nil {
		return nil, err
	}
	if t.View != nil {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_OBJECT, t.Schema, t.Name, "BASE TABLE")
	}
	d := s.designOf(t)
	for _, c := range d.columns {
		c.Initial = nil
	}
	d.renameChecks(name)
	d.addPeriodCheck()
	d.foreign, d.triggers = nil, nil
	if temporary {
		if err := d.withoutVersions(); err != nil {
			return nil, err
		}
	}
	for _, ix := range d.indexes {
		ix.State = store.IndexPublic // there is nothing to build
	}
	d.anew = true
	return d.table()
}

func (s *Session) columnDef(d *ast.ColumnDef, of *design) (c *store.Column, primary, unique bool, err error) {
	c = &store.Column{Name: d.Name.Name.O}
	fail := func(err error) (*store.Column, bool, bool, error) { return nil, false, false, err }
	t := d.Tp
	typ, known := columnTypes[t.GetType()]
	if !known {
		return fail(unsupported("the type of column '" + c.Name + "'"))
	}
	if name, length, isMark := addressOf(t.GetElems()); isMark {
		charsets := []string{t.GetCharset(), t.GetCollate()}
		for _, o := range d.Options {
			switch o.Tp {
			case ast.ColumnOptionCollate:
				charsets = append(charsets, o.StrValue)
			case ast.ColumnOptionAutoIncrement:
				return fail(mysql.NewDefaultError(mysql.ER_WRONG_FIELD_SPEC, c.Name))
			}
		}
		if err := addressColumn(name, length, charsets); err != nil {
			return fail(err)
		}
		typ = name
	}
	collations, asJSON := []string{t.GetCharset(), t.GetCollate()}, false
	if typ == store.JSONType && s.maria() { // which is text that has to be JSON
		typ, collations = store.Text, []string{store.BinaryPad.String()}
		c.Length = textSizes[len(textSizes)-1].size
		asJSON = true
	}
	c.Type = typ
	c.Unsigned = pmysql.HasUnsignedFlag(t.GetFlag())
	if c.ZeroFill = pmysql.HasZerofillFlag(t.GetFlag()); c.ZeroFill {
		c.Unsigned = true
	}
	switch {
	case typ == store.BitType:
		if c.Unsigned, c.Length = true, t.GetFlen(); c.Length < 1 {
			c.Length = 1
		}
		if c.Length > 64 {
			return fail(mysql.NewError(1439, "Display width out of range for column '"+c.Name+"' (max = 64)"))
		}
	case typ == store.YearType:
		c.Unsigned, c.ZeroFill = true, false
	case typ.IsInteger(): // a display width means nothing otherwise
		if t.GetFlen() > 255 {
			return fail(mysql.NewError(1439, "Display width out of range for column '"+c.Name+"' (max = 255)"))
		}
		if c.ZeroFill {
			if c.Display = t.GetFlen(); c.Display < 0 {
				c.Display = integerDigits(&store.Column{Type: typ, Unsigned: true})
			}
		} else if typ == store.TinyInt && t.GetFlen() == 1 && !c.Unsigned {
			c.Display = 1
		} else if s.maria() {
			c.Display = max(t.GetFlen(), 0)
		}
	case typ.IsFloat():
		if t.GetDecimal() < 0 && t.GetFlen() > 53 {
			return fail(mysql.NewDefaultError(mysql.ER_WRONG_FIELD_SPEC, c.Name))
		}
		if t.GetDecimal() > 0 && t.GetFlen() == 0 {
			return fail(mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, c.Name))
		}
		if t.GetDecimal() >= 0 && t.GetFlen() > 0 {
			switch c.Length, c.Scale = t.GetFlen(), t.GetDecimal(); {
			case c.Scale > store.MaxDecimalScale:
				return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_SCALE, c.Scale, c.Name, store.MaxDecimalScale))
			case c.Length > 255:
				return fail(mysql.NewError(1439, "Display width out of range for column '"+c.Name+"' (max = 255)"))
			case c.Scale > c.Length:
				return fail(mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, c.Name))
			}
		}
		if c.ZeroFill {
			if c.Display = c.Length; c.Display == 0 {
				c.Display = 12
				if typ == store.DoubleType {
					c.Display = 22
				}
			}
		}
	case typ == store.TimeType:
		if c.Scale = max(t.GetDecimal(), 0); c.Scale > 6 {
			return fail(mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(c.Scale)+" specified for '"+c.Name+"'. Maximum is 6."))
		}
	case typ == store.JSONType, typ.IsAddress():
	case typ == store.GeometryType:
		c.Shape, c.Exact = shapeOf(t), s.maria()
	case typ == store.VectorType:
		if c.Length, c.Exact = t.GetFlen(), s.maria(); c.Length < 0 && s.maria() {
			return fail(syntaxError(")"))
		} else if c.Length < 0 {
			c.Length = 2048
		}
		switch {
		case c.Length > maxDimensions && s.maria():
			return fail(mysql.NewDefaultError(mysql.ER_TOO_BIG_FIELDLENGTH, c.Name, maxDimensions))
		case c.Length > maxDimensions:
			return fail(mysql.NewError(6137, fmt.Sprintf("Data size (%d Bytes, %d dimensions) exceeds VECTOR max (%d Bytes, %d dimensions) for column: '%s'", 4*c.Length, c.Length, 4*maxDimensions, maxDimensions, c.Name)))
		}
	case typ.IsList():
		c.Members = slices.Clone(t.GetElems())
		if limit := 64; typ == store.SetType && len(c.Members) > limit {
			return fail(mysql.NewError(1097, "Too many strings for column "+c.Name+" and SET"))
		}
		for i, m := range c.Members {
			c.Members[i] = strings.TrimRight(m, " ")
			if typ == store.SetType && strings.Contains(m, ",") {
				return fail(mysql.NewError(1367, "Illegal set '"+m+"' value found during parsing"))
			}
		}
	case typ == store.DecimalType:
		if c.Length, c.Scale = t.GetFlen(), max(t.GetDecimal(), 0); c.Length == 0 && c.Scale > 0 {
			return fail(mysql.NewDefaultError(mysql.ER_M_BIGGER_THAN_D, c.Name))
		} else if c.Length <= 0 {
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
		if c.ZeroFill {
			if c.Display = c.Length; c.Scale > 0 {
				c.Display++
			}
		}
	case typ == store.DateType:
	case typ.IsTime():
		if c.Scale = max(t.GetDecimal(), 0); c.Scale > 6 {
			return fail(mysql.NewError(mysql.ER_TOO_BIG_PRECISION, "Too-big precision "+itoa(c.Scale)+" specified for '"+c.Name+"'. Maximum is 6."))
		}
	default:
		c.Binary = strings.EqualFold(t.GetCharset(), "binary") && !asJSON
		if asJSON {
			break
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
	var checks []*ast.ColumnOption
	var value ast.ExprNode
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
			v, err := s.evaluate(o.Expr)
			if err != nil {
				return fail(err)
			}
			if c.Comment = v.String(); utf8.RuneCountInString(c.Comment) > 1024 {
				return fail(mysql.NewError(1629, "Comment for field '"+c.Name+"' is too long (max = 1024)"))
			}
		case ast.ColumnOptionCollate:
			collations = append(collations, o.StrValue)
		case ast.ColumnOptionDefaultValue:
			value = o.Expr
		case ast.ColumnOptionGenerated:
			if err := storable('g', c.Name, o.Expr); err != nil {
				return fail(err)
			}
			c.Generated, c.Stored = expressionText(o.Expr), o.Stored
		case ast.ColumnOptionCheck:
			checks = append(checks, o)
		case ast.ColumnOptionReference: // see references
		case ast.ColumnOptionSRID:
			if err := s.setSpatialSystem(c, o.SRID); err != nil {
				return fail(err)
			}
		case ast.ColumnOptionColumnFormat, ast.ColumnOptionStorage, ast.ColumnOptionSecondaryEngineAttribute:
			if what, isMark := strings.CutPrefix(o.StrValue, versionMark); isMark {
				of.rowTime(c, what)
			} else if what, isMark := strings.CutPrefix(o.StrValue, visibilityMark); isMark {
				c.Invisible = what == "INVISIBLE"
			} else if how, isMark := strings.CutPrefix(o.StrValue, compressionMark); isMark {
				if c.Compression, err = s.compressionOf(how); err != nil {
					return fail(err)
				}
			} else if how, isMark := strings.CutPrefix(o.StrValue, storageMark); isMark {
				if c.Storage = how; how != "" && !c.Type.IsText() && c.Type != store.JSONType && c.Type != store.GeometryType && c.Type != store.VectorType {
					return fail(mysql.NewDefaultError(mysql.ER_WRONG_USAGE, "STORAGE "+strings.ToUpper(how), "column '"+c.Name+"'"))
				}
			} else if o.Tp == ast.ColumnOptionColumnFormat {
				c.Compression = nil // the last one counts
			}
		case ast.ColumnOptionOnUpdate:
			if !currentTime(o.Expr, c) {
				return fail(mysql.NewDefaultError(mysql.ER_INVALID_ON_UPDATE, c.Name))
			}
			c.UpdateNow = true
		default:
			return fail(unsupported("an option of column '" + c.Name + "'"))
		}
	}
	if typ == store.GeometryType && len(collations) > 2 && !s.maria() {
		return fail(mysql.NewDefaultError(mysql.ER_COLLATION_CHARSET_MISMATCH, collations[2], "binary"))
	}
	if c.Compression != nil {
		if err := compressible(c); err != nil {
			return fail(err)
		}
	}
	if typ.IsText() && !c.Binary || typ.IsList() {
		c.Collation = of.collation
		if pmysql.HasBinaryFlag(t.GetFlag()) {
			c.Collation = store.BinaryPad
		}
		for _, name := range collations {
			if strings.EqualFold(name, "binary") {
				if typ.IsList() {
					c.Collation = store.Binary
					continue
				}
				c.Binary, c.Collation = true, 0
				break
			}
			coll, known := s.storedAs(name)
			if !known {
				return fail(unsupported("the character set or collation of column '" + c.Name + "'"))
			}
			if name != "" {
				c.Collation = coll
			}
		}
	}
	for i, m := range c.Members {
		if slices.ContainsFunc(c.Members[:i], func(o string) bool { return store.CompareText(o, m, c.Collation) == 0 }) {
			text := "Column '" + c.Name + "' has duplicated value '" + m + "' in " + strings.ToUpper(string(typ))
			if s.modes.strict {
				return fail(mysql.NewError(1291, text))
			}
			s.note("Note", 1291, text)
		}
	}
	if value != nil {
		if c.Generated != "" {
			return fail(mysql.NewDefaultError(mysql.ER_WRONG_USAGE, "DEFAULT", "generated column"))
		}
		if err := s.setDefault(c, value); err != nil {
			return fail(err)
		}
	}
	if asJSON && len(checks) == 0 {
		valid := &ast.FuncCallExpr{FnName: ast.NewCIStr("json_valid"), Args: []ast.ExprNode{&ast.ColumnNameExpr{Name: &ast.ColumnName{Name: ast.NewCIStr(c.Name)}}}}
		checks = append(checks, &ast.ColumnOption{Expr: valid, Enforced: true})
	}
	for _, o := range checks {
		if err := of.addCheck(o.ConstraintName, o.Expr, o.Enforced, c.Name); err != nil {
			return fail(err)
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

var nowInParentheses = regexp.MustCompile(`(?i)\bdefault\s*\(\s*(now|current_timestamp|localtime|localtimestamp)\b`)

// nowInParentheses tells whether the statement has DEFAULT (NOW()), which is an
// expression. The parser drops the parentheses.
func (s *Session) nowInParentheses() bool {
	a := s.activity.Load()
	return a == nil || nowInParentheses.MatchString(a.query)
}

// currentTime tells whether e is NOW(), with the precision of the column c if
// there is one.
func currentTime(e ast.ExprNode, c *store.Column) bool {
	f, isCall := e.(*ast.FuncCallExpr)
	if !isCall || f.FnName.L != "current_timestamp" && f.FnName.L != "now" {
		return false
	}
	if c == nil {
		return true
	}
	scale := 0
	if len(f.Args) > 0 {
		if v, isValue := f.Args[0].(*driver.ValueExpr); isValue {
			scale = int(v.GetInt64())
		}
	}
	return c.Type.IsTime() && c.Type != store.DateType && scale == c.Scale
}

// parseDefault parses the expression after DEFAULT.
func (s *Session) parseDefault(text string) (ast.ExprNode, error) {
	p := parser.New()
	p.SetSQLMode(s.modes.parser)
	n, err := p.ParseOneStmt("SELECT "+text, "", "")
	if err != nil {
		return nil, err
	}
	if s.modes.oracle {
		err = s.inOracle([]ast.StmtNode{n})
	}
	if s.modes.emptyNull {
		n.Accept(noEmptyText{})
	}
	return n.(*ast.SelectStmt).Fields.Fields[0].Expr, err
}

// setDefault gives c a default value.
func (s *Session) setDefault(c *store.Column, e ast.ExprNode) error {
	c.Default, c.DefaultNow, c.DefaultExpr = nil, false, ""
	if v, isValue := e.(*driver.ValueExpr); isValue && v.Kind() == driver.KindString {
		if text, isMark := strings.CutPrefix(v.GetString(), expressionMark); isMark {
			b, _ := hex.DecodeString(text)
			n, err := s.parseDefault(string(b))
			if err != nil {
				return syntaxError(string(b))
			}
			if x, isInside := n.(*ast.ParenthesesExpr); isInside { // as the parser has it
				switch x.Expr.(type) {
				case *ast.FuncCallExpr, *ast.FuncCastExpr:
					n = x.Expr
				}
			}
			if err := storable('d', c.Name, n); err != nil {
				return err
			}
			n.Accept(inSequences{s.schema})
			c.DefaultExpr = expressionText(n)
			return nil
		}
	}
	var v store.Value
	var err error
	switch x := e.(type) {
	case *driver.ValueExpr:
		v, err = literal(x)
	case *ast.UnaryOperationExpr:
		v, err = s.evaluate(x)
	case *ast.FuncCallExpr:
		if strings.HasSuffix(x.FnName.L, "literal") {
			v, err = s.evaluate(x)
			break
		}
		if currentTime(e, c) || s.maria() && currentTime(e, nil) && c.Type.IsTime() && c.Type != store.DateType {
			c.DefaultNow = true
			return nil
		}
		if currentTime(e, nil) && !s.nowInParentheses() {
			return mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
		}
		if err := storable('d', c.Name, e); err != nil {
			return err
		}
		e.Accept(inSequences{s.schema})
		c.DefaultExpr = expressionText(e)
		return nil
	case *ast.ParenthesesExpr, *ast.BinaryOperationExpr, *ast.FuncCastExpr, *ast.ColumnNameExpr, *ast.CaseExpr:
		if err := storable('d', c.Name, e); err != nil {
			return err
		}
		e.Accept(inSequences{s.schema})
		c.DefaultExpr = expressionText(e)
		return nil
	default:
		if currentTime(e, c) {
			c.DefaultNow = true
			return nil
		}
		err = unsupported("DEFAULT values other than constants and CURRENT_TIMESTAMP")
	}
	if err != nil {
		return err
	}
	if !v.IsNull() {
		if c.Type == store.Text && s.maria() { // which is an expression in MySQL
			c.DefaultExpr = expressionText(ast.NewValueExpr(v.String(), "", ""))
			return nil
		}
		if (c.Type == store.VectorType || c.Type == store.GeometryType) && !s.maria() {
			return noDefaultAllowed(c)
		}
		if c.Type == store.Text || c.Type == store.JSONType {
			if s.modes.strict || v.String() != "" {
				return noDefaultAllowed(c)
			}
			return nil
		}
		if c.Type == store.EnumType && !v.IsText() {
			return mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
		}
		if c.Type.IsTime() && !v.IsText() && v.String() == "0" {
			v = store.StringValue("0000-00-00")
		}
		// Constants must fit in any mode; only the zero date depends on it.
		zero := v.K == store.String && c.Type.IsTime()
		if v, err = assign(c, v, 1); err != nil || !utf8.ValidString(v.S) && !v.IsAddress() || zero && v.IsZeroDate() && s.modes.noZeroDate && s.modes.strict {
			return mysql.NewDefaultError(mysql.ER_INVALID_DEFAULT, c.Name)
		}
	}
	if c.Type == store.TimestampType {
		v = s.utc(v)
	}
	c.Default = &v
	return nil
}

func noDefaultAllowed(c *store.Column) error {
	return mysql.NewError(mysql.ER_BLOB_CANT_HAVE_DEFAULT, "BLOB, TEXT, GEOMETRY or JSON column '"+c.Name+"' can't have a default value")
}

func keyParts(list []*ast.IndexPartSpecification) (parts []keyPart, err error) {
	for _, p := range list {
		if p.Expr != nil || p.Column == nil {
			parts = append(parts, keyPart{expr: p.Expr, desc: p.Desc})
			continue
		}
		if p.Length == 0 {
			return nil, mysql.NewError(1391, "Key part '"+p.Column.Name.O+"' length cannot be 0")
		}
		parts = append(parts, keyPart{name: p.Column.Name.O, length: max(p.Length, 0), desc: p.Desc})
	}
	return parts, nil
}

func (s *Session) createIndex(x *ast.CreateIndexStmt) (*mysql.Result, error) {
	if x.KeyType != ast.IndexKeyTypeNone && x.KeyType != ast.IndexKeyTypeUnique && x.KeyType != ast.IndexKeyTypeFulltext && x.KeyType != ast.IndexKeyTypeSpatial {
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
	k := keyDef{name: x.IndexName, unique: x.KeyType == ast.IndexKeyTypeUnique, parts: parts, spatial: x.KeyType == ast.IndexKeyTypeSpatial}
	k.fullText = k.spatial || x.KeyType == ast.IndexKeyTypeFulltext
	k.options(x.IndexOption)
	s.completeKey(&k)
	if slices.ContainsFunc(parts, func(p keyPart) bool { return p.expr != nil }) { // needs a column of its own
		return s.alterKeys(x.Table, []keyDef{k})
	}
	err = s.buildIndex(schema, name, k, x.IfNotExists)
	return ok(0, 0), err
}

// buildIndex adds an index to a table that may be in use.
func (s *Session) buildIndex(schema, name string, k keyDef, ifNotExists bool) error {
	if s.temps.Table(schema, name) != nil {
		return s.temps.Alter(schema, name, func(t *store.Table) (*store.Change, error) {
			a := &alteration{design: s.designOf(t), session: s, old: t, rewrite: true, keys: []keyDef{k}}
			if ifNotExists && a.index(k.name) != nil {
				a.rewrite, a.keys = false, nil
			}
			return a.finish()
		})
	}
	exists := false
	var unused []string
	err := s.db.CreateIndex(schema, name, func(t *store.Table) (store.Index, error) {
		if exists = ifNotExists && t.Index(k.name) != nil; exists {
			return store.Index{}, store.ErrIndexExists
		}
		d := s.designOf(t)
		if err := d.addIndex(k); err != nil {
			return store.Index{}, err
		}
		k.fullText = k.fullText || len(d.fullText) > len(t.FullText)
		def, err := d.table()
		if err != nil {
			return store.Index{}, err
		}
		unused = d.unused
		list := d.indexes
		if k.fullText {
			list = d.fullText
		}
		return *def.Index(list[len(list)-1].Name), nil
	})
	if exists {
		return nil
	}
	if errors.Is(err, store.ErrIndexExists) {
		return ddlError(err, schema, k.name)
	}
	if err == nil {
		s.noteUnused(unused)
	}
	return ddlError(err, schema, name)
}
