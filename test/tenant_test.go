package test

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"net/http/httptest"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-mysql-org/go-mysql/client"

	"github.com/Percona-Lab/FunDB/internal/agents"
	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// freePort returns a port that nobody listens on.
func freePort(t *testing.T) int {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	return l.Addr().(*net.TCPAddr).Port
}

// operating is the server that operators started last.
var operating atomic.Pointer[server.Server]

// tenantStorage are the hosts to which tenants can export.
var tenantStorage = []string{"127.0.0.*"}

// operators starts processes that serve an operator's instance and its tenants.
// The second one listens for tenants on another address of this machine.
func operators(t *testing.T) (list []*sql.DB, system *store.DB, addresses []*net.TCPAddr) {
	inside(t)
	const plugin = "caching_sha2_password"
	keyspace := fmt.Sprintf("operator-%d", time.Now().UnixNano())
	for i, host := range []string{"127.0.0.1", "127.0.0.2"} {
		d := db.Within(keyspace)
		if i == 0 {
			if _, err := server.Prepare(d, "root", "secret", plugin, false); err != nil {
				t.Fatal(err)
			}
			system = d
		}
		s, err := server.New(d, plugin, nil)
		if err != nil {
			t.Fatal(err)
		}
		l, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		done, ended := make(chan struct{}), make(chan struct{})
		x := &server.Tenants{System: d, Host: host, Address: l.Addr(), Keep: 2 * time.Second, New: func(d *store.DB) (*server.Server, error) {
			s, err := server.New(d, plugin, nil)
			if err == nil {
				s.LoadDirectory, s.StorageHosts = loadDirectory, tenantStorage
			}
			return s, err
		}}
		s.Tenants = x
		go s.Serve(l)
		go func() { x.Run(done); close(ended) }()
		t.Cleanup(func() { l.Close(); close(done); <-ended })
		c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/", l.Addr()))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		list = append(list, c)
		operating.Store(s)
		addresses = append(addresses, l.Addr().(*net.TCPAddr))
	}
	return list, system, addresses
}

// tenant connects to a tenant and waits until it is there.
func tenant(t *testing.T, host string, port int, login, schema string) *sql.DB {
	t.Helper()
	c, err := sql.Open("mysql", fmt.Sprintf("%s@tcp(%s:%d)/%s", login, host, port, schema))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	for i := 0; ; i++ {
		if err = c.Ping(); err == nil {
			return c
		}
		if i > 50 {
			t.Fatalf("tenant on port %d: %v", port, err)
		}
		time.Sleep(100 * time.Millisecond)
	}
}

func TestTenants(t *testing.T) {
	inside(t)
	ops, system, _ := operators(t)
	op := ops[0]
	p1, p2, p3 := freePort(t), freePort(t), freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", p1))
	exec(t, op, fmt.Sprintf("CREATE TENANT `news site` PORT = %d, MAX_CONNECTIONS = 3 ADMIN 'ann' IDENTIFIED BY 'two'", p2))
	exec(t, op, "CREATE TENANT IF NOT EXISTS shop ADMIN 'ann' IDENTIFIED BY 'other'")
	fails(t, op, 1210, "CREATE TENANT SHOP ADMIN 'ann' IDENTIFIED BY 'other'")
	fails(t, op, 1210, fmt.Sprintf("CREATE TENANT x ADMIN 'ann' IDENTIFIED BY 'other' PORT %d", p1))
	fails(t, op, 1210, "CREATE TENANT x PORT 1000")
	fails(t, op, 1210, "ALTER TENANT nobody SUSPEND")
	fails(t, op, 1064, "ALTER TENANT shop")

	// Each has accounts and databases of its own, on both servers.
	shop, news := tenant(t, "127.0.0.1", p1, "ann:one", ""), tenant(t, "127.0.0.1", p2, "ann:two", "")
	exec(t, shop, "CREATE DATABASE d")
	exec(t, shop, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(100))")
	exec(t, shop, "INSERT INTO d.t (v) VALUES ('shop')")
	exec(t, news, "CREATE DATABASE d")
	exec(t, news, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(100))")
	exec(t, news, "INSERT INTO d.t (v) VALUES ('news'), ('more')")
	exec(t, shop, "SET GLOBAL sort_buffer_size = 1000000")
	shop2 := tenant(t, "127.0.0.2", p1, "ann:one", "d")
	want(t, shop2, []string{"1|shop"}, "SELECT * FROM t")
	want(t, news, []string{"1|news", "2|more"}, "SELECT * FROM d.t")
	want(t, op, []string{}, "SELECT schema_name FROM information_schema.schemata WHERE schema_name = 'd'")
	if c, _ := sql.Open("mysql", fmt.Sprintf("ann:one@tcp(127.0.0.1:%d)/", p2)); !hasCode(c.Ping(), 1045) {
		t.Error("the password of one tenant is good for another")
	}
	want(t, news, []string{"262144"}, "SELECT @@global.sort_buffer_size")
	fails(t, shop, 1290, "CREATE TENANT x ADMIN 'a' IDENTIFIED BY 'b'")
	fails(t, shop, 1290, "DROP TENANT shop")
	want(t, shop, []string{"shop"}, "SELECT tenant_name FROM information_schema.fundb_tenants")
	exec(t, op, "CREATE USER u IDENTIFIED BY 'pw'")

	// Not more than three connections, whatever server they go to.
	var held []*sql.Conn
	open := func(c *sql.DB) error {
		x, err := c.Conn(context.Background())
		if err == nil {
			held = append(held, x)
		}
		return err
	}
	news2 := tenant(t, "127.0.0.2", p2, "ann:two", "")
	for range 2 {
		if err := open(news); err != nil {
			t.Fatal(err)
		}
	}
	time.Sleep(11 * time.Second) // until servers know of each other
	if err := open(news2); err != nil {
		t.Error(err)
	}
	if err := open(news2); !hasCode(err, 1040) {
		t.Errorf("a connection too many: %v", err)
	}
	for _, c := range held {
		c.Close()
	}

	// SUSPEND, RESUME, RENAME, another port and password.
	exec(t, op, "ALTER TENANT shop SUSPEND")
	time.Sleep(1500 * time.Millisecond)
	for _, c := range []*sql.DB{shop, shop2} {
		if err := c.Ping(); err == nil {
			t.Error("a suspended tenant answers")
		}
	}
	exec(t, op, fmt.Sprintf("ALTER TENANT shop RESUME RENAME TO store PORT %d ADMIN 'bob' IDENTIFIED BY 'three'", p3))
	want(t, tenant(t, "127.0.0.1", p3, "bob:three", "d"), []string{"1|shop"}, "SELECT * FROM t")
	want(t, tenant(t, "127.0.0.1", p3, "ann:one", "d"), []string{"1"}, "SELECT COUNT(*) FROM t")
	want(t, op, []string{fmt.Sprintf("store|1|%d|ACTIVE|NULL", p3), fmt.Sprintf("news site|2|%d|ACTIVE|3", p2)},
		"SELECT tenant_name, tenant_id, port, state, max_connections FROM information_schema.fundb_tenants ORDER BY tenant_id")

	// The usage is known after a while.
	usage := rows(t, op, "SELECT tenant_id, SUM(statements) > 0, SUM(rows_read) > 0, SUM(write_transactions) > 0, SUM(bytes_written) > 0, SUM(request_units) > 0 FROM information_schema.fundb_tenant_usage GROUP BY tenant_id ORDER BY 1")
	if fmt.Sprint(usage) != "[1|1|1|1|1|1 2|1|1|1|1|1]" {
		t.Errorf("usage: %v", usage)
	}

	// Agents of a tenant.
	mcpAt := httptest.NewServer((&agents.HTTP{Dial: operating.Load().Dial, Version: "test"}).Handler())
	defer mcpAt.Close()
	if a, err := agentAt(t, mcpAt.URL+"/mcp/Store", "ann", "one"); err != nil {
		t.Error(err)
	} else {
		if got, failed := call(t, a, "tenants", nil); failed || !strings.Contains(got, `"tenant_name":"store"`) || strings.Contains(got, "news") {
			t.Error(got)
		}
		if got, failed := call(t, a, "query", map[string]any{"sql": "SELECT v FROM d.t ORDER BY id LIMIT 1"}); failed || !strings.Contains(got, `[["shop"]]`) {
			t.Error(got)
		}
	}
	if _, err := agentAt(t, mcpAt.URL+"/mcp/store", "root", "secret"); err == nil {
		t.Error("the operator is in a tenant")
	}

	// A tenant sees its own, in tables and as status variables, and metrics have all.
	tail := " FROM information_schema.fundb_tenant_usage"
	own := news
	want(t, own, []string{"2|news site|1"}, "SELECT DISTINCT tenant_id, tenant_name, request_units > 0"+tail)
	want(t, own, []string{"news site|3|1"}, "SELECT tenant_name, max_connections, servers > 0 FROM information_schema.fundb_tenants")
	want(t, own, []string{"fundb_tenant_max_connections|3"}, "SELECT LOWER(variable_name), variable_value FROM performance_schema.global_status WHERE variable_name = 'Fundb_tenant_max_connections'")
	want(t, own, []string{"1"}, "SELECT variable_value + 0 > 0 FROM performance_schema.global_status WHERE variable_name = 'Fundb_tenant_statements'")
	want(t, op, []string{}, "SHOW GLOBAL STATUS LIKE 'Fundb\\_tenant%'")
	exec(t, own, "CREATE USER plain IDENTIFIED BY 'pw'")
	w := httptest.NewRecorder()
	(&server.Metrics{Server: operating.Load()}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
	for _, line := range []string{"fundb_database_available 1", `fundb_tenant_max_connections{tenant="news site"} 3`, `fundb_tenant_active{tenant="store"} 1`,
		`fundb_tenant_statements_total{tenant="store"} `, `fundb_connections_total{tenant="news site"} `, `fundb_connections_total{tenant=""} `, `process_resident_memory_bytes `} {
		if !strings.Contains(w.Body.String(), "\n"+line) {
			t.Errorf("metrics have no %s:\n%s", line, w.Body)
		}
	}

	// The dashboard shows only metrics that exist. TestMetrics looks at those of a server.
	exec(t, op, "ALTER TENANT `news site` REQUEST_UNITS 100000 MAX_STORAGE '1G'")
	for try := 0; ; try++ {
		w = httptest.NewRecorder()
		(&server.Metrics{Server: operating.Load()}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
		(&server.ClusterMetrics{DB: operating.Load().DB}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics/foundationdb", nil))
		// A new cluster knows the size of its data after a while.
		if strings.Contains(w.Body.String(), "\nfoundationdb_data_bytes ") || try == 60 {
			break
		}
		time.Sleep(time.Second)
	}
	if !strings.Contains(w.Body.String(), "\nfoundationdb_database_available 1\n") {
		t.Error("FoundationDB's status has no metrics")
	}
	dashboard, err := os.ReadFile("../monitoring/grafana/dashboards/fundb.json")
	if err != nil {
		t.Fatal(err)
	}
	used := regexp.MustCompile(`\b(fundb_tenant|fundb_account|foundationdb)_[a-z_]+`).FindAllString(string(dashboard), -1)
	slices.Sort(used)
	for _, name := range slices.Compact(used) {
		// Only with a backup, or after some commits; TestClusterFamilies has them.
		if slices.Contains([]string{"foundationdb_backup_lag_seconds", "foundationdb_commit_seconds", "foundationdb_start_seconds", "foundationdb_storage_read_seconds"}, name) {
			continue
		}
		if strings.HasPrefix(name, "fundb_replica_") || strings.HasPrefix(name, "fundb_binlog_") {
			continue // TestReplicationMetrics
		}
		base := strings.TrimSuffix(strings.TrimSuffix(name, "_bucket"), "_count")
		if !strings.Contains(w.Body.String(), "# TYPE "+name+" ") && !strings.Contains(w.Body.String(), "# TYPE "+base+" histogram") {
			t.Errorf("the dashboard uses %s, which no server has", name)
		}
	}

	// DROP frees name and port at once, the data goes later.
	exec(t, op, "DROP TENANT `news site`")
	exec(t, op, "DROP TENANT IF EXISTS `news site`")
	fails(t, op, 1210, "DROP TENANT `news site`")
	exec(t, op, "DROP TENANT store")
	exec(t, op, fmt.Sprintf("CREATE TENANT store ADMIN 'ann' IDENTIFIED BY 'four' PORT %d", p3))
	time.Sleep(1500 * time.Millisecond)
	want(t, tenant(t, "127.0.0.1", p3, "ann:four", ""), []string{}, "SELECT schema_name FROM information_schema.schemata WHERE schema_name = 'd'")
	for begin := time.Now(); ; time.Sleep(500 * time.Millisecond) {
		list, err := system.Tenants()
		if err != nil {
			t.Fatal(err)
		}
		if len(list) == 1 {
			break
		}
		if time.Since(begin) > 45*time.Second {
			t.Fatal("the data of dropped tenants stays")
		}
	}
	for id, there := range map[int64]bool{1: false, 2: false, 3: true} {
		if n, err := system.TenantKeys(id); err != nil || (n > 0) != there {
			t.Errorf("tenant %d has %d keys (%v)", id, n, err)
		}
	}
}

// TestTenantLimits checks that request units and storage are limited over both
// servers together, and that others do not notice.
func TestTenantLimits(t *testing.T) {
	ops, _, _ := operators(t)
	port, other := freePort(t), freePort(t)
	const limit = 200 // far less than a busy machine can do
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT small ADMIN 'a' IDENTIFIED BY 'b' PORT %d REQUEST_UNITS %d BURST_SECONDS 1", port, limit))
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT free ADMIN 'a' IDENTIFIED BY 'b' PORT %d", other))
	write := func(port int) int64 {
		var n atomic.Int64
		var wg sync.WaitGroup
		var clients []*sql.DB
		for _, host := range []string{"127.0.0.1", "127.0.0.2"} {
			c := tenant(t, host, port, "a:b", "")
			c.SetMaxIdleConns(8)
			clients = append(clients, c)
		}
		exec(t, clients[0], "CREATE DATABASE d")
		exec(t, clients[0], "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
		stop := time.Now().Add(20 * time.Second)
		counted := time.Now().Add(8 * time.Second) // the savings are gone then
		for w := range 16 {
			wg.Go(func() {
				for time.Now().Before(stop) {
					if _, err := clients[w%2].Exec("INSERT INTO d.t (v) VALUES (1)"); err != nil {
						t.Error(err)
						return
					}
					if time.Now().After(counted) {
						n.Add(1)
					}
				}
			})
		}
		wg.Wait()
		return n.Load() / 12
	}
	var limited, free int64
	var wg sync.WaitGroup
	wg.Go(func() { limited = write(port) })
	wg.Go(func() { free = write(other) })
	wg.Wait()
	t.Logf("%d inserts/s with a limit of %d units/s, %d without", limited, limit, free)
	// An insert takes 1 for the transaction, 1/8 for a read and a little for its bytes.
	if units := float64(limited) * 1.18; units < limit*0.8 || units > limit*1.2 {
		t.Errorf("%.0f units/s, want about %d", units, limit)
	}
	if free < 2*limited {
		t.Errorf("the other tenant got %d/s", free)
	}

	exec(t, ops[0], "ALTER TENANT small REQUEST_UNITS 0 MAX_STORAGE '10M'")
	c := tenant(t, "127.0.0.1", port, "a:b", "d")
	exec(t, c, "CREATE TABLE big (id INT AUTO_INCREMENT PRIMARY KEY, v MEDIUMTEXT)")
	full := false
	for begin := time.Now(); !full && time.Since(begin) < 70*time.Second; time.Sleep(50 * time.Millisecond) {
		_, err := c.Exec("INSERT INTO big (v) VALUES (?), (?)", strings.Repeat("x", 100000), strconv.Itoa(1))
		if full = hasCode(err, 1114); err != nil && !full {
			t.Fatal(err)
		}
	}
	if !full {
		t.Fatal("the storage is not limited")
	}
	exec(t, c, "DELETE FROM big WHERE id < 3")
	exec(t, c, "TRUNCATE TABLE big")
	for begin := time.Now(); ; time.Sleep(500 * time.Millisecond) {
		if _, err := c.Exec("INSERT INTO big (v) VALUES ('x')"); err == nil {
			break
		} else if !hasCode(err, 1114) || time.Since(begin) > 45*time.Second {
			t.Fatal(err)
		}
	}
}

// TestTenantBurst has a tenant use up its savings, and looks at how evenly it
// goes on afterwards.
func TestTenantBurst(t *testing.T) {
	ops, _, _ := operators(t)
	port := freePort(t)
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT burst ADMIN 'a' IDENTIFIED BY 'b' PORT %d REQUEST_UNITS 200 BURST_REQUEST_UNITS 1000 BURST_SECONDS 25", port))
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT plain ADMIN 'a' IDENTIFIED BY 'b' PORT %d REQUEST_UNITS 300", freePort(t)))
	want(t, ops[0], []string{"plain|300|1200|900|270000"}, "SELECT tenant_name, request_units, burst_request_units, burst_seconds, saved_request_units FROM information_schema.fundb_tenants WHERE tenant_name = 'plain'")
	c := tenant(t, "127.0.0.1", port, "a:b", "")
	c.SetMaxIdleConns(16)
	exec(t, c, "CREATE DATABASE d")
	exec(t, c, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	time.Sleep(3 * time.Second)
	const seconds = 14
	var done [seconds * 100]atomic.Int64 // statements by when they ended
	begin := time.Now()
	var wg sync.WaitGroup
	for range 16 {
		wg.Go(func() {
			for {
				if _, err := c.Exec("INSERT INTO d.t (v) VALUES (1)"); err != nil {
					t.Error(err)
					return
				}
				i := int(time.Since(begin) / (10 * time.Millisecond))
				if i >= len(done) {
					return
				}
				done[i].Add(1)
			}
		})
	}
	wg.Wait()
	rate := func(from, to int) (n int64) {
		for i := from * 100; i < to*100; i++ {
			n += done[i].Load()
		}
		return n / int64(to-from)
	}
	gap, most := 0, 0
	for i := 9 * 100; i < seconds*100; i++ {
		if gap++; done[i].Load() > 0 {
			gap = 0
		}
		most = max(most, gap)
	}
	fast, slow := rate(1, 4), rate(9, seconds)
	t.Logf("%d inserts/s with savings, %d without, longest pause %d ms", fast, slow, most*10)
	// An insert takes 1.18 units: 847 and 169 per second.
	if fast < 650 || fast > 1000 || slow < 135 || slow > 205 {
		t.Error("want about 850 and 170")
	}
	if most > 15 {
		t.Error("the pauses are too long")
	}
	var saved int64
	if err := ops[0].QueryRow("SELECT saved_request_units FROM information_schema.fundb_tenants WHERE tenant_name = 'burst'").Scan(&saved); err != nil || saved > 300 {
		t.Errorf("%d units saved (%v)", saved, err)
	}
	// The clock is FoundationDB's version, which can be 2 seconds late without commits.
	for wait := 3 * time.Second; ; wait = time.Second {
		time.Sleep(wait)
		saved = 0
		err := ops[0].QueryRow("SELECT saved_request_units FROM information_schema.fundb_tenants WHERE tenant_name = 'burst'").Scan(&saved)
		if err != nil || saved > 1000 || time.Since(begin) > (seconds+12)*time.Second {
			t.Fatalf("%d units saved (%v)", saved, err)
		}
		if saved >= 300 {
			break
		}
	}
}

// TestSingleUserTenants has tenants that share the port of the operator's instance.
func TestSingleUserTenants(t *testing.T) {
	ops, _, addresses := operators(t)
	op := ops[0]
	exec(t, op, "CREATE USER staff IDENTIFIED BY 'x'")
	exec(t, op, "CREATE TENANT blog USER 'blog' IDENTIFIED BY 'one' MAX_CONNECTIONS 20")
	exec(t, op, "CREATE TENANT wiki USER 'Wiki' IDENTIFIED BY 'two' REQUEST_UNITS 1000")
	fails(t, op, 1210, "CREATE TENANT x USER 'blog' IDENTIFIED BY 'z'")
	fails(t, op, 1210, "CREATE TENANT x USER 'root' IDENTIFIED BY 'z'")
	fails(t, op, 1210, "CREATE TENANT x USER 'x' IDENTIFIED BY 'z' PORT 4000")
	fails(t, op, 1210, "ALTER TENANT blog PORT 4000")
	fails(t, op, 1210, "ALTER TENANT blog ADMIN 'blog' IDENTIFIED BY 'z'")
	fails(t, op, 1210, "ALTER TENANT wiki USER 'blog' IDENTIFIED BY 'z'")
	fails(t, op, 1470, "CREATE TENANT x USER 'a123456789012345678901234567890123' IDENTIFIED BY 'z'")
	want(t, op, []string{"blog|NULL|blog", "wiki|NULL|Wiki"}, "SELECT tenant_name, port, user FROM information_schema.fundb_tenants ORDER BY tenant_id")

	// Both have the same names for different things, on both servers.
	at := func(i int, login, schema string) *sql.DB {
		t.Helper()
		return tenant(t, "127.0.0.1", addresses[i].Port, login, schema)
	}
	denied := func(login string, code uint16) {
		t.Helper()
		c, _ := sql.Open("mysql", fmt.Sprintf("%s@tcp(%s)/", login, addresses[0]))
		defer c.Close()
		if err := c.Ping(); !hasCode(err, code) {
			t.Errorf("%s: %v", login, err)
		}
	}
	blog, wiki := at(0, "blog:one", ""), at(1, "Wiki:two", "")
	for i, c := range []*sql.DB{blog, wiki} {
		exec(t, c, "CREATE DATABASE d")
		exec(t, c, "CREATE TABLE d.t (id INT PRIMARY KEY)")
		exec(t, c, fmt.Sprintf("INSERT INTO d.t VALUES (%d)", i))
	}
	want(t, at(1, "blog:one", "d"), []string{"0"}, "SELECT * FROM t")
	want(t, at(0, "Wiki:two", "d"), []string{"1"}, "SELECT * FROM t")
	want(t, op, []string{}, "SELECT schema_name FROM information_schema.schemata WHERE schema_name = 'd'")
	want(t, blog, []string{"blog@localhost|blog@%"}, "SELECT USER(), CURRENT_USER()")
	want(t, blog, []string{"1"}, "SELECT COUNT(DISTINCT user) FROM information_schema.processlist")
	denied("blog:two", 1045)
	denied("wiki:two", 1045) // names of users have case
	denied("nobody:two", 1045)
	want(t, at(0, "staff:x", ""), []string{"staff@%"}, "SELECT CURRENT_USER()")

	// All about its data, and nothing about accounts and the server.
	exec(t, blog, "CREATE VIEW d.v AS SELECT * FROM d.t")
	exec(t, blog, "CREATE TRIGGER d.g BEFORE INSERT ON d.t FOR EACH ROW SET NEW.id = NEW.id + 100")
	exec(t, blog, "CREATE FUNCTION d.f() RETURNS INT DETERMINISTIC RETURN 5")
	exec(t, blog, "INSERT INTO d.t VALUES (d.f())")
	want(t, blog, []string{"0", "105"}, "SELECT * FROM d.v")
	fails(t, blog, 1227, "CREATE USER other IDENTIFIED BY 'x'")
	fails(t, blog, 1227, "SET GLOBAL max_connections = 5")
	if _, err := blog.Exec("GRANT SELECT ON *.* TO blog"); err == nil {
		t.Error("GRANT works")
	}
	fails(t, blog, 1290, "CREATE TENANT x USER 'x' IDENTIFIED BY 'x'")
	exec(t, blog, "ALTER USER USER() IDENTIFIED BY 'three'")
	denied("blog:one", 1045)

	// One connection for users of several instances.
	p, err := client.Connect(addresses[0].String(), "blog", "three", "d")
	if err != nil {
		t.Fatal(err)
	}
	for range 3 {
		for _, x := range [][4]string{{"Wiki", "two", "d", "Wiki@%|1"}, {"root", "secret", "", "root@%|"}, {"blog", "three", "d", "blog@%|0"}} {
			if err := p.ChangeUser(x[0], x[1], x[2]); err != nil {
				t.Fatal(err)
			}
			q := "SELECT CONCAT(CURRENT_USER(), '|')"
			if x[2] != "" {
				q = "SELECT CONCAT(CURRENT_USER(), '|', MIN(id)) FROM t"
			}
			if r, err := p.Execute(q); err != nil {
				t.Error(err)
			} else if got, _ := r.GetString(0, 0); got != x[3] {
				t.Errorf("got %s, want %s", got, x[3])
			}
		}
	}
	p.Close()

	// Another user, and the end. The operator's port stays as it is.
	exec(t, op, "ALTER TENANT blog USER 'author' IDENTIFIED BY 'four'")
	time.Sleep(1500 * time.Millisecond)
	denied("blog:three", 1045)
	want(t, at(0, "author:four", "d"), []string{"0", "105"}, "SELECT * FROM t")
	exec(t, op, "DROP TENANT wiki")
	time.Sleep(1500 * time.Millisecond)
	denied("Wiki:two", 1045)
	exec(t, op, "SELECT 1")

	// A tenant that nobody uses leaves the memory and comes back.
	author := at(0, "author:four", "d")
	for range 3 {
		var wg sync.WaitGroup
		for range 10 {
			wg.Go(func() {
				if _, err := author.Exec("SELECT COUNT(*) FROM t"); err != nil {
					t.Error(err)
				}
			})
		}
		wg.Wait()
		author.SetMaxIdleConns(0) // closes them
		time.Sleep(3500 * time.Millisecond)
	}
	usage := rows(t, op, "SELECT SUM(statements) FROM information_schema.fundb_tenant_usage WHERE tenant_name = 'blog'")
	if n, _ := strconv.Atoi(strings.Trim(fmt.Sprint(usage), "[]")); n < 40 {
		t.Errorf("only %d statements were counted", n)
	}
}
