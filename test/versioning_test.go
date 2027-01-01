package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// followMariaDB starts replication from the server of MARIADB_DSN. d uses the schema there.
func followMariaDB(t *testing.T, schema string) (d, fun *sql.DB) {
	d = serverAt(t, "MARIADB_DSN", schema)
	if d == nil {
		t.Skip("MARIADB_DSN is not set")
	}
	if value(t, d, "SELECT @@log_bin = 1 AND @@binlog_format = 'ROW'") != "1" {
		t.Skip("the server has no binary log of rows")
	}
	d.SetMaxOpenConns(1)
	source, err := mysql.ParseDSN(os.Getenv("MARIADB_DSN"))
	if err != nil {
		t.Fatal(err)
	}
	host, port, _ := net.SplitHostPort(source.Addr)
	exec(t, d, "CREATE OR REPLACE USER "+schema+" IDENTIFIED BY 'repl-secret'")
	t.Cleanup(func() { d.ExecContext(context.Background(), "DROP USER "+schema) })
	exec(t, d, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO "+schema)
	fun = newCluster(t, 1).conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	exec(t, fun, "SET GLOBAL gtid_slave_pos = '"+value(t, d, "SELECT @@gtid_binlog_pos")+"'")
	exec(t, fun, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='%s', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_USE_GTID=slave_pos", host, port, schema))
	exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
	exec(t, fun, "START SLAVE")
	exec(t, d, "USE "+schema)
	return d, fun
}

// TestVersionsFromMariaDB follows a MariaDB server with system-versioned tables and periods.
func TestVersionsFromMariaDB(t *testing.T) {
	schema := scratch("fundb_vers_maria")
	d, fun := followMariaDB(t, schema)
	same := func(tables ...string) {
		t.Helper()
		caughtUp(t, d, fun, schema)
		for _, q := range tables {
			q = strings.Replace(q, "FROM ", "FROM "+schema+".", 1)
			want(t, fun, rows(t, d, q), q)
		}
	}
	past := []string{"SELECT *, row_start, row_end FROM a FOR SYSTEM_TIME ALL ORDER BY id, row_start", "SELECT * FROM e FOR SYSTEM_TIME ALL ORDER BY id, s", "SELECT *, row_start, row_end FROM n FOR SYSTEM_TIME ALL ORDER BY id, x, row_start",
		"SELECT * FROM a ORDER BY id", "SELECT * FROM e ORDER BY id", "SELECT * FROM n ORDER BY id, x", "SELECT x, COUNT(*) FROM a FOR SYSTEM_TIME ALL WHERE x > 0 GROUP BY x ORDER BY x"}
	for _, q := range []string{
		"SET time_zone = '+00:00'",
		"CREATE TABLE a (id INT PRIMARY KEY, x INT, t TEXT, KEY (x)) WITH SYSTEM VERSIONING",
		"CREATE TABLE e (id INT PRIMARY KEY, x INT, w INT WITHOUT SYSTEM VERSIONING, s TIMESTAMP(6) AS ROW START, e TIMESTAMP(6) AS ROW END, PERIOD FOR SYSTEM_TIME (s, e)) WITH SYSTEM VERSIONING",
		"CREATE TABLE n (id INT, x INT) WITH SYSTEM VERSIONING",
		"INSERT INTO a SELECT seq, seq % 7, REPEAT('t', seq) FROM seq_1_to_100", "INSERT INTO e (id, x, w) VALUES (1, 1, 1), (2, 2, 2)", "INSERT INTO n VALUES (1, 1), (1, 1), (2, 2)",
		"UPDATE a SET x = x + 1 WHERE id <= 60", "UPDATE e SET x = 5 WHERE id = 1", "UPDATE e SET w = 6", "UPDATE n SET x = 3 LIMIT 1", "UPDATE n SET x = 4",
		"REPLACE a VALUES (1, 3, 'r')", "INSERT INTO a VALUES (1, 3, '') ON DUPLICATE KEY UPDATE x = 4", "UPDATE a SET id = 1000 WHERE id = 5",
		"DELETE FROM a WHERE id BETWEEN 50 AND 70", "DELETE FROM e WHERE id = 2", "DELETE FROM n WHERE id = 1",
		"BEGIN", "UPDATE a SET x = 8 WHERE id = 80", "UPDATE a SET x = 9 WHERE id = 80", "DELETE FROM a WHERE id = 80", "INSERT INTO a VALUES (80, 1, 'new')", "COMMIT",
		"SET system_versioning_insert_history = 1", "INSERT INTO e VALUES (5, 5, 5, '2020-01-01', '2021-01-01')", "INSERT INTO a (id, x, row_start, row_end) VALUES (500, 5, '2020-01-01', '2021-01-01')",
	} {
		exec(t, d, q)
	}
	same(past...)
	exec(t, d, "SET system_versioning_alter_history = KEEP")
	exec(t, d, "ALTER TABLE a ADD y INT DEFAULT 3")
	exec(t, d, "UPDATE a SET y = 4 WHERE id < 10")
	exec(t, d, "SET binlog_row_image = MINIMAL")
	exec(t, d, "UPDATE a SET x = 40 WHERE id BETWEEN 10 AND 20")
	exec(t, d, "DELETE FROM a WHERE id = 12")
	exec(t, d, "DELETE HISTORY FROM e")
	same(past...)
	exec(t, d, "SET @t = (SELECT row_end FROM a FOR SYSTEM_TIME ALL WHERE id = 80 AND x = 8)")
	exec(t, d, "DELETE HISTORY FROM a BEFORE SYSTEM_TIME @t")
	exec(t, d, "SET binlog_row_image = FULL")
	exec(t, d, "DELETE HISTORY FROM n")
	exec(t, d, "ALTER TABLE e DROP COLUMN s, DROP COLUMN e, DROP PERIOD FOR SYSTEM_TIME, DROP SYSTEM VERSIONING")
	same(past[0], past[2], past[3], past[5], "SELECT * FROM e ORDER BY id")
	if s := rows(t, fun, "SHOW CREATE TABLE "+schema+".a")[0]; !strings.Contains(s, "WITH SYSTEM VERSIONING") {
		t.Error(s)
	}

	// Periods of an application
	for _, q := range []string{
		"CREATE TABLE p (id INT, x INT, f DATE, t DATE, PERIOD FOR app (f, t), UNIQUE (id, app WITHOUT OVERLAPS))",
		"INSERT INTO p VALUES (1, 1, '2020-01-01', '2021-01-01'), (1, 2, '2021-01-01', '2022-01-01'), (2, 1, '2020-01-01', '2021-01-01')",
		"UPDATE p FOR PORTION OF app FROM '2020-06-01' TO '2021-06-01' SET x = x + 10",
		"DELETE FROM p FOR PORTION OF app FROM '2020-08-01' TO '2020-09-01'", "UPDATE p SET id = 3 WHERE id = 2",
	} {
		exec(t, d, q)
	}
	same("SELECT * FROM p ORDER BY id, f")
}

// TestVersionsAreOwn follows a table that is versioned here only.
func TestVersionsAreOwn(t *testing.T) {
	schema := scratch("fundb_vers_own")
	d, fun := followMariaDB(t, schema)
	exec(t, d, "CREATE TABLE t (id INT PRIMARY KEY, x INT)")
	exec(t, d, "INSERT INTO t VALUES (1, 1), (2, 1)")
	caughtUp(t, d, fun, schema)
	exec(t, fun, "ALTER TABLE "+schema+".t ADD SYSTEM VERSIONING")
	exec(t, d, "UPDATE t SET x = 2")
	exec(t, d, "UPDATE t SET x = 3")
	exec(t, d, "DELETE FROM t WHERE id = 1")
	caughtUp(t, d, fun, schema)
	want(t, fun, []string{"1|1", "1|2", "1|3", "2|1", "2|2", "2|3"}, "SELECT id, x FROM "+schema+".t FOR SYSTEM_TIME ALL ORDER BY id, row_start")
	want(t, fun, []string{"2|3"}, "SELECT id, x FROM "+schema+".t")
	want(t, fun, []string{"0"}, "SELECT COUNT(*) FROM "+schema+".t FOR SYSTEM_TIME ALL WHERE row_start >= row_end")
}

// TestVersionsInMySQL has MySQL follow a server with versioned tables and periods, of which it
// gets the current rows.
func TestVersionsInMySQL(t *testing.T) {
	for _, my := range replicaServers(t) {
		c := newCluster(t, 1)
		fun := c.conns[0]
		exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
		exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
		exec(t, fun, "CREATE DATABASE d")
		s := session(t, fun)
		exec(t, s, "USE d")
		run := func(list ...string) {
			t.Helper()
			for _, q := range list {
				exec(t, s, q)
			}
		}
		define := func(n string) {
			t.Helper()
			run("CREATE TABLE a"+n+" (id INT PRIMARY KEY, x INT, KEY (x)) WITH SYSTEM VERSIONING",
				"CREATE TABLE e"+n+" (id INT PRIMARY KEY, x INT, w INT WITHOUT SYSTEM VERSIONING, s TIMESTAMP(6) AS ROW START, e TIMESTAMP(6) AS ROW END, PERIOD FOR SYSTEM_TIME (s, e)) WITH SYSTEM VERSIONING",
				"CREATE TABLE p"+n+" (id INT, x INT, f DATE, t DATE, PERIOD FOR app (f, t), PRIMARY KEY (id, app WITHOUT OVERLAPS))",
				"INSERT INTO a"+n+" VALUES (1, 1), (2, 2), (3, 3)", "INSERT INTO e"+n+" (id, x) VALUES (1, 1), (2, 2)", "INSERT INTO p"+n+" VALUES (1, 1, '2020-01-01', '2021-01-01'), (1, 2, '2021-01-01', '2022-01-01')",
				"UPDATE a"+n+" SET x = x + 1", "UPDATE e"+n+" SET x = x + 1", "DELETE FROM a"+n+" WHERE id = 3", "UPDATE p"+n+" FOR PORTION OF app FROM '2020-06-01' TO '2021-06-01' SET x = x + 10",
				"CREATE VIEW v"+n+" AS SELECT id, x FROM a"+n)
		}
		define("1")
		exec(t, fun, "SET GLOBAL fundb_binlog=COPY")
		follow(t, my, c.addrs[0], "SOURCE_AUTO_POSITION=1")
		for one(t, fun, "SELECT @@fundb_binlog") != "ON" {
			time.Sleep(50 * time.Millisecond)
		}
		upToDate(t, fun, my)
		define("2")
		run("REPLACE a2 VALUES (1, 7)", "INSERT INTO a2 VALUES (2, 7) ON DUPLICATE KEY UPDATE x = 8", "DELETE HISTORY FROM a2", "SET system_versioning_alter_history = KEEP", "ALTER TABLE a2 ADD y INT",
			"ALTER TABLE a1 DROP SYSTEM VERSIONING", "SET system_versioning_insert_history = 1", "INSERT INTO e1 (id, x, s, e) VALUES (9, 9, '2020-01-01', '2021-01-01')",
			"DELETE FROM p1 FOR PORTION OF app FROM '2020-03-01' TO '2020-04-01'", "ALTER TABLE p1 ADD y INT", "UPDATE p1 SET id = 5 WHERE f > '2021-01-01'",
			"CREATE TABLE late (id INT PRIMARY KEY, x INT)", "INSERT INTO late VALUES (1, 1)", "ALTER TABLE late ADD SYSTEM VERSIONING", "UPDATE late SET x = 2", "ALTER TABLE p2 DROP PRIMARY KEY, DROP PERIOD FOR app")
		upToDate(t, fun, my)
		for _, q := range []string{"SELECT * FROM d.a1 ORDER BY id", "SELECT * FROM d.a2 ORDER BY id", "SELECT id, x, w, s, e LIKE '2106%' FROM d.e1 ORDER BY id", "SELECT id, x, w, s, e LIKE '2106%' FROM d.e2 ORDER BY id",
			"SELECT * FROM d.p1 ORDER BY id, f", "SELECT * FROM d.p2 ORDER BY id, f", "SELECT * FROM d.late", "SELECT * FROM d.v1 ORDER BY id", "SELECT * FROM d.v2 ORDER BY id"} {
			want(t, my, rows(t, fun, q), q)
		}
		want(t, my, []string{"id,f,t|id,t,f"}, "SELECT 'id,f,t', GROUP_CONCAT(column_name ORDER BY seq_in_index) FROM information_schema.statistics WHERE table_schema = 'd' AND table_name = 'p1'")
		want(t, my, []string{"v1", "v2"}, "SELECT table_name FROM information_schema.views WHERE table_schema = 'd' ORDER BY 1")
	}
}

// wellFormed checks the history of a table with the key id: each version has a positive span,
// those of a key do not overlap, and with whole there is no time between them.
func wellFormed(t *testing.T, c querier, table string, whole bool) (versions int) {
	t.Helper()
	id, end := "", ""
	for _, r := range rows(t, c, "SELECT id, row_start, row_end FROM "+table+" FOR SYSTEM_TIME ALL ORDER BY id, row_start, row_end") {
		f := strings.Split(r, "|")
		versions++
		if f[1] >= f[2] {
			t.Errorf("a version of %s from %s to %s", f[0], f[1], f[2])
		}
		if f[0] == id && (f[1] < end || whole && f[1] != end) {
			t.Errorf("versions of %s: one ends at %s, the next begins at %s", f[0], end, f[1])
		}
		id, end = f[0], f[2]
	}
	return versions
}

// TestVersionsOfSeveralServers has servers whose clocks differ by hours change the same rows.
func TestVersionsOfSeveralServers(t *testing.T) {
	cl := newCluster(t, 2)
	fun := cl.conns[0]
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "CREATE TABLE d.t (id INT PRIMARY KEY, n INT, u INT UNIQUE, w INT WITHOUT SYSTEM VERSIONING DEFAULT 0, KEY (n)) WITH SYSTEM VERSIONING")
	exec(t, fun, "INSERT INTO d.t (id, n) VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)")
	var updates atomic.Int64
	work := func(statements func(i int) []string, rounds int) {
		t.Helper()
		var wg sync.WaitGroup
		for w := range 8 {
			c := session(t, cl.conns[w%2])
			exec(t, c, "SET time_zone = '+00:00'")
			// The clocks of the sessions differ: they go on, but from other times.
			exec(t, c, "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED")
			wg.Go(func() {
				for i := range rounds {
					if w%4 != 3 {
						q := fmt.Sprintf("SET timestamp = UNIX_TIMESTAMP(NOW(6)) + %d", []int{-7200, 0, 3600}[w%4])
						if _, err := c.ExecContext(t.Context(), "SET timestamp = DEFAULT"); err != nil {
							t.Error(err)
						}
						if _, err := c.ExecContext(t.Context(), q); err != nil {
							t.Error(err)
						}
					}
					for _, q := range statements(i + w) {
						r, err := c.ExecContext(t.Context(), q)
						if hasCode(err, 1213) || hasCode(err, 1205) || hasCode(err, 1062) {
							c.ExecContext(t.Context(), "ROLLBACK")
							break
						}
						if err != nil {
							t.Errorf("%s: %v", q, err)
							return
						}
						n, _ := r.RowsAffected()
						updates.Add(n)
					}
				}
			})
		}
		wg.Wait()
	}
	work(func(i int) []string {
		return []string{fmt.Sprintf("UPDATE d.t SET n = n + 1 WHERE id = %d", i%5+1), "UPDATE d.t SET w = w + 1 WHERE id = 5"}
	}, 25)
	n := wellFormed(t, fun, "d.t", true)
	sum := value(t, fun, "SELECT SUM(n) + 5 FROM d.t")
	if fmt.Sprint(n) != sum {
		t.Errorf("%d versions, %s expected", n, sum)
	}
	if value(t, fun, "SELECT n = (SELECT COUNT(*) - 1 FROM d.t FOR SYSTEM_TIME ALL WHERE id = 1) FROM d.t WHERE id = 1") != "1" {
		t.Error("versions of row 1 are missing")
	}
	// Rows that come and go, and keys that change
	work(func(i int) []string {
		id := i%5 + 1
		return [][]string{
			{fmt.Sprintf("DELETE FROM d.t WHERE id = %d", id)}, {fmt.Sprintf("INSERT INTO d.t (id, n) VALUES (%d, 0)", id)}, {fmt.Sprintf("REPLACE INTO d.t (id, n) VALUES (%d, 1)", id)},
			{"BEGIN", fmt.Sprintf("UPDATE d.t SET id = id + 5 WHERE id = %d", id), fmt.Sprintf("UPDATE d.t SET id = id - 5, n = n + 1 WHERE id = %d", id+5), "COMMIT"},
			{fmt.Sprintf("INSERT INTO d.t (id, n) VALUES (%d, 7) ON DUPLICATE KEY UPDATE n = n + 1", id)},
		}[(i/5)%5]
	}, 25)
	wellFormed(t, fun, "d.t", false)
	checkAll(t, cl.db, "d")
	// What is there now is there at the end of time, too.
	want(t, fun, rows(t, fun, "SELECT id, n FROM d.t ORDER BY id"), "SELECT id, n FROM d.t FOR SYSTEM_TIME AS OF '2100-01-01' ORDER BY id")
}

// TestPeriodsTogether has sessions insert and change rows whose periods must not overlap.
func TestPeriodsTogether(t *testing.T) {
	cl := newCluster(t, 2)
	fun := cl.conns[0]
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "CREATE TABLE d.p (id INT, s DATE, e DATE, v INT, PERIOD FOR app (s, e), PRIMARY KEY (id, app WITHOUT OVERLAPS))")
	exec(t, fun, "CREATE TABLE d.q (k INT AUTO_INCREMENT PRIMARY KEY, id INT, s DATE, e DATE, v INT, PERIOD FOR app (s, e), UNIQUE (id, app WITHOUT OVERLAPS))")
	var wg sync.WaitGroup
	var done, refused atomic.Int64
	for w := range 8 {
		c := session(t, cl.conns[w%2])
		r := rand.New(rand.NewPCG(1, uint64(w)))
		wg.Go(func() {
			for range 60 {
				a := r.IntN(300)
				b := a + 1 + r.IntN(20)
				day := func(n int) string { return "DATE '2020-01-01' + INTERVAL " + fmt.Sprint(n) + " DAY" }
				table, id := []string{"d.p", "d.q"}[r.IntN(2)], r.IntN(2)
				var q string
				switch r.IntN(5) {
				case 0, 1:
					q = fmt.Sprintf("INSERT INTO %s (id, s, e, v) VALUES (%d, %s, %s, 0)", table, id, day(a), day(b))
				case 2:
					q = fmt.Sprintf("UPDATE %s SET s = s + INTERVAL 3 DAY, e = e + INTERVAL 3 DAY WHERE id = %d ORDER BY s LIMIT 1", table, id)
				case 3:
					q = fmt.Sprintf("UPDATE %s FOR PORTION OF app FROM '2020-03-01' TO '2020-03-15' SET id = 1 - id WHERE id = %d", table, id)
				case 4:
					q = fmt.Sprintf("DELETE FROM %s FOR PORTION OF app FROM %s TO %s WHERE id = %d", table, []string{"'2020-02-01'", "'2020-05-01'"}[a%2], []string{"'2020-02-03'", "'2020-05-03'"}[a%2], id)
				}
				switch _, err := c.ExecContext(t.Context(), q); {
				case err == nil:
					done.Add(1)
				case hasCode(err, 1062):
					refused.Add(1)
				case !hasCode(err, 1213) && !hasCode(err, 1205):
					t.Errorf("%s: %v", q, err)
				}
			}
		})
	}
	wg.Wait()
	t.Log(done.Load(), "statements done,", refused.Load(), "refused")
	if done.Load() < 50 || refused.Load() < 20 {
		t.Error("too few of a kind")
	}
	for _, table := range []string{"d.p", "d.q"} {
		want(t, fun, []string{"0"}, "SELECT COUNT(*) FROM "+table+" WHERE s >= e")
		last := ""
		for _, r := range rows(t, fun, "SELECT id, s, e FROM "+table+" ORDER BY id, s") {
			if l, f := strings.Split(last, "|"), strings.Split(r, "|"); last != "" && l[0] == f[0] && f[1] < l[2] {
				t.Errorf("%s: %s overlaps %s", table, last, r)
			}
			last = r
		}
	}
	checkAll(t, cl.db, "d")
}

// TestVersionsOnline changes the definition of versioned tables while others write.
func TestVersionsOnline(t *testing.T) {
	cl := newCluster(t, 2)
	fun := cl.conns[0]
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "CREATE TABLE d.t (id INT PRIMARY KEY, n INT, b VARCHAR(100), KEY (n))")
	s := session(t, fun)
	exec(t, s, "SET cte_max_recursion_depth = 100000")
	for i := range 4 {
		exec(t, s, fmt.Sprintf("INSERT INTO d.t WITH RECURSIVE x AS (SELECT 1 i UNION ALL SELECT i + 1 FROM x WHERE i < 5000) SELECT i + %d, i %% 100, REPEAT('x', i %% 100) FROM x", i*5000))
	}
	stop := make(chan struct{})
	var wg sync.WaitGroup
	for w := range 4 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(2, uint64(w)))
			for {
				select {
				case <-stop:
					return
				default:
				}
				id := 1 + r.IntN(20000)
				q := []string{"UPDATE d.t SET n = n + 1 WHERE id = %d", "DELETE FROM d.t WHERE id = %d", "INSERT IGNORE INTO d.t (id, n) VALUES (%d, 5)", "UPDATE d.t SET id = id + 20000 WHERE id = %d"}[r.IntN(4)]
				if _, err := cl.conns[w%2].Exec(fmt.Sprintf(q, id)); err != nil && !hasCode(err, 1213) && !hasCode(err, 1205) && !hasCode(err, 1062) {
					t.Errorf("%s: %v", q, err)
					return
				}
			}
		})
	}
	exec(t, s, "SET system_versioning_alter_history = KEEP")
	for _, q := range []string{
		"ALTER TABLE d.t ADD SYSTEM VERSIONING", "ALTER TABLE d.t ADD KEY nb (n, b)", "ALTER TABLE d.t ADD c INT NOT NULL DEFAULT 5, MODIFY n BIGINT", "ALTER TABLE d.t ADD KEY (c), DROP KEY n",
		"DELETE HISTORY FROM d.t BEFORE SYSTEM_TIME NOW(6)", "ALTER TABLE d.t DROP COLUMN b", "ALTER TABLE d.t FORCE",
	} {
		exec(t, s, q)
		time.Sleep(200 * time.Millisecond)
	}
	close(stop)
	wg.Wait()
	want(t, fun, rows(t, fun, "SELECT COUNT(*) FROM d.t"), "SELECT COUNT(*) FROM d.t FOR SYSTEM_TIME AS OF NOW(6) + INTERVAL 1 HOUR")
	if n := wellFormed(t, fun, "d.t", false); fmt.Sprint(n) <= value(t, fun, "SELECT COUNT(*) FROM d.t") {
		t.Errorf("%d versions", n)
	}
	want(t, fun, rows(t, fun, "SELECT n, COUNT(*) FROM d.t FOR SYSTEM_TIME ALL IGNORE INDEX (nb) GROUP BY n ORDER BY n"), "SELECT n, COUNT(*) FROM d.t FOR SYSTEM_TIME ALL FORCE INDEX (nb) GROUP BY n ORDER BY n")
	checkAll(t, cl.db, "d")
	exec(t, s, "ALTER TABLE d.t DROP SYSTEM VERSIONING")
	checkAll(t, cl.db, "d")
	fails(t, s, 4124, "SELECT * FROM d.t FOR SYSTEM_TIME ALL")
	// The history has left nothing behind.
	exec(t, s, "ALTER TABLE d.t ADD SYSTEM VERSIONING")
	want(t, s, rows(t, s, "SELECT COUNT(*) FROM d.t"), "SELECT COUNT(*) FROM d.t FOR SYSTEM_TIME ALL")
}

// TestVersionsInBranches looks at the history in a snapshot, a branch and a restored one.
func TestVersionsInBranches(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.t (id INT PRIMARY KEY, n INT, KEY (n)) WITH SYSTEM VERSIONING")
	exec(t, op, "CREATE TABLE d.p (id INT, s DATE, e DATE, PERIOD FOR app (s, e), PRIMARY KEY (id, app WITHOUT OVERLAPS))")
	exec(t, op, "INSERT INTO d.t VALUES (1, 1), (2, 2)")
	exec(t, op, "INSERT INTO d.p VALUES (1, '2020-01-01', '2021-01-01')")
	exec(t, op, "UPDATE d.t SET n = 10 WHERE id = 1")
	exec(t, op, "CREATE SNAPSHOT s")
	exec(t, op, "UPDATE d.t SET n = 100 WHERE id = 1")
	exec(t, op, "DELETE FROM d.t WHERE id = 2")
	exec(t, op, "DELETE HISTORY FROM d.t BEFORE SYSTEM_TIME (SELECT row_start FROM d.t WHERE id = 1)")
	exec(t, op, "DELETE FROM d.p")
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s PORT %d ADMIN 'ann' IDENTIFIED BY 'one'", port))
	dev := tenant(t, "127.0.0.1", port, "ann:one", "d")
	all := "SELECT id, n FROM d.t FOR SYSTEM_TIME ALL ORDER BY id, n"
	want(t, dev, []string{"1|1", "1|10", "2|2"}, all)
	want(t, dev, []string{"1|1"}, "SELECT id, n FROM t FOR SYSTEM_TIME ALL WHERE n = 1")
	want(t, op, []string{"1|10", "1|100", "2|2"}, all)
	exec(t, dev, "UPDATE t SET n = 11 WHERE id = 1")
	exec(t, dev, "DELETE FROM t WHERE id = 2")
	fails(t, dev, 1062, "INSERT INTO p VALUES (1, '2020-05-01', '2020-06-01')")
	want(t, dev, []string{"1|1", "1|10", "1|11", "2|2"}, all)
	want(t, op, []string{"1|10", "1|100", "2|2"}, all)
	exec(t, dev, "DELETE HISTORY FROM t")
	want(t, dev, []string{"1|11"}, all)
	want(t, op, []string{"1|10", "1|100", "2|2"}, all)
	exec(t, dev, "SET system_versioning_alter_history = KEEP")
	checkAll(t, branchDB(t, system, "dev"), "d")

	// The two get different things with the same id.
	exec(t, op, "CREATE SNAPSHOT s2")
	exec(t, op, "CREATE TABLE d.v (id INT PRIMARY KEY, n INT)")
	exec(t, op, "INSERT INTO d.v VALUES (1, 1), (2, 2)")
	exec(t, op, "CREATE SNAPSHOT s3")
	port = freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH two FROM SNAPSHOT s3 PORT %d ADMIN 'ann' IDENTIFIED BY 'one'", port))
	two := tenant(t, "127.0.0.1", port, "ann:one", "d")
	exec(t, op, "ALTER TABLE d.v ADD KEY (n)")
	exec(t, op, "UPDATE d.v SET n = n + 5")
	exec(t, two, "ALTER TABLE v ADD SYSTEM VERSIONING")
	want(t, two, []string{"2"}, "SELECT COUNT(*) FROM v FOR SYSTEM_TIME ALL")
	exec(t, two, "UPDATE v SET n = n + 1")
	exec(t, op, "ALTER TABLE d.v ADD SYSTEM VERSIONING")
	exec(t, op, "DELETE FROM d.v WHERE id = 1")
	want(t, two, []string{"1|1", "1|2", "2|2", "2|3"}, "SELECT id, n FROM v FOR SYSTEM_TIME ALL ORDER BY id, n")
	want(t, op, []string{"1|6", "2|7"}, "SELECT id, n FROM d.v FOR SYSTEM_TIME ALL ORDER BY id, n")

	// The past rows go with a branch that becomes independent.
	exec(t, two, "DELETE FROM t WHERE id = 1")
	past := rows(t, two, all)
	promote(t, op, "two")
	want(t, two, past, all)
	want(t, two, []string{"1|1", "1|2", "2|2", "2|3"}, "SELECT id, n FROM v FOR SYSTEM_TIME ALL ORDER BY id, n")
	checkAll(t, system, "d")
}

// TestLongHistory writes and removes more past rows than fit into a transaction.
func TestLongHistory(t *testing.T) {
	cl := newCluster(t, 1)
	c := session(t, cl.conns[0])
	exec(t, c, "CREATE DATABASE d")
	exec(t, c, "USE d")
	exec(t, c, "SET cte_max_recursion_depth = 100000")
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, n INT, b VARCHAR(500), KEY (n)) WITH SYSTEM VERSIONING")
	for i := range 4 {
		exec(t, c, fmt.Sprintf("INSERT INTO t WITH RECURSIVE x AS (SELECT 1 i UNION ALL SELECT i + 1 FROM x WHERE i < 4000) SELECT i + %d, i %% 10, REPEAT('x', 400) FROM x", i*4000))
	}
	exec(t, c, "SET GLOBAL fundb_long_transactions = ON")
	exec(t, c, "SET GLOBAL fundb_large_transactions = ON")
	time.Sleep(12 * time.Second) // until there is enough history
	exec(t, c, "UPDATE t SET n = n + 1")
	want(t, c, []string{"32000|16000"}, "SELECT COUNT(*), COUNT(IF(row_end < '2100-01-01', 1, NULL)) FROM t FOR SYSTEM_TIME ALL")
	want(t, c, []string{"3200"}, "SELECT COUNT(*) FROM t FOR SYSTEM_TIME ALL WHERE n = 5")
	exec(t, c, "BEGIN")
	exec(t, c, "DELETE FROM t WHERE id > 2000")
	want(t, c, []string{"32000"}, "SELECT COUNT(*) FROM t FOR SYSTEM_TIME ALL")
	want(t, c, []string{"2000"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"16000"}, "SELECT COUNT(*) FROM t")
	checkAll(t, cl.db, "d")
	exec(t, c, "SET GLOBAL fundb_long_transactions = OFF")
	exec(t, c, "DELETE HISTORY FROM t")
	want(t, c, []string{"16000"}, "SELECT COUNT(*) FROM t FOR SYSTEM_TIME ALL")
	checkAll(t, cl.db, "d")
}
