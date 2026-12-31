package test

import (
	"context"
	"fmt"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// TestXAHuge prepares more than a transaction of FoundationDB can hold, and has the server
// fail at each step of it.
func TestXAHuge(t *testing.T) {
	const all = "UPDATE a SET v = v + 1 WHERE id < 1000000"
	for _, stage := range []string{"", "staged", "marked"} {
		t.Run(stage, func(t *testing.T) {
			t.Parallel()
			d, one, two := largeServers(t)
			fill(t, one)
			settled(t, d, one)
			exec(t, one, "SET GLOBAL fundb_binlog = ON")
			stop, end := swap(t, two), watch(t, one, two)
			defer end()
			defer stop()
			crashed := &atomic.Bool{}
			d.StopLarge(func(at string) bool { return at == stage && crashed.CompareAndSwap(false, true) })
			s := session(t, one)
			prepareIt := func() error {
				for _, q := range []string{"XA START 'h'", all, "XA END 'h'", "XA PREPARE 'h'"} {
					if _, err := s.ExecContext(t.Context(), q); err != nil {
						return fmt.Errorf("%s: %w", q, err)
					}
				}
				return nil
			}
			err := prepareIt()
			if crashed.Load() != (stage != "") || (err != nil) != (stage != "") {
				t.Fatal(stage, err)
			}
			if stage != "" {
				t.Log(err)
				want(t, two, []string{}, "XA RECOVER")
				time.Sleep(20 * time.Second) // until another server has noticed
				want(t, two, []string{"0|0"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
				s = session(t, one)
				if err := prepareIt(); err != nil {
					t.Fatal(err)
				}
			}
			w := session(t, two)
			exec(t, w, "SET innodb_lock_wait_timeout=1")
			want(t, w, []string{"0|0"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
			for _, q := range []string{"UPDATE a SET v=9 WHERE id=17", "DELETE FROM a WHERE u='u24999'", all, "INSERT INTO a VALUES (5,0,0,'q','')"} {
				if _, err := w.ExecContext(t.Context(), q); !hasCode(err, 1205) && !hasCode(err, 1062) {
					t.Errorf("%s: %v", q, err)
				}
			}
			fails(t, w, 1205, "UPDATE a SET k=9 WHERE id=17")
			for _, q := range []string{"BEGIN", "INSERT INTO a VALUES (2000000,500,77,'q','')", "ROLLBACK"} {
				exec(t, w, q)
			}
			want(t, w, []string{"1|1|0|h"}, "XA RECOVER")
			exec(t, w, "XA COMMIT 'h'")
			want(t, one, []string{"1|1"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
			exec(t, one, "XA START 'g'")
			end()
			if n := stop(); n == 0 {
				t.Error("nobody else could do anything")
			}
			settled(t, d, two)
			nothingLeft(t, d)
			check(t, d, "test")
		})
	}
}

// TestXAHugeRollback removes a large one, and one of many small rows.
func TestXAHugeRollback(t *testing.T) {
	d, one, two := largeServers(t)
	fill(t, one)
	prepare(t, one, "'h'", "UPDATE a SET v = v + 1 WHERE id < 1000000", "SELECT COUNT(*) FROM a FOR UPDATE")
	w := session(t, two)
	exec(t, w, "SET innodb_lock_wait_timeout=1")
	fails(t, w, 1205, "UPDATE a SET v=9 WHERE id=1000005")
	exec(t, w, "XA ROLLBACK 'h'")
	affected(t, w, 1, "UPDATE a SET v=9 WHERE id=1000005")
	want(t, two, []string{"0|0"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
	nothingLeft(t, d)
	settled(t, d, two)
	check(t, d, "test")
	exec(t, w, "SET GLOBAL fundb_large_transactions = OFF")
	prepare(t, one, "'s'", "UPDATE a SET v = 77 WHERE id < 200")
	exec(t, w, "XA COMMIT 's'")
	want(t, two, []string{"200"}, "SELECT COUNT(*) FROM a WHERE v = 77")
	s := session(t, one)
	exec(t, s, "XA START 'h'")
	if _, err := s.ExecContext(t.Context(), "UPDATE a SET v = v + 1 WHERE id < 1000000"); err == nil {
		exec(t, s, "XA END 'h'")
		fails(t, s, 1197, "XA PREPARE 'h'")
	}
	nothingLeft(t, d)
}

// TestXALong prepares a transaction that has lasted longer than FoundationDB's five seconds.
func TestXALong(t *testing.T) {
	d, one, two := longServers(t)
	exec(t, one, "CREATE TABLE t (id INT PRIMARY KEY, v INT)")
	exec(t, one, "INSERT INTO t VALUES (1,1),(2,2),(3,3)")
	s := session(t, one)
	exec(t, s, "XA START 'l'")
	exec(t, s, "UPDATE t SET v=10 WHERE id=1")
	want(t, s, []string{"15"}, "SELECT SUM(v) FROM t")
	time.Sleep(tooLate)
	exec(t, two, "UPDATE t SET v=30 WHERE id=3")
	exec(t, s, "UPDATE t SET v=20 WHERE id=2")
	time.Sleep(tooLate)
	exec(t, s, "XA END 'l'")
	exec(t, s, "XA PREPARE 'l'")
	want(t, two, []string{"1|1", "2|2", "3|30"}, "SELECT * FROM t ORDER BY id")
	w := session(t, two)
	exec(t, w, "BEGIN") // one that waits for longer than five seconds
	done := make(chan error, 1)
	go func() { _, err := w.ExecContext(context.Background(), "UPDATE t SET v=v+1 WHERE id=1"); done <- err }()
	time.Sleep(tooLate)
	exec(t, two, "XA COMMIT 'l'")
	if err := <-done; err != nil {
		t.Error(err)
	}
	exec(t, w, "COMMIT")
	want(t, two, []string{"1|11", "2|20", "3|30"}, "SELECT * FROM t ORDER BY id")
	nothingLeft(t, d)
}

// TestXADefinitions has DDL statements meet prepared transactions.
func TestXADefinitions(t *testing.T) {
	c := newCluster(t, 2)
	a, b := c.conns[0], c.conns[1]
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "CREATE TABLE d.p (id INT PRIMARY KEY)")
	exec(t, a, "CREATE TABLE d.t (id INT PRIMARY KEY, v INT, p INT)")
	exec(t, a, "CREATE TABLE d.o (id INT PRIMARY KEY, v INT)")
	exec(t, a, "INSERT INTO d.t VALUES (1,1,1),(2,2,2)")
	prepare(t, a, "'x'", "UPDATE d.t SET v=5 WHERE id=1")
	s := session(t, b)
	exec(t, s, "SET lock_wait_timeout=1")
	for _, q := range []string{"ALTER TABLE d.t ADD KEY (v)", "ALTER TABLE d.t MODIFY v BIGINT", "ALTER TABLE d.t ADD z INT", "TRUNCATE TABLE d.t", "DROP TABLE d.t",
		"DROP DATABASE d", "RENAME TABLE d.t TO d.u", "CREATE TRIGGER d.tr BEFORE INSERT ON d.t FOR EACH ROW SET NEW.v=1", "SET GLOBAL fundb_binlog = ON"} {
		begin := time.Now()
		if _, err := s.ExecContext(t.Context(), q); !hasCode(err, 1205) {
			t.Errorf("%s: %v", q, err)
		} else if took := time.Since(begin); took > 5*time.Second {
			t.Errorf("%s took %v", q, took)
		}
	}
	// Other tables do not matter.
	for _, q := range []string{"ALTER TABLE d.o ADD KEY (v)", "ALTER TABLE d.o MODIFY v BIGINT", "TRUNCATE TABLE d.o", "CREATE TABLE d.n (id INT)", "DROP TABLE d.n", "DROP TABLE d.o"} {
		exec(t, s, q)
	}
	exec(t, b, "XA COMMIT 'x'")
	want(t, b, []string{"1|5|1", "2|2|2"}, "SELECT * FROM d.t ORDER BY id")

	// While transactions are prepared all the time, DDL statements still get their turn. What
	// is prepared during the copy of a table takes part in it.
	var wg sync.WaitGroup
	over := make(chan struct{})
	var done atomic.Int64
	for w := range 4 {
		wg.Go(func() {
			s := session(t, c.conns[w%2])
			for n := 0; ; n++ {
				select {
				case <-over:
					return
				default:
				}
				id := fmt.Sprintf("'%d.%d'", w, n)
				q := []string{"XA START " + id, fmt.Sprintf("INSERT INTO d.t (id, v, p) VALUES (%d, %d, 1)", 10+w*100000+n, n), fmt.Sprintf("UPDATE d.t SET v = v + 1 WHERE id = %d", 10+w*100000+n-1),
					"XA END " + id, "XA PREPARE " + id, "XA COMMIT " + id}
				for i, q := range q {
					if _, err := s.ExecContext(t.Context(), q); err != nil {
						if !hasCode(err, 1213) && !hasCode(err, 1614) && !hasCode(err, 1412) {
							t.Errorf("%s: %v", q, err)
						}
						if i < 5 {
							s.ExecContext(t.Context(), "XA END "+id)
							s.ExecContext(t.Context(), "XA ROLLBACK "+id)
						}
						break
					} else if i == 5 {
						done.Add(1)
					}
				}
			}
		})
	}
	exec(t, s, "SET lock_wait_timeout=30")
	for _, q := range []string{"ALTER TABLE d.t ADD z INT", "ALTER TABLE d.t ADD KEY kv (v)", "ALTER TABLE d.t MODIFY v BIGINT", "ALTER TABLE d.t DROP KEY kv", "ALTER TABLE d.t DROP z", "ALTER TABLE d.t ADD UNIQUE KEY (id, v)"} {
		time.Sleep(300 * time.Millisecond)
		begin, before := time.Now(), done.Load()
		exec(t, s, q)
		t.Logf("%s: %v, meanwhile %d transactions", q, time.Since(begin), done.Load()-before)
	}
	close(over)
	wg.Wait()
	want(t, b, []string{fmt.Sprint(done.Load() + 2)}, "SELECT COUNT(*) FROM d.t")
	nothingLeft(t, c.db)
	check(t, c.db, "d")
}

// TestXABranches checks that snapshots and branches have nothing of prepared transactions, and
// that branches have their own.
func TestXABranches(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.t (id INT PRIMARY KEY, v INT, KEY (v))")
	exec(t, op, "INSERT INTO d.t VALUES (1,1),(2,2),(3,3)")
	prepare(t, op, "'x'", "UPDATE d.t SET v=10 WHERE id=1", "INSERT INTO d.t VALUES (4,4)")
	exec(t, op, "CREATE SNAPSHOT s")
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH b FROM SNAPSHOT s ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", port))
	b := tenant(t, "127.0.0.1", port, "ann:one", "")
	want(t, b, []string{}, "XA RECOVER")
	exec(t, b, "UPDATE d.t SET v=20 WHERE id=1") // there is no lock here
	prepare(t, b, "'x'", "UPDATE d.t SET v=30 WHERE id=2")
	want(t, b, []string{"1|1|0|x"}, "XA RECOVER")
	exec(t, op, "XA COMMIT 'x'")
	want(t, op, []string{"1|10", "2|2", "3|3", "4|4"}, "SELECT * FROM d.t ORDER BY id")
	want(t, b, []string{"1|20", "2|2", "3|3"}, "SELECT * FROM d.t ORDER BY id")
	exec(t, b, "XA COMMIT 'x'")
	want(t, b, []string{"1|20", "2|30", "3|3"}, "SELECT * FROM d.t ORDER BY id")
	x := branchDB(t, system, "b")
	nothingLeft(t, x)
	checkAll(t, x, "d")
	s := session(t, b)
	exec(t, s, "SET cte_max_recursion_depth=100000")
	exec(t, s, "XA START 'big'")
	if _, err := s.ExecContext(t.Context(), "INSERT INTO d.t WITH RECURSIVE n AS (SELECT 100 i UNION ALL SELECT i+1 FROM n WHERE i<40000) SELECT i, i FROM n"); err != nil {
		t.Log(err)
	} else {
		exec(t, s, "XA END 'big'")
		fails(t, s, 1197, "XA PREPARE 'big'")
	}
	exec(t, op, "DROP BRANCH b")
	exec(t, op, "DROP SNAPSHOT s")

	p := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", p))
	shop := tenant(t, "127.0.0.1", p, "ann:one", "")
	exec(t, shop, "CREATE DATABASE d")
	exec(t, shop, "CREATE TABLE d.t (id INT PRIMARY KEY)")
	prepare(t, shop, "'x'", "INSERT INTO d.t VALUES (1)")
	want(t, op, []string{}, "XA RECOVER")
	fails(t, op, 1397, "XA COMMIT 'x'")
	fails(t, op, 1210, "DROP TENANT shop")
	exec(t, shop, "XA ROLLBACK 'x'")
	exec(t, op, "DROP TENANT shop")
	nothingLeft(t, system)
	check(t, system, "d")
}

// TestXABinlog has a FunDB server replicate from one with XA transactions. In the log they
// are ordinary ones.
func TestXABinlog(t *testing.T) {
	from, to := newCluster(t, 2), newCluster(t, 1)
	a, b := from.conns[0], to.conns[0]
	exec(t, a, "SET GLOBAL fundb_binlog = COPY")
	for one(t, a, "SELECT @@fundb_binlog") != "ON" {
		time.Sleep(50 * time.Millisecond)
	}
	exec(t, a, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, a, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	exec(t, a, "CREATE DATABASE d")
	host, port, _ := net.SplitHostPort(from.addrs[0])
	exec(t, b, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	exec(t, b, "START REPLICA")
	exec(t, a, "CREATE TABLE d.t (id INT PRIMARY KEY, v INT)")
	exec(t, a, "INSERT INTO d.t VALUES (1,1),(2,2),(3,3)")
	prepare(t, a, "'one'", "UPDATE d.t SET v=10 WHERE id=1", "INSERT INTO d.t VALUES (4,4)")
	prepare(t, a, "'two'", "DELETE FROM d.t WHERE id=2")
	exec(t, a, "UPDATE d.t SET v=30 WHERE id=3")
	caughtUp(t, a, b, "d")
	want(t, b, []string{"1|1", "2|2", "3|30"}, "SELECT * FROM d.t ORDER BY id")
	exec(t, from.conns[1], "XA COMMIT 'one'")
	exec(t, a, "XA ROLLBACK 'two'")
	caughtUp(t, a, b, "d")
	want(t, b, []string{"1|10", "2|2", "3|30", "4|4"}, "SELECT * FROM d.t ORDER BY id")
	want(t, b, []string{}, "XA RECOVER")
}

// TestXAFromSource follows MySQL and MariaDB servers with XA transactions, whose prepared
// ones have to be here, too.
func TestXAFromSource(t *testing.T) {
	for _, name := range []string{"MYSQL_DSN", "MARIADB_DSN"} {
		t.Run(name, func(t *testing.T) {
			t.Parallel()
			schema := scratch("fundb_repl_xa")
			d := serverAt(t, name, schema)
			if d == nil {
				t.Skip(name + " is not set")
			}
			source, err := mysql.ParseDSN(os.Getenv(name))
			if err != nil {
				t.Fatal(err)
			}
			host, port, _ := net.SplitHostPort(source.Addr)
			maria := name == "MARIADB_DSN"
			exec(t, d, "CREATE USER IF NOT EXISTS replxa IDENTIFIED BY 'repl-secret'")
			exec(t, d, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO replxa")
			c := newCluster(t, 2)
			fun := c.conns[0]
			exec(t, fun, "SET GLOBAL fundb_binlog = ON")
			exec(t, fun, "CREATE DATABASE "+schema)
			if maria {
				exec(t, fun, "SET GLOBAL gtid_slave_pos = '"+value(t, d, "SELECT @@gtid_binlog_pos")+"'")
				exec(t, fun, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='replxa', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_USE_GTID=slave_pos", host, port))
			} else {
				at := strings.Split(one(t, d, "SHOW BINARY LOG STATUS"), "|")
				exec(t, fun, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='replxa', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, GET_SOURCE_PUBLIC_KEY=1, SOURCE_LOG_FILE='%s', SOURCE_LOG_POS=%s", host, port, at[0], at[1]))
			}
			exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
			exec(t, fun, "START REPLICA")
			x := func(n int) string { return fmt.Sprintf("'%s','%d',%d", schema, n, n) }
			free := func(n int) {
				for i := range n {
					d.Exec("XA ROLLBACK " + x(i))
				}
			}
			t.Cleanup(func() { free(60) })
			exec(t, d, "CREATE TABLE t (id INT PRIMARY KEY, v INT, pad TEXT)")
			exec(t, d, "INSERT INTO t VALUES (1,1,''),(2,2,''),(3,3,''),(4,4,'')")
			prepared := func(n int, queries ...string) {
				s := session(t, d)
				exec(t, s, "XA START "+x(n))
				for _, q := range queries {
					exec(t, s, q)
				}
				exec(t, s, "XA END "+x(n))
				exec(t, s, "XA PREPARE "+x(n))
			}
			finish := func(n int, what string) {
				var err error
				for range 50 {
					if _, err = d.Exec("XA " + what + " " + x(n)); err == nil {
						return
					}
					time.Sleep(20 * time.Millisecond)
				}
				t.Fatal(err)
			}
			s := session(t, d)
			begin := func(n int, queries ...string) { // and commit in the same session
				exec(t, s, "XA START "+x(n))
				for _, q := range queries {
					exec(t, s, q)
				}
				exec(t, s, "XA END "+x(n))
			}
			if !maria {
				prepared(1, "UPDATE t SET v=10 WHERE id=1", "INSERT INTO t VALUES (5,5,'')")
				prepared(2, "DELETE FROM t WHERE id=2")
				caughtUp(t, d, fun, schema)
				want(t, fun, []string{fmt.Sprintf("1|%d|1|%s1", len(schema), schema), fmt.Sprintf("2|%d|1|%s2", len(schema), schema)}, "XA RECOVER")
				want(t, fun, []string{"1|1", "2|2", "3|3", "4|4"}, "SELECT id, v FROM "+schema+".t ORDER BY id")
				f := session(t, fun)
				exec(t, f, "SET innodb_lock_wait_timeout=1")
				fails(t, f, 1205, "UPDATE "+schema+".t SET v=7 WHERE id=1")
			}
			begin(3, "UPDATE t SET v=33 WHERE id=3")
			exec(t, s, "XA COMMIT "+x(3)+" ONE PHASE")
			begin(4, "UPDATE t SET v=v+1 WHERE id=3")
			exec(t, s, "XA PREPARE "+x(4))
			exec(t, s, "XA COMMIT "+x(4))
			begin(5, "UPDATE t SET v=v+1 WHERE id=4")
			exec(t, s, "XA PREPARE "+x(5))
			exec(t, s, "XA ROLLBACK "+x(5))
			if !maria {
				finish(1, "COMMIT")
				finish(2, "ROLLBACK")
			}
			// Many at a time, which end in another order, with other transactions between them.
			for n := 20; n < 40; n++ {
				begin(n, fmt.Sprintf("INSERT INTO t VALUES (%d, 0, REPEAT('x', %d))", n*10, n*1000), fmt.Sprintf("INSERT INTO t VALUES (%d, 0, 'y')", n*10+1))
				exec(t, s, "XA PREPARE "+x(n))
				if n%3 > 0 {
					exec(t, s, "XA COMMIT "+x(n))
				} else {
					exec(t, s, "XA ROLLBACK "+x(n))
				}
				exec(t, s, "UPDATE t SET v=v+1 WHERE id=1")
			}
			caughtUp(t, d, fun, schema)
			sameTables(t, fun, d, schema)
			want(t, fun, []string{}, "XA RECOVER")
			nothingLeft(t, c.db)
			check(t, c.db, schema)
		})
	}
}

// TestXAOfParts prepares changes of tables with partitions, spatial indexes and shapes on one
// server and finishes them on another.
func TestXAOfParts(t *testing.T) {
	c := newCluster(t, 2)
	a, b := c.conns[0], c.conns[1]
	exec(t, a, "SET GLOBAL fundb_binlog = ON")
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "CREATE TABLE d.p (id INT PRIMARY KEY, v INT, KEY (v)) PARTITION BY RANGE (id) (PARTITION a VALUES LESS THAN (100), PARTITION b VALUES LESS THAN (200), PARTITION c VALUES LESS THAN MAXVALUE)")
	exec(t, a, "CREATE TABLE d.s (id INT PRIMARY KEY, g POINT NOT NULL SRID 0, SPATIAL KEY (g))")
	exec(t, a, "INSERT INTO d.p VALUES (1,1),(101,2),(201,3)")
	exec(t, a, "INSERT INTO d.s VALUES (1,POINT(1,1)),(2,POINT(2,2))")
	prepare(t, a, "'x'", "UPDATE d.p SET v = v + 10", "INSERT INTO d.p VALUES (102, 7)", "DELETE FROM d.p WHERE id = 1", "UPDATE d.p SET id = 150 WHERE id = 201",
		"INSERT INTO d.s VALUES (3, POINT(3, 3))", "UPDATE d.s SET g = POINT(9, 9) WHERE id = 1")
	want(t, b, []string{"1|1", "101|2", "201|3"}, "SELECT * FROM d.p ORDER BY id")
	s := session(t, b)
	exec(t, s, "SET lock_wait_timeout=1, innodb_lock_wait_timeout=1")
	for _, q := range []string{"ALTER TABLE d.p TRUNCATE PARTITION c", "ALTER TABLE d.p DROP PARTITION a", "ALTER TABLE d.p REMOVE PARTITIONING", "ALTER TABLE d.s DROP KEY g", "UPDATE d.p SET v = 0 WHERE id = 101", "INSERT INTO d.p VALUES (150, 1)"} {
		if _, err := s.ExecContext(t.Context(), q); !hasCode(err, 1205) {
			t.Errorf("%s: %v", q, err)
		}
	}
	exec(t, s, "INSERT INTO d.p VALUES (160, 1)")
	want(t, b, []string{"d.p,d.s"}, "SELECT REPLACE(TABLES, ' ', '') FROM information_schema.FUNDB_PREPARED_TRANSACTIONS")
	exec(t, b, "XA COMMIT 'x'")
	want(t, a, []string{"101|12", "102|7", "150|13", "160|1"}, "SELECT * FROM d.p ORDER BY id")
	want(t, a, []string{"150|13"}, "SELECT * FROM d.p FORCE INDEX (v) WHERE v = 13")
	want(t, a, []string{"0", "4", "0"}, "SELECT TABLE_ROWS FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = 'd' AND TABLE_NAME = 'p' ORDER BY PARTITION_ORDINAL_POSITION")
	want(t, a, []string{"1", "3"}, "SELECT id FROM d.s FORCE INDEX (g) WHERE ST_Distance(g, POINT(6, 6)) < 5 ORDER BY id")
	exec(t, a, "ALTER TABLE d.p TRUNCATE PARTITION b")
	want(t, b, []string{"0"}, "SELECT COUNT(*) FROM d.p")

	// Events use other keys: neither of them knows of the other.
	exec(t, a, "SET GLOBAL event_scheduler = OFF")
	prepare(t, a, "'y'", "INSERT INTO d.p VALUES (5, 5)")
	exec(t, a, "SET GLOBAL event_scheduler = ON")
	exec(t, a, "CREATE EVENT d.e ON SCHEDULE EVERY 1 SECOND DO INSERT INTO d.s SELECT MAX(id) + 1, POINT(1, 1) FROM d.s")
	time.Sleep(2500 * time.Millisecond)
	exec(t, b, "XA ROLLBACK 'y'")
	exec(t, b, "DROP EVENT d.e")
	if n := single(t, b, "SELECT COUNT(*) > 3 FROM d.s"); n != "1" {
		t.Error("the event did not run")
	}
	nothingLeft(t, c.db)
	check(t, c.db, "d")
}
