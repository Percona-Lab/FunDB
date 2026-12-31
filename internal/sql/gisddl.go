package sql

import (
	"errors"
	"fmt"
	"math"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/types"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/geo/srs"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about geometry in definitions: columns, SPATIAL indexes, spatial reference
// systems and what information_schema tells about them.

func shapeOf(t *types.FieldType) geo.Type { return geo.Type(t.GetGeometryType()) }

func cannotGetGeometry() error {
	return stated(erNoGeometry, "22003", "Cannot get geometry object from data you send to the GEOMETRY field")
}

// systemShown is the SRID of a column in information_schema.
func systemShown(c *store.Column) any {
	if c.SRID == nil {
		return nil
	}
	return int(*c.SRID)
}

// noGeometry tells whether there is nothing to store in c if no value is given.
func noGeometry(c *store.Column) bool {
	return c.Type == store.GeometryType && c.NotNull && c.DefaultExpr == "" && c.Generated == ""
}

func badNull(c *store.Column) error {
	if c.Type == store.GeometryType && !c.Exact {
		return stated(erNullGeometry, "23000", "Column '"+c.Name+"' cannot be null")
	}
	return mysql.NewDefaultError(mysql.ER_BAD_NULL_ERROR, c.Name)
}

func noDefault(c *store.Column) error {
	return mysql.NewDefaultError(mysql.ER_NO_DEFAULT_FOR_FIELD, c.Name)
}

// systems returns the catalog for looking up spatial reference systems.
func (s *Session) systems() *store.Catalog { return s.db.CachedCatalog() }

// setSpatialSystem is for SRID n in the definition of a column, REF_SYSTEM_ID=n in MariaDB, where
// it means nothing.
func (s *Session) setSpatialSystem(c *store.Column, id uint32) error {
	if c.Type != store.GeometryType {
		return mysql.NewError(mysql.ER_WRONG_USAGE, "Incorrect usage of SRID and non-geometry column")
	}
	c.SRID = &id
	if s.maria() {
		return nil
	}
	if _, known := systemOf(s.systems(), id); known {
		return nil
	}
	now, err := s.catalog()
	if err != nil {
		return err
	}
	if _, known := systemOf(now, id); !known {
		return noSuchSystem(id)
	}
	return nil
}

// ofGeometry makes a key of a geometry column that is not said to be one a SPATIAL key.
func (d *design) ofGeometry(k *keyDef) error {
	if k.spatial || k.fullText || !slices.ContainsFunc(k.parts, func(p keyPart) bool {
		c := d.find(p.name)
		return p.expr == nil && c != nil && c.Type == store.GeometryType && (!d.maria || p.length == 0 && !k.unique)
	}) {
		return nil
	}
	if k.unique {
		return stated(3728, "HY000", "Spatial indexes can't be primary or unique indexes.")
	}
	k.spatial, k.fullText = true, true
	return nil
}

// spatialColumn finds the column of a SPATIAL key.
func (d *design) spatialColumn(k keyDef) (*store.Column, error) {
	if len(k.parts) != 1 {
		return nil, mysql.NewDefaultError(mysql.ER_TOO_MANY_KEY_PARTS, 1)
	}
	p := k.parts[0]
	if p.expr != nil {
		return nil, stated(3760, "HY000", "Spatial functional index is not supported.")
	}
	c := d.find(p.name)
	if c == nil {
		return nil, mysql.NewDefaultError(mysql.ER_KEY_COLUMN_DOES_NOT_EXITS, p.name)
	}
	if p.desc {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_USAGE, "spatial/fulltext/hash index", "explicit index order")
	}
	if p.length > 0 && c.Type == store.GeometryType && !d.maria {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_SUB_KEY)
	}
	if err := d.checkSpatialColumn(c); err != nil {
		return nil, err
	}
	if c.SRID == nil && !c.Exact {
		d.unused = append(d.unused, c.Name)
	}
	return c, nil
}

func (d *design) checkSpatialColumn(c *store.Column) error {
	switch {
	case c.Type != store.GeometryType && d.maria:
		return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "SPATIAL INDEX")
	case c.Type != store.GeometryType:
		return stated(1687, "42000", "A SPATIAL index may only contain a geometrical type column")
	case !c.NotNull:
		return stated(1252, "42000", "All parts of a SPATIAL index must be NOT NULL")
	case c.Generated != "" && !c.Stored:
		return mysql.NewError(3106, "'Spatial index on virtual generated column' is not supported for generated columns.")
	}
	return nil
}

// spatialIndex says on which earth the coordinates of c are.
func (d *design) spatialIndex(c *store.Column) *store.SpatialIndex {
	if c.SRID != nil && !c.Exact {
		if y, known := systemOf(d.systems, *c.SRID); known {
			return store.NewSpatialIndex(y.space)
		}
	}
	return store.NewSpatialIndex(geo.Plane)
}

// noteUnused warns about SPATIAL indexes that MySQL would not use.
func (s *Session) noteUnused(columns []string) {
	for _, name := range columns {
		s.note("Warning", 3674, "The spatial index on column '"+name+"' will not be used by the query optimizer since the column does not have an SRID attribute. Consider adding an SRID attribute to the column.")
	}
}

// unbuilt tells whether ix is a FULLTEXT index from before FunDB could search.
func unbuilt(ix *store.Index) bool { return ix.Text == nil && ix.Vector == nil && ix.Spatial == nil }

// moved prepares for a new definition of a geometry column.
func (a *alteration) moved(c, def *store.Column) error {
	same := def.Type == c.Type && def.Exact == c.Exact && (def.SRID == nil) == (c.SRID == nil) && (def.SRID == nil || *def.SRID == *c.SRID)
	if same || !slices.ContainsFunc(a.fullText, func(ix *indexDesign) bool { return ix.Spatial != nil && ix.columns[0] == c }) {
		return nil
	}
	if def.Type == c.Type && !a.maria && !c.Exact {
		return stated(3644, "HY000", "The SRID specification on the column '"+c.Name+"' cannot be changed because there is a spatial index on the column. Please remove the spatial index before altering the SRID specification.")
	}
	a.rewrite = true
	return nil
}

const createSystem = "CREATE SPATIAL REFERENCE SYSTEM"

// largestReserved ends the ranges of SRIDs that MySQL reserves.
var reservedSystems = [][2]uint32{{0, 32767}, {60_000_000, 69_999_999}, {2_000_000_000, math.MaxInt32}}

func systemError(state string, code uint16, format string, args ...any) error {
	return stated(code, state, fmt.Sprintf(format, args...))
}

// spatialSystem parses the statements about spatial reference systems.
func (p *spParser) spatialSystem(t token) *custom {
	start := p.i
	replace := t.is("CREATE") && p.accept("OR", "REPLACE")
	if !t.isOne("CREATE", "DROP") || !p.accept("SPATIAL", "REFERENCE", "SYSTEM") {
		p.i = start
		return nil
	}
	create := t.is("CREATE")
	quiet := !replace && (create && p.accept("IF", "NOT", "EXISTS") || !create && p.accept("IF", "EXISTS"))
	command := createSystem
	if !create {
		command = "DROP SPATIAL REFERENCE SYSTEM"
	}
	id := p.systemNumber("SRID", command)
	y := &store.SpatialSystem{ID: id}
	var seen []string
	for create && !p.peek().is(";") && p.peek().kind != 0 {
		var name string
		switch t := p.peek(); {
		case p.accept("NAME"):
			name = "NAME"
			y.Name = p.attribute(name, 80)
		case p.accept("DEFINITION"):
			name = "DEFINITION"
			y.Definition = p.attribute(name, 4096)
		case p.accept("DESCRIPTION"):
			name = "DESCRIPTION"
			text := p.attribute(name, 2048)
			y.Description = &text
		case p.accept("ORGANIZATION"):
			name = "ORGANIZATION"
			text := p.attribute(name, 256)
			y.Organization = &text
			p.expect("IDENTIFIED", "BY")
			y.OrganizationID = p.systemNumber("IDENTIFIED BY", command)
		default:
			_ = t
			p.syntax()
		}
		if slices.Contains(seen, name) {
			p.fail(systemError("SR006", 3709, "Multiple definitions of attribute %s.", name))
		}
		seen = append(seen, name)
	}
	if create {
		for _, name := range []string{"NAME", "DEFINITION"} {
			if !slices.Contains(seen, name) {
				p.fail(systemError("SR006", 3708, "Missing mandatory attribute %s.", name))
			}
		}
	}
	p.end()
	c := customStatement(func(s *Session, _ bool) (*mysql.Result, error) {
		if err := s.changeSystem(y, command, create, replace, quiet); err != nil {
			return nil, toMySQL(err)
		}
		return ok(0, 0), nil
	})
	c.ddl = true
	return c
}

// systemNumber reads an SRID.
func (p *spParser) systemNumber(what, command string) uint32 {
	n, err := strconv.ParseUint(p.peek().text, 10, 64)
	if errors.Is(err, strconv.ErrSyntax) {
		p.syntax()
	}
	p.next()
	if err != nil || n > math.MaxUint32 {
		p.fail(stated(erOutOfRange, "22003", what+" value is out of range in '"+command+"'"))
	}
	return uint32(n)
}

// attribute reads one of the texts that describe a system.
func (p *spParser) attribute(name string, limit int) string {
	text := p.quoted()
	if name == "NAME" || name == "ORGANIZATION" {
		if text == "" || strings.TrimSpace(text) != text {
			code := uint16(3710)
			if name == "ORGANIZATION" {
				code = 3711
			}
			if code == 3710 {
				p.fail(systemError("SR006", code, "The spatial reference system name can't be an empty string or start or end with whitespace."))
			}
			p.fail(systemError("SR006", code, "The organization name can't be an empty string or start or end with whitespace."))
		}
	}
	if strings.ContainsFunc(text, func(r rune) bool { return r < 0x20 || r == 0x7f }) {
		p.fail(systemError("SR006", 3717, "Invalid character in attribute %s.", name))
	}
	if utf8.RuneCountInString(text) > limit {
		p.fail(systemError("SR006", 3718, "Attribute %s is too long. The maximum length is %d characters.", name, limit))
	}
	return text
}

// changeSystem creates, replaces or drops a spatial reference system.
func (s *Session) changeSystem(y *store.SpatialSystem, command string, create, replace, quiet bool) error {
	a, err := s.rights()
	if err != nil {
		return err
	}
	const privilege = "CREATE_SPATIAL_REFERENCE_SYSTEM"
	if a.needGlobal("", store.Super, privilege) != nil {
		if replace {
			command = "CREATE OR REPLACE SPATIAL REFERENCE SYSTEM"
		}
		return mysql.NewError(6427, "You need the SUPER or "+privilege+" privilege for command '"+command+"'")
	}
	if y.ID == 0 {
		return systemError("SR000", 3714, "SRID 0 is not modifiable.")
	}
	var def *srs.System
	if create {
		if def, err = definedSystem(y); err != nil {
			return err
		}
	}
	now, err := s.catalog()
	if err != nil {
		return err
	}
	exists := now.HasSystem(y.ID)
	reserved := func() {
		for _, r := range reservedSystems {
			if y.ID >= r[0] && y.ID <= r[1] {
				s.note("Warning", 3715, fmt.Sprintf("The SRID range [%d, %d] has been reserved for system use. SRSs in this range may be added, modified or removed without warning during upgrade.", r[0], r[1]))
			}
		}
	}
	if !create {
		if !exists && quiet {
			s.note("Warning", 3519, fmt.Sprintf("There's no spatial reference system with SRID %d.", y.ID))
			return nil
		}
		err = s.db.DropSystem(y.ID)
	} else {
		if exists && quiet {
			s.note("Warning", 3713, fmt.Sprintf("There is already a spatial reference system with SRID %d.", y.ID))
			return nil
		}
		err = s.db.PutSystem(y, replace, func(c *store.Catalog) bool {
			old, known := systemOf(c, y.ID)
			return known && old.Equivalent(def)
		}, func(c *store.Catalog) error { return uniqueSystem(c, y) })
	}
	switch {
	case err == nil:
		reserved()
	case errors.Is(err, store.ErrSystemExists):
		return systemError("SR004", 3712, "There is already a spatial reference system with SRID %d.", y.ID)
	case errors.Is(err, store.ErrNoSystem):
		return noSuchSystem(y.ID)
	case errors.Is(err, store.ErrSystemUsed):
		return systemError("SR005", 3716, "Can't modify SRID %d. There is at least one column depending on it.", y.ID)
	}
	return err
}

// systemText is the statement that defines or drops a system.
func systemText(y *store.SpatialSystem) string {
	if y.Dropped {
		return fmt.Sprintf("DROP SPATIAL REFERENCE SYSTEM IF EXISTS %d", y.ID)
	}
	text := fmt.Sprintf("CREATE OR REPLACE SPATIAL REFERENCE SYSTEM %d NAME %s DEFINITION %s", y.ID, quoteText(y.Name), quoteText(y.Definition))
	if y.Organization != nil {
		text += fmt.Sprintf(" ORGANIZATION %s IDENTIFIED BY %d", quoteText(*y.Organization), y.OrganizationID)
	}
	if y.Description != nil {
		text += " DESCRIPTION " + quoteText(*y.Description)
	}
	return text
}

// uniqueSystem checks that no other system has the name or the organization's number of y.
func uniqueSystem(c *store.Catalog, y *store.SpatialSystem) error {
	var err error
	eachSystem(c, func(o *srs.Entry) bool {
		if o.ID == y.ID {
			return true
		}
		if strings.EqualFold(o.Name, y.Name) {
			err = mysql.NewError(mysql.ER_DUP_ENTRY, "Duplicate entry '1-"+y.Name+"' for key 'st_spatial_reference_systems.SRS_NAME'")
		} else if y.Organization != nil && strings.EqualFold(o.Organization, *y.Organization) && o.OrganizationID == y.OrganizationID {
			err = mysql.NewError(mysql.ER_DUP_ENTRY, fmt.Sprintf("Duplicate entry '1-%s-%d' for key 'st_spatial_reference_systems.ORGANIZATION_AND_ID'", *y.Organization, y.OrganizationID))
		}
		return err == nil
	})
	return err
}

// eachSystem calls f with all systems until it returns false.
func eachSystem(c *store.Catalog, f func(*srs.Entry) bool) {
	more := true
	srs.All(func(e *srs.Entry) bool {
		if c.Systems[e.ID] == nil {
			more = f(e)
		}
		return more
	})
	ids := make([]uint32, 0, len(c.Systems))
	for id := range c.Systems {
		ids = append(ids, id)
	}
	slices.Sort(ids)
	for _, id := range ids {
		y := c.Systems[id]
		if !more || y.Dropped {
			continue
		}
		e := &srs.Entry{ID: y.ID, Name: y.Name, OrganizationID: y.OrganizationID, Definition: y.Definition}
		if y.Organization != nil {
			e.Organization = *y.Organization
		}
		if y.Description != nil {
			e.Description = *y.Description
		}
		more = f(e)
	}
}

// definedSystem reads the definition of a system that a user has made.
func definedSystem(y *store.SpatialSystem) (*srs.System, error) {
	def, err := srs.Parse(y.ID, y.Definition)
	var bad *srs.Error
	if errors.As(err, &bad) {
		return nil, stated(uint16(bad.Number), bad.State, bad.Text)
	}
	if err != nil {
		return nil, err
	}
	def.Name = y.Name
	return def, nil
}

// spatialInformation returns the tables of information_schema about geometry, or nil.
func (s *scope) spatialInformation(name string, c *store.Catalog) *listing {
	maria := s.session.maria()
	columns := func(f func(t *store.Table, col *store.Column)) {
		for _, t := range s.session.tablesShown(c) {
			for _, col := range t.Columns {
				if col.Type == store.GeometryType && !col.Hidden {
					f(t, col)
				}
			}
		}
	}
	srid := func(col *store.Column) any {
		if col.SRID == nil {
			return nil
		}
		return int64(*col.SRID)
	}
	var rows []store.Row
	switch {
	case name == "ST_GEOMETRY_COLUMNS" && !maria:
		columns(func(t *store.Table, col *store.Column) {
			var system any
			if col.SRID != nil {
				if y, known := systemOf(c, *col.SRID); known {
					system = y.Name
				}
			}
			rows = append(rows, listed("def", t.Schema, t.Name, col.Name, system, srid(col), geometryName(col, false)))
		})
		return fixed("TABLE_CATALOG TABLE_SCHEMA TABLE_NAME COLUMN_NAME SRS_NAME SRS_ID# GEOMETRY_TYPE_NAME", rows)
	case name == "ST_SPATIAL_REFERENCE_SYSTEMS" && !maria:
		l := fixed("SRS_NAME SRS_ID# ORGANIZATION ORGANIZATION_COORDSYS_ID# DEFINITION DESCRIPTION", nil)
		l.rows = func(*execution, []bool) (rows []store.Row, err error) {
			eachSystem(c, func(e *srs.Entry) bool {
				var organization, number, description any
				if e.Organization != "" {
					organization, number = e.Organization, int64(e.OrganizationID)
				}
				if y := c.Systems[e.ID]; e.Description != "" || y != nil && y.Description != nil {
					description = e.Description
				}
				rows = append(rows, listed(e.Name, int64(e.ID), organization, number, e.Definition, description))
				return true
			})
			return rows, nil
		}
		return l
	case name == "ST_UNITS_OF_MEASURE" && !maria:
		for _, u := range srs.Units() {
			rows = append(rows, store.Row{store.StringValue(u.Name), store.StringValue("LINEAR"), store.FloatValue(u.Metres), store.StringValue("")})
		}
		l := fixed("UNIT_NAME UNIT_TYPE CONVERSION_FACTOR# DESCRIPTION", rows)
		l.cols[2].typ = typ{kind: store.Float}
		return l
	case name == "GEOMETRY_COLUMNS" && maria:
		columns(func(t *store.Table, col *store.Column) {
			id := int64(0)
			if col.SRID != nil {
				id = int64(*col.SRID)
			}
			rows = append(rows, listed("def", t.Schema, t.Name, "", "def", t.Schema, t.Name, col.Name, 1, int64(col.Shape), 2, 0, id))
		})
		return fixed("F_TABLE_CATALOG F_TABLE_SCHEMA F_TABLE_NAME F_GEOMETRY_COLUMN G_TABLE_CATALOG G_TABLE_SCHEMA G_TABLE_NAME G_GEOMETRY_COLUMN "+
			"STORAGE_TYPE# GEOMETRY_TYPE# COORD_DIMENSION# MAX_PPR# SRID#", rows)
	case name == "SPATIAL_REF_SYS" && maria:
		return fixed("SRID# AUTH_NAME AUTH_SRID# SRTEXT", []store.Row{listed(-1, "Not defined", -1, `LOCAL_CS["Spatial reference wasn't specified",LOCAL_DATUM["Unknown",0],UNIT["m",1.0],AXIS["x",EAST],AXIS["y",NORTH]]`),
			listed(0, "EPSG", 404000, `LOCAL_CS["Wildcard 2D cartesian plane in metric unit",LOCAL_DATUM["Unknown",0],UNIT["m",1.0],AXIS["x",EAST],AXIS["y",NORTH],AUTHORITY["EPSG","404000"]]`)})
	}
	return nil
}
