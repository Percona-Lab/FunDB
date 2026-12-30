package store

import (
	"math"
	"testing"
)

func TestGovernorAdjusts(t *testing.T) {
	const mb = 1 << 20
	usual := []float64{0.012, 0.010, 0.011}
	for _, c := range []struct {
		what          string
		allowed, took float64
		rate          float64 // that there really was, of 8 MB/s
		limited       bool
		others        float64 // transactions per second
		want          float64
	}{
		{"nobody suffers", 0.1, 0.0105, 8 * mb, false, 1000, 16 * mb},
		{"it cannot go faster", 0.1, 0.0105, 2 * mb, false, 1000, 8 * mb},
		{"a bit too fast", 0.1, 0.0112, 8 * mb, false, 1000, 8 * mb / 1.2},
		{"much too fast", 0.1, 0.03, 8 * mb, false, 1000, 4 * mb},
		{"hardly anybody is there", 0.1, 0.015, 8 * mb, false, 10, 16 * mb},
		{"a server is behind", 0.1, 0.010, 8 * mb, true, 1000, 4 * mb},
		{"it is not known", 0.1, 0, 8 * mb, false, 1000, 4 * mb},
		{"it does not matter", math.Inf(1), 1, 8 * mb, false, 1000, 16 * mb},
		{"but it does if a server is behind", math.Inf(1), 1, 8 * mb, true, 1000, 4 * mb},
	} {
		g := &governor{allowed: c.allowed, rate: 8 * mb}
		g.adjust(usual, c.took, c.rate, c.limited, c.others)
		if math.Abs(g.rate/c.want-1) > 0.001 {
			t.Errorf("%s: %.0f, want %.0f", c.what, g.rate, c.want)
		}
	}
}
