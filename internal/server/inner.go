package server

import (
	"context"
	"errors"
	"fmt"
	"net"
	"strings"
	"sync/atomic"
)

// inner is the server's side of a connection from within the process. It belongs to
// a client whose own connection is encrypted, or comes from this machine.
type inner struct {
	net.Conn
	from net.Addr // the client
	left atomic.Bool
}

func (i *inner) RemoteAddr() net.Addr { return i.from }

func isInner(c net.Conn) bool { _, is := c.(*inner); return is }

// outer is the other side.
type outer struct {
	net.Conn
	to *inner
}

func (o *outer) Close() error {
	o.to.left.Store(true)
	return o.Conn.Close()
}

// Dial connects to the instance, or to that of a tenant with a port of its own if
// tenant is not empty. For accounts, the client comes from the address from.
func (s *Server) Dial(ctx context.Context, tenant string, from net.Addr) (net.Conn, error) {
	to := s
	if tenant != "" {
		if to = nil; s.Tenants != nil {
			to = s.Tenants.named(tenant)
		}
		if to == nil {
			return nil, fmt.Errorf("this server has no tenant %q with a port of its own", tenant)
		}
	}
	if to.closed.Load() {
		return nil, errors.New("the server ends")
	}
	a, b := net.Pipe()
	i := &inner{Conn: a, from: from}
	go to.handle(i)
	return &outer{b, i}, nil
}

// named returns the instance of a tenant with a port, or nil.
func (x *Tenants) named(name string) *Server {
	x.mu.Lock()
	defer x.mu.Unlock()
	for _, r := range x.running {
		select {
		case <-r.ready:
			if r.err == nil && r.tenant.Port > 0 && strings.EqualFold(r.name, name) {
				return r.server
			}
		default:
		}
	}
	return nil
}
