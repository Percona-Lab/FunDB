package test

import (
	"bytes"
	"database/sql"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"os"
	osexec "os/exec"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// busy runs work at each of servers until stop is called, which returns how often it was
// done. Conflicts are no errors: work has to do the same again.
func busy(t *testing.T, servers []*sql.DB, sessions int, work func(c *sql.DB, w int, r *rand.Rand) error) (stop func() (done int64, longest time.Duration)) {
	var wg sync.WaitGroup
	over, done, longest := make(chan struct{}), &atomic.Int64{}, &atomic.Int64{}
	for w := range sessions {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 7))
			for {
				select {
				case <-over:
					return
				default:
				}
				begin := time.Now()
				if err := work(servers[w%len(servers)], w, r); err != nil {
					t.Error(err)
					return
				}
				done.Add(1)
				for d := int64(time.Since(begin)); ; {
					if was := longest.Load(); d <= was || longest.CompareAndSwap(was, d) {
						break
					}
				}
			}
		})
	}
	return func() (int64, time.Duration) {
		close(over)
		wg.Wait()
		return done.Load(), time.Duration(longest.Load())
	}
}

// retried repeats a statement after conflicts.
func retried(c *sql.DB, q string) (n int64, err error) {
	for {
		res, err := c.Exec(q)
		if err == nil {
			return res.RowsAffected()
		}
		if !hasCode(err, 1213) {
			return 0, fmt.Errorf("%s: %w", q, err)
		}
	}
}

// TestPartitionsOnline divides a table in many ways while clients of two servers write to
// it. In the end it has the rows that these have been told.
func TestPartitionsOnline(t *testing.T) {
	servers := both(t)
	const count, writers = 20000, 8
	exec(t, servers[0], "CREATE TABLE b (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000), KEY u (u), KEY n (n))")
	fillBig(t, servers[0], "b", count)
	models := make([]map[int]int, writers) // the n of each id
	next := make([]int, writers)
	for w := range writers {
		models[w], next[w] = map[int]int{}, count+w
		for id := w; id < count; id += writers {
			models[w][id] = id % 100
		}
	}
	stop := busy(t, servers[:], writers, func(c *sql.DB, w int, r *rand.Rand) error {
		m := models[w]
		var id int
		for id = range m {
			break
		}
		var q string
		var do func()
		switch r.IntN(5) {
		case 0, 1:
			q, do = fmt.Sprintf("UPDATE b SET n = n + 1 WHERE id = %d", id), func() { m[id]++ }
		case 2:
			q, do = fmt.Sprintf("DELETE FROM b WHERE id = %d", id), func() { delete(m, id) }
		case 3:
			q, do = fmt.Sprintf("INSERT INTO b (id, u, n, pad) VALUES (%d, 1, 5, 'new')", next[w]), func() { m[next[w]] = 5; next[w] += writers }
		case 4: // to another partition
			q, do = fmt.Sprintf("UPDATE b SET id = %d WHERE id = %d", next[w], id), func() { m[next[w]] = m[id]; delete(m, id); next[w] += writers }
		}
		n, err := retried(c, q)
		if err == nil && n != 1 {
			err = fmt.Errorf("%s: %d rows", q, n)
		}
		do()
		return err
	})
	for i, q := range []string{
		"ALTER TABLE b PARTITION BY RANGE (id) (PARTITION p0 VALUES LESS THAN (5000), PARTITION p1 VALUES LESS THAN (10000), PARTITION pm VALUES LESS THAN MAXVALUE)",
		"ALTER TABLE b REORGANIZE PARTITION pm INTO (PARTITION p2 VALUES LESS THAN (15000), PARTITION p3 VALUES LESS THAN (20000), PARTITION pm VALUES LESS THAN MAXVALUE)",
		"ALTER TABLE b REORGANIZE PARTITION p0, p1 INTO (PARTITION p01 VALUES LESS THAN (10000))",
		"ALTER TABLE b REBUILD PARTITION p01, pm",
		"ALTER TABLE b ADD KEY pn (pad(10), n)",
		"ALTER TABLE b ADD COLUMN g INT AS (n * 2) STORED",
		"ALTER TABLE b PARTITION BY HASH (id) PARTITIONS 4",
		"ALTER TABLE b ADD PARTITION PARTITIONS 3",
		"ALTER TABLE b COALESCE PARTITION 5",
		"ALTER TABLE b PARTITION BY RANGE (id) SUBPARTITION BY KEY (id) SUBPARTITIONS 2 (PARTITION p0 VALUES LESS THAN (9000), PARTITION pm VALUES LESS THAN MAXVALUE)",
		"ALTER TABLE b MODIFY n BIGINT",
		"ALTER TABLE b REMOVE PARTITIONING",
		"ALTER TABLE b DROP COLUMN g PARTITION BY KEY () PARTITIONS 5",
	} {
		begin := time.Now()
		exec(t, servers[i%2], q)
		t.Logf("%s: %v", q, time.Since(begin).Round(time.Millisecond))
		if _, bad, err := checkTable(db, t.Name(), "b"); err != nil || len(bad) > 0 {
			t.Fatalf("%s: %v %v", q, err, bad[:min(len(bad), 5)])
		}
	}
	done, longest := stop()
	t.Logf("%d writes, the slowest took %v", done, longest)
	want := map[int]int{}
	for _, m := range models {
		for id, n := range m {
			want[id] = n
		}
	}
	for _, c := range servers {
		q, err := c.Query("SELECT id, n FROM b")
		if err != nil {
			t.Fatal(err)
		}
		got := 0
		for q.Next() {
			var id, n int
			if err := q.Scan(&id, &n); err != nil {
				t.Fatal(err)
			}
			if w, there := want[id]; !there || w != n {
				t.Errorf("row %d has %d, want %d (%v)", id, n, w, there)
			}
			got++
		}
		if q.Close(); q.Err() != nil || got != len(want) {
			t.Errorf("%d rows, want %d (%v)", got, len(want), q.Err())
		}
	}
	noOrphans(t)
}

// TestExchangeUnderLoad exchanges a partition again and again while clients of two servers
// add rows to both tables. None is lost, and none is where it does not belong.
func TestExchangeUnderLoad(t *testing.T) {
	servers := both(t)
	c := servers[0]
	const columns = "(id INT, k INT, v INT, PRIMARY KEY (id, k), KEY (v), CONSTRAINT %s CHECK (v < 1000000))"
	exec(t, c, "CREATE TABLE p "+fmt.Sprintf(columns, "c1")+" PARTITION BY LIST (k) (PARTITION p0 VALUES IN (0), PARTITION p1 VALUES IN (1), PARTITION p2 VALUES IN (2))")
	exec(t, c, "CREATE TABLE x "+fmt.Sprintf(columns, "c2"))
	for i := range 3000 {
		if i%1000 == 0 {
			exec(t, c, fmt.Sprintf("INSERT INTO p WITH RECURSIVE n AS (SELECT %d i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT -1 - i, i %% 3, i FROM n", i, i+999))
		}
	}
	const writers = 6
	next := make([]int, writers)
	var refused atomic.Int64
	stop := busy(t, servers[:], writers, func(c *sql.DB, w int, r *rand.Rand) error {
		id := next[w]*writers + w
		q := fmt.Sprintf("INSERT INTO p VALUES (%d, %d, %d)", id, r.IntN(3), id)
		switch r.IntN(4) {
		case 0:
			q = fmt.Sprintf("INSERT INTO x VALUES (%d, 1, %d)", id, id)
		case 1:
			q = fmt.Sprintf("INSERT INTO p PARTITION (p1) VALUES (%d, 1, %d)", id, id)
		case 2: // may not go along with an EXCHANGE at the same time
			if w != 0 {
				break
			}
			if _, err := retried(c, "INSERT INTO x VALUES (1000000, 2, 1)"); err != nil {
				return err
			}
			time.Sleep(time.Millisecond)
			// Now it is in x still, or else in a partition that it does not belong to.
			if n, err := retried(c, "DELETE FROM x WHERE id = 1000000"); err != nil || n != 1 {
				return fmt.Errorf("%d rows (%v)", n, err)
			}
			return nil
		}
		_, err := retried(c, q)
		next[w]++
		return err
	})
	exchanged := 0
	for begin := time.Now(); time.Since(begin) < 8*time.Second; {
		switch _, err := servers[exchanged%2].Exec("ALTER TABLE p EXCHANGE PARTITION p1 WITH TABLE x"); {
		case err == nil:
			exchanged++
		case hasCode(err, 1737):
			refused.Add(1)
		default:
			t.Fatal(err)
		}
	}
	done, longest := stop()
	total := 3000
	for _, n := range next {
		total += n
	}
	t.Logf("%d exchanges, %d refused, %d writes, the slowest took %v", exchanged, refused.Load(), done, longest)
	want(t, servers[1], []string{fmt.Sprint(total)}, "SELECT (SELECT COUNT(*) FROM p) + (SELECT COUNT(*) FROM x)")
	want(t, servers[1], []string{fmt.Sprint(total)}, "SELECT COUNT(DISTINCT id) FROM (SELECT id FROM p UNION ALL SELECT id FROM x) a")
	want(t, servers[1], []string{"0"}, "SELECT COUNT(*) FROM x WHERE k <> 1")
	noOrphans(t)
}

// TestPartitionsUnderLoad empties, drops and adds partitions while clients write. Each row
// that is confirmed after a partition was emptied is there.
func TestPartitionsUnderLoad(t *testing.T) {
	servers := both(t)
	c := servers[0]
	exec(t, c, "CREATE TABLE p (id INT AUTO_INCREMENT, k INT, v INT, PRIMARY KEY (id, k), KEY (v)) PARTITION BY RANGE (k) (PARTITION p0 VALUES LESS THAN (1), PARTITION p1 VALUES LESS THAN (2), PARTITION p2 VALUES LESS THAN (3))")
	var kept, missing atomic.Int64
	stop := busy(t, servers[:], 8, func(c *sql.DB, w int, r *rand.Rand) error {
		k := r.IntN(4)
		_, err := retried(c, fmt.Sprintf("INSERT INTO p (k, v) VALUES (%d, 1)", k))
		if err == nil && k == 0 {
			kept.Add(1)
		}
		if hasCode(cause(err), 1526) {
			missing.Add(1)
			return nil
		}
		return err
	})
	for i := range 60 {
		c := servers[i%2]
		exec(t, c, "ALTER TABLE p TRUNCATE PARTITION p1")
		exec(t, c, "ALTER TABLE p ADD PARTITION (PARTITION p3 VALUES LESS THAN (4))")
		exec(t, c, "ALTER TABLE p DROP PARTITION p3")
	}
	exec(t, c, "ALTER TABLE p DROP PARTITION p1, p2")
	done, longest := stop()
	t.Logf("%d writes, %d without a partition, the slowest took %v", done, missing.Load(), longest)
	want(t, servers[1], []string{fmt.Sprint(kept.Load())}, "SELECT COUNT(*) FROM p WHERE k = 0")
	want(t, servers[1], []string{"1"}, "SELECT COUNT(*) = COUNT(DISTINCT id) FROM p")
	noOrphans(t)
}

func cause(err error) error {
	for {
		u, is := err.(interface{ Unwrap() error })
		if !is {
			return err
		}
		err = u.Unwrap()
	}
}

// TestPartitionsLostServer checks what becomes of the work of a server that stops: another
// one undoes it or completes it, and it can do no harm if it goes on later.
func TestPartitionsLostServer(t *testing.T) {
	// How long it takes depends on the machine.
	for _, after := range []time.Duration{250, 700, 100, 1500} {
		if partitionsLost(t, after*time.Millisecond) {
			return
		}
	}
	t.Error("the server never stops in the middle")
}

// partitionsLost returns false if the server did not stop in the middle of REORGANIZE.
func partitionsLost(t *testing.T, after time.Duration) bool {
	keyspace := fmt.Sprintf("lost-%d", time.Now().UnixNano())
	c, lost := startFunDB(t, "-keyspace", keyspace), startFunDB(t, "-keyspace", keyspace)
	exec(t, c, "CREATE DATABASE d")
	for _, p := range []*process{c, lost} {
		p.SetMaxIdleConns(0)
	}
	const more = " VALUES LESS THAN MAXVALUE)"
	exec(t, c, "CREATE TABLE d.a (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000)) PARTITION BY RANGE (id) (PARTITION p0 VALUES LESS THAN (6000), PARTITION pm"+more)
	exec(t, c, "CREATE TABLE d.i LIKE d.a")
	exec(t, c, "CREATE TABLE d.e LIKE d.a")
	exec(t, c, "CREATE TABLE d.x LIKE d.a")
	exec(t, c, "ALTER TABLE d.e REORGANIZE PARTITION p0, pm INTO (PARTITION p0 VALUES LESS THAN (100000), PARTITION pm"+more)
	exec(t, c, "ALTER TABLE d.x REMOVE PARTITIONING")
	const count = 40000
	for _, n := range []string{"a", "i", "x"} {
		fillBig(t, c.DB, "d."+n, count)
	}
	statements := []string{
		"ALTER TABLE d.a REORGANIZE PARTITION pm INTO (PARTITION p1 VALUES LESS THAN (9000), PARTITION pm" + more,
		"ALTER TABLE d.i ADD KEY n (n)",
		"ALTER TABLE d.e EXCHANGE PARTITION p0 WITH TABLE d.x",
	}
	results := make([]chan error, len(statements))
	for i, q := range statements {
		results[i] = make(chan error, 1)
		go func() {
			_, err := lost.Exec(q)
			results[i] <- err
		}()
	}
	time.Sleep(after)
	if err := lost.cmd.Process.Signal(syscall.SIGSTOP); err != nil {
		t.Fatal(err)
	}
	for i, q := range statements {
		if len(results[i]) > 0 {
			t.Logf("%s has ended before (%v)", q, <-results[i])
			results[i] = nil
		}
	}
	for _, n := range []string{"a", "i", "x"} { // all remain in use
		exec(t, c, "UPDATE d."+n+" SET n = 1000 WHERE id < 50")
	}
	exec(t, c, fmt.Sprintf("UPDATE d.a SET n = 1000 WHERE id >= %d", count-50))
	begin := time.Now()
	exec(t, c, "ALTER TABLE d.a TRUNCATE PARTITION p0") // waits until the change is undone
	t.Logf("undone after %v", time.Since(begin).Round(time.Second))
	if results[0] == nil || time.Since(begin) < 2*time.Second {
		lost.cmd.Process.Signal(syscall.SIGCONT)
		for _, r := range results {
			if r != nil {
				<-r
			}
		}
		return false
	}
	if results[2] != nil {
		exec(t, c, statements[2])
	}
	for !strings.Contains(fmt.Sprint(rows(t, c, "EXPLAIN FORMAT=TRADITIONAL SELECT id FROM d.i WHERE n = 1000")), "ref") {
		if time.Sleep(200 * time.Millisecond); time.Since(begin) > time.Minute {
			t.Fatal("the index is not built")
		}
	}
	check := func() {
		t.Helper()
		if results[0] != nil {
			want(t, c, []string{"p0|0", fmt.Sprintf("pm|%d", count-6000)}, "SELECT PARTITION_NAME, TABLE_ROWS FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = 'd' AND TABLE_NAME = 'a'")
		}
		want(t, c, []string{fmt.Sprintf("%d|50", count-6000)}, "SELECT COUNT(*), SUM(n = 1000) FROM d.a")
		want(t, c, []string{fmt.Sprintf("%d|50", count)}, "SELECT COUNT(*), SUM(n = 1000) FROM d.i")
		want(t, c, []string{"50"}, "SELECT COUNT(*) FROM d.i FORCE INDEX (n) WHERE n = 1000")
		want(t, c, []string{fmt.Sprintf("%d|50|0", count)}, "SELECT COUNT(*), SUM(n = 1000), (SELECT COUNT(*) FROM d.x) FROM d.e PARTITION (p0)")
	}
	check()
	if err := lost.cmd.Process.Signal(syscall.SIGCONT); err != nil {
		t.Fatal(err)
	}
	for i, q := range statements {
		if results[i] == nil {
			continue
		}
		err := <-results[i]
		t.Logf("%s: %v", q, err)
		if i != 1 && err == nil {
			t.Errorf("%s succeeded", q)
		}
	}
	check()
	for _, n := range []string{"a", "i", "e", "x"} {
		if _, bad, err := checkTable(c.db, "d", n); err != nil || len(bad) > 0 {
			t.Errorf("%s: %v %v", n, err, bad)
		}
	}
	c.db.none(t, "orphans")
	return true
}

// TestPartitionBranches changes partitions of a tenant while a snapshot has them, and those
// of a branch.
func TestPartitionBranches(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", port))
	shop := tenant(t, "127.0.0.1", port, "ann:one", "")
	exec(t, shop, "CREATE DATABASE d")
	shop = tenant(t, "127.0.0.2", port, "ann:one", "d")
	exec(t, shop, "CREATE TABLE t (id INT AUTO_INCREMENT, k INT NOT NULL, v VARCHAR(20), big LONGTEXT, PRIMARY KEY (id, k), KEY (v)) PARTITION BY RANGE (k) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20), PARTITION p2 VALUES LESS THAN (30), PARTITION p3 VALUES LESS THAN (40))")
	exec(t, shop, "CREATE TABLE x (id INT AUTO_INCREMENT, k INT NOT NULL, v VARCHAR(20), big LONGTEXT, PRIMARY KEY (id, k), KEY (v))")
	exec(t, shop, "INSERT INTO t (k, v, big) VALUES (5, 'a', REPEAT('a', 200000)), (15, 'b', 'b'), (25, 'c', REPEAT('c', 200000)), (35, 'd', NULL)")
	exec(t, shop, "INSERT INTO x (id, k, v) VALUES (50, 26, 'x')")
	all := rows(t, shop, "SELECT id, k, v, MD5(big) FROM t ORDER BY id")
	exec(t, op, "CREATE SNAPSHOT s OF TENANT shop")
	exec(t, shop, "ALTER TABLE t TRUNCATE PARTITION p0")
	exec(t, shop, "ALTER TABLE t DROP PARTITION p1")
	exec(t, shop, "ALTER TABLE t EXCHANGE PARTITION p2 WITH TABLE x")
	exec(t, shop, "ALTER TABLE t REORGANIZE PARTITION p3 INTO (PARTITION p3 VALUES LESS THAN (36), PARTITION p4 VALUES LESS THAN (50))")
	exec(t, shop, "INSERT INTO t (k, v) VALUES (5, 'later'), (45, 'later')")
	p2 := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s OF TENANT shop PORT %d", p2))
	dev := tenant(t, "127.0.0.1", p2, "ann:one", "d")
	want(t, dev, all, "SELECT id, k, v, MD5(big) FROM t ORDER BY id")
	want(t, dev, []string{"a", "b", "c", "d"}, "SELECT v FROM t FORCE INDEX (v) ORDER BY v")
	want(t, dev, []string{"50|26"}, "SELECT id, k FROM x")
	want(t, dev, []string{"p0|1", "p1|1", "p2|1", "p3|1"}, "SELECT PARTITION_NAME, TABLE_ROWS FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = 'd' AND TABLE_NAME = 't'")
	// The branch changes its partitions.
	exec(t, dev, "ALTER TABLE t EXCHANGE PARTITION p2 WITH TABLE x")
	exec(t, dev, "ALTER TABLE t TRUNCATE PARTITION p1")
	exec(t, dev, "ALTER TABLE t DROP PARTITION p0")
	exec(t, dev, "INSERT INTO t (k, v) VALUES (15, 'mine')")
	wanted := []string{"35|d", "15|mine", "26|x"}
	want(t, dev, wanted, "SELECT k, v FROM t ORDER BY v")
	want(t, dev, []string{"25|c|200000"}, "SELECT k, v, LENGTH(big) FROM x")
	want(t, shop, []string{"d", "later", "later", "x"}, "SELECT v FROM t FORCE INDEX (v) ORDER BY v")
	checkAll(t, branchDB(t, system, "dev"), "d")
	checkAll(t, branchDB(t, system, "shop"), "d")
	promote(t, op, "dev")
	exec(t, op, "DROP SNAPSHOT s OF TENANT shop")
	time.Sleep(2500 * time.Millisecond)
	want(t, dev, wanted, "SELECT k, v FROM t ORDER BY v")
	exec(t, dev, "ALTER TABLE t PARTITION BY HASH (k) PARTITIONS 3")
	want(t, dev, wanted, "SELECT k, v FROM t ORDER BY v")
	checkAll(t, branchDB(t, system, "dev"), "d")
	for _, n := range []string{"dev", "shop"} {
		branchDB(t, system, n).none(t, "orphans")
	}
	system.none(t, "history")
}

// TestHugePartitions has transactions with more changes than FoundationDB allows, and long
// ones, for a table with partitions.
func TestHugePartitions(t *testing.T) {
	t.Parallel()
	d, one, two := largeServers(t)
	fill(t, one)
	exec(t, one, "CREATE TABLE b (id INT, k INT NOT NULL, v INT NOT NULL, u VARCHAR(50), pad TEXT, PRIMARY KEY (id, k), KEY (v)) PARTITION BY RANGE (k) SUBPARTITION BY HASH (id) SUBPARTITIONS 2 (PARTITION p0 VALUES LESS THAN (30), PARTITION p1 VALUES LESS THAN (60), PARTITION p2 VALUES LESS THAN MAXVALUE)")
	affected(t, two, largeRows, "INSERT INTO b SELECT * FROM a WHERE id < 1000000")
	want(t, one, []string{"25000|7500|7500"}, "SELECT (SELECT COUNT(*) FROM b), (SELECT COUNT(*) FROM b PARTITION (p0)), (SELECT COUNT(*) FROM b FORCE INDEX (v) WHERE k BETWEEN 30 AND 59)")
	affected(t, two, largeRows, "UPDATE b SET k = 99 - k, v = v + 1") // most go elsewhere
	want(t, one, []string{"25000|25000|7500"}, "SELECT COUNT(*), SUM(v), (SELECT COUNT(*) FROM b PARTITION (p0)) FROM b")
	settled(t, d, one)
	check(t, d, "test")
	// Definitions change right after a large transaction, whose changes are not all where
	// they belong.
	affected(t, one, 7500, "UPDATE b SET v = v + 1 WHERE k < 30")
	exec(t, two, "ALTER TABLE b TRUNCATE PARTITION p1")
	affected(t, one, 7500, "UPDATE b SET v = v + 1 WHERE k < 30")
	exec(t, two, "CREATE TABLE x LIKE b")
	exec(t, two, "ALTER TABLE x REMOVE PARTITIONING")
	exec(t, two, "ALTER TABLE b EXCHANGE PARTITION p0sp0 WITH TABLE x")
	affected(t, one, 3750, "UPDATE x SET v = v + 1")
	want(t, two, []string{"3750|3750|4"}, "SELECT COUNT(*), SUM(id % 2 = 0), MIN(v) FROM x")
	want(t, two, []string{"13750"}, "SELECT COUNT(*) FROM b")
	exec(t, one, "ALTER TABLE b PARTITION BY KEY (id) PARTITIONS 3")
	want(t, two, []string{"13750"}, "SELECT COUNT(*) FROM b FORCE INDEX (v)")
	// A long transaction reads what was there when it began.
	s := session(t, one)
	exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	want(t, s, []string{"13750"}, "SELECT COUNT(*) FROM b")
	exec(t, two, "DELETE FROM b WHERE id < 5000")
	time.Sleep(tooLate)
	want(t, s, []string{"13750"}, "SELECT COUNT(*) FROM b FORCE INDEX (v)")
	exec(t, s, "COMMIT")
	settled(t, d, one)
	check(t, d, "test")
	d.none(t, "orphans")
}

// TestPartitionDump copies tables with partitions between FunDB and MySQL by mysqldump.
func TestPartitionDump(t *testing.T) {
	if _, err := osexec.LookPath("mysqldump"); err != nil {
		t.Skip("no mysqldump")
	}
	schema := scratch("fundb_partdump")
	my, fun := mysqlForTest(t, schema), both(t)[0]
	dsn, err := mysql.ParseDSN(os.Getenv("MYSQL_DSN"))
	if err != nil {
		t.Fatal(err)
	}
	r := rand.New(rand.NewPCG(1, 2))
	var names []string
	for i, d := range dividedTables {
		n := fmt.Sprintf("t%d", i)
		names = append(names, n)
		q := "CREATE TABLE " + n + " (a INT NOT NULL, b INT, c VARCHAR(20) NOT NULL, d DATE NOT NULL, " + d.keys + ") PARTITION BY " + d.by
		var vals []string
		for a := range 45 {
			vals = append(vals, fmt.Sprintf("(%d, %d, '%s', '2024-%02d-%02d')", a, r.IntN(10), []string{"a", "b", "c", "E", "m", "z"}[r.IntN(6)], 1+r.IntN(8), 1+r.IntN(28)))
		}
		exec(t, fun, q)
		exec(t, fun, "INSERT INTO "+n+" VALUES "+strings.Join(vals, ", "))
	}
	exec(t, fun, "CREATE TABLE plain (a INT PRIMARY KEY)")
	run := func(in io.Reader, program string, args ...string) *bytes.Buffer {
		t.Helper()
		var out, errs bytes.Buffer
		c := osexec.Command(program, args...)
		c.Stdin, c.Stdout, c.Stderr = in, &out, &errs
		if err := c.Run(); err != nil {
			t.Fatalf("%s: %v %s", program, err, errs.String())
		}
		return &out
	}
	where := func(address, user, password string) []string {
		host, port, _ := net.SplitHostPort(address)
		return []string{"-h" + host, "-P" + port, "-u" + user, "--password=" + password}
	}
	atFun, atMy := where(addr, "root", "secret"), where(dsn.Addr, dsn.User, dsn.Passwd)
	dump := run(nil, "mysqldump", append(atFun, "--single-transaction", "--set-gtid-purged=OFF", t.Name())...)
	run(dump, "mysql", append(atMy, schema)...)
	parts := func(c *sql.DB, n string) (out []string) {
		for _, x := range rows(t, c, "SELECT COALESCE(SUBPARTITION_NAME, PARTITION_NAME), PARTITION_METHOD, PARTITION_EXPRESSION, SUBPARTITION_METHOD, PARTITION_DESCRIPTION FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = '"+n+"' ORDER BY 1") {
			p, _, _ := strings.Cut(x, "|")
			list := rows(t, c, "SELECT * FROM "+n+" PARTITION ("+p+")")
			slices.Sort(list)
			out = append(out, x+": "+strings.Join(list, " "))
		}
		return out
	}
	compare := func(way string) {
		t.Helper()
		for _, n := range names {
			if a, b := parts(fun, n), parts(my, n); !slices.Equal(a, b) {
				t.Errorf("%s MySQL, %s:\n%q\n%q", way, n, a, b)
			}
		}
	}
	compare("to")
	for _, n := range names {
		exec(t, my, "UPDATE "+n+" SET b = b + 0, c = 'c' WHERE a > 40")
	}
	dump = run(nil, "mysqldump", append(atMy, "--single-transaction", "--set-gtid-purged=OFF", schema)...)
	run(dump, "mysql", append(atFun, t.Name())...)
	compare("from")
}

// TestPartitionLoad loads rows into partitions from a file and from the client.
func TestPartitionLoad(t *testing.T) {
	c := both(t)[0]
	allowLocal(t, c)
	exec(t, c, "CREATE TABLE t (id INT, name VARCHAR(20), n INT, PRIMARY KEY (id, n), KEY (name)) PARTITION BY RANGE (n) (PARTITION p0 VALUES LESS THAN (3), PARTITION p1 VALUES LESS THAN (6), PARTITION p2 VALUES LESS THAN (9))")
	loadFile(t, "f", manyLines(1, 100))
	fails(t, c, 1526, "LOAD DATA INFILE 'f' INTO TABLE t")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	affected(t, c, 90, "LOAD DATA INFILE 'f' IGNORE INTO TABLE t")
	exec(t, c, "TRUNCATE TABLE t")
	fails(t, c, 1748, "LOAD DATA INFILE 'f' INTO TABLE t PARTITION (p1)")
	fails(t, c, 1735, "LOAD DATA INFILE 'f' INTO TABLE t PARTITION (p5)")
	fails(t, c, 1064, "LOAD DATA INFILE 'f' INTO TABLE t PARTITION (p1,)")
	affected(t, c, 30, "LOAD DATA INFILE 'f' IGNORE INTO TABLE "+name(t.Name())+".`t` PARTITION (P1) FIELDS TERMINATED BY '\t' (id, name, n)")
	want(t, c, []string{"0|30|0"}, "SELECT (SELECT COUNT(*) FROM t PARTITION (p0)), (SELECT COUNT(*) FROM t PARTITION (p1)), (SELECT COUNT(*) FROM t PARTITION (p2))")
	affected(t, c, 60, "LOAD DATA INFILE 'f' IGNORE INTO TABLE t PARTITION (p0, p2) COMMIT EVERY 7 ROWS;")
	exec(t, c, "DELETE FROM t PARTITION (p0, p2)")
	affected(t, c, 90, local(t, strings.NewReader(manyLines(101, 200)), "IGNORE INTO TABLE t"))
	want(t, c, []string{"120"}, "SELECT COUNT(*) FROM t FORCE INDEX (name)")
}

// TestPartitionsCompressed has compressed columns, whose dictionary goes with the rows.
func TestPartitionsCompressed(t *testing.T) {
	c := both(t)[0]
	words := dictionary(t, c, "words", "partition range list hash key values less than ")
	columns := "(id INT, k INT, a TEXT COLUMN_FORMAT COMPRESSED, b VARCHAR(500) COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + words + ", PRIMARY KEY (id, k), KEY (k))"
	exec(t, c, "CREATE TABLE p "+columns+" PARTITION BY RANGE (k) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN MAXVALUE)")
	exec(t, c, "CREATE TABLE x "+columns)
	exec(t, c, "INSERT INTO p WITH RECURSIVE n AS (SELECT 1 i UNION ALL SELECT i + 1 FROM n WHERE i < 400) SELECT i, i % 20, REPEAT(CONCAT('text ', i), 100), REPEAT('partition range values ', 10) FROM n")
	sum := "SELECT COUNT(*), SUM(CRC32(CONCAT(id, k, a, b))) FROM "
	all, low := rows(t, c, sum+"p"), rows(t, c, sum+"p PARTITION (p0)")
	exec(t, c, "ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x")
	want(t, c, low, sum+"x")
	exec(t, c, "ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x")
	for _, q := range []string{"ALTER TABLE p PARTITION BY KEY (id) PARTITIONS 5", "ALTER TABLE p COALESCE PARTITION 2", "ALTER TABLE p REMOVE PARTITIONING"} {
		exec(t, c, q)
		want(t, c, all, sum+"p")
		want(t, c, []string{"400"}, "SELECT COUNT(*) FROM p FORCE INDEX (k) WHERE k >= 0")
	}
	exec(t, c, "ALTER TABLE x MODIFY a TEXT")
	exec(t, c, "ALTER TABLE p PARTITION BY RANGE (k) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN MAXVALUE)")
	fails(t, c, 1736, "ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x")
}

// TestPartitionRights checks which privileges the statements for partitions need.
func TestPartitionRights(t *testing.T) {
	check := func(t *testing.T, root *sql.DB, connect func() *sql.DB) (out []string) {
		exec(t, root, "CREATE TABLE p (a INT, b INT, KEY (a)) PARTITION BY RANGE (a) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20))")
		exec(t, root, "CREATE TABLE x (a INT, b INT, KEY (a))")
		schema := one(t, root, "SELECT DATABASE()")
		for _, x := range []struct {
			rights string
			list   []string
		}{
			{"SELECT ON %s.p", []string{"SELECT COUNT(*) FROM p PARTITION (p0)", "DELETE FROM p PARTITION (p0)", "ALTER TABLE p TRUNCATE PARTITION p0", "ALTER TABLE p ANALYZE PARTITION p0"}},
			{"ALTER ON %s.p", []string{"ALTER TABLE p TRUNCATE PARTITION p0", "ALTER TABLE p DROP PARTITION p1", "ALTER TABLE p REBUILD PARTITION p0", "ALTER TABLE p ADD PARTITION (PARTITION p7 VALUES LESS THAN (70))", "ALTER TABLE p REMOVE PARTITIONING"}},
			{"DROP ON %s.p", []string{"ALTER TABLE p TRUNCATE PARTITION p0", "ALTER TABLE p DROP PARTITION p1"}},
			{"ALTER, DROP ON %s.p", []string{"ALTER TABLE p TRUNCATE PARTITION p0", "ALTER TABLE p DROP PARTITION p1", "ALTER TABLE p ADD PARTITION (PARTITION p1 VALUES LESS THAN (20))", "ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x"}},
			{"ALTER, DROP, CREATE, INSERT ON %s.p", []string{"ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x", "ALTER TABLE p REMOVE PARTITIONING", "ALTER TABLE p PARTITION BY RANGE (a) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20))", "ALTER TABLE p COALESCE PARTITION 1", "ALTER TABLE p REORGANIZE PARTITION p0 INTO (PARTITION p0 VALUES LESS THAN (10))"}},
			{"ALTER, DROP, CREATE, INSERT ON %s.*", []string{"ALTER TABLE p EXCHANGE PARTITION p0 WITH TABLE x", "ALTER TABLE p TRUNCATE PARTITION p0", "ALTER TABLE p CHECK PARTITION p0"}},
			{"SELECT ON %s.*", []string{"ALTER TABLE p CHECK PARTITION p0", "ALTER TABLE p OPTIMIZE PARTITION p0", "ALTER TABLE p REPAIR PARTITION p0"}},
			{"SELECT, INSERT ON %s.*", []string{"ALTER TABLE p ANALYZE PARTITION p0", "ALTER TABLE p CHECK PARTITION p0", "ALTER TABLE p OPTIMIZE PARTITION p0", "ALTER TABLE p REPAIR PARTITION p0"}},
		} {
			exec(t, root, "DROP USER IF EXISTS part_user")
			exec(t, root, "CREATE USER part_user IDENTIFIED BY 'Part-user-1'")
			exec(t, root, "GRANT "+fmt.Sprintf(x.rights, name(schema))+" TO part_user")
			c := connect()
			for _, q := range x.list {
				_, err := c.Exec(q)
				var text string
				if e, is := cause(err).(*mysql.MySQLError); is {
					text = strings.ReplaceAll(fmt.Sprint(e.Number, " ", e.Message), schema, "S")
					text, _, _ = strings.Cut(text, "'@'")
				} else if err != nil {
					t.Fatal(err)
				}
				out = append(out, fmt.Sprintf("%s: %s: %s", x.rights, q, text))
			}
			c.Close()
		}
		exec(t, root, "DROP USER part_user")
		return out
	}
	login := func(t *testing.T, address, schema string) func() *sql.DB {
		return func() *sql.DB {
			c, err := sql.Open("mysql", fmt.Sprintf("part_user:Part-user-1@tcp(%s)/%s?allowNativePasswords=true", address, schema))
			if err != nil {
				t.Fatal(err)
			}
			return c
		}
	}
	schema := scratch("fundb_partrights")
	my := mysqlForTest(t, schema)
	dsn, _ := mysql.ParseDSN(os.Getenv("MYSQL_DSN"))
	fun := both(t)[0]
	a, b := check(t, my, login(t, dsn.Addr, schema)), check(t, fun, login(t, addr, t.Name()))
	for i := range a {
		if a[i] != b[i] {
			t.Errorf("MySQL %s\nFunDB %s", a[i], b[i])
		}
	}
}
