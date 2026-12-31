// Package geo is about geometries: how they are stored and written, what is measured on
// them, how they relate to each other, and how an index finds them.
//
// The stored form is MySQL's: 4 bytes SRID and the OGC WKB, all little-endian. In
// geographic systems x is the longitude and y the latitude, whatever the axis order of
// the system says; only the text and binary forms for users follow that.
package geo

import (
	"encoding/binary"
	"errors"
	"math"
	"slices"
)

type Type uint8

const (
	Any Type = iota // a column that takes all types
	PointType
	LineString
	Polygon
	MultiPoint
	MultiLineString
	MultiPolygon
	Collection
)

var typeNames = [...]string{"GEOMETRY", "POINT", "LINESTRING", "POLYGON", "MULTIPOINT", "MULTILINESTRING", "MULTIPOLYGON", "GEOMCOLLECTION"}

func (t Type) String() string { return typeNames[t] }

type Point struct{ X, Y float64 }

// Geometry is a parsed geometry. Points has the points of a point, a line and a
// multipoint, Rings those of a polygon and the lines of a multilinestring, Parts the
// members of a multipolygon and of a collection.
type Geometry struct {
	Type   Type
	Points []Point
	Rings  [][]Point
	Parts  []Geometry
}

// ErrData says that something is no geometry.
var ErrData = errors.New("invalid geometry")

const (
	maxDepth  = 200 // collections within collections
	pointSize = 25  // of a stored point
)

// SRID returns the reference system of a stored geometry.
func SRID(v string) uint32 {
	if len(v) < 4 {
		return 0
	}
	return uint32(v[0]) | uint32(v[1])<<8 | uint32(v[2])<<16 | uint32(v[3])<<24
}

// TypeOf returns the type of a stored geometry, Any if it is none.
func TypeOf(v string) Type {
	if len(v) < 9 || v[4] != 1 || v[5] == 0 || v[5] > 7 || v[6]|v[7]|v[8] != 0 {
		return Any
	}
	return Type(v[5])
}

// Is tells whether a geometry of type t can be where one of type want is asked for: the MULTI
// types are collections as well.
func (t Type) Is(want Type) bool {
	return want == Any || t == want || want == Collection && t >= MultiPoint
}

// PointOf returns the coordinates of a stored point.
func PointOf(v string) (Point, bool) {
	if len(v) != pointSize || TypeOf(v) != PointType {
		return Point{}, false
	}
	p := Point{float(v[9:]), float(v[17:])}
	return p, finite(p)
}

func float(s string) float64 {
	_ = s[7]
	return math.Float64frombits(uint64(s[0]) | uint64(s[1])<<8 | uint64(s[2])<<16 | uint64(s[3])<<24 |
		uint64(s[4])<<32 | uint64(s[5])<<40 | uint64(s[6])<<48 | uint64(s[7])<<56)
}

func finite(p Point) bool { return p.X-p.X == 0 && p.Y-p.Y == 0 }

// StoredPoint returns the stored form of a point.
func StoredPoint(srid uint32, p Point) string {
	var b [pointSize]byte
	binary.LittleEndian.PutUint32(b[:], srid)
	b[4], b[5] = 1, byte(PointType)
	binary.LittleEndian.PutUint64(b[9:], math.Float64bits(p.X))
	binary.LittleEndian.PutUint64(b[17:], math.Float64bits(p.Y))
	return string(b[:])
}

// WithSRID returns v with another reference system.
func WithSRID(v string, srid uint32) string {
	return string(binary.LittleEndian.AppendUint32(nil, srid)) + v[4:]
}

// Parse reads the stored form.
func Parse(v string) (srid uint32, g Geometry, err error) {
	if len(v) < 9 {
		return 0, g, ErrData
	}
	r := wkb{s: v[4:], little: true}
	g, ok := r.geometry(0)
	if !ok || r.s != "" {
		return SRID(v), Geometry{}, ErrData
	}
	return SRID(v), g, err
}

// Stored returns the stored form of g.
func Stored(srid uint32, g *Geometry) string {
	return string(AppendWKB(binary.LittleEndian.AppendUint32(make([]byte, 0, 4+g.size()), srid), g))
}

type wkb struct {
	s      string
	big    bool
	little bool // has to be, as in what is stored
}

func (r *wkb) uint() (uint32, bool) {
	if len(r.s) < 4 {
		return 0, false
	}
	b := r.s[:4]
	r.s = r.s[4:]
	if r.big {
		return uint32(b[3]) | uint32(b[2])<<8 | uint32(b[1])<<16 | uint32(b[0])<<24, true
	}
	return uint32(b[0]) | uint32(b[1])<<8 | uint32(b[2])<<16 | uint32(b[3])<<24, true
}

func (r *wkb) point() (p Point, ok bool) {
	if len(r.s) < 16 {
		return p, false
	}
	if r.big {
		p = Point{math.Float64frombits(binary.BigEndian.Uint64([]byte(r.s[:8]))), math.Float64frombits(binary.BigEndian.Uint64([]byte(r.s[8:16])))}
	} else {
		p = Point{float(r.s), float(r.s[8:])}
	}
	r.s = r.s[16:]
	return p, finite(p)
}

// count reads a number of things of which each needs at least size bytes.
func (r *wkb) count(size int) (int, bool) {
	n, ok := r.uint()
	return int(n), ok && int64(n)*int64(size) <= int64(len(r.s))
}

func (r *wkb) points() ([]Point, bool) {
	n, ok := r.count(16)
	if !ok {
		return nil, false
	}
	list := make([]Point, n)
	for i := range list {
		if list[i], ok = r.point(); !ok {
			return nil, false
		}
	}
	return list, true
}

func (r *wkb) header() (Type, bool) {
	if len(r.s) < 5 || r.s[0] > 1 || r.little && r.s[0] == 0 {
		return 0, false
	}
	r.big = r.s[0] == 0
	r.s = r.s[1:]
	t, ok := r.uint()
	return Type(t), ok && t >= 1 && t <= 7
}

func (r *wkb) geometry(depth int) (g Geometry, ok bool) {
	if g.Type, ok = r.header(); !ok || depth > maxDepth {
		return g, false
	}
	switch g.Type {
	case PointType:
		p, ok := r.point()
		g.Points = []Point{p}
		return g, ok
	case LineString:
		g.Points, ok = r.points()
		return g, ok && len(g.Points) >= 2
	case Polygon:
		n, ok := r.count(4)
		if !ok || n == 0 {
			return g, false
		}
		g.Rings = make([][]Point, n)
		for i := range g.Rings {
			if g.Rings[i], ok = r.points(); !ok || !closed(g.Rings[i]) {
				return g, false
			}
		}
		return g, true
	}
	n, ok := r.count(9)
	if !ok || n == 0 && g.Type != Collection {
		return g, false
	}
	for range n {
		big := r.big
		part, ok := r.geometry(depth + 1)
		if !ok || g.Type != Collection && part.Type != g.Type-3 {
			return g, false
		}
		r.big = big
		switch g.Type {
		case MultiPoint:
			g.Points = append(g.Points, part.Points[0])
		case MultiLineString:
			g.Rings = append(g.Rings, part.Points)
		default:
			g.Parts = append(g.Parts, part)
		}
	}
	return g, true
}

func closed(ring []Point) bool {
	return len(ring) >= 4 && ring[0] == ring[len(ring)-1]
}

// ParseWKB reads the OGC binary form, in both byte orders.
func ParseWKB(s string) (Geometry, error) {
	r := wkb{s: s}
	g, ok := r.geometry(0)
	if !ok || r.s != "" {
		return Geometry{}, ErrData
	}
	return g, nil
}

func (g *Geometry) size() int {
	switch g.Type {
	case PointType:
		return 21
	case LineString:
		return 9 + 16*len(g.Points)
	}
	n := 9 + 21*len(g.Points)
	for _, r := range g.Rings {
		if n += 4 + 16*len(r); g.Type == MultiLineString {
			n += 5
		}
	}
	for i := range g.Parts {
		n += g.Parts[i].size()
	}
	return n
}

// AppendWKB appends the OGC binary form of g in little-endian order.
func AppendWKB(b []byte, g *Geometry) []byte {
	b = appendHeader(b, g.Type)
	switch g.Type {
	case PointType:
		return appendPoint(b, g.Points[0])
	case LineString:
		return appendPoints(b, g.Points)
	case Polygon:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(g.Rings)))
		for _, r := range g.Rings {
			b = appendPoints(b, r)
		}
	case MultiPoint:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(g.Points)))
		for _, p := range g.Points {
			b = appendPoint(appendHeader(b, PointType), p)
		}
	case MultiLineString:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(g.Rings)))
		for _, r := range g.Rings {
			b = appendPoints(appendHeader(b, LineString), r)
		}
	default:
		b = binary.LittleEndian.AppendUint32(b, uint32(len(g.Parts)))
		for i := range g.Parts {
			b = AppendWKB(b, &g.Parts[i])
		}
	}
	return b
}

func appendHeader(b []byte, t Type) []byte { return append(b, 1, byte(t), 0, 0, 0) }

func appendPoint(b []byte, p Point) []byte {
	b = binary.LittleEndian.AppendUint64(b, math.Float64bits(p.X))
	return binary.LittleEndian.AppendUint64(b, math.Float64bits(p.Y))
}

func appendPoints(b []byte, list []Point) []byte {
	b = binary.LittleEndian.AppendUint32(b, uint32(len(list)))
	for _, p := range list {
		b = appendPoint(b, p)
	}
	return b
}

// NewPoint returns p as a geometry.
func NewPoint(p Point) Geometry { return Geometry{Type: PointType, Points: []Point{p}} }

// Empty reports whether g has no points.
func (g *Geometry) Empty() bool {
	for i := range g.Parts {
		if !g.Parts[i].Empty() {
			return false
		}
	}
	return len(g.Points) == 0 && len(g.Rings) == 0
}

// Dimension returns 0 for points, 1 for lines, 2 for areas, that of the largest member of
// a collection, and -1 if g is empty.
func (g *Geometry) Dimension() int {
	switch g.Type {
	case PointType, MultiPoint:
		return 0
	case LineString, MultiLineString:
		return 1
	case Polygon, MultiPolygon:
		return 2
	}
	d := -1
	for i := range g.Parts {
		d = max(d, g.Parts[i].Dimension())
	}
	return d
}

// Each calls f for all points, which it may change.
func (g *Geometry) Each(f func(*Point)) {
	for i := range g.Points {
		f(&g.Points[i])
	}
	for _, r := range g.Rings {
		for i := range r {
			f(&r[i])
		}
	}
	for i := range g.Parts {
		g.Parts[i].Each(f)
	}
}

// Clone returns a copy that shares nothing with g.
func (g *Geometry) Clone() Geometry {
	c := Geometry{Type: g.Type, Points: slices.Clone(g.Points), Rings: slices.Clone(g.Rings), Parts: slices.Clone(g.Parts)}
	for i, r := range c.Rings {
		c.Rings[i] = slices.Clone(r)
	}
	for i := range c.Parts {
		c.Parts[i] = c.Parts[i].Clone()
	}
	return c
}

// Swap exchanges x and y.
func (g *Geometry) Swap() {
	g.Each(func(p *Point) { p.X, p.Y = p.Y, p.X })
}

// NumPoints returns the number of all points.
func (g *Geometry) NumPoints() int {
	n := len(g.Points)
	for _, r := range g.Rings {
		n += len(r)
	}
	for i := range g.Parts {
		n += g.Parts[i].NumPoints()
	}
	return n
}

// Leaves calls f for the points, lines and polygons that g is made of.
func (g *Geometry) Leaves(f func(Geometry)) {
	switch g.Type {
	case PointType, LineString, Polygon:
		f(*g)
	case MultiPoint:
		for i := range g.Points {
			f(Geometry{Type: PointType, Points: g.Points[i : i+1 : i+1]})
		}
	case MultiLineString:
		for _, r := range g.Rings {
			f(Geometry{Type: LineString, Points: r})
		}
	default:
		for i := range g.Parts {
			g.Parts[i].Leaves(f)
		}
	}
}

// Len returns the number of members of a multi geometry or a collection, -1 for others.
func (g *Geometry) Len() int {
	switch g.Type {
	case MultiPoint:
		return len(g.Points)
	case MultiLineString:
		return len(g.Rings)
	case MultiPolygon, Collection:
		return len(g.Parts)
	}
	return -1
}

// Member returns member i of a multi geometry or a collection.
func (g *Geometry) Member(i int) Geometry {
	switch g.Type {
	case MultiPoint:
		return Geometry{Type: PointType, Points: g.Points[i : i+1 : i+1]}
	case MultiLineString:
		return Geometry{Type: LineString, Points: g.Rings[i]}
	}
	return g.Parts[i]
}

// Join puts geometries together as MySQL does it for results: one stays as it is, equal
// types give a multi geometry, others a collection.
func Join(list []Geometry) Geometry {
	if len(list) == 0 {
		return Geometry{Type: Collection}
	}
	t := list[0].Type
	for i := range list {
		if list[i].Type != t {
			return Geometry{Type: Collection, Parts: list}
		}
	}
	if len(list) == 1 {
		return list[0]
	}
	if t > Polygon {
		return Geometry{Type: Collection, Parts: list}
	}
	return Multi(t+3, list)
}

// Multi returns the multi geometry of type t with the members list.
func Multi(t Type, list []Geometry) Geometry {
	g := Geometry{Type: t}
	for i := range list {
		switch t {
		case MultiPoint:
			g.Points = append(g.Points, list[i].Points[0])
		case MultiLineString:
			g.Rings = append(g.Rings, list[i].Points)
		default:
			g.Parts = append(g.Parts, list[i])
		}
	}
	return g
}
