//go:build !cgo

package memory

// Programs without C code have no memory of its allocator to give back.
func trim() {}
