package sql

import (
	"slices"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// alteration is an ALTER TABLE statement being applied to a definition.
type alteration struct {
	*design
	session *Session
	old     *store.Table
	rewrite bool     // stored rows do not fit the new definition
	keys    []keyDef // indexes to add
	largest uint64   // AUTO_INCREMENT value given to old rows
}

func (s *Session) alterTable(x *ast.AlterTableStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	var settings tableSettings
	var renames [][4]string
	var specs []*ast.AlterTableSpec
	for _, spec := range x.Specs {
		switch spec.Tp {
		case ast.AlterTableRenameTable:
			if err := s.rename(&renames, x.Table, spec.NewTable); err != nil {
				return nil, err
			}
		case ast.AlterTableOption:
			if err := settings.read(spec.Options); err != nil {
				return nil, err
			}
		case ast.AlterTableLock, ast.AlterTableAlgorithm, ast.AlterTableForce, ast.AlterTableEnableKeys, ast.AlterTableDisableKeys:
		default:
			specs = append(specs, spec)
		}
	}
	temporary := s.temps.Table(schema, name) != nil
	alter := s.db.AlterTable
	if temporary {
		alter = s.temps.Alter
	}
	var table *store.Table
	var done *alteration
	var later []keyDef
	// Runs again if other DDL statements interfere. Without changes it still
	// checks that the table exists.
	err = alter(schema, name, func(t *store.Table) (*store.Change, error) {
		a := &alteration{design: designOf(t), session: s, old: t}
		settings.apply(a.design)
		if settings.convert {
			for _, c := range a.columns {
				if (c.Type.IsText() && !c.Binary || c.Type.IsList()) && c.Collation != a.collation {
					c.Collation, a.rewrite = a.collation, true
				}
			}
		}
		for _, spec := range specs {
			if err := a.apply(spec); err != nil {
				return nil, err
			}
		}
		a.rewrite = a.rewrite || temporary && len(a.keys) > 0
		change, err := a.finish()
		if err != nil {
			return nil, err
		}
		table, done = change.Def, a
		if later = a.keys; change.Convert != nil {
			later = nil
		}
		return change, nil
	})
	if err != nil {
		return nil, ddlError(err, schema, name)
	}
	if done.largest > 0 {
		settings.autoStart = max(settings.autoStart, done.largest+1)
	}
	for _, k := range later { // while the table stays in use
		if err := s.buildIndex(schema, name, k, false); err != nil {
			return nil, err
		}
	}
	if settings.autoStart > 1 && table.AutoIncrement() >= 0 {
		if err := s.db.NoteID(table, settings.autoStart-1); err != nil {
			return nil, toMySQL(err)
		}
	}
	if temporary {
		for _, r := range renames {
			if err := s.temps.Rename(r); err != nil {
				return nil, renameError(err, renames)
			}
		}
	} else if renames != nil {
		if err := s.db.RenameTables(renames); err != nil {
			return nil, renameError(err, renames)
		}
	}
	return ok(0, 0), nil
}

// alterKeys adds keys by rewriting the table.
func (s *Session) alterKeys(n *ast.TableName, keys []keyDef) (*mysql.Result, error) {
	schema, name, err := s.tableName(n)
	if err != nil {
		return nil, err
	}
	alter := s.db.AlterTable
	if s.temps.Table(schema, name) != nil {
		alter = s.temps.Alter
	}
	err = alter(schema, name, func(t *store.Table) (*store.Change, error) {
		a := &alteration{design: designOf(t), session: s, old: t, rewrite: true, keys: keys}
		return a.finish()
	})
	return ok(0, 0), ddlError(err, schema, name)
}

func (a *alteration) apply(spec *ast.AlterTableSpec) error {
	missing := func(name string) error { return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name) }
	unknown := func(name string) error {
		return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, a.old.Name)
	}
	switch spec.Tp {
	case ast.AlterTableAddColumns:
		for _, col := range spec.NewColumns {
			if spec.IfNotExists && a.find(col.Name.Name.O) != nil {
				continue
			}
			c, primary, unique, err := a.session.columnDef(col, a.design)
			if err != nil {
				return err
			}
			if err := a.add(c, spec.Position); err != nil {
				return err
			}
			if c.AutoInc || c.Generated != "" || c.DefaultExpr != "" {
				a.rewrite = true
			}
			if primary {
				if err := a.usePrimary([]keyPart{{name: c.Name}}); err != nil {
					return err
				}
			}
			c.Initial = a.session.initialValue(c)
			if unique {
				a.keys = append(a.keys, keyDef{unique: true, parts: []keyPart{{name: c.Name}}})
			}
		}
		for _, k := range spec.NewConstraints {
			if err := a.addKey(k); err != nil {
				return err
			}
		}
		return nil
	case ast.AlterTableDropCheck, ast.AlterTableAlterCheck:
		name := spec.Constraint.Name
		i := slices.IndexFunc(a.checks, func(c *store.Check) bool { return strings.EqualFold(c.Name, name) })
		if i < 0 {
			return mysql.NewError(3821, "Check constraint '"+name+"' is not found in the table.")
		}
		if spec.Tp == ast.AlterTableDropCheck {
			a.checks = slices.Delete(a.checks, i, i+1)
			return nil
		}
		a.checks[i].NotEnforced = !spec.Constraint.Enforced
		a.rewrite = a.rewrite || spec.Constraint.Enforced
		return nil
	case ast.AlterTableIndexInvisible:
		ix := a.index(spec.IndexName.O)
		if ix == nil {
			return mysql.NewDefaultError(mysql.ER_KEY_DOES_NOT_EXITS, spec.IndexName.O, a.old.Name)
		}
		ix.Invisible = spec.Visibility == ast.IndexVisibilityInvisible
		return nil
	case ast.AlterTableAddConstraint:
		return a.addKey(spec.Constraint)
	case ast.AlterTableDropColumn:
		c := a.find(spec.OldColumnName.Name.O)
		if c == nil {
			if spec.IfExists {
				return nil
			}
			return missing(spec.OldColumnName.Name.O)
		}
		if by := a.dependent(c); by != "" {
			return mysql.NewError(3108, "Column '"+c.Name+"' has a generated column dependency.")
		}
		if i := slices.Index(a.primary, c); i >= 0 {
			if a.primary, a.rewrite = slices.Delete(a.primary, i, i+1), true; len(a.primary) == 0 {
				a.primary = nil
			}
		}
		a.checks = slices.DeleteFunc(a.checks, func(x *store.Check) bool {
			names := columnsIn(x.Expr)
			return len(names) == 1 && strings.EqualFold(names[0], c.Name)
		})
		a.columns = slices.DeleteFunc(a.columns, func(x *store.Column) bool { return x == c })
		if !slices.ContainsFunc(a.columns, func(c *store.Column) bool { return !c.Hidden }) {
			return mysql.NewDefaultError(mysql.ER_CANT_REMOVE_ALL_FIELDS)
		}
		for _, ix := range a.fullText {
			ix.columns = slices.DeleteFunc(ix.columns, func(x *store.Column) bool { return x == c })
		}
		a.fullText = slices.DeleteFunc(a.fullText, func(ix *indexDesign) bool { return len(ix.columns) == 0 })
		for _, ix := range a.indexes { // indexes lose the column too
			i := slices.Index(ix.columns, c)
			if i < 0 {
				continue
			}
			ix.columns = slices.Delete(ix.columns, i, i+1)
			if ix.Prefixes != nil {
				ix.Prefixes = slices.Delete(slices.Clone(ix.Prefixes), i, i+1)
			}
			a.rewrite = a.rewrite || len(ix.columns) > 0
		}
		a.indexes = slices.DeleteFunc(a.indexes, func(ix *indexDesign) bool { return len(ix.columns) == 0 })
		return nil
	case ast.AlterTableModifyColumn, ast.AlterTableChangeColumn:
		col := spec.NewColumns[0]
		name := col.Name.Name.O
		if spec.Tp == ast.AlterTableChangeColumn {
			name = spec.OldColumnName.Name.O
		}
		c := a.find(name)
		if c == nil {
			if spec.IfExists {
				return nil
			}
			return unknown(name)
		}
		return a.modify(c, col, spec.Position)
	case ast.AlterTableRenameColumn:
		c := a.find(spec.OldColumnName.Name.O)
		if c == nil {
			return unknown(spec.OldColumnName.Name.O)
		}
		if other := a.find(spec.NewColumnName.Name.O); other != nil && other != c {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, spec.NewColumnName.Name.O)
		}
		return a.renameColumn(c, spec.NewColumnName.Name.O)
	case ast.AlterTableAlterColumn: // SET DEFAULT or DROP DEFAULT
		col := spec.NewColumns[0]
		c := a.find(col.Name.Name.O)
		if c == nil {
			return unknown(col.Name.Name.O)
		}
		c.Default, c.DefaultNow, c.DefaultExpr = nil, false, ""
		if len(col.Options) > 0 {
			return a.session.setDefault(c, col.Options[0].Expr)
		}
		return nil
	case ast.AlterTableDropIndex:
		ix := a.index(spec.Name)
		if ix == nil {
			if spec.IfExists {
				return nil
			}
			return missing(spec.Name)
		}
		same := func(x *indexDesign) bool { return x == ix }
		a.indexes, a.fullText = slices.DeleteFunc(a.indexes, same), slices.DeleteFunc(a.fullText, same)
		return nil
	case ast.AlterTableDropPrimaryKey:
		if a.primary == nil || a.primary[0].Hidden {
			return missing("PRIMARY")
		}
		a.primary, a.rewrite = nil, true
		return nil
	case ast.AlterTableRenameIndex:
		ix := a.index(spec.FromKey.O)
		if ix == nil {
			return mysql.NewDefaultError(mysql.ER_KEY_DOES_NOT_EXITS, spec.FromKey.O, a.old.Name)
		}
		if other := a.index(spec.ToKey.O); other != nil && other != ix {
			return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, spec.ToKey.O)
		}
		ix.Name = spec.ToKey.O
		return nil
	}
	return unsupported("this form of ALTER TABLE")
}

func (a *alteration) addKey(k *ast.Constraint) error {
	if k.Tp == ast.ConstraintCheck {
		a.rewrite = a.rewrite || k.Enforced // checks the rows
		return a.addCheck(k.Name, k.Expr, k.Enforced)
	}
	key, primary, err := constraint(k)
	if err != nil {
		return err
	}
	if key.fullText {
		return a.addIndex(key)
	}
	if !primary {
		if a.keys = append(a.keys, key); slices.ContainsFunc(key.parts, func(p keyPart) bool { return p.expr != nil }) {
			a.rewrite = true
		}
		return nil
	}
	return a.usePrimary(key.parts)
}

func (a *alteration) usePrimary(parts []keyPart) error {
	if a.primary != nil && a.primary[0].Hidden {
		a.columns = slices.DeleteFunc(a.columns, func(c *store.Column) bool { return c.Name == hiddenKey })
		a.primary = nil
	}
	a.rewrite = true
	return a.setPrimary(parts)
}

func (a *alteration) modify(c *store.Column, col *ast.ColumnDef, pos *ast.ColumnPosition) error {
	def, primary, unique, err := a.session.columnDef(col, a.design)
	if err != nil {
		return err
	}
	if other := a.find(def.Name); other != nil && other != c {
		return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, def.Name)
	}
	if primary && a.primary != nil && !a.primary[0].Hidden {
		return mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
	}
	if (c.Generated != "") != (def.Generated != "") && (def.Generated != "" && !def.Stored || c.Generated != "" && !c.Stored) {
		return mysql.NewError(3106, "'Changing the STORED status' is not supported for generated columns.")
	}
	if !strings.EqualFold(def.Name, c.Name) {
		if err := a.renameColumn(c, def.Name); err != nil {
			return err
		}
	}
	a.rewrite = a.rewrite || def.AutoInc && !c.AutoInc || def.Generated != c.Generated
	def.ID, def.Initial = c.ID, c.Initial
	def.NotNull = def.NotNull || slices.Contains(a.primary, c)
	a.rewrite = a.rewrite || !fits(c, def)
	*c = *def // the keys keep referring to it
	if primary {
		if err := a.usePrimary([]keyPart{{name: c.Name}}); err != nil {
			return err
		}
	}
	if unique {
		a.keys = append(a.keys, keyDef{unique: true, parts: []keyPart{{name: c.Name}}})
	}
	if pos != nil && pos.Tp != ast.ColumnPositionNone {
		if pos.Tp == ast.ColumnPositionAfter && a.find(pos.RelativeColumn.Name.O) == c {
			return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, c.Name, a.old.Name)
		}
		a.columns = slices.DeleteFunc(a.columns, func(x *store.Column) bool { return x == c })
		return a.place(c, pos)
	}
	return nil
}

// fits reports whether all values stored under definition a are valid under b.
func fits(a, b *store.Column) bool {
	if b.NotNull && !a.NotNull {
		return false
	}
	switch {
	case a.Binary != b.Binary || a.Collation != b.Collation:
		return false
	case a.Type.IsList():
		return a.Type == b.Type && len(a.Members) <= len(b.Members) && slices.Equal(a.Members, b.Members[:len(a.Members)])
	case a.Type == store.YearType || a.Type == store.BitType || b.Type == store.YearType || b.Type == store.BitType:
		return a.Type == b.Type && a.Length <= b.Length
	case a.Type.IsText() && b.Type.IsText():
		if b.Type == store.Char && (a.Type != store.Char || b.Binary && a.Length != b.Length) {
			return false // it has no trailing spaces, or a fixed size
		}
		capacity := func(c *store.Column, bytes int) int {
			if c.Type == store.Text || c.Binary {
				return c.Length
			}
			return c.Length * bytes
		}
		if a.Type == store.Text || b.Type == store.Text {
			return capacity(b, 1) >= capacity(a, 4)
		}
		return b.Length >= a.Length
	case a.Type.IsInteger() && b.Type.IsInteger():
		return a.Unsigned == b.Unsigned && maxInteger(b) >= maxInteger(a)
	}
	return a.Type == b.Type && a.Unsigned == b.Unsigned && a.Scale == b.Scale && a.Length <= b.Length
}

func (a *alteration) finish() (*store.Change, error) {
	if a.primary == nil {
		if err := a.hide(); err != nil {
			return nil, err
		}
		a.columns[len(a.columns)-1].Initial = nil
	}
	if !a.rewrite {
		def, err := a.table()
		if err != nil {
			return nil, err
		}
		def.ID, def.Created = a.old.ID, a.old.Created
		// Report what is wrong with the new indexes before changing anything.
		for _, k := range a.keys {
			if err := a.addIndex(k); err != nil {
				return nil, err
			}
		}
		_, err = a.table()
		return &store.Change{Def: def}, err
	}
	for _, k := range a.keys {
		if err := a.addIndex(k); err != nil {
			return nil, err
		}
	}
	def, err := a.table()
	if err != nil {
		return nil, err
	}
	def.ID, def.Created = a.old.ID, a.old.Created
	program, err := a.session.programFor(def)
	if err != nil {
		return nil, err
	}
	auto := slices.IndexFunc(def.Columns, func(c *store.Column) bool { return c.AutoInc && !c.Hidden })
	if auto >= 0 {
		if at := a.old.AutoIncrement(); at >= 0 && a.old.Columns[at].ID == def.Columns[auto].ID {
			auto = -1 // has its values already
		}
	}
	x := a.session.execution(nil, nil)
	from := make([]int, len(def.Columns)) // positions in the old row
	added := make(store.Row, len(def.Columns))
	for i, c := range def.Columns {
		from[i] = slices.IndexFunc(a.old.Columns, func(o *store.Column) bool { return o.ID == c.ID })
		if c.Initial != nil {
			added[i] = *c.Initial
		}
		c.Initial = nil
	}
	number, largest := 0, uint64(0)
	return &store.Change{Def: def, Convert: func(old store.Row) (store.Row, error) {
		number++
		row := slices.Clone(added)
		for i, c := range def.Columns {
			if c.Generated != "" {
				continue
			}
			if from[i] < 0 {
				if e := program.defaults[i]; e != nil {
					v, err := e.eval(&env{execution: x, rows: []store.Row{row}})
					if err == nil {
						v, err = a.session.assign(c, v, number)
					}
					if err != nil {
						return nil, err
					}
					row[i] = v
				}
				if c.Name == hiddenKey {
					row[i] = store.UintValue(uint64(number))
				}
				continue
			}
			var err error
			if row[i], err = a.session.assign(c, old[from[i]], number); err != nil {
				return nil, err
			}
		}
		if auto >= 0 {
			if id := row[auto]; id.IsNull() || id.N == 0 {
				largest++
				row[auto] = store.UintValue(largest)
				if c := def.Columns[auto]; !c.Unsigned {
					row[auto] = store.IntValue(int64(largest))
				}
			} else if id.K == store.Uint || id.Int() > 0 {
				largest = max(largest, id.N)
			}
			a.largest = largest
		}
		return row, program.finish(x, row, number, false)
	}}, nil
}

// initialValue is what existing rows get for a new column.
func (s *Session) initialValue(c *store.Column) *store.Value {
	var v store.Value
	switch {
	case c.DefaultExpr != "" || c.Generated != "":
		return nil
	case c.DefaultNow:
		v = store.DatetimeValue(s.execution(nil, nil).now, c.Scale)
	case c.Default != nil:
		v = *c.Default
	case c.NotNull:
		v = implicitDefault(c)
	}
	if v.IsNull() {
		return nil
	}
	return &v
}

// implicitDefault is the value of a NOT NULL column for which none is given.
func implicitDefault(c *store.Column) store.Value {
	switch {
	case c.Binary:
		v, _ := assignString(c, "", 0)
		return v
	case c.Type.IsText():
		return store.StringValue("").Collated(c.Collation)
	case c.Type == store.EnumType:
		return c.Member(1)
	case c.Type == store.SetType:
		return c.Member(0)
	case c.Type == store.TimeType:
		return store.TimeValue(0, c.Scale)
	case c.Type == store.JSONType:
		return store.Value{K: store.JSON, S: "null"}
	case c.Type == store.DecimalType:
		return store.Value{K: store.Decimal, Scale: uint8(c.Scale)}
	case c.Type == store.DateType:
		return store.Value{K: store.Date}
	case c.Type.IsFloat():
		return c.FloatValue(0)
	case c.Type.IsTime():
		return store.Value{K: store.Datetime, Scale: uint8(c.Scale)}
	case c.Unsigned:
		return store.UintValue(0)
	}
	return store.IntValue(0)
}
