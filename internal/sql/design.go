package sql

import (
	"cmp"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// design is a table definition being put together. Keys refer to columns rather
// than to positions, so that columns can move.
type design struct {
	columns    []*store.Column
	primary    []*store.Column
	indexes    []*indexDesign
	fullText   []*indexDesign
	nextColumn int
	nextIndex  int64
	name       string // of the table
	maria      bool   // names are made up as MariaDB does
	collation  store.Collation
	comment    string
	systems    *store.Catalog // has the spatial reference systems
	unused     []string       // columns with SPATIAL indexes that MySQL would not use
	checks     []*store.Check
	unnamed    []*store.Check // those whose name was made up
	foreign    []*foreignDesign
	triggers   []*store.Trigger
	// partitioning is shared with the table: whoever changes it takes a copy.
	partitioning *store.Partitioning
	versioning   *store.Versioning
	versioned    []string  // columns that say WITH SYSTEM VERSIONING
	now          time.Time // of the statement
	period       *periodDesign
	keyPeriod    bool // the primary key ends with it
	bare         bool // new indexes do not hold the texts of their keys
	anew         bool // the entries of all indexes are going to be written
}

type indexDesign struct {
	store.Index
	columns  []*store.Column
	includes []*store.Column // of INCLUDE
	holds    []*store.Column // what its entries hold now
	fresh    bool            // it has none yet
}

// keyPart is a column of a key as it is written in a statement.
type keyPart struct {
	name   string
	length int          // of the prefix in characters, or 0
	expr   ast.ExprNode // instead of a name
	desc   bool
}

// keyDef is a key as it is written in a statement.
type keyDef struct {
	name      string
	unique    bool
	parts     []keyPart
	fullText  bool
	parser    string // of a fullText key
	allWords  bool   // it has stopwords too
	vector    bool   // it is a VECTOR key, which the parser takes for a fullText one
	cosine    bool
	spatial   bool // it is a SPATIAL key; fullText is set too
	comment   string
	invisible bool
	includes  []string
	bare      bool // INCLUDE NONE
}

func (k *keyDef) options(o *ast.IndexOption) {
	if o != nil {
		if k.parser = o.ParserName.O; o.FullTextParser != nil {
			k.parser = cmp.Or(k.parser, o.FullTextParser.ParserName.O, o.FullTextParser.ParserType.SQLName())
		}
		if distance, isVector := strings.CutPrefix(k.parser, vectorMark); isVector {
			k.vector, k.cosine, k.parser = true, distance == "cosine", distance
		}
		k.comment, k.invisible = o.Comment, o.Visibility == ast.IndexVisibilityInvisible
		k.include(o.SecondaryEngineAttr)
	}
}

// hiddenKey is the generated primary key of a table declared without one.
const hiddenKey = "(row id)"

// maxKeyBytes is MySQL's limit for the size of an index entry.
const maxKeyBytes = 3072

func (s *Session) designOf(t *store.Table) *design {
	d := &design{maria: s.maria(), systems: s.systems(), nextColumn: t.NextColumnID, nextIndex: t.NextIndexID, name: t.Name, collation: t.Collation, comment: t.Comment, triggers: t.Triggers, partitioning: t.Partitioning, now: s.now().UTC(), bare: !s.isOn(indexTexts)}
	if t.Versioning != nil {
		own := *t.Versioning
		d.versioning = &own
	}
	for _, c := range t.Checks {
		own := *c
		d.checks = append(d.checks, &own)
	}
	for _, c := range t.Columns {
		own := *c
		d.columns = append(d.columns, &own)
		d.nextColumn = max(d.nextColumn, c.ID+1)
	}
	d.keyPeriod = t.KeyPeriod
	if p := t.Period; p != nil {
		d.period = &periodDesign{name: p.Name, start: d.columns[p.Start], end: d.columns[p.End]}
		if i := slices.IndexFunc(d.checks, func(k *store.Check) bool { return k.Period }); i >= 0 {
			d.period.check = d.checks[i]
		}
	}
	at := func(positions []int) (out []*store.Column) {
		for _, i := range positions {
			out = append(out, d.columns[i])
		}
		return out
	}
	d.primary = at(t.PrimaryKey)
	for _, ix := range t.Indexes {
		d.indexes = append(d.indexes, &indexDesign{Index: *ix, columns: at(ix.Columns), includes: at(ix.Include), holds: at(ix.Holds)})
	}
	for _, k := range t.ForeignKeys {
		d.foreign = append(d.foreign, &foreignDesign{ForeignKey: *k, columns: at(k.Columns)})
	}
	for _, ix := range t.FullText {
		d.fullText = append(d.fullText, &indexDesign{Index: *ix, columns: at(ix.Columns)})
	}
	return d
}

func (d *design) find(name string) *store.Column {
	for _, c := range d.columns {
		if !c.Hidden && strings.EqualFold(c.Name, name) {
			return c
		}
	}
	return nil
}

func (d *design) index(name string) *indexDesign {
	for _, list := range [][]*indexDesign{d.indexes, d.fullText} {
		for _, ix := range list {
			if strings.EqualFold(ix.Name, name) {
				return ix
			}
		}
	}
	return nil
}

// place puts c where pos says, at the end by default.
func (d *design) place(c *store.Column, pos *ast.ColumnPosition) error {
	at := len(d.columns)
	if pos != nil {
		switch pos.Tp {
		case ast.ColumnPositionFirst:
			at = 0
		case ast.ColumnPositionAfter:
			i := slices.Index(d.columns, d.find(pos.RelativeColumn.Name.O))
			if i < 0 {
				return mysql.NewDefaultError(mysql.ER_BAD_FIELD_ERROR, pos.RelativeColumn.Name.O, "table definition")
			}
			at = i + 1
		}
	}
	d.columns = slices.Insert(d.columns, at, c)
	return nil
}

func (d *design) add(c *store.Column, pos *ast.ColumnPosition) error {
	if d.find(c.Name) != nil {
		return mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, c.Name)
	}
	d.nextColumn = max(d.nextColumn, 1)
	c.ID = d.nextColumn
	d.nextColumn++
	return d.place(c, pos)
}

func (d *design) setPrimary(parts []keyPart) (err error) {
	if d.primary != nil || d.index("PRIMARY") != nil {
		return mysql.NewDefaultError(mysql.ER_MULTIPLE_PRI_KEY)
	}
	if slices.ContainsFunc(parts, func(p keyPart) bool { return p.expr != nil }) {
		return mysql.NewError(3756, "The primary key cannot be a functional index")
	}
	if parts, d.keyPeriod, err = d.periodParts(d.withoutRowEnd(parts), "PRIMARY"); err != nil {
		return err
	}
	if err := d.ofGeometry(&keyDef{parts: parts, unique: true}); err != nil {
		return err
	}
	cols, prefixes, err := d.keyColumns(parts, "")
	if err != nil {
		return err
	}
	for _, c := range cols {
		c.NotNull = true
	}
	if prefixes != nil { // rows are found by a hidden key, as the prefixes do not tell all of it
		ix := &indexDesign{Index: store.Index{ID: max(d.nextIndex, 1), Name: "PRIMARY", Unique: true, Prefixes: prefixes, State: store.IndexPublic, Bare: d.bare}, columns: cols, fresh: true}
		d.nextIndex = ix.ID + 1
		d.indexes = slices.Insert(d.indexes, 0, ix)
		return nil
	}
	d.primary = cols
	return nil
}

// hide gives a table without a primary key a generated one: rows are found by
// primary key.
const generatedKey = "my_row_id"

// identifies tells if a key can do as the primary one.
func (d *design) identifies(k keyDef) bool {
	return k.unique && !slices.ContainsFunc(k.parts, func(p keyPart) bool {
		c := d.find(p.name)
		return c == nil || !c.NotNull
	})
}

// generateKey adds the primary key of sql_generate_invisible_primary_key.
func (d *design) generateKey() error {
	if d.find(generatedKey) != nil {
		return mysql.NewError(4108, "Failed to generate invisible primary key. Column '"+generatedKey+"' already exists.")
	}
	if slices.ContainsFunc(d.columns, func(c *store.Column) bool { return c.AutoInc }) {
		return mysql.NewError(4109, "Failed to generate invisible primary key. Auto-increment column already exists.")
	}
	c := &store.Column{Name: generatedKey, Type: store.BigInt, Unsigned: true, NotNull: true, AutoInc: true, Invisible: true}
	if err := d.add(c, &ast.ColumnPosition{Tp: ast.ColumnPositionFirst}); err != nil {
		return err
	}
	d.primary = []*store.Column{c}
	return nil
}

// isGenerated tells if c is a column that generateKey added.
func (d *design) isGenerated(c *store.Column) bool {
	return len(d.primary) == 1 && d.primary[0] == c && c.Name == generatedKey && c.Invisible && c.AutoInc
}

// isGeneratedKey tells if the primary key of t is the column of generateKey.
func isGeneratedKey(t *store.Table) bool {
	if len(t.PrimaryKey) != 1 {
		return false
	}
	c := t.Columns[t.PrimaryKey[0]]
	return c.Name == generatedKey && c.Invisible && c.AutoInc
}

// withoutGenerated returns t as if the column of generateKey was a hidden key.
func withoutGenerated(t *store.Table) *store.Table {
	if !isGeneratedKey(t) {
		return t
	}
	out, hidden := *t, *t.Columns[t.PrimaryKey[0]]
	hidden.Hidden = true
	out.Columns = slices.Clone(t.Columns)
	out.Columns[t.PrimaryKey[0]] = &hidden
	return &out
}

func (d *design) hide() error {
	c := &store.Column{Name: hiddenKey, Type: store.BigInt, Unsigned: true, NotNull: true, AutoInc: true, Hidden: true}
	if err := d.add(c, nil); err != nil {
		return err
	}
	d.primary = []*store.Column{c}
	return nil
}

// addIndex appends the index k, giving it a name if it has none.
func (d *design) addIndex(k keyDef) error {
	var cols []*store.Column
	var prefixes []int
	var err error
	if err := d.ofGeometry(&k); err != nil {
		return err
	}
	if d.maria && !k.unique && !k.spatial && !k.fullText {
		k.parts = slices.Clone(k.parts)
		for i, p := range k.parts {
			if c := d.find(p.name); p.expr == nil && p.length == 0 && c != nil && c.Type == store.GeometryType {
				k.parts[i].length = maxKeyBytes
			}
		}
	}
	ofPeriod := false
	if k.unique {
		if k.parts, ofPeriod, err = d.periodParts(d.withoutRowEnd(k.parts), k.name); err != nil {
			return err
		}
	} else if slices.ContainsFunc(k.parts, func(p keyPart) bool { return strings.HasPrefix(p.name, versionMark) }) {
		return syntaxError("WITHOUT OVERLAPS")
	}
	if k.spatial {
		c, err := d.spatialColumn(k)
		if err != nil {
			return err
		}
		cols = []*store.Column{c}
	} else if k.vector {
		c, err := d.vectorColumn(k)
		if err != nil {
			return err
		}
		cols = []*store.Column{c}
	} else if k.fullText {
		for _, p := range k.parts {
			c := d.find(p.name)
			if c == nil {
				return mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, p.name)
			}
			if !c.Type.IsText() || c.Binary {
				return mysql.NewDefaultError(mysql.ER_BAD_FT_COLUMN, p.name)
			}
			if len(cols) > 0 && c.Collation != cols[0].Collation {
				return mysql.NewDefaultError(mysql.ER_BAD_FT_COLUMN, p.name)
			}
			cols = append(cols, c)
		}
	} else if cols, prefixes, err = d.keyColumns(k.parts, k.name); err != nil {
		return err
	}
	if slices.ContainsFunc(k.parts, func(p keyPart) bool { return p.expr != nil }) && k.name == "" {
		for n := 1; k.name == "" || d.index(k.name) != nil; n++ {
			if k.name = "functional_index"; n > 1 {
				k.name = fmt.Sprintf("functional_index_%d", n)
			}
		}
	}
	includes, err := d.included(k)
	if err != nil {
		return err
	}
	name := k.name
	for n := 1; name == ""; n++ { // named after the first column, then _2, _3, ...
		name = cols[0].Name
		if n > 1 {
			name = fmt.Sprintf("%s_%d", name, n)
		}
		if d.index(name) != nil || strings.EqualFold(name, "PRIMARY") {
			name = ""
		}
	}
	if strings.EqualFold(name, "PRIMARY") {
		return mysql.NewDefaultError(mysql.ER_WRONG_NAME_FOR_INDEX, name)
	}
	if d.index(name) != nil {
		return mysql.NewDefaultError(mysql.ER_DUP_KEYNAME, name)
	}
	d.nextIndex = max(d.nextIndex, 1)
	ix := store.Index{ID: d.nextIndex, Name: name, Unique: k.unique, Prefixes: prefixes, State: store.IndexPublic, Comment: k.comment, Invisible: k.invisible, Period: ofPeriod}
	if slices.ContainsFunc(k.parts, func(p keyPart) bool { return p.desc }) {
		for _, p := range k.parts {
			ix.Desc = append(ix.Desc, p.desc)
		}
	}
	d.nextIndex++
	if k.spatial {
		ix.Spatial = d.spatialIndex(cols[0])
		d.fullText = append(d.fullText, &indexDesign{Index: ix, columns: cols})
	} else if k.vector {
		ix.Vector = &store.VectorIndex{Cosine: k.cosine}
		d.fullText = append(d.fullText, &indexDesign{Index: ix, columns: cols})
	} else if k.fullText {
		ix.Text = &store.TextIndex{Ngram: strings.EqualFold(k.parser, "ngram"), AllWords: k.allWords}
		if k.parser != "" && !ix.Text.Ngram {
			return mysql.NewError(1128, "Function '"+k.parser+"' is not defined")
		}
		d.fullText = append(d.fullText, &indexDesign{Index: ix, columns: cols})
	} else {
		ix.Bare = k.bare || d.bare
		d.indexes = append(d.indexes, &indexDesign{Index: ix, columns: cols, includes: includes, fresh: true})
	}
	return nil
}

// vectorColumn finds the column of a VECTOR key.
func (d *design) vectorColumn(k keyDef) (*store.Column, error) {
	if len(k.parts) != 1 || k.parts[0].expr != nil {
		return nil, mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to VECTOR INDEX: it is for one column")
	}
	c := d.find(k.parts[0].name)
	if c == nil {
		return nil, mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, k.parts[0].name)
	}
	return c, checkVectorColumn(c)
}

func checkVectorColumn(c *store.Column) error {
	switch {
	case c.Type != store.VectorType || c.Length == 0:
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to VECTOR INDEX: column '"+c.Name+"' is not a VECTOR")
	case !c.NotNull:
		return mysql.NewError(1252, "All parts of a VECTOR index must be NOT NULL")
	case c.Generated != "" && !c.Stored:
		return mysql.NewError(mysql.ER_WRONG_ARGUMENTS, "Incorrect arguments to VECTOR INDEX: column '"+c.Name+"' is a virtual one")
	}
	return nil
}

// keyColumns resolves the columns of a key. prefixes is nil if all are complete.
func (d *design) keyColumns(parts []keyPart, index string) (cols []*store.Column, prefixes []int, err error) {
	prefixes = make([]int, len(parts))
	cut := false
	for i, p := range parts {
		c := d.find(p.name)
		if p.expr != nil {
			if c, err = d.functional(p.expr, index); err != nil {
				return nil, nil, err
			}
		}
		if c == nil || c.Implicit {
			return nil, nil, mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, p.name)
		}
		if slices.Contains(cols, c) {
			return nil, nil, mysql.NewDefaultError(mysql.ER_DUP_FIELDNAME, p.name)
		}
		if c.Type == store.GeometryType && d.maria && (p.length > 0 || c.Shape == geo.PointType) {
			// MariaDB has ordinary keys for the first bytes of geometries.
			if prefixes[i], cut = min(cmp.Or(p.length, pointBytes), maxKeyBytes), true; c.Shape == geo.PointType {
				prefixes[i] = min(prefixes[i], pointBytes)
			}
		} else if p.length > 0 {
			if !c.Type.IsText() || c.Type != store.Text && p.length > c.Length {
				return nil, nil, mysql.NewDefaultError(mysql.ER_WRONG_SUB_KEY)
			}
			if c.Type == store.Text || p.length < c.Length {
				prefixes[i], cut = p.length, true
			}
		}
		cols = append(cols, c)
	}
	if !cut {
		prefixes = nil
	}
	return cols, prefixes, checkKey(cols, prefixes)
}

// pointBytes is how many bytes a point takes.
const pointBytes = 25

func checkKey(cols []*store.Column, prefixes []int) error {
	size := 0
	for i, c := range cols {
		switch {
		case c.Compression != nil:
			return compressedKey(c)
		case prefixes != nil && prefixes[i] > 0:
			size += prefixes[i] * charSize(c)
		case c.Type == store.VectorType && c.Exact:
			size += 4 * c.Length
		case c.Type == store.VectorType:
			return mysql.NewError(6134, "Non-scalar (e.g., vector) column '"+c.Name+"' cannot be used as key.")
		case c.Type == store.JSONType:
			return mysql.NewError(3152, "JSON column '"+c.Name+"' supports indexing only via generated columns on a specified JSON path.")
		case c.Type == store.Text, c.Type == store.GeometryType:
			return mysql.NewDefaultError(mysql.ER_BLOB_KEY_WITHOUT_LENGTH, c.Name)
		case c.Type.IsText() && c.Length == 0:
			return mysql.NewError(1167, "The used storage engine can't index column '"+c.Name+"'")
		case c.Type.IsText():
			size += c.Length * charSize(c)
		default:
			size += 8
		}
	}
	if size > maxKeyBytes {
		return mysql.NewDefaultError(mysql.ER_TOO_LONG_KEY, maxKeyBytes)
	}
	return nil
}

func charSize(c *store.Column) int {
	if c.Binary || c.Type == store.GeometryType {
		return 1
	}
	return 4
}

// table returns the finished definition.
func (d *design) table() (*store.Table, error) {
	t := &store.Table{Collation: d.collation, Comment: d.comment, Checks: d.checks, Triggers: d.triggers, Columns: d.columns, NextColumnID: d.nextColumn, NextIndexID: max(d.nextIndex, 1), Partitioning: d.partitioning}
	at := func(cols []*store.Column) (out []int) {
		for _, c := range cols {
			out = append(out, slices.Index(d.columns, c))
		}
		return out
	}
	if v := d.versioning; v != nil && v.ID == 0 {
		t.AddVersioning(v.Implicit)
		d.nextIndex, *v = t.NextIndexID, *t.Versioning
	} else if v != nil {
		t.Versioning = v
	}
	if !slices.ContainsFunc(d.columns, func(c *store.Column) bool { return !c.Hidden && !c.Invisible }) {
		return nil, mysql.NewError(4028, "A table must have at least one visible column.")
	}
	if err := checkKey(d.primary, nil); err != nil {
		return nil, err
	}
	t.PrimaryKey = at(d.primary)
	for _, ix := range d.indexes {
		if err := checkKey(ix.columns, ix.Prefixes); err != nil {
			return nil, err
		}
		if err := checkIncluded(ix.includes); err != nil {
			return nil, err
		}
		def := ix.Index
		def.Columns, def.Include, def.Holds = at(ix.columns), at(ix.includes), at(ix.holds)
		if ix.fresh || d.anew {
			def.Bare = def.Bare || d.bare && len(ix.holds) == 0 // from before there was a choice
			t.LayOut(&def)
		}
		t.Indexes = append(t.Indexes, &def)
	}
	t.SortIndexes()
	for _, k := range d.foreign {
		def := k.ForeignKey
		def.Columns = at(k.columns)
		t.ForeignKeys = append(t.ForeignKeys, &def)
	}
	for _, ix := range d.fullText {
		if ix.Spatial != nil {
			if err := d.checkSpatialColumn(ix.columns[0]); err != nil {
				return nil, err
			}
			ix.Spatial = d.spatialIndex(ix.columns[0])
		}
		if ix.Vector != nil {
			if err := checkVectorColumn(ix.columns[0]); err != nil {
				return nil, err
			}
		}
		for _, c := range ix.columns {
			if c.Compression != nil {
				return nil, compressedKey(c)
			}
		}
		def := ix.Index
		def.Columns = at(ix.columns)
		t.FullText = append(t.FullText, &def)
	}
	if p := d.period; p != nil {
		t.Period = &store.Period{Name: p.name, Start: slices.Index(d.columns, p.start), End: slices.Index(d.columns, p.end)}
		t.KeyPeriod = d.keyPeriod
	}
	auto := (*store.Column)(nil)
	for _, c := range d.columns {
		if !c.AutoInc || c.Hidden {
			continue
		}
		if c.Type == store.VectorType || c.Type == store.GeometryType {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_FIELD_SPEC, c.Name)
		}
		if auto != nil || !c.Type.IsInteger() && !c.Type.IsFloat() || c.Default != nil {
			return nil, mysql.NewDefaultError(mysql.ER_WRONG_AUTO_KEY)
		}
		auto = c
	}
	if auto != nil && auto.Type.IsFloat() {
		return nil, unsupported("AUTO_INCREMENT for a FLOAT or DOUBLE column")
	}
	if auto != nil && d.primary[0] != auto &&
		!slices.ContainsFunc(d.indexes, func(ix *indexDesign) bool { return ix.columns[0] == auto }) {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_AUTO_KEY)
	}
	if d.partitioning != nil {
		if err := d.checkPartitioning(t); err != nil {
			return nil, err
		}
	}
	return t, d.checkReferences()
}
