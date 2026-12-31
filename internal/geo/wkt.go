package geo

import (
	"math"
	"strconv"
	"strings"
)

// This file is about the OGC text form.

type wkt struct {
	s  string
	ok bool
}

func (r *wkt) space() {
	r.s = strings.TrimLeft(r.s, " \t\n\v\f\r")
}

func (r *wkt) word() string {
	r.space()
	i := 0
	for i < len(r.s) && (r.s[i]|0x20 >= 'a' && r.s[i]|0x20 <= 'z') {
		i++
	}
	w := r.s[:i]
	r.s = r.s[i:]
	return strings.ToUpper(w)
}

func (r *wkt) accept(c byte) bool {
	r.space()
	if r.s != "" && r.s[0] == c {
		r.s = r.s[1:]
		return true
	}
	return false
}

func (r *wkt) expect(c byte) {
	if !r.accept(c) {
		r.ok = false
	}
}

func (r *wkt) number() float64 {
	r.space()
	i := 0
	for i < len(r.s) && (r.s[i] >= '0' && r.s[i] <= '9' || strings.IndexByte("+-.eE", r.s[i]) >= 0) {
		i++
	}
	x, err := strconv.ParseFloat(r.s[:i], 64)
	if err != nil && (i == 0 || math.IsInf(x, 0) || x == 0 && !strings.Contains(err.Error(), "range")) {
		r.ok = false
	}
	r.s = r.s[i:]
	return x
}

func (r *wkt) point() Point {
	x := r.number()
	if r.s == "" || strings.IndexByte(" \t\n\v\f\r", r.s[0]) < 0 {
		r.ok = false
	}
	return Point{x, r.number()}
}

// list calls f for each member of a list in brackets.
func (r *wkt) list(f func()) {
	r.expect('(')
	for r.ok {
		f()
		if !r.accept(',') {
			break
		}
	}
	r.expect(')')
}

func (r *wkt) points() (list []Point) {
	r.list(func() { list = append(list, r.point()) })
	return list
}

func (r *wkt) polygon() Geometry {
	g := Geometry{Type: Polygon}
	r.list(func() {
		ring := r.points()
		r.ok = r.ok && closed(ring)
		g.Rings = append(g.Rings, ring)
	})
	return g
}

func (r *wkt) line() []Point {
	list := r.points()
	r.ok = r.ok && len(list) >= 2
	return list
}

func (r *wkt) geometry(depth int) (g Geometry) {
	if depth > maxDepth {
		r.ok = false
		return g
	}
	switch r.word() {
	case "POINT":
		g.Type = PointType
		r.expect('(')
		g.Points = []Point{r.point()}
		r.expect(')')
	case "LINESTRING":
		g.Type = LineString
		g.Points = r.line()
	case "POLYGON":
		g = r.polygon()
	case "MULTIPOINT":
		g.Type = MultiPoint
		inner := strings.HasPrefix(strings.TrimLeft(strings.TrimPrefix(strings.TrimLeft(r.s, " \t\n\v\f\r"), "("), " \t\n\v\f\r"), "(")
		r.list(func() {
			if inner {
				r.expect('(')
			}
			g.Points = append(g.Points, r.point())
			if inner {
				r.expect(')')
			}
		})
	case "MULTILINESTRING":
		g.Type = MultiLineString
		r.list(func() { g.Rings = append(g.Rings, r.line()) })
	case "MULTIPOLYGON":
		g.Type = MultiPolygon
		r.list(func() { g.Parts = append(g.Parts, r.polygon()) })
	case "GEOMETRYCOLLECTION":
		g.Type = Collection
		if save := r.s; r.word() == "EMPTY" {
			return g
		} else {
			r.s = save
		}
		if t := strings.TrimLeft(r.s, " \t\n\v\f\r"); strings.HasPrefix(t, "(") {
			if t = strings.TrimLeft(t[1:], " \t\n\v\f\r"); strings.HasPrefix(t, ")") {
				r.s = t[1:]
				return g
			}
		}
		r.list(func() { g.Parts = append(g.Parts, r.geometry(depth+1)) })
	default:
		r.ok = false
	}
	return g
}

// ParseWKT reads the text form.
func ParseWKT(s string) (Geometry, error) {
	r := wkt{s: s, ok: true}
	g := r.geometry(0)
	r.space()
	if !r.ok || r.s != "" {
		return Geometry{}, ErrData
	}
	return g, nil
}

// AppendNumber writes a coordinate as MySQL does it in the text form.
func AppendNumber(b []byte, x float64) []byte {
	a := math.Abs(x)
	if a != 0 && (a < 1e-15 || a >= 1e15) {
		b = strconv.AppendFloat(b, x, 'e', -1, 64)
		// Exponents have neither a plus sign nor leading zeros.
		i := strings.LastIndexByte(string(b), 'e')
		exp := strings.TrimPrefix(string(b[i+1:]), "+")
		neg := strings.HasPrefix(exp, "-")
		exp = strings.TrimLeft(exp, "-0")
		b = b[:i+1]
		if neg {
			b = append(b, '-')
		}
		return append(b, exp...)
	}
	// Nor does it write long fractions in full.
	if n := len(b); a > 0 && a < 1e-7 {
		if b = strconv.AppendFloat(b, x, 'f', -1, 64); len(b)-n <= 25 {
			return b
		}
		b = strconv.AppendFloat(b[:n], x, 'e', -1, 64)
		if e := len(b) - 2; b[e] == '0' { // 1e-08 is 1e-8
			b = append(b[:e], b[e+1])
		}
		return b
	}
	return strconv.AppendFloat(b, x, 'f', -1, 64)
}

func appendPair(b []byte, p Point) []byte {
	b = append(AppendNumber(b, p.X), ' ')
	return AppendNumber(b, p.Y)
}

func appendPairs(b []byte, list []Point) []byte {
	b = append(b, '(')
	for i, p := range list {
		if i > 0 {
			b = append(b, ',')
		}
		b = appendPair(b, p)
	}
	return append(b, ')')
}

func appendRings(b []byte, rings [][]Point) []byte {
	b = append(b, '(')
	for i, r := range rings {
		if i > 0 {
			b = append(b, ',')
		}
		b = appendPairs(b, r)
	}
	return append(b, ')')
}

// AppendWKT appends the text form of g.
func AppendWKT(b []byte, g *Geometry) []byte {
	if g.Type == Collection {
		b = append(b, "GEOMETRYCOLLECTION"...)
		if len(g.Parts) == 0 {
			return append(b, " EMPTY"...)
		}
	} else {
		b = append(b, g.Type.String()...)
	}
	switch g.Type {
	case PointType, LineString:
		return appendPairs(b, g.Points)
	case Polygon, MultiLineString:
		return appendRings(b, g.Rings)
	}
	b = append(b, '(')
	for i := range g.Len() {
		if i > 0 {
			b = append(b, ',')
		}
		switch g.Type {
		case MultiPoint:
			b = appendPairs(b, g.Points[i:i+1])
		case MultiPolygon:
			b = appendRings(b, g.Parts[i].Rings)
		default:
			b = AppendWKT(b, &g.Parts[i])
		}
	}
	return append(b, ')')
}

// WKT returns the text form of g.
func WKT(g *Geometry) string { return string(AppendWKT(nil, g)) }
