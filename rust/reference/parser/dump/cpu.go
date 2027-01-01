package main

import "syscall"

// cpu is the CPU time of all threads in nanoseconds, with the garbage collector.
func cpu() int64 {
	var u syscall.Rusage
	check(syscall.Getrusage(syscall.RUSAGE_SELF, &u))
	return u.Utime.Nano() + u.Stime.Nano()
}
