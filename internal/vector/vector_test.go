package vector

import (
	"math"
	"math/rand/v2"
	"testing"
)

func random(r *rand.Rand, n int) []float32 {
	v := make([]float32, n)
	for i := range v {
		v[i] = float32(r.NormFloat64())
	}
	return v
}

func close(a, b, by float64) bool { return math.Abs(a-b) <= by*max(1, math.Abs(a), math.Abs(b)) }

func TestDistances(t *testing.T) {
	r := rand.New(rand.NewPCG(1, 2))
	for n := range 100 {
		a, b := random(r, n), random(r, n)
		var want Sums
		for i := range a {
			x, y := float64(a[i]), float64(b[i])
			want.AB += x * y
			want.AA += x * x
			want.BB += y * y
			want.Square += (x - y) * (x - y)
		}
		got := SumsOf(string(Append(nil, a)), string(Append(nil, b)))
		for _, p := range [][2]float64{{got.AB, want.AB}, {got.AA, want.AA}, {got.BB, want.BB}, {got.Square, want.Square}} {
			if !close(p[0], p[1], 1e-12) {
				t.Fatalf("%d dimensions: %v, want %v", n, got, want)
			}
		}
		if d := Dot(a, b); !close(float64(d), want.AB, 1e-5) {
			t.Errorf("%d dimensions: product %v, want %v", n, d, want.AB)
		}
		if d := Square(a, b); !close(float64(d), want.Square, 1e-5) {
			t.Errorf("%d dimensions: square %v, want %v", n, d, want.Square)
		}
	}
}

func TestEstimates(t *testing.T) {
	r := rand.New(rand.NewPCG(3, 4))
	for _, dims := range []int{1, 3, 100, 256, 384, 768, 1000, 1536} {
		turn := NewRotation(dims)
		centre := random(r, dims)
		around := func(by float32) []float32 {
			v := random(r, dims)
			for i := range v {
				v[i] = centre[i] + by*v[i]
			}
			return v
		}
		q := around(0.7)
		tc, tq := turn.Turn(centre), turn.Turn(q)
		var x Query
		x.Prepare(tq, tc)
		outside, wrong := 0, 0.0
		const n = 2000
		for range n {
			v := around(1)
			tv := turn.Turn(v)
			exact := float64(Square(v, q))
			if turned := float64(Square(tv, tq)); !close(exact, turned, 1e-3) {
				t.Fatalf("%d dimensions: rotation changes %v to %v", dims, exact, turned)
			}
			got, margin := x.Estimate(Encode(tv, tc))
			if got-margin > exact*1.0001 {
				outside++
			}
			wrong += math.Abs(got-exact) / exact
		}
		if outside > n/12 {
			t.Errorf("%d dimensions: %d of %d distances are below the bound, which is for all but a few percent", dims, outside, n)
		}
		t.Logf("%d dimensions: average error %.1f%%, %d outside", dims, 100*wrong/n, outside)
	}
}

func TestCluster(t *testing.T) {
	r := rand.New(rand.NewPCG(5, 6))
	var list [][]float32
	for i := range 600 {
		v := random(r, 32)
		v[i%3] += 40
		list = append(list, v)
	}
	centres := Cluster(list, 3)
	if len(centres) != 3 {
		t.Fatalf("%d clusters", len(centres))
	}
	counts := map[int]int{}
	for _, v := range list {
		c, _ := Nearest(v, centres)
		counts[c]++
	}
	t.Log(counts)
	same := make([][]float32, 50)
	for i := range same {
		same[i] = make([]float32, 32)
	}
	if n := len(Cluster(same, 2)); n != 1 {
		t.Errorf("%d clusters of equal vectors", n)
	}
}

func BenchmarkSquare(b *testing.B) {
	r := rand.New(rand.NewPCG(1, 2))
	x, y := random(r, 768), random(r, 768)
	for b.Loop() {
		Square(x, y)
	}
}

func BenchmarkSums(b *testing.B) {
	r := rand.New(rand.NewPCG(1, 2))
	x, y := string(Append(nil, random(r, 768))), string(Append(nil, random(r, 768)))
	for b.Loop() {
		SumsOf(x, y)
	}
}

func BenchmarkEstimate(b *testing.B) {
	r := rand.New(rand.NewPCG(1, 2))
	turn := NewRotation(768)
	code := Encode(turn.Turn(random(r, 768)), nil)
	var q Query
	q.Prepare(turn.Turn(random(r, 768)), nil)
	for b.Loop() {
		q.Estimate(code)
	}
}

func BenchmarkTurn(b *testing.B) {
	r := rand.New(rand.NewPCG(1, 2))
	turn := NewRotation(768)
	v := random(r, 768)
	for b.Loop() {
		turn.Turn(v)
	}
}
