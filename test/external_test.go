package test

import (
	"database/sql"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	osexec "os/exec"
	"strings"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// With FUNDB_SERVER, the path of a fundb program, the tests start that program
// and know it only over the network. So they can check any version, written in
// any language. Without it, the servers run in the process of the tests, and more
// tests can run, those that look inside.
var external = os.Getenv("FUNDB_SERVER")

// metricsAddr is where the program at addr tells its metrics.
var metricsAddr string

// metrics returns those of the server at addr.
func metrics(t *testing.T) string {
	t.Helper()
	if external == "" {
		w := httptest.NewRecorder()
		(&server.Metrics{Server: servers[0]}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
		return w.Body.String()
	}
	r, err := http.Get("http://" + metricsAddr + "/metrics")
	if err != nil {
		t.Fatal(err)
	}
	defer r.Body.Close()
	b, err := io.ReadAll(r.Body)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

// inside skips a test that needs to look inside the server.
func inside(t *testing.T) {
	t.Helper()
	if external != "" {
		t.Skip("looks inside the server")
	}
}

// launch starts the program for a keyspace with the accounts root and password,
// and returns its address when it answers, and a function that stops it.
func launch(keyspace, password string, args ...string) (string, func(), error) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", nil, err
	}
	addr := l.Addr().String()
	l.Close()
	args = append([]string{"-listen", addr, "-keyspace", keyspace, "-cluster-file", os.Getenv("FDB_CLUSTER_FILE"), "-load-directory", loadDirectory}, args...)
	p := osexec.Command(external, args...)
	p.Env = append(os.Environ(), "FUNDB_PASSWORD="+password)
	p.Stderr = io.Discard
	if os.Getenv("FUNDB_SERVER_LOG") != "" {
		if p.Stderr, err = os.OpenFile(os.Getenv("FUNDB_SERVER_LOG"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644); err != nil {
			return "", nil, err
		}
	}
	if err := p.Start(); err != nil {
		return "", nil, err
	}
	ended := make(chan struct{})
	go func() { p.Wait(); close(ended) }()
	stop := func() { // as an operator does, and by force if that takes too long
		p.Process.Signal(os.Interrupt)
		select {
		case <-ended:
		case <-time.After(20 * time.Second):
			p.Process.Kill()
			<-ended
		}
	}
	c, err := sql.Open("mysql", fmt.Sprintf("root:%s@tcp(%s)/", password, addr))
	if err != nil {
		stop()
		return "", nil, err
	}
	defer c.Close()
	for begin := time.Now(); ; time.Sleep(20 * time.Millisecond) {
		if err = c.Ping(); err == nil {
			return addr, stop, nil
		}
		select {
		case <-ended:
			return "", nil, fmt.Errorf("%s ended", external)
		default:
		}
		if time.Since(begin) > 30*time.Second {
			stop()
			return "", nil, fmt.Errorf("%s does not answer: %w", external, err)
		}
	}
}

// launched is launch for a test, which also stops the program in the end.
func launched(t *testing.T, keyspace, password string, args ...string) (addr string, stop func()) {
	t.Helper()
	addr, stop, err := launch(keyspace, password, args...)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(stop)
	return addr, stop
}

// checkTables has the server check the tables of a schema, if it can.
func checkTables(t *testing.T, addr, schema string) {
	t.Helper()
	c, err := sql.Open("mysql", "root:secret@tcp("+addr+")/")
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

// checkTable looks for index entries and rows that do not fit together. Outside of the
// server this is left to checkTables.
func checkTable(db *store.DB, schema, table string) (int, []store.Violation, error) {
	if db == nil {
		return 0, nil, nil
	}
	return db.CheckTable(schema, table)
}
