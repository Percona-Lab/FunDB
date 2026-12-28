// Package test runs FunDB end to end over the MySQL protocol. It needs a
// FoundationDB cluster; scripts/with-cluster.sh provides one.
package test

import (
	"context"
	"crypto/rand"
	"crypto/rsa"
	"database/sql"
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

	proto "github.com/go-mysql-org/go-mysql/server"
	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/server"
	fsql "github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

var (
	addr string
	db   *store.DB
)

func TestMain(m *testing.M) {
	if os.Getenv("FDB_CLUSTER_FILE") == "" {
		fmt.Println("no FDB_CLUSTER_FILE; run through scripts/with-cluster.sh")
		os.Exit(1)
	}
	must := func(err error) {
		if err != nil {
			panic(err)
		}
	}
	var err error
	db, err = store.Open(store.Options{Keyspace: fmt.Sprintf("test-%d", time.Now().UnixNano())})
	must(err)
	rsaKey, err := rsa.GenerateKey(rand.Reader, 2048)
	must(err)
	auth := proto.NewInMemoryAuthenticationHandler("caching_sha2_password")
	must(auth.AddUser("root", "secret"))
	l, err := net.Listen("tcp", "127.0.0.1:0")
	must(err)
	addr = l.Addr().String()
	go (&server.Server{DB: db, Auth: auth,
		Protocol: proto.NewServer(fsql.Version, 255, "caching_sha2_password", rsaKey, nil)}).Serve(l)
	os.Exit(m.Run())
}

// open connects to a fresh database. text selects the text protocol.
func open(t *testing.T, text bool) *sql.DB {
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
		check(t, name)
	})
	return c
}

// check verifies the indexes of every table in a schema after a test.
func check(t *testing.T, schema string) {
	t.Helper()
	c := db.CachedCatalog()
	if c == nil || c.Schemas[schema] == nil {
		return
	}
	for table := range c.Schemas[schema].Tables {
		if _, bad, err := db.CheckTable(schema, table); err != nil || len(bad) > 0 {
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

func wantCode(t *testing.T, err error, code uint16, what string) {
	t.Helper()
	var my *mysql.MySQLError
	if !errors.As(err, &my) || my.Number != code {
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

	// Of two transactions changing one row, the second to commit fails.
	a, b := begin(), begin()
	exec(t, a, "UPDATE t SET v=v+1 WHERE id=1")
	exec(t, b, "UPDATE t SET v=v+1 WHERE id=1")
	if err := a.Commit(); err != nil {
		t.Fatal(err)
	}
	wantCode(t, b.Commit(), 1213, "conflicting commit")
	want(t, c, []string{"13"}, "SELECT v FROM t WHERE id=1")

	// FOR UPDATE protects a row that is only read.
	a, b = begin(), begin()
	want(t, a, []string{"20"}, "SELECT v FROM t WHERE id=2 FOR UPDATE")
	exec(t, a, "UPDATE t SET v=1 WHERE id=1")
	exec(t, b, "UPDATE t SET v=21 WHERE id=2")
	if err := b.Commit(); err != nil {
		t.Fatal(err)
	}
	wantCode(t, a.Commit(), 1213, "commit after a locked row changed")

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
	c := open(t, true)
	c.SetMaxOpenConns(1)
	want(t, c, []string{fsql.Version}, "SELECT VERSION()")
	want(t, c, []string{"1|TestSession"}, "SELECT 1, DATABASE()")
	exec(t, c, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	want(t, c, []string{"t"}, "SHOW TABLES")
	want(t, c, []string{"autocommit|1"}, "SHOW VARIABLES LIKE 'autoc%'")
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
		"SELECT AVG(v) FROM t", "SELECT v, COUNT(*) FROM t GROUP BY v", "SELECT SUM(s) FROM t",
		"SELECT COUNT(DISTINCT v) FROM t", "SELECT v+1 FROM t", "SELECT * FROM t ORDER BY v+1", "SELECT id, SUM(v) FROM t",
		"SELECT * FROM t WHERE s='a'", "SELECT * FROM t WHERE id=1 OR id=2", "SELECT * FROM t WHERE id IN (1,2)",
		"SELECT * FROM t a, t b", "REPLACE INTO t VALUES (1,1,'')", "INSERT IGNORE INTO t VALUES (1,1,'')",
		"INSERT INTO t VALUES (1,1,'') ON DUPLICATE KEY UPDATE v=1", "UPDATE t SET id=2 WHERE id=1",
		"INSERT INTO t VALUES (1,1.5,'')", "SELECT * FROM t FOR UPDATE SKIP LOCKED",
		"CREATE TABLE x (id INT PRIMARY KEY, d DATETIME)", "CREATE TABLE x (id CHAR(5) PRIMARY KEY)",
		"CREATE TABLE x (id INT PRIMARY KEY) CHARSET=latin1", "ALTER TABLE t ADD COLUMN z INT",
		"SET sql_mode=''", "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED", "TRUNCATE TABLE t",
		"SELECT 1; SELECT 2", "SAVEPOINT a",
	} {
		fails(t, c, 1235, q)
	}
	fails(t, c, 1064, "SELEC 1")
	fails(t, c, 1173, "CREATE TABLE x (v INT)")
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
