package srs

import (
	"math"
	"strconv"
	"strings"
	"testing"
)

// TestPROJ compares the projection of a point in every projected system with the result of PROJ, see
// gen/reference.py, and turns it back.
func TestPROJ(t *testing.T) {
	n, worst, back := 0, 0.0, 0.0
	for line := range lines(t, "testdata/proj.txt.gz") {
		var v [5]float64
		for i, f := range strings.Split(line, "\t") {
			v[i], _ = strconv.ParseFloat(f, 64)
		}
		s, ok := Find(uint32(v[0]))
		if !ok {
			t.Errorf("no system %v", v[0])
			continue
		}
		p := s.project()
		lam, phi := v[1]*math.Pi/180, v[2]*math.Pi/180
		x, y, ok := p.forward(lam, phi)
		lam1, phi1, inside := p.inverse(x, y)
		d := math.Hypot(wrap(lam1-lam)*math.Cos(phi), phi1-phi) * s.A
		back = max(back, d)
		if !ok || !inside || !(d <= 5e-5) {
			t.Errorf("%s: %s, there and back %g m off", line, s.Name, d)
		}
		x, y = x*s.LinearUnit, y*s.LinearUnit
		d = math.Hypot(x-v[3], y-v[4])
		// PROJ turns the axes that point west or south.
		for _, a := range s.ProjectedAxes {
			if a == West || a == South {
				d = min(d, math.Hypot(x+v[3], y+v[4]), math.Hypot(x+v[4], y+v[3]))
			}
		}
		limit := 1e-5
		switch s.Method {
		case 1027, 9834: // PROJ has a series for the radius of the sphere
			limit = 1e-3
		case 9803: // PROJ leaves out the angle, see TestExamples
			limit = 1000
		case 1042, 1043: // PROJ has a constant for the co-latitude, which differs from the dataset
			limit = 4e-3
		case 9807, 9808, 9832: // PROJ takes a short series near the meridian
			limit = 3e-4
		}
		if !(d <= limit) {
			t.Errorf("%s: %s, method %d, %f %f, difference %g m", line, s.Name, s.Method, x, y, d)
		}
		n++
		worst = max(worst, d)
	}
	t.Logf("%d systems, largest difference %.2g m, there and back %.2g m", n, worst, back)
	if n < 5600 {
		t.Errorf("%d systems", n)
	}
}
