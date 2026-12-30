package agents

import (
	"context"
	"crypto/tls"
	"errors"
	"log/slog"
	"net"
	"net/http"
	"strings"
	"time"

	"github.com/go-sql-driver/mysql"
	"github.com/modelcontextprotocol/go-sdk/mcp"
)

// HTTP serves agents at /mcp, and those of a tenant with a port of its own at
// /mcp/NAME. Each request has a user and a password of FunDB, as in HTTP's basic
// authentication.
type HTTP struct {
	// Dial connects to the instance, or to a tenant, for a client from an address.
	Dial    func(ctx context.Context, tenant string, from net.Addr) (net.Conn, error)
	Writes  bool
	Timeout time.Duration
	Version string
}

type agentKey struct{}

// Handler returns what to serve.
func (h *HTTP) Handler() http.Handler {
	to := mcp.NewStreamableHTTPHandler(func(r *http.Request) *mcp.Server {
		o, known := r.Context().Value(agentKey{}).(Options)
		if !known {
			return nil
		}
		return New(o)
	}, &mcp.StreamableHTTPOptions{Stateless: true, JSONResponse: true})
	return http.NewCrossOriginProtection().Handler(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		tenant, found := strings.CutPrefix(r.URL.Path, "/mcp")
		if tenant = strings.Trim(tenant, "/"); !found || strings.Contains(tenant, "/") || r.URL.Path == "/mcp"+tenant && tenant != "" {
			http.NotFound(w, r)
			return
		}
		o := Options{Writes: h.Writes, Timeout: h.Timeout, Version: h.Version, Database: r.URL.Query().Get("database")}
		from, err := net.ResolveTCPAddr("tcp", r.RemoteAddr)
		if err != nil {
			http.Error(w, "an unknown address", http.StatusBadRequest)
			return
		}
		o.Dial = func(ctx context.Context) (net.Conn, error) { return h.Dial(ctx, tenant, from) }
		var given bool
		if o.User, o.Password, given = r.BasicAuth(); !given || o.User == "" {
			unauthorized(w, "log in with a user and password of FunDB (basic authentication)")
			return
		}
		ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
		defer cancel()
		if err := Check(ctx, o); err != nil {
			var my *mysql.MySQLError
			if errors.As(err, &my) && (my.Number == 1045 || my.Number == 3118 || my.Number == 1862) {
				unauthorized(w, my.Message)
				return
			}
			slog.Warn("an agent cannot connect", "remote", r.RemoteAddr, "error", err)
			http.Error(w, err.Error(), http.StatusServiceUnavailable)
			return
		}
		to.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), agentKey{}, o)))
	}))
}

func unauthorized(w http.ResponseWriter, why string) {
	w.Header().Set("WWW-Authenticate", `Basic realm="FunDB", charset="UTF-8"`)
	http.Error(w, why, http.StatusUnauthorized)
}

// Listen serves h on address until the returned server is closed. Passwords come
// with each request, so without TLS it has to be an address of this machine.
func Listen(address string, h *HTTP, t *tls.Config) (*http.Server, net.Addr, error) {
	l, err := net.Listen("tcp", address)
	if err != nil {
		return nil, nil, err
	}
	if a := l.Addr().(*net.TCPAddr); t == nil && !a.IP.IsLoopback() {
		l.Close()
		return nil, nil, errors.New("without TLS it can only listen on this machine, such as on 127.0.0.1, because passwords would be readable")
	}
	s := &http.Server{Handler: h.Handler(), ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 2 * time.Minute}
	if t != nil {
		s.TLSConfig = t.Clone()
		s.TLSConfig.NextProtos = nil
		go s.ServeTLS(l, "", "")
	} else {
		go s.Serve(l)
	}
	return s, l.Addr(), nil
}
