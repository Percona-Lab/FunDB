//go:build !linux

package test

import osexec "os/exec"

func endWithTests(*osexec.Cmd) {}
