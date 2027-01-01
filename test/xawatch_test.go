package test

import (
	"context"
	"database/sql"
	"net"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/server"
)

type execer interface {
	ExecContext(ctx context.Context, query string, args ...any) (sql.Result, error)
}

// TestXAWatched looks at prepared transactions in the ways that there are, and checks who may
// do so, and how many there can be.
func TestXAWatched(t *testing.T) {
	inside(t)
	t.Parallel()
	c := newCluster(t, 1)
	a := c.conns[0]
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "CREATE TABLE d.t (id INT PRIMARY KEY, v INT)")
	exec(t, a, "INSERT INTO d.t VALUES (1,1),(2,2),(3,3)")
	exec(t, a, "CREATE USER one")
	exec(t, a, "GRANT ALL ON d.* TO one")
	exec(t, a, "CREATE USER two")
	exec(t, a, "GRANT XA_RECOVER_ADMIN, PROCESS ON *.* TO two")
	as := func(user string) *sql.DB {
		s, err := sql.Open("mysql", user+"@tcp("+c.addrs[0]+")/")
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { s.Close() })
		return s
	}
	refused := func(t *testing.T, q execer, query string, code uint16) {
		t.Helper()
		_, err := q.ExecContext(t.Context(), query)
		wantCode(t, err, code, query)
	}
	first, second := as("one"), as("two")
	const list = "SELECT XID, USER, TABLES, `ROWS`, BYTES > 0, AGE_SECONDS < 60, PREPARED > UTC_TIMESTAMP() - INTERVAL 1 MINUTE FROM information_schema.FUNDB_PREPARED_TRANSACTIONS"
	want(t, a, []string{}, list)
	prepare(t, first, "'x','y',3", "UPDATE d.t SET v = 5 WHERE id < 3")
	want(t, a, []string{"X'78',X'79',3|one@%|d.t|2|1|1|1"}, list)
	want(t, second, []string{"3|1|1|xy"}, "XA RECOVER")
	refused(t, first, "XA RECOVER", 1401)
	refused(t, first, list, 1227)

	s, err := server.New(c.db.Peer(), "caching_sha2_password", nil)
	if err != nil {
		t.Fatal(err)
	}
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go s.Serve(l)
	defer l.Close()
	w := httptest.NewRecorder()
	(&server.Metrics{Server: s}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
	for _, line := range []string{`fundb_prepared_transactions{tenant=""} 1`, `fundb_prepared_bytes{tenant=""} `, `fundb_prepared_oldest_seconds{tenant=""} `} {
		if !strings.Contains(w.Body.String(), "\n"+line) {
			t.Errorf("metrics have no %s", line)
		}
	}
	want(t, a, []string{"Fundb_prepared_transactions|1"}, "SHOW GLOBAL STATUS LIKE 'Fundb_prepared_transactions'")

	// health_check tells about one that is old.
	exec(t, a, "CREATE USER agent IDENTIFIED BY 'secret'")
	exec(t, a, "GRANT ALL ON *.* TO agent")
	h := httptest.NewServer((&agents.HTTP{Dial: s.Dial, Version: "test"}).Handler())
	defer h.Close()
	agent, err := agentAt(t, h.URL+"/mcp", "agent", "secret")
	if err != nil {
		t.Fatal(err)
	}
	const finding = "XA transactions have been prepared for more than 10 minutes"
	if got, failed := call(t, agent, "health_check", nil); failed || strings.Contains(got, finding) || strings.Contains(got, "not_checked") {
		t.Error(got)
	}
	if err := c.db.AgePrepared(3600); err != nil {
		t.Fatal(err)
	}
	want(t, a, []string{"1"}, "SELECT AGE_SECONDS > 600 FROM information_schema.FUNDB_PREPARED_TRANSACTIONS")
	if got, failed := call(t, agent, "health_check", nil); failed || !strings.Contains(got, finding) || !strings.Contains(got, "X'78',X'79',3") {
		t.Error(got)
	}

	// With as many as allowed the next one fails, and is rolled back.
	session2 := session(t, a)
	exec(t, session2, "SET GLOBAL fundb_max_prepared_transactions = 2")
	prepare(t, first, "'z'", "UPDATE d.t SET v = 6 WHERE id = 3")
	for _, q := range []string{"XA START 'q'", "INSERT INTO d.t VALUES (4,4)", "XA END 'q'"} {
		exec(t, session2, q)
	}
	refused(t, session2, "XA PREPARE 'q'", 1401)
	want(t, session2, []string{"3"}, "SELECT COUNT(*) FROM d.t")
	exec(t, second, "XA COMMIT X'78',X'79',3")
	exec(t, second, "XA ROLLBACK 'z'")
	want(t, a, []string{"1|5", "2|5", "3|3"}, "SELECT * FROM d.t ORDER BY id")
	nothingLeft(t, c.db)
}
