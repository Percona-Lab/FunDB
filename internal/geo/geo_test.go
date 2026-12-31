package geo

import (
	"math"
	"math/rand/v2"
	"sort"
	"testing"
)

func TestStored(t *testing.T) {
	for _, text := range []string{"POINT(1 2)", "LINESTRING(1 2,3 4)", "POLYGON((0 0,5 0,5 5,0 0),(3 1,4 1,4 2,3 1))", "MULTIPOINT((1 2),(3 4))",
		"MULTILINESTRING((1 2,3 4),(5 6,7 8))", "MULTIPOLYGON(((0 0,5 0,5 5,0 0)),((9 9,8 9,8 8,9 9)))",
		"GEOMETRYCOLLECTION(POINT(1e20 -2.5),GEOMETRYCOLLECTION EMPTY,LINESTRING(1 2,3 4))", "GEOMETRYCOLLECTION EMPTY", "POINT(1e-16 0.000000000000001)"} {
		g, err := ParseWKT(text)
		if err != nil {
			t.Fatal(text, err)
		}
		v := Stored(4326, &g)
		srid, h, err := Parse(v)
		if err != nil || srid != 4326 || WKT(&h) != text || TypeOf(v) != g.Type || len(v) != 4+g.size() {
			t.Errorf("%s became %s %v", text, WKT(&h), err)
		}
		b, ok := Plane.StoredBox(v)
		if c, some := Plane.BoxOf(&g); ok != some || ok && b != c {
			t.Errorf("%s: boxes %v and %v", text, b, c)
		}
		for i := range len(v) - 1 { // nothing shorter is a geometry
			if _, _, err := Parse(v[:i]); err == nil {
				t.Errorf("%s: %d bytes are enough", text, i)
			}
		}
	}
	for _, bad := range []string{"", "POINT(1)", "POINT(1 2", "POINT(1 2)x", "POINT(1,2)", "POINT(1 2 3)", "POINT(1e400 2)", "POINT EMPTY", "LINESTRING(1 1)", "POLYGON((0 0,1 1))",
		"POLYGON((0 0,1 1,2 2,3 3))", "MULTIPOINT((1 1),2 2)", "FOO(1 1)", "POINT(nan 1)", "POINT(1-2)", "GEOMETRYCOLLECTION(POINT(1 1)"} {
		if _, err := ParseWKT(bad); err == nil {
			t.Error(bad, "is accepted")
		}
	}
}

func FuzzWKB(f *testing.F) {
	g, _ := ParseWKT("GEOMETRYCOLLECTION(POINT(1 2),POLYGON((0 0,5 0,5 5,0 0)))")
	f.Add(string(AppendWKB(nil, &g)))
	f.Fuzz(func(t *testing.T, s string) {
		if g, err := ParseWKB(s); err == nil {
			if h, err := ParseWKB(string(AppendWKB(nil, &g))); err != nil || WKT(&h) != WKT(&g) {
				t.Error(WKT(&g), err)
			}
			if h, err := ParseWKT(WKT(&g)); err != nil || WKT(&h) != WKT(&g) {
				t.Error(WKT(&g), err)
			}
		}
	})
}

func randomBox(r *rand.Rand, s *Space) Box {
	size := math.Pow(10, r.Float64()*9-7)
	if !s.Geographic {
		x, y := (r.Float64()-0.5)*math.Pow(10, r.Float64()*20-4), (r.Float64()-0.5)*100
		w, h := size*r.Float64()*10, size*r.Float64()
		if r.IntN(3) == 0 {
			w, h = 0, 0
		}
		return Box{x, y, x + w, y + h}
	}
	x, y := r.Float64()*360-180, r.Float64()*180-90
	w, h := min(size*r.Float64(), 359), min(size*r.Float64(), 90)
	if r.IntN(3) == 0 {
		w, h = 0, 0
	}
	return Box{x, y, x + w, min(y+h, 90)}
}

// TestSearch looks whether the ranges have all boxes that touch the wanted one.
func TestSearch(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	for _, s := range []*Space{Plane, wgs84} {
		type entry struct {
			key string
			box Box
		}
		var list []entry
		var levels LevelSet
		for range 3000 {
			b := randomBox(r, s)
			c := s.CellOf(b)
			levels = levels.Add(c.Level())
			list = append(list, entry{string(c.Append(nil)), b})
		}
		sort.Slice(list, func(i, j int) bool { return list[i].key < list[j].key })
		read, found, ranges := 0, 0, 0
		for i := range 2000 {
			want := randomBox(r, s)
			if i%2 == 0 { // near one that is there
				want = list[r.IntN(len(list))].box
			}
			got := s.Search(want, levels, 16)
			ranges += len(got)
			for i := 1; i < len(got); i++ {
				if string(got[i-1].To) >= string(got[i].From) {
					t.Fatal("ranges overlap")
				}
			}
			for _, e := range list {
				in := false
				for _, g := range got {
					in = in || e.key >= string(g.From) && e.key <= string(g.To)
				}
				hit := s.Overlap(e.box, want)
				if in {
					read++
				}
				if hit {
					found++
				}
				if hit && !in {
					t.Fatalf("%v is not found by %v", e.box, want)
				}
			}
		}
		t.Logf("%d of the entries read, %d found, %.1f ranges per search", read, found, float64(ranges)/2000)
	}
}

// TestLocate compares points and polygons on the ellipsoid with exact geodesics.
func TestLocate(t *testing.T) {
	r := rand.New(rand.NewPCG(3, 4))
	for range 300 {
		lon, lat, size := r.Float64()*360-180, r.Float64()*150-75, math.Pow(10, r.Float64()*3-1.5)
		var ring []Point
		n := 3 + r.IntN(40)
		for i := range n {
			a := 2 * math.Pi * float64(i) / float64(n)
			d := size * (0.4 + r.Float64())
			ring = append(ring, Point{wgs84.normal(lon + d*math.Cos(a)), min(max(lat+d*math.Sin(a), -89), 89)})
		}
		ring = append(ring, ring[0])
		sh := wgs84.NewShape(Geometry{Type: Polygon, Rings: [][]Point{ring}})
		plain := wgs84.NewShape(Geometry{Type: Polygon, Rings: [][]Point{ring}})
		m, err := newMap(plain, plain)
		if err != nil {
			continue
		}
		flat := Plane.NewShape(Geometry{Type: Polygon, Rings: [][]Point{m.path(ring, nil)}})
		for range 200 {
			p := Point{wgs84.normal(lon + (r.Float64()*3-1.5)*size), min(max(lat+(r.Float64()*3-1.5)*size, -90), 90)}
			q := m.to(p)
			if v := math.Hypot(q.X, q.Y); v > 4e7 || math.Abs(math.Mod(p.X-lon+540, 360)-180) > 80 {
				continue // on the other side of the earth
			}
			a, b := sh.locate(p), flat.locate(q)
			if a != b {
				off := math.Inf(1)
				list := flat.areas[0].rings[0].list
				for i := range list {
					e := &list[i]
					off = min(off, segmentDistance(q, e.a, e.b))
				}
				if off > 0.2 {
					t.Fatalf("%v in %v: %d and %d, %f m off", p, ring, a, b, off)
				}
			}
		}
	}
}

func BenchmarkPointInPolygon(b *testing.B) {
	for _, s := range []*Space{Plane, wgs84} {
		var ring []Point
		const n = 1000
		for i := range n {
			a := 2 * math.Pi * float64(i) / n
			d := 5 + math.Sin(20*a)
			ring = append(ring, Point{10 + d*math.Cos(a), 40 + d*math.Sin(a)})
		}
		ring = append(ring, ring[0])
		sh := s.NewShape(Geometry{Type: Polygon, Rings: [][]Point{ring}})
		name := "plane"
		if s.Geographic {
			name = "earth"
		}
		b.Run(name, func(b *testing.B) {
			b.ReportAllocs()
			for i := range b.N {
				p := s.NewShape(NewPoint(Point{4 + float64(i%1200)/100, 34 + float64(i%777)/65}))
				Relate(Contains, sh, p)
			}
		})
	}
}
