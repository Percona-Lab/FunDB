package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// promote has a branch become independent and waits for that.
func promote(t *testing.T, op *sql.DB, name string) {
	t.Helper()
	exec(t, op, "PROMOTE BRANCH "+name+" MAX_SLOWDOWN 1")
	exec(t, op, "PROMOTE BRANCH "+name+" MAX_SLOWDOWN ANY")
	for begin := time.Now(); ; time.Sleep(100 * time.Millisecond) {
		if len(rows(t, op, "SELECT 1 FROM information_schema.fundb_branches WHERE branch_name = '"+name+"'")) == 0 {
			return
		}
		if time.Since(begin) > time.Minute {
			t.Fatalf("branch %s is still not independent: %v", name, rows(t, op, "SHOW BRANCHES"))
		}
	}
}

func TestPromoteBranch(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	// The snapshot is not the first one, so that epochs matter.
	for _, name := range []string{"x", "y", "z"} {
		exec(t, op, "CREATE SNAPSHOT "+name)
	}
	exec(t, op, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(100), n INT)")
	exec(t, op, "CREATE INDEX n ON d.t (n)")    // which notes the epoch
	exec(t, op, "CREATE TABLE d.plain (v INT)") // with hidden row ids
	exec(t, op, "CREATE TABLE d.gone (id INT PRIMARY KEY)")
	exec(t, op, "CREATE TABLE d.big (id INT PRIMARY KEY, b LONGTEXT)")
	exec(t, op, "CREATE VIEW d.w AS SELECT id, v FROM d.t WHERE n > 1")
	exec(t, op, "CREATE FUNCTION d.twice(x INT) RETURNS INT DETERMINISTIC RETURN 2 * x")
	exec(t, op, "CREATE USER app IDENTIFIED BY 'pw'")
	exec(t, op, "GRANT ALL ON d.* TO app")
	exec(t, op, "INSERT INTO d.t (v, n) VALUES ('a', 1), ('b', 2), ('c', 3), ('d', 4)")
	exec(t, op, "INSERT INTO d.plain VALUES (1), (2)")
	exec(t, op, "INSERT INTO d.gone VALUES (1)")
	exec(t, op, "INSERT INTO d.big VALUES (1, REPEAT('x', 3000000))")
	exec(t, op, "CREATE SNAPSHOT nightly")
	exec(t, op, "UPDATE d.t SET n = n + 100")
	exec(t, op, "DROP TABLE d.big")

	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT nightly PORT %d", port))
	dev := tenant(t, "127.0.0.1", port, "root:secret", "d")
	other := tenant(t, "127.0.0.2", port, "app:pw", "d")
	exec(t, dev, "DELETE FROM t WHERE id = 1")
	exec(t, dev, "UPDATE t SET n = 20 WHERE id = 2")
	exec(t, dev, "DROP TABLE gone")
	exec(t, dev, "CREATE INDEX by_v ON t (v)")
	fails(t, op, 1210, "PROMOTE BRANCH nobody")
	fails(t, op, 1064, "PROMOTE BRANCH")
	fails(t, op, 1064, "PROMOTE BRANCH dev now")
	var stale *store.DB
	if external == "" {
		list, err := system.store().Tenants()
		if err != nil {
			t.Fatal(err)
		}
		stale = system.store().Tenant(list[slices.IndexFunc(list, func(x *store.Tenant) bool { return x.Name == "dev" })])
	}

	promote(t, op, "dev")
	same := func(c *sql.DB) {
		t.Helper()
		want(t, c, []string{"2|b|20", "3|c|3", "4|d|4"}, "SELECT * FROM t")
		want(t, c, []string{"3|c|3", "4|d|4", "2|b|20"}, "SELECT * FROM t FORCE INDEX (n) WHERE n > 0 ORDER BY n")
		want(t, c, []string{"3"}, "SELECT COUNT(*) FROM t")
		want(t, c, []string{"1", "2"}, "SELECT * FROM plain")
		want(t, c, []string{"3000000"}, "SELECT LENGTH(b) FROM big")
		want(t, c, []string{"2|b", "3|c", "4|d"}, "SELECT * FROM w")
		want(t, c, []string{"4"}, "SELECT twice(2)")
		want(t, c, []string{"big", "plain", "t", "w"}, "SHOW TABLES")
	}
	same(dev) // the same connections as before
	same(other)
	checkAll(t, branchDB(t, system, "dev"), "d")
	if stale != nil { // a server that has not noticed yet
		checkAll(t, &instance{inner: &server.Probe{DB: stale}}, "d")
	}
	fails(t, op, 1210, "PROMOTE BRANCH dev")
	fails(t, op, 1210, "DROP BRANCH dev")
	fails(t, op, 1210, "RESET BRANCH dev")
	want(t, op, []string{"dev|ACTIVE|NULL"}, "SELECT tenant_name, state, snapshot_name FROM information_schema.fundb_tenants")

	// Nothing of the original is needed any more.
	for _, name := range []string{"nightly", "x", "y", "z"} {
		exec(t, op, "DROP SNAPSHOT "+name)
	}
	exec(t, op, "DROP DATABASE d")
	system.none(t, "history")
	time.Sleep(2500 * time.Millisecond) // servers look every second
	same(dev)
	same(other)
	exec(t, dev, "INSERT INTO t (v, n) VALUES ('new', 5)")
	want(t, dev, []string{"1"}, "SELECT id > 4 FROM t WHERE v = 'new'")
	exec(t, dev, "DELETE FROM t WHERE v = 'new'")
	exec(t, dev, "INSERT INTO plain VALUES (3)")
	want(t, dev, []string{"1", "2", "3"}, "SELECT * FROM plain ORDER BY v")
	exec(t, dev, "DELETE FROM plain WHERE v = 3")
	checkAll(t, branchDB(t, system, "dev"), "d")
	branchDB(t, system, "dev").none(t, "orphans")

	// It can have snapshots and branches of its own.
	exec(t, op, "CREATE SNAPSHOT s OF TENANT dev")
	exec(t, dev, "UPDATE t SET n = n + 1000, v = CONCAT(v, v)")
	exec(t, dev, "DELETE FROM t WHERE id = 3")
	exec(t, dev, "CREATE INDEX later ON t (v, n)")
	p2 := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev2 FROM SNAPSHOT s OF TENANT dev PORT %d", p2))
	dev2 := tenant(t, "127.0.0.1", p2, "root:secret", "d")
	same(dev2)
	want(t, dev2, []string{"b", "c", "d"}, "SELECT v FROM t FORCE INDEX (by_v) ORDER BY v")
	checkAll(t, branchDB(t, system, "dev2"), "d")
	fails(t, op, 1210, "DROP TENANT dev")
	promote(t, op, "dev2")
	exec(t, op, "DROP TENANT dev")
	time.Sleep(2500 * time.Millisecond)
	same(dev2)
}

// TestPromoteUnderLoad promotes a branch while sessions at two servers change it.
func TestPromoteUnderLoad(t *testing.T) {
	const accounts, amount = 60000, 100
	ops, system, servers := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.t (id INT PRIMARY KEY, n INT, pad VARCHAR(300), KEY (n))")
	var wg sync.WaitGroup
	for from := 0; from < accounts; from += 1000 {
		wg.Go(func() {
			var list []string
			for id := from; id < from+1000; id++ {
				list = append(list, fmt.Sprintf("(%d, %d, REPEAT('%c', 300))", id, amount, 'a'+id%26))
			}
			exec(t, op, "INSERT INTO d.t VALUES "+strings.Join(list, ","))
		})
	}
	wg.Wait()
	exec(t, op, "CREATE SNAPSHOT s")
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s PORT %d REQUEST_UNITS 0 MAX_STORAGE '1M'", port))
	exec(t, op, "DELETE FROM d.t WHERE id < 5000")
	fails(t, op, 1210, "PROMOTE BRANCH dev")
	exec(t, op, "ALTER BRANCH dev MAX_STORAGE '1G'")
	conns := []*sql.DB{tenant(t, "127.0.0.1", port, "root:secret", "d"), tenant(t, "127.0.0.2", port, "root:secret", "d")}

	ctx, stop := context.WithCancel(context.Background())
	defer stop()
	var moves, failures, sums atomic.Int64
	for i := range 16 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(i), 1))
			c := conns[i%2]
			for ctx.Err() == nil {
				tx, err := c.Begin()
				if err != nil {
					t.Error(err)
					return
				}
				a, b, n := r.IntN(accounts), r.IntN(accounts), r.IntN(50)
				if a == b {
					tx.Rollback()
					continue
				}
				_, err = tx.Exec("UPDATE t SET n = n - ? WHERE id = ?", n, a)
				if err == nil {
					_, err = tx.Exec("UPDATE t SET n = n + ? WHERE id = ?", n, b)
				}
				if err == nil && r.IntN(3) == 0 { // the row moves to another place
					if _, err = tx.Exec("INSERT INTO t SELECT id + 1000000, n, pad FROM t WHERE id = ?", a); err == nil {
						_, err = tx.Exec("DELETE FROM t WHERE id = ?", a)
					}
				}
				if err == nil {
					err = tx.Commit()
				} else {
					tx.Rollback()
				}
				// 1062: it was moved, came back in between, or so
				if err != nil && !hasCode(err, 1213) && !hasCode(err, 1205) && !hasCode(err, 1062) {
					t.Error(err)
					return
				} else if err != nil {
					failures.Add(1)
				} else {
					moves.Add(1)
				}
			}
		})
	}
	// An update of a row that has moved changes nothing, so money gets lost or made
	// up. A table without that shows whether every transaction is seen as a whole.
	exec(t, conns[0], "CREATE TABLE pairs (id INT PRIMARY KEY, n INT)")
	exec(t, conns[0], "INSERT INTO pairs VALUES (1, 0), (2, 0)")
	wg.Go(func() {
		for i := 0; ctx.Err() == nil; i++ {
			if _, err := conns[i%2].Exec("UPDATE pairs SET n = n + IF(id = 1, 1, -1)"); err != nil && !hasCode(err, 1213) {
				t.Error(err)
				return
			}
		}
	})
	wg.Go(func() {
		for i := 0; ctx.Err() == nil; i++ {
			var pairs, count, scan int
			if err := conns[i%2].QueryRow("SELECT (SELECT SUM(n) FROM pairs), (SELECT COUNT(*) FROM t), (SELECT COUNT(id + 0) FROM t WHERE n > -1000000)").Scan(&pairs, &count, &scan); err != nil {
				t.Error(err)
				return
			}
			if pairs != 0 || count != accounts || scan != accounts {
				t.Errorf("sum %d, %d rows, %d by a scan", pairs, count, scan)
				return
			}
			sums.Add(1)
		}
	})
	time.Sleep(time.Second)
	// Servers that stop in the middle, so that others have to go on.
	wg.Go(func() {
		for range 3 {
			p, err := start(servers[0].keyspace, "secret", how{host: "127.0.0.3", tenants: true})
			if err != nil {
				t.Error(err)
				return
			}
			time.Sleep(1500 * time.Millisecond)
			p.stop()
		}
	})
	before := moves.Load()
	begin := time.Now()
	promote(t, op, "dev")
	took, during := time.Since(begin), moves.Load()-before
	time.Sleep(time.Second)
	exec(t, op, "DROP SNAPSHOT s")
	time.Sleep(2 * time.Second)
	stop()
	wg.Wait()
	if sums.Load() < 5 {
		t.Errorf("only %d sums", sums.Load())
	}
	t.Logf("promoted in %v with %d transactions meanwhile; %d altogether, %d failed, %d sums", took.Round(time.Millisecond), during, moves.Load(), failures.Load(), sums.Load())
	checkAll(t, branchDB(t, system, "dev"), "d")
	want(t, conns[0], []string{fmt.Sprint(accounts)}, "SELECT COUNT(*) FROM t")
}

// TestPromoteTwice has several servers copy the same at the same time, as if the
// lease did not work.
func TestPromoteTwice(t *testing.T) {
	db.needed(t)
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	var list []string
	for i := range 40 {
		exec(t, op, fmt.Sprintf("CREATE TABLE d.t%d (id INT PRIMARY KEY, n INT, KEY (n))", i))
		list = append(list, fmt.Sprintf("(%d, %d)", i, i))
	}
	for i := range 40 {
		exec(t, op, fmt.Sprintf("INSERT INTO d.t%d VALUES %s", i, strings.Join(list, ",")))
	}
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev PORT %d", port))
	dev := tenant(t, "127.0.0.1", port, "root:secret", "d")
	for i := range 40 {
		exec(t, dev, fmt.Sprintf("DELETE FROM t%d WHERE id = %d", i, i))
	}
	var wg sync.WaitGroup
	for range 6 {
		wg.Go(func() {
			if _, err := branchDB(t, system, "dev").ask("POST", "/adopt", nil); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
	promote(t, op, "dev")
	for i := range 40 {
		want(t, dev, []string{"39"}, fmt.Sprintf("SELECT COUNT(*) FROM t%d", i))
	}
	checkAll(t, branchDB(t, system, "dev"), "d")
}
