package sql

import (
	"fmt"
	"math"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/geo/srs"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file has the spatial functions of MySQL 9.7 and of MariaDB 12.3. They differ in
// their names and arguments, in what is an error and what gives NULL, and in how they
// calculate: MySQL does it on the ellipsoid for geographic systems, MariaDB always in a
// plane.

var (
	geoFunctions      map[string]geoFunction // of MySQL
	mariaGeoFunctions map[string]geoFunction
)

func init() {
	anything := geometryOf(geo.Any)
	aPoint, aLine, aPolygon := geometryOf(geo.PointType), geometryOf(geo.LineString), geometryOf(geo.Polygon)
	number := typ{kind: store.Float}
	count := typ{kind: store.Int, length: 21, width: store.IntType}
	yes := typ{kind: store.Int, length: 1, truth: true}
	text := typ{kind: store.String, length: longBytes / 4}
	raw := typ{kind: store.Bytes, length: longBytes}
	common := func() map[string]geoFunction {
		f := map[string]geoFunction{
			"st_area":             {low: 1, high: 1, typ: number, eval: geoArea, geometries: 1},
			"st_centroid":         {low: 1, high: 1, typ: aPoint, eval: geoCentroid, geometries: 1},
			"st_convexhull":       {low: 1, high: 1, typ: anything, eval: geoHull, geometries: 1},
			"st_dimension":        {low: 1, high: 1, typ: count, eval: geoDimension, geometries: 1},
			"st_endpoint":         {low: 1, high: 1, typ: anything, eval: geoEnd, geometries: 1},
			"st_startpoint":       {low: 1, high: 1, typ: anything, eval: geoStart, geometries: 1},
			"st_envelope":         {low: 1, high: 1, typ: anything, eval: geoEnvelope, geometries: 1},
			"st_exteriorring":     {low: 1, high: 1, typ: anything, eval: geoExterior, geometries: 1},
			"st_interiorringn":    {low: 2, high: 2, typ: anything, eval: geoInterior, geometries: 1},
			"st_geometryn":        {low: 2, high: 2, typ: anything, eval: geoMember, geometries: 1},
			"st_pointn":           {low: 2, high: 2, typ: anything, eval: geoPointN, geometries: 1},
			"st_geometrytype":     {low: 1, high: 1, typ: typ{kind: store.String, length: 20}, eval: geoTypeName, geometries: 1},
			"st_isclosed":         {low: 1, high: 1, typ: yes, eval: geoClosed, geometries: 1},
			"st_isempty":          {low: 1, high: 1, typ: yes, eval: geoEmpty, geometries: 1},
			"st_issimple":         {low: 1, high: 1, typ: yes, eval: geoSimple, geometries: 1},
			"st_isvalid":          {low: 1, high: 1, typ: yes, eval: geoValid, geometries: 1},
			"st_validate":         {low: 1, high: 1, typ: anything, eval: geoValidate, geometries: 1},
			"st_numgeometries":    {low: 1, high: 1, typ: count, eval: geoMembers, geometries: 1},
			"st_numpoints":        {low: 1, high: 1, typ: count, eval: geoPoints, geometries: 1},
			"st_simplify":         {low: 2, high: 2, typ: anything, eval: geoSimplify, geometries: 1},
			"st_length":           {low: 1, high: 2, typ: number, eval: geoLength, geometries: 1},
			"st_distance":         {low: 2, high: 3, typ: number, eval: geoDistance, geometries: 2},
			"st_buffer":           {low: 2, high: 5, typ: anything, eval: geoBuffer, geometries: 1},
			"st_union":            {low: 2, high: 2, typ: anything, eval: geoCombine(geo.Union), geometries: 2},
			"st_intersection":     {low: 2, high: 2, typ: anything, eval: geoCombine(geo.Intersection), geometries: 2},
			"st_difference":       {low: 2, high: 2, typ: anything, eval: geoCombine(geo.Difference), geometries: 2},
			"st_symdifference":    {low: 2, high: 2, typ: anything, eval: geoCombine(geo.SymmetricDifference), geometries: 2},
			"st_x":                {low: 1, high: 2, typ: number, eval: geoX, geometries: 1},
			"st_y":                {low: 1, high: 2, typ: number, eval: geoY, geometries: 1},
			"st_srid":             {low: 1, high: 2, typ: count, eval: geoSRID, geometries: 1},
			"st_astext":           {low: 1, high: 2, typ: text, eval: geoAsText, geometries: 1},
			"st_asbinary":         {low: 1, high: 2, typ: raw, eval: geoAsBinary, geometries: 1},
			"st_asgeojson":        {low: 1, high: 3, typ: jsonType, eval: geoAsJSON, geometries: 1},
			"st_geomfromgeojson":  {low: 1, high: 3, typ: anything, eval: geoFromJSON, reads: true},
			"st_geohash":          {low: 2, high: 3, typ: typ{kind: store.String, length: 100}, eval: geoHash},
			"st_latfromgeohash":   {low: 1, high: 1, typ: number, eval: geoUnhash(true)},
			"st_longfromgeohash":  {low: 1, high: 1, typ: number, eval: geoUnhash(false)},
			"st_pointfromgeohash": {low: 2, high: 2, typ: aPoint, eval: geoPointFromHash},
			"st_distance_sphere":  {low: 2, high: 3, typ: number, eval: geoSphere, geometries: 2},
			"point":               {low: 2, high: 2, typ: aPoint, eval: geoMakePoint},
			"linestring":          {low: 1, high: many, typ: aLine, eval: geoMake(geo.LineString, geo.PointType), geometries: many},
			"polygon":             {low: 1, high: many, typ: aPolygon, eval: geoMake(geo.Polygon, geo.LineString), geometries: many},
			"multipoint":          {low: 1, high: many, typ: geometryOf(geo.MultiPoint), eval: geoMake(geo.MultiPoint, geo.PointType), geometries: many},
			"multilinestring":     {low: 1, high: many, typ: geometryOf(geo.MultiLineString), eval: geoMake(geo.MultiLineString, geo.LineString), geometries: many},
			"multipolygon":        {low: 1, high: many, typ: geometryOf(geo.MultiPolygon), eval: geoMake(geo.MultiPolygon, geo.Polygon), geometries: many},
			"geometrycollection":  {low: 0, high: many, typ: geometryOf(geo.Collection), eval: geoMake(geo.Collection, geo.Any), geometries: many},
		}
		for name, r := range relationNames {
			f["st_"+name] = geoFunction{low: 2, high: 2, typ: yes, eval: geoRelation(r), geometries: 2}
			if name != "crosses" {
				f["mbr"+name] = geoFunction{low: 2, high: 2, typ: yes, eval: geoBoxes(r), geometries: 2}
			}
		}
		for _, r := range []struct {
			t     geo.Type
			names string
			short string // as in the names of the functions
		}{
			{geo.Any, "geom geometry", "geom"}, {geo.PointType, "point", "point"}, {geo.LineString, "line linestring", "line"},
			{geo.Polygon, "poly polygon", "poly"}, {geo.MultiPoint, "mpoint multipoint", "mpoint"}, {geo.MultiLineString, "mline multilinestring", "mline"},
			{geo.MultiPolygon, "mpoly multipolygon", "mpoly"}, {geo.Collection, "geomcoll geometrycollection", "geomcoll"},
		} {
			for _, name := range strings.Fields(r.names) {
				f["st_"+name+"fromtext"] = geoFunction{low: 1, high: 3, typ: anything, eval: geoFromText(r.t), reads: true, name: "st_" + r.short + "fromtext"}
				f["st_"+name+"fromwkb"] = geoFunction{low: 1, high: 3, typ: anything, eval: geoFromWKB(r.t), reads: true, name: "st_" + r.short + "fromwkb"}
			}
		}
		return f
	}
	alias := func(f map[string]geoFunction, name, of string) {
		x := f[of]
		if x.name == "" {
			x.name = of
		}
		f[name] = x
	}

	m := common()
	delete(m, "st_covers") // which are only for boxes
	delete(m, "st_coveredby")
	m["st_numinteriorring"] = geoFunction{low: 1, high: 1, typ: count, eval: geoInteriors, geometries: 1, name: "st_numinteriorrings"}
	alias(m, "st_numinteriorrings", "st_numinteriorring")
	m["st_geomcollfromtxt"] = m["st_geomcollfromtext"]
	alias(m, "st_aswkt", "st_astext")
	alias(m, "st_aswkb", "st_asbinary")
	for _, name := range []string{"st_asbinary", "st_aswkb"} {
		x := m[name]
		x.name = "st_aswkb"
		m[name] = x
	}
	for _, name := range strings.Fields("point linestring polygon multipoint multilinestring multipolygon geometrycollection") {
		x := m[name]
		x.syntax, x.parts = true, name != "point"
		m[name] = x
	}
	alias(m, "geomcollection", "geometrycollection")
	m["st_latitude"] = geoFunction{low: 1, high: 2, typ: number, eval: geoLatitude, geometries: 1}
	m["st_longitude"] = geoFunction{low: 1, high: 2, typ: number, eval: geoLongitude, geometries: 1}
	m["st_swapxy"] = geoFunction{low: 1, high: 1, typ: anything, eval: geoSwap, geometries: 1}
	m["st_transform"] = geoFunction{low: 2, high: 2, typ: anything, eval: geoTransform, geometries: 1}
	m["st_makeenvelope"] = geoFunction{low: 2, high: 2, typ: aPolygon, eval: geoMakeEnvelope, geometries: 2}
	m["st_buffer_strategy"] = geoFunction{low: 1, high: 2, typ: typ{kind: store.Bytes, length: 16}, eval: geoStrategy}
	m["st_hausdorffdistance"] = geoFunction{low: 2, high: 3, typ: number, eval: geoHausdorff, geometries: 2}
	m["st_frechetdistance"] = geoFunction{low: 2, high: 3, typ: number, eval: geoFrechet, geometries: 2}
	m["st_lineinterpolatepoint"] = geoFunction{low: 2, high: 2, typ: anything, eval: geoAlong(false), geometries: 1}
	m["st_lineinterpolatepoints"] = geoFunction{low: 2, high: 2, typ: anything, eval: geoAlong(true), geometries: 1}
	m["st_pointatdistance"] = geoFunction{low: 2, high: 2, typ: aPoint, eval: geoAt, geometries: 1}
	for _, name := range strings.Fields("st_x st_y st_latitude st_longitude st_srid") {
		x := m[name]
		x.changed = anything
		m[name] = x
	}
	geoFunctions = m

	d := common()
	for _, name := range []string{"mbrcovers", "st_covers"} {
		delete(d, name)
	}
	limit := func(names string, high int) {
		for _, name := range strings.Fields(names) {
			x := d[name]
			x.high = high
			d[name] = x
		}
	}
	limit("st_length st_x st_y st_srid st_astext st_asbinary", 1)
	limit("st_distance st_buffer", 2)
	for name, x := range d {
		if strings.HasSuffix(name, "fromtext") || strings.HasSuffix(name, "fromwkb") {
			x.high = 2
			x.name = "st_geometryfromtext"
			if strings.HasSuffix(name, "wkb") {
				x.geometries = 1
				x.name = "st_geometryfromwkb"
			}
			d[name] = x
		}
	}
	for _, name := range []string{"point", "linestring", "polygon", "multipoint", "multilinestring", "multipolygon", "geometrycollection"} {
		x := d[name]
		x.low = max(x.low, 1)
		d[name] = x
	}
	x := d["st_asgeojson"]
	x.typ = text
	d["st_asgeojson"] = x
	x = d["st_envelope"]
	x.typ = aPolygon
	d["st_envelope"] = x
	x = d["st_pointfromgeohash"]
	x.typ = anything
	d["st_pointfromgeohash"] = x
	d["st_numinteriorrings"] = geoFunction{low: 1, high: 1, typ: count, eval: geoInteriors, geometries: 1}
	d["st_boundary"] = geoFunction{low: 1, high: 1, typ: anything, eval: geoBoundary, geometries: 1}
	d["st_isring"] = geoFunction{low: 1, high: 1, typ: yes, eval: geoRing, geometries: 1}
	d["st_pointonsurface"] = geoFunction{low: 1, high: 1, typ: aPoint, eval: geoOnSurface, geometries: 1}
	d["st_relate"] = geoFunction{low: 3, high: 3, typ: yes, eval: geoRelate, geometries: 2}
	alias(d, "st_aswkt", "st_astext")
	alias(d, "st_aswkb", "st_asbinary")
	d["mbrequal"] = d["mbrequals"]
	// The names without ST_ are older. Those that compare use the boxes.
	for _, name := range strings.Fields("asbinary astext aswkb aswkt boundary buffer centroid convexhull crosses dimension endpoint envelope exteriorring " +
		"geometryn geometrytype interiorringn isclosed isempty isring issimple numgeometries numinteriorrings numpoints pointn pointonsurface srid startpoint touches x y area") {
		alias(d, name, "st_"+name)
	}
	for name := range d {
		if old, isNew := strings.CutPrefix(name, "st_"); isNew && (strings.HasSuffix(name, "fromtext") || strings.HasSuffix(name, "fromwkb")) {
			d[old] = d[name]
		}
	}
	alias(d, "glength", "st_length")
	for _, name := range strings.Fields("contains disjoint equals intersects overlaps within") {
		alias(d, name, "mbr"+name)
	}
	mariaGeoFunctions = d
}

var relationNames = map[string]geo.Relation{
	"contains": geo.Contains, "within": geo.Within, "covers": geo.Covers, "coveredby": geo.CoveredBy, "equals": geo.Equals, "touches": geo.Touches,
	"crosses": geo.Crosses, "overlaps": geo.Overlaps, "intersects": geo.Intersects, "disjoint": geo.Disjoint,
}

func trueIf(yes bool) store.Value {
	if yes {
		return store.IntValue(1)
	}
	return store.IntValue(0)
}

func geoRelation(r geo.Relation) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		a, b, err := c.pair()
		if err != nil {
			return store.Value{}, err
		}
		x, y := a.shape(), b.shape()
		if c.maria {
			if x.Empty || y.Empty {
				return store.Value{}, nil
			}
			if r == geo.Overlaps && x.Dim != y.Dim {
				return trueIf(false), nil
			}
		}
		if !geo.Defined(r, x, y) && (!c.maria || r == geo.Crosses) {
			return store.Value{}, nil
		}
		yes, err := geo.Relate(r, a.shape(), b.shape(), c.budget)
		return trueIf(yes), c.calculated(err)
	}
}

func geoBoxes(r geo.Relation) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		a, b, err := c.pair()
		if err != nil {
			return store.Value{}, err
		}
		x, y := a.shape(), b.shape()
		if x.Empty || y.Empty {
			if r == geo.Equals && !c.maria {
				return trueIf(x.Empty && y.Empty), nil
			}
			return store.Value{}, nil
		}
		if r == geo.Overlaps && c.maria && boxDimension(x.Box) != boxDimension(y.Box) {
			return trueIf(false), nil
		}
		return trueIf(a.sys.space.RelateBoxes(r, x.Box, y.Box)), nil
	}
}

func boxDimension(b geo.Box) (d int) {
	if b.MinX < b.MaxX {
		d++
	}
	if b.MinY < b.MaxY {
		d++
	}
	return d
}

func geoArea(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	switch g.Type {
	case geo.Polygon, geo.MultiPolygon:
	case geo.PointType, geo.LineString, geo.Collection:
		if c.maria {
			return store.FloatValue(math.Abs(leafSum(&g.Geometry, g.sys.space.Area, geo.Polygon))), nil
		}
		fallthrough
	default:
		return store.Value{}, c.unexpected("POLYGON/MULTIPOLYGON", g.Type)
	}
	area := g.sys.space.Area(&g.Geometry)
	if c.maria {
		area = math.Abs(area)
	}
	return c.finite(area, "")
}

// leafSum adds up f of the members of type t.
func leafSum(g *geo.Geometry, f func(*geo.Geometry) float64, t geo.Type) (sum float64) {
	g.Leaves(func(x geo.Geometry) {
		if x.Type == t {
			sum += f(&x)
		}
	})
	return sum
}

// finite returns a result, which has to be a number.
func (c *geoCall) finite(x float64, what string) (store.Value, error) {
	if math.IsNaN(x) || math.IsInf(x, 0) {
		if c.maria {
			return store.Value{}, nil
		}
		return store.Value{}, stated(erOutOfRange, "22003", strings.TrimSpace(what+" Result")+" value is out of range in '"+c.name+"'")
	}
	return store.FloatValue(x), nil
}

func geoCentroid(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if err := c.planeOnly(g); err != nil {
		return store.Value{}, err
	}
	if c.maria && g.Type != geo.Polygon && g.Type != geo.MultiPolygon {
		return store.Value{}, nil
	}
	if !c.maria && g.Dimension() == 2 && leafSum(&g.Geometry, geo.Plane.Area, geo.Polygon) == 0 {
		return store.Value{}, c.invalid()
	}
	p, ok := geo.Centroid(&g.Geometry)
	if !ok {
		return store.Value{}, nil
	}
	return store.BytesValue(geo.StoredPoint(g.srid, p)), nil
}

func geoHull(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if err := c.planeOnly(g); err != nil {
		return store.Value{}, err
	}
	if g.Empty() {
		if c.maria {
			return store.BytesValue(g.text), nil
		}
		return store.Value{}, nil
	}
	h := geo.Hull(&g.Geometry)
	if c.maria {
		geo.Clockwise(&h)
	}
	return c.computed(g.srid, &h), nil
}

func geoDimension(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	d := g.Dimension()
	if d < 0 {
		if !c.maria {
			return store.Value{}, nil
		}
		d = 0
	}
	return store.IntValue(int64(d)), nil
}

// line returns the first argument if it is a LINESTRING.
func (c *geoCall) line() (*geometry, []geo.Point, error) {
	g, err := c.geometry(0)
	if err == nil && g.Type != geo.LineString {
		err = errNothing
	}
	if err != nil {
		return nil, nil, err
	}
	return g, g.Points, nil
}

func geoStart(c *geoCall) (store.Value, error) {
	g, list, err := c.line()
	if err != nil {
		return store.Value{}, err
	}
	return store.BytesValue(geo.StoredPoint(g.srid, list[0])), nil
}

func geoEnd(c *geoCall) (store.Value, error) {
	g, list, err := c.line()
	if err != nil {
		return store.Value{}, err
	}
	return store.BytesValue(geo.StoredPoint(g.srid, list[len(list)-1])), nil
}

func geoPointN(c *geoCall) (store.Value, error) {
	g, list, err := c.line()
	if err != nil {
		return store.Value{}, err
	}
	n := c.whole(1)
	if n < 1 || n > int64(len(list)) {
		return store.Value{}, nil
	}
	return store.BytesValue(geo.StoredPoint(g.srid, list[n-1])), nil
}

func geoPoints(c *geoCall) (store.Value, error) {
	_, list, err := c.line()
	return store.IntValue(int64(len(list))), err
}

func geoEnvelope(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if err := c.planeOnly(g); err != nil {
		return store.Value{}, err
	}
	sh := g.shape()
	if sh.Empty {
		empty := geo.Geometry{Type: geo.Collection}
		return geometryValue(g.srid, &empty), nil
	}
	b := sh.Box
	if c.maria {
		ring := []geo.Point{{X: b.MinX, Y: b.MinY}, {X: b.MaxX, Y: b.MinY}, {X: b.MaxX, Y: b.MaxY}, {X: b.MinX, Y: b.MaxY}, {X: b.MinX, Y: b.MinY}}
		return geometryValue(g.srid, &geo.Geometry{Type: geo.Polygon, Rings: [][]geo.Point{ring}}), nil
	}
	out := geo.BoxGeometry(b)
	return geometryValue(g.srid, &out), nil
}

func geoMakeEnvelope(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	if a.sys.Geographic {
		return store.Value{}, c.notFor(erNotGeographic, "geographic", "", a, b)
	}
	if a.Type != geo.PointType || b.Type != geo.PointType {
		return store.Value{}, c.wrongArguments()
	}
	p, q := a.Points[0], b.Points[0]
	out := geo.BoxGeometry(geo.Box{MinX: min(p.X, q.X), MinY: min(p.Y, q.Y), MaxX: max(p.X, q.X), MaxY: max(p.Y, q.Y)})
	return geometryValue(a.srid, &out), nil
}

func geoRings(c *geoCall) (*geometry, error) {
	g, err := c.geometry(0)
	if err == nil && g.Type != geo.Polygon {
		err = errNothing
	}
	return g, err
}

func geoExterior(c *geoCall) (store.Value, error) {
	g, err := geoRings(c)
	if err != nil {
		return store.Value{}, err
	}
	return geometryValue(g.srid, &geo.Geometry{Type: geo.LineString, Points: g.Rings[0]}), nil
}

func geoInterior(c *geoCall) (store.Value, error) {
	g, err := geoRings(c)
	if err != nil {
		return store.Value{}, err
	}
	n := c.whole(1)
	if n < 1 || n >= int64(len(g.Rings)) {
		return store.Value{}, nil
	}
	return geometryValue(g.srid, &geo.Geometry{Type: geo.LineString, Points: g.Rings[n]}), nil
}

func geoInteriors(c *geoCall) (store.Value, error) {
	g, err := geoRings(c)
	if err != nil {
		return store.Value{}, err
	}
	return store.IntValue(int64(len(g.Rings) - 1)), nil
}

func geoMembers(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil || g.Type < geo.MultiPoint {
		return store.Value{}, err
	}
	return store.IntValue(int64(g.Len())), nil
}

func geoMember(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil || g.Type < geo.MultiPoint {
		return store.Value{}, err
	}
	n := c.whole(1)
	if n < 1 || n > int64(g.Len()) {
		return store.Value{}, nil
	}
	m := g.Member(int(n - 1))
	return geometryValue(g.srid, &m), nil
}

func geoTypeName(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	name := shapeName(g.Type)
	if c.maria && g.Type == geo.Collection {
		name = "GEOMETRYCOLLECTION"
	}
	return store.StringValue(name), nil
}

func isClosed(list []geo.Point) bool { return list[0] == list[len(list)-1] }

func geoClosed(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if err := c.planeOnly(g); err != nil {
		return store.Value{}, err
	}
	switch g.Type {
	case geo.LineString:
		return trueIf(isClosed(g.Points)), nil
	case geo.MultiLineString:
		for _, l := range g.Rings {
			if !isClosed(l) {
				return trueIf(false), nil
			}
		}
		return trueIf(true), nil
	}
	if c.maria {
		return store.IntValue(-1), nil
	}
	return store.Value{}, nil
}

func geoEmpty(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	return trueIf(!c.maria && g.Empty()), nil
}

func geoSimple(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	yes, err := geo.Simple(g.shape())
	return trueIf(yes), c.calculated(err)
}

func geoValid(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	yes, err := geo.Valid(g.shape())
	return trueIf(yes), c.calculated(err)
}

func geoRing(c *geoCall) (store.Value, error) {
	g, _, err := c.line()
	if err != nil {
		if err == errNothing {
			return trueIf(false), nil
		}
		return store.Value{}, err
	}
	yes, err := geo.Simple(g.shape())
	return trueIf(yes && isClosed(g.Points)), c.calculated(err)
}

func geoValidate(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if yes, err := geo.Valid(g.shape()); err != nil || !yes {
		return store.Value{}, c.calculated(err)
	}
	if !c.maria {
		return store.BytesValue(g.text), nil
	}
	out := g.Clone() // with inner rings that are clockwise
	list := []geo.Geometry{out}
	if out.Type == geo.MultiPolygon || out.Type == geo.Collection {
		list = out.Parts
	}
	for _, p := range list {
		if p.Type == geo.Polygon {
			for _, r := range p.Rings[1:] {
				if geo.Plane.Counterclockwise(r) {
					slices.Reverse(r)
				}
			}
		}
	}
	return geometryValue(g.srid, &out), nil
}

func geoSimplify(c *geoCall) (store.Value, error) {
	limit := c.float(1)
	if c.maria && (limit <= 0 || math.IsNaN(limit)) {
		return store.Value{}, c.wrongArguments()
	}
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if g.sys.Geographic {
		return store.Value{}, c.notFor(erNotGeographic, "geographic", ", ...", g)
	}
	if c.maria && g.srid == 4326 {
		return store.Value{}, mysql.NewError(4212, c.name+" has not been implemented for geographic spatial reference systems.")
	}
	if limit <= 0 || math.IsNaN(limit) {
		return store.Value{}, c.wrongArguments()
	}
	if g.Empty() {
		return store.Value{}, nil
	}
	out, ok := geo.Simplify(&g.Geometry, limit, c.maria)
	if !ok {
		return store.Value{}, nil
	}
	return geometryValue(g.srid, &out), nil
}

// unit returns how many of the unit in argument i are one of the system's.
func (c *geoCall) unit(i int, sys *spatialSystem, srid uint32) (float64, error) {
	name := c.args[i].String()
	if srid == 0 {
		return 0, stated(erNoUnit, "SU001", "The geometry passed to function "+c.name+" is in SRID 0, which doesn't specify a length unit. Can't convert to '"+name+"'.")
	}
	u, ok := srs.FindUnit(name)
	if !ok {
		return 0, stated(erUnknownUnit, "SU001", "There's no unit of measure named '"+name+"'.")
	}
	metres := 1.0
	if !sys.Geographic {
		metres = sys.LinearUnit
	}
	return metres / u.Metres, nil
}

func geoLength(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	switch g.Type {
	case geo.LineString, geo.MultiLineString:
	default:
		if !c.maria || g.Type == geo.Polygon || g.Type == geo.MultiPoint || g.Type == geo.MultiPolygon {
			return store.Value{}, nil
		}
	}
	if g.Type == geo.Collection {
		areas := false
		g.Leaves(func(x geo.Geometry) { areas = areas || x.Type == geo.Polygon })
		if areas {
			return store.Value{}, nil
		}
	}
	d := leafSum(&g.Geometry, g.sys.space.Length, geo.LineString)
	if len(c.args) > 1 {
		k, err := c.unit(1, g.sys, g.srid)
		if err != nil {
			return store.Value{}, err
		}
		d *= k
	}
	return c.finite(d, "")
}

func geoDistance(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	k := 1.0
	if len(c.args) > 2 {
		if k, err = c.unit(2, a.sys, a.srid); err != nil {
			return store.Value{}, err
		}
	}
	if a.Type == geo.PointType && b.Type == geo.PointType {
		return c.finite(a.sys.space.Distance(a.Points[0], b.Points[0])*k, "")
	}
	x, y := a.shape(), b.shape()
	if x.Empty || y.Empty {
		return store.Value{}, nil
	}
	d, err := geo.Between(x, y)
	if err != nil {
		return store.Value{}, c.calculated(err)
	}
	return c.finite(d*k, "")
}

func geoSphere(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	dots := func(g *geometry) bool { return g.Type == geo.PointType || g.Type == geo.MultiPoint }
	if c.maria {
		if !dots(a) || !dots(b) {
			return store.Value{}, mysql.NewError(erGeometryTypes, "Calling geometry function st_distance_sphere with unsupported types of arguments.")
		}
	} else {
		switch {
		case !a.sys.Geographic && a.srid != 0:
			return store.Value{}, c.notFor(erNotProjected, "projected", "", a, b)
		case !dots(a) || !dots(b):
			if a.sys.Geographic {
				return store.Value{}, c.notFor(erNotGeographic, "geographic", "", a, b)
			}
			return store.Value{}, c.notFor(erNotCartesian, "Cartesian", "", a, b)
		}
	}
	radius := float64(geo.SphereRadius)
	if a.sys.Geographic {
		radius = a.sys.space.Radius()
	}
	if len(c.args) > 2 {
		if radius = c.float(2); !(radius > 0) {
			if c.maria {
				return store.Value{}, mysql.NewError(erGeometryTypes, "Calling geometry function st_distance_sphere with unsupported types of arguments.")
			}
			return store.Value{}, stated(3706, "22003", "Invalid radius provided to function "+c.name+": Radius must be greater than zero.")
		}
	}
	for _, g := range []*geometry{a, b} {
		if !a.sys.Geographic {
			for _, p := range g.Points {
				if err := c.onEarth(p); err != nil {
					return store.Value{}, err
				}
			}
		}
	}
	best := math.Inf(1)
	degrees := func(p geo.Point) geo.Point {
		if !a.sys.Geographic {
			return p
		}
		k := a.sys.AngularUnit * 180 / math.Pi
		if a.sys.quarter == 90 {
			k = 1
		}
		return geo.Point{X: p.X * k, Y: p.Y * k}
	}
	for _, p := range a.Points {
		for _, q := range b.Points {
			best = min(best, geo.OnSphere(degrees(p), degrees(q), radius))
		}
	}
	return c.finite(best, "")
}

// onEarth complains if a point without a system is no position.
func (c *geoCall) onEarth(p geo.Point) error {
	if c.maria {
		if !(math.Abs(p.X) <= 180) {
			return mysql.NewError(erOutsideRange, "Out of range error: Longitude should be [-180,180] in function ST_Distance_Sphere.")
		}
		if !(math.Abs(p.Y) <= 90) {
			return mysql.NewError(erOutsideRange, "Out of range error: Latitude should be [-90,90] in function ST_Distance_Sphere.")
		}
		return nil
	}
	if !(p.X > -180 && p.X <= 180) {
		return c.badLongitude(earth, p.X)
	}
	if !(math.Abs(p.Y) <= 90) {
		return c.badLatitude(earth, p.Y)
	}
	return nil
}

// earth is a system for messages.
var earth = &spatialSystem{System: &srs.System{Geographic: true}, quarter: 90, half: 180}

// computed returns a new geometry. MariaDB does not give it the SRID of the old ones.
func (c *geoCall) computed(srid uint32, g *geo.Geometry) store.Value {
	if c.maria {
		srid = 0
	}
	return geometryValue(srid, g)
}

func geoCombine(op geo.Operation) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		a, b, err := c.pair()
		if err != nil {
			return store.Value{}, err
		}
		if c.maria && (a.shape().Empty || b.shape().Empty) {
			return store.Value{}, nil
		}
		out, err := geo.Combine(op, a.shape(), b.shape(), c.budget)
		if err != nil {
			return store.Value{}, c.calculated(err)
		}
		if c.maria {
			geo.Clockwise(&out)
		}
		return c.computed(a.srid, &out), nil
	}
}

func geoSwap(c *geoCall) (store.Value, error) {
	g, err := c.parsed(0) // the coordinates may be out of range
	if err != nil {
		return store.Value{}, err
	}
	if _, known := c.systemOf(g.srid); !known && !c.maria {
		return store.Value{}, noSuchSystem(g.srid)
	}
	out := g.Clone()
	out.Swap()
	return geometryValue(g.srid, &out), nil
}

// coordinate reads or changes one of a point. y tells which.
func (c *geoCall) coordinate(y bool, g *geometry) (store.Value, error) {
	p := g.Points[0]
	if len(c.args) == 1 {
		if y {
			return store.FloatValue(p.Y), nil
		}
		return store.FloatValue(p.X), nil
	}
	x := c.float(1)
	if g.sys.Geographic {
		if y && !(math.Abs(x) <= g.sys.quarter) {
			return store.Value{}, c.badLatitude(g.sys, x)
		} else if !y && !(x > -g.sys.half && x <= g.sys.half) {
			return store.Value{}, c.badLongitude(g.sys, x)
		}
	}
	if y {
		p.Y = x
	} else {
		p.X = x
	}
	return store.BytesValue(geo.StoredPoint(g.srid, p)), nil
}

func (c *geoCall) point() (*geometry, error) {
	g, err := c.parsed(0)
	if err == nil && g.Type != geo.PointType {
		err = c.unexpected("POINT", g.Type)
	}
	if err == nil {
		err = c.located(0, g)
	}
	return g, err
}

func geoX(c *geoCall) (store.Value, error) {
	g, err := c.point()
	if err != nil {
		return store.Value{}, err
	}
	return c.coordinate(g.sys.swapped(), g)
}

func geoY(c *geoCall) (store.Value, error) {
	g, err := c.point()
	if err != nil {
		return store.Value{}, err
	}
	return c.coordinate(!g.sys.swapped(), g)
}

// position returns the first argument, which has to be a point on the earth.
func (c *geoCall) position() (*geometry, error) {
	g, err := c.point()
	if err == nil && !g.sys.Geographic {
		err = stated(erOnlyGeographic, "22S00", "Function "+c.name+" is only defined for geographic spatial reference systems, but one of its arguments is in SRID "+itoa(int(g.srid))+", which is not geographic.")
	}
	return g, err
}

func geoLatitude(c *geoCall) (store.Value, error) {
	g, err := c.position()
	if err != nil {
		return store.Value{}, err
	}
	return c.coordinate(true, g)
}

func geoLongitude(c *geoCall) (store.Value, error) {
	g, err := c.position()
	if err != nil {
		return store.Value{}, err
	}
	return c.coordinate(false, g)
}

func geoSRID(c *geoCall) (store.Value, error) {
	g, err := c.parsed(0)
	if err != nil {
		return store.Value{}, err
	}
	if len(c.args) == 1 {
		if !c.maria {
			if sys, known := c.systemOf(g.srid); !known {
				c.env.warn("Warning", 3519, fmt.Sprintf("There's no spatial reference system with SRID %d.", g.srid))
			} else if err := c.fits(sys, &g.Geometry); err != nil {
				return store.Value{}, err
			}
		}
		return store.UintValue(uint64(g.srid)), nil
	}
	srid, sys, err := c.system(1)
	if err != nil {
		return store.Value{}, err
	}
	if err := c.fits(sys, &g.Geometry); err != nil {
		return store.Value{}, err
	}
	return store.BytesValue(geo.WithSRID(g.text, srid)), nil
}

func geoTransform(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	srid, sys, err := c.system(1)
	if err != nil {
		return store.Value{}, err
	}
	if srid == g.srid {
		return store.BytesValue(g.text), nil
	}
	t, err := srs.NewTransform(g.sys.System, sys.System)
	if e, isKnown := err.(*srs.Error); isKnown {
		return store.Value{}, stated(uint16(e.Number), e.State, e.Text)
	} else if err != nil {
		return store.Value{}, err
	}
	out := g.Clone()
	out.Each(func(p *geo.Point) {
		if err == nil {
			p.X, p.Y, err = t.Point(p.X, p.Y)
		}
	})
	if err != nil { // the projection cannot show it
		return store.Value{}, nil
	}
	return geometryValue(srid, &out), nil
}

func geoMakePoint(c *geoCall) (store.Value, error) {
	p := geo.Point{X: c.float(0), Y: c.float(1)}
	if math.IsInf(p.X, 0) || math.IsInf(p.Y, 0) || math.IsNaN(p.X) || math.IsNaN(p.Y) {
		return store.Value{}, nil
	}
	return store.BytesValue(geo.StoredPoint(0, p)), nil
}

// geoMake returns the function that makes a t of geometries of type of.
func geoMake(t, of geo.Type) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		list := make([]geo.Geometry, len(c.args))
		for i, v := range c.args {
			_, g, err := geo.Parse(rawText(v))
			if err != nil {
				if c.maria {
					return store.Value{}, nil
				}
				return store.Value{}, stated(erIllegalValue, "22007", "Illegal non geometric '"+printable(v.String())+"' value found during parsing")
			}
			if of != geo.Any && g.Type != of {
				if c.maria {
					return store.Value{}, nil
				}
				return store.Value{}, c.wrongArguments()
			}
			list[i] = g
		}
		out := geo.Geometry{Type: t}
		switch t {
		case geo.LineString:
			for _, g := range list {
				out.Points = append(out.Points, g.Points[0])
			}
			if len(out.Points) < 2 && !c.maria {
				return store.Value{}, invalidGeometry(c.name)
			}
		case geo.Polygon:
			for _, g := range list {
				if len(g.Points) < 4 || !isClosed(g.Points) {
					return store.Value{}, c.invalid()
				}
				out.Rings = append(out.Rings, g.Points)
			}
		case geo.Collection:
			out.Parts = list
		default:
			out = geo.Multi(t, list)
		}
		return geometryValue(0, &out), nil
	}
}

func geoHausdorff(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	allowed := false
	switch {
	case a.Type == geo.LineString, a.Type == geo.MultiPoint, a.Type == geo.MultiLineString:
		allowed = b.Type == a.Type || a.Type == geo.LineString && b.Type == geo.MultiLineString || a.Type == geo.MultiLineString && b.Type == geo.LineString ||
			a.Type == geo.MultiPoint && b.Type == geo.PointType
	case a.Type == geo.PointType:
		allowed = b.Type == geo.MultiPoint
	}
	return c.similarity(a, b, allowed, func() float64 { return a.sys.space.Hausdorff(&a.Geometry, &b.Geometry) })
}

func geoFrechet(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	return c.similarity(a, b, a.Type == geo.LineString && b.Type == geo.LineString, func() float64 { return a.sys.space.Frechet(a.Points, b.Points) })
}

func (c *geoCall) similarity(a, b *geometry, allowed bool, f func() float64) (store.Value, error) {
	if a.Empty() || b.Empty() {
		return store.Value{}, nil
	}
	if !allowed {
		if a.sys.Geographic {
			return store.Value{}, c.notFor(erNotGeographic, "geographic", "", a, b)
		}
		return store.Value{}, c.notFor(erNotCartesian, "Cartesian", "", a, b)
	}
	k := 1.0
	if len(c.args) > 2 {
		var err error
		if k, err = c.unit(2, a.sys, a.srid); err != nil {
			return store.Value{}, err
		}
	}
	return c.finite(f()*k, "")
}

// along returns the first argument, which has to be a line.
func (c *geoCall) along() (*geometry, error) {
	g, err := c.parsed(0)
	if err == nil && g.Type != geo.LineString {
		err = c.unexpected("LINESTRING", g.Type)
	}
	if err == nil {
		err = c.located(0, g)
	}
	return g, err
}

func geoAlong(repeated bool) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		g, err := c.along()
		if err != nil {
			return store.Value{}, err
		}
		part := c.float(1)
		if !(part >= 0 && part <= 1) {
			return store.Value{}, c.outOfRange("Distance")
		}
		length := g.sys.space.Length(&g.Geometry)
		n := 0
		list := g.sys.space.Along(g.Points, func() float64 {
			n++
			d := part * float64(n)
			if n > 1 && (!repeated || part == 0 || d > 1+1e-12) {
				return -1
			}
			return min(d, 1) * length
		})
		if repeated {
			return geometryValue(g.srid, &geo.Geometry{Type: geo.MultiPoint, Points: list}), nil
		}
		return store.BytesValue(geo.StoredPoint(g.srid, list[0])), nil
	}
}

func geoAt(c *geoCall) (store.Value, error) {
	g, err := c.along()
	if err != nil {
		return store.Value{}, err
	}
	d := c.float(1)
	if !(d >= 0 && d <= g.sys.space.Length(&g.Geometry)) {
		return store.Value{}, c.outOfRange("Distance")
	}
	n := 0
	list := g.sys.space.Along(g.Points, func() float64 {
		if n++; n > 1 {
			return -1
		}
		return d
	})
	return store.BytesValue(geo.StoredPoint(g.srid, list[0])), nil
}

func geoHash(c *geoCall) (store.Value, error) {
	var p geo.Point
	if len(c.args) == 2 {
		g, err := c.parsed(0)
		if c.maria && (err != nil || g.Type != geo.PointType) {
			return store.Value{}, invalidGeometry("ST_GeoHash")
		}
		if err != nil || g.Type != geo.PointType {
			return store.Value{}, mysql.NewError(erArgumentType, "Incorrect type for argument point in function "+c.name+".")
		}
		if !c.maria && g.srid != 0 && g.srid != 4326 {
			if _, known := c.systemOf(g.srid); !known {
				return store.Value{}, noSuchSystem(g.srid)
			}
			return store.Value{}, stated(3682, "22S00", "Function "+c.name+" is only defined for SRID 0 and SRID 4326.")
		}
		if err := c.located(0, g); err != nil {
			return store.Value{}, err
		}
		p = g.Points[0]
	} else {
		p = geo.Point{X: c.float(0), Y: c.float(1)}
	}
	n := c.whole(len(c.args) - 1)
	switch {
	case c.maria && !(math.Abs(p.X) <= 180):
		return store.Value{}, mysql.NewError(erOutsideRange, "Out of range error: Longitude should be [-180,180] in function ST_GeoHash.")
	case c.maria && !(math.Abs(p.Y) <= 90):
		return store.Value{}, mysql.NewError(erOutsideRange, "Out of range error: Latitude should be [-90,90] in function ST_GeoHash.")
	case c.maria && (n < 1 || n > 100):
		return store.Value{}, mysql.NewError(erOutsideRange, "Out of range error: max_length parameter should be an integer in the range [1, 100] in function ST_GeoHash.")
	case n < 1 || n > 100:
		return store.Value{}, c.outOfRange("max geohash length")
	case !(math.Abs(p.X) <= 180):
		return store.Value{}, c.outOfRange("longitude")
	case !(math.Abs(p.Y) <= 90):
		return store.Value{}, c.outOfRange("latitude")
	}
	return store.StringValue(geo.Geohash(p.X, p.Y, int(n))), nil
}

func (c *geoCall) unhash() (geo.Point, error) {
	s := c.args[0].String()
	p, ok := geo.Unhash(s)
	if !ok {
		name := c.name
		if name != "st_pointfromgeohash" && !c.maria {
			name = strings.ToUpper(name)
		}
		return p, mysql.NewError(erWrongForType, "Incorrect geohash value: '"+s+"' for function "+name)
	}
	return p, nil
}

func geoUnhash(latitude bool) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		p, err := c.unhash()
		if latitude {
			p.X = p.Y
		}
		return store.FloatValue(p.X), err
	}
}

func geoPointFromHash(c *geoCall) (store.Value, error) {
	srid, sys, err := c.system(1)
	if err != nil {
		return store.Value{}, err
	}
	p, err := c.unhash()
	if err != nil {
		return store.Value{}, err
	}
	g := geo.NewPoint(p)
	if err := c.inRange(sys, &g); err != nil {
		return store.Value{}, err
	}
	return store.BytesValue(geo.StoredPoint(srid, p)), nil
}

// The parts of a buffer strategy.
const (
	endRound = iota + 1
	endFlat
	joinRound
	joinMitre
	pointCircle
	pointSquare
)

var strategies = map[string]byte{"end_round": endRound, "end_flat": endFlat, "join_round": joinRound, "join_miter": joinMitre, "point_circle": pointCircle, "point_square": pointSquare}

func (c *geoCall) mostPoints() int {
	if c.env == nil || c.env.execution == nil {
		return defaultMostPoints
	}
	n, _ := c.env.session.number("max_points_in_geometry")
	return int(n)
}

func geoStrategy(c *geoCall) (store.Value, error) {
	kind := strategies[strings.ToLower(c.args[0].String())]
	without := kind == endFlat || kind == pointSquare
	if kind == 0 || without != (len(c.args) == 1) {
		return store.Value{}, c.wrongArguments()
	}
	n := 0.0
	if !without {
		if n = c.float(1); !(n > 0) {
			return store.Value{}, c.wrongArguments()
		}
		if limit := c.mostPoints(); n > float64(limit) && kind != joinMitre {
			return store.Value{}, mysql.NewError(erTooManyPoints, "Parameter points_per_circle exceeds the maximum number of points in a geometry ("+strconv.Itoa(limit)+") in function "+c.name+".")
		}
	}
	return store.BytesValue(string(append([]byte{kind, 0, 0, 0}, floatBytes(n)...))), nil
}

func geoBuffer(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	d := c.float(1)
	style := geo.DefaultStyle
	if c.maria {
		style = geo.Style{Join: 128, End: 128, Circle: 128}
	}
	if g.sys.Geographic && g.Type != geo.PointType {
		return store.Value{}, c.notFor(erNotGeographic, "geographic", "", g)
	}
	seen := [3]bool{}
	for _, v := range c.args[2:] {
		s := rawText(v)
		if len(s) != 12 || s[0] < endRound || s[0] > pointSquare || s[1]|s[2]|s[3] != 0 || seen[(s[0]-1)/2] || g.sys.Geographic {
			return store.Value{}, c.wrongArguments()
		}
		seen[(s[0]-1)/2] = true
		x := floatOf(s[4:])
		n := int(min(x, 1<<20))
		switch s[0] {
		case endRound:
			style.End = n
		case endFlat:
			style.Flat = true
		case joinRound:
			style.Join = n
		case joinMitre:
			style.Mitre = x
		case pointCircle:
			style.Circle = n
		case pointSquare:
			style.Square = true
		}
	}
	if math.IsNaN(d) || math.IsInf(d, 0) {
		return store.Value{}, c.wrongArguments()
	}
	if d == 0 || g.Empty() {
		return store.BytesValue(g.text), nil
	}
	areas := false
	g.Leaves(func(x geo.Geometry) { areas = areas || x.Type == geo.Polygon })
	if d < 0 && !areas {
		if !c.maria {
			return store.Value{}, c.wrongArguments()
		}
		return geometryValue(g.srid, &geo.Geometry{Type: geo.Collection}), nil
	}
	if g.sys.Geographic {
		out := g.sys.space.Around(g.Points[0], d)
		return geometryValue(g.srid, &out), nil
	}
	out, err := geo.Buffer(&g.Geometry, d, style, c.budget)
	if err != nil {
		return store.Value{}, c.calculated(err)
	}
	return c.computed(g.srid, &out), nil
}

// geoBoundary returns the ends of lines and the rings of polygons.
func geoBoundary(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	out := geo.Boundary(&g.Geometry)
	return geometryValue(g.srid, &out), nil
}

func geoOnSurface(c *geoCall) (store.Value, error) {
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	p, ok := geo.OnSurface(g.shape())
	if !ok {
		return store.Value{}, nil
	}
	return store.BytesValue(geo.StoredPoint(g.srid, p)), nil
}

func geoRelate(c *geoCall) (store.Value, error) {
	a, b, err := c.pair()
	if err != nil {
		return store.Value{}, err
	}
	pattern := strings.ToUpper(c.args[2].String())
	if len(pattern) != 9 || strings.Trim(pattern, "TF*012") != "" {
		return store.Value{}, nil
	}
	yes, err := geo.Matches(a.shape(), b.shape(), pattern, c.budget)
	return trueIf(yes), c.calculated(err)
}
