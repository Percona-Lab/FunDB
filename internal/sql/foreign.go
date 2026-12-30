package sql

import (
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// foreignDesign is a foreign key of a table definition being put together.
type foreignDesign struct {
	store.ForeignKey
	columns []*store.Column
	added   bool
}

func (d *design) hasForeign(name string) bool {
	return slices.ContainsFunc(d.foreign, func(k *foreignDesign) bool { return strings.EqualFold(k.Name, name) })
}

// addForeign adds a foreign key, and an index for it if there is none.
func (d *design) addForeign(k *ast.Constraint, schema string) error {
	r := k.Refer
	parts, err := keyParts(k.Keys)
	if err != nil {
		return err
	}
	f := &foreignDesign{ForeignKey: store.ForeignKey{Name: k.Name, Schema: r.Table.Schema.O, Table: r.Table.Name.O}, added: true}
	if f.Schema == "" {
		f.Schema = schema
	}
	const longest = 64
	switch {
	case utf8.RuneCountInString(f.Schema) > longest:
		return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, f.Schema)
	case utf8.RuneCountInString(f.Table) > longest:
		return mysql.NewDefaultError(mysql.ER_WRONG_TABLE_NAME, f.Table)
	}
	if f.Name == "" {
		last := 0
		for _, o := range d.foreign {
			if n, found := strings.CutPrefix(o.Name, d.foreignPrefix()); found {
				if i, err := strconv.Atoi(n); err == nil {
					last = max(last, i)
				}
			}
		}
		f.Name = d.foreignPrefix() + strconv.Itoa(last+1)
	}
	if utf8.RuneCountInString(f.Name) > longest {
		return mysql.NewDefaultError(mysql.ER_TOO_LONG_IDENT, f.Name)
	}
	if d.hasForeign(f.Name) {
		return mysql.NewError(1826, "Duplicate foreign key constraint name '"+f.Name+"'")
	}
	for _, p := range parts {
		c := d.find(p.name)
		if c == nil {
			return mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, p.name)
		}
		f.columns = append(f.columns, c)
	}
	refs, err := keyParts(r.IndexPartSpecifications)
	if err != nil {
		return err
	}
	for _, p := range refs {
		if utf8.RuneCountInString(p.name) > longest {
			return mysql.NewDefaultError(mysql.ER_WRONG_COLUMN_NAME, p.name)
		}
		f.Parent = append(f.Parent, p.name)
	}
	if len(f.Parent) != len(f.columns) {
		return mysql.NewError(1239, "Incorrect foreign key definition for '"+cmpOr(k.Name, "foreign key without name")+"': Key reference and table reference don't match")
	}
	if r.OnDelete != nil {
		f.OnDelete = strings.ToUpper(r.OnDelete.ReferOpt.String())
	}
	if r.OnUpdate != nil {
		f.OnUpdate = strings.ToUpper(r.OnUpdate.ReferOpt.String())
	}
	for _, c := range f.columns {
		if c.NotNull && (f.OnDelete == "SET NULL" || f.OnUpdate == "SET NULL") {
			return mysql.NewError(1830, "Column '"+c.Name+"' cannot be NOT NULL: needed in a foreign key constraint '"+f.Name+"' SET NULL")
		}
	}
	d.foreign = append(d.foreign, f)
	return nil
}

func begins(key, cols []*store.Column) bool {
	return len(key) >= len(cols) && slices.Equal(key[:len(cols)], cols)
}

// covered tells whether an index begins with the columns of a foreign key.
// without is an index that does not count.
func (d *design) covered(cols []*store.Column, without *indexDesign) bool {
	return begins(d.primary, cols) || slices.ContainsFunc(d.indexes, func(ix *indexDesign) bool {
		return ix != without && ix.Prefixes == nil && begins(ix.columns, cols)
	})
}

// foreignIndex returns the index that a new foreign key still needs, if any.
func (d *design) foreignIndex(k *ast.Constraint, f *foreignDesign) (keyDef, bool) {
	if d.covered(f.columns, nil) {
		return keyDef{}, false
	}
	def := keyDef{name: k.Name}
	if def.name != "" && d.index(def.name) != nil {
		def.name = ""
	}
	for _, c := range f.columns {
		def.parts = append(def.parts, keyPart{name: c.Name})
	}
	return def, true
}

// checkForeign checks new foreign keys against the tables they refer to.
func (s *Session) checkForeign(c *store.Catalog, t *store.Table, schema, name string, keys []*store.ForeignKey) error {
	err := s.checkParents(c, t, schema, name, keys)
	if s.maria() {
		return malformedKey(schema, name, err)
	}
	return err
}

func (s *Session) checkParents(c *store.Catalog, t *store.Table, schema, name string, keys []*store.ForeignKey) error {
	checks := s.isOn("foreign_key_checks")
	for _, k := range keys {
		for _, sibling := range c.Schemas[schema].Tables {
			if sibling.Name != name && !s.maria() && slices.ContainsFunc(sibling.ForeignKeys, func(o *store.ForeignKey) bool { return strings.EqualFold(o.Name, k.Name) }) {
				return mysql.NewError(1826, "Duplicate foreign key constraint name '"+k.Name+"'")
			}
		}
		p := c.Table(k.Schema, k.Table)
		if k.Schema == schema && k.Table == name {
			p = t
		}
		if p == nil && checks {
			return mysql.NewError(1824, "Failed to open the referenced table '"+k.Table+"'")
		}
		if p == nil {
			continue
		}
		if p.View != nil {
			return mysql.NewError(1347, "'"+k.Schema+"."+k.Table+"' is not BASE TABLE")
		}
		cols := parentColumns(p, k.Parent)
		for i, col := range cols {
			if col < 0 {
				return mysql.NewError(3734, "Failed to add the foreign key constraint. Missing column '"+k.Parent[i]+"' for constraint '"+k.Name+"' in the referenced table '"+k.Table+"'")
			}
			a, b := t.Columns[k.Columns[i]], p.Columns[col]
			if b.Generated != "" && !b.Stored {
				return mysql.NewError(3733, "Foreign key '"+k.Name+"' uses virtual column '"+b.Name+"' which is not supported.")
			}
			if a.Type.IsText() && b.Type.IsText() && a.Binary == b.Binary && a.Collation == b.Collation {
				continue
			}
			if a.Type != b.Type || a.Unsigned != b.Unsigned || a.Type == store.DecimalType && (a.Length != b.Length || a.Scale != b.Scale) || a.Type.IsText() {
				return mysql.NewError(3780, "Referencing column '"+a.Name+"' and referenced column '"+b.Name+"' in foreign key constraint '"+k.Name+"' are incompatible.")
			}
		}
		if _, found := p.Leading(cols); !found {
			return mysql.NewError(1822, "Failed to add the foreign key constraint. Missing index for constraint '"+k.Name+"' in the referenced table '"+k.Table+"'")
		}
	}
	return nil
}

// checkOrphans fails if rows of a table have no counterpart for a new foreign
// key.
func (s *Session) checkOrphans(schema, name string, t *store.Table, k *store.ForeignKey) error {
	var on, null []string
	for i, c := range k.Columns {
		own := quoteName(t.Columns[c].Name)
		on = append(on, "p."+quoteName(k.Parent[i])+" = c."+own)
		null = append(null, "c."+own+" IS NOT NULL")
	}
	query := "SELECT EXISTS (SELECT 1 FROM " + quoteName(schema) + "." + quoteName(name) + " c WHERE " + strings.Join(null, " AND ") +
		" AND NOT EXISTS (SELECT 1 FROM " + quoteName(k.Schema) + "." + quoteName(k.Table) + " p WHERE " + strings.Join(on, " AND ") + "))"
	st, err := s.parseWithin(nil, query)
	if err != nil {
		return err
	}
	bad := false
	if err := s.computeWith(st, nil, func(v []store.Value) { bad = v[0].N != 0 }); err != nil {
		return err
	}
	if bad {
		return violated(mysql.ER_NO_REFERENCED_ROW_2, "add or update a child", t, k)
	}
	return nil
}

// referenced returns an error if tables that others refer to are about to go.
func (s *Session) referenced(names [][2]string) error {
	if !s.isOn("foreign_key_checks") {
		return nil
	}
	c, err := s.catalog()
	if err != nil {
		return err
	}
	for _, n := range names {
		for _, kid := range c.Children(n[0], n[1]) {
			if !slices.Contains(names, [2]string{kid.Table.Schema, kid.Table.Name}) {
				return mysql.NewError(3730, "Cannot drop table '"+n[1]+"' referenced by a foreign key constraint '"+kid.Key.Name+"' on table '"+kid.Table.Name+"'.")
			}
		}
	}
	return nil
}

// usedBy returns the foreign key of the table or of another one that needs c.
func (a *alteration) usedBy(c *store.Column) (own *foreignDesign, kid *store.Child) {
	for _, k := range a.foreign {
		if slices.Contains(k.columns, c) {
			own = k
		}
	}
	if a.catalog != nil {
		for _, k := range a.catalog.Children(a.old.Schema, a.old.Name) {
			if slices.ContainsFunc(k.Key.Parent, func(n string) bool { return strings.EqualFold(n, c.Name) }) {
				kid = &k
			}
		}
	}
	return own, kid
}

// needed returns an error if a foreign key needs the index ix.
func (a *alteration) needed(ix *indexDesign) error {
	fail := mysql.NewError(1553, "Cannot drop index '"+ix.Name+"': needed in a foreign key constraint")
	for _, k := range a.foreign {
		if begins(ix.columns, k.columns) && !a.covered(k.columns, ix) {
			return fail
		}
	}
	if a.catalog != nil && a.session.isOn("foreign_key_checks") {
		for _, kid := range a.catalog.Children(a.old.Schema, a.old.Name) {
			var cols []*store.Column
			for _, n := range kid.Key.Parent {
				cols = append(cols, a.find(n))
			}
			if begins(ix.columns, cols) && !a.covered(cols, ix) {
				return fail
			}
		}
	}
	return nil
}

func (s *Session) referentialConstraints(c *store.Catalog, catalog string) (rows []store.Row) {
	action := "NO ACTION"
	if s.maria() {
		action = "RESTRICT"
	}
	for _, t := range tablesOf(c, "") {
		for _, k := range t.ForeignKeys {
			unique := any(nil)
			if p := c.Table(k.Schema, k.Table); p != nil {
				if ix, found := p.Leading(parentColumns(p, k.Parent)); found && ix == nil {
					unique = "PRIMARY"
				} else if found {
					unique = ix.Name
				}
			}
			rows = append(rows, listed(catalog, t.Schema, k.Name, catalog, k.Schema, unique, "NONE", cmpOr(k.OnUpdate, action), cmpOr(k.OnDelete, action), t.Name, k.Table))
		}
	}
	return rows
}

// references returns the foreign keys that a column has among its options. MySQL
// 8 ignores them.
func (s *Session) references(d *ast.ColumnDef) (keys []*ast.Constraint) {
	if s.compat == store.MySQL80 {
		return nil
	}
	for _, o := range d.Options {
		if o.Tp == ast.ColumnOptionReference {
			keys = append(keys, &ast.Constraint{Tp: ast.ConstraintForeignKey, Name: o.ConstraintName, Refer: o.Refer,
				Keys: []*ast.IndexPartSpecification{{Column: d.Name, Length: -1}}})
		}
	}
	return keys
}

// wholeReference has a foreign key without the columns it refers to use the
// primary key.
func (s *Session) wholeReference(k *ast.Constraint, d *design, schema string) error {
	if len(k.Refer.IndexPartSpecifications) > 0 || s.compat != store.MySQL97 {
		return nil
	}
	primary := d.primary
	if n := k.Refer.Table; n.Name.O != d.name || n.Schema.O != "" && n.Schema.O != schema {
		c, err := s.catalog()
		if err != nil {
			return err
		}
		t := c.Table(cmpOr(n.Schema.O, schema), n.Name.O)
		if t == nil || t.View != nil {
			return mysql.NewError(1824, "Failed to open the referenced table '"+n.Name.O+"'")
		}
		primary = s.designOf(t).primary
	}
	r := *k.Refer
	for _, c := range primary {
		r.IndexPartSpecifications = append(r.IndexPartSpecifications, &ast.IndexPartSpecification{Column: &ast.ColumnName{Name: ast.NewCIStr(c.Name)}, Length: -1})
	}
	k.Refer = &r
	return nil
}
