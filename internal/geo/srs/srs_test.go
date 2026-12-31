package srs

import (
	"math"
	"math/rand/v2"
	"runtime"
	"strings"
	"sync"
	"testing"
)

func get(t testing.TB, id uint32) *System {
	s, ok := Find(id)
	if !ok {
		t.Fatalf("no system %d", id)
	}
	return s
}

func TestAll(t *testing.T) {
	names, last, n, geographic := map[string]uint32{}, int64(-1), 0, 0
	All(func(e *Entry) bool {
		if int64(e.ID) <= last {
			t.Errorf("SRID %d after %d", e.ID, last)
		}
		last = int64(e.ID)
		n++
		if !Exists(e.ID) {
			t.Errorf("SRID %d does not exist", e.ID)
		}
		s := get(t, e.ID)
		if s.ID != e.ID || s.Name != e.Name || s.Definition != e.Definition || s.Organization != e.Organization || s.OrganizationID != e.OrganizationID || s.Description != e.Description {
			t.Errorf("SRID %d: %+v differs from %+v", e.ID, s, e)
		}
		if e.ID == 0 {
			if e.Name != "" || e.Definition != "" || s.Projected() || s.Geographic {
				t.Errorf("SRID 0: %+v", e)
			}
			return true
		}
		if s.Geographic {
			geographic++
		} else if !s.project().ok {
			t.Errorf("SRID %d has no projection", e.ID)
		}
		if s.Geographic == s.Projected() {
			t.Errorf("SRID %d is both or neither", e.ID)
		}
		name := strings.ToLower(e.Name)
		if other := names[name]; other != 0 {
			t.Errorf("SRID %d and %d have the name %s", other, e.ID, e.Name)
		}
		names[name] = e.ID
		// The limits of CREATE SPATIAL REFERENCE SYSTEM.
		if len(e.Name) > 80 || len(e.Definition) > 4096 || len(e.Description) > 2048 || strings.TrimSpace(e.Name) != e.Name || e.Name == "" {
			t.Errorf("SRID %d: name %q, %d bytes of definition", e.ID, e.Name, len(e.Definition))
		}
		return true
	})
	if n != Count() || geographic != 689 || n != 6380 {
		t.Errorf("%d systems, %d geographic, Count %d", n, geographic, Count())
	}
	n = 0
	All(func(e *Entry) bool { n++; return n < 5 })
	if n != 5 {
		t.Errorf("All did not stop: %d", n)
	}
	for _, id := range []uint32{1, 1999, 32768, 1000000, math.MaxUint32} {
		if _, ok := Find(id); ok || Exists(id) {
			t.Errorf("SRID %d exists", id)
		}
	}
}

func TestProperties(t *testing.T) {
	s := get(t, 4326)
	if !s.Geographic || !s.LatLong || s.A != 6378137 || s.InvF != 298.257223563 || s.AngularUnit != 0.017453292519943278 || s.PrimeMeridian != 0 || s.Axes != [2]Direction{North, East} || s.HasToWGS84 {
		t.Errorf("%+v", s)
	}
	s = get(t, 2154)
	if s.Geographic || !s.Projected() || s.LinearUnit != 1 || s.LinearUnitName != "metre" || s.Method != 9802 || s.Params[0] != 46.5 || !s.HasToWGS84 || s.Axes[0].String() != "NORTH" {
		t.Errorf("%+v", s)
	}
	if s = get(t, 2222); s.LinearUnitName != "foot" || s.LinearUnit != 0.3048 {
		t.Errorf("%+v", s)
	}
}

func TestUnits(t *testing.T) {
	if len(Units()) != 47 {
		t.Errorf("%d units", len(Units()))
	}
	for _, name := range []string{"metre", "METRE", "US survey foot", "Clarke's foot", "kilometre", "nautical mile"} {
		if u, ok := FindUnit(name); !ok || !strings.EqualFold(u.Name, name) || u.Metres <= 0 {
			t.Errorf("%s: %+v", name, u)
		}
	}
	for _, name := range []string{"", "meter", "degree", "metre "} {
		if u, ok := FindUnit(name); ok {
			t.Errorf("%s: %+v", name, u)
		}
	}
}

func TestEquivalent(t *testing.T) {
	const text = `PROJCS["a",GEOGCS["b",DATUM["c",SPHEROID["d",6378137,298]],PRIMEM["e",0],UNIT["f",0.017],AXIS["g",NORTH],AXIS["h",EAST]],` +
		`PROJECTION["i",AUTHORITY["EPSG","9804"]],PARAMETER["latitude_of_origin",0],PARAMETER["central_meridian",1],PARAMETER["scale_factor",1],` +
		`PARAMETER["false_easting",2],PARAMETER["false_northing",3],UNIT["j",1],AXIS["k",EAST],AXIS["l",NORTH]]`
	parse := func(text string) *System {
		s, err := Parse(1, text)
		if err != nil {
			t.Fatal(text, err)
		}
		return s
	}
	a := parse(text)
	for _, c := range []struct {
		old, new string
		want     bool
	}{
		{`"a"`, `"x"`, true}, {`"c"`, `"x"`, true}, {`"g"`, `"x"`, true}, {`"j"`, `"x"`, true}, {`298]`, `298.0,AUTHORITY["x","1"]]`, true},
		{`6378137`, `6378138`, false}, {`298`, `299`, false}, {`"e",0`, `"e",1`, false}, {`0.017`, `0.018`, false}, {`_easting",2`, `_easting",4`, false},
		{`"j",1`, `"j",2`, false}, {`"k",EAST`, `"k",WEST`, false}, {`,AXIS["k",EAST],AXIS["l",NORTH]`, ``, false}, {`"9804"`, `"9801"`, false},
		{`298]`, `298],TOWGS84[0,0,0,0,0,0,0]`, false}, {`NORTH],AXIS["h",EAST`, `EAST],AXIS["h",NORTH`, false},
	} {
		b := parse(strings.Replace(text, c.old, c.new, 1))
		if a.Equivalent(b) != c.want || b.Equivalent(a) != c.want {
			t.Errorf("%s instead of %s: not %v", c.new, c.old, c.want)
		}
	}
}

func TestTransformErrors(t *testing.T) {
	unknown, err := Parse(1000001, strings.Replace(get(t, 32632).Definition, `"9807"`, `"9999"`, 1))
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct {
		from, to *System
		text     string
	}{
		{get(t, 0), get(t, 4326), "3741 Transformation from SRID 0 is not supported."},
		{get(t, 4326), get(t, 0), "3742 Transformation to SRID 0 is not supported."},
		{get(t, 4120), get(t, 4326), "3743 Transformation from SRID 4120 is not supported. The spatial reference system has no TOWGS84 clause."},
		{get(t, 4326), get(t, 3827), "3744 Transformation to SRID 3827 is not supported. The spatial reference system has no TOWGS84 clause."},
		{unknown, get(t, 4326), "3741 Transformation from SRID 1000001 is not supported."},
		{get(t, 4326), unknown, "3742 Transformation to SRID 1000001 is not supported."},
	} {
		_, err := NewTransform(c.from, c.to)
		if e, ok := err.(*Error); !ok || e.State != "22S00" || strings.TrimSpace(num(float64(e.Number))+" "+e.Text) != c.text {
			t.Errorf("%v, want %s", err, c.text)
		}
	}
	// The same system needs no TOWGS84 clause.
	for _, id := range []uint32{0, 4120, 3827, 4326} {
		tr, err := NewTransform(get(t, id), get(t, id))
		if err != nil {
			t.Fatal(err)
		}
		if x, y, err := tr.Point(500, 600); x != 500 || y != 600 || err != nil {
			t.Error(id, x, y, err)
		}
	}
}

func TestOutside(t *testing.T) {
	inf, nan := math.Inf(1), math.NaN()
	for _, c := range []struct {
		from, to uint32
		x, y     float64
	}{
		{4326, 3857, 0, 90}, {4326, 3395, 0, -90}, {4326, 32631, 93, 0}, {4326, 3035, -170, -52}, {3035, 4326, 1e9, 1e9}, {4326, 3857, 0, 91},
		{4326, 32661, 0, -90}, {4326, 2154, nan, 45}, {4326, 2154, 3, nan}, {4326, 2154, inf, 45}, {2154, 4326, inf, 0}, {2154, 4326, nan, nan},
	} {
		tr, err := NewTransform(get(t, c.from), get(t, c.to))
		if err != nil {
			t.Fatal(err)
		}
		if x, y, err := tr.Point(c.x, c.y); err != ErrOutside {
			t.Errorf("%d to %d, %v %v: %v %v %v", c.from, c.to, c.x, c.y, x, y, err)
		}
	}
}

func TestLimits(t *testing.T) {
	for _, c := range []struct {
		from, to   uint32
		x, y, u, v float64
	}{
		{3857, 4326, 20037508.342789244, 0, 180, 0}, {3857, 4326, -20037508.342789244, 0, 180, 0}, {3857, 4326, 0, 1e9, 0, 90},
		{32661, 4326, 2e6, 2e6, 0, 90}, {4326, 4258, 180, 90, 180, 90}, {4326, 4258, 180, 10, 180, 10}, {4326, 4258, -179, 10, -179, 10},
	} {
		tr, err := NewTransform(get(t, c.from), get(t, c.to))
		if err != nil {
			t.Fatal(err)
		}
		x, y, err := tr.Point(c.x, c.y)
		if err != nil || x != c.u || y != c.v {
			t.Errorf("%+v: %v %v %v", c, x, y, err)
		}
	}
}

// TestAnything calls every method with any numbers: it must end and never give a value that is no number.
func TestAnything(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	seen := map[int]int{}
	wgs := get(t, 4326)
	All(func(e *Entry) bool {
		s := get(t, e.ID)
		if seen[s.Method]++; e.ID == 0 || seen[s.Method] > 12 {
			return true
		}
		to, err := NewTransform(wgs, s)
		if err != nil {
			seen[s.Method]--
			return true
		}
		from, _ := NewTransform(s, wgs)
		for range 2000 {
			for i, tr := range []*Transform{to, from} {
				x, y := r.Float64()*400-200, r.Float64()*200-100
				if r.IntN(4) == 0 {
					x = float64(r.IntN(9)-4) * 45
				}
				if r.IntN(4) == 0 {
					y = float64(r.IntN(5)-2) * 45
				}
				if i == 1 && r.IntN(2) == 0 {
					x, y = r.NormFloat64()*1e7, r.NormFloat64()*1e7
				}
				u, v, err := tr.Point(x, y)
				if u != u || v != v || math.IsInf(u, 0) || math.IsInf(v, 0) || err != nil && err != ErrOutside {
					t.Fatalf("SRID %d, %v %v: %v %v %v", e.ID, x, y, u, v, err)
				}
			}
		}
		return true
	})
}

func TestConcurrent(t *testing.T) {
	builtin.Store(nil)
	var ids []uint32
	All(func(e *Entry) bool { ids = append(ids, e.ID); return true })
	builtin.Store(nil)
	wgs := get(t, 4326)
	var wait sync.WaitGroup
	for g := range 8 {
		wait.Go(func() {
			r := rand.New(rand.NewPCG(1, uint64(g/2)))
			for range 3000 {
				id := ids[r.IntN(len(ids))]
				a, ok := Find(id)
				b, _ := Find(id)
				if !ok || a != b {
					t.Errorf("SRID %d: %p %p", id, a, b)
				}
				if tr, err := NewTransform(wgs, a); err == nil {
					tr.Point(10, 50)
				}
			}
		})
	}
	wait.Wait()
}

func TestNoAllocation(t *testing.T) {
	tr, _ := NewTransform(get(t, 31467), get(t, 2056))
	if n := testing.AllocsPerRun(100, func() { tr.Point(3500000, 5400000) }); n != 0 {
		t.Errorf("Point: %v allocations", n)
	}
	if n := testing.AllocsPerRun(100, func() { Find(4326) }); n != 0 {
		t.Errorf("Find: %v allocations", n)
	}
}

func BenchmarkFirstUse(b *testing.B) {
	b.ReportAllocs()
	for b.Loop() {
		builtin.Store(nil)
		Find(4326)
	}
	var before, after runtime.MemStats
	builtin.Store(nil)
	runtime.GC()
	runtime.ReadMemStats(&before)
	Find(4326)
	runtime.GC()
	runtime.ReadMemStats(&after)
	b.ReportMetric(float64(after.HeapAlloc-before.HeapAlloc), "kept-B")
}

func BenchmarkFind(b *testing.B) {
	b.ReportAllocs()
	b.RunParallel(func(p *testing.PB) {
		for p.Next() {
			Find(32633)
		}
	})
}

func BenchmarkParse(b *testing.B) {
	b.ReportAllocs()
	s := get(b, 2154)
	for b.Loop() {
		Parse(2154, s.Definition)
	}
}

func BenchmarkAll(b *testing.B) {
	b.ReportAllocs()
	for b.Loop() {
		All(func(*Entry) bool { return true })
	}
}

func BenchmarkNewTransform(b *testing.B) {
	b.ReportAllocs()
	from, to := get(b, 4326), get(b, 2154)
	for b.Loop() {
		NewTransform(from, to)
	}
}

func BenchmarkPoint(b *testing.B) {
	wgs := get(b, 4326)
	for _, c := range []struct {
		name     string
		id       uint32
		lon, lat float64
	}{
		{"same datum", 4258, 10, 50}, {"datum shift", 4277, 0, 52}, {"pseudo Mercator", 3857, 10, 50}, {"UTM", 32632, 10, 50},
		{"UTM and shift", 27700, 0, 52}, {"Lambert conic", 2154, 3, 47}, {"Albers", 5070, -90, 40}, {"Lambert azimuthal", 3035, 10, 50},
		{"stereographic", 28992, 5, 52}, {"polar", 3031, 10, -80}, {"Hotine", 2056, 8, 47}, {"Krovak", 5514, 15, 50}, {"cylindrical area", 6933, 10, 50},
		{"Cassini", 30200, -61, 10.5}, {"polyconic", 5880, -50, -10},
	} {
		for _, back := range []bool{false, true} {
			tr, err := NewTransform(wgs, get(b, c.id))
			if err != nil {
				b.Fatal(err)
			}
			x, y, name := c.lon, c.lat, c.name+"/to"
			if back {
				x, y, _ = tr.Point(x, y)
				tr, _ = NewTransform(get(b, c.id), wgs)
				name = c.name + "/from"
			}
			b.Run(name, func(b *testing.B) {
				b.ReportAllocs()
				for b.Loop() {
					if _, _, err := tr.Point(x, y); err != nil {
						b.Fatal(err)
					}
				}
			})
		}
	}
}
