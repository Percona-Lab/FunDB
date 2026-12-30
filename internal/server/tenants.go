package server

import (
	"crypto/rand"
	"errors"
	"log/slog"
	"net"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// Tenants serves the tenants of an operator's instance, each on a port of its
// own, and follows what CREATE, ALTER and DROP TENANT change.
type Tenants struct {
	System *store.DB
	Host   string   // to listen on
	Only   []string // names of the tenants to serve, nil for all
	// New returns the server for the data of a tenant.
	New func(*store.DB) (*Server, error)
	// Peers is the address on which row locks are shared, "" if they are not.
	Peers string

	id      string
	running map[int64]*running
}

type running struct {
	tenant   store.Tenant
	server   *Server
	listener net.Listener
	stop     chan struct{}
	wg       sync.WaitGroup
}

const (
	tenantsEvery = time.Second
	meterEvery   = 200 * time.Millisecond
	cleanEvery   = 10 * time.Second
)

// Run serves until done is closed.
func (x *Tenants) Run(done <-chan struct{}) {
	x.id, x.running = rand.Text(), map[int64]*running{}
	t := time.NewTicker(tenantsEvery)
	defer t.Stop()
	defer func() {
		var wg sync.WaitGroup
		for _, r := range x.running {
			wg.Go(r.end)
		}
		wg.Wait()
	}()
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
	list, err := x.System.Tenants()
	if err != nil {
		return err
	}
	wanted := map[int64]*store.Tenant{}
	for _, t := range list {
		if x.wants(t) {
			wanted[t.ID] = t
		}
	}
	for id, r := range x.running {
		if t := wanted[id]; t == nil || t.Port != r.tenant.Port {
			slog.Info("stopping a tenant", "tenant", r.tenant.Name)
			r.end()
			delete(x.running, id)
		}
	}
	var failed []error
	for id, t := range wanted {
		r := x.running[id]
		if r == nil {
			if r, err = x.start(t); err != nil {
				failed = append(failed, errors.New("tenant "+t.Name+": "+err.Error()))
				continue
			}
			x.running[id] = r
			slog.Info("serving a tenant", "tenant", t.Name, "listen", r.listener.Addr().String())
		}
		r.tenant = *t
		r.server.settings.Meter.SetLimits(t.Limits)
	}
	return errors.Join(failed...)
}

func (x *Tenants) start(t *store.Tenant) (*running, error) {
	db := x.System.Tenant(t.ID)
	s, err := x.New(db)
	if err != nil {
		return nil, err
	}
	l, err := net.Listen("tcp", net.JoinHostPort(x.Host, strconv.Itoa(t.Port)))
	if err != nil {
		return nil, err
	}
	if x.Peers != "" { // any port will do, the others learn it from the database
		p, err := net.Listen("tcp", net.JoinHostPort(x.Peers, "0"))
		if err == nil {
			err = db.Join(p, p.Addr().String())
		}
		if err != nil {
			l.Close()
			return nil, err
		}
	}
	m := x.System.NewMeter(db, t.ID, x.id)
	m.SetLimits(t.Limits)
	s.settings.Meter = m
	r := &running{tenant: *t, server: s, listener: l, stop: make(chan struct{})}
	r.wg.Go(func() {
		if err := s.Serve(l); err != nil {
			slog.Error("tenant stopped", "tenant", t.Name, "error", err)
		}
	})
	r.wg.Go(func() {
		tick := time.NewTicker(meterEvery)
		defer tick.Stop()
		for last := false; !last; {
			select {
			case <-tick.C:
			case <-r.stop:
				last = true
			}
			if err := m.Tick(s.settings.Connections(), last); err != nil {
				slog.Warn("cannot account for a tenant's usage", "tenant", t.Name, "error", err)
			}
		}
	})
	return r, nil
}

// end closes the connections of a tenant. Statements under way fail.
func (r *running) end() {
	r.server.closed.Store(true)
	r.listener.Close()
	for i := 0; i < 50; i++ {
		list := r.server.settings.Sessions()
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
