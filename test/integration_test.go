// Package test runs FunDB end to end over the MySQL protocol. It needs a
// FoundationDB cluster; scripts/with-cluster.sh provides one.
package test

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"fmt"
	mrand "math/rand/v2"
	"net"
	"os"
	"reflect"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/server"
	fsql "github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

var (
	addr  string
	addr2 string // another server for the same data
	db    *store.DB

	servers []*server.Server // at addr and addr2
)

func TestMain(m *testing.M) {
	store.LargestCluster = 64
	trustTests()
	if os.Getenv("FUNDB_TEST_PARALLEL") != "" { // have all queries use several cores
		fsql.ParallelCost = 0
	}
	if os.Getenv("FDB_CLUSTER_FILE") == "" {
		fmt.Println("no FDB_CLUSTER_FILE; run through scripts/with-cluster.sh")
		os.Exit(1)
	}
	must := func(err error) {
		if err != nil {
			panic(err)
		}
	}
	if os.Getenv("FUNDB_TEST_LONG") != "" { // have all transactions read by means of the history
		fdb.EarlyPast = true
	}
	var err error
	if external != "" {
		keyspace := fmt.Sprintf("test-%d", time.Now().UnixNano())
		var stop, stop2 func()
		l, err := net.Listen("tcp", "127.0.0.1:0")
		must(err)
		metricsAddr = l.Addr().String()
		l.Close()
		addr, stop, err = launch(keyspace, "secret", "-metrics-listen", metricsAddr)
		must(err)
		addr2, stop2, err = launch(keyspace, "secret")
		if err != nil {
			stop()
		}
		must(err)
		code := m.Run()
		leaveModes()
		stop()
		stop2()
		os.Exit(code)
	}
	db, err = store.Open(store.Options{Keyspace: fmt.Sprintf("test-%d", time.Now().UnixNano())})
	must(err)
	const plugin = "caching_sha2_password"
	_, err = server.Prepare(db, "root", "secret", plugin, false)
	must(err)
	if fdb.EarlyPast {
		must(db.ChangeLong(func(l *store.Long) { l.On = true }))
		time.Sleep(6 * time.Second)
	}
	serve := func(db *store.DB) string {
		l, err := net.Listen("tcp", "127.0.0.1:0")
		must(err)
		s, err := server.New(db, plugin, nil)
		must(err)
		s.LoadDirectory = loadDirectory
		s.DuckDB = os.Getenv("DUCKDB_LIBRARY")
		servers = append(servers, s)
		go s.Serve(l)
		return l.Addr().String()
	}
	addr, addr2 = serve(db), serve(db.Peer())
	os.Exit(m.Run())
}

// open connects to a fresh database. text selects the text protocol.
func open(t *testing.T, text bool) *sql.DB { return openAt(t, addr, db, text) }

func openAt(t *testing.T, addr string, db *store.DB, text bool) *sql.DB {
	t.Helper()
	name := strings.NewReplacer("/", "_", "=", "_").Replace(t.Name())
	dsn := func(schema string) string {
		return fmt.Sprintf("root:secret@tcp(%s)/%s?interpolateParams=%v", addr, schema, text)
	}
	admin, err := sql.Open("mysql", dsn(""))
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	exec(t, admin, "CREATE DATABASE IF NOT EXISTS `"+name+"`")
	c, err := sql.Open("mysql", dsn(name))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		c.Close()
		if external != "" {
			checkTables(t, addr, name)
			return
		}
		check(t, db, name)
	})
	return c
}

// check verifies the indexes of every table in a schema after a test.
func check(t *testing.T, db *store.DB, schema string) {
	t.Helper()
	if db == nil {
		return // see checkTables
	}
	c := db.CachedCatalog()
	if c == nil || c.Schemas[schema] == nil {
		return
	}
	for table := range c.Schemas[schema].Tables {
		_, bad, err := db.CheckTable(schema, table)
		if errors.Is(err, store.ErrNoTable) { // dropped; the cache learns of it later
			continue
		}
		if err != nil || len(bad) > 0 {
			t.Errorf("table %s: %v %v", table, err, bad[:min(len(bad), 5)])
		}
	}
}

type querier interface {
	ExecContext(context.Context, string, ...any) (sql.Result, error)
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
}

func exec(t *testing.T, q querier, query string, args ...any) sql.Result {
	t.Helper()
	r, err := q.ExecContext(context.Background(), query, args...)
	if err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return r
}

func affected(t *testing.T, q querier, want int64, query string, args ...any) {
	t.Helper()
	if n, _ := exec(t, q, query, args...).RowsAffected(); n != want {
		t.Errorf("%s: %d rows affected, want %d", query, n, want)
	}
}

func fails(t *testing.T, q querier, code uint16, query string, args ...any) {
	t.Helper()
	_, err := q.ExecContext(context.Background(), query, args...)
	wantCode(t, err, code, query)
}

func hasCode(err error, code uint16) bool {
	var my *mysql.MySQLError
	return errors.As(err, &my) && my.Number == code
}

func wantCode(t *testing.T, err error, code uint16, what string) {
	t.Helper()
	if !hasCode(err, code) {
		t.Errorf("%s: got %v, want error %d", what, err, code)
	}
}

// rows returns a result as text, "NULL" for NULLs.
func rows(t *testing.T, q querier, query string, args ...any) []string {
	t.Helper()
	r, err := q.QueryContext(context.Background(), query, args...)
	if err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	defer r.Close()
	cols, _ := r.Columns()
	out := []string{}
	for r.Next() {
		vals := make([]sql.NullString, len(cols))
		ptrs := make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		if err := r.Scan(ptrs...); err != nil {
			t.Fatal(err)
		}
		var line []string
		for _, v := range vals {
			if v.Valid {
				line = append(line, v.String)
			} else {
				line = append(line, "NULL")
			}
		}
		out = append(out, strings.Join(line, "|"))
	}
	if err := r.Err(); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return out
}

func want(t *testing.T, q querier, expected []string, query string, args ...any) {
	t.Helper()
	if got := rows(t, q, query, args...); !reflect.DeepEqual(got, expected) {
		t.Errorf("%s:\n got %q\nwant %q", query, got, expected)
	}
}

func bothProtocols(t *testing.T, f func(t *testing.T, c *sql.DB)) {
	for _, text := range []bool{true, false} {
		t.Run(fmt.Sprintf("text=%v", text), func(t *testing.T) {
			t.Parallel()
			f(t, open(t, text))
		})
	}
}

const sbtest = `CREATE TABLE sbtest1(
  id INTEGER NOT NULL AUTO_INCREMENT,
  k INTEGER DEFAULT '0' NOT NULL,
  c CHAR(120) DEFAULT '' NOT NULL,
  pad CHAR(60) DEFAULT '' NOT NULL,
  PRIMARY KEY (id)
) /*! ENGINE = innodb */ `

func TestCRUD(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, sbtest)
		r := exec(t, c, "INSERT INTO sbtest1(k, c, pad) VALUES(?, ?, ?),(20,'b','q'),(30,'c''c','r')", 10, "a", "p")
		if id, _ := r.LastInsertId(); id != 1 {
			t.Errorf("first id %d", id)
		}
		exec(t, c, "CREATE INDEX k_1 ON sbtest1(k)")
		want(t, c, []string{"a"}, "SELECT c FROM sbtest1 WHERE id=?", 1)
		want(t, c, []string{}, "SELECT c FROM sbtest1 WHERE id=?", 4)
		want(t, c, []string{"3|30|c'c|r"}, "SELECT * FROM sbtest1 WHERE id=?", "3")
		want(t, c, []string{"3"}, "SELECT COUNT(*) FROM sbtest1")
		want(t, c, []string{"2|b", "3|c'c"}, "SELECT id, c AS x FROM sbtest1 WHERE id BETWEEN ? AND ?", 2, 100)
		want(t, c, []string{"2"}, "SELECT id FROM sbtest1 WHERE 1 < id AND id <= 3 AND k < 30")
		want(t, c, []string{"2"}, "SELECT id FROM sbtest1 LIMIT 1 OFFSET 1")

		affected(t, c, 1, "UPDATE sbtest1 SET k=k+1 WHERE id=?", 1)
		affected(t, c, 1, "UPDATE sbtest1 SET c=? WHERE id=?", "new", 2)
		affected(t, c, 0, "UPDATE sbtest1 SET c=? WHERE id=?", "new", 2)
		affected(t, c, 0, "UPDATE sbtest1 SET c=? WHERE id=?", "new", 99)
		want(t, c, []string{"1|11|a", "2|20|new", "3|30|c'c"}, "SELECT id,k,c FROM sbtest1")

		affected(t, c, 1, "DELETE FROM sbtest1 WHERE id=?", 1)
		affected(t, c, 0, "DELETE FROM sbtest1 WHERE id=?", 1)
		affected(t, c, 1, "INSERT INTO sbtest1 (id, k, c, pad) VALUES (?, ?, ?, ?)", 1, 5, "back", "")
		fails(t, c, 1062, "INSERT INTO sbtest1 (id, k, c, pad) VALUES (4,1,'',''),(1,1,'','')")
		want(t, c, []string{"1", "2", "3"}, "SELECT id FROM sbtest1")

		exec(t, c, "DROP TABLE sbtest1")
		fails(t, c, 1146, "INSERT INTO sbtest1 VALUES (1,1,'','')")
		fails(t, c, 1051, "DROP TABLE sbtest1")
		exec(t, c, "DROP TABLE IF EXISTS sbtest1")
	})
}

func TestTypes(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, `CREATE TABLE t (a BIGINT, b BIGINT UNSIGNED, c TINYINT, d SMALLINT UNSIGNED DEFAULT 7,
			e MEDIUMINT, f VARCHAR(5) DEFAULT 'x', g CHAR(5), PRIMARY KEY (a, b))`)
		exec(t, c, "INSERT INTO t VALUES (?,?,?,?,?,?,?)", int64(-1<<63), uint64(1<<64-1), -128, 65535, -8388608, "ab ", "ab ")
		exec(t, c, "INSERT INTO t (a, b) VALUES (?, ?)", 1, 2)
		exec(t, c, "INSERT INTO t VALUES (1,3,NULL,DEFAULT,8388607,'žluťý','')")
		want(t, c, []string{
			"-9223372036854775808|18446744073709551615|-128|65535|-8388608|ab |ab",
			"1|2|NULL|7|NULL|x|NULL",
			"1|3|NULL|7|8388607|žluťý|",
		}, "SELECT * FROM t")
		want(t, c, []string{"1|2", "1|3"}, "SELECT a, b FROM t WHERE a = 1")
		want(t, c, []string{"1|3"}, "SELECT a, b FROM t WHERE a = 1 AND b > 2")
		want(t, c, []string{}, "SELECT a FROM t WHERE a = NULL AND b = 2")
		fails(t, c, 1264, "INSERT INTO t (a,b,c) VALUES (5,5,128)")
		fails(t, c, 1264, "INSERT INTO t (a,b) VALUES (5,-1)")
		fails(t, c, 1406, "INSERT INTO t (a,b,f) VALUES (5,5,'toolong')")
		fails(t, c, 1366, "INSERT INTO t (a,b,c) VALUES (5,5,'abc')")
		fails(t, c, 1048, "INSERT INTO t (a,b) VALUES (NULL,5)")
		fails(t, c, 1364, "INSERT INTO t (a) VALUES (5)")
		fails(t, c, 1136, "INSERT INTO t (a,b) VALUES (5)")
		fails(t, c, 1690, "UPDATE t SET d = d - 8 WHERE a = 1 AND b = 2")
	})
}

func TestAutoIncrement(t *testing.T) {
	t.Parallel()
	c := open(t, false)
	exec(t, c, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	exec(t, c, "INSERT INTO t (v) VALUES (1)")
	exec(t, c, "INSERT INTO t VALUES (0, 2), (NULL, 3)")
	exec(t, c, "INSERT INTO t VALUES (5000, 4)")
	exec(t, c, "INSERT INTO t (v) VALUES (5)")
	want(t, c, []string{"1|1", "2|2", "3|3", "5000|4", "5001|5"}, "SELECT * FROM t")

	// Bulk loads must leave no gaps: sysbench picks ids from 1..table_size.
	exec(t, c, "CREATE TABLE bulk (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	for range 5 {
		exec(t, c, "INSERT INTO bulk (v) VALUES (0)"+strings.Repeat(",(0)", 699))
	}
	want(t, c, []string{"3500"}, "SELECT COUNT(*) FROM bulk WHERE id BETWEEN 1 AND 3500")

	exec(t, c, "CREATE TABLE small (id TINYINT AUTO_INCREMENT PRIMARY KEY) AUTO_INCREMENT=127")
	exec(t, c, "INSERT INTO small VALUES (0)")
	fails(t, c, 1467, "INSERT INTO small VALUES (0)")
}

// Not parallel: DDL of other tests would abort its transactions.
func TestTransactions(t *testing.T) {
	c := open(t, false)
	ctx := context.Background()
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
	exec(t, c, "INSERT INTO t VALUES (1,10),(2,20)")
	begin := func() *sql.Tx {
		t.Helper()
		tx, err := c.BeginTx(ctx, nil)
		if err != nil {
			t.Fatal(err)
		}
		return tx
	}

	tx := begin()
	exec(t, tx, "UPDATE t SET v=11 WHERE id=1")
	exec(t, tx, "INSERT INTO t VALUES (3,30)")
	want(t, tx, []string{"1|11", "2|20", "3|30"}, "SELECT * FROM t") // own writes
	want(t, c, []string{"1|10", "2|20"}, "SELECT * FROM t")          // invisible to others
	// A failed statement is undone as a whole; the transaction goes on.
	fails(t, tx, 1062, "INSERT INTO t VALUES (4,40),(3,30)")
	want(t, tx, []string{"3"}, "SELECT COUNT(*) FROM t")
	if err := tx.Rollback(); err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"1|10", "2|20"}, "SELECT * FROM t")

	// Reads are repeatable.
	tx = begin()
	want(t, tx, []string{"10"}, "SELECT v FROM t WHERE id=1")
	exec(t, c, "UPDATE t SET v=12 WHERE id=1")
	want(t, tx, []string{"10"}, "SELECT v FROM t WHERE id=1")
	if err := tx.Commit(); err != nil {
		t.Errorf("read-only commit: %v", err)
	}

	// DDL invalidates transactions that write under the old schema.
	tx = begin()
	exec(t, tx, "INSERT INTO t VALUES (9,9)")
	exec(t, c, "CREATE INDEX v2 ON t(v)")
	wantCode(t, tx.Commit(), 1213, "commit across DDL")
}

func TestUniqueIndex(t *testing.T) {
	t.Parallel()
	c := open(t, false)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, u INT UNIQUE, w INT)")
	exec(t, c, "INSERT INTO t VALUES (1,1,1),(2,2,1),(3,NULL,3),(4,NULL,4)")
	fails(t, c, 1062, "INSERT INTO t VALUES (5,1,5)")
	fails(t, c, 1062, "INSERT INTO t VALUES (5,7,5),(6,7,5)")
	fails(t, c, 1062, "UPDATE t SET u=1 WHERE id=2")
	affected(t, c, 2, "UPDATE t SET u=u-1 WHERE id<3") // 1->0 first, then 2->1
	affected(t, c, 1, "DELETE FROM t WHERE id=1")
	exec(t, c, "INSERT INTO t VALUES (7,0,7)")
	fails(t, c, 1062, "INSERT INTO t VALUES (8,0,8)")
	exec(t, c, "INSERT INTO t VALUES (9,9,7)")
	fails(t, c, 1062, "CREATE UNIQUE INDEX w ON t(w)")
	if s := rows(t, c, "SHOW CREATE TABLE t")[0]; strings.Contains(s, "`w` (`w`)") {
		t.Errorf("failed index was left behind: %s", s)
	}
	affected(t, c, 1, "DELETE FROM t WHERE id=9")
	exec(t, c, "CREATE UNIQUE INDEX w ON t(w)")
	fails(t, c, 1062, "INSERT INTO t VALUES (10,10,7)")
	exec(t, c, "DROP INDEX w ON t")
	exec(t, c, "INSERT INTO t VALUES (10,10,7)")
}

// TestCreateIndexUnderLoad builds an index while clients change the table;
// open's cleanup then compares the index with the rows.
func TestCreateIndexUnderLoad(t *testing.T) {
	t.Parallel()
	c := open(t, false)
	exec(t, c, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, k INT, s CHAR(100) DEFAULT 'x')")
	const n = 20000
	for i := 0; i < n; i += 1000 {
		exec(t, c, "INSERT INTO t (k) VALUES (1)"+strings.Repeat(",(1)", 999))
	}
	var stop atomic.Bool
	var ops atomic.Int64
	var wg sync.WaitGroup
	for range 8 {
		wg.Go(func() {
			for !stop.Load() {
				id := mrand.IntN(n) + 1
				var err error
				switch mrand.IntN(3) {
				case 0:
					_, err = c.Exec("UPDATE t SET k=? WHERE id=?", mrand.IntN(1000), id)
				case 1:
					_, err = c.Exec("DELETE FROM t WHERE id=?", id)
				case 2:
					_, err = c.Exec("INSERT INTO t (k) VALUES (?)", mrand.IntN(1000))
				}
				if err != nil {
					t.Errorf("concurrent write: %v", err)
					return
				}
				ops.Add(1)
			}
		})
	}
	time.Sleep(100 * time.Millisecond)
	before := ops.Load()
	exec(t, c, "CREATE INDEX k ON t(k)")
	during := ops.Load() - before
	stop.Store(true)
	wg.Wait()
	if during == 0 {
		t.Error("no write ran while the index was built")
	}
	t.Logf("%d writes during the index build", during)
}

// TestCounter checks that concurrent autocommit increments are all kept.
func TestCounter(t *testing.T) {
	t.Parallel()
	c := open(t, false)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT)")
	exec(t, c, "INSERT INTO t VALUES (1,0)")
	var wg sync.WaitGroup
	for range 4 {
		wg.Go(func() {
			for range 50 {
				if _, err := c.Exec("UPDATE t SET v=v+1 WHERE id=1"); err != nil {
					t.Error(err)
				}
			}
		})
	}
	wg.Wait()
	want(t, c, []string{"200"}, "SELECT v FROM t WHERE id=1")
}

// Not parallel: DDL of other tests would abort its transactions.
func TestSession(t *testing.T) {
	inside(t)
	c := open(t, true)
	c.SetMaxOpenConns(1)
	want(t, c, []string{fsql.VersionOf(0)}, "SELECT VERSION()")
	want(t, c, []string{"1|TestSession"}, "SELECT 1, DATABASE()")
	exec(t, c, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	want(t, c, []string{"t"}, "SHOW TABLES")
	want(t, c, []string{"autocommit|ON"}, "SHOW VARIABLES LIKE 'autoc%'")
	exec(t, c, "SET autocommit=0")
	exec(t, c, "INSERT INTO t (v) VALUES (1)")
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "INSERT INTO t (v) VALUES (1)")
	want(t, c, []string{"2"}, "SELECT LAST_INSERT_ID()")
	exec(t, c, "SET autocommit=1") // commits
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"1"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "SET NAMES utf8mb4")
	exec(t, c, "SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE")
	want(t, c, []string{"SERIALIZABLE"}, "SELECT @@transaction_isolation")
}

// TestUnsupported checks that what FunDB cannot do fails loudly.
func TestUnsupported(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT, s CHAR(10))")
	for _, q := range []string{
		"CREATE TABLE x (id INT PRIMARY KEY) CHARSET=latin2", "FLUSH TABLES WITH READ LOCK",
	} {
		fails(t, c, 1235, q)
	}
	fails(t, c, 1064, "SELEC 1")
	fails(t, c, 1064, "SELECT 1; SELECT 2")
	fails(t, c, 1305, "SELECT nothing(1)")
	fails(t, c, 1170, "CREATE TABLE x (s TEXT, PRIMARY KEY (s))")
	fails(t, c, 1071, "CREATE TABLE x (s VARCHAR(1000) PRIMARY KEY)")
	fails(t, c, 1140, "SELECT id, SUM(v) FROM t")
	fails(t, c, 1055, "SELECT id, v FROM t GROUP BY v")
	fails(t, c, 1111, "SELECT id FROM t WHERE SUM(v) > 1")
	fails(t, c, 1052, "SELECT id FROM t a, t b")
	fails(t, c, 1066, "SELECT 1 FROM t, t")
	fails(t, c, 1054, "SELECT nope FROM t")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
}

func TestAuthentication(t *testing.T) {
	t.Parallel()
	for _, who := range []string{"root:wrong", "root:", "nobody:secret"} {
		c, err := sql.Open("mysql", fmt.Sprintf("%s@tcp(%s)/", who, addr))
		if err != nil {
			t.Fatal(err)
		}
		wantCode(t, c.Ping(), 1045, "login as "+who)
		c.Close()
	}
}

// TestOwnWrites reads through every kind of path what the same transaction has
// written and not committed yet.
func TestOwnWrites(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, g INT, s VARCHAR(20), KEY g (g), UNIQUE KEY s (s))")
	exec(t, c, "INSERT INTO t VALUES (1,1,'s1'),(2,2,'s2'),(3,3,'s3')")
	r := mrand.New(mrand.NewPCG(1, 2))
	for range 20 {
		tx, err := c.Begin()
		if err != nil {
			t.Fatal(err)
		}
		has := map[int]int{1: 1, 2: 2, 3: 3} // id to g
		for range 30 {
			id, g := 1+r.IntN(40), r.IntN(4)
			if _, there := has[id]; there {
				if g == 0 {
					exec(t, tx, fmt.Sprintf("DELETE FROM t WHERE id=%d", id))
					delete(has, id)
				} else {
					exec(t, tx, fmt.Sprintf("UPDATE t SET g=%d WHERE id=%d", g, id))
					has[id] = g
				}
			} else {
				exec(t, tx, fmt.Sprintf("INSERT INTO t VALUES (%d,%d,'s%d')", id, g, id))
				has[id] = g
			}
			g = r.IntN(4)
			of, all := []string{}, []string{}
			for i := range 41 {
				if x, there := has[i]; there {
					if all = append(all, fmt.Sprint(i)); x == g {
						of = append(of, fmt.Sprint(i))
					}
				}
			}
			want(t, tx, of, fmt.Sprintf("SELECT id FROM t WHERE g=%d", g))
			want(t, tx, of, fmt.Sprintf("SELECT b.id FROM t a JOIN t b ON a.s=b.s WHERE a.g=%d ORDER BY b.id", g))
			want(t, tx, all, "SELECT id FROM t WHERE s>'s' ORDER BY id")
			want(t, tx, all, "SELECT id FROM t")
		}
		if err := tx.Rollback(); err != nil {
			t.Fatal(err)
		}
	}
	want(t, c, []string{"1", "2", "3"}, "SELECT id FROM t")
}

// TestLargeValues stores rows that take several FoundationDB values.
func TestLargeValues(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, body LONGTEXT, raw LONGBLOB, KEY body (body(20)))")
	for i, size := range []int{89_000, 90_000, 91_000, 400_000, 2_000_000} {
		exec(t, c, "INSERT INTO t VALUES (?, REPEAT('x', ?), REPEAT('y', 10))", i, size)
		want(t, c, []string{fmt.Sprint(size)}, "SELECT LENGTH(body) FROM t WHERE id=?", i)
	}
	want(t, c, []string{"5"}, "SELECT COUNT(*) FROM t WHERE body LIKE 'xxx%'")
	exec(t, c, "UPDATE t SET body='short' WHERE id=3")
	exec(t, c, "UPDATE t SET body=CONCAT(body, REPEAT('z', 100000)) WHERE id=0")
	want(t, c, []string{"0|189000|zz", "3|5|rt"}, "SELECT id, LENGTH(body), RIGHT(body, 2) FROM t WHERE id IN (0, 3)")
	exec(t, c, "DELETE FROM t WHERE id=4")
	exec(t, c, "ALTER TABLE t ADD COLUMN n INT NOT NULL DEFAULT 4 FIRST")
	want(t, c, []string{"4|400|xx", "4|0|zz"}, "SELECT n, IF(id=0, 400, 0), IF(id=0, 'xx', RIGHT(body, 2)) FROM t WHERE id IN (0) UNION ALL SELECT n, 0, 'zz' FROM t WHERE id=1")

	// More rows than one transaction could rewrite.
	for i := range 6 {
		exec(t, c, "INSERT INTO t VALUES (1, ?, REPEAT('x', 1600000), '')", 10+i)
	}
	exec(t, c, "ALTER TABLE t MODIFY n VARCHAR(10)")
	exec(t, c, "ALTER TABLE t MODIFY n BIGINT")
	want(t, c, []string{"10|9600000"}, "SELECT COUNT(*), SUM(IF(id >= 10, LENGTH(body), 0)) FROM t")
}

// TestTemporaryTableIsPrivate checks that other sessions see nothing of a
// temporary table, and that nothing remains of it.
func TestTemporaryTableIsPrivate(t *testing.T) {
	inside(t)
	c := open(t, true)
	c.SetMaxOpenConns(2)
	ctx := context.Background()
	a, err := c.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	b, err := c.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	for _, s := range []*sql.Conn{a, b} {
		exec(t, s, "CREATE TEMPORARY TABLE x (id INT AUTO_INCREMENT PRIMARY KEY, v INT, KEY v (v))")
	}
	exec(t, a, "INSERT INTO x (v) VALUES (1),(2)")
	exec(t, b, "INSERT INTO x (v) VALUES (3)")
	want(t, a, []string{"1|1", "2|2"}, "SELECT * FROM x")
	want(t, b, []string{"1|3"}, "SELECT * FROM x")
	exec(t, b, "DROP TABLE x")
	fails(t, b, 1146, "SELECT * FROM x")
	a.Raw(func(any) error { return driver.ErrBadConn }) // closes the connection
	for try := 0; ; try++ {
		n, err := db.Orphans()
		if err != nil {
			t.Fatal(err)
		}
		if n == 0 {
			break
		}
		if try == 50 {
			t.Fatalf("%d keys remain", n)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// TestUniqueIndexUnderLoad builds a unique index while others insert rows with
// the same keys. Either the build or the inserts must fail.
func TestUniqueIndexUnderLoad(t *testing.T) {
	c := open(t, false)
	const rounds = 60
	var took time.Duration
	built := 0
	for round := range rounds {
		exec(t, c, "DROP TABLE IF EXISTS t")
		exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, u INT)")
		const n = 2100 // more than are indexed at once
		q := "INSERT INTO t VALUES (0,0)"
		for i := 1; i < n; i++ {
			q += fmt.Sprintf(",(%d,%d)", i*2, i)
		}
		exec(t, c, q)
		delay := took * time.Duration(round) / rounds
		var wg sync.WaitGroup
		wg.Go(func() {
			// This row comes first in the table, and its key last. So it may
			// arrive after the build has passed its place.
			time.Sleep(delay)
			if _, err := c.Exec("INSERT INTO t VALUES (1,?)", n-1); err != nil && !hasCode(err, 1062) {
				t.Error(err)
			}
		})
		start := time.Now()
		_, err := c.Exec("CREATE UNIQUE INDEX u ON t(u)")
		took = max(took, time.Since(start))
		wg.Wait()
		if err == nil {
			built++
			want(t, c, []string{}, "SELECT u FROM t IGNORE INDEX (u) GROUP BY u HAVING COUNT(*) > 1")
		} else if !hasCode(err, 1062) {
			t.Error(err)
		}
		if rows, bad, err := checkTable(db, t.Name(), "t"); err != nil || len(bad) > 0 {
			t.Fatalf("round %d, %d rows: %v %v", round, rows, err, bad)
		}
	}
	if built == 0 || built == rounds {
		t.Errorf("%d of %d indexes built", built, rounds)
	}
}

// TestDDLAndTransactions checks that DDL aborts the transactions that have used
// the same table, and no others.
func TestDDLAndTransactions(t *testing.T) {
	c := open(t, true)
	for _, n := range []string{"a", "b"} {
		exec(t, c, "CREATE TABLE "+n+" (id INT PRIMARY KEY, v INT)")
		exec(t, c, "INSERT INTO "+n+" VALUES (1,1),(2,2)")
	}
	begin := func() *sql.Tx {
		tx, err := c.Begin()
		if err != nil {
			t.Fatal(err)
		}
		return tx
	}
	tx := begin()
	exec(t, tx, "UPDATE a SET v=10 WHERE id=1")
	exec(t, c, "ALTER TABLE b ADD COLUMN w INT")
	exec(t, c, "CREATE TABLE other (id INT)")
	want(t, tx, []string{"1|10"}, "SELECT * FROM a WHERE id=1")
	// This statement starts from the old catalog and moves to a new version.
	exec(t, c, "UPDATE a SET v=20 WHERE id=2")
	exec(t, tx, "UPDATE a SET v=v+1")
	if err := tx.Commit(); err != nil {
		t.Errorf("DDL on another table: %v", err)
	}
	want(t, c, []string{"1|11", "2|21"}, "SELECT * FROM a")

	// A transaction that has to load the catalog first.
	d, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/TestDDLAndTransactions", addr2))
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
	exec(t, d, "CREATE TABLE new1 (id INT)")
	tx = begin()
	exec(t, tx, "UPDATE a SET v=v+0, id=id")
	exec(t, tx, "INSERT INTO a VALUES (3,3)")
	exec(t, d, "CREATE TABLE new2 (id INT)")
	if err := tx.Commit(); err != nil {
		t.Errorf("DDL on another table after one the server had not seen: %v", err)
	}
	exec(t, c, "DELETE FROM a WHERE id=3")

	for _, ddl := range []string{"ALTER TABLE a ADD COLUMN w INT", "RENAME TABLE a TO c, b TO a", "TRUNCATE TABLE a", "DROP TABLE a"} {
		tx = begin()
		exec(t, tx, "INSERT INTO a (id) VALUES (3)")
		exec(t, c, ddl)
		wantCode(t, tx.Commit(), 1213, "commit after "+ddl)
	}
	tx = begin()
	want(t, tx, []string{"1|11|NULL", "2|21|NULL"}, "SELECT * FROM c")
	exec(t, c, "TRUNCATE TABLE c")
	exec(t, c, "INSERT INTO c VALUES (5,5,5)")
	_, err = tx.ExecContext(context.Background(), "INSERT INTO other VALUES (1)")
	if err == nil {
		err = tx.Commit()
	} else {
		tx.Rollback()
	}
	wantCode(t, err, 1213, "commit after reading what was truncated")
	want(t, c, []string{"5|5|5"}, "SELECT * FROM c")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM other")
}

// TestRecursionPerRow runs a recursive WITH that depends on the row of the
// enclosing SELECT, for many rows at the same time.
func TestRecursionPerRow(t *testing.T) {
	conn := open(t, false)
	exec(t, conn, "CREATE TABLE r (a INT)")
	exec(t, conn, "INSERT INTO r VALUES (1), (2), (3), (4), (5), (6), (7), (8)")
	for _, op := range []string{"UNION ALL", "UNION"} {
		for range 200 {
			want(t, conn, []string{"1|10|55", "2|9|54", "3|8|52", "4|7|49", "5|6|45", "6|5|40", "7|4|34", "8|3|27"},
				"SELECT a, (WITH RECURSIVE d AS (SELECT r.a AS n "+op+" SELECT n + 1 FROM d WHERE n < 10) SELECT CONCAT(COUNT(*), '|', SUM(n)) FROM d) FROM r ORDER BY a")
		}
	}
}

// SET TRANSACTION without SESSION is for one transaction. With autocommit that is
// the next statement that uses a table and does not fail.
func TestReadOnlyOnce(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (a INT)")
	exec(t, c, "SET TRANSACTION READ ONLY")
	fails(t, c, 1792, "INSERT INTO t VALUES (1)")
	fails(t, c, 1792, "INSERT INTO t VALUES (2)")
	want(t, c, []string{"1"}, "SELECT 1")
	fails(t, c, 1054, "SELECT nosuch FROM t")
	fails(t, c, 1792, "INSERT INTO t VALUES (3)")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "INSERT INTO t VALUES (4)")
	exec(t, c, "SET SESSION TRANSACTION READ ONLY")
	want(t, c, []string{"4"}, "SELECT a FROM t")
	fails(t, c, 1792, "INSERT INTO t VALUES (5)")
	exec(t, c, "SET SESSION TRANSACTION READ WRITE")
	exec(t, c, "INSERT INTO t VALUES (6)")
}
