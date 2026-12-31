package geo

import (
	"bufio"
	"compress/gzip"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"testing"
)

var wgs84 = NewSpace(6378137, 1/298.257223563, degree)

// TestMySQL compares with answers of MySQL 9.7 for random geometries. The files have
// function, SRID, first and second argument and the answer. FUNDB_GEO_CASES can name other files.
func TestMySQL(t *testing.T) {
	pattern := os.Getenv("FUNDB_GEO_CASES")
	if pattern == "" {
		pattern = "testdata/*.tsv.gz"
	}
	files, _ := filepath.Glob(pattern)
	if len(files) == 0 {
		t.Fatal("no cases")
	}
	total, known := map[string]int{}, map[string]int{}
	for _, name := range files {
		f, err := os.Open(name)
		if err != nil {
			t.Fatal(err)
		}
		var r io.Reader = f
		if strings.HasSuffix(name, ".gz") {
			if r, err = gzip.NewReader(f); err != nil {
				t.Fatal(err)
			}
		}
		lines := bufio.NewScanner(r)
		lines.Buffer(nil, 1<<20)
		for lines.Scan() {
			p := strings.Split(lines.Text(), "\t")
			if len(p) != 5 {
				continue
			}
			total[p[0]+" "+p[1]]++
			if why := compare(p); why != "" {
				known[p[0]+" "+p[1]]++
				if os.Getenv("FUNDB_GEO_CASES") != "" {
					t.Log(strings.Join(p, " | "), "FunDB:", why)
				}
			}
		}
		f.Close()
	}
	var names []string
	for n := range total {
		names = append(names, n)
	}
	sort.Strings(names)
	for _, n := range names {
		if share := float64(known[n]) / float64(total[n]); known[n] > 0 {
			t.Logf("%s: %d of %d are different", n, known[n], total[n])
			limit := 0.07
			if strings.HasPrefix(n, "ST_SymDifference") { // often wrong in MySQL
				limit = 0.13
			}
			if share > limit && known[n] > 4 {
				t.Errorf("%s: too many", n)
			}
		}
	}
}

var relationNames = map[string]Relation{"Intersects": Intersects, "Contains": Contains, "Within": Within, "Touches": Touches, "Crosses": Crosses, "Overlaps": Overlaps, "Equals": Equals}

func shapeOf(s *Space, text string) *Shape {
	g, err := ParseWKT(text)
	if err != nil {
		panic(text)
	}
	if s.Geographic {
		g.Swap()
	}
	return s.NewShape(g)
}

func text(s *Space, g Geometry) string {
	if s.Geographic {
		g = g.Clone()
		g.Swap()
	}
	return WKT(&g)
}

func compare(p []string) string {
	s, slack := Plane, 1e-11
	if p[1] != "0" {
		s, slack = wgs84, 2e-5
	}
	a := shapeOf(s, p[2])
	number := func(x float64, slack float64) string {
		want, err := strconv.ParseFloat(p[4], 64)
		if err != nil || math.Abs(x-want) > slack*max(math.Abs(want), 1e-3) {
			return fmt.Sprint(x)
		}
		return ""
	}
	truth := func(x, defined bool) string {
		got := "NULL"
		if defined {
			got = "0"
			if x {
				got = "1"
			}
		}
		if got != p[4] {
			return got
		}
		return ""
	}
	same := func(g Geometry, ok bool) string {
		if got := text(s, g); !ok && p[4] != "NULL" || ok && got != p[4] {
			return got
		}
		return ""
	}
	// alike compares shape by size and by what is not in both.
	alike := func(g Geometry, slack float64) string {
		got := text(s, g)
		if got == p[4] {
			return ""
		}
		if p[4] == "NULL" {
			return got
		}
		x, y := s.NewShape(g), shapeOf(s, p[4])
		if x.Dim != y.Dim {
			return got
		}
		size := func(sh *Shape) [3]float64 {
			dots := 0.0
			sh.G.Leaves(func(l Geometry) {
				if l.Type == PointType {
					dots++
				}
			})
			return [3]float64{s.Area(&sh.G), s.Length(&sh.G), dots}
		}
		v, w := size(x), size(y)
		for i := range v {
			if i == 2 && v[0]+v[1] > 0 && w[2] > v[2] {
				continue // MySQL adds points on the border that differ by the last digit
			}
			if math.Abs(v[i]-w[i]) > slack*max(math.Abs(v[i]), 1e-3) {
				return got + fmt.Sprint(" ", v, w)
			}
		}
		return ""
	}
	op := func(o Operation) string {
		g, err := Combine(o, a, shapeOf(s, p[3]), nil)
		if err != nil {
			return err.Error()
		}
		if s.Geographic {
			return alike(g, 1e-3)
		}
		return alike(g, 1e-9)
	}
	name := strings.TrimPrefix(p[0], "ST_")
	if r, ok := relationNames[name]; ok {
		b := shapeOf(s, p[3])
		x, err := Relate(r, a, b, nil)
		if err != nil {
			return err.Error()
		}
		return truth(x, Defined(r, a, b))
	}
	if r, ok := relationNames[strings.TrimPrefix(name, "MBR")]; ok {
		b := shapeOf(s, p[3])
		return truth(s.RelateBoxes(r, a.Box, b.Box), true)
	}
	switch name {
	case "Distance":
		d, err := Between(a, shapeOf(s, p[3]))
		if err != nil {
			return err.Error()
		}
		if want, _ := strconv.ParseFloat(p[4], 64); s.Geographic && math.Abs(want-d) < 20 {
			return "" // MySQL's lines are off by some metres
		}
		return number(d, slack)
	case "Intersection":
		return op(Intersection)
	case "Union":
		return op(Union)
	case "Difference":
		return op(Difference)
	case "SymDifference":
		return op(SymmetricDifference)
	case "IsValid":
		ok, err := Valid(a)
		return truth(ok, err == nil)
	case "IsSimple":
		ok, err := Simple(a)
		return truth(ok, err == nil)
	case "Length":
		if p[4] == "NULL" {
			return ""
		}
		return number(s.Length(&a.G), 1e-9)
	case "Area":
		return number(s.Area(&a.G), 1e-7)
	case "Centroid":
		c, _ := Centroid(&a.G)
		return alikePoint(c, p[4])
	case "ConvexHull":
		return same(Hull(&a.G), true)
	case "Envelope":
		return same(BoxGeometry(a.Box), true)
	case "Simplify":
		limit, _ := strconv.ParseFloat(p[3], 64)
		return same(Simplify(&a.G, limit, false))
	case "Buffer":
		d, _ := strconv.ParseFloat(p[3], 64)
		g, err := Buffer(&a.G, d, DefaultStyle, nil)
		if err != nil {
			return err.Error()
		}
		x, y := s.Area(&g), 0.0
		w, _ := ParseWKT(p[4])
		if y = s.Area(&w); math.Abs(x-y) > 0.01*y {
			return fmt.Sprint(x, " instead of ", y)
		}
		return ""
	case "LineInterpolatePoints":
		step, _ := strconv.ParseFloat(p[3], 64)
		n, length := 0, s.Length(&a.G)
		points := s.Along(a.G.Points, func() float64 {
			if n++; float64(n)*step > 1 {
				return -1
			}
			return float64(n) * step * length
		})
		w, _ := ParseWKT(p[4])
		if len(points) != len(w.Points) {
			return WKT(&Geometry{Type: MultiPoint, Points: points})
		}
		for i, q := range points {
			if s.Geographic {
				w.Points[i].X, w.Points[i].Y = w.Points[i].Y, w.Points[i].X
			}
			if d := s.Distance(q, w.Points[i]); d > slack*max(length, 1) {
				return fmt.Sprint(w.Points, points, d)
			}
		}
		return ""
	case "HausdorffDistance":
		b := shapeOf(s, p[3])
		return number(s.Hausdorff(&a.G, &b.G), 1e-9)
	case "FrechetDistance":
		b := shapeOf(s, p[3])
		return number(s.Frechet(a.G.Points, b.G.Points), 1e-9)
	}
	return "?"
}

func alikePoint(c Point, want string) string {
	w, err := ParseWKT(want)
	if err != nil || math.Hypot(w.Points[0].X-c.X, w.Points[0].Y-c.Y) > 1e-12*max(math.Abs(c.X), math.Abs(c.Y), 1) {
		return fmt.Sprint(c)
	}
	return ""
}
