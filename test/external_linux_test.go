package test

import (
	osexec "os/exec"
	"syscall"
)

// endWithTests has a process end when that of the tests does, however that happens.
func endWithTests(c *osexec.Cmd) { c.SysProcAttr = &syscall.SysProcAttr{Pdeathsig: syscall.SIGKILL} }
