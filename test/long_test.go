package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// tooLate is when FoundationDB has forgotten a version.
const tooLate = 6 * time.Second

// longServers starts two servers for a keyspace of their own in which transactions can be
// long, and returns connections to a new schema.
func longServers(t *testing.T) (d *store.DB, one, two *sql.DB) {
	t.Helper()
	keyspace := fmt.Sprintf("long-%d", rand.Uint64())
	if external != "" {
		connect := func() func(schema string) *sql.DB {
			a, _ := launched(t, keyspace, "secret")
			return func(schema string) *sql.DB {
				c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s", a, schema))
				if err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { c.Close() })
				return c
			}
		}
		first := connect()
		second := connect()
		exec(t, first(""), "CREATE DATABASE test")
		exec(t, first(""), "SET GLOBAL fundb_long_transactions = ON")
		time.Sleep(tooLate)
		return nil, first("test"), second("test")
	}
	d = db.Within(keyspace)
	const plugin = "caching_sha2_password"
	if _, err := server.Prepare(d, "root", "secret", plugin, false); err != nil {
		t.Fatal(err)
	}
	connect := func(d *store.DB) func(schema string) *sql.DB {
		l, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		s, err := server.New(d, plugin, nil)
		if err != nil {
			t.Fatal(err)
		}
		s.LoadDirectory = loadDirectory
		go s.Serve(l)
		return func(schema string) *sql.DB {
			c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s", l.Addr(), schema))
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { c.Close() })
			return c
		}
	}
	first, second := connect(d), connect(d.Peer())
	exec(t, first(""), "CREATE DATABASE test")
	exec(t, first(""), "SET GLOBAL fundb_long_transactions = ON")
	time.Sleep(tooLate)
	return d, first("test"), second("test")
}

// session is a connection for one session.
func session(t *testing.T, c *sql.DB) *sql.Conn {
	t.Helper()
	conn, err := c.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { conn.Close() })
	return conn
}

func rowsOf(t *testing.T, q querier, query string) string {
	t.Helper()
	rows, err := q.QueryContext(context.Background(), query)
	if err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	defer rows.Close()
	cols, _ := rows.Columns()
	var out strings.Builder
	for rows.Next() {
		vals, ptrs := make([]sql.NullString, len(cols)), make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		if err := rows.Scan(ptrs...); err != nil {
			t.Fatal(err)
		}
		for _, v := range vals {
			if out.WriteString(v.String); !v.Valid {
				out.WriteString("NULL")
			}
			out.WriteByte('|')
		}
		out.WriteByte('\n')
	}
	if err := rows.Err(); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	return out.String()
}

const longRows = 3000

// pointAt2 is POINT(2, 2) without a reference system, as it is stored.
const pointAt2 = "\x00\x00\x00\x00\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x40\x00\x00\x00\x00\x00\x00\x00\x40"

// accounts makes a table in which writers move amounts about.
func accounts(t *testing.T, c *sql.DB) {
	t.Helper()
	exec(t, c, "CREATE TABLE a (id INT PRIMARY KEY, k INT NOT NULL, amount INT NOT NULL, note VARCHAR(100), body TEXT, p POINT NOT NULL SRID 0, SPATIAL KEY (p), KEY (k), UNIQUE KEY (note), FULLTEXT KEY (body))")
	for from := 0; from < longRows; from += 1000 {
		var b strings.Builder
		for i := from; i < from+1000; i++ {
			fmt.Fprintf(&b, ",(%d,%d,100,'n%d','word%d and more',POINT(%d,%d))", i*10, i%50, i, i%20, i%60, i%7)
		}
		exec(t, c, "INSERT INTO a VALUES "+b.String()[1:])
	}
}

// move changes the table at random until stop is closed; the sum stays the same.
func move(c *sql.DB, stop chan struct{}, done *atomic.Int64) {
	for n := 0; ; n++ {
		select {
		case <-stop:
			return
		default:
		}
		tx, err := c.Begin()
		if err != nil {
			continue
		}
		run := func(q string, args ...any) bool {
			if err == nil {
				_, err = tx.Exec(q, args...)
			}
			return err == nil
		}
		a, b := rand.IntN(longRows)*10, rand.IntN(longRows)*10
		switch rand.IntN(4) {
		case 0: // the row gets another place in each index
			run("UPDATE a SET amount = amount - 7, k = ?, p = POINT(?, 3) WHERE id = ?", rand.IntN(50), rand.IntN(60), a)
			run("UPDATE a SET amount = amount + 7, body = ? WHERE id = ?", fmt.Sprintf("word%d and more", rand.IntN(20)), a)
		case 1:
			var v int
			if err = tx.QueryRow("SELECT amount FROM a WHERE id = ? FOR UPDATE", a).Scan(&v); err == nil && a != b {
				var other int
				if err = tx.QueryRow("SELECT amount FROM a WHERE id = ? FOR UPDATE", b).Scan(&other); err == nil {
					run("DELETE FROM a WHERE id = ?", a)
					run("UPDATE a SET amount = amount + ? WHERE id = ?", v, b)
				}
			}
			if err == sql.ErrNoRows {
				err = nil
			}
		case 2: // a new row, or one that was there before
			run("INSERT IGNORE INTO a VALUES (?, ?, 0, ?, ?, POINT(1, 1))", rand.IntN(longRows)*10+rand.IntN(2), rand.IntN(50), fmt.Sprintf("x%d", rand.Uint64()), "word3 again")
		case 3:
			run("UPDATE a SET note = CONCAT('m', UUID()) WHERE id BETWEEN ? AND ?", a, a+50)
		}
		if err != nil {
			tx.Rollback()
		} else if tx.Commit() == nil {
			done.Add(1)
		}
	}
}

func writers(t *testing.T, list ...*sql.DB) (stop func() int64) {
	ch, done := make(chan struct{}), &atomic.Int64{}
	var wg sync.WaitGroup
	for _, c := range list {
		for range 3 {
			wg.Go(func() { move(c, ch, done) })
		}
	}
	return sync.OnceValue(func() int64 { close(ch); wg.Wait(); return done.Load() })
}

var longQueries = []string{
	"SELECT * FROM a ORDER BY id",
	"SELECT * FROM a ORDER BY id DESC",
	"SELECT * FROM a ORDER BY id DESC LIMIT 17",
	"SELECT * FROM a ORDER BY id LIMIT 13",
	"SELECT id, k FROM a FORCE INDEX (k) ORDER BY k, id",
	"SELECT id, k FROM a FORCE INDEX (k) ORDER BY k DESC, id DESC LIMIT 100",
	"SELECT * FROM a FORCE INDEX (k) WHERE k = 7 ORDER BY id",
	"SELECT COUNT(*) FROM a",
	"SELECT COUNT(*), SUM(amount) FROM a",
	"SELECT k, COUNT(*), SUM(amount) FROM a GROUP BY k ORDER BY k",
	"SELECT id FROM a WHERE MATCH (body) AGAINST ('word3') ORDER BY id",
	"SELECT id, ST_AsText(p) FROM a FORCE INDEX (p) WHERE MBRContains(ST_MakeEnvelope(POINT(0, 2), POINT(9, 4)), p) ORDER BY id",
	"SELECT id FROM a FORCE INDEX (p) ORDER BY ST_Distance(p, POINT(20, 3)), id LIMIT 20",
	"SELECT * FROM a WHERE id IN (0, 10, 500, 777, 1001, 29990)",
	"SELECT * FROM a WHERE note = 'n12'",
	"SELECT x.id, y.id FROM a x JOIN a y ON y.id = x.k * 10 WHERE x.id < 700 ORDER BY x.id",
}

func TestLongReads(t *testing.T) {
	t.Parallel()
	d, one, two := longServers(t)
	accounts(t, one)
	stop := writers(t, one, two)
	defer stop()
	time.Sleep(time.Second)
	for _, c := range []*sql.DB{one, two} {
		s := session(t, c)
		exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
		want := make([]string, len(longQueries))
		for i, q := range longQueries {
			want[i] = rowsOf(t, s, q)
		}
		if !strings.Contains(want[8], fmt.Sprintf("|%d|", longRows*100)) {
			t.Errorf("sum: %s", want[8])
		}
		time.Sleep(tooLate)
		for round := range 3 {
			for i, q := range longQueries {
				if got := rowsOf(t, s, q); got != want[i] {
					t.Errorf("round %d, %s: %d bytes, want %d", round, q, len(got), len(want[i]))
				}
			}
			time.Sleep(time.Second)
		}
		// With changes of its own, which others see at the end.
		exec(t, s, "SAVEPOINT before")
		exec(t, s, "INSERT INTO a VALUES (-5, 7, 0, 'own', 'word3 own', POINT(2, 2))")
		exec(t, s, "UPDATE a SET k = 8 WHERE id = -5")
		if got := rowsOf(t, s, "SELECT * FROM a ORDER BY id"); got != "-5|8|0|own|word3 own|"+pointAt2+"|\n"+want[0] {
			t.Error("own rows are not right")
		}
		if got := rowsOf(t, s, "SELECT id, k FROM a FORCE INDEX (k) WHERE k = 8 AND id < 0"); got != "-5|8|\n" {
			t.Errorf("own index entry: %s", got)
		}
		exec(t, s, "ROLLBACK TO SAVEPOINT before")
		if got := rowsOf(t, s, longQueries[0]); got != want[0] {
			t.Error("rows after ROLLBACK TO SAVEPOINT")
		}
		exec(t, s, "COMMIT")
	}
	if n := stop(); n < 100 {
		t.Errorf("only %d transactions have changed anything", n)
	}
	check(t, d, "test")
}

// TestLongStatements has single statements that take longer than FoundationDB allows.
func TestLongStatements(t *testing.T) {
	t.Parallel()
	d, one, two := longServers(t)
	accounts(t, one)
	exec(t, one, "CREATE TABLE b (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
	exec(t, one, "INSERT INTO b SELECT id, 0 FROM a WHERE id < 8000")
	exec(t, one, "CREATE TABLE c (id INT PRIMARY KEY, v INT)")
	stop := writers(t, one, two)
	defer stop()
	began := time.Now()
	defer func() {
		if took := time.Since(began); took < tooLate {
			t.Errorf("the statements took only %s", took)
		}
	}()
	var wg sync.WaitGroup
	wg.Go(func() {
		s := session(t, two)
		if got, want := rowsOf(t, s, "SELECT SUM(amount) FROM a WHERE SLEEP(0.003) = 0"), fmt.Sprintf("%d|\n", longRows*100); got != want {
			t.Errorf("a long SELECT: %s", got)
		}
	})
	wg.Go(func() {
		affected(t, session(t, one), 800, "UPDATE b SET v = v + 1 WHERE SLEEP(0.01) = 0")
		affected(t, session(t, two), 800, "UPDATE b SET v = v + 1")
	})
	wg.Go(func() {
		s := session(t, two)
		exec(t, s, "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED") // else the rows in a must stay as they are
		if n, _ := exec(t, s, "INSERT INTO c SELECT id, amount FROM a WHERE SLEEP(0.003) = 0").RowsAffected(); n < longRows/2 {
			t.Errorf("%d rows inserted", n)
		}
		if got, want := rowsOf(t, two, "SELECT SUM(v) FROM c"), fmt.Sprintf("%d|\n", longRows*100); got != want {
			t.Errorf("a long INSERT ... SELECT: %s", got)
		}
	})
	wg.Wait()
	if got := rowsOf(t, one, "SELECT MIN(v), MAX(v), COUNT(*) FROM b"); got != "2|2|800|\n" {
		t.Errorf("after a long UPDATE: %s", got)
	}
	stop()
	check(t, d, "test")
}

// TestLongConflicts has transactions rely on what they have read or changed long ago.
func TestLongConflicts(t *testing.T) {
	t.Parallel()
	d, one, two := longServers(t)
	exec(t, one, "CREATE TABLE a (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
	exec(t, one, "INSERT INTO a VALUES (1,1),(2,2),(3,3),(10,10),(20,20)")
	cases := []struct {
		name, level   string
		before, other string // other is what somebody else does at the end of the wait
		after         string
		fails         bool
		want          string
	}{
		{"idle", "REPEATABLE READ", "UPDATE a SET v = v + 100 WHERE id = 1", "UPDATE a SET v = 5 WHERE id = 20", "UPDATE a SET v = v + 100 WHERE id = 2", false, "1|101|\n2|102|\n3|3|\n10|10|\n20|5|\n"},
		{"changed", "REPEATABLE READ", "UPDATE a SET v = v + 100 WHERE id = 1", "UPDATE a SET v = 50 WHERE id = 1", "UPDATE a SET v = v + 100 WHERE id = 2", true, "1|50|\n2|2|\n3|3|\n10|10|\n20|20|\n"},
		{"locked", "REPEATABLE READ", "SELECT * FROM a WHERE id = 1 FOR UPDATE", "UPDATE a SET v = 50 WHERE id = 1", "UPDATE a SET v = v + 100 WHERE id = 2", true, "1|50|\n2|2|\n3|3|\n10|10|\n20|20|\n"},
		{"range", "SERIALIZABLE", "SELECT * FROM a WHERE v BETWEEN 1 AND 15", "INSERT INTO a VALUES (12, 12)", "UPDATE a SET v = v + 100 WHERE id = 2", true, "1|1|\n2|2|\n3|3|\n10|10|\n12|12|\n20|20|\n"},
		{"beside", "SERIALIZABLE", "SELECT * FROM a WHERE v BETWEEN 1 AND 15", "INSERT INTO a VALUES (16, 16)", "UPDATE a SET v = v + 100 WHERE id = 2", false, "1|1|\n2|102|\n3|3|\n10|10|\n16|16|\n20|20|\n"},
		{"guard", "REPEATABLE READ", "SELECT * FROM a WHERE id = 1 FOR UPDATE", "BEGIN; SELECT * FROM a WHERE id = 1 FOR UPDATE; UPDATE a SET v = 77 WHERE id = 3; COMMIT", "UPDATE a SET v = v + 100 WHERE id = 2", true, "1|1|\n2|2|\n3|77|\n10|10|\n20|20|\n"},
		{"latest", "REPEATABLE READ", "SELECT * FROM a WHERE id = 1", "UPDATE a SET v = 50 WHERE id = 1", "UPDATE a SET v = v + 100 WHERE id = 1", false, "1|150|\n2|2|\n3|3|\n10|10|\n20|20|\n"},
		{"committed", "READ COMMITTED", "SELECT * FROM a WHERE id = 1", "UPDATE a SET v = 50 WHERE id = 1", "UPDATE a SET v = v + 100 WHERE id = 1", false, "1|150|\n2|2|\n3|3|\n10|10|\n20|20|\n"},
	}
	for i := range cases {
		exec(t, one, fmt.Sprintf("CREATE TABLE a%d LIKE a", i))
		exec(t, one, fmt.Sprintf("INSERT INTO a%d SELECT * FROM a", i))
	}
	var wg sync.WaitGroup
	for i, x := range cases {
		wg.Go(func() {
			in := func(q string) string {
				return strings.NewReplacer("FROM a ", fmt.Sprintf("FROM a%d ", i), "UPDATE a ", fmt.Sprintf("UPDATE a%d ", i), "INTO a ", fmt.Sprintf("INTO a%d ", i)).Replace(q)
			}
			s, o := session(t, one), session(t, two)
			exec(t, s, "SET SESSION TRANSACTION ISOLATION LEVEL "+x.level)
			exec(t, s, "BEGIN")
			exec(t, s, in(x.before))
			time.Sleep(tooLate)
			for _, q := range strings.Split(x.other, "; ") {
				exec(t, o, in(q))
			}
			_, err := s.ExecContext(context.Background(), in(x.after))
			if err == nil {
				_, err = s.ExecContext(context.Background(), "COMMIT")
			}
			if x.fails {
				wantCode(t, err, 1213, x.name)
			} else if err != nil {
				t.Errorf("%s: %v", x.name, err)
			}
			if got := rowsOf(t, one, in("SELECT * FROM a ORDER BY id")); got != x.want {
				t.Errorf("%s: %s, want %s", x.name, got, x.want)
			}
		})
	}
	wg.Wait()
	check(t, d, "test")
}

// TestLongDefinitions changes tables while transactions read them as they were.
func TestLongDefinitions(t *testing.T) {
	t.Parallel()
	_, one, two := longServers(t)
	for _, n := range []string{"dropped", "altered", "indexed", "unindexed", "truncated", "rebuilt", "same"} {
		exec(t, one, "CREATE TABLE "+n+" (id INT PRIMARY KEY, v INT, KEY (v))")
		exec(t, one, "INSERT INTO "+n+" VALUES (1, 10), (2, 20)")
	}
	reads, fresh, temps := session(t, one), session(t, one), session(t, one)
	tables := []string{"dropped", "altered", "indexed", "unindexed", "truncated", "rebuilt", "same"}
	for _, s := range []*sql.Conn{reads, fresh, temps} {
		exec(t, s, "CREATE TEMPORARY TABLE own (id INT PRIMARY KEY, v INT)")
		exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	}
	for _, n := range tables {
		rowsOf(t, reads, "SELECT * FROM "+n)
	}
	exec(t, temps, "INSERT INTO own VALUES (1, 1)")
	exec(t, two, "DROP TABLE dropped")
	exec(t, two, "ALTER TABLE altered ADD COLUMN w INT DEFAULT 5")
	exec(t, two, "UPDATE altered SET v = v + 1")
	exec(t, two, "ALTER TABLE indexed ADD COLUMN w INT DEFAULT 5, ADD KEY (w)")
	exec(t, two, "ALTER TABLE unindexed DROP KEY v")
	exec(t, two, "TRUNCATE TABLE truncated")
	exec(t, two, "ALTER TABLE rebuilt MODIFY v BIGINT, DROP PRIMARY KEY, ADD PRIMARY KEY (v)")
	exec(t, two, "UPDATE same SET v = v + 1")
	exec(t, two, "CREATE TABLE added (id INT PRIMARY KEY)")
	exec(t, two, "INSERT INTO added VALUES (1)")
	time.Sleep(tooLate)
	const as = "1|10|\n2|20|\n"
	either := func(s *sql.Conn, q, want string) {
		t.Helper()
		rows, err := s.QueryContext(context.Background(), q)
		if err != nil {
			wantCode(t, err, 1412, q)
			return
		}
		rows.Close()
		if got := rowsOf(t, s, q); got != want {
			t.Errorf("%s: %q", q, got)
		}
	}
	for _, s := range []*sql.Conn{reads, fresh, temps} {
		if got := rowsOf(t, s, "SELECT id, v FROM same FORCE INDEX (v) ORDER BY v"); got != as {
			t.Errorf("a table that has only got other rows: %q", got)
		}
		if s == temps {
			break // it could not change anything after this
		}
		for _, n := range tables {
			either(s, "SELECT * FROM "+n+" ORDER BY id", as)
			either(s, "SELECT id, v FROM "+n+" FORCE INDEX (v) ORDER BY v", as)
		}
		if _, err := s.QueryContext(context.Background(), "SELECT * FROM added"); err == nil {
			t.Error("a table that did not exist can be read")
		}
	}
	// A new version comes along with the first change.
	exec(t, temps, "UPDATE own SET v = 2")
	if got := rowsOf(t, temps, "SELECT * FROM own"); got != "1|2|\n" {
		t.Errorf("temporary table: %q", got)
	}
	for _, n := range []string{"altered", "indexed", "unindexed", "truncated", "rebuilt", "added"} {
		if _, err := temps.QueryContext(context.Background(), "SELECT * FROM "+n); err == nil {
			t.Errorf("%s: the snapshot shows a table that has changed", n)
		} else {
			wantCode(t, err, 1412, n)
		}
	}
	if got := rowsOf(t, temps, "SELECT * FROM same"); got != as {
		t.Errorf("the snapshot after a change: %q", got)
	}
	for _, s := range []*sql.Conn{reads, fresh, temps} {
		exec(t, s, "COMMIT")
	}
	if got := rowsOf(t, reads, "SELECT * FROM altered"); got != "1|11|5|\n2|21|5|\n" {
		t.Errorf("after the end: %q", got)
	}
}

// TestLongSwitch turns the option off and on, and has servers forget what is too old.
func TestLongSwitch(t *testing.T) {
	inside(t)
	d, one, two := longServers(t)
	exec(t, one, "CREATE TABLE a (id INT PRIMARY KEY, v VARCHAR(1000))")
	exec(t, one, "INSERT INTO a VALUES (1, 'old'), (2, 'old')")
	entries := func() int {
		t.Helper()
		n, err := d.PastKeys()
		if err != nil {
			t.Fatal(err)
		}
		return n
	}
	if entries() == 0 {
		t.Error("there is no history")
	}
	s := session(t, one)
	exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	exec(t, two, "UPDATE a SET v = 'new'")
	// The server keeps what the transaction needs, the caretakers remove the rest.
	time.Sleep(3 * tooLate)
	if err := d.TrimPast(); err != nil {
		t.Fatal(err)
	}
	if got := rowsOf(t, s, "SELECT * FROM a"); got != "1|old|\n2|old|\n" {
		t.Errorf("a transaction for which the history was kept: %q", got)
	}
	l, err := d.LongState()
	if err != nil || !l.On || l.Oldest < 2*tooLate || l.Reach < l.Oldest {
		t.Errorf("state: %+v %v", l, err)
	}
	exec(t, s, "COMMIT")
	time.Sleep(3 * tooLate)
	if err := d.TrimPast(); err != nil {
		t.Fatal(err)
	}
	if n := entries(); n != 0 {
		t.Errorf("%d entries that nobody needs", n)
	}

	// Too much of it.
	exec(t, one, "SET GLOBAL fundb_long_transactions_max_history = 1048576")
	exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	exec(t, two, "INSERT INTO a WITH RECURSIVE n AS (SELECT 10 i UNION ALL SELECT i+1 FROM n WHERE i < 900) SELECT i, REPEAT('x', 1000) FROM n")
	for i := range 10 {
		exec(t, two, "UPDATE a SET v = REPEAT(?, 1000)", string(rune('a'+i)))
	}
	for i := 0; ; i++ {
		if err := d.TrimPast(); err != nil {
			t.Fatal(err)
		}
		_, err := s.ExecContext(context.Background(), "SELECT * FROM a")
		if err != nil {
			wantCode(t, err, 1213, "too much history")
			if !strings.Contains(err.Error(), "fundb_long_transactions_max_history") {
				t.Error(err)
			}
			break
		}
		if i == 30 {
			t.Fatal("the limit of the history does not count")
		}
		time.Sleep(time.Second)
	}

	exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	exec(t, one, "SET GLOBAL fundb_long_transactions = OFF")
	if got := rowsOf(t, one, "SELECT @@fundb_long_transactions, @@global.fundb_long_transactions_max_history"); got != "0|1048576|\n" {
		t.Errorf("settings: %s", got)
	}
	time.Sleep(tooLate)
	_, err = s.ExecContext(context.Background(), "SELECT * FROM a")
	wantCode(t, err, 1213, "after the option was turned off")
	if err := d.TrimPast(); err != nil {
		t.Fatal(err)
	}
	if n := entries(); n != 0 {
		t.Errorf("%d entries although it is off", n)
	}
}

func init() {
	// Parts of two seconds instead of a minute, so that tests see several of them.
	fdb.PastBits, store.KeptPast = 21, 5_000_000
}
