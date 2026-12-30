package fdb

import "C"

import (
	"sync"
	"unsafe"
)

//export fundbReady
func fundbReady(m unsafe.Pointer) { (*sync.Mutex)(m).Unlock() }
