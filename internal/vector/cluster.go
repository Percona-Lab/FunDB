package vector

import (
	"math"
	"math/rand/v2"
	"runtime"
	"sync"
)

// Nearest returns which of the centres is nearest to v, and the square of the distance.
func Nearest(v []float32, centres [][]float32) (at int, square float32) {
	square = float32(math.Inf(1))
	for i, c := range centres {
		if d := Square(v, c); d < square {
			at, square = i, d
		}
	}
	return at, square
}

// Cluster divides vectors into n clusters of similar size by k-means, and returns the
// centres. There are fewer if there are not enough different vectors.
func Cluster(list [][]float32, n int) [][]float32 {
	if n = min(n, len(list)); n < 1 {
		return nil
	}
	random := rand.New(rand.NewPCG(uint64(len(list)), uint64(n)))
	size := len(list[0])
	centres := make([][]float32, n)
	order := random.Perm(len(list))
	for i := range centres {
		centres[i] = append([]float32(nil), list[order[i]]...)
	}
	if n == 2 { // two that are far apart
		far := float32(-1)
		for _, i := range order[:min(len(order), 64)] {
			if d := Square(list[i], centres[0]); d > far {
				far = d
				copy(centres[1], list[i])
			}
		}
	}
	own := make([]int, len(list))
	for i := range own {
		own[i] = -1
	}
	for round := 0; round < 12; round++ {
		moved := assign(list, centres, own)
		if moved <= len(list)/200 {
			break
		}
		counts := make([]int, n)
		sums := make([][]float64, n)
		for i := range sums {
			sums[i] = make([]float64, size)
		}
		for i, v := range list {
			c := own[i]
			counts[c]++
			for j, x := range v {
				sums[c][j] += float64(x)
			}
		}
		largest := 0
		for c := range counts {
			if counts[c] > counts[largest] {
				largest = c
			}
		}
		for c := range centres {
			if counts[c]*8 < len(list)/n && counts[largest]*2 > counts[c] { // nearly empty: take a part of the largest one
				for {
					if i := random.IntN(len(list)); own[i] == largest || counts[largest] == 0 {
						copy(centres[c], list[i])
						break
					}
				}
				continue
			}
			for j := range centres[c] {
				centres[c][j] = float32(sums[c][j] / float64(counts[c]))
			}
		}
	}
	assign(list, centres, own)
	used := make([]bool, n)
	for _, c := range own {
		used[c] = true
	}
	out := centres[:0]
	for i, c := range centres {
		if used[i] {
			out = append(out, c)
		}
	}
	return out
}

// assign notes the nearest centre of each vector and returns how many have changed.
func assign(list, centres [][]float32, own []int) (moved int) {
	workers := min(runtime.GOMAXPROCS(0), len(list)*len(centres)/4096+1)
	counts := make([]int, workers)
	var wg sync.WaitGroup
	for w := range workers {
		wg.Go(func() {
			for i := w * len(list) / workers; i < (w+1)*len(list)/workers; i++ {
				if c, _ := Nearest(list[i], centres); c != own[i] {
					own[i] = c
					counts[w]++
				}
			}
		})
	}
	wg.Wait()
	for _, n := range counts {
		moved += n
	}
	return moved
}
