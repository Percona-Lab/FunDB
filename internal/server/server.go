// Package server accepts MySQL client connections.
package server

import (
	"errors"
	"log/slog"
	"net"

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

	settings sql.Settings
}

// Serve accepts connections until the listener is closed.
func (s *Server) Serve(l net.Listener) error {
	if err := s.Protocol.SetInitialStatus(mysql.SERVER_STATUS_AUTOCOMMIT); err != nil {
		return err
	}
	s.Protocol.MaxAllowedPacket = sql.MaxAllowedPacket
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
	}
}
