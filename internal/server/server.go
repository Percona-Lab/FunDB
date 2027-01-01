// Package server accepts MySQL client connections.
package server

import (
	"crypto/rand"
	"crypto/rsa"
	"crypto/tls"
	"errors"
	"log/slog"
	"net"
	"slices"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/go-mysql-org/go-mysql/mysql"
	"github.com/go-mysql-org/go-mysql/server"

	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Server serves one FunDB keyspace.
type Server struct {
	DB *store.DB

	// Memory is how much the process may use before statements that need more
	// fail, 0 for any size.
	Memory int64
	// TransactionMemory is how much of it the changes of one transaction may need, 0 for half.
	TransactionMemory int64

	// LoadDirectory has the files that LOAD DATA may read on this machine and INTO OUTFILE
	// writes, "" for none.
	LoadDirectory string
	// Spool is the directory in which DuckDB files are made, DuckDB the path of its library,
	// "" for the usual ones.
	Spool, DuckDB string
	// StorageHosts are the patterns for hosts to which tenants can export.
	StorageHosts []string

	// NoEvents leaves the execution of events to other servers.
	NoEvents bool
	// Idle leaves all work in the background to other servers, for tests.
	Idle bool

	// Secret encrypts the stored passwords of replication sources, if it is set.
	Secret []byte

	// Tenants has the users that belong to a tenant without a port, or is nil.
	Tenants *Tenants

	protocols [3]*server.Server // by store.Compat
	logins    sync.Map          // net.Conn to *login
	passwords sync.Map          // store.AccountName to remembered
	settings  sql.Settings
	closed    atomic.Bool
}

// loginKey protects passwords on connections without TLS. It takes a while to
// make, so all tenants of a process share it.
var loginKey = sync.OnceValues(func() (*rsa.PrivateKey, error) { return rsa.GenerateKey(rand.Reader, 2048) })

// New returns a server whose accounts log in with plugin unless they say
// something else; "" stands for what is usual in the compatibility mode. tlsConfig may be nil.
func New(db *store.DB, plugin string, tlsConfig *tls.Config) (*Server, error) {
	if plugin != "" && !slices.Contains(sql.AuthPlugins, plugin) {
		return nil, errors.New("unknown authentication plugin " + plugin)
	}
	key, err := loginKey()
	if err != nil {
		return nil, err
	}
	s := &Server{DB: db}
	s.settings.AuthPlugin = plugin
	s.settings.Accounts = db.NewAccountMeters(rand.Text())
	p, err := newProvider(s, key)
	if err != nil {
		return nil, err
	}
	for i := range s.protocols {
		c := store.Compat(i)
		x := server.NewServerWithAuth(sql.VersionOf(c), 255, s.settings.PluginFor(c), key, tlsConfig, p)
		if err := x.SetCapability(mysql.CLIENT_FOUND_ROWS | mysql.CLIENT_LOCAL_FILES | mysql.CLIENT_MULTI_STATEMENTS | mysql.CLIENT_MULTI_RESULTS); err != nil {
			return nil, err
		}
		x.MaxAllowedPacket = sql.MaxAllowedPacket
		s.protocols[i] = x
	}
	c, err := db.Compat()
	if err != nil {
		return nil, err
	}
	s.settings.Adopt(c)
	return s, nil
}

// AuthPlugin returns how new accounts log in.
func (s *Server) AuthPlugin() string { return s.settings.PluginFor(s.settings.Compat()) }

// RequireSecureTransport refuses clients that come over a network without TLS.
func (s *Server) RequireSecureTransport() { s.settings.RequireSecureTransport() }

// LogSlow logs statements that take longer than limit.
func (s *Server) LogSlow(limit time.Duration) { s.settings.LogSlow(limit) }

// Version returns the version that clients are told.
func (s *Server) Version() string { return sql.VersionOf(s.settings.Compat()) }

// Serve accepts connections until l is closed, which then closes the more listeners, too.
// l gives the server its name for others.
func (s *Server) Serve(l net.Listener, more ...net.Listener) error {
	s.settings.Reachable(s.listeners(append([]net.Listener{l}, more...)))
	s.settings.Memory, s.settings.TransactionMemory, s.settings.LoadDirectory = s.Memory, s.TransactionMemory, s.LoadDirectory
	s.settings.Spool, s.settings.DuckDB, s.settings.StorageHosts = s.Spool, s.DuckDB, s.StorageHosts
	s.settings.Start()
	s.settings.OpenLog(s.DB)
	done := make(chan struct{})
	var wg sync.WaitGroup
	defer func() { close(done); wg.Wait() }()
	go s.watch(done)
	if s.Secret != nil {
		s.settings.Secret = sql.SecretKey(s.Secret)
	}
	wg.Go(func() { s.settings.GuardMemory(done) })
	wg.Go(func() { s.meterAccounts(done) })
	if !s.Idle {
		wg.Go(func() { s.settings.MaintainLog(done) })
		wg.Go(func() { s.settings.LookAfterTables(s.DB, done) })
		if !s.NoEvents {
			wg.Go(func() { s.settings.RunEvents(s.DB, done) })
		}
		wg.Go(func() { sql.NewReplicator(s.DB, &s.settings, l.Addr().String()).Run(done) })
	}
	for _, m := range more {
		defer m.Close()
		go s.accept(m)
	}
	s.accept(l)
	return nil
}

// accept serves the clients of one listener until it is closed.
func (s *Server) accept(l net.Listener) {
	for {
		c, err := l.Accept()
		if errors.Is(err, net.ErrClosed) {
			return
		}
		if err != nil { // such as too many open files, or a client that has left again
			slog.Warn("cannot accept a connection", "error", err)
			time.Sleep(50 * time.Millisecond)
			continue
		}
		go s.handle(c)
	}
}

// meterAccounts looks after what accounts use until done is closed.
func (s *Server) meterAccounts(done <-chan struct{}) {
	all := s.settings.Accounts
	tick := time.NewTicker(meterEvery)
	defer tick.Stop()
	var told time.Time
	for last := false; !last; {
		select {
		case <-tick.C:
		case <-all.Hungry:
		case <-done:
			last = true
		}
		if err := all.Tick(last); err != nil && time.Since(told) > time.Minute {
			told = time.Now()
			slog.Warn("cannot account for what users do", "error", err)
		}
	}
}

func (s *Server) handle(nc net.Conn) {
	defer nc.Close()
	defer func() {
		if r := recover(); r != nil {
			slog.Error("panic while serving a connection", "remote", origin(nc), "panic", r)
		}
	}()
	h := &handler{Session: sql.NewSession(s.DB, &s.settings)}
	h.Hangup = func() { nc.Close() }
	h.Gone = func() bool { return gone(nc) }
	l := s.newLogin(nc, h)
	s.logins.Store(nc, l)
	defer s.logins.Delete(nc)
	defer func() { h.Close(); l.leave() }()
	h.CountConnection()
	protocol := s.protocols[s.settings.Compat()]
	if err := protocol.SetInitialStatus(h.InitialStatus()); err != nil {
		slog.Error("cannot greet a client", "error", err)
		return
	}
	conn, err := protocol.NewCustomizedConn(nc, l, h)
	if err != nil {
		slog.Info("connection rejected", "remote", origin(nc), "error", err.Error())
		return
	}
	h.conn = conn
	h.Attach(conn)
	h.Cursor = true // unless it is known better
	handle := conn.HandleCommand
	if l := newLean(conn); l != nil {
		l.count = h.countTraffic
		l.cursor = func(on bool) { h.Cursor = on }
		handle = l.handle
	}
	for !conn.Closed() && !l.server.closed.Load() {
		if err := handle(); err != nil {
			return // the client went away
		}
		if h.Killed() {
			return
		}
	}
}

// handler passes the commands of a connection to its session, which clients can
// exchange for a new one.
type handler struct {
	*sql.Session
	conn *server.Conn
}

// countTraffic is for the present session.
func (h *handler) countTraffic(in, out int64) { h.CountTraffic(in, out) }

// HandleOtherCommand implements server.Handler.
func (h *handler) HandleOtherCommand(cmd byte, data []byte) error {
	if cmd != mysql.COM_RESET_CONNECTION {
		return h.Session.HandleOtherCommand(cmd, data)
	}
	if err := h.conn.ResetStmts(); err != nil {
		return err
	}
	h.Session = h.Renew()
	return nil
}

// HandleChangeUser implements server.ChangeUserHandler. The new user has been
// authenticated and signed in.
func (h *handler) HandleChangeUser(_, schema string) error {
	if h.Session = h.Renew(); schema == "" {
		h.LeaveDB()
		return nil
	}
	return h.UseDB(schema)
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
	if i, isInner := c.(*inner); isInner {
		return i.left.Load()
	}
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
