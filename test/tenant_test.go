package test

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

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

// operators starts processes that serve an operator's instance and its tenants.
// The second one listens for tenants on another address of this machine.
func operators(t *testing.T) (list []*sql.DB, system *store.DB) {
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
		go s.Serve(l)
		done, ended := make(chan struct{}), make(chan struct{})
		x := server.Tenants{System: d, Host: host, New: func(d *store.DB) (*server.Server, error) { return server.New(d, plugin, nil) }}
		go func() { x.Run(done); close(ended) }()
		t.Cleanup(func() { l.Close(); close(done); <-ended })
		c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/", l.Addr()))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		list = append(list, c)
	}
	return list, system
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
	ops, system := operators(t)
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
	want(t, shop, []string{}, "SELECT * FROM information_schema.fundb_tenants")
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
	ops, _ := operators(t)
	port, other := freePort(t), freePort(t)
	const limit = 400
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT small ADMIN 'a' IDENTIFIED BY 'b' PORT %d MAX_REQUEST_UNITS %d", port, limit))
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

	exec(t, ops[0], "ALTER TENANT small MAX_REQUEST_UNITS 0 MAX_STORAGE '10M'")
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
