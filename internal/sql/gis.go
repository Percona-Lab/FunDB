package sql

import (
	"errors"
	"fmt"
	"math"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/opcode"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/geo/srs"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file is about geometry values and how the spatial functions are called; the
// functions themselves are in gisfunc.go. A value is a byte string in the form in which
// MySQL stores it. Only the static type of an expression tells that it is a geometry.

const (
	erBadArguments   = mysql.ER_WRONG_ARGUMENTS
	erOutOfRange     = 1690
	erNoGeometry     = 1416 // for a column
	erIllegalValue   = 1367
	erWrongForType   = 1411
	erSRIDMix        = 3033
	erGeometryTypes  = 3034 // MariaDB
	erInvalidData    = 3037
	erOutsideRange   = 3048 // MariaDB
	erArgumentType   = 3064
	erUnexpectedType = 3516
	erNoSystem       = 3548
	erLongitude      = 3616
	erLatitude       = 3617
	erNotGeographic  = 3618
	erSRIDOfColumn   = 3643
	erNullGeometry   = 3673
	erTooManyPoints  = 3134
	erNotCartesian   = 3704
	erNotProjected   = 3705
	erOnlyGeographic = 3726
	erLargePolygon   = 3727
	erParamLongitude = 3731
	erParamLatitude  = 3732
	erNoUnit         = 3882
	erUnknownUnit    = 3902
)

// longBytes is the length of a type without a limit.
const longBytes = math.MaxUint32

func geometryOf(shape geo.Type) typ {
	return typ{kind: store.Bytes, width: store.GeometryType, shape: shape, length: longBytes}
}

func (t typ) isGeometry() bool { return t.width == store.GeometryType && t.kind == store.Bytes }

// shapeNames are what MySQL calls the types in messages.
var shapeNames = [...]string{"GEOMETRY", "POINT", "LINESTRING", "POLYGON", "MULTIPOINT", "MULTILINESTRING", "MULTIPOLYGON", "GEOMCOLLECTION"}

func shapeName(t geo.Type) string { return shapeNames[t] }

// geometryName is the type of a column.
func geometryName(c *store.Column, maria bool) string {
	if c.Shape == geo.Collection && maria {
		return "geometrycollection"
	}
	return strings.ToLower(shapeNames[c.Shape])
}

// stated is an error with an SQLSTATE that the library does not know.
func stated(code uint16, state, message string) error {
	return &mysql.MyError{Code: code, State: state, Message: message}
}

// spatialSystem is a spatial reference system with what calculates in it.
type spatialSystem struct {
	*srs.System
	space *geo.Space
	// The largest latitude and longitude.
	quarter, half float64
}

func newSystem(def *srs.System) *spatialSystem {
	y := &spatialSystem{System: def, space: geo.Plane}
	if def.Geographic {
		f := 0.0
		if def.InvF != 0 {
			f = 1 / def.InvF
		}
		y.space = geo.NewSpace(def.A, f, def.AngularUnit)
		y.quarter = math.Round(math.Pi/2/def.AngularUnit*1e9) / 1e9
		y.half = 2 * y.quarter
	}
	return y
}

// swapped tells whether the coordinates are in the other order in texts than as stored.
func (y *spatialSystem) swapped() bool { return y.Geographic && y.LatLong }

// outside finds a coordinate that is out of range.
func (y *spatialSystem) outside(g *geo.Geometry) (longitude, latitude *float64) {
	if !y.Geographic {
		return nil, nil
	}
	g.Each(func(p *geo.Point) {
		if longitude != nil || latitude != nil {
			return
		}
		if !(p.X > -y.half && p.X <= y.half) {
			longitude = &p.X
		} else if !(p.Y >= -y.quarter && p.Y <= y.quarter) {
			latitude = &p.Y
		}
	})
	return longitude, latitude
}

// noSystem is that of SRID 0. In MariaDB, it is the one of all geometries.
var noSystem = newSystem(&srs.System{Name: ""})

// builtIn has the systems of the EPSG dataset that were used.
var builtIn sync.Map // of uint32 to *spatialSystem

// systemOf returns the system with an SRID. catalog has those that users have defined.
func systemOf(catalog *store.Catalog, id uint32) (*spatialSystem, bool) {
	if id == 0 {
		return noSystem, true
	}
	if catalog != nil {
		if def := catalog.Systems[id]; def != nil {
			if def.Dropped {
				return nil, false
			}
			y := def.Known(func() any {
				if s, err := definedSystem(def); err == nil {
					return newSystem(s)
				}
				return (*spatialSystem)(nil)
			}).(*spatialSystem)
			return y, y != nil
		}
	}
	if y, ok := builtIn.Load(id); ok {
		return y.(*spatialSystem), true
	}
	def, ok := srs.Find(id)
	if !ok {
		return nil, false
	}
	y, _ := builtIn.LoadOrStore(id, newSystem(def))
	return y.(*spatialSystem), true
}

func noSuchSystem(id uint32) error {
	return stated(erNoSystem, "SR001", fmt.Sprintf("There's no spatial reference system with SRID %d.", id))
}

// geometry is an argument of a function.
type geometry struct {
	text string
	srid uint32
	sys  *spatialSystem
	geo.Geometry
	made atomic.Pointer[geo.Shape]
}

// shape returns g with what makes comparisons fast.
func (g *geometry) shape() *geo.Shape {
	sh := g.made.Load()
	if sh == nil {
		sh = g.sys.space.NewShape(g.Geometry)
		g.made.Store(sh)
	}
	return sh
}

type pointerToGeometry = atomic.Pointer[geometry]

// geoCall is one call of a spatial function.
type geoCall struct {
	name    string // in messages
	maria   bool
	catalog *store.Catalog
	args    []store.Value
	last    []pointerToGeometry // the geometries of the call before
	env     *env
	failed  error // of a conversion of an argument
}

// systemOf looks for a system, again if it could be one that has just been defined.
func (c *geoCall) systemOf(id uint32) (*spatialSystem, bool) {
	sys, ok := systemOf(c.catalog, id)
	if !ok && c.env != nil && c.env.execution != nil {
		if now, err := c.env.session.catalog(); err == nil {
			c.catalog = now
			sys, ok = systemOf(now, id)
		}
	}
	return sys, ok
}

// budget is asked before a calculation that needs so many bytes. It waits while others
// have them.
func (c *geoCall) budget(n int64) error {
	if c.env == nil || c.env.execution == nil {
		return nil
	}
	if err := c.env.check(); err != nil {
		return err
	}
	if g := c.env.session.global; g.Memory > 0 && n > g.Memory/4 {
		memoryFailures.Add(1)
		return g.noMemory()
	}
	if n < longValue {
		return nil
	}
	return c.env.pass(int(n / copies))
}

// errNothing makes the result NULL.
var errNothing = errors.New("no result")

func (c *geoCall) invalid() error {
	if c.maria {
		return errNothing
	}
	return invalidGeometry(c.name)
}

func invalidGeometry(name string) error {
	return stated(erInvalidData, "22023", "Invalid GIS data provided to function "+name+".")
}

func rawText(v store.Value) string {
	if v.K == store.Bytes || v.K == store.String {
		return v.S
	}
	return v.String()
}

// looksLater are the functions of MySQL that look at the system after the data.
const looksLater = " st_astext st_aswkb st_startpoint st_endpoint st_dimension st_exteriorring st_numinteriorrings st_numgeometries st_isclosed st_centroid " +
	"st_convexhull st_pointn st_interiorringn st_geometryn st_makeenvelope st_srid st_geometrytype st_isempty st_numpoints st_envelope st_swapxy st_asgeojson st_geohash st_aswkt "

// parsed returns argument i without looking at its system.
func (c *geoCall) parsed(i int) (*geometry, error) {
	text := rawText(c.args[i])
	if g := c.last[i].Load(); g != nil && g.text == text {
		return g, nil
	}
	srid, g, err := geo.Parse(text)
	if err != nil {
		if !c.maria && len(text) >= 4 && !strings.Contains(looksLater, " "+c.name+" ") {
			if _, known := c.systemOf(geo.SRID(text)); !known {
				return nil, noSuchSystem(geo.SRID(text))
			}
		}
		return nil, c.invalid()
	}
	return &geometry{text: text, srid: srid, Geometry: g}, nil
}

// located completes what parsed has returned.
func (c *geoCall) located(i int, g *geometry) error {
	if g.sys != nil {
		return nil
	}
	if c.maria {
		g.sys = noSystem
	} else {
		sys, ok := c.systemOf(g.srid)
		if !ok {
			return noSuchSystem(g.srid)
		}
		if err := c.fits(sys, &g.Geometry); err != nil {
			return err
		}
		g.sys = sys
	}
	c.last[i].Store(g)
	return nil
}

// geometry returns argument i.
func (c *geoCall) geometry(i int) (*geometry, error) {
	g, err := c.parsed(i)
	if err == nil {
		err = c.located(i, g)
	}
	return g, err
}

// pair returns the first two arguments, which have to be of the same system.
func (c *geoCall) pair() (a, b *geometry, err error) {
	if a, err = c.parsed(0); err != nil {
		return nil, nil, err
	}
	if b, err = c.parsed(1); err != nil {
		return nil, nil, err
	}
	if a.srid != b.srid && !c.maria {
		for _, g := range []*geometry{a, b} {
			if _, known := c.systemOf(g.srid); !known {
				return nil, nil, noSuchSystem(g.srid)
			}
		}
		return nil, nil, mysql.NewError(erSRIDMix, fmt.Sprintf("Binary geometry function %s given two geometries of different srids: %d and %d, which should have been identical.", c.name, a.srid, b.srid))
	}
	if err = c.located(0, a); err == nil {
		err = c.located(1, b)
	}
	return a, b, err
}

// fits complains about coordinates of an argument that are out of range in a system.
func (c *geoCall) fits(sys *spatialSystem, g *geo.Geometry) error {
	if lon, lat := sys.outside(g); lon != nil {
		return stated(erParamLongitude, "22S02", fmt.Sprintf("A parameter of function %s contains a geometry with longitude %f, which is out of range. It must be within (%f, %f].", c.name, *lon, -sys.half, sys.half))
	} else if lat != nil {
		return stated(erParamLatitude, "22S03", fmt.Sprintf("A parameter of function %s contains a geometry with latitude %f, which is out of range. It must be within [%f, %f].", c.name, *lat, -sys.quarter, sys.quarter))
	}
	return nil
}

// inRange complains about new coordinates in a system that are out of range.
func (c *geoCall) inRange(sys *spatialSystem, g *geo.Geometry) error {
	if lon, lat := sys.outside(g); lon != nil {
		return c.badLongitude(sys, *lon)
	} else if lat != nil {
		return c.badLatitude(sys, *lat)
	}
	return nil
}

func (c *geoCall) badLongitude(sys *spatialSystem, x float64) error {
	return stated(erLongitude, "22S02", fmt.Sprintf("Longitude %f is out of range in function %s. It must be within (%f, %f].", x, c.name, -sys.half, sys.half))
}

func (c *geoCall) badLatitude(sys *spatialSystem, y float64) error {
	return stated(erLatitude, "22S03", fmt.Sprintf("Latitude %f is out of range in function %s. It must be within [%f, %f].", y, c.name, -sys.quarter, sys.quarter))
}

func (c *geoCall) float(i int) float64 {
	v := c.args[i]
	if c.env != nil && v.IsText() && c.failed == nil {
		c.failed = c.env.numeric(v)
	}
	return toNumber(v).Float()
}

// whole returns argument i as an integer.
func (c *geoCall) whole(i int) int64 {
	v := c.args[i]
	if c.env != nil && v.IsText() && !entire(v.S, false) && c.failed == nil {
		c.failed = c.env.truncated("INTEGER", v)
	}
	return whole(v)
}

// system returns the one whose SRID is argument i.
func (c *geoCall) system(i int) (uint32, *spatialSystem, error) {
	v := toNumber(c.args[i])
	n := c.whole(i)
	if c.maria {
		return uint32(n), noSystem, nil
	}
	if f := v.Float(); n < 0 || n > math.MaxUint32 || f < -0.5 || f > math.MaxUint32+0.5 {
		return 0, nil, c.outOfRange("SRID")
	}
	sys, ok := c.systemOf(uint32(n))
	if !ok {
		return 0, nil, noSuchSystem(uint32(n))
	}
	return uint32(n), sys, nil
}

func (c *geoCall) outOfRange(what string) error {
	return stated(erOutOfRange, "22003", what+" value is out of range in '"+c.name+"'")
}

func (c *geoCall) wrongArguments() error {
	return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, c.name)
}

// unexpected says that a function is for other types.
func (c *geoCall) unexpected(want string, t geo.Type) error {
	if c.maria {
		return errNothing
	}
	return stated(erUnexpectedType, "22S01", want+" value is a geometry of unexpected type "+shapeName(t)+" in "+c.name+".")
}

// planeOnly says that a function does not know geographic systems.
func (c *geoCall) planeOnly(g ...*geometry) error {
	if !g[0].sys.Geographic {
		return nil
	}
	return c.notFor(erNotGeographic, "geographic", "", g...)
}

func (c *geoCall) notFor(code uint16, kind, more string, g ...*geometry) error {
	var names []string
	for _, x := range g {
		names = append(names, shapeName(x.Type))
	}
	return stated(code, "22S00", c.name+"("+strings.Join(names, ", ")+more+") has not been implemented for "+kind+" spatial reference systems.")
}

// calculated translates errors of package geo.
func (c *geoCall) calculated(err error) error {
	if refused := (*geo.Refused)(nil); errors.As(err, &refused) {
		return refused.Err
	}
	switch {
	case err == nil:
		return nil
	case errors.Is(err, geo.ErrLarge):
		return stated(erLargePolygon, "22S04", "Function "+c.name+" encountered a polygon that was too large. Polygons must cover less than half the planet.")
	}
	return c.invalid()
}

func geometryValue(srid uint32, g *geo.Geometry) store.Value {
	return store.BytesValue(geo.Stored(srid, g))
}

// geoFunction is a function of the table in gisfunc.go.
type geoFunction struct {
	low, high int
	typ       typ
	changed   typ // the type with all arguments, if it is another one
	eval      func(c *geoCall) (store.Value, error)
	name      string // if it has another one in messages
	// geometries are the arguments, from the first, that have to be geometries.
	geometries int
	// syntax and parts are for what makes geometries: MySQL has their names in its
	// grammar, and needs the right static types.
	syntax, parts bool
	// reads is set if the first argument is a text or a WKB: MariaDB takes no numbers for it.
	reads bool
}

// geoFunctionOf finds a spatial function of the compatibility mode.
func (s *Session) geoFunctionOf(name string) (geoFunction, bool) {
	if s.maria() {
		f, known := mariaGeoFunctions[name]
		return f, known
	}
	f, known := geoFunctions[name]
	return f, known
}

// isGeoFunction tells whether a name is a spatial function in any mode.
func isGeoFunction(name string) bool {
	_, known := geoFunctions[name]
	_, ofMaria := mariaGeoFunctions[name]
	return known || ofMaria
}

func (s *scope) geoFunction(name string, f geoFunction, x *ast.FuncCallExpr) (*expr, error) {
	args, err := s.compileAll(x.Args)
	if err != nil {
		return nil, err
	}
	if maria := s.session.maria(); !maria && len(args) < f.low && f.syntax {
		return nil, syntaxError(")")
	} else if !maria && f.parts {
		for i, a := range args {
			if !a.isGeometry() && !a.param {
				return nil, stated(erIllegalValue, "22007", "Illegal non geometric '"+shownArgument(s, x.Args[i])+"' value found during parsing")
			}
		}
	}
	if len(args) < f.low || len(args) > f.high {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_PARAMCOUNT_TO_NATIVE_FCT, x.FnName.O)
	}
	if f.name != "" {
		name = f.name
	}
	maria, catalog := s.session.maria(), s.catalog
	if !maria && name == "point" && slices.ContainsFunc(args, (*expr).isGeometry) {
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name)
	}
	if maria {
		word := func(a *expr) string {
			if a.isGeometry() {
				return s.geometryWord(a)
			}
			return typeWord(a.typ)
		}
		if a := args[0]; f.reads && !a.param && !a.variable && (a.isGeometry() && f.geometries == 0 ||
			a.kind != store.Bytes && a.kind != store.String && a.kind != store.Enum && a.kind != store.Set && a.kind != store.JSON && a.kind != store.Null) {
			return nil, mysql.NewError(erVectorArg, "Illegal parameter data type "+word(a)+" for operation '"+name+"'")
		}
		if i := slices.IndexFunc(args, (*expr).isGeometry); name == "point" && i >= 0 {
			return nil, mysql.NewError(erVectorArg, "Illegal parameter data type "+word(args[i])+" for operation 'point'")
		}
		for i, a := range args[:min(f.geometries, len(args))] {
			if a.kind == store.Null && f.geometries == many {
				return nil, stated(erIllegalValue, "22007", "Illegal non geometric '"+shownArgument(s, x.Args[i])+"' value found during parsing")
			}
			if a.isGeometry() || a.kind == store.Bytes || a.param || a.variable || a.kind == store.Null || i == 0 && name == "st_geohash" {
				continue
			}
			return nil, mysql.NewError(erVectorArg, "Illegal parameter data type "+typeWord(a.typ)+" for operation '"+name+"'")
		}
	}
	last := make([]pointerToGeometry, len(args))
	t := f.typ
	if len(args) == f.high && f.changed.kind != 0 {
		t = f.changed
	}
	// What depends on no row is computed once, as long as the arguments are the same.
	var before atomic.Pointer[geoResult]
	keep := depsOf(args) == 0 && !strings.Contains(warnsOfSystem, " "+name+" ")
	optional := maria && f.reads // the arguments after the first may be NULL there
	e := applyIn(t, !optional, args, func(e *env, a []store.Value) (out store.Value, err error) {
		if r := before.Load(); keep && r != nil && slices.Equal(r.args, a) {
			return r.value, nil
		} else if keep {
			given := slices.Clone(a)
			defer func() {
				if err == nil && !out.IsNull() {
					before.Store(&geoResult{given, out})
				}
			}()
		}
		if optional && a[0].K == store.Null {
			return store.Value{}, nil
		} else if optional && slices.ContainsFunc(a[1:], store.Value.IsNull) {
			a = slices.Clone(a)
			for i := 1; i < len(a); i++ {
				if a[i].IsNull() {
					a[i] = store.IntValue(0) // the SRID
				}
				if i == 1 && a[i].N == 0 && name == "st_geomfromgeojson" {
					a[i] = store.IntValue(2) // coordinates can have a height
				}
			}
		}
		c := &geoCall{name: name, maria: maria, catalog: catalog, args: a, last: last, env: e}
		v, err := f.eval(c)
		if c.failed != nil {
			return store.Value{}, c.failed
		}
		if err == errNothing {
			return store.Value{}, nil
		}
		return v, err
	})
	e.called = name
	e.findAreas(name, maria, catalog, args)
	return s.connected(e, args), nil
}

// geoResult is what a function has returned for some arguments.
type geoResult struct {
	args  []store.Value
	value store.Value
}

// warnsOfSystem are the functions whose result alone does not say all: there can be a
// warning, or it depends on a setting.
const warnsOfSystem = " st_astext st_aswkt st_asbinary st_aswkb st_srid st_buffer_strategy "

func shownArgument(s *scope, x ast.ExprNode) string {
	if text := s.session.expression(expressionText(x)); text != "null" {
		return text
	}
	return "NULL"
}

// geometryFriends are the functions that take a geometry as an argument though they are
// not for them.
var geometryFriends = strings.Fields("hex length octet_length char_length character_length bit_length lengthb to_base64 md5 sha1 sha sha2 crc32 crc32c compress aes_encrypt " +
	"if ifnull nvl nvl2 nullif coalesce isnull any_value count group_concat concat concat_ws lower upper lcase ucase reverse left right substr substring mid trim ltrim rtrim " +
	"json_array json_object json_objectagg json_array_append json_array_insert json_insert json_replace json_set st_collect first_value last_value nth_value lead lag " +
	"insert replace instr locate position repeat lpad rpad quote ascii ord field row values find_in_set strcmp unhex bin_to_uuid is_uuid statement_digest " + setValue)

// checkGeometry complains if a geometry is where the server that is being imitated does not
// take one.
func (s *scope) checkGeometry(outer ast.ExprNode, e *expr) error {
	if f, isCall := outer.(*ast.FuncCallExpr); isCall && f.Schema.O == "" && isGeoFunction(f.FnName.L) {
		return nil
	}
	maria := s.session.maria()
	name := refusing(outer)
	if u, unary := outer.(*ast.UnaryOperationExpr); unary && !maria {
		switch u.Op {
		case opcode.Not, opcode.Not2:
			return nil
		case opcode.BitNeg:
			name = "~"
		}
	}
	if b, binary := outer.(*ast.BinaryOperationExpr); binary && maria {
		switch b.Op {
		case opcode.LT, opcode.LE, opcode.GT, opcode.GE:
			return nil
		}
		if name != "" {
			return mysql.NewError(erVectorMix, "Illegal parameter data types "+s.geometryWord(e)+" and int for operation '"+name+"'")
		}
		return nil
	}
	if c, isCast := outer.(*ast.FuncCastExpr); isCast {
		if !maria {
			return nil // see castGeometry
		}
		if c.Tp.GetType() == pmysql.TypeGeometry {
			return nil // as well
		}
		name = castName(c)
	}
	if name == "" || slices.Contains(geometryFriends, name) {
		return nil
	}
	if maria {
		if slices.Contains(strings.Fields("max min greatest least like between json_arrayagg = "), name) {
			return nil
		}
		return mysql.NewError(erVectorArg, "Illegal parameter data type "+s.geometryWord(e)+" for operation '"+name+"'")
	}
	return mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, name)
}

// castName is what MariaDB calls a CAST in messages.
func castName(c *ast.FuncCastExpr) string {
	name := strings.ToLower(c.Tp.CompactStr())
	name, _, _ = strings.Cut(name, "(")
	switch name {
	case "bigint":
		name = "signed"
	case "bigint unsigned":
		name = "unsigned"
	case "decimal", "double", "float":
		return name + "_typecast"
	case "binary", "var_string", "varbinary":
		if name = "char"; c.Tp.GetCharset() == "binary" {
			return ""
		}
	}
	return "cast_as_" + name
}

func (s *scope) geometryWord(e *expr) string {
	if e.shape == geo.Collection {
		return "geometrycollection"
	}
	return strings.ToLower(shapeNames[e.shape])
}

// assignGeometry converts v for a column.
func assignGeometry(c *store.Column, v store.Value, row int) (store.Value, error) {
	none := cannotGetGeometry()
	if v.K != store.Bytes && v.K != store.String {
		if c.Exact { // MariaDB
			return v, mysql.NewError(erVectorMix, "Cannot cast '"+typeWord(typ{kind: v.K})+"' as '"+geometryName(c, true)+"' in assignment of `"+c.Name+"`")
		}
		return v, none
	}
	t := geo.TypeOf(v.S)
	if t == geo.PointType {
		if _, ok := geo.PointOf(v.S); !ok {
			return v, none
		}
	} else if _, _, err := geo.Parse(v.S); err != nil || t == geo.Any && !c.Exact {
		return v, none
	}
	if !t.Is(c.Shape) && !(c.Exact && c.Shape == geo.Collection) {
		if c.Exact { // MariaDB
			_, g, _ := geo.Parse(v.S)
			return v, stated(mysql.ER_TRUNCATED_WRONG_VALUE_FOR_FIELD, "22007", "Incorrect "+strings.ToUpper(geometryName(c, true))+" value: '"+cutText(mariaWKT(&g), 128)+"' for column `"+c.Name+"` at row "+itoa(row))
		}
		return v, none
	}
	if srid := geo.SRID(v.S); c.SRID != nil && !c.Exact && srid != *c.SRID {
		return v, stated(erSRIDOfColumn, "HY000", fmt.Sprintf("The SRID of the geometry does not match the SRID of the column '%s'. The SRID of the geometry is %d, but the SRID of the column is %d. Consider changing the SRID of the geometry or the SRID property of the column.", c.Name, srid, *c.SRID))
	}
	return store.BytesValue(v.S), nil
}

func cutText(s string, n int) string {
	if len(s) > n {
		return s[:n]
	}
	return s
}
