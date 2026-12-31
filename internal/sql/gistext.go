package sql

import (
	"encoding/binary"
	"fmt"
	"math"
	"regexp"
	"slices"
	"strconv"
	"strings"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/pingcap/tidb/pkg/parser/ast"
	pmysql "github.com/pingcap/tidb/pkg/parser/mysql"
	"github.com/pingcap/tidb/pkg/parser/types"

	"github.com/Percona-Lab/FunDB/internal/geo"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// This file converts geometries from and to texts, WKB and GeoJSON, and between the types.

func floatBytes(x float64) []byte {
	return binary.LittleEndian.AppendUint64(nil, math.Float64bits(x))
}

func floatOf(s string) float64 {
	return math.Float64frombits(binary.LittleEndian.Uint64([]byte(s[:8])))
}

const axisOrder = "axis-order"

// defaultMostPoints is the usual max_points_in_geometry.
const defaultMostPoints = 65536

// swaps reads the options in argument i, and tells whether the coordinates outside are in
// the other order than those that are stored.
func (c *geoCall) swaps(i int, sys *spatialSystem) (bool, error) {
	swapped := sys.swapped()
	if i >= len(c.args) {
		return swapped, nil
	}
	text := c.args[i].String()
	wrong := func(code uint16, text string) (bool, error) { return false, stated(code, "22023", text) }
	if text == "" {
		return swapped, nil
	}
	if strings.ContainsAny(text[:1], ",=") {
		return wrong(3561, "The options argument in function "+c.name+" starts with the invalid character '"+text[:1]+"'.")
	}
	if last := text[len(text)-1:]; strings.ContainsAny(last, ",=") {
		return wrong(3562, "The options argument in function "+c.name+" ends with the invalid character '"+last+"'.")
	}
	seen := false
	for pair := range strings.SplitSeq(text, ",") {
		key, value, ok := strings.Cut(pair, "=")
		key, value = strings.ToLower(strings.TrimSpace(key)), strings.TrimSpace(value)
		switch {
		case !ok || key == "" || value == "":
			return wrong(3560, "The string '"+strings.TrimSpace(pair)+"' is not a valid key = value pair in function "+c.name+".")
		case key != axisOrder:
			return wrong(3558, "Invalid option key '"+key+"' in function "+c.name+".")
		case seen:
			return wrong(3564, "Duplicate option key '"+key+"' in funtion '"+c.name+"'.") // as MySQL spells it
		}
		seen = true
		switch strings.ToLower(value) {
		case "long-lat":
			swapped = false
		case "lat-long":
			swapped = sys.Geographic
		case "srid-defined":
		default:
			return wrong(3559, "Invalid value '"+value+"' for option '"+key+"' in function '"+c.name+"'.")
		}
	}
	return swapped, nil
}

// read completes what a function has read from outside.
func (c *geoCall) read(g geo.Geometry, t geo.Type, what string) (store.Value, error) {
	if t != geo.Any && !g.Type.Is(t) && !c.maria {
		return store.Value{}, c.unexpected(what, g.Type)
	}
	srid, sys := uint32(0), noSystem
	if len(c.args) > 1 {
		var err error
		if srid, sys, err = c.system(1); err != nil {
			return store.Value{}, err
		}
	}
	swap, err := c.swaps(2, sys)
	if err != nil {
		return store.Value{}, err
	}
	if swap {
		g.Swap()
	}
	if err := c.inRange(sys, &g); err != nil {
		return store.Value{}, err
	}
	return geometryValue(srid, &g), nil
}

func geoFromText(t geo.Type) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		g, err := geo.ParseWKT(rawText(c.args[0]))
		if err != nil {
			return store.Value{}, c.invalid()
		}
		return c.read(g, t, "WKT")
	}
}

func geoFromWKB(t geo.Type) func(*geoCall) (store.Value, error) {
	return func(c *geoCall) (store.Value, error) {
		s := rawText(c.args[0])
		if c.maria {
			if _, _, err := geo.Parse(s); err == nil { // it is a geometry already
				if len(c.args) > 1 {
					srid, _, err := c.system(1)
					if err != nil {
						return store.Value{}, err
					}
					s = geo.WithSRID(s, srid)
				}
				return store.BytesValue(s), nil
			}
		}
		g, err := geo.ParseWKB(s)
		if err != nil {
			return store.Value{}, c.invalid()
		}
		return c.read(g, t, "WKB")
	}
}

// outward returns the first argument with the coordinates in the order for others.
func (c *geoCall) outward() (*geo.Geometry, error) {
	g, err := c.parsed(0) // the coordinates may be out of range
	if err != nil {
		return nil, err
	}
	sys := noSystem
	if !c.maria {
		var known bool
		if sys, known = c.systemOf(g.srid); !known {
			sys = noSystem
			c.env.warn("Warning", 3565, fmt.Sprintf("There's no spatial reference system with SRID %d. The axis order is unknown.", g.srid))
		}
	}
	swap, err := c.swaps(1, sys)
	if err != nil {
		return nil, err
	}
	if !swap {
		return &g.Geometry, nil
	}
	out := g.Clone()
	out.Swap()
	return &out, nil
}

// multipoint finds the points of a MULTIPOINT, around which MariaDB writes no brackets.
var (
	multipoint = regexp.MustCompile(`MULTIPOINT\([^A-Z]*`)
	brackets   = strings.NewReplacer("),(", ",", "((", "(", "))", ")")
)

// mariaWKT returns the text of a geometry as MariaDB writes it.
func mariaWKT(g *geo.Geometry) string {
	s := geo.WKT(g)
	if !strings.Contains(s, "MULTIPOINT(") {
		return s
	}
	return multipoint.ReplaceAllStringFunc(s, func(m string) string {
		end := strings.Index(m, "))") + 2
		return brackets.Replace(m[:end]) + m[end:]
	})
}

func geoAsText(c *geoCall) (store.Value, error) {
	g, err := c.outward()
	if err != nil {
		return store.Value{}, err
	}
	if c.maria {
		return store.StringValue(mariaWKT(g)), nil
	}
	return store.StringValue(geo.WKT(g)), nil
}

func geoAsBinary(c *geoCall) (store.Value, error) {
	g, err := c.outward()
	if err != nil {
		return store.Value{}, err
	}
	return store.BytesValue(string(geo.AppendWKB(nil, g))), nil
}

// The options of ST_AsGeoJSON.
const (
	jsonBox = 1 << iota
	jsonShortCRS
	jsonLongCRS
)

var jsonNames = [...]string{"", "Point", "LineString", "Polygon", "MultiPoint", "MultiLineString", "MultiPolygon", "GeometryCollection"}

// jsonWriter writes geometries as GeoJSON, in the order in which both servers show the
// members.
type jsonWriter struct {
	b      []byte
	digits int64
	number func([]byte, float64) []byte
}

func (w *jsonWriter) coordinate(x float64) {
	if w.digits < 300 {
		if k := math.Pow10(int(w.digits)); !math.IsInf(x*k, 0) {
			x = math.Round(x*k) / k
		}
	}
	w.b = w.number(w.b, x)
}

func (w *jsonWriter) point(p geo.Point) {
	w.b = append(w.b, '[')
	w.coordinate(p.X)
	w.b = append(w.b, ", "...)
	w.coordinate(p.Y)
	w.b = append(w.b, ']')
}

func writeList[T any](w *jsonWriter, list []T, f func(T)) {
	w.b = append(w.b, '[')
	for i, x := range list {
		if i > 0 {
			w.b = append(w.b, ", "...)
		}
		f(x)
	}
	w.b = append(w.b, ']')
}

func (w *jsonWriter) line(list []geo.Point) { writeList(w, list, w.point) }

func (w *jsonWriter) geometry(g *geo.Geometry, crs string, boxes bool) {
	w.b = append(w.b, '{')
	if crs != "" {
		w.b = append(w.b, `"crs": {"type": "name", "properties": {"name": "`+crs+`"}}, `...)
	}
	if box, ok := geo.Plane.BoxOf(g); ok && boxes {
		w.b = append(w.b, `"bbox": [`...)
		for i, x := range []float64{box.MinX, box.MinY, box.MaxX, box.MaxY} {
			if i > 0 {
				w.b = append(w.b, ", "...)
			}
			w.coordinate(x)
		}
		w.b = append(w.b, "], "...)
	}
	w.b = append(w.b, `"type": "`+jsonNames[g.Type]+`", "`...)
	if g.Type == geo.Collection {
		w.b = append(w.b, `geometries": `...)
		writeList(w, g.Parts, func(x geo.Geometry) { w.geometry(&x, "", boxes) })
	} else {
		w.b = append(w.b, `coordinates": `...)
		switch g.Type {
		case geo.PointType:
			w.point(g.Points[0])
		case geo.LineString, geo.MultiPoint:
			w.line(g.Points)
		case geo.Polygon, geo.MultiLineString:
			writeList(w, g.Rings, w.line)
		case geo.MultiPolygon:
			writeList(w, g.Parts, func(x geo.Geometry) { writeList(w, x.Rings, w.line) })
		}
	}
	w.b = append(w.b, '}')
}

// geometryJSON is the document that a geometry becomes as a part of others. MySQL 8.0
// leaves out the system.
func geometryJSON(v string, mode store.Compat) (any, error) {
	srid, g, err := geo.Parse(v)
	if err != nil {
		return nil, invalidGeometry("json")
	}
	w := &jsonWriter{digits: math.MaxInt64, number: mysqlNumber}
	crs := "urn:ogc:def:crs:EPSG::" + itoa(int(srid))
	if mode == store.MySQL80 {
		crs = ""
	} else if srid == 0 {
		crs = "urn:ogc:def:crs:MySQL::0"
	}
	w.geometry(&g, crs, false)
	doc, e := parseJSON(string(w.b))
	if e != nil {
		return nil, invalidGeometry("json")
	}
	return doc, nil
}

func mysqlNumber(b []byte, x float64) []byte { return append(b, jsonFloatText(x)...) }

func mariaNumber(b []byte, x float64) []byte { return geo.AppendNumber(b, x) }

func geoAsJSON(c *geoCall) (store.Value, error) {
	g, err := c.parsed(0)
	if err != nil {
		if !c.maria {
			err = mysql.NewError(erArgumentType, "Incorrect type for argument geometry in function "+c.name+".")
		}
		return store.Value{}, err
	}
	organization, id := "EPSG", g.srid // what MySQL says of a system that does not exist
	if !c.maria {
		if sys, known := c.systemOf(g.srid); known && sys.Organization != "" {
			organization, id = sys.Organization, sys.OrganizationID
		} else if known {
			organization = "MySQL"
		}
	}
	digits, options := int64(math.MaxInt64), int64(0)
	if len(c.args) > 1 {
		if digits = c.whole(1); digits < 0 {
			if !c.maria {
				return store.Value{}, mysql.NewError(erWrongForType, "Incorrect max decimal digits value: '"+c.args[1].String()+"' for function "+c.name)
			}
			digits = math.MaxInt64
		}
	}
	if len(c.args) > 2 {
		if options = c.whole(2); !c.maria && (options < 0 || options > jsonBox|jsonShortCRS|jsonLongCRS) {
			return store.Value{}, mysql.NewError(erWrongForType, "Incorrect options value: '"+c.args[2].String()+"' for function "+c.name)
		}
	}
	w := &jsonWriter{digits: digits, number: mysqlNumber}
	crs := ""
	if c.maria {
		w.number = mariaNumber
	} else if g.srid != 0 && options&(jsonShortCRS|jsonLongCRS) != 0 {
		crs = organization + ":" + strconv.FormatUint(uint64(id), 10)
		if options&jsonLongCRS != 0 {
			crs = "urn:ogc:def:crs:" + organization + "::" + strconv.FormatUint(uint64(id), 10)
		}
	}
	w.geometry(&g.Geometry, crs, options&jsonBox != 0)
	if c.maria {
		return store.StringValue(string(w.b)), nil
	}
	return store.Value{K: store.JSON, S: string(w.b)}, nil
}

// jsonReader reads GeoJSON.
type jsonReader struct {
	c     *geoCall
	flat  bool // more than two coordinates are allowed
	srid  int64
	found bool // a system
}

// failed complains about the document. MariaDB only warns.
func (r *jsonReader) failed(code uint16, more string) error {
	c := r.c
	if c.maria {
		if c.env != nil && c.env.execution != nil {
			c.env.warn("Warning", 4048, "Incorrect GeoJSON format specified for st_geomfromgeojson function.")
		}
		return errNothing
	}
	return mysql.NewError(code, "Invalid GeoJSON data provided to function "+c.name+more)
}

const (
	erJSONMissing    = 3070
	erJSONMemberType = 3071
	erJSONShape      = 3072
	erJSONDimensions = 3073
)

// is compares the names of types, in which case counts for MySQL.
func (r *jsonReader) is(name, known string) bool {
	return name == known || r.c.maria && strings.EqualFold(name, known)
}

func (r *jsonReader) bad() error { return r.failed(erJSONShape, "") }

func (r *jsonReader) member(o jsonObject, name string) (any, error) {
	for _, m := range o {
		if strings.EqualFold(m.key, name) {
			return m.val, nil
		}
	}
	return nil, r.failed(erJSONMissing, ": Missing required member '"+name+"'")
}

func (r *jsonReader) must(name, kind string) error {
	return r.failed(erJSONMemberType, ": Member '"+name+"' must be of type '"+kind+"'")
}

func (r *jsonReader) array(o jsonObject, name string) ([]any, error) {
	v, err := r.member(o, name)
	if err != nil {
		return nil, err
	}
	list, ok := v.([]any)
	if !ok {
		return nil, r.must(name, "array")
	}
	return list, nil
}

func (r *jsonReader) point(v any) (p geo.Point, err error) {
	list, ok := v.([]any)
	if !ok || len(list) < 2 {
		return p, r.bad()
	}
	if len(list) > 2 && !r.flat {
		if r.c.maria {
			return p, invalidGeometry("ST_GeomFromGeoJSON")
		}
		return p, mysql.NewError(erJSONDimensions, "Unsupported number of coordinate dimensions in function "+r.c.name+": Found "+itoa(len(list))+", expected 2")
	}
	for i, x := range list {
		switch x.(type) {
		case int64, uint64, float64, store.Value:
		default:
			return p, r.must("array coordinate", "number")
		}
		if f := jsonNumeric(x).Float(); i == 0 {
			p.X = f
		} else if i == 1 {
			p.Y = f
		}
	}
	return p, nil
}

func (r *jsonReader) points(v any, least int) ([]geo.Point, error) {
	list, ok := v.([]any)
	if !ok || len(list) < least {
		return nil, r.bad()
	}
	out := make([]geo.Point, len(list))
	for i, x := range list {
		var err error
		if out[i], err = r.point(x); err != nil {
			return nil, err
		}
	}
	return out, nil
}

func (r *jsonReader) lines(v any, rings bool) ([][]geo.Point, error) {
	list, ok := v.([]any)
	if !ok || len(list) == 0 {
		return nil, r.bad()
	}
	out := make([][]geo.Point, len(list))
	least := 2
	if rings {
		least = 4
	}
	for i, x := range list {
		var err error
		if out[i], err = r.points(x, least); err != nil {
			return nil, err
		}
		if rings && !isClosed(out[i]) {
			return nil, r.bad()
		}
	}
	return out, nil
}

// geometry reads a value. ok is false for a feature without a geometry.
func (r *jsonReader) geometry(v any, inside bool) (g geo.Geometry, ok bool, err error) {
	o, isObject := v.(jsonObject)
	if !isObject {
		return g, false, r.bad()
	}
	t, err := r.member(o, "type")
	if err != nil {
		return g, false, err
	}
	name, isText := t.(string)
	if !isText {
		return g, false, r.must("type", "string")
	}
	if !r.c.maria {
		if err := r.system(o); err != nil {
			return g, false, err
		}
	}
	switch {
	case r.is(name, "Feature") && !inside:
		x, err := r.member(o, "geometry")
		if err != nil {
			return g, false, err
		}
		if !r.c.maria {
			p, err := r.member(o, "properties")
			if err != nil {
				return g, false, err
			}
			if _, isObject := p.(jsonObject); p != nil && !isObject {
				return g, false, r.must("properties", "object")
			}
		}
		if x == nil {
			return g, false, nil
		}
		return r.geometry(x, true)
	case r.is(name, "FeatureCollection") && !inside:
		list, err := r.array(o, "features")
		if err != nil {
			return g, false, err
		}
		g.Type = geo.Collection
		for _, x := range list {
			part, ok, err := r.geometry(x, false)
			if err != nil {
				return g, false, err
			}
			if ok {
				g.Parts = append(g.Parts, part)
			}
		}
		return g, true, nil
	case r.is(name, "GeometryCollection"):
		list, err := r.array(o, "geometries")
		if err != nil {
			return g, false, err
		}
		g.Type = geo.Collection
		for _, x := range list {
			part, _, err := r.geometry(x, true)
			if err != nil {
				return g, false, err
			}
			g.Parts = append(g.Parts, part)
		}
		return g, true, nil
	}
	for i, known := range jsonNames {
		if i > 0 && r.is(name, known) {
			g.Type = geo.Type(i)
		}
	}
	if g.Type == geo.Any {
		return g, false, r.bad()
	}
	list, err := r.array(o, "coordinates")
	if err != nil {
		return g, false, err
	}
	switch g.Type {
	case geo.PointType:
		var p geo.Point
		p, err = r.point(list)
		g.Points = []geo.Point{p}
	case geo.LineString:
		g.Points, err = r.points(list, 2)
	case geo.MultiPoint:
		g.Points, err = r.points(list, 1)
	case geo.MultiLineString:
		g.Rings, err = r.lines(list, false)
	case geo.Polygon:
		g.Rings, err = r.lines(list, true)
	case geo.MultiPolygon:
		if len(list) == 0 {
			return g, false, r.bad()
		}
		for _, x := range list {
			rings, err := r.lines(x, true)
			if err != nil {
				return g, false, err
			}
			g.Parts = append(g.Parts, geo.Geometry{Type: geo.Polygon, Rings: rings})
		}
	}
	return g, err == nil, err
}

var systemName = regexp.MustCompile(`(?i)^(?:urn:ogc:def:crs:EPSG:[^:]*:|EPSG:)(\d{1,10})$`)

// system reads the member crs, which is not allowed to change.
func (r *jsonReader) system(o jsonObject) error {
	i, has := o.find("crs")
	if !has || o[i].val == nil {
		return nil
	}
	crs, isObject := o[i].val.(jsonObject)
	if !isObject {
		return r.must("crs", "object")
	}
	t, err := r.member(crs, "type")
	if err != nil {
		return err
	}
	kind, isText := t.(string)
	if !isText {
		return r.must("type", "string")
	}
	p, err := r.member(crs, "properties")
	if err != nil {
		return err
	}
	properties, isObject := p.(jsonObject)
	if !isObject {
		return r.must("properties", "object")
	}
	if !strings.EqualFold(kind, "name") {
		return r.bad()
	}
	n, err := r.member(properties, "name")
	if err != nil {
		return err
	}
	name, isText := n.(string)
	if !isText {
		return r.must("name", "string")
	}
	srid := int64(-1)
	if m := systemName.FindStringSubmatch(name); m != nil {
		srid, _ = strconv.ParseInt(m[1], 10, 64)
	} else if strings.EqualFold(name, "urn:ogc:def:crs:OGC:1.3:CRS84") {
		srid = 4326
	}
	if srid <= 0 || r.found && srid != r.srid {
		return r.bad()
	}
	r.srid, r.found = srid, true
	return nil
}

func geoFromJSON(c *geoCall) (store.Value, error) {
	v := c.args[0]
	if v.K != store.String && v.K != store.JSON && !(c.maria && v.K == store.Bytes) {
		return store.Value{}, mysql.NewError(erArgumentType, "Incorrect type for argument geojson in function "+c.name+".")
	}
	if c.maria {
		if f := faultOf(v.String()); f != nil {
			(&nodeCall{name: "st_geomfromgeojson", env: c.env}).complain("Warning", 0, f)
			return store.Value{}, nil
		}
	}
	doc, e := parseJSON(v.String())
	if e != nil {
		return store.Value{}, mysql.NewError(erInvalidJSONArgument, "Invalid JSON text in argument 1 to function "+c.name+": \""+e.text+"\" at position "+strconv.Itoa(e.at)+".")
	}
	r := &jsonReader{c: c, flat: c.maria}
	if len(c.args) > 1 {
		n := c.whole(1)
		if n < 1 || n > 4 {
			name := c.name
			if c.maria {
				name = "ST_GeomFromGeoJSON"
			}
			return store.Value{}, mysql.NewError(erWrongForType, "Incorrect option value: '"+c.args[1].String()+"' for function "+name)
		}
		r.flat = n > 1
	}
	if doc == nil && !c.maria {
		return store.Value{}, nil
	}
	g, ok, err := r.geometry(doc, false)
	if err != nil || !ok {
		return store.Value{}, err
	}
	srid, sys := uint32(4326), noSystem
	switch {
	case len(c.args) > 2:
		if srid, sys, err = c.system(2); err != nil {
			return store.Value{}, err
		}
	case c.maria:
		srid = 0
	default:
		if r.found {
			srid = uint32(r.srid)
		}
		if sys, ok = c.systemOf(srid); !ok {
			return store.Value{}, noSuchSystem(srid)
		}
	}
	if err := c.inRange(sys, &g); err != nil {
		return store.Value{}, err
	}
	return geometryValue(srid, &g), nil
}

// castNames are what MySQL calls the functions behind CAST.
var castNames = [...]string{"cast_as_geometry", "cast_as_point", "cast_as_linestring", "cast_as_polygon", "cast_as_multipoint", "cast_as_multilinestring", "cast_as_multipolygon", "cast_as_geometrycollection"}

// castGeometry is CAST(v AS type).
func castGeometry(e *env, catalog *store.Catalog, v store.Value, to geo.Type) (store.Value, error) {
	c := &geoCall{name: castNames[to], catalog: catalog, args: []store.Value{v}, last: make([]pointerToGeometry, 1), env: e}
	g, err := c.geometry(0)
	if err != nil {
		return store.Value{}, err
	}
	if g.Type == to || to == geo.Any {
		if to != geo.Polygon && to != geo.MultiPolygon {
			return v, nil
		}
	}
	names := shapeNames
	no := func() error {
		return stated(4032, "22S01", "Invalid cast from "+names[g.Type]+" to "+names[to]+".")
	}
	space := g.sys.space
	// ring makes a polygon of one ring that a line is.
	ring := func(l []geo.Point) ([]geo.Point, error) {
		if len(l) < 4 || !isClosed(l) {
			return nil, no()
		}
		if !space.Counterclockwise(l) {
			return nil, stated(4033, "22S04", "Invalid cast from "+names[g.Type]+" to "+names[to]+". A polygon ring is in the wrong direction.")
		}
		return l, nil
	}
	oriented := func(x geo.Geometry) geo.Geometry {
		x = x.Clone()
		space.Orient(&x)
		return x
	}
	// all returns the members of a collection if they are of one type.
	all := func(t geo.Type) ([]geo.Geometry, bool) {
		if g.Type != geo.Collection || len(g.Parts) == 0 {
			return nil, false
		}
		for _, x := range g.Parts {
			if x.Type != t {
				return nil, false
			}
		}
		return g.Parts, true
	}
	var out geo.Geometry
	single := to < geo.MultiPoint
	if members, ok := all(to); ok && single {
		if len(members) != 1 {
			return store.Value{}, no()
		}
		out = members[0]
		if to == geo.Polygon {
			out = oriented(out)
		}
		return geometryValue(g.srid, &out), nil
	}
	switch to {
	case geo.PointType:
		if g.Type != geo.MultiPoint || len(g.Points) != 1 {
			return store.Value{}, no()
		}
		out = geo.NewPoint(g.Points[0])
	case geo.LineString:
		out.Type = to
		switch {
		case g.Type == geo.Polygon && len(g.Rings) == 1:
			p := oriented(g.Geometry)
			out.Points = p.Rings[0]
		case g.Type == geo.MultiPoint && len(g.Points) > 1:
			out.Points = g.Points
		case g.Type == geo.MultiLineString && len(g.Rings) == 1:
			out.Points = g.Rings[0]
		default:
			return store.Value{}, no()
		}
	case geo.Polygon:
		out.Type = to
		switch {
		case g.Type == geo.Polygon:
			out = oriented(g.Geometry)
		case g.Type == geo.LineString:
			l, err := ring(g.Points)
			if err != nil {
				return store.Value{}, err
			}
			out.Rings = [][]geo.Point{l}
		case g.Type == geo.MultiLineString:
			for i, l := range g.Rings {
				if len(l) < 4 || !isClosed(l) {
					return store.Value{}, stated(4032, "22S01", "Invalid cast from LINESTRING to POLYGON.")
				}
				if space.Counterclockwise(l) != (i == 0) {
					return store.Value{}, stated(4033, "22S04", "Invalid cast from "+names[g.Type]+" to POLYGON. A polygon ring is in the wrong direction.")
				}
				out.Rings = append(out.Rings, l)
			}
		case g.Type == geo.MultiPolygon && len(g.Parts) == 1:
			out = oriented(g.Parts[0])
		default:
			return store.Value{}, no()
		}
	case geo.MultiPoint:
		if members, ok := all(geo.PointType); ok {
			out = geo.Multi(to, members)
		} else if g.Type == geo.PointType || g.Type == geo.LineString {
			out = geo.Geometry{Type: to, Points: g.Points}
		} else {
			return store.Value{}, no()
		}
	case geo.MultiLineString:
		out.Type = to
		if members, ok := all(geo.LineString); ok {
			out = geo.Multi(to, members)
			break
		}
		switch g.Type {
		case geo.LineString:
			out.Rings = [][]geo.Point{g.Points}
		case geo.Polygon:
			p := oriented(g.Geometry)
			out.Rings = p.Rings
		case geo.MultiPolygon:
			p := oriented(g.Geometry)
			for _, x := range p.Parts {
				if len(x.Rings) > 1 {
					return store.Value{}, no()
				}
				out.Rings = append(out.Rings, x.Rings[0])
			}
		default:
			return store.Value{}, no()
		}
	case geo.MultiPolygon:
		if members, ok := all(geo.Polygon); ok {
			out = oriented(geo.Multi(to, members))
			break
		}
		out.Type = to
		switch g.Type {
		case geo.MultiPolygon:
			out = oriented(g.Geometry)
		case geo.Polygon:
			out.Parts = []geo.Geometry{oriented(g.Geometry)}
		case geo.MultiLineString:
			for _, l := range g.Rings {
				r, err := ring(l)
				if err != nil {
					return store.Value{}, err
				}
				out.Parts = append(out.Parts, geo.Geometry{Type: geo.Polygon, Rings: [][]geo.Point{r}})
			}
		default:
			return store.Value{}, no()
		}
	default: // a collection
		out.Type = to
		if g.Type < geo.MultiPoint {
			out.Parts = []geo.Geometry{oriented(g.Geometry)}
			break
		}
		for i := range g.Len() {
			out.Parts = append(out.Parts, oriented(g.Member(i)))
		}
	}
	return geometryValue(g.srid, &out), nil
}

// geometryCast compiles CAST to a geometry, and that of a geometry to other types where it
// is not one of bytes. It returns nothing for others.
func (s *scope) geometryCast(e *expr, t *types.FieldType) (*expr, error) {
	maria, catalog := s.session.maria(), s.catalog
	if t.GetType() == pmysql.TypeGeometry {
		to := shapeOf(t)
		if maria {
			return nil, stated(4162, "HY000", "Operator does not exist: 'CAST(expr AS "+strings.ToLower(shapeNames[to])+")'")
		}
		return applyIn(geometryOf(to), true, []*expr{e}, func(e *env, a []store.Value) (store.Value, error) {
			return castGeometry(e, catalog, a[0], to)
		}), nil
	}
	if !e.isGeometry() || maria {
		return nil, nil
	}
	switch t.GetType() {
	case pmysql.TypeJSON:
		mode := s.session.compat
		return apply(jsonType, true, []*expr{e}, func(a []store.Value) (store.Value, error) {
			doc, err := geometryJSON(a[0].S, mode)
			if err != nil {
				return store.Value{}, err
			}
			return jsonValue(doc), nil
		}), nil
	case pmysql.TypeLonglong:
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "cast_as_signed")
	case pmysql.TypeDate, pmysql.TypeDatetime, pmysql.TypeDuration:
		kind := map[byte]string{pmysql.TypeDate: "Truncated incorrect date", pmysql.TypeDuration: "Truncated incorrect time", pmysql.TypeDatetime: "Incorrect datetime"}[t.GetType()]
		return applyIn(typ{kind: columnType(&store.Column{Type: columnTypes[t.GetType()]}).kind}, true, []*expr{e}, func(e *env, a []store.Value) (store.Value, error) {
			return store.Value{}, e.conversion(kind + " value: '" + inWarning(a[0]) + "'")
		}), nil
	case pmysql.TypeYear:
		return nil, mysql.NewDefaultError(mysql.ER_WRONG_ARGUMENTS, "cast_as_year")
	}
	return nil, nil
}

// jsonMember returns v, which e has given, as a member of a document. A geometry is GeoJSON
// there for MySQL.
func (s *Session) jsonMember(e *expr, v store.Value) (any, error) {
	if !v.IsNull() && e != nil && e.isGeometry() && !s.maria() {
		return geometryJSON(v.S, s.compat)
	}
	if e != nil && (v.K == store.Bytes || e.width == store.BitType && v.IsInteger()) {
		s := v.S
		if v.IsInteger() {
			b := binary.BigEndian.AppendUint64(nil, v.N)
			s = string(b[8-max(e.length+7, 8)/8:])
		}
		return "base64:type" + strconv.Itoa(binaryType(e.typ)) + ":" + inLines(s), nil
	}
	return jsonItem(v)
}

// collectMark is the separator of the GROUP_CONCAT that ST_COLLECT is to the parser.
const collectMark = "\x07"

// collects tells whether args are those of that GROUP_CONCAT.
func collects(args []ast.ExprNode) bool {
	if len(args) != 2 {
		return false
	}
	v, isValue := args[1].(ast.ValueExpr)
	return isValue && v.GetString() == collectMark
}

// hasCollect tells whether ST_COLLECT is in a query, which the parser takes for an ordinary
// function.
func hasCollect(query string) bool {
	const name = "st_collect"
	for at := 0; ; at++ {
		i := strings.IndexByte(query[at:], '_')
		if i < 0 {
			return false
		}
		if at += i; at >= 2 && at+8 <= len(query) && strings.EqualFold(query[at-2:at+8], name) {
			return true
		}
	}
}

// collectCuts makes ST_COLLECT something that the parser takes for an aggregate function.
func (t tokens) collectCuts() (cuts []cut) {
	for i := range t.list {
		if !t.at(i, "ST_COLLECT", "(") || t.at(i-1, ".") {
			continue
		}
		if end := t.closing(i + 1); end < len(t.list) {
			cuts = append(cuts, cut{t.start(i), t.after(i), "GROUP_CONCAT"}, cut{t.start(end), t.start(end), " SEPARATOR '" + collectMark + "'"})
		}
	}
	return cuts
}

// showCollect undoes that in a text to be shown.
func showCollect(text string) string {
	if !strings.Contains(text, collectMark) && !strings.Contains(text, jsonMark) && !strings.Contains(text, valueMark) && !strings.Contains(text, isJSONMark) {
		return text
	}
	var toks []token
	l := &lexer{text: text}
	for t := l.next(); t.kind != 0; t = l.next() {
		toks = append(toks, t)
	}
	var open []int
	var cuts []cut
	for i, t := range toks {
		switch {
		case t.kind == 's' && strings.Contains(t.text, isJSONMark):
			cuts = append(cuts, showIsJSON(toks, i))
		case t.kind == 'c' && t.text == "(":
			open = append(open, i)
		case t.kind == 'c' && t.text == ")" && len(open) > 0:
			from := open[len(open)-1]
			open = open[:len(open)-1]
			if i > 2 && from > 0 && toks[i-1].kind == 's' && strings.Contains(toks[i-1].text, jsonMark) && toks[i-2].is("SEPARATOR") {
				limit := ""
				if offset, count, _, limited := limitOf(strings.Trim(toks[i-1].text, "'")); limited {
					limit = fmt.Sprintf(" limit %d,%d", offset, count)
				}
				cuts = append(cuts, cut{toks[from-1].at, toks[from].at, "json_arrayagg"}, cut{toks[i-2].at - 1, t.at, limit})
			}
			if i > 3 && toks[i-1].kind == 's' {
				comma := i - 2
				if toks[comma].text != "," {
					comma-- // before _utf8mb4
				}
				if options, found := shownValue(toks[i-1].text); found {
					for before := comma - 2; before > from && before >= comma-3; before-- {
						if toks[before].text == "," {
							cuts = append(cuts, cut{toks[before].at, toks[before+1].at, ", "}) // MySQL does so here
						}
					}
					cuts = append(cuts, cut{toks[comma].at, t.at, " " + options})
				}
			}
			if i > 2 && from > 0 && toks[i-1].kind == 's' && strings.Contains(toks[i-1].text, collectMark) && toks[i-2].is("SEPARATOR") {
				cuts = append(cuts, cut{toks[from-1].at, toks[from].at, "st_collect"}, cut{toks[i-2].at - 1, t.at, ""})
			}
		}
	}
	slices.SortFunc(cuts, func(a, b cut) int { return a.from - b.from })
	for _, c := range slices.Backward(cuts) {
		text = text[:c.from] + c.text + text[c.to:]
	}
	return text
}

func (s *scope) collect(args []*expr, distinct bool) (*aggregate, typ) {
	return &aggregate{kind: aggCollect, arg: args[0], args: args[:1], distinct: distinct, maria: s.session.maria()}, geometryOf(geo.Any)
}

// collect adds a geometry to ST_Collect. What is wrong with it makes the result NULL in
// MariaDB, where only different SRIDs are an error.
func (t *total) collect(v string, maria bool) error {
	if _, _, err := geo.Parse(v); err != nil {
		if maria {
			t.enough = -1
			return nil
		}
		return invalidGeometry("st_collect")
	}
	return t.gather([]part{{text: v}}, maria)
}

// gather adds geometries that are valid, after those that are there.
func (t *total) gather(parts []part, maria bool) error {
	if len(t.parts) > 0 && len(parts) > 0 {
		if a, b := geo.SRID(t.parts[0].text), geo.SRID(parts[0].text); a != b {
			text := fmt.Sprintf("Arguments to function st_collect contains geometries with different SRIDs: %d and %d. All geometries must have the same SRID.", a, b)
			if maria {
				return mysql.NewError(4215, strings.Replace(text, "st_collect", "st_collect(", 1))
			}
			return stated(4034, "22S05", text)
		}
	}
	t.parts = append(t.parts, parts...)
	return nil
}

func (t *total) collected(x *execution) store.Value {
	if len(t.parts) == 0 || t.enough < 0 {
		return store.Value{}
	}
	srid, kind := geo.SRID(t.parts[0].text), geo.TypeOf(t.parts[0].text)
	list := make([]geo.Geometry, len(t.parts))
	for i, p := range t.parts {
		if _, list[i], _ = geo.Parse(p.text); list[i].Type != kind {
			kind = geo.Any
		}
	}
	out := geo.Geometry{Type: geo.Collection, Parts: list}
	if kind >= geo.PointType && kind <= geo.Polygon {
		out = geo.Multi(kind+3, list)
	}
	if x != nil && !x.session.maria() {
		if sys, ok := systemOf(x.session.systems(), srid); ok {
			sys.space.Orient(&out)
		}
	}
	return geometryValue(srid, &out)
}

// mariaGeometryCuts makes what only MariaDB writes about geometry readable for the parser:
// REF_SYSTEM_ID=n behind a type, and SRID(g), whose name is a word of its own there.
func (t tokens) mariaGeometryCuts() (cuts []cut) {
	for i := range t.list {
		if t.at(i, "REF_SYSTEM_ID", "=") && t.isCount(i+2) && (t.at(0, "CREATE") || t.at(0, "ALTER")) {
			cuts = append(cuts, cut{t.start(i), t.after(i + 1), "SRID "})
		} else if t.at(i, "SRID", "(") && !t.at(i-1, ".") {
			cuts = append(cuts, cut{t.start(i), t.after(i), "ST_SRID"})
		}
	}
	return cuts
}
