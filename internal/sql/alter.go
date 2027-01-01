package sql

import (
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// alteration is an ALTER TABLE statement being applied to a definition.
type alteration struct {
	*design
	session  *Session
	old      *store.Table
	adds     bool                         // ADD SYSTEM VERSIONING
	rewrite  bool                         // stored rows do not fit the new definition
	keys     []keyDef                     // indexes to add
	optional map[*ast.AlterTableSpec]bool // with IF [NOT] EXISTS
	notes    []error                      // what these left out
	largest  uint64                       // AUTO_INCREMENT value given to old rows
	catalog  *store.Catalog
	renamed  map[string]string
	dropped  []string // columns
	dropsKey bool     // DROP PRIMARY KEY
	lostKey  bool     // all columns of the primary key are dropped
	// replaced are dropped columns that a later part of the statement adds again,
	// which keep their places in keys. added tells which those are.
	replaced map[string]*store.Column
	added    map[string]bool
	start    uint64            // of the ids for old rows, less one
	text     string            // of the statement
	periods  []*ast.Constraint // to add
	zeroDate error             // for old rows, which cannot get a value for a new column
	// partly tells that single partitions change, and clause how. last are the positions of
	// the last one that REORGANIZE PARTITION replaces and of the last new one, and open
	// tells that it was the last of the table.
	partly bool
	clause string
	last   *[2]int
	open   bool
}

// dropsConstraint tells DROP CONSTRAINT, for any kind, from DROP CHECK, which are
// the same for the parser.
func (a *alteration) dropsConstraint(spec *ast.AlterTableSpec) bool {
	return spec.Tp == ast.AlterTableDropCheck &&
		regexp.MustCompile("(?i)drop\\s+constraint\\s+[`\"]?"+optionalMark+"?"+regexp.QuoteMeta(spec.Constraint.Name)+"\\b").MatchString(a.text)
}

func (a *alteration) dropsForeign(spec *ast.AlterTableSpec) bool {
	return a.dropsConstraint(spec) && a.hasForeign(spec.Constraint.Name)
}

// dropConstraint is DROP CONSTRAINT, for a key or a check.
func (a *alteration) dropConstraint(name string) error {
	if a.period != nil && strings.EqualFold(a.period.check.Name, name) {
		return mysql.NewError(erPeriodDrop, "Can't DROP CONSTRAINT `"+name+"`. Use DROP PERIOD `"+a.period.name+"` for this")
	}
	var found []*ast.AlterTableSpec
	add := func(kind ast.AlterTableType) {
		found = append(found, &ast.AlterTableSpec{Tp: kind, Name: name, Constraint: &ast.Constraint{Name: name}})
	}
	if ix := a.index(name); strings.EqualFold(name, "PRIMARY") && (ix != nil || a.primary != nil && !a.primary[0].Hidden) {
		add(ast.AlterTableDropPrimaryKey)
	} else if ix != nil && ix.Unique {
		add(ast.AlterTableDropIndex)
	}
	if a.hasForeign(name) {
		add(ast.AlterTableDropForeignKey)
	}
	if i := slices.IndexFunc(a.checks, func(c *store.Check) bool { return strings.EqualFold(c.Name, name) }); i >= 0 {
		if len(found) == 0 {
			a.checks = slices.Delete(a.checks, i, i+1)
			return nil
		}
		add(ast.AlterTableDropCheck)
	}
	switch len(found) {
	case 0:
		return mysql.NewError(3940, "Constraint '"+name+"' does not exist.")
	case 1:
		return a.apply(found[0])
	}
	return mysql.NewError(3939, "Table has multiple constraints with the name '"+name+"'. Please use constraint specific 'DROP' clause.")
}

func (s *Session) alterTable(x *ast.AlterTableStmt) (*mysql.Result, error) {
	schema, name, err := s.tableName(x.Table)
	if err != nil {
		return nil, err
	}
	if err := s.changeLocked(schema, name); err != nil {
		return nil, err
	}
	var settings tableSettings
	var renames [][4]string
	var specs []*ast.AlterTableSpec
	force := false
	for _, spec := range x.Specs {
		switch spec.Tp {
		case ast.AlterTableRenameTable:
			if err := s.rename(&renames, x.Table, spec.NewTable); err != nil {
				return nil, err
			}
			if r := renames[len(renames)-1]; r[0] == r[2] && r[1] == r[3] {
				renames = renames[:len(renames)-1]
			}
		case ast.AlterTableOption:
			s.substitution(&settings, name)
			if err := settings.read(spec.Options); err != nil {
				return nil, err
			}
		case ast.AlterTableForce:
			force = true
		case ast.AlterTableDisableKeys:
			s.expectDump(schema, name)
		case ast.AlterTableLock, ast.AlterTableAlgorithm, ast.AlterTableEnableKeys, ast.AlterTableOrderByColumns:
		default:
			specs = append(specs, spec)
		}
	}
	specs, marked := optional(exchanged(specs))
	temporary := s.temps.Table(schema, name) != nil
	alter := s.db.AlterTable
	if temporary {
		alter = s.temps.Alter
	}
	c, err := s.catalog()
	if err != nil {
		return nil, err
	}
	var table *store.Table
	var done *alteration
	var later []keyDef
	// Runs again if other DDL statements interfere. Without changes it still
	// checks that the table exists.
	err = alter(schema, name, func(t *store.Table) (*store.Change, error) {
		if t.View != nil {
			return nil, mysql.NewError(1347, "'"+schema+"."+name+"' is not BASE TABLE")
		}
		a := &alteration{design: s.designOf(t), session: s, old: t, catalog: c, text: x.OriginalText(), optional: marked}
		settings.apply(a.design)
		a.start = max(settings.autoStart, 1) - 1
		versions := settings.versioning
		versions.altered, a.adds = true, versions.add
		if err := a.versionedAlter(specs, &versions); err != nil {
			return nil, err
		}
		if versions.add && t.Versioning != nil {
			return nil, mysql.NewError(erVersAlready, "Table `"+t.Name+"` is already system-versioned")
		}
		if temporary && versions.add {
			return nil, noVersions("CREATE TEMPORARY TABLE")
		}
		if versions.drop {
			if err := a.dropVersioning(specs); err != nil {
				return nil, err
			}
		}
		if settings.convert {
			for _, c := range a.columns {
				old := *c
				if (c.Type.IsText() && !c.Binary || c.Type.IsList()) && c.Collation != a.collation {
					c.Collation, a.rewrite = a.collation, true
					a.rewrite = a.rewrite || a.divides(&old, c)
				}
			}
		}
		a.added, a.replaced = map[string]bool{}, map[string]*store.Column{}
		for _, spec := range specs {
			for _, c := range spec.NewColumns {
				a.added[c.Name.Name.L] = spec.Tp == ast.AlterTableAddColumns
			}
		}
		// Foreign keys go first, so that the keys they need can go too.
		rest := slices.Clone(specs)
		for i, spec := range specs {
			if spec.Tp != ast.AlterTableDropForeignKey && !a.dropsForeign(spec) {
				continue
			}
			if err := a.apply(spec); err != nil {
				return nil, err
			}
			rest[i] = nil
		}
		// What divides the table anew can use new columns, and is no reason to keep old ones.
		var divide *ast.AlterTableSpec
		for i, spec := range rest {
			if spec == nil || spec.Tp != ast.AlterTablePartition && spec.Tp != ast.AlterTableRemovePartitioning {
				continue
			}
			if divide != nil || t.Partitioning == nil && spec.Tp == ast.AlterTableRemovePartitioning {
				return nil, errNotPartitioned()
			}
			divide, rest[i], a.partitioning = spec, nil, nil
		}
		for _, spec := range append(rest, divide) {
			if spec == nil {
				continue
			}
			if err := a.apply(spec); err != nil {
				return nil, err
			}
		}
		if err := a.setPeriods(a.periods, &versions); err != nil {
			return nil, err
		}
		if a.period != nil && a.period.check.Name == "" {
			a.rewrite = true // checks the rows
		}
		a.addPeriodCheck()
		if err := a.finishVersioning(&versions); err != nil {
			return nil, err
		}
		a.columns = slices.DeleteFunc(a.columns, func(c *store.Column) bool {
			// The column of a functional index goes with the last index that uses it.
			return c.Hidden && c.Generated != "" && !slices.ContainsFunc(a.indexes, func(ix *indexDesign) bool { return slices.Contains(ix.columns, c) })
		})
		if len(a.dropped) > 0 && !slices.ContainsFunc(a.columns, func(c *store.Column) bool { return !c.Hidden }) {
			return nil, mysql.NewDefaultError(mysql.ER_CANT_REMOVE_ALL_FIELDS)
		}
		for _, k := range a.checks {
			for _, n := range a.dropped {
				if a.find(n) == nil && usesColumn(k.Expr, n) {
					return nil, mysql.NewError(3959, "Check constraint '"+k.Name+"' uses column '"+n+"', hence column cannot be dropped or renamed.")
				}
			}
		}
		a.rewrite = a.rewrite || temporary && len(a.keys) > 0 || force
		change, err := a.checked()
		if err != nil {
			return nil, err
		}
		change.Renamed = a.renamed
		if len(specs) > 0 {
			if err := s.keyRequired(change.Def); err != nil {
				return nil, err
			}
		}
		if err := a.checkAdded(change.Def); err != nil {
			return nil, err
		}
		if !temporary {
			at, checks := [2]string{schema, name}, change.Def.Checks
			for _, r := range renames {
				at, checks = [2]string{r[2], r[3]}, store.RenamedChecks(checks, r[1], r[3])
			}
			if at == [2]string{schema, name} || c.Table(at[0], at[1]) == nil {
				var others []*store.Check // not those of the table under its old name
				for _, k := range checks {
					if at[0] != schema || !slices.ContainsFunc(t.Checks, func(o *store.Check) bool { return strings.EqualFold(o.Name, k.Name) }) {
						others = append(others, k)
					}
				}
				if err := c.FreeChecks(at[0], at[1], others); err != nil {
					return nil, checkNameError(err)
				}
			}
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
	for _, why := range done.notes {
		s.noteError("Note", why)
	}
	if done.largest > 0 {
		settings.autoStart = max(settings.autoStart, done.largest+1)
	}
	if later == nil {
		s.noteUnused(done.unused)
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
		for _, r := range renames {
			s.renameLock([2]string{r[0], r[1]}, [2]string{r[2], r[3]})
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
		a := &alteration{design: s.designOf(t), session: s, old: t, rewrite: true, keys: keys}
		return a.finish()
	})
	return ok(0, 0), ddlError(err, schema, name)
}

// checkAdded checks foreign keys that the statement adds.
func (a *alteration) checkAdded(t *store.Table) error {
	var added []*store.ForeignKey
	for i, k := range a.foreign {
		if k.added {
			added = append(added, t.ForeignKeys[i])
		}
	}
	if len(added) == 0 {
		return nil
	}
	s, schema, name := a.session, a.old.Schema, a.old.Name
	def := t.Bound(schema, name)
	if err := s.checkForeign(a.catalog, def, schema, name, added); err != nil || !s.isOn("foreign_key_checks") {
		return err
	}
	for _, k := range added {
		if slices.ContainsFunc(k.Columns, func(c int) bool { return a.old.Column(def.Columns[c].Name) < 0 }) {
			continue // a new column
		}
		if err := s.checkOrphans(schema, name, def, k); err != nil {
			return err
		}
	}
	return nil
}

func (a *alteration) apply(spec *ast.AlterTableSpec) error {
	missing := func(name string) error { return mysql.NewDefaultError(mysql.ER_CANT_DROP_FIELD_OR_KEY, name) }
	unknown := func(name string) error {
		return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, name, a.old.Name)
	}
	if k := spec.Constraint; k != nil && strings.HasPrefix(k.Name, versionMark) {
		if spec.Tp == ast.AlterTableAddConstraint {
			a.periods = append(a.periods, k)
			return nil
		}
		return a.dropPeriodOf(k)
	}
	if a.optional[spec] {
		if why := a.skips(spec); why != nil {
			a.notes = append(a.notes, why)
			return nil
		}
	}
	switch spec.Tp {
	case ast.AlterTablePartition, ast.AlterTableRemovePartitioning, ast.AlterTableAddPartitions, ast.AlterTableDropPartition,
		ast.AlterTableTruncatePartition, ast.AlterTableCoalescePartitions, ast.AlterTableReorganizePartition, ast.AlterTableRebuildPartition:
		return a.partition(spec)
	case ast.AlterTableAddColumns:
		for _, col := range spec.NewColumns {
			if spec.IfNotExists && a.find(col.Name.Name.O) != nil {
				a.notes = append(a.notes, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, col.Name.Name.O))
				continue
			}
			c, primary, unique, err := a.session.columnDef(col, a.design)
			if err != nil {
				return err
			}
			if err := a.add(c, spec.Position); err != nil {
				return err
			}
			if old := a.replaced[strings.ToLower(c.Name)]; old != nil {
				a.replace(old, c)
			}
			if m := a.session.modes; c.Type.IsTime() && c.NotNull && c.Default == nil && c.DefaultExpr == "" && !c.DefaultNow && c.Generated == "" && c.RowTime == "" && m.strict && m.noZeroDate {
				text := "datetime value: '0000-00-00 00:00:00'"
				if c.Type == store.DateType {
					text = "date value: '0000-00-00'"
				}
				a.rewrite, a.zeroDate = true, mysql.NewError(mysql.ER_TRUNCATED_WRONG_VALUE, "Incorrect "+text+" for column '"+c.Name+"' at row 1")
			}
			if c.AutoInc || c.Generated != "" || c.DefaultExpr != "" || noGeometry(c) {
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
			for _, k := range a.session.references(col) {
				if err := a.addKey(k); err != nil {
					return err
				}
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
		if a.dropsConstraint(spec) {
			return a.dropConstraint(name)
		}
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
		if c == nil || c.Implicit {
			if spec.IfExists {
				a.notes = append(a.notes, missing(spec.OldColumnName.Name.O))
				return nil
			}
			return missing(spec.OldColumnName.Name.O)
		}
		if a.partitioning != nil && a.session.maria() && slices.Contains(partitionColumns(a.partitioning), strings.ToLower(c.Name)) {
			return mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, c.Name)
		}
		if err := a.needsPartitions(c); err != nil {
			return err
		}
		if p := a.period; p != nil && (c == p.start || c == p.end) {
			return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, c.Name, "CHECK")
		}
		if own, kid := a.usedBy(c); own != nil {
			return mysql.NewError(1828, "Cannot drop column '"+c.Name+"': needed in a foreign key constraint '"+own.Name+"'")
		} else if kid != nil {
			return mysql.NewError(1829, "Cannot drop column '"+c.Name+"': needed in a foreign key constraint '"+kid.Key.Name+"' of table '"+kid.Table.Name+"'")
		}
		if err := a.neededBy(c); err != nil {
			return err
		}
		a.dropped = append(a.dropped, c.Name)
		if name := strings.ToLower(c.Name); a.added[name] {
			a.replaced[name], a.rewrite = c, true
			a.columns = slices.DeleteFunc(a.columns, func(x *store.Column) bool { return x == c })
			return nil
		}
		if i := slices.Index(a.primary, c); i >= 0 {
			if a.primary, a.rewrite = slices.Delete(a.primary, i, i+1), true; len(a.primary) == 0 {
				a.primary, a.lostKey = nil, true
			}
		}
		a.checks = slices.DeleteFunc(a.checks, func(x *store.Check) bool {
			names := columnsIn(x.Expr)
			return len(names) == 1 && strings.EqualFold(names[0], c.Name)
		})
		a.columns = slices.DeleteFunc(a.columns, func(x *store.Column) bool { return x == c })
		for _, ix := range a.fullText {
			if n := len(ix.columns); !unbuilt(&ix.Index) {
				ix.columns = slices.DeleteFunc(ix.columns, func(x *store.Column) bool { return x == c })
				a.rewrite = a.rewrite || len(ix.columns) < n && len(ix.columns) > 0 // it has other places then
			}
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
		for _, ix := range a.indexes {
			if i := slices.Index(ix.includes, c); i >= 0 {
				ix.includes, a.rewrite = slices.Delete(ix.includes, i, i+1), true
			}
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
		if a.isGenerated(c) {
			return generatedKeyFixed()
		}
		if c == nil || c.Implicit {
			if spec.IfExists {
				a.notes = append(a.notes, unknown(name))
				return nil
			}
			return unknown(name)
		}
		was := *c
		if err := a.modify(c, col, spec.Position); err != nil {
			return err
		}
		if now := a.find(col.Name.Name.O); now != nil && was.RowTime != "" && now.RowTime == "" && a.versioning != nil {
			return mysql.NewError(4130, "Can not change system versioning field `"+was.Name+"`")
		} else if now != nil && now.RowTime != "" && was.RowTime == now.RowTime {
			return mysql.NewError(4134, "Duplicate ROW "+strings.ToUpper(now.RowTime)+" column `"+now.Name+"`")
		} else if now != nil && now.Unversioned && a.old.Versioning == nil && a.versioning == nil && !a.adds {
			return notVersioned(a.old.Name)
		}
		return nil
	case ast.AlterTableRenameColumn:
		c := a.find(spec.OldColumnName.Name.O)
		if c == nil || c.Implicit {
			return unknown(spec.OldColumnName.Name.O)
		}
		if a.isGenerated(c) {
			return generatedKeyFixed()
		}
		if other := a.find(spec.NewColumnName.Name.O); other != nil && other != c {
			return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, spec.NewColumnName.Name.O)
		}
		if err := a.needsPartitions(c); err != nil {
			return err
		}
		return a.renameColumn(c, spec.NewColumnName.Name.O)
	case ast.AlterTableAlterColumn: // SET DEFAULT or DROP DEFAULT
		col := spec.NewColumns[0]
		c := a.find(col.Name.Name.O)
		if c == nil {
			return unknown(col.Name.Name.O)
		}
		if len(col.Options) > 0 {
			if v, isValue := col.Options[0].Expr.(ast.ValueExpr); isValue {
				if what, isMark := strings.CutPrefix(v.GetString(), visibilityMark); isMark {
					c.Invisible = what == "INVISIBLE"
					return nil
				}
			}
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
				a.notes = append(a.notes, missing(spec.Name))
				return nil
			}
			return missing(spec.Name)
		}
		if err := a.needed(ix); err != nil {
			return err
		}
		same := func(x *indexDesign) bool { return x == ix }
		a.indexes, a.fullText = slices.DeleteFunc(a.indexes, same), slices.DeleteFunc(a.fullText, same)
		return nil
	case ast.AlterTableDropForeignKey:
		if !a.hasForeign(spec.Name) {
			return missing(spec.Name)
		}
		a.foreign = slices.DeleteFunc(a.foreign, func(k *foreignDesign) bool { return strings.EqualFold(k.Name, spec.Name) })
		return nil
	case ast.AlterTableDropPrimaryKey:
		a.dropsKey = true
		if a.index("PRIMARY") != nil {
			a.indexes = slices.DeleteFunc(a.indexes, func(ix *indexDesign) bool { return ix.Name == "PRIMARY" })
			return nil
		}
		if a.lostKey {
			a.lostKey = false
			return nil
		}
		if a.primary == nil || a.primary[0].Hidden {
			return missing("PRIMARY")
		}
		a.primary, a.keyPeriod, a.rewrite = nil, false, true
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
		return a.addCheck(k.Name, k.Expr, k.Enforced, "")
	}
	if k.Tp == ast.ConstraintForeignKey {
		if a.old.Temporary {
			return mysql.NewDefaultError(mysql.ER_CANNOT_ADD_FOREIGN)
		}
		if err := a.addForeign(k, a.old.Schema); err != nil {
			return err
		}
		if key, needed := a.foreignIndex(k, a.foreign[len(a.foreign)-1]); needed && !slices.ContainsFunc(a.keys, func(o keyDef) bool {
			return len(o.parts) >= len(key.parts) && slices.EqualFunc(o.parts[:len(key.parts)], key.parts, func(x, y keyPart) bool { return strings.EqualFold(x.name, y.name) })
		}) {
			a.keys = append(a.keys, key)
		}
		return nil
	}
	key, primary, err := constraint(k)
	if err != nil {
		return err
	}
	a.session.completeKey(&key)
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
	if a.maria { // the CHECK of a column is a part of its definition there
		a.checks = slices.DeleteFunc(a.checks, func(k *store.Check) bool { return strings.EqualFold(k.Column, c.Name) })
	}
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
		if err := a.needsPartitions(c); err != nil {
			return err
		}
		if err := a.renameColumn(c, def.Name); err != nil {
			return err
		}
	}
	if a.session.isOn("foreign_key_checks") && (def.Type != c.Type || def.Unsigned != c.Unsigned || c.Type == store.DecimalType && (def.Length != c.Length || def.Scale != c.Scale)) {
		if own, kid := a.usedBy(c); own != nil {
			return mysql.NewError(1832, "Cannot change column '"+c.Name+"': used in a foreign key constraint '"+own.Name+"'")
		} else if kid != nil {
			return mysql.NewError(1833, "Cannot change column '"+c.Name+"': used in a foreign key constraint '"+kid.Key.Name+"' of table '"+kid.Table.Schema+"."+kid.Table.Name+"'")
		}
	}
	a.rewrite = a.rewrite || !def.Compression.Same(c.Compression) || def.Storage != c.Storage || def.AutoInc && !c.AutoInc || def.Generated != c.Generated
	def.ID, def.Initial = c.ID, c.Initial
	def.NotNull = def.NotNull || slices.Contains(a.primary, c)
	a.rewrite = a.rewrite || a.divides(c, def) || !fits(c, def) || def.Length != c.Length && slices.ContainsFunc(a.fullText, func(ix *indexDesign) bool { return ix.Vector != nil && ix.columns[0] == c })
	if c.Type == store.GeometryType || def.Type == store.GeometryType {
		if err := a.reshaped(c, def); err != nil {
			return err
		}
	}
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
	case b.Type == store.GeometryType:
		return a.Type == b.Type && (a.Shape == b.Shape || b.Shape == geo.Any) && (b.SRID == nil || b.Exact || a.SRID != nil && *a.SRID == *b.SRID)
	case b.Type == store.VectorType:
		return a.Type == b.Type && (a.Length == b.Length || a.Length < b.Length && !b.Exact)
	case a.Type.IsAddress() || b.Type.IsAddress():
		return a.Type == b.Type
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

// replace puts c in the keys that contained old, a dropped column of the same name.
func (a *alteration) replace(old, c *store.Column) {
	swap := func(columns []*store.Column) {
		for i := range columns {
			if columns[i] == old {
				columns[i] = c
			}
		}
	}
	swap(a.primary)
	for _, ix := range slices.Concat(a.indexes, a.fullText) {
		swap(ix.columns)
	}
}

func generatedKeyFixed() error {
	return mysql.NewError(4110, "Altering generated invisible primary key column '"+generatedKey+"' is not allowed.")
}

func (a *alteration) checked() (*store.Change, error) {
	c, err := a.finish()
	if err == nil {
		err = checkNames(c.Def)
	}
	return c, err
}

func (a *alteration) finish() (*store.Change, error) {
	if a.primary == nil && a.index("PRIMARY") == nil && a.session.isOn("sql_generate_invisible_primary_key") {
		return nil, mysql.NewError(1235, "This version of MySQL doesn't yet support 'existing primary key drop without adding a new primary key. "+
			"In @@sql_generate_invisible_primary_key=ON mode table should have a primary key. Please add a new primary key to be able to drop existing primary key.'")
	}
	if a.dropsKey && a.find(generatedKey) != nil && isGeneratedKey(a.old) {
		return nil, mysql.NewError(4111, "Please drop primary key column to be able to drop generated invisible primary key.")
	}
	if a.primary == nil {
		if err := a.hide(); err != nil {
			return nil, err
		}
		a.columns[len(a.columns)-1].Initial = nil
	}
	if a.partly {
		return a.partitionChange()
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
		if _, err = a.table(); err != nil || !a.choosesOther(def) {
			return &store.Change{Def: def}, err
		}
		a.keys, a.rewrite = nil, true
	}
	a.anew = true
	if a.partitioning != nil {
		a.partitioning = a.partitioning.Copy()
		a.partitioning.Anew()
	}
	for _, k := range a.keys {
		if err := a.addIndex(k); err != nil {
			return nil, err
		}
	}
	for _, ix := range a.fullText {
		if unbuilt(&ix.Index) { // from before they were built
			ix.Text = &store.TextIndex{}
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
	if a.session.maria() { // rows can violate those that the columns had: a new JSON NOT NULL is empty
		program.checks = slices.DeleteFunc(program.checks, func(c checked) bool {
			return c.column != "" && slices.ContainsFunc(a.old.Checks, func(k *store.Check) bool {
				return k.Column == c.column && slices.ContainsFunc(def.Checks, func(n *store.Check) bool { return n.Column == c.column && n.Expr == k.Expr })
			})
		})
	}
	auto := slices.IndexFunc(def.Columns, func(c *store.Column) bool { return c.AutoInc && !c.Hidden })
	if auto >= 0 {
		if at := a.old.AutoIncrement(); at >= 0 && a.old.Columns[at].ID == def.Columns[auto].ID {
			auto = -1 // has its values already
		}
	}
	x := a.session.execution(nil, nil)
	past := *program // for past rows: they keep what was valid once
	past.checks = nil
	_, end := a.old.RowTimes()
	from := make([]int, len(def.Columns)) // positions in the old row
	added := make(store.Row, len(def.Columns))
	for i, c := range def.Columns {
		from[i] = slices.IndexFunc(a.old.Columns, func(o *store.Column) bool { return o.ID == c.ID })
		if c.Initial != nil {
			added[i] = *c.Initial
		}
		c.Initial = nil
	}
	number, largest := 0, a.start
	return &store.Change{Def: def, Convert: func(old store.Row) (store.Row, error) {
		if number++; a.zeroDate != nil {
			return nil, a.zeroDate
		}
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
				if noGeometry(c) {
					return nil, mysql.NewDefaultError(mysql.ER_INVALID_USE_OF_NULL)
				}
				if c.Name == hiddenKey {
					row[i] = store.UintValue(uint64(number))
				}
				continue
			}
			var err error
			if c.Type == store.GeometryType && c.NotNull && old[from[i]].IsNull() {
				return nil, mysql.NewDefaultError(mysql.ER_INVALID_USE_OF_NULL)
			}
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
		if end >= 0 && old[end] != store.EndOfTime {
			return row, past.finish(x, row, number, false)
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
		v = s.execution(nil, nil).current(c)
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
	case c.Type == store.GeometryType:
		return store.BytesValue("")
	case c.Type == store.VectorType:
		if !c.Exact {
			return store.BytesValue("")
		}
		return store.BytesValue(strings.Repeat("\x00", 4*c.Length))
	case c.Type == store.EnumType:
		return c.Member(1)
	case c.Type == store.SetType:
		return c.Member(0)
	case c.Type == store.TimeType:
		return store.TimeValue(0, c.Scale)
	case c.Type == store.JSONType:
		return store.Value{K: store.JSON, S: "null"}
	case c.Type.IsAddress():
		kind, size, _ := c.Type.AddressKind()
		return store.Value{K: kind, S: strings.Repeat("\x00", size)}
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

// exchanged orders the renaming of columns so that a name can go to another column that has
// given it up in the same statement: with a name in between.
func exchanged(specs []*ast.AlterTableSpec) []*ast.AlterTableSpec {
	renames := func(x *ast.AlterTableSpec) (from, to string) {
		switch x.Tp {
		case ast.AlterTableRenameColumn:
			return x.OldColumnName.Name.L, x.NewColumnName.Name.L
		case ast.AlterTableChangeColumn:
			return x.OldColumnName.Name.L, x.NewColumns[0].Name.Name.L
		}
		return "", ""
	}
	var first []*ast.AlterTableSpec
	out := slices.Clone(specs)
	for i, x := range specs {
		_, to := renames(x)
		for j := i + 1; to != "" && j < len(specs); j++ {
			if from, next := renames(specs[j]); from == to && next != from {
				between := &ast.ColumnName{Name: ast.NewCIStr("fundb#" + strconv.Itoa(j))}
				first = append(first, &ast.AlterTableSpec{Tp: ast.AlterTableRenameColumn, OldColumnName: specs[j].OldColumnName, NewColumnName: between})
				y := *specs[j]
				y.OldColumnName = between
				out[j] = &y
			}
			if specs[j].Tp == ast.AlterTableDropColumn && specs[j].OldColumnName.Name.L == to {
				first, out[j] = append(first, specs[j]), nil
			}
		}
	}
	return append(first, slices.DeleteFunc(out, func(x *ast.AlterTableSpec) bool { return x == nil })...)
}
