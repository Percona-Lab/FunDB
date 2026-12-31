package server

import (
	"cmp"
	"crypto/rand"
	"errors"
	"io/fs"
	"log/slog"
	rand2 "math/rand/v2"
	"net"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Tenants serves the tenants of an operator's instance, each on a port of its
// own or for one user of the instance's port, and follows what CREATE, ALTER and DROP TENANT change.
type Tenants struct {
	System *store.DB
	Host   string // to listen on
	// NoNetwork tells to listen on sockets only.
	NoNetwork bool
	// Socket is the path of the operator's Unix socket, "" if there is none. Tenants with a
	// port have theirs next to it, see tenantSocket. SocketMode is who may connect.
	Socket     string
	SocketMode fs.FileMode
	Only       []string // names of the tenants to serve, nil for all
	// New returns the server for the data of a tenant.
	New func(*store.DB) (*Server, error)
	// Peers is the address on which row locks are shared, "" if they are not.
	Peers string
	// Address is where users of tenants without a port log in.
	Address net.Addr
	// Keep is for how long such a tenant stays in memory without connections.
	// There can be many of them. The default is a minute.
	Keep time.Duration
	// NoEvents leaves it to other servers to start such tenants when their events are due.
	NoEvents bool

	version string
	list    []*store.Tenant

	mu      sync.Mutex // for the rest
	users   map[string]*store.Tenant
	running map[int64]*running
}

type running struct {
	name     string // the present one; mu of Tenants protects it
	tenant   store.Tenant
	server   *Server
	listener net.Listener
	stop     chan struct{}
	wg       sync.WaitGroup

	ready chan struct{} // closed once the above or err is there
	err   error
	using int       // connections, for a tenant without a port
	left  time.Time // when the last one ended
}

// nobody is the listener of a tenant without a port.
type nobody struct {
	addr   net.Addr
	closed chan struct{}
	once   sync.Once
}

func (n *nobody) Accept() (net.Conn, error) { <-n.closed; return nil, net.ErrClosed }
func (n *nobody) Close() error              { n.once.Do(func() { close(n.closed) }); return nil }
func (n *nobody) Addr() net.Addr            { return n.addr }

const (
	tenantsEvery = time.Second
	meterEvery   = 200 * time.Millisecond
	cleanEvery   = 10 * time.Second
	promoteEvery = 2 * time.Second
)

// Run serves until done is closed.
func (x *Tenants) Run(done <-chan struct{}) {
	t := time.NewTicker(tenantsEvery)
	defer t.Stop()
	defer func() {
		var wg sync.WaitGroup
		x.mu.Lock()
		x.users = nil
		for _, r := range x.running {
			wg.Go(r.end)
		}
		x.running = nil
		x.mu.Unlock()
		wg.Wait()
	}()
	wg := sync.WaitGroup{}
	defer wg.Wait()
	wg.Go(func() {
		t := time.NewTicker(promoteEvery)
		defer t.Stop()
		for {
			if err := x.System.PromoteBranches(done); err != nil {
				slog.Warn("cannot promote a branch", "error", err)
			}
			select {
			case <-t.C:
			case <-done:
				return
			}
		}
	})
	if !x.NoEvents {
		wg.Go(func() { x.startForEvents(done) })
	}
	cleaned := time.Now()
	for {
		if err := x.look(); err != nil {
			slog.Warn("cannot look for tenants", "error", err)
		}
		if time.Since(cleaned) > cleanEvery {
			cleaned = time.Now()
			if err := x.System.RemoveDropped(); err != nil {
				slog.Warn("cannot remove dropped tenants", "error", err)
			}
			if err := x.System.CareForBranches(); err != nil {
				slog.Warn("cannot drop old branches and snapshots", "error", err)
			}
		}
		select {
		case <-t.C:
		case <-done:
			return
		}
	}
}

func (x *Tenants) wants(t *store.Tenant) bool {
	return t.State == store.TenantActive && (x.Only == nil || slices.ContainsFunc(x.Only, func(n string) bool { return strings.EqualFold(n, t.Name) }))
}

func (x *Tenants) look() error {
	v, err := x.System.TenantsVersion()
	if err != nil {
		return err
	}
	if v != x.version || x.list == nil {
		if x.list, err = x.System.Tenants(); err != nil {
			return err
		}
		x.version = v
	}
	wanted, users := map[int64]*store.Tenant{}, map[string]*store.Tenant{}
	for _, t := range x.list {
		if !x.wants(t) {
			continue
		}
		if wanted[t.ID] = t; t.User != "" {
			users[t.User] = t
		}
	}
	var ends, starts []*running
	x.mu.Lock()
	if x.running == nil {
		x.running = map[int64]*running{}
	}
	x.users = users
	for id, r := range x.running {
		t := wanted[id]
		if t == nil || t.Port != r.tenant.Port || t.User != "" && r.using == 0 && time.Since(r.used()) > cmp.Or(x.Keep, time.Minute) {
			ends = append(ends, r)
			delete(x.running, id)
			continue
		}
		r.name = t.Name
		select {
		case <-r.ready:
			if r.err == nil {
				r.server.settings.Meter.SetLimits(t.Limits)
				if t.Branch == nil && r.server.DB.IsBranch() {
					r.server.DB.Detach()
				}
			}
		default:
		}
	}
	for id, t := range wanted {
		if t.User == "" && x.running[id] == nil {
			r := &running{name: t.Name, tenant: *t, ready: make(chan struct{})}
			x.running[id] = r
			starts = append(starts, r)
		}
	}
	x.mu.Unlock()
	for _, r := range ends {
		slog.Info("stopping a tenant", "tenant", r.tenant.Name)
		r.end()
	}
	var failed []error
	for _, r := range starts {
		if x.start(r); r.err != nil {
			failed = append(failed, errors.New("tenant "+r.tenant.Name+": "+r.err.Error()))
			continue
		}
		slog.Info("serving a tenant", "tenant", r.tenant.Name, "listen", r.listener.Addr().String())
	}
	return errors.Join(failed...)
}

// enter returns the server for a user who belongs to a tenant without a port, or
// nil for others. It starts the server if need be. leave is to be called when the
// connection ends.
func (x *Tenants) enter(user string) (s *Server, leave func(), err error) {
	x.mu.Lock()
	t := x.users[user]
	if t == nil {
		x.mu.Unlock()
		return nil, nil, nil
	}
	return x.use(t)
}

// use does this for a tenant. The caller holds mu, which it releases.
func (x *Tenants) use(t *store.Tenant) (s *Server, leave func(), err error) {
	r := x.running[t.ID]
	first := r == nil
	if first {
		r = &running{name: t.Name, tenant: *t, ready: make(chan struct{})}
		x.running[t.ID] = r
	}
	r.using++
	x.mu.Unlock()
	if first {
		if x.start(r); r.err == nil {
			slog.Info("serving a tenant", "tenant", t.Name, "user", t.User)
		}
	}
	<-r.ready
	leave = func() {
		x.mu.Lock()
		r.using--
		r.left = time.Now()
		x.mu.Unlock()
	}
	if r.err != nil {
		leave()
		return nil, nil, r.err
	}
	return r.server, leave, nil
}

// used returns when a tenant without connections was last used.
func (r *running) used() time.Time {
	select {
	case <-r.ready:
	default:
		return time.Now()
	}
	if at := r.server; r.err == nil && at.settings.EventsAt().After(r.left) {
		return at.settings.EventsAt()
	}
	return r.left
}

// startForEvents starts tenants without a port when their events are due. They execute them
// themselves then, and stay in memory while they do so.
func (x *Tenants) startForEvents(done <-chan struct{}) {
	for {
		wait := time.Minute
		due, watch, err := x.System.TenantsDue()
		if err != nil {
			slog.Warn("cannot look for events of tenants", "error", err)
			wait = tenantsEvery
		}
		// All servers wait for a different time, so that one of them is first and the
		// others need not start the tenant.
		late := time.Duration(rand2.Int64N(int64(time.Second)))
		x.mu.Lock()
		for _, t := range x.users {
			at, is := due[t.ID]
			if !is {
				continue
			}
			before := max(time.Until(at), 0)
			if x.running[t.ID] != nil { // it may stop, though
				before = max(before, tenantsEvery)
			}
			wait = min(wait, before+late)
		}
		x.mu.Unlock()
		woken := make(chan struct{})
		if err == nil {
			go func() {
				if watch.Wait() == nil {
					close(woken)
				}
			}()
		}
		timer := time.NewTimer(wait)
		select {
		case <-timer.C:
			x.startDue()
		case <-woken:
			// The list of tenants may need a moment too.
		case <-done:
		}
		timer.Stop()
		if err == nil {
			watch.Cancel()
		}
		select {
		case <-done:
			return
		default:
		}
	}
}

func (x *Tenants) startDue() {
	due, watch, err := x.System.TenantsDue()
	if err != nil {
		return // which is said the next time
	}
	watch.Cancel()
	x.mu.Lock()
	var start []*store.Tenant
	for _, t := range x.users {
		if at, is := due[t.ID]; is && x.running[t.ID] == nil && !at.After(time.Now()) {
			start = append(start, t)
		}
	}
	x.mu.Unlock()
	for _, t := range start {
		x.mu.Lock()
		if x.users[t.User] == nil { // the server stops, or the tenant is dropped
			x.mu.Unlock()
			continue
		}
		if _, leave, err := x.use(t); err != nil {
			slog.Warn("cannot start a tenant for its events", "tenant", t.Name, "error", err)
		} else {
			leave()
		}
	}
}

// start starts a tenant. After an error the next attempt begins anew.
func (x *Tenants) start(r *running) {
	if r.err = x.serve(r); r.err != nil {
		x.mu.Lock()
		if x.running[r.tenant.ID] == r {
			delete(x.running, r.tenant.ID)
		}
		x.mu.Unlock()
	}
	close(r.ready)
}

func (x *Tenants) serve(r *running) error {
	t := &r.tenant
	db := x.System.Tenant(t)
	s, err := x.New(db)
	if err != nil {
		return err
	}
	var l net.Listener = &nobody{addr: x.Address, closed: make(chan struct{})}
	var more []net.Listener
	if t.User != "" {
		if x.Socket != "" && !x.NoNetwork { // for its variables
			more = append(more, &nobody{addr: &net.UnixAddr{Name: x.Socket, Net: "unix"}, closed: make(chan struct{})})
		}
	} else {
		if !x.NoNetwork {
			if l, err = net.Listen("tcp", net.JoinHostPort(x.Host, strconv.Itoa(t.Port))); err != nil {
				return err
			}
		}
		if x.Socket != "" {
			u, err := ListenSocket(tenantSocket(x.Socket, t.Port), x.SocketMode)
			if err != nil {
				l.Close()
				return err
			}
			if x.NoNetwork {
				l = u
			} else {
				more = append(more, u)
			}
		}
	}
	if x.Peers != "" { // any port will do, the others learn it from the database
		p, err := net.Listen("tcp", net.JoinHostPort(x.Peers, "0"))
		if err == nil {
			err = db.Join(p, p.Addr().String())
		}
		if err != nil {
			for _, l := range append(more, l) {
				l.Close()
			}
			return err
		}
	}
	m := x.System.NewMeter(db, t.ID, rand.Text()) // a name that no earlier meter had
	m.SetLimits(t.Limits)
	s.settings.Meter = m
	r.server, r.listener, r.stop = s, l, make(chan struct{})
	r.wg.Go(func() {
		if err := s.Serve(l, more...); err != nil {
			slog.Error("tenant stopped", "tenant", t.Name, "error", err)
		}
	})
	r.wg.Go(func() {
		tick := time.NewTicker(meterEvery)
		defer tick.Stop()
		for last := false; !last; {
			select {
			case <-tick.C:
			case <-m.Hungry:
			case <-r.stop:
				last = true
			}
			if err := m.Tick(s.settings.Connections(), last); err != nil {
				slog.Warn("cannot account for a tenant's usage", "tenant", t.Name, "error", err)
			}
		}
	})
	return nil
}

// end closes the connections of a tenant. Statements under way fail.
func (r *running) end() {
	if <-r.ready; r.err != nil {
		return
	}
	r.server.closed.Store(true)
	r.listener.Close()
	for i := 0; i < 50; i++ {
		list := slices.DeleteFunc(r.server.settings.Sessions(), (*sql.Session).IsEvent) // which Serve ends
		for _, c := range list {
			c.Kill(true)
		}
		if len(list) == 0 {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	r.server.DB.Peers().Leave()
	close(r.stop)
	r.wg.Wait()
}
