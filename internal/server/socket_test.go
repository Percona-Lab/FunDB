package server

import (
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"testing"
)

func TestSocketFiles(t *testing.T) {
	path := filepath.Join(t.TempDir(), "s")
	refused := func(at, why string) {
		t.Helper()
		if l, err := ListenSocket(at, 0o777); err == nil {
			l.Close()
			t.Fatalf("no error, but expected %q", why)
		} else if !strings.Contains(err.Error(), why) {
			t.Fatalf("%v, not %q", err, why)
		}
	}
	there := func(name string) bool { _, err := os.Lstat(name); return err == nil }

	defer syscall.Umask(syscall.Umask(0o077))
	for _, mode := range []os.FileMode{0o777, 0o660} {
		l, err := ListenSocket(path, mode)
		if err != nil {
			t.Fatal(err)
		}
		if f, err := os.Stat(path); err != nil || f.Mode().Perm() != mode {
			t.Errorf("mode %v (%v), not %v", f.Mode(), err, mode)
		}
		refused(path, "another server has locked")
		l.Close()
		l.Close()
		if there(path) || there(path+".lock") {
			t.Error("files stay")
		}
	}

	// A server that was killed leaves its files, but no lock.
	left := func() *net.UnixListener {
		l, err := net.ListenUnix("unix", &net.UnixAddr{Name: path})
		if err != nil {
			t.Fatal(err)
		}
		l.SetUnlinkOnClose(false)
		return l
	}
	left().Close()
	os.WriteFile(path+".lock", nil, 0o600)
	l, err := ListenSocket(path, 0o777)
	if err != nil {
		t.Fatal(err)
	}
	if c, err := net.Dial("unix", path); err != nil {
		t.Error(err)
	} else {
		c.Close()
	}
	// Somebody has replaced it, and that stays.
	os.Remove(path)
	other := left()
	l.Close()
	if !there(path) {
		t.Error("removed the socket of another server")
	}
	// One that does not know the lock, such as mysqld, is in the way.
	refused(path, "another server listens")
	other.Close()
	os.Remove(path)

	for _, make := range []func() error{
		func() error { return os.WriteFile(path, []byte("data"), 0o600) },
		func() error { return os.Mkdir(path, 0o700) },
		func() error { return os.Symlink("/nowhere", path) },
	} {
		if err := make(); err != nil {
			t.Fatal(err)
		}
		if refused(path, "is no socket"); !there(path) || there(path+".lock") {
			t.Error("the file is gone, or the lock is not")
		}
		os.Remove(path)
	}
	refused(filepath.Join(t.TempDir(), "none", "s"), "no such file")
	refused("/tmp/"+strings.Repeat("x", 120), "107")

	// Of many that begin at once, one succeeds.
	left().Close()
	var wg sync.WaitGroup
	var mu sync.Mutex
	var won []net.Listener
	for range 20 {
		wg.Go(func() {
			if l, err := ListenSocket(path, 0o777); err == nil {
				mu.Lock()
				defer mu.Unlock()
				won = append(won, l)
			}
		})
	}
	wg.Wait()
	if len(won) != 1 {
		t.Fatalf("%d servers have the socket", len(won))
	}
	won[0].Close()
}
