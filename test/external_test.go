package test

import (
	"bytes"
	"crypto/tls"
	"database/sql"
	"errors"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	osexec "os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// With FUNDB_SERVER, the path of a fundb program, the tests start that program
// and know it only over the network. So they can check any version, written in
// any language. Without it, the servers run in the process of the tests, and more
// tests can run, those that look inside. README.md has what the program has to offer.
var external = os.Getenv("FUNDB_SERVER")

// metrics returns those of the server at addr.
func metrics(t *testing.T) string {
	t.Helper()
	return page(t, metricsAt[0])
}

// inside skips a test that needs to look inside the server.
func inside(t *testing.T) {
	t.Helper()
	if external != "" {
		t.Skip("looks inside the server")
	}
}

// how says how to start a server.
type how struct {
	host      string        // of the address for clients, 127.0.0.1 if it is ""
	metrics   bool          // has metrics
	mcp       bool          // is open to agents
	writes    bool          // who can change data
	tenants   bool          // serves the tenants of the keyspace, too
	peers     bool          // shares row locks with the other servers
	idle      bool          // leaves work in the background to others
	clock     time.Duration // is how much the clock for events is ahead
	cert, key string        // files for TLS
	mode      store.Compat
	outside   bool // is a process of its own in any case
}

// program is a server that runs.
type program struct {
	keyspace     string
	addr         string
	metrics, mcp string // URLs
	db           *instance
	stop         func()
	process      *os.Process // nil in the process of the tests
}

// start starts a server for a keyspace with the account root and a password.
func start(keyspace, password string, h how) (*program, error) {
	if h.host == "" {
		h.host = "127.0.0.1"
	}
	if external != "" || h.outside {
		return startOutside(keyspace, password, h)
	}
	return startInside(keyspace, password, h)
}

// started is start for a test, which also stops the server in the end.
func started(t *testing.T, keyspace, password string, h how) *program {
	t.Helper()
	p, err := start(keyspace, password, h)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(p.stop)
	return p
}

// programFile returns the path of the program, which is built if nobody gives one.
var programFile = sync.OnceValues(func() (string, error) {
	if external != "" {
		return external, nil
	}
	if s := os.Getenv("FUNDB_BINARY"); s != "" {
		return s, nil
	}
	name := filepath.Join(os.TempDir(), fmt.Sprintf("fundb-built-%d", os.Getpid()))
	if out, err := osexec.Command("go", "build", "-o", name, "../cmd/fundb").CombinedOutput(); err != nil {
		return "", fmt.Errorf("%w: %s", err, out)
	}
	return name, nil
})

func removeProgram() {
	os.Remove(filepath.Join(os.TempDir(), fmt.Sprintf("fundb-built-%d", os.Getpid())))
}

var given sync.Map // ports that freeAddresses has returned

// freeAddresses returns addresses that nobody listens on. The ports are below those that
// connections take.
func freeAddresses(hosts ...string) (list []string, err error) {
	for _, h := range hosts {
		for try := 0; ; try++ {
			port := 20000 + rand.IntN(12000)
			if _, was := given.LoadOrStore(port, true); was && try < 1000 {
				continue
			}
			at := net.JoinHostPort(h, strconv.Itoa(port))
			l, err := net.Listen("tcp", at)
			if err == nil {
				l.Close()
				list = append(list, at)
				break
			}
			if try >= 1000 {
				return nil, err
			}
		}
	}
	return list, nil
}

// startOutside starts a process. It tries again if that ends at once, as others may have taken
// an address.
func startOutside(keyspace, password string, h how) (p *program, err error) {
	for range 3 {
		if p, err = startProcess(keyspace, password, h); !errors.Is(err, errEnded) {
			break
		}
	}
	return p, err
}

var errEnded = errors.New("the server ended")

func startProcess(keyspace, password string, h how) (*program, error) {
	file, err := programFile()
	if err != nil {
		return nil, err
	}
	at, err := freeAddresses(h.host, "127.0.0.1", "127.0.0.1", "127.0.0.1", "127.0.0.1")
	if err != nil {
		return nil, err
	}
	p := &program{keyspace: keyspace, addr: at[0], db: &instance{keyspace: keyspace, addr: at[0], password: password, probe: "http://" + at[1]}}
	args := []string{"-listen", at[0], "-keyspace", keyspace, "-cluster-file", os.Getenv("FDB_CLUSTER_FILE"), "-load-directory", loadDirectory}
	if h.metrics {
		args, p.metrics = append(args, "-metrics-listen", at[2]), "http://"+at[2]
	}
	if h.mcp {
		args, p.mcp = append(args, "-mcp-listen", at[3]), "http://"+at[3]
	}
	if h.writes {
		args = append(args, "-mcp-allow-writes")
	}
	if h.peers {
		args = append(args, "-peer-listen", at[4])
	}
	if h.tenants {
		args = append(args, "-tenants", "all", "-tenant-storage-hosts", strings.Join(tenantStorage, ","))
	}
	if h.cert != "" {
		args = append(args, "-tls-cert", h.cert, "-tls-key", h.key)
	}
	if h.mode != store.MySQL97 {
		args = append(args, "-compatibility", h.mode.String())
	}
	if s := os.Getenv("DUCKDB_LIBRARY"); s != "" {
		args = append(args, "-duckdb-library", s)
	}
	c := osexec.Command(file, args...)
	c.Env = append(os.Environ(), "FUNDB_PASSWORD="+password, "FUNDB_TEST_LISTEN="+at[1], "FUNDB_TEST_SMALL=1")
	if h.idle {
		c.Env = append(c.Env, "FUNDB_TEST_IDLE=1")
	}
	if h.clock != 0 {
		c.Env = append(c.Env, "FUNDB_TEST_EVENT_CLOCK="+h.clock.String())
	}
	var said bytes.Buffer
	if name := os.Getenv("FUNDB_SERVER_LOG"); name != "" {
		f, err := os.OpenFile(name, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
		if err != nil {
			return nil, err
		}
		defer f.Close()
		c.Stderr = f
	} else {
		c.Stderr = &said
	}
	endWithTests(c)
	if err := c.Start(); err != nil {
		return nil, err
	}
	p.process = c.Process
	ended := make(chan struct{})
	go func() { c.Wait(); close(ended) }()
	p.stop = sync.OnceFunc(func() { // as an operator does, and by force if that takes too long
		c.Process.Signal(syscall.SIGCONT)
		c.Process.Signal(os.Interrupt)
		select {
		case <-ended:
		case <-time.After(20 * time.Second):
			c.Process.Kill()
			<-ended
		}
	})
	d, err := sql.Open("mysql", fmt.Sprintf("root:%s@tcp(%s)/", password, p.addr))
	if err != nil {
		p.stop()
		return nil, err
	}
	defer d.Close()
	for begin := time.Now(); ; time.Sleep(20 * time.Millisecond) {
		if err = d.Ping(); err == nil {
			break
		}
		select {
		case <-ended:
			return nil, fmt.Errorf("%w: %s: %s", errEnded, file, said.String())
		default:
		}
		if time.Since(begin) > 30*time.Second {
			p.stop()
			return nil, fmt.Errorf("%s does not answer: %w", file, err)
		}
	}
	if _, err := p.db.ask("GET", "/", nil); err != nil {
		p.db.probe = ""
	}
	return p, nil
}

func startInside(keyspace, password string, h how) (*program, error) {
	const plugin = "caching_sha2_password"
	d := db.inner.DB.Within(keyspace)
	if h.mode != store.MySQL97 {
		if err := d.SetCompat(h.mode); err != nil {
			return nil, err
		}
	}
	if _, err := server.Prepare(d, "root", password, plugin, false); err != nil {
		return nil, err
	}
	var secure *tls.Config
	if h.cert != "" {
		c, err := tls.LoadX509KeyPair(h.cert, h.key)
		if err != nil {
			return nil, err
		}
		secure = &tls.Config{Certificates: []tls.Certificate{c}}
	}
	serverFor := func(d *store.DB) (*server.Server, error) {
		s, err := server.New(d, map[bool]string{true: plugin}[h.mode == store.MySQL97], secure) // or that of the mode
		if err == nil {
			s.LoadDirectory, s.StorageHosts, s.DuckDB, s.Idle = loadDirectory, tenantStorage, os.Getenv("DUCKDB_LIBRARY"), h.idle
		}
		return s, err
	}
	s, err := serverFor(d)
	if err != nil {
		return nil, err
	}
	l, err := net.Listen("tcp", h.host+":0")
	if err != nil {
		return nil, err
	}
	p := &program{keyspace: keyspace, addr: l.Addr().String(), db: &instance{keyspace: keyspace, addr: l.Addr().String(), password: password, inner: &server.Probe{DB: d}}}
	if h.peers {
		pl, err := net.Listen("tcp", "127.0.0.1:0")
		if err == nil {
			err = d.Join(pl, pl.Addr().String())
		}
		if err != nil {
			return nil, err
		}
	}
	var more []*httptest.Server
	if h.metrics {
		mux := http.NewServeMux()
		mux.Handle("/metrics", &server.Metrics{Server: s})
		mux.Handle("/metrics/foundationdb", &server.ClusterMetrics{DB: d})
		more = append(more, httptest.NewServer(mux))
		p.metrics = more[len(more)-1].URL
	}
	if h.mcp {
		more = append(more, httptest.NewServer((&agents.HTTP{Dial: s.Dial, Writes: h.writes, Version: "test"}).Handler()))
		p.mcp = more[len(more)-1].URL
	}
	done, tenantsDone, served := make(chan struct{}), make(chan struct{}), make(chan struct{})
	if h.tenants {
		x := &server.Tenants{System: d, Host: h.host, Address: l.Addr(), Keep: 2 * time.Second, New: serverFor}
		s.Tenants = x
		go func() { x.Run(done); close(tenantsDone) }()
	} else {
		close(tenantsDone)
	}
	go func() { s.Serve(l); close(served) }()
	p.stop = sync.OnceFunc(func() {
		for _, m := range more {
			m.CloseClientConnections()
			m.Close()
		}
		d.Peers().Leave()
		l.Close()
		close(done)
		<-served
		<-tenantsDone
	})
	return p, nil
}

// beside connects to another server with the same data, and to the same schema.
func beside(t *testing.T, c *sql.DB, p *program) *sql.DB {
	t.Helper()
	d, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s?interpolateParams=true", p.addr, one(t, c, "SELECT DATABASE()")))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { d.Close() })
	return d
}

// pause stops a process, which then seems to be gone to others, until goOn.
func (p *program) pause(t *testing.T) { p.signal(t, syscall.SIGSTOP) }
func (p *program) goOn(t *testing.T)  { p.signal(t, syscall.SIGCONT) }

// kill ends a process without giving it time for anything.
func (p *program) kill(t *testing.T) { p.signal(t, syscall.SIGKILL) }

func (p *program) signal(t *testing.T, s os.Signal) {
	t.Helper()
	if err := p.process.Signal(s); err != nil {
		t.Fatal(err)
	}
}

// page returns what is at a URL.
func page(t *testing.T, url string) string {
	t.Helper()
	r, err := http.Get(url)
	if err != nil {
		t.Fatal(err)
	}
	defer r.Body.Close()
	b, err := io.ReadAll(r.Body)
	if err != nil || r.StatusCode != http.StatusOK {
		t.Fatalf("%s: %s, %v", url, r.Status, err)
	}
	return string(b)
}

// instance is what tests know about the data of a keyspace, or of a tenant of it, besides what
// SQL tells. See internal/server/probe.go.
type instance struct {
	inner    *server.Probe // in the process of the tests, else nil
	probe    string        // its URL elsewhere, "" if the program has none
	keyspace string
	addr     string
	password string
	tenant   string
}

// store returns the store for tests that look inside.
func (d *instance) store() *store.DB { return d.inner.DB }

// of returns a tenant or a branch.
func (d *instance) of(tenant string) *instance {
	x := *d
	x.tenant = tenant
	return &x
}

func (d *instance) ask(method, path string, q map[string]string) (string, error) {
	values := url.Values{}
	for k, v := range q {
		values.Set(k, v)
	}
	if d.tenant != "" {
		values.Set("tenant", d.tenant)
	}
	path += "?" + values.Encode()
	if d.inner != nil {
		w := httptest.NewRecorder()
		d.inner.ServeHTTP(w, httptest.NewRequest(method, path, nil))
		text := strings.TrimSuffix(w.Body.String(), "\n")
		if w.Code != http.StatusOK {
			return "", errors.New(text)
		}
		return text, nil
	}
	r, err := http.NewRequest(method, d.probe+path, nil)
	if err != nil {
		return "", err
	}
	a, err := http.DefaultClient.Do(r)
	if err != nil {
		return "", err
	}
	defer a.Body.Close()
	b, err := io.ReadAll(a.Body)
	text := strings.TrimSuffix(string(b), "\n")
	if err == nil && a.StatusCode != http.StatusOK {
		err = errors.New(text)
	}
	return text, err
}

// open tells whether the program lets tests look into it.
func (d *instance) open() bool { return d.inner != nil || d.probe != "" }

// needed skips a test that makes no sense without.
func (d *instance) needed(t *testing.T) {
	t.Helper()
	if !d.open() {
		t.Skip("the program does not know FUNDB_TEST_LISTEN")
	}
}

// get asks for something and has the test fail if there is no answer.
func (d *instance) get(t *testing.T, what string, q map[string]string) string {
	t.Helper()
	text, err := d.ask("GET", what, q)
	if err != nil {
		t.Fatalf("%s: %v", what, err)
	}
	return text
}

// do has the server do something.
func (d *instance) do(t *testing.T, what string, q map[string]string) string {
	t.Helper()
	text, err := d.ask("POST", what, q)
	if err != nil {
		t.Fatalf("%s: %v", what, err)
	}
	return text
}

// keys counts keys of a kind. It is 0 if the program does not say.
func (d *instance) keys(t *testing.T, of string, more ...string) int {
	t.Helper()
	if !d.open() {
		return 0
	}
	q := map[string]string{"of": of}
	if len(more) > 0 {
		q["id"] = more[0]
	}
	n, err := strconv.Atoi(d.get(t, "/keys", q))
	if err != nil {
		t.Fatal(err)
	}
	return n
}

// none expects that there are no keys of some kinds.
func (d *instance) none(t *testing.T, kinds ...string) {
	t.Helper()
	for _, of := range kinds {
		if n := d.keys(t, of); n != 0 {
			t.Errorf("%d keys are left of kind %s", n, of)
		}
	}
}

// fail has the server give up work at a point as if it was gone, after it has passed that point
// a number of times.
func (d *instance) fail(t *testing.T, at string, after int) (reached func() bool) {
	t.Helper()
	d.do(t, "/fault", map[string]string{"at": at, "after": fmt.Sprint(after)})
	return func() bool { return d.get(t, "/fault", nil) == "true" }
}

// checked is the result of looking for index entries and rows that do not fit together.
type checked struct {
	rows, uncounted int
	bad             []string
}

// examine checks one table, or all of a schema if table is "".
func (d *instance) examine(schema, table string) (c checked, err error) {
	q := map[string]string{"schema": schema}
	if table != "" {
		q["table"] = table
	}
	text, err := d.ask("GET", "/check", q)
	if err != nil {
		return c, err
	}
	lines := strings.Split(text, "\n")
	c.bad = lines[1:]
	_, err = fmt.Sscan(lines[0], &c.rows, &c.uncounted)
	return c, err
}

// check verifies the indexes of every table in a schema after a test.
func check(t *testing.T, d *instance, schema string) {
	t.Helper()
	if !d.open() {
		if d.tenant == "" {
			checkTables(t, d.addr, d.password, schema)
		}
		return
	}
	c, err := d.examine(schema, "")
	if err != nil || len(c.bad) > 0 {
		t.Errorf("%s: %v %v", schema, err, c.bad[:min(len(c.bad), 5)])
	}
}

// checkTable looks for index entries and rows of a table that do not fit together. Without
// FUNDB_TEST_LISTEN this is left to checkTables.
func checkTable(d *instance, schema, table string) (int, []string, error) {
	if !d.open() {
		return 0, nil, nil
	}
	c, err := d.examine(schema, table)
	return c.rows, c.bad, err
}

// checkTables has the server check the tables of a schema, if it can.
func checkTables(t *testing.T, addr, password, schema string) {
	t.Helper()
	c, err := sql.Open("mysql", "root:"+password+"@tcp("+addr+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	r, err := c.Query("SELECT table_name FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema = ?", schema)
	if err != nil {
		t.Errorf("tables of %s: %v", schema, err)
		return
	}
	var tables []string
	for r.Next() {
		var n string
		if err := r.Scan(&n); err != nil {
			t.Fatal(err)
		}
		tables = append(tables, n)
	}
	r.Close()
	for _, n := range tables {
		var table, op, kind, text string
		err := c.QueryRow("CHECK TABLE `"+schema+"`.`"+strings.ReplaceAll(n, "`", "``")+"`").Scan(&table, &op, &kind, &text)
		if hasCode(err, 1235) || hasCode(err, 1064) || hasCode(err, 1146) { // not built, or dropped
			return
		}
		if err != nil || text != "OK" {
			t.Errorf("table %s: %v %s %s", n, err, kind, text)
		}
	}
}

// TestProbe checks that tests can look into the program, as they find less otherwise.
func TestProbe(t *testing.T) {
	db.needed(t)
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT, KEY (v))")
	exec(t, c, "INSERT INTO t VALUES (1, 1), (2, 2)")
	if got, err := db.examine(t.Name(), "t"); err != nil || got.rows != 2 || got.uncounted != 0 || len(got.bad) != 0 {
		t.Error(got, err)
	}
	if got, err := db.examine(t.Name(), ""); err != nil || got.rows != 2 {
		t.Error(got, err)
	}
	for what, q := range map[string]map[string]string{"/check": {"schema": t.Name(), "table": "none"}, "/keys": {"of": "nothing"}, "/nothing": nil} {
		if text, err := db.ask("GET", what, q); err == nil {
			t.Error(what, text)
		}
	}
	for _, of := range []string{"orphans", "history", "large", "past", "log", "prepared", "events"} {
		db.keys(t, of)
	}
}
