package test

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"github.com/Percona-Lab/FunDB/internal/store"
	"github.com/Percona-Lab/FunDB/test/coordinator"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// xaScenarios are about what others see of a prepared transaction.
var xaScenarios = map[string][]step{
	"row": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"b", "SELECT * FROM t WHERE id=2 FOR UPDATE", false},
		{"b", "UPDATE t SET v=v*2 WHERE id=1", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"row after a rollback": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "DELETE FROM t WHERE id=2", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "DELETE FROM t WHERE id=1", true},
		{"c", "XA ROLLBACK 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"nowait": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "INSERT INTO t VALUES (9,90,9)", false},
		{"a", "SELECT * FROM t WHERE id=3 FOR UPDATE", false},
		{"a", "SELECT * FROM t WHERE id=4 FOR SHARE", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR UPDATE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR SHARE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id=3 FOR UPDATE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id=4 FOR UPDATE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id=4 FOR SHARE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id=9 FOR UPDATE NOWAIT", false},
		{"b", "SELECT * FROM t WHERE id<=4 ORDER BY id FOR UPDATE SKIP LOCKED", false},
		{"b", "SELECT * FROM t WHERE id<=3 ORDER BY id FOR SHARE SKIP LOCKED", false},
		{"b", "COMMIT", false},
		{"b", "XA ROLLBACK 'x'", false},
		{"b", "SELECT * FROM t WHERE id<=9 ORDER BY id FOR UPDATE SKIP LOCKED", false},
	},
	"timeout": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "INSERT INTO t VALUES (9,90,9)", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SET innodb_lock_wait_timeout=1", false},
		{"b", "UPDATE t SET v=0 WHERE id=1", false},
		{"b", "UPDATE t SET v=0 WHERE id=2", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"b", "COMMIT", false},
		{"b", "DELETE FROM t WHERE id=1", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR UPDATE", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR SHARE", false},
		{"b", "COMMIT", false},
		{"b", "INSERT INTO t VALUES (9,1,1)", false},
		{"b", "INSERT INTO t VALUES (1,1,1)", false},
		{"b", "COMMIT", false},
		{"b", "REPLACE INTO t VALUES (1,1,1)", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"b", "COMMIT", false},
		{"b", "XA COMMIT 'x'", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"insert": {
		{"a", "XA START 'x'", false},
		{"a", "INSERT INTO t VALUES (9,90,9)", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO t VALUES (9,1,1)", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "SELECT * FROM t WHERE id=9 FOR UPDATE", false},
	},
	"delete": {
		{"a", "XA START 'x'", false},
		{"a", "DELETE FROM t WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO t VALUES (1,1,1)", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"locked row": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "SELECT * FROM t WHERE id=1 FOR UPDATE", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SELECT * FROM t WHERE id=1", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR UPDATE", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
	},
	"shared row": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "SELECT * FROM t WHERE id=1 FOR SHARE", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR SHARE", false},
		{"b", "UPDATE t SET v=5 WHERE id=1", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
	},
	"serializable": {
		{"a", "SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE", false},
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "SELECT * FROM t FORCE INDEX (PRIMARY) WHERE id > 2", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "UPDATE t SET v=5 WHERE id=1", false},
		{"b", "INSERT INTO t VALUES (9,1,1)", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
	},
	"foreign key": {
		{"a", "DROP TABLE IF EXISTS kid, p", false},
		{"a", "CREATE TABLE p (id INT PRIMARY KEY)", false},
		{"a", "CREATE TABLE kid (id INT PRIMARY KEY, p INT, FOREIGN KEY (p) REFERENCES p (id))", false},
		{"a", "INSERT INTO p VALUES (1),(2)", false},
		{"a", "COMMIT", false},
		{"a", "XA START 'x'", false},
		{"a", "INSERT INTO kid VALUES (1,1)", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO kid VALUES (2,1)", false},
		{"b", "DELETE FROM p WHERE id=2", false},
		{"b", "COMMIT", false},
		{"b", "DELETE FROM p WHERE id=1", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "XA START 'x'", false},
		{"a", "INSERT INTO p VALUES (3)", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO kid VALUES (3,3)", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM kid ORDER BY id", false},
		{"b", "DROP TABLE kid, p", false},
	},
	"unique key": {
		{"a", "DROP TABLE IF EXISTS u", false},
		{"a", "CREATE TABLE u (id INT PRIMARY KEY, a INT UNIQUE)", false},
		{"a", "INSERT INTO u VALUES (1,1),(2,2)", false},
		{"a", "COMMIT", false},
		{"a", "XA START 'x'", false},
		{"a", "INSERT INTO u VALUES (3,3)", false},
		{"a", "UPDATE u SET a=10 WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO u VALUES (5,5)", false},
		{"b", "INSERT INTO u VALUES (4,3)", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "INSERT INTO u VALUES (6,1)", false},
		{"b", "INSERT INTO u VALUES (7,10)", false},
		{"b", "COMMIT", false},
		{"a", "XA START 'x'", false},
		{"a", "UPDATE u SET a=11 WHERE id=2", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "INSERT INTO u VALUES (8,2)", true},
		{"c", "XA ROLLBACK 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM u ORDER BY id", false},
		{"b", "DROP TABLE u", false},
	},
	"ddl": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "SET lock_wait_timeout=1", false},
		{"b", "ALTER TABLE t ADD x INT", false},
		{"b", "DROP TABLE t", false},
		{"b", "TRUNCATE TABLE t", false},
		{"b", "SET lock_wait_timeout=100", false},
		{"b", "ALTER TABLE t ADD x INT", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"two of them": {
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"a", "XA START 'y'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "XA END 'y'", false},
		{"a", "XA PREPARE 'y'", false},
		{"b", "UPDATE t SET v=v+1", true},
		{"c", "XA COMMIT 'y'", false},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"trigger": {
		{"a", "DROP TABLE IF EXISTS log", false},
		{"a", "CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, v INT)", false},
		{"a", "CREATE TRIGGER tr AFTER UPDATE ON t FOR EACH ROW INSERT INTO log (v) VALUES (NEW.v)", false},
		{"a", "XA START 'x'", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "XA END 'x'", false},
		{"a", "XA PREPARE 'x'", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", true},
		{"c", "XA COMMIT 'x'", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT v FROM log ORDER BY id", false},
		{"b", "DROP TABLE log", false},
	},
}

// unloggedMySQL is mysqlForTest without the binary log: a replica that another test makes
// meanwhile would get an XA COMMIT without its XA PREPARE.
func unloggedMySQL(t *testing.T, schema string) *sql.DB {
	mysqlForTest(t, schema)
	d, err := sql.Open("mysql", os.Getenv("MYSQL_DSN")+schema+"?sql_log_bin=0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { d.Close() })
	return d
}

func playXA(t *testing.T, at func(string) *sql.DB, c *sql.DB) {
	if os.Getenv("MYSQL_DSN") == "" {
		t.Skip("MYSQL_DSN is not set")
	}
	schema := scratch("fundb_xa")
	m := unloggedMySQL(t, schema)
	for name, list := range xaScenarios {
		steps := slices.Clone(list)
		for i := range steps { // the XIDs of all tests of a MySQL server have to differ
			steps[i].query = strings.NewReplacer("'x'", "'x"+schema+"'", "'y'", "'y"+schema+"'").Replace(steps[i].query)
		}
		t.Run(name, func(t *testing.T) {
			fillLocks(t, c)
			fillLocks(t, m)
			defer func() {
				for _, x := range []string{"x", "y"} {
					m.Exec("XA ROLLBACK '" + x + schema + "'")
				}
			}()
			got, expected := playOn(t, at, steps), play(t, m, steps)
			for i := range got {
				if got[i] != strings.ReplaceAll(expected[i], "`"+schema+"`", "`t`") {
					t.Errorf("FunDB %s\nMySQL %s", got[i], expected[i])
				}
			}
			want(t, c, []string{}, "XA RECOVER")
		})
	}
}

// TestXAAgainstMySQL runs the scenarios with each session on another server, in all lock modes.
func TestXAAgainstMySQL(t *testing.T) {
	for _, mode := range []string{"PESSIMISTIC", "LOCAL", "OPTIMISTIC"} {
		t.Run(mode, func(t *testing.T) {
			servers, _ := peerServers(t, 3, mode)
			playXA(t, func(session string) *sql.DB { return servers[int(session[0]-'a')%3] }, servers[0])
		})
	}
}

// prepare runs statements in an XA transaction of a session of its own and prepares it.
func prepare(t *testing.T, c *sql.DB, xid string, queries ...string) {
	t.Helper()
	s := session(t, c)
	exec(t, s, "XA START "+xid)
	for _, q := range queries {
		exec(t, s, q)
	}
	exec(t, s, "XA END "+xid)
	exec(t, s, "XA PREPARE "+xid)
}

// nothingLeft fails if there is anything of a prepared transaction in the database.
func nothingLeft(t *testing.T, d *store.DB) {
	t.Helper()
	if d == nil {
		return
	}
	if n, err := d.PreparedKeys(); err != nil || n > 0 {
		t.Errorf("%d keys of prepared transactions are left: %v", n, err)
	}
}

// TestXALeftAlone has all servers that knew about prepared transactions go, and others
// finish them.
func TestXALeftAlone(t *testing.T) {
	c := newCluster(t, 1)
	a := c.conns[0]
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v INT, u VARCHAR(20) UNIQUE, KEY (v))")
	exec(t, a, "INSERT INTO d.t (v, u) VALUES (1,'a'),(2,'b'),(3,'c')")
	prepare(t, a, "'one'", "UPDATE d.t SET v=v+10 WHERE id=1", "INSERT INTO d.t (v,u) VALUES (4,'d')", "DELETE FROM d.t WHERE id=3")
	prepare(t, a, "'two','x',9", "UPDATE d.t SET v=v+10 WHERE id=2")
	prepare(t, a, "'read'", "SELECT * FROM d.t WHERE id=77 LOCK IN SHARE MODE")
	c.stops[0]()
	a.Close()
	time.Sleep(6 * time.Second) // as long as a transaction of FoundationDB can live
	b := c.start(t)
	s := session(t, b)
	exec(t, s, "SET innodb_lock_wait_timeout=1")
	want(t, s, []string{"1|3|0|one", "9|3|1|twox", "1|4|0|read"}, "XA RECOVER")
	want(t, s, []string{"1|1|a", "2|2|b", "3|3|c"}, "SELECT * FROM d.t ORDER BY id")
	for _, q := range []string{"UPDATE d.t SET v=0 WHERE id=1", "INSERT INTO d.t (v,u) VALUES (1,'d')", "INSERT INTO d.t (v,u) VALUES (1,'c')", "DELETE FROM d.t", "UPDATE d.t SET v=0 WHERE v=2"} {
		fails(t, s, 1205, q)
	}
	fails(t, s, 1205, "INSERT INTO d.t VALUES (77,7,'g')")
	fails(t, s, 1397, "XA COMMIT 'two'")
	fails(t, s, 1397, "XA COMMIT 'two','x',8")
	exec(t, s, "XA ROLLBACK 'read'")
	exec(t, s, "XA COMMIT 'one'")
	fails(t, s, 1397, "XA COMMIT 'one'")
	exec(t, s, "XA ROLLBACK 'two','x',9")
	want(t, s, []string{"1|11|a", "2|2|b", "4|4|d"}, "SELECT * FROM d.t ORDER BY id")
	affected(t, s, 1, "INSERT INTO d.t (v,u) VALUES (5,'c')")
	nothingLeft(t, c.db)
	check(t, c.db, "d")
}

// TestXARollsBack checks what becomes of a transaction that cannot be prepared.
func TestXARollsBack(t *testing.T) {
	for _, mode := range []string{"PESSIMISTIC", "OPTIMISTIC"} {
		t.Run(mode, func(t *testing.T) {
			c := open(t, false)
			fillLocks(t, c)
			a, b := session(t, c), session(t, c)
			for _, s := range []querier{a, b} {
				exec(t, s, "SET fundb_lock_mode='"+mode+"'")
			}
			exec(t, a, "XA START 'x'")
			exec(t, a, "INSERT INTO t SELECT 100, SUM(v), 0 FROM t WHERE id < 10 FOR UPDATE")
			if mode == "OPTIMISTIC" {
				exec(t, b, "INSERT INTO t VALUES (7,7,7)")
				exec(t, a, "XA END 'x'")
				fails(t, a, 1614, "XA PREPARE 'x'")
				fails(t, a, 1397, "XA ROLLBACK 'x'")
				want(t, a, []string{"5"}, "SELECT COUNT(*) FROM t")
			} else {
				exec(t, a, "XA END 'x'")
				exec(t, a, "XA PREPARE 'x'")
				exec(t, a, "XA ROLLBACK 'x'")
			}
			// A deadlock ends the transaction, but not the state of the session.
			exec(t, a, "XA START 'y'")
			exec(t, a, "UPDATE t SET v=v+1 WHERE id=1")
			exec(t, b, "BEGIN")
			exec(t, b, "UPDATE t SET v=v+1 WHERE id=2")
			if mode == "PESSIMISTIC" {
				done := make(chan error)
				go func() { _, err := b.ExecContext(t.Context(), "UPDATE t SET v=v+1 WHERE id=1"); done <- err }()
				time.Sleep(200 * time.Millisecond)
				_, err := a.ExecContext(t.Context(), "UPDATE t SET v=v+1 WHERE id=2")
				if hasCode(err, 1213) { // else the other one was chosen
					exec(t, a, "INSERT INTO t VALUES (50,50,50)")
					fails(t, a, 1399, "COMMIT")
					fails(t, a, 1614, "XA END 'y'")
					fails(t, a, 1399, "XA PREPARE 'y'")
					fails(t, a, 1399, "XA START 'z'")
					exec(t, a, "XA ROLLBACK 'y'")
				} else {
					t.Log("the ordinary transaction was chosen")
					exec(t, a, "XA END 'y'")
					exec(t, a, "XA COMMIT 'y' ONE PHASE")
				}
				if err := <-done; err != nil && !hasCode(err, 1213) {
					t.Error(err)
				}
				exec(t, b, "COMMIT")
				want(t, a, []string{"0"}, "SELECT COUNT(*) FROM t WHERE id=50")
			}
			nothingLeft(t, db)
		})
	}
}

// transferXA has a coordinator that breaks off again and again move money between banks.
func transferXA(t *testing.T, long time.Duration, banks ...*coordinator.Bank) {
	t.Helper()
	log := filepath.Join(t.TempDir(), "log")
	for i, b := range banks {
		b.Name = fmt.Sprint("bank ", i+1)
		if err := b.Create(10); err != nil {
			t.Fatal(err)
		}
	}
	for incarnation := range 3 {
		c := &coordinator.Coordinator{Banks: banks, Accounts: 10, ID: fmt.Sprint(t.Name(), incarnation), Log: log, Crash: 0.004}
		if err := c.Open(); err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithTimeout(t.Context(), long/3)
		c.Run(ctx, 8, func(err error) { t.Error(err) })
		cancel()
		if incarnation == 2 {
			if err := c.Recover(t.Context(), func(string) bool { return true }); err != nil {
				t.Error(err)
			}
			if err := c.Check(t.Context()); err != nil {
				t.Error(err)
			}
		}
		t.Logf("%d transfers, %d failed, %d broken off, %d branches recovered", c.Done.Load(), c.Failed.Load(), c.Crashed.Load(), c.Recovered.Load())
		if c.Done.Load() == 0 {
			t.Error("no transfer was made")
		}
		c.Close()
	}
}

// bankOf returns a schema of a FunDB instance with several servers in a lock mode.
func bankOf(t *testing.T, mode string) (*coordinator.Bank, *store.DB) {
	servers, stores := peerServers(t, 2, mode)
	return &coordinator.Bank{Servers: servers}, stores[0]
}

// TestXATransfers moves money between two instances of FunDB, and between FunDB and MySQL.
func TestXATransfers(t *testing.T) {
	for _, mode := range []string{"PESSIMISTIC", "LOCAL", "OPTIMISTIC"} {
		t.Run(mode, func(t *testing.T) {
			t.Parallel()
			a, d := bankOf(t, mode)
			b, e := bankOf(t, mode)
			transferXA(t, 12*time.Second, a, b)
			for _, d := range []*store.DB{d, e} {
				nothingLeft(t, d)
				check(t, d, "t")
			}
		})
	}
	t.Run("MySQL", func(t *testing.T) {
		t.Parallel()
		m := unloggedMySQL(t, scratch("fundb_xa_bank"))
		a, d := bankOf(t, "PESSIMISTIC")
		transferXA(t, 12*time.Second, a, &coordinator.Bank{Servers: []*sql.DB{m}})
		nothingLeft(t, d)
		check(t, d, "t")
	})
}

// TestXAAmongOthers checks that prepared transactions and others that are not XA do not hurt each
// other: the sums hold at any time, and nobody waits forever.
func TestXAAmongOthers(t *testing.T) {
	for _, mode := range []string{"PESSIMISTIC", "LOCAL", "OPTIMISTIC"} {
		t.Run(mode, func(t *testing.T) {
			t.Parallel()
			servers, stores := peerServers(t, 2, mode)
			c := servers[0]
			exec(t, c, "CREATE TABLE a (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
			for i := range 8 {
				exec(t, c, "INSERT INTO a VALUES (?, 100)", i)
			}
			ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
			defer cancel()
			var wg sync.WaitGroup
			var both [3]atomic.Int64
			ordinary := func(err error) bool {
				return err == nil || hasCode(err, 1213) || hasCode(err, 1614) || hasCode(err, 1205) || hasCode(err, 1397) || errors.Is(err, context.DeadlineExceeded)
			}
			for w := range 9 {
				wg.Go(func() {
					s := session(t, servers[w%2])
					for n := 0; ctx.Err() == nil; n++ {
						x, y := (w*7+n*3)%8, (w+n*5+1)%8
						if x == y {
							continue
						}
						run := func(list ...string) (err error) {
							for _, q := range list {
								if _, err = s.ExecContext(t.Context(), q); err != nil {
									break
								}
							}
							return err
						}
						one, two := fmt.Sprintf("UPDATE a SET v=v-1 WHERE id=%d", x), fmt.Sprintf("UPDATE a SET v=v+1 WHERE id=%d", y)
						id := fmt.Sprintf(" '%d.%d'", w, n)
						var err error
						switch w % 3 {
						case 0:
							err = run("BEGIN", one, two, "COMMIT")
							run("ROLLBACK")
						case 1:
							if err = run("XA START"+id, one, two, "XA END"+id, "XA PREPARE"+id); err == nil {
								err = run([]string{"XA COMMIT", "XA ROLLBACK"}[n%2] + id)
							} else {
								run("XA END"+id, "XA ROLLBACK"+id)
								run("XA ROLLBACK" + id)
							}
						case 2:
							var sum int
							if err = s.QueryRowContext(t.Context(), []string{"SELECT SUM(v) FROM a", "SELECT SUM(v) FROM a FOR UPDATE", "SELECT SUM(v) FROM a FOR SHARE"}[n%3]).Scan(&sum); err == nil && sum != 800 {
								t.Errorf("the sum is %d", sum)
							}
						}
						if !ordinary(err) {
							t.Error(err)
							return
						}
						if err == nil {
							both[w%3].Add(1)
						}
					}
				})
			}
			wg.Wait()
			t.Logf("%d ordinary, %d XA, %d sums", both[0].Load(), both[1].Load(), both[2].Load())
			want(t, c, []string{"800|8"}, "SELECT SUM(v), COUNT(*) FROM a")
			want(t, c, []string{}, "XA RECOVER")
			for i := range both {
				if both[i].Load() < 20 {
					t.Error("too few of kind", i)
				}
			}
			nothingLeft(t, stores[0])
			check(t, stores[0], "t")
		})
	}
}
