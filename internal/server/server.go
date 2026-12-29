// Package server accepts MySQL client connections.
package server

import (
	"errors"
	"log/slog"
	"net"
	"syscall"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/server"

	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Server serves one FunDB keyspace.
type Server struct {
	DB       *store.DB
	Protocol *server.Server
	Auth     server.AuthenticationHandler

	// Memory is how large the heap may grow before statements that need more
	// fail, 0 for any size.
	Memory int64

	settings sql.Settings
}

// Serve accepts connections until the listener is closed.
func (s *Server) Serve(l net.Listener) error {
	if err := s.Protocol.SetInitialStatus(mysql.SERVER_STATUS_AUTOCOMMIT); err != nil {
		return err
	}
	s.Protocol.MaxAllowedPacket = sql.MaxAllowedPacket
	s.settings.Memory = s.Memory
	done := make(chan struct{})
	defer close(done)
	go s.watch(done)
	for {
		c, err := l.Accept()
		if errors.Is(err, net.ErrClosed) {
			return nil
		}
		if err != nil {
			return err
		}
		go s.handle(c)
	}
}

func (s *Server) handle(nc net.Conn) {
	defer nc.Close()
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while serving a connection", "remote", nc.RemoteAddr().String(), "panic", r)
		}
	}()
	session := sql.NewSession(s.DB, &s.settings)
	session.Hangup = func() { nc.Close() }
	session.Gone = func() bool { return gone(nc) }
	defer session.Close()
	conn, err := s.Protocol.NewCustomizedConn(nc, s.Auth, session)
	if err != nil {
		slog.Info("connection rejected", "remote", nc.RemoteAddr().String(), "error", err.Error())
		return
	}
	session.Attach(conn)
	for !conn.Closed() {
		if err := conn.HandleCommand(); err != nil {
			return // the client went away
		}
		if session.Killed() {
			return
		}
	}
}

// watch ends statements whose client has gone.
func (s *Server) watch(done chan struct{}) {
	t := time.NewTicker(time.Second)
	defer t.Stop()
	for {
		select {
		case <-done:
			return
		case <-t.C:
		}
		for _, c := range s.settings.Sessions() {
			if c.Busy() > time.Second && c.Gone() {
				c.Kill(true)
			}
		}
	}
}

// gone reports whether the other side has closed the connection.
func gone(c net.Conn) bool {
	sc, isSocket := c.(syscall.Conn)
	if !isSocket {
		return false
	}
	raw, err := sc.SyscallConn()
	if err != nil {
		return true
	}
	closed := false
	err = raw.Control(func(fd uintptr) {
		var b [1]byte
		n, _, err := syscall.Recvfrom(int(fd), b[:], syscall.MSG_PEEK|syscall.MSG_DONTWAIT)
		closed = n == 0 && err == nil || errors.Is(err, syscall.ECONNRESET)
	})
	return closed || err != nil
}
