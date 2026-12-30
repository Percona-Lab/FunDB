//go:build !amd64

package vector

const fast = false

func dot32(a, b *float32, n int) float32        { panic("no AVX2") }
func square32(a, b *float32, n int) float32     { panic("no AVX2") }
func sums64(a, b *byte, n int, out *[4]float64) { panic("no AVX2") }
