package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

const (
	largeRows = 25000 // of 1 kB each
	apart     = 1000000
)

// largeServers is longServers for transactions with more than 10 MB of changes.
func largeServers(t *testing.T) (d *store.DB, one, two *sql.DB) {
	t.Helper()
	d, one, two = longServers(t)
	exec(t, one, "SET GLOBAL fundb_large_transactions = ON")
	exec(t, one, "SET GLOBAL cte_max_recursion_depth = 1000000")
	return d, one, two
}

const manyRows = "WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i, i %% 100, 0, CONCAT('u', i), REPEAT(CHAR(97 + i %% 26), 1000) FROM n"

// fill makes a table with more rows than fit into one transaction of FoundationDB, and
// some apart from these.
func fill(t *testing.T, c *sql.DB) {
	t.Helper()
	exec(t, c, "CREATE TABLE a (id INT PRIMARY KEY, k INT NOT NULL, v INT NOT NULL, u VARCHAR(50), pad TEXT, KEY (k), KEY (v), UNIQUE KEY (u))")
	exec(t, c, "SET GLOBAL cte_max_recursion_depth = 1000000")
	s := session(t, c)
	exec(t, s, "SET cte_max_recursion_depth = 1000000")
	affected(t, s, largeRows, "INSERT INTO a "+fmt.Sprintf(manyRows, largeRows-1))
	for i := range 100 {
		exec(t, c, "INSERT INTO a VALUES (?, 0, 100, ?, 'x')", apart+i, fmt.Sprintf("apart%d", i))
	}
}

// settled waits until the changes of all large transactions have been moved.
func settled(t *testing.T, d *store.DB, c querier) {
	t.Helper()
	if d == nil {
		time.Sleep(10 * time.Second)
		return
	}
	begin := time.Now()
	for {
		n, err := d.LargeKeys()
		if err != nil {
			t.Fatal(err)
		}
		if n == 0 {
			return
		}
		if time.Since(begin) > 200*time.Second {
			t.Fatalf("%d keys are left", n)
		}
		time.Sleep(50 * time.Millisecond)
	}
}

// hurried is settled for when a lot goes on at the same time, which makes moving slow
// unless somebody waits for it.
func hurried(t *testing.T, d *store.DB, c querier) {
	t.Helper()
	for range 20 {
		if _, err := c.ExecContext(t.Context(), "CREATE SNAPSHOT hurried"); err == nil {
			exec(t, c, "DROP SNAPSHOT hurried")
			break
		}
	}
	settled(t, d, c)
}

// swap moves amounts between the rows apart until stop is called.
func swap(t *testing.T, list ...*sql.DB) (stop func() int64) {
	var wg sync.WaitGroup
	over, done := make(chan struct{}), &atomic.Int64{}
	for _, c := range list {
		for range 3 {
			wg.Go(func() {
				for {
					select {
					case <-over:
						return
					default:
					}
					tx, err := c.Begin()
					if err != nil {
						continue
					}
					a, b := apart+rand.IntN(100), apart+rand.IntN(100)
					_, err = tx.Exec("UPDATE a SET v = v - 3 WHERE id = ?", a)
					if err == nil {
						_, err = tx.Exec("UPDATE a SET v = v + 3, k = k + 1 WHERE id = ?", b)
					}
					if err == nil {
						err = tx.Commit()
					} else {
						tx.Rollback()
					}
					if err == nil {
						done.Add(1)
					} else if !hasCode(err, 1213) {
						t.Error(err)
						return
					}
				}
			})
		}
	}
	return sync.OnceValue(func() int64 { close(over); wg.Wait(); return done.Load() })
}

// watch reads again and again and fails if it sees a part of a transaction.
func watch(t *testing.T, list ...*sql.DB) (stop func()) {
	queries := []string{
		"SELECT MIN(v) - MAX(v), COUNT(*) FROM a WHERE id < 1000000",
		"SELECT MIN(v) - MAX(v), COUNT(*) FROM a FORCE INDEX (v) WHERE id < 1000000",
		"SELECT MIN(x.v) - MAX(y.v), 25000 FROM a x JOIN a y ON y.id = x.id + 12000 WHERE x.id BETWEEN 3 AND 50",
		"SELECT (SELECT v FROM a WHERE id = 3) - (SELECT v FROM a WHERE id = 24999), 25000",
		"SELECT (SELECT v FROM a WHERE u = 'u17') - (SELECT v FROM a WHERE k = 99 AND id < 1000000 ORDER BY id DESC LIMIT 1), 25000",
		"SELECT SUM(v) - 10000, 25000 FROM a WHERE id >= 1000000",
	}
	var wg sync.WaitGroup
	over := make(chan struct{})
	for _, c := range list {
		for _, q := range queries {
			wg.Go(func() {
				for {
					select {
					case <-over:
						return
					default:
					}
					if got := rowsOf(t, c, q); got != "0|25000|\n" {
						t.Errorf("%s: %s", q, got)
						return
					}
					time.Sleep(10 * time.Millisecond)
				}
			})
		}
	}
	return sync.OnceFunc(func() { close(over); wg.Wait() })
}

func TestHugeStatements(t *testing.T) {
	inside(t)
	t.Parallel()
	d, one, two := largeServers(t)
	fill(t, one)
	want(t, two, []string{"25100|0"}, "SELECT COUNT(*), MIN(v) FROM a")
	stop, end := swap(t, one, two), watch(t, one, two)
	defer end()
	defer stop()
	begin := time.Now()
	for i := range 4 {
		c := one
		if i%2 == 1 {
			c = two
		}
		at := time.Now()
		affected(t, c, largeRows, "UPDATE a SET v = v + 1, k = k + 1 WHERE id < 1000000")
		t.Logf("a large UPDATE took %s", time.Since(at))
		want(t, c, []string{fmt.Sprintf("%d|%d", i+1, i+1)}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
	}
	t.Logf("%d small transactions in %s", stop(), time.Since(begin))
	end()
	want(t, one, []string{"25100"}, "SELECT COUNT(*) FROM a")
	settled(t, d, one)
	check(t, d, "test")

	// All kinds of statements, one after the other without a break.
	exec(t, one, "CREATE TABLE b LIKE a")
	affected(t, two, largeRows, "INSERT INTO b SELECT * FROM a WHERE id < 1000000")
	affected(t, one, 2*largeRows, "REPLACE INTO b SELECT id, k + 1, v, CONCAT('r', id), pad FROM a WHERE id < 1000000")
	want(t, two, []string{"25000|25000"}, "SELECT COUNT(*), SUM(u LIKE 'r%') FROM b")
	fails(t, two, 1062, "UPDATE b SET u = 'same'")
	affected(t, two, largeRows/2, "UPDATE b SET id = id + 25001 WHERE id % 2 = 0")
	want(t, one, []string{"25000|12500"}, "SELECT COUNT(*), SUM(id > 25000) FROM b")
	affected(t, one, largeRows, "DELETE FROM b")
	want(t, two, []string{"0"}, "SELECT COUNT(*) FROM b")
	want(t, two, []string{"0"}, "SELECT COUNT(*) FROM b FORCE INDEX (k) WHERE k >= 0")
	exec(t, one, "DROP TABLE b") // waits
	settled(t, d, one)
	check(t, d, "test")
	if n, err := d.Orphans(); n != 0 || err != nil {
		t.Errorf("%d orphans, %v", n, err)
	}
}

func TestHugeTransactions(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	fill(t, one)
	s, o := session(t, one), session(t, two)
	big := "UPDATE a SET v = v + 1, pad = REPEAT('z', 900) WHERE id < 1000000"

	exec(t, s, "BEGIN")
	exec(t, s, big)
	want(t, s, []string{"1|1"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
	want(t, o, []string{"0|0"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
	exec(t, s, "ROLLBACK")
	want(t, s, []string{"0|0"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")

	// Savepoints, and a snapshot from before the commit.
	exec(t, o, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	exec(t, s, "BEGIN")
	exec(t, s, big)
	exec(t, s, "SAVEPOINT x")
	exec(t, s, "DELETE FROM a WHERE id < 1000000")
	want(t, s, []string{"100"}, "SELECT COUNT(*) FROM a")
	exec(t, s, "ROLLBACK TO SAVEPOINT x")
	exec(t, s, "INSERT INTO a VALUES (-1, 1, 1, 'minus', '')")
	exec(t, s, "COMMIT")
	want(t, s, []string{"25001|1|1"}, "SELECT COUNT(*), MIN(v), MAX(v) FROM a WHERE id < 1000000")
	for range 5 {
		want(t, o, []string{"25000|0|0"}, "SELECT COUNT(*), MIN(v), MAX(v) FROM a WHERE id < 1000000")
		want(t, o, []string{"25000|0|0"}, "SELECT COUNT(*), MIN(v), MAX(v) FROM a FORCE INDEX (v) WHERE id < 1000000 AND v < 50")
		want(t, o, []string{"0"}, "SELECT v FROM a WHERE id = 77")
		time.Sleep(2 * time.Second)
	}
	exec(t, o, "ROLLBACK")
	want(t, o, []string{"1"}, "SELECT v FROM a WHERE id = 77")

	// Of two that change the same rows, only one can commit.
	settled(t, d, one)
	exec(t, s, "BEGIN")
	exec(t, s, big)
	exec(t, two, "UPDATE a SET v = 50 WHERE id = 20000")
	_, err := s.ExecContext(context.Background(), "COMMIT")
	wantCode(t, err, 1213, "after a change of a row by somebody else")
	want(t, o, []string{"25001|101|50"}, "SELECT COUNT(*), SUM(v) - 24949, MAX(v) FROM a WHERE id < 1000000")

	// A row that was only read, long ago.
	exec(t, s, "BEGIN")
	exec(t, s, "SELECT * FROM a WHERE id = 1000005 FOR UPDATE")
	exec(t, s, big)
	time.Sleep(tooLate)
	exec(t, two, "UPDATE a SET k = 5 WHERE id = 1000005")
	_, err = s.ExecContext(context.Background(), "COMMIT")
	wantCode(t, err, 1213, "after a change of a row that was read")

	// Somebody else has changed other rows.
	exec(t, s, "BEGIN")
	exec(t, s, big)
	exec(t, two, "UPDATE a SET k = 6 WHERE id = 1000005")
	exec(t, s, "COMMIT")
	want(t, o, []string{"6"}, "SELECT k FROM a WHERE id = 1000005")
	want(t, o, []string{"2|51"}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")

	// Writes before the changes have been moved.
	for i := range 200 {
		exec(t, two, "UPDATE a SET v = v + 1000 WHERE id = ?", i*100)
		if i%3 == 0 {
			exec(t, one, "DELETE FROM a WHERE id = ?", i*100+1)
			exec(t, one, "INSERT INTO a VALUES (?, 1, 7, ?, 'new')", i*100+1, fmt.Sprintf("new%d", i))
		}
	}
	settled(t, d, one)
	want(t, o, []string{"200|67"}, "SELECT SUM(v >= 1000), SUM(pad = 'new') FROM a WHERE id < 1000000")
	check(t, d, "test")
}

func TestHugeLimits(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	fill(t, one)
	big := "UPDATE a SET v = v + 1 WHERE id < 1000000"
	exec(t, one, "CREATE TABLE f (id INT PRIMARY KEY, pad TEXT, FULLTEXT KEY (pad))")
	affected(t, one, largeRows+100, "INSERT INTO f SELECT id, pad FROM a")
	want(t, one, []string{"100"}, "SELECT COUNT(*) FROM f WHERE id >= 1000000")
	s := session(t, one)
	exec(t, s, "CREATE TEMPORARY TABLE tmp (id INT PRIMARY KEY, pad TEXT)")
	fails(t, s, 1197, "INSERT INTO tmp SELECT id, pad FROM a")
	exec(t, s, "BEGIN")
	exec(t, s, "INSERT INTO tmp SELECT id, pad FROM a WHERE id < 1000")
	exec(t, s, big)
	exec(t, s, "COMMIT")
	want(t, s, []string{"1000|1"}, "SELECT COUNT(*), (SELECT MAX(v) FROM a WHERE id < 1000000) FROM tmp")

	settled(t, d, one)
	exec(t, one, "SET GLOBAL fundb_large_transactions_max_size = 11000000")
	fails(t, two, 1197, big)
	exec(t, one, "SET GLOBAL fundb_large_transactions_max_size = 1000000000")
	exec(t, one, "SET GLOBAL fundb_large_transactions = OFF")
	fails(t, two, 1197, big)
	exec(t, one, "SET GLOBAL fundb_large_transactions = ON")
	exec(t, one, "SET GLOBAL fundb_long_transactions = OFF")
	want(t, one, []string{"0"}, "SELECT @@fundb_large_transactions")
	fails(t, one, 1210, "SET GLOBAL fundb_large_transactions = ON")
	exec(t, one, "SET GLOBAL fundb_long_transactions = ON")
	exec(t, one, "SET GLOBAL fundb_large_transactions = ON")
	time.Sleep(2 * tooLate)

	// What needs all changes where they belong waits.
	exec(t, one, big)
	exec(t, one, "CREATE SNAPSHOT s")
	exec(t, one, big)
	exec(t, one, "CREATE BRANCH IF NOT EXISTS b FROM SNAPSHOT s")
	exec(t, one, "ALTER TABLE a ADD COLUMN extra INT DEFAULT 5")
	want(t, one, []string{"3|3|5"}, "SELECT MIN(v), MAX(v), MIN(extra) FROM a WHERE id < 1000000")
	exec(t, one, big)
	exec(t, one, "ALTER TABLE a ADD KEY both_of (k, v), ALGORITHM=INPLACE")
	exec(t, one, big)
	want(t, two, []string{"25000"}, "SELECT COUNT(*) FROM a FORCE INDEX (both_of) WHERE k >= 0 AND v = 5")
	exec(t, one, "TRUNCATE TABLE a")
	want(t, two, []string{"0"}, "SELECT COUNT(*) FROM a")
	settled(t, d, one)
	check(t, d, "test")
}

// TestHugeForeignKeys has a statement whose changes reach another table.
func TestHugeForeignKeys(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	exec(t, one, "CREATE TABLE p (id INT PRIMARY KEY, v INT)")
	exec(t, one, "CREATE TABLE a (id INT PRIMARY KEY, k INT, v INT, u VARCHAR(20), pad TEXT, FOREIGN KEY (k) REFERENCES p (id) ON DELETE CASCADE ON UPDATE CASCADE)")
	exec(t, one, "CREATE TABLE log (n INT PRIMARY KEY AUTO_INCREMENT, id INT)")
	exec(t, one, "CREATE TRIGGER tr AFTER INSERT ON a FOR EACH ROW INSERT INTO log (id) VALUES (NEW.id)")
	for i := range 100 {
		exec(t, one, "INSERT INTO p VALUES (?, 0)", i)
	}
	const n = 12000
	s := session(t, two)
	exec(t, s, "SET cte_max_recursion_depth = 1000000")
	affected(t, s, n, "INSERT INTO a "+fmt.Sprintf(manyRows, n-1))
	want(t, one, []string{"12000|12000"}, "SELECT COUNT(*), (SELECT COUNT(*) FROM log) FROM a")
	exec(t, one, "UPDATE p SET id = id + 100")
	want(t, two, []string{"12000|100|199"}, "SELECT COUNT(*), MIN(k), MAX(k) FROM a")
	fails(t, two, 1452, "UPDATE a SET k = 7")
	exec(t, two, "DELETE FROM p")
	want(t, one, []string{"0"}, "SELECT COUNT(*) FROM a")
	settled(t, d, one)
	check(t, d, "test")
}

// TestHugeCrash ends a server at different points of a large transaction.
func TestHugeCrash(t *testing.T) {
	inside(t)
	for _, stage := range []string{"staged", "marked", "open", "moving"} {
		t.Run(stage, func(t *testing.T) {
			t.Parallel()
			d, one, two := largeServers(t)
			fill(t, one)
			settled(t, d, one)
			exec(t, one, "SET GLOBAL fundb_binlog = ON")
			stop, end := swap(t, two), watch(t, one, two)
			defer end()
			defer stop()
			steps, crashed := 0, &atomic.Bool{}
			var mu sync.Mutex
			d.StopLarge(func(at string) bool {
				mu.Lock()
				defer mu.Unlock()
				if at == stage && !crashed.Load() {
					if steps++; stage != "moving" || steps > 5 {
						crashed.Store(true)
						return true
					}
				}
				return false
			})
			_, err := one.Exec("UPDATE a SET v = v + 1 WHERE id < 1000000")
			committed := stage == "open" || stage == "moving"
			if (err == nil) != committed {
				t.Errorf("%s: %v", stage, err)
			}
			value := "0|0"
			if committed {
				value = "1|1"
			}
			want(t, two, []string{value}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
			time.Sleep(20 * time.Second) // until another server has noticed
			want(t, two, []string{value}, "SELECT MIN(v), MAX(v) FROM a WHERE id < 1000000")
			for try := 0; ; try++ { // a busy machine needs longer
				n, err := d.LogBodies()
				if err == nil && (n > 0) == committed {
					break
				} else if try > 60 {
					t.Error("parts in the binary log:", n, err)
					break
				}
				time.Sleep(time.Second)
			}
			affected(t, two, largeRows, "UPDATE a SET v = v + 1 WHERE id < 1000000")
			end()
			if n := stop(); n == 0 || !crashed.Load() {
				t.Errorf("%d small transactions, crashed: %v", n, crashed.Load())
			}
			settled(t, d, two)
			check(t, d, "test")
		})
	}
}

// TestHugeBinlog has replicas follow large transactions: another FunDB, and a MySQL server
// if there is one.
func TestHugeBinlog(t *testing.T) {
	inside(t)
	from, to := newCluster(t, 2), newCluster(t, 1)
	a, two, b := from.conns[0], from.conns[1], to.conns[0]
	for _, c := range []*sql.DB{a, b} {
		exec(t, c, "SET GLOBAL fundb_long_transactions = ON")
		exec(t, c, "SET GLOBAL fundb_large_transactions = ON")
		exec(t, c, "SET GLOBAL fundb_binlog = COPY")
		for one(t, c, "SELECT @@fundb_binlog") != "ON" {
			time.Sleep(50 * time.Millisecond)
		}
	}
	exec(t, a, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, a, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	exec(t, a, "CREATE DATABASE d")
	host, port, _ := net.SplitHostPort(from.addrs[0])
	exec(t, b, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	exec(t, b, "START REPLICA")
	var my *sql.DB
	if os.Getenv("REPLICA_DSN") != "" {
		my = replicaServers(t)[0]
		follow(t, my, from.addrs[1], "SOURCE_AUTO_POSITION=1")
	}
	time.Sleep(2 * tooLate)

	s, err := a.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	exec(t, s, "USE d")
	exec(t, s, "SET cte_max_recursion_depth = 1000000")
	exec(t, s, "CREATE TABLE a (id INT PRIMARY KEY, k INT NOT NULL, v INT NOT NULL, u VARCHAR(50), pad TEXT, KEY (k), KEY (v), UNIQUE KEY (u))")
	exec(t, s, "CREATE TABLE small (id INT PRIMARY KEY, v INT)")
	exec(t, s, "INSERT INTO small VALUES (1, 0)")
	stop := make(chan struct{})
	var wg sync.WaitGroup
	number := func() (n int) {
		t.Helper()
		_, last, _ := strings.Cut(one(t, a, "SELECT @@gtid_executed"), ":")
		fmt.Sscanf(last, "1-%d", &n)
		return n
	}
	began := number()
	for w := range 3 {
		wg.Go(func() {
			for i := 0; ; i++ {
				select {
				case <-stop:
					return
				case <-time.After(10 * time.Millisecond):
				}
				if _, err := two.Exec("INSERT INTO d.small VALUES (?, ?)", (i+1)*10+w, i); err != nil {
					t.Error(err)
				}
			}
		})
	}
	count := func() (n int) {
		t.Helper()
		fmt.Sscan(one(t, a, "SELECT COUNT(*) FROM d.small"), &n)
		return n
	}
	affected(t, s, largeRows, "INSERT INTO a "+fmt.Sprintf(manyRows, largeRows-1))
	for i := range 20 {
		exec(t, two, "UPDATE d.a SET v = v + 1000 WHERE id = ?", i*1000)
	}
	exec(t, s, "BEGIN")
	affected(t, s, largeRows, "UPDATE a SET v = v + 1, u = CONCAT(u, '-x')")
	exec(t, s, "SAVEPOINT x")
	exec(t, s, "DELETE FROM a WHERE id > 100")
	exec(t, s, "ROLLBACK TO x")
	exec(t, s, "UPDATE small SET v = 5 WHERE id = 1")
	exec(t, s, "DELETE FROM a WHERE id < 10")
	exec(t, s, "COMMIT")
	exec(t, two, "SET GLOBAL binlog_row_image = MINIMAL")
	exec(t, s, "UPDATE a SET id = id + 100000, pad = REPEAT('n', 600)")
	exec(t, two, "SET GLOBAL binlog_row_image = FULL")
	close(stop)
	wg.Wait()
	same := func() {
		t.Helper()
		begin, set := time.Now(), one(t, a, "SELECT @@gtid_executed")
		for one(t, b, "SELECT GTID_SUBSET('"+set+"', @@gtid_executed)") != "1" {
			if e := statusOf(t, b, "Last_SQL_Error") + statusOf(t, b, "Last_IO_Error"); e != "" || time.Since(begin) > 2*time.Minute {
				t.Fatal("not replicated: ", e, set, one(t, b, "SELECT @@gtid_executed"))
			}
		}
		t.Log("FunDB has it after", time.Since(begin))
		sameTables(t, a, b, "d")
		if my != nil {
			upToDate(t, a, my)
			t.Log("MySQL has it after", time.Since(begin))
			sameTables(t, a, my, "d")
		}
	}
	if n, small := number()-began, count()-1; n != 23+small { // 20 updates and three large ones
		t.Errorf("%d transactions, %d of them small", n, small)
	}
	same()
	want(t, b, []string{"24990|24971|100010"}, "SELECT COUNT(*), SUM(v = 1), MIN(id) FROM d.a")

	// The log grows beyond its first file, which is then removed.
	for range 5 {
		exec(t, s, "UPDATE a SET v = v + 1, pad = REPEAT('n', 1000)")
	}
	files := rows(t, a, "SHOW BINARY LOGS")
	if len(files) < 2 {
		t.Fatal(files)
	}
	same()
	before, err := from.db.LogBodies()
	if err != nil {
		t.Fatal(err)
	}
	last, _, _ := strings.Cut(files[len(files)-1], "|")
	exec(t, a, "PURGE BINARY LOGS TO '"+last+"'")
	after, err := from.db.LogBodies()
	if t.Logf("%d parts before, %d after", before, after); err != nil || after > before/2 {
		t.Error(err)
	}
	exec(t, s, "UPDATE a SET v = v + 1, pad = REPEAT('o', 1000)")
	same()
	exec(t, b, "STOP REPLICA")
	if my != nil {
		exec(t, my, "STOP REPLICA")
	}
}

// TestHugeSearch has large transactions on a table with FULLTEXT and VECTOR indexes, while
// others change it so that clusters come and go.
func TestHugeSearch(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	const n = 6000
	exec(t, one, "CREATE TABLE base (id INT PRIMARY KEY, c INT NOT NULL, v VECTOR(24) NOT NULL)")
	r := rand.New(rand.NewPCG(4, 4))
	for from := 0; from < n; from += 500 {
		var b strings.Builder
		for id := from; id < from+500; id++ {
			fmt.Fprintf(&b, ",(%d,%d,x'%x')", id, id%10, somewhere(r))
		}
		exec(t, one, "INSERT INTO base VALUES "+b.String()[1:])
	}
	exec(t, one, "CREATE TABLE t (id INT PRIMARY KEY, c INT NOT NULL, v VECTOR(24) NOT NULL, words TEXT, p POINT NOT NULL SRID 0, SPATIAL KEY places (p), FULLTEXT KEY (words), VECTOR KEY far (v), VECTOR KEY turned (v) DISTANCE=cosine)")
	exec(t, one, "INSERT INTO t SELECT id + 1000000, c, v, 'other words', POINT(id % 90, id % 70) FROM base WHERE id < 300")
	fill := func(at int) string {
		return fmt.Sprintf("INSERT INTO t SELECT id + %d, c, v, CONCAT('number', id %% 50, ' tens', id %% 10, REPEAT(CONCAT(' filler', id %% 7), 100)), POINT(id %% 90, id %% 70) FROM base", at)
	}
	stop := make(chan struct{})
	var wg sync.WaitGroup
	for w := range 4 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 6))
			for i := 0; ; i++ {
				select {
				case <-stop:
					return
				default:
				}
				id := 2000000 + w*100000 + i
				_, err := []*sql.DB{one, two}[w%2].Exec(fmt.Sprintf("INSERT INTO t VALUES (%d, 1, x'%x', 'small one', POINT(%d, 5)), (%d, 2, x'%x', 'small two', POINT(5, 5))", id, somewhere(r), i%90, id+50000, somewhere(r)))
				if err == nil && i%3 == 0 {
					_, err = two.Exec(fmt.Sprintf("DELETE FROM t WHERE id = %d", id))
				}
				if err != nil && !hasCode(err, 1213) {
					t.Error(err)
				}
			}
		})
	}
	right := func(c querier, when string) {
		t.Helper()
		exec(t, c, "SET fundb_vector_recall = 1")
		for i := range 4 {
			q := nearestTo(somewhere(r), "", []string{"euclidean", "cosine"}[i%2], 12)
			if got, exact := rows(t, c, q), rows(t, c, strings.Replace(q, "FROM t", "FROM t IGNORE INDEX (far, turned)", 1)); !slices.Equal(got, exact) {
				t.Errorf("%s: %v, exactly %v", when, got, exact)
			}
		}
		for _, w := range []string{"number7", "tens3", "filler5"} {
			got, exact := single(t, c, "SELECT COUNT(*) FROM t WHERE MATCH (words) AGAINST ('"+w+"')"), single(t, c, "SELECT COUNT(*) FROM t WHERE CONCAT(' ', words, ' ') LIKE '% "+w+" %'")
			if got != exact || got == "0" {
				t.Errorf("%s: %s of %s rows with %s", when, got, exact, w)
			}
		}
		for range 3 {
			x, y := r.IntN(90), r.IntN(70)
			q := fmt.Sprintf("SELECT COUNT(*), SUM(id) FROM t FORCE INDEX (places) WHERE MBRContains(ST_MakeEnvelope(POINT(%d, %d), POINT(%d, %d)), p)", x, y, x+r.IntN(20), y+r.IntN(20))
			if got, exact := rows(t, c, q), rows(t, c, strings.Replace(q, "FORCE", "IGNORE", 1)); !slices.Equal(got, exact) {
				t.Errorf("%s: %s: %v, exactly %v", when, q, got, exact)
			}
		}
	}
	reader := func() (c *sql.Conn, end func()) {
		c = session(t, two)
		exec(t, c, "BEGIN")
		return c, func() { exec(t, c, "COMMIT") }
	}
	s := session(t, one)
	affected(t, s, n, fill(0))
	c, end := reader()
	right(c, "after an insert")
	end()
	exec(t, s, "BEGIN")
	exec(t, s, fill(10000))
	exec(t, s, "SAVEPOINT a")
	exec(t, s, "DELETE FROM t WHERE id < 1000")
	exec(t, s, "UPDATE t SET words = CONCAT(words, ' tens3'), p = POINT(1, 1) WHERE id < 15000")
	exec(t, s, "ROLLBACK TO a")
	exec(t, s, "UPDATE t x JOIN base b ON b.id = 5999 - x.id SET x.v = b.v, x.p = POINT(b.id % 80, 9) WHERE x.id < 6000")
	exec(t, s, "DELETE FROM t WHERE id BETWEEN 10000 AND 10100")
	right(s, "its own")
	exec(t, s, "COMMIT")
	c, end = reader()
	right(c, "after the second")
	end()
	close(stop)
	wg.Wait()
	hurried(t, d, one)
	c, end = reader()
	right(c, "at the end")
	end()
	affected(t, s, 5000, "DELETE FROM t WHERE id < 5000")
	c, end = reader()
	right(c, "after a delete")
	end()
	exec(t, s, "DELETE FROM t WHERE id >= 2000000 OR id BETWEEN 6000 AND 14000") // the check has 5 seconds
	hurried(t, d, one)
	check(t, d, "test")
}

func TestHugeStatus(t *testing.T) {
	t.Parallel()
	_, one, _ := largeServers(t)
	fill(t, one)
	names := strings.Join(rows(t, one, "SHOW GLOBAL STATUS LIKE 'Fundb_large%'"), "\n")
	for _, n := range []string{"Fundb_large_commits", "Fundb_large_failed", "Fundb_large_bytes", "Fundb_large_moving", "Fundb_large_moving_bytes"} {
		if !strings.Contains(names, n) {
			t.Errorf("no %s in %s", n, names)
		}
	}
}

// TestHugeLoad has LOAD DATA as one transaction, as in MySQL, and two that go on at the
// same time in different tables.
func TestHugeLoad(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	const lines = 60000
	pad := strings.Repeat("p", 300)
	text := func(last string) string {
		var b strings.Builder
		for i := range lines {
			fmt.Fprintf(&b, "%d\t%d\t%s\n", i, i%7, pad)
		}
		return b.String() + last
	}
	var wg sync.WaitGroup
	for i, c := range []*sql.DB{one, two} {
		exec(t, c, fmt.Sprintf("CREATE TABLE l%d (id INT PRIMARY KEY, k INT, pad VARCHAR(300), KEY (k))", i))
		wg.Go(func() {
			if i == 1 {
				s := session(t, c)
				exec(t, s, "SET cte_max_recursion_depth = 1000000")
				affected(t, s, lines, fmt.Sprintf("INSERT INTO l1 WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i, i %% 7, REPEAT('p', 300) FROM n", lines-1))
				return
			}
			loadFile(t, "twice", text("5\t5\tagain\n"))
			fails(t, c, 1062, "LOAD DATA INFILE 'twice' INTO TABLE l0")
			want(t, c, []string{"0"}, "SELECT COUNT(*) FROM l0")
			loadFile(t, "once", text(""))
			affected(t, c, lines, "LOAD DATA INFILE 'once' INTO TABLE l0")
		})
	}
	wg.Wait()
	want(t, two, []string{"60000|60000|0"}, "SELECT COUNT(*), SUM(x.pad = y.pad), SUM(x.k <> y.k) FROM l0 x JOIN l1 y USING (id)")
	want(t, one, []string{"8571"}, "SELECT COUNT(*) FROM l0 WHERE k = 6")
	settled(t, d, one)
	check(t, d, "test")
}

func single(t *testing.T, c querier, q string) string {
	t.Helper()
	return strings.Join(rows(t, c, q), "\n")
}
