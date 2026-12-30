package vector

import "golang.org/x/sys/cpu"

var fast = cpu.X86.HasAVX2 && cpu.X86.HasFMA

//go:noescape
func dot32(a, b *float32, n int) float32

//go:noescape
func square32(a, b *float32, n int) float32

//go:noescape
func sums64(a, b *byte, n int, out *[4]float64)
