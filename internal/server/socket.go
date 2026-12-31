package server

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"sync"
	"syscall"
	"time"
)

// Unix sockets for clients on the same machine. MySQL's clients use one when they are
// told to connect to "localhost".

// longestSocket is how long a path can be: that of sockaddr_un without the final zero.
const longestSocket = 107

// socket is a listener whose file goes when it is closed.
type socket struct {
	*net.UnixListener
	path string
	file os.FileInfo // to know it again
	lock *os.File
	once sync.Once
}

// ListenSocket listens on a Unix socket. A file that a server has left there when it was
// killed is replaced. Anything else stays: a socket that somebody listens on, and files
// of other kinds. mode is who may connect, which on Linux takes the right to write.
func ListenSocket(path string, mode fs.FileMode) (net.Listener, error) {
	path, err := filepath.Abs(path)
	if err != nil {
		return nil, err
	}
	if len(path) > longestSocket {
		return nil, fmt.Errorf("the path of the socket %s has %d bytes, but the system allows %d", path, len(path), longestSocket)
	}
	// Of two servers that start at the same moment, one must not remove the socket of the other.
	lock, err := lockFile(path + ".lock")
	if err != nil {
		return nil, err
	}
	s := &socket{path: path, lock: lock}
	if err := s.listen(mode); err != nil {
		s.unlock()
		return nil, err
	}
	return s, nil
}

func (s *socket) listen(mode fs.FileMode) error {
	if err := removeStale(s.path); err != nil {
		return err
	}
	c := net.ListenConfig{Control: func(_, _ string, raw syscall.RawConn) error {
		// The file gets the mode of the descriptor, less the umask, so there is no moment
		// at which more may connect than should.
		var err error
		if e := raw.Control(func(fd uintptr) { err = syscall.Fchmod(int(fd), uint32(mode.Perm())) }); e != nil {
			return e
		}
		return err
	}}
	l, err := c.Listen(context.Background(), "unix", s.path)
	if err != nil {
		return err
	}
	s.UnixListener = l.(*net.UnixListener)
	s.SetUnlinkOnClose(false) // by Close, if it is still ours
	if err = os.Chmod(s.path, mode.Perm()); err == nil {
		s.file, err = os.Lstat(s.path)
	}
	if err != nil {
		s.UnixListener.Close()
	}
	return err
}

func (s *socket) Close() (err error) {
	s.once.Do(func() {
		if f, e := os.Lstat(s.path); e == nil && os.SameFile(f, s.file) {
			os.Remove(s.path)
		}
		err = s.UnixListener.Close()
		s.unlock()
	})
	return err
}

func (s *socket) unlock() {
	os.Remove(s.lock.Name())
	s.lock.Close()
}

// lockFile locks a file, which it creates. The lock ends with the process, however that ends.
func lockFile(name string) (*os.File, error) {
	for {
		f, err := os.OpenFile(name, os.O_CREATE|os.O_RDWR|syscall.O_NOFOLLOW, 0o600)
		if err != nil {
			return nil, err
		}
		if err := syscall.Flock(int(f.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
			f.Close()
			if errors.Is(err, syscall.EWOULDBLOCK) {
				return nil, fmt.Errorf("another server has locked %s", name)
			}
			return nil, fmt.Errorf("cannot lock %s: %w", name, err)
		}
		// Whoever had it before may have removed the file in the meantime.
		mine, err := f.Stat()
		if now, e := os.Lstat(name); err == nil && e == nil && os.SameFile(mine, now) {
			return f, nil
		}
		f.Close()
	}
}

// removeStale removes a socket on which nobody listens.
func removeStale(path string) error {
	f, err := os.Lstat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	} else if err != nil {
		return err
	}
	if f.Mode().Type() != fs.ModeSocket {
		return fmt.Errorf("%s exists and is no socket", path)
	}
	c, err := net.DialTimeout("unix", path, 2*time.Second)
	if err == nil {
		c.Close()
		return fmt.Errorf("another server listens on %s", path)
	}
	if !errors.Is(err, syscall.ECONNREFUSED) { // such as a full queue, or no permission to find out
		return fmt.Errorf("cannot tell whether %s is in use: %w", path, err)
	}
	return os.Remove(path)
}

// tenantSocket is the socket of a tenant with a port of its own.
func tenantSocket(path string, port int) string { return path + "." + strconv.Itoa(port) }

// isSocket tells whether c comes over a Unix socket, which nobody can listen to.
func isSocket(c net.Conn) bool { _, is := c.(*net.UnixConn); return is }

// origin is where a client comes from, for the log.
func origin(c net.Conn) string {
	if isSocket(c) {
		return "socket"
	}
	return c.RemoteAddr().String()
}

// listeners describes where a server listens, for its variables.
func (s *Server) listeners(all []net.Listener) (port int, bind, path string) {
	for _, l := range all {
		switch a := l.Addr().(type) {
		case *net.TCPAddr:
			port = a.Port
			if bind = a.IP.String(); a.IP.IsUnspecified() {
				bind = "*"
			}
		case *net.UnixAddr:
			path = a.Name
		}
	}
	return port, bind, path
}
