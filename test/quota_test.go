package test

import (
	"context"
	"database/sql"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/server"
)

// TestAccountLimits is about the statements for limits of accounts, and connections.
func TestAccountLimits(t *testing.T) {
	ops, _, _ := operators(t)
	port := freePort(t)
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' PORT %d", port))
	one, two := tenant(t, "127.0.0.1", port, "a:b", ""), tenant(t, "127.0.0.2", port, "a:b", "")
	exec(t, one, "CREATE USER batch IDENTIFIED BY 'p' WITH MAX_USER_CONNECTIONS 3 PASSWORD EXPIRE NEVER REQUEST_UNITS 300 BURST_REQUEST_UNITS 1000 BURST_SECONDS 60")
	const limits = "SELECT max_user_connections, max_request_units, burst_request_units, burst_seconds, saved_request_units FROM information_schema.fundb_accounts WHERE user = 'batch'"
	want(t, two, []string{"3|300|1000|60|18000"}, limits)
	want(t, two, []string{"3"}, "SELECT max_user_connections FROM mysql.user WHERE user = 'batch'")

	// What SHOW CREATE USER says makes the same account.
	text := value(t, one, "SHOW CREATE USER batch")
	if !strings.Contains(text, "WITH MAX_USER_CONNECTIONS 3 PASSWORD EXPIRE NEVER") || !strings.HasSuffix(text, "/*F! REQUEST_UNITS 300 BURST_REQUEST_UNITS 1000 BURST_SECONDS 60 */") {
		t.Error(text)
	}
	exec(t, one, "DROP USER batch")
	exec(t, one, text)
	want(t, two, []string{"3|300|1000|60|18000"}, limits)
	if again := value(t, two, "SHOW CREATE USER batch"); again != text {
		t.Errorf("%s\n%s", text, again)
	}
	exec(t, one, "ALTER USER batch REQUEST_UNITS 100 BURST_REQUEST_UNITS 0")
	want(t, two, []string{"3|100|400|60|6000"}, limits)
	exec(t, one, "ALTER USER batch REQUEST_UNITS 0")
	want(t, two, []string{"3|NULL|NULL|NULL|NULL"}, limits)
	fails(t, one, 1235, "ALTER USER batch WITH MAX_QUERIES_PER_HOUR 5")
	exec(t, one, "ALTER USER batch WITH MAX_QUERIES_PER_HOUR 0 MAX_USER_CONNECTIONS 3")

	// Who has a limit cannot change it, and sees nothing about others.
	exec(t, one, "GRANT SELECT ON *.* TO batch")
	c := tenant(t, "127.0.0.1", port, "batch:p", "")
	fails(t, c, 1227, "ALTER USER batch REQUEST_UNITS 1000000")
	fails(t, c, 1227, "ALTER USER USER() WITH MAX_USER_CONNECTIONS 0")
	want(t, c, []string{"batch"}, "SELECT user FROM information_schema.fundb_accounts")
	c.Close()

	// The connections to all servers count.
	connect := func(host string) (*sql.Conn, error) {
		d, err := sql.Open("mysql", fmt.Sprintf("batch:p@tcp(%s:%d)/", host, port))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { d.Close() })
		return d.Conn(context.Background())
	}
	var open []*sql.Conn
	for i := range 2 {
		x, err := connect("127.0.0.1")
		for try := 0; err != nil && i == 0 && try < 20; try++ { // the one before is leaving
			time.Sleep(50 * time.Millisecond)
			x, err = connect("127.0.0.1")
		}
		if err != nil {
			t.Fatal(err)
		}
		open = append(open, x)
	}
	x, err := connect("127.0.0.2")
	if err != nil {
		t.Fatal(err)
	}
	time.Sleep(11 * time.Second) // until both have told the other
	want(t, two, []string{"3"}, "SELECT connections FROM information_schema.fundb_accounts WHERE user = 'batch'")
	for _, host := range []string{"127.0.0.1", "127.0.0.2"} {
		if _, err := connect(host); !hasCode(err, 1226) {
			t.Errorf("a fourth connection, to %s: %v", host, err)
		}
	}
	exec(t, one, "ALTER USER batch WITH MAX_USER_CONNECTIONS 4")
	if _, err := connect("127.0.0.1"); err != nil {
		t.Error(err)
	}
	x.Close()

	exec(t, one, "SET GLOBAL fundb_compatibility = 'mariadb'")
	one = tenant(t, "127.0.0.1", port, "a:b", "")
	exec(t, one, "GRANT SELECT ON *.* TO m IDENTIFIED BY 'p' WITH MAX_USER_CONNECTIONS 7")
	exec(t, one, "ALTER USER m REQUEST_UNITS 50")
	if text := value(t, one, "SHOW CREATE USER m"); !strings.Contains(text, " WITH MAX_USER_CONNECTIONS 7") || !strings.HasSuffix(text, "/*F! REQUEST_UNITS 50 BURST_REQUEST_UNITS 200 BURST_SECONDS 900 */") {
		t.Error(text)
	}
}

// TestAccountQuota has two users of a tenant do as much as they can. One has a quota, so
// that the other gets the rest of what the tenant may use.
func TestAccountQuota(t *testing.T) {
	inside(t)
	ops, _, _ := operators(t)
	port := freePort(t)
	const all, quota, settle, seconds = 600, 120, 6, 12
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' PORT %d REQUEST_UNITS %d BURST_SECONDS 1", port, all))
	admin := tenant(t, "127.0.0.1", port, "a:b", "")
	exec(t, admin, "CREATE DATABASE d")
	exec(t, admin, fmt.Sprintf("CREATE USER batch IDENTIFIED BY 'p' REQUEST_UNITS %d BURST_SECONDS 1", quota))
	exec(t, admin, "CREATE USER app IDENTIFIED BY 'p'")
	var done [2]atomic.Int64
	var wg sync.WaitGroup
	begin := time.Now()
	for i, user := range []string{"batch", "app"} {
		exec(t, admin, "GRANT ALL ON d.* TO "+user)
		exec(t, admin, "CREATE TABLE d."+user+" (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
		for _, host := range []string{"127.0.0.1", "127.0.0.2"} {
			c := tenant(t, host, port, user+":p", "d")
			c.SetMaxIdleConns(12)
			for range 12 {
				wg.Go(func() {
					for time.Since(begin) < (settle+seconds)*time.Second {
						if _, err := c.Exec("INSERT INTO " + user + " (v) VALUES (1)"); err != nil {
							t.Error(err)
							return
						}
						if time.Since(begin) > settle*time.Second {
							done[i].Add(1)
						}
					}
				})
			}
		}
	}
	wg.Wait()
	const each = 1.18 // units for an insert, see TestTenantLimits
	batch, app := float64(done[0].Load())*each/seconds, float64(done[1].Load())*each/seconds
	t.Logf("%.0f units/s with a quota of %d, %.0f for the other user of a tenant with %d", batch, quota, app, all)
	if batch < quota*0.8 || batch > quota*1.2 {
		t.Error("the quota does not hold")
	}
	if app < (all-quota)*0.8 || app > (all-quota)*1.2 {
		t.Error("the other user does not get the rest")
	}

	// The usage is known a little later.
	time.Sleep(6 * time.Second)
	for _, table := range []string{"fundb_accounts", "fundb_account_usage"} {
		var units, statements, written, waited int64
		if err := admin.QueryRow("SELECT SUM(request_units), SUM(statements), SUM(write_transactions), SUM(throttled_milliseconds) FROM information_schema."+table+" WHERE user = 'batch'").Scan(&units, &statements, &written, &waited); err != nil {
			t.Fatal(err)
		}
		if made := value(t, admin, "SELECT COUNT(*) FROM d.batch"); made != fmt.Sprint(written) || statements < written || float64(units) < float64(written)*1.1 || waited == 0 {
			t.Errorf("%s: %d units, %d statements, %d transactions for %s rows, waited %d ms", table, units, statements, written, made, waited)
		}
	}
	h := httptest.NewServer((&agents.HTTP{Dial: operating.Load().Dial, Version: "test"}).Handler())
	defer h.Close()
	agent, err := agentAt(t, h.URL+"/mcp/x", "a", "b")
	if err != nil {
		t.Fatal(err)
	}
	if got, failed := call(t, agent, "accounts", map[string]any{"user": "batch"}); failed || !strings.Contains(got, `"max_request_units_per_second":120`) || !strings.Contains(got, `"throttled_ms":`) {
		t.Error(got)
	}
	if got, failed := call(t, agent, "health_check", nil); failed || !strings.Contains(got, "Accounts with a quota waited") || strings.Contains(got, "not_checked") {
		t.Error(got)
	}
	w := httptest.NewRecorder()
	(&server.Metrics{Server: operating.Load()}).ServeHTTP(w, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	b, _ := io.ReadAll(w.Body)
	for _, line := range []string{`fundb_account_max_request_units{tenant="x",user="batch",host="%"} 120`, `fundb_account_throttled_seconds_total{tenant="x",user="batch",host="%"} `} {
		if !strings.Contains(string(b), line) {
			t.Errorf("no metric %s", line)
		}
	}
}

// TestQuotaOfQuery has a query that needs much more units than there are. It goes slower
// if there can be long transactions, and holds up nobody else.
func TestQuotaOfQuery(t *testing.T) {
	ops, _, _ := operators(t)
	port := freePort(t)
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b' PORT %d", port))
	admin := tenant(t, "127.0.0.1", port, "a:b", "")
	exec(t, admin, "SET GLOBAL fundb_long_transactions = ON")
	exec(t, admin, "CREATE DATABASE d")
	exec(t, admin, "CREATE TABLE d.t (id INT PRIMARY KEY, v VARCHAR(500))")
	for i := range 20 {
		exec(t, admin, fmt.Sprintf("INSERT INTO d.t WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < 999) SELECT i + %d, REPEAT('x', 480) FROM n", i*1000))
	}
	exec(t, admin, "CREATE USER batch IDENTIFIED BY 'p' REQUEST_UNITS 20 BURST_REQUEST_UNITS 20 BURST_SECONDS 1")
	exec(t, admin, "GRANT ALL ON d.* TO batch")
	time.Sleep(12 * time.Second) // until there is enough history
	const query = "SELECT SUM(LENGTH(v)) FROM t"
	free := tenant(t, "127.0.0.1", port, "a:b", "d")
	begin := time.Now()
	want(t, free, []string{"9600000"}, query)
	fast := time.Since(begin)
	batch := session(t, tenant(t, "127.0.0.1", port, "batch:p", "d"))
	var most time.Duration
	stop, stopped := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(stopped)
		for {
			select {
			case <-stop:
				return
			case <-time.After(10 * time.Millisecond):
			}
			begin := time.Now()
			free.Exec("DO (SELECT v FROM t WHERE id = 77)")
			most = max(most, time.Since(begin))
		}
	}()
	begin = time.Now()
	want(t, batch, []string{"9600000"}, query) // about 160 units
	slow := time.Since(begin)
	close(stop)
	<-stopped
	t.Logf("%v, with a quota %v, others waited for %v at most", fast, slow, most)
	if slow < 4*time.Second || slow > 12*time.Second {
		t.Error("want about 7 seconds")
	}
	if most > time.Second {
		t.Error("others had to wait")
	}

	// Whoever waits learns about a change that another server has made.
	exec(t, admin, "ALTER USER batch REQUEST_UNITS 1 BURST_REQUEST_UNITS 1")
	var one int
	waited := make(chan time.Duration, 1)
	elsewhere := session(t, tenant(t, "127.0.0.2", port, "batch:p", "d"))
	exec(t, elsewhere, "SET SESSION max_statement_time = 0")
	go func() {
		begin := time.Now()
		for range 30 { // about 10 units more than there are
			if err := elsewhere.QueryRowContext(context.Background(), "SELECT COUNT(*) FROM t WHERE id < 2000").Scan(&one); err != nil {
				t.Error(err)
			}
		}
		waited <- time.Since(begin)
	}()
	time.Sleep(3 * time.Second)
	select {
	case d := <-waited:
		t.Errorf("done after %v with a small quota", d)
	default:
	}
	exec(t, admin, "ALTER USER batch REQUEST_UNITS 0")
	select {
	case <-waited:
	case <-time.After(4 * time.Second):
		t.Error("still waiting without a quota")
	}
	exec(t, admin, "ALTER USER batch REQUEST_UNITS 20 BURST_REQUEST_UNITS 20 BURST_SECONDS 1")
	want(t, batch, []string{"9600000"}, query)
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	begin = time.Now()
	if _, err := batch.ExecContext(ctx, "SET max_execution_time = 1000"); err == nil {
		_, err = batch.ExecContext(context.Background(), "SELECT SQL_NO_CACHE SUM(LENGTH(v)) FROM t")
		if !hasCode(err, 3024) || time.Since(begin) > 5*time.Second {
			t.Errorf("after %v: %v", time.Since(begin), err)
		}
	}
}
