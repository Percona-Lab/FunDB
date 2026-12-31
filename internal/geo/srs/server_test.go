package srs

import (
	"bufio"
	"compress/gzip"
	"flag"
	"fmt"
	"io"
	"math"
	"os"
	"sort"
	"strconv"
	"strings"
	"testing"
)

var (
	areas  = flag.String("areas", "", "areas of use of the systems, from gen/areas.py")
	script = flag.String("sql", "", "write SQL that asks a MySQL server for the answers of TestServer, for the systems in -areas")
	answer = flag.String("answers", "testdata/server.txt.gz", "answers of the server")
	detail = flag.Bool("detail", false, "print the differences by projection method")
)

// moved is what the script adds to the SRIDs, so that the server uses the definitions of this package.
const moved = 1000000

// custom are systems on WGS 84 for cases that the built-in ones do not have. Their SRIDs start at 2000001.
var custom = []struct {
	method int
	params string
	points [][2]float64
}{
	{1029, "0 10 1000 2000", [][2]float64{{12, 48}, {-170, -60}}},
	{1028, "0 10 1000 2000", [][2]float64{{12, 0}}},
	{9801, "-30 20 0.999 500 600", [][2]float64{{25, -35}, {-10, 10}}},
	{9802, "-32 20 -25 -40 500 600", [][2]float64{{25, -35}, {-10, 10}}},
	{9802, "45 20 45 45 500 600", [][2]float64{{25, 35}, {-10, 60}}},
	{9804, "0 -100 0.9 500 600", [][2]float64{{85, 10}, {80, -89}}},
	{9804, "0 0 1 0 0", [][2]float64{{10, 90}, {180, 1}, {-180, 1}}},
	{9805, "-41 100 0 0", [][2]float64{{-85, 10}, {-75, -80}}},
	{9807, "-35 -178 0.9999 500 600", [][2]float64{{175, -20}, {-160, 60}, {100, 10}, {-178, 90}}},
	{9807, "0 9 1 0 0", [][2]float64{{99, 0}, {80, 0}, {-81, 0}, {9, 0}}},
	{9808, "-35 20 0.9999 0 0", [][2]float64{{25, -20}, {10, -60}}},
	{9809, "-40 10 0.9999 500 600", [][2]float64{{25, -20}, {10, -80}, {-150, 30}}},
	{9809, "0 10 1 500 600", [][2]float64{{25, -20}, {-80, 10}}},
	{9810, "-90 10 0.994 2000000 2000000", [][2]float64{{25, -80}, {-120, 10}, {5, -90}}},
	{9810, "90 10 0.994 2000000 2000000", [][2]float64{{25, 80}, {-120, -10}, {5, 90}}},
	{9812, "-20 30 40 40 0.9996 500 600", [][2]float64{{35, -15}, {20, -40}}},
	{9812, "36 -100 -30 -30 0.9996 500 600", [][2]float64{{-90, 30}, {-110, 50}}},
	{9815, "-20 30 40 40 0.9996 500 600", [][2]float64{{35, -15}, {20, -40}}},
	{9815, "36 -100 -30 -20 0.9996 500 600", [][2]float64{{-90, 30}, {-110, 50}}},
	{9815, "47 19 90 90 0.99993 500 600", [][2]float64{{18, 46}, {21, 48}}},
	{9818, "-10 30 500 600", [][2]float64{{35, -15}, {20, 0}}},
	{9820, "-90 30 500 600", [][2]float64{{35, -75}, {-120, 0}, {0, 90}}},
	{9820, "0 30 500 600", [][2]float64{{35, -75}, {30, 0}, {-150, 0}}},
	{9820, "-20 30 500 600", [][2]float64{{35, -75}, {-140, 10}}},
	{9822, "-20 30 -10 -35 500 600", [][2]float64{{35, -75}, {10, 10}}},
	{9822, "20 30 40 40 500 600", [][2]float64{{35, 75}, {10, -10}}},
	{9826, "-20 30 0.999 500 600", [][2]float64{{35, -40}, {10, 10}}},
	{9829, "-71 30 500 600", [][2]float64{{35, -75}, {-120, 0}}},
	{9830, "-71 30 500 600", [][2]float64{{35, -75}, {-120, 0}}},
	{9835, "-30 30 500 600", [][2]float64{{35, -75}, {-140, 10}}},
}

// find returns a built-in system or a custom one.
func find(t testing.TB, id uint32) *System {
	if id <= 2*moved {
		s, ok := Find(id)
		if !ok {
			t.Fatalf("no system %d", id)
		}
		return s
	}
	c := custom[id-2*moved-1]
	base, _ := Find(4326)
	var b strings.Builder
	fmt.Fprintf(&b, `PROJCS["custom %d",%s,PROJECTION["custom",AUTHORITY["EPSG","%d"]]`, id, base.Definition, c.method)
	for i, v := range strings.Fields(c.params) {
		p := methods[c.method].params[i]
		fmt.Fprintf(&b, `,PARAMETER["%s",%s,AUTHORITY["EPSG","%d"]]`, parameters[p].name, v, p)
	}
	s, err := Parse(id, b.String()+`,UNIT["metre",1]]`)
	if err != nil {
		t.Fatal(id, err)
	}
	return s
}

type asked struct {
	*System
	west, south, east, north float64
}

func (a *asked) point(x, y float64) (float64, float64) {
	lon, lat := a.west+(a.east-a.west)*x, a.south+(a.north-a.south)*y
	if lon > 180 {
		lon -= 360
	}
	return math.Round(lon*1e3) / 1e3, math.Round(lat*1e3) / 1e3
}

func (a *asked) contains(lon, lat float64) bool {
	return lat >= a.south && lat <= a.north && (lon >= a.west && lon <= a.east || lon+360 <= a.east)
}

// TestWriteSQL writes the script. The answers are recorded with
//
//	python3 -I gen/areas.py proj.db > areas.txt
//	go test -run TestWriteSQL -areas areas.txt -sql ask.sql ./internal/geo/srs
//	mysql -N --force < ask.sql | gzip -9n > testdata/server.txt.gz
func TestWriteSQL(t *testing.T) {
	if *script == "" {
		t.Skip("no -sql")
	}
	in, err := os.Open(*areas)
	if err != nil {
		t.Fatal(err)
	}
	defer in.Close()
	file, err := os.Create(*script)
	if err != nil {
		t.Fatal(err)
	}
	defer file.Close()
	out := bufio.NewWriter(file)
	defer out.Flush()

	create := func(id uint32, s *System) {
		quote := strings.ReplaceAll(s.Definition, "'", "''")
		fmt.Fprintf(out, "CREATE OR REPLACE SPATIAL REFERENCE SYSTEM %d NAME 'srs test %d' DEFINITION '%s';\n", id, id, quote)
	}
	number := func(id uint32) uint32 {
		if id > moved || id == 4326 {
			return id
		}
		return id + moved
	}
	ask := func(to, from *System, x, y float64) {
		first, second, digits := "ST_X", "ST_Y", 6
		if to.Geographic {
			first, second, digits = "ST_Longitude", "ST_Latitude", 12
		}
		fmt.Fprintf(out, "SELECT %d, %d, %s, %s, ROUND(%s(p), %d), ROUND(%s(p), %d) FROM (SELECT ST_Transform(ST_SRID(POINT(%[3]s, %[4]s), %[9]d), %[10]d) p) t;\n",
			to.ID, from.ID, num(x), num(y), first, digits, second, digits, number(from.ID), number(to.ID))
	}
	// back asks for the inverse near the image of a point.
	back := func(to, from *System, lon, lat float64) {
		tr, _ := NewTransform(to, from)
		x, y, err := tr.Point(lon, lat)
		if err != nil {
			return
		}
		digits := 100.
		if from.Geographic {
			digits = 1e5
		}
		ask(to, from, math.Round(x*digits)/digits, math.Round(y*digits)/digits)
	}

	wgs, _ := Find(4326)
	var list []*asked
	for lines := bufio.NewScanner(in); lines.Scan(); {
		var id uint32
		a := &asked{}
		fmt.Sscan(lines.Text(), &id, &a.west, &a.south, &a.east, &a.north)
		if a.System, _ = Find(id); a.System == nil || id == 4326 {
			continue
		}
		if _, err := NewTransform(wgs, a.System); err != nil || a.Method == 1042 || a.Method == 1043 || a.Method == 1078 || a.Method == 9827 {
			continue
		}
		if a.east < a.west {
			a.east += 360
		}
		list = append(list, a)
		create(id+moved, a.System)
	}
	methodCount := map[int]int{}
	for _, a := range list {
		lon, lat := a.point(0.3, 0.6)
		ask(a.System, wgs, lon, lat)
		back(wgs, a.System, lon, lat)
		if methodCount[a.Method]++; methodCount[a.Method] <= 15 {
			lon, lat = a.point(0.8, 0.25)
			ask(a.System, wgs, lon, lat)
			lon, lat = a.point(0.02, 0.97)
			ask(a.System, wgs, lon, lat)
		}
	}
	// Pairs of projected systems with a common area.
	for i, a := range list {
		if i%5 != 0 || a.Geographic {
			continue
		}
		lon, lat := a.point(0.6, 0.4)
		var others []*asked
		for _, b := range list {
			if b != a && !b.Geographic && b.contains(lon, lat) {
				others = append(others, b)
			}
		}
		if len(others) > 0 {
			b := others[i*7919%len(others)].System
			toA, _ := NewTransform(wgs, a.System)
			if x, y, err := toA.Point(lon, lat); err == nil {
				ask(b, a.System, math.Round(x*100)/100, math.Round(y*100)/100)
			}
		}
	}
	for i, c := range custom {
		s := find(t, uint32(2*moved+1+i))
		create(s.ID, s)
		for _, p := range c.points {
			ask(s, wgs, p[0], p[1])
			back(wgs, s, p[0], p[1])
		}
	}
}

func num(v float64) string { return strconv.FormatFloat(v, 'f', -1, 64) }

// asServer returns a system as MySQL 9.7 uses it in ST_Transform. For a projected system it rounds the
// factor of the unit to six decimals and ignores the prime meridian and the unit of the base system.
func asServer(t *testing.T, id uint32) *System {
	s := find(t, id)
	if s.Geographic {
		return s
	}
	if o, ok := serverSystems[id]; ok {
		return o
	}
	o, err := Parse(id, s.Definition)
	if err != nil {
		t.Fatal(err)
	}
	o.LinearUnit, _ = strconv.ParseFloat(strconv.FormatFloat(s.LinearUnit, 'f', 6, 64), 64)
	for i, p := range methods[s.Method].params {
		if parameters[p].kind == length {
			o.Params[i] *= s.LinearUnit / o.LinearUnit
		}
	}
	if m, ok := serverMethods[s.Method]; ok {
		o.Method = m
	}
	o.PrimeMeridian, o.AngularUnit = 0, math.Pi/180
	serverSystems[id] = o
	return o
}

// serverMethods are the methods for which the server uses the formulas of another one.
var serverMethods = map[int]int{
	1027: 9820, // the ellipsoid instead of the sphere
	9834: 9835, // the ellipsoid instead of the sphere
	1028: 1029, // the sphere instead of the ellipsoid
	9803: 9802, // without the angle for Belgium
}

var serverSystems = map[uint32]*System{}

// tolerance returns how many metres the answers of the server may be off, -1 if they are wrong.
// TestPROJ and TestExamples check these methods.
func tolerance(s *System) float64 {
	switch s.Method {
	case 9806:
		return 0.2 // a term of the series has the wrong sign
	case 9817:
		return 1 // a short series for the meridian
	case 9820, 9835:
		return 3e-3 // a short series for the authalic latitude
	case 9833:
		return 0.2 // an inverse without iteration
	case 1052, 9813, 9832:
		return 3e-4 // the same
	case 9824, 9828:
		return -1
	case 9815:
		if s.Params[2] == 90 {
			return 0.2 // rounding errors in the longitude of the skew grid
		}
	case 9829:
		if s.Params[0] > 0 {
			return -1 // the other pole
		}
	}
	return 2e-5
}

// TestServer compares transformations with the answers of a MySQL server. A line has the SRID of the
// result and of the point, the point and the result.
func TestServer(t *testing.T) {
	type stat struct {
		n     int
		worst float64
		line  string
	}
	var all []float64
	wrong, outside := 0, 0
	stats := map[string]*stat{}
	for line := range lines(t, *answer) {
		f := strings.Split(line, "\t")
		if len(f) != 6 {
			t.Errorf("line %q", line)
			continue
		}
		var v [6]float64
		for i := range f {
			v[i], _ = strconv.ParseFloat(f[i], 64)
		}
		to, from := asServer(t, uint32(v[0])), asServer(t, uint32(v[1]))
		tr, err := NewTransform(from, to)
		if err != nil {
			t.Errorf("%s: %v", line, err)
			continue
		}
		limit := tolerance(from)
		if l := tolerance(to); l < 0 || limit >= 0 && l > limit {
			limit = l
		}
		if limit < 0 {
			wrong++
			continue
		}
		x, y, err := tr.Point(v[2], v[3])
		if f[4] == "NULL" || err != nil {
			if f[4] != "NULL" || err == nil {
				t.Errorf("%s: %v %v %v", line, x, y, err)
			}
			outside++
			continue
		}
		dx, dy := x-v[4], y-v[5]
		if to.Geographic {
			dx = math.Remainder(dx, 2*math.Pi/to.AngularUnit) * math.Cos(y*to.AngularUnit)
			dx, dy = dx*to.AngularUnit*to.A, dy*to.AngularUnit*to.A
		} else {
			dx, dy = dx*to.LinearUnit, dy*to.LinearUnit
		}
		d := math.Hypot(dx, dy)
		if !(d <= limit) {
			t.Errorf("%s: %s %s, difference %.3g m, method %d %d", line, num(x), num(y), d, from.Method, to.Method)
		}
		all = append(all, d)
		for _, key := range []string{fmt.Sprintf("%d forward", to.Method), fmt.Sprintf("%d inverse", from.Method)} {
			if stats[key] == nil {
				stats[key] = &stat{}
			}
			s := stats[key]
			s.n++
			if !(d <= s.worst) {
				s.worst, s.line = d, line+fmt.Sprintf(" got %v %v", num(x), num(y))
			}
		}
	}
	sort.Float64s(all)
	if len(all) == 0 {
		t.Fatal("no answers")
	}
	part := func(p float64) float64 { return all[int(p*float64(len(all)-1))] }
	t.Logf("%d answers, difference in metres: median %.2g, 90%% %.2g, 99%% %.2g, 99.9%% %.2g, largest %.2g", len(all), part(0.5), part(0.9), part(0.99), part(0.999), part(1))
	t.Logf("%d outside, %d wrong answers of the server", outside, wrong)
	if *detail {
		keys := make([]string, 0, len(stats))
		for k := range stats {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		for _, k := range keys {
			t.Logf("%s: %d, %.2g, %s", k, stats[k].n, stats[k].worst, stats[k].line)
		}
	}
}

// lines yields the lines of a compressed file.
func lines(t testing.TB, name string) func(func(string) bool) {
	return func(yield func(string) bool) {
		in, err := os.Open(name)
		if err != nil {
			t.Fatal(err)
		}
		defer in.Close()
		z, err := gzip.NewReader(in)
		if err != nil {
			t.Fatal(err)
		}
		text, err := io.ReadAll(z)
		if err != nil {
			t.Fatal(err)
		}
		for line := range strings.Lines(string(text)) {
			if !yield(strings.TrimSuffix(line, "\n")) {
				return
			}
		}
	}
}
