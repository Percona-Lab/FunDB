package test

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"fmt"
	"math/rand/v2"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// step is one statement of a scenario with several sessions. A statement that
// waits is given the time to do so; its result is recorded by "done".
type step struct {
	session string
	query   string
	waits   bool
}

const done = "done"

var lockScenarios = map[string][]step{
	"queue": {
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", true},
		{"a", "COMMIT", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"queue after a rollback": {
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "UPDATE t SET v=v*2 WHERE id=1", true},
		{"a", "ROLLBACK", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"snapshot and own changes": {
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"a", "UPDATE t SET v=v+100, w=5 WHERE id IN (1,2)", false},
		{"a", "INSERT INTO t VALUES (7,70,7)", false},
		{"a", "DELETE FROM t WHERE id=3", false},
		{"a", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"b", "SELECT * FROM t WHERE id=1 FOR UPDATE", false},
		{"b", "SELECT * FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"b", "SELECT id, v FROM t WHERE v > 5 ORDER BY v", false},
		{"b", "SELECT v FROM t WHERE v BETWEEN 10 AND 200 ORDER BY v DESC", false},
		{"b", "UPDATE t SET v=v+1 WHERE id>5", false},
		{"b", "SELECT id, v FROM t ORDER BY v", false},
		{"b", "DELETE FROM t WHERE id=1", false},
		{"b", "SELECT id, v FROM t ORDER BY v", false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"insert after an insert": {
		{"a", "INSERT INTO t VALUES (9,9,9)", false},
		{"b", "INSERT INTO t VALUES (9,8,8)", true},
		{"a", "COMMIT", false},
		{"b", done, false}, // duplicate
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"insert after an undone insert": {
		{"a", "INSERT INTO t VALUES (9,9,9)", false},
		{"b", "INSERT INTO t VALUES (9,8,8)", true},
		{"a", "ROLLBACK", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"work queue": {
		{"a", "SELECT id FROM t ORDER BY id LIMIT 1 FOR UPDATE", false},
		{"b", "SELECT id FROM t ORDER BY id LIMIT 1 FOR UPDATE", true},
		{"a", "DELETE FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
		{"b", done, false},
		{"b", "DELETE FROM t WHERE id=2", false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"changed since the first lock": {
		{"a", "SELECT v FROM t WHERE id=1 FOR UPDATE", false},
		{"a", "UPDATE t SET v=v+5 WHERE id=4", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=3", false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t WHERE id<4 FOR UPDATE", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"no longer a match": {
		{"a", "UPDATE t SET w=9 WHERE id=2", false},
		{"b", "UPDATE t SET w=0 WHERE id IN (2,3) AND w=2", true},
		{"a", "COMMIT", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"nowait": {
		{"a", "SELECT v FROM t WHERE id=1 FOR UPDATE", false},
		{"b", "SELECT v FROM t WHERE id=1 FOR UPDATE NOWAIT", false},
		{"b", "SELECT v FROM t WHERE id=2 FOR UPDATE NOWAIT", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
		{"b", "SELECT v FROM t WHERE id=1 FOR UPDATE NOWAIT", false},
	},
	"read committed": {
		{"b", "SET TRANSACTION ISOLATION LEVEL READ COMMITTED", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
	},
	"read committed, new rows": {
		{"b", "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED", false},
		{"b", "SELECT id FROM t WHERE v>15 ORDER BY id", false},
		{"b", "UPDATE t SET w=8 WHERE id=4", false},
		{"a", "INSERT INTO t VALUES (6,60,6)", false},
		{"a", "DELETE FROM t WHERE id=2", false},
		{"a", "COMMIT", false},
		{"b", "SELECT id, w FROM t WHERE v>15 ORDER BY id", false},
		{"b", "ROLLBACK", false},
		{"b", "SELECT id, w FROM t WHERE v>15 ORDER BY id", false},
	},
	"skip locked": {
		{"a", "SELECT id FROM t ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED", false},
		{"b", "SELECT id FROM t ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED", false},
		{"c", "SELECT id FROM t ORDER BY id FOR UPDATE SKIP LOCKED", false},
		{"a", "DELETE FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
		{"b", "ROLLBACK", false},
		{"c", "ROLLBACK", false},
		{"c", "SELECT id FROM t ORDER BY id FOR UPDATE SKIP LOCKED", false},
	},
	"skip locked by an index": {
		{"a", "SELECT id FROM t WHERE w=2 ORDER BY v LIMIT 1 FOR UPDATE SKIP LOCKED", false},
		{"b", "SELECT id FROM t WHERE w=2 ORDER BY v LIMIT 1 FOR UPDATE SKIP LOCKED", false},
		{"a", "UPDATE t SET w=9 WHERE id=2", false},
		{"b", "UPDATE t SET w=9 WHERE id=3", false},
		{"a", "COMMIT", false},
		{"b", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"savepoints": {
		{"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"a", "SAVEPOINT one", false},
		{"a", "UPDATE t SET v=22 WHERE id=2", false},
		{"a", "SAVEPOINT two", false},
		{"a", "DELETE FROM t WHERE id=3", false},
		{"a", "ROLLBACK TO two", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
		{"a", "ROLLBACK TO one", false},
		{"a", "ROLLBACK TO two", false},
		{"a", "INSERT INTO t VALUES (5,50,5)", false},
		{"a", "RELEASE SAVEPOINT one", false},
		{"a", "ROLLBACK TO one", false},
		{"b", "COMMIT", false},
		{"b", "UPDATE t SET v=v*2 WHERE id=1", true},
		{"a", "COMMIT", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"b", "SELECT * FROM t ORDER BY id", false},
	},
	"lock tables": {
		{"a", "LOCK TABLES t READ", false},
		{"a", "UPDATE t SET v=0", false},
		{"b", "SELECT v FROM t WHERE id=1", false},
		{"b", "COMMIT", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", true},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"a", "UNLOCK TABLES", false},
		{"b", done, false},
		{"b", "COMMIT", false},
		{"a", "LOCK TABLES t WRITE", false},
		{"b", "SELECT v FROM t WHERE id=1", true},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "COMMIT", false},
		{"a", "UNLOCK TABLES", false},
		{"b", done, false},
	},
	"trigger": {
		{"a", "DROP TABLE IF EXISTS log", false},
		{"a", "CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, was INT, now INT)", false},
		{"a", "CREATE TRIGGER tr AFTER UPDATE ON t FOR EACH ROW INSERT INTO log (was, now) VALUES (OLD.v, NEW.v)", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", true},
		{"a", "COMMIT", false},
		{"b", done, false},
		{"b", "SELECT was, now FROM log ORDER BY id", false},
		{"b", "ROLLBACK", false},
		{"b", "SELECT was, now FROM log ORDER BY id", false},
		{"b", "COMMIT", false},
		{"a", "DROP TABLE log", false},
	},
}

// Transactions that want the same key of a unique index wait for each other. They begin
// with the definition of the table.
func init() {
	const plain = "id INT AUTO_INCREMENT PRIMARY KEY, email VARCHAR(50), c INT, UNIQUE (email))"
	const x = "INSERT INTO u (email,c) VALUES ('x',1)"
	all := "SELECT email, c FROM u ORDER BY email, c"
	end := []step{{"b", "COMMIT", false}, {"a", all, false}, {"a", "COMMIT", false}, {"b", all, false}, {"b", "COMMIT", false}}
	for name, s := range map[string]struct {
		table string
		steps []step
	}{
		"committed":    {plain, []step{{"a", x, false}, {"b", x, true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"case":         {plain, []step{{"a", x, false}, {"b", "INSERT INTO u (email,c) VALUES ('X',2)", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"rolled back":  {plain, []step{{"a", x, false}, {"b", x, true}, {"a", "ROLLBACK", false}, {"b", done, false}}},
		"after a read": {plain, []step{{"b", all, false}, {"a", x, false}, {"a", "COMMIT", false}, {"b", x, false}, {"b", all, false}}},
		"after a locking read": {plain, []step{{"b", "SELECT id FROM u WHERE email='x'", false}, {"a", x, false}, {"a", "COMMIT", false},
			{"b", "SELECT c FROM u WHERE email='x' FOR UPDATE", false}, {"b", x, false}}},
		"update": {plain, []step{{"a", "INSERT INTO u (email,c) VALUES ('v',1),('w',1)", false}, {"a", "COMMIT", false},
			{"a", "UPDATE u SET email='x' WHERE email='v'", false}, {"b", "UPDATE u SET email='x' WHERE email='w'", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"update, rolled back": {plain, []step{{"a", "INSERT INTO u (email,c) VALUES ('v',1),('w',1)", false}, {"a", "COMMIT", false},
			{"a", "UPDATE u SET email='x' WHERE email='v'", false}, {"b", "UPDATE u SET email='x' WHERE email='w'", true}, {"a", "ROLLBACK", false}, {"b", done, false}}},
		"update of the primary key": {plain, []step{{"a", "INSERT INTO u (id,email,c) VALUES (1,'v',1),(2,'w',1)", false}, {"a", "COMMIT", false},
			{"a", "UPDATE u SET id=9 WHERE id=1", false}, {"b", "UPDATE u SET id=9 WHERE id=2", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"upsert":  {plain, []step{{"a", x + " ON DUPLICATE KEY UPDATE c=c+1", false}, {"b", x + " ON DUPLICATE KEY UPDATE c=c+1", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"ignore":  {plain, []step{{"a", x, false}, {"b", "INSERT IGNORE INTO u (email,c) VALUES ('x',2)", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"replace": {plain, []step{{"a", x, false}, {"b", "REPLACE INTO u (email,c) VALUES ('x',2)", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"several rows": {plain, []step{{"a", "INSERT INTO u (email,c) VALUES ('w',1),('x',1)", false}, {"b", "INSERT INTO u (email,c) VALUES ('v',1),('x',1),('y',1)", true},
			{"a", "COMMIT", false}, {"b", done, false}}},
		"others": {plain, []step{{"a", x, false}, {"b", "INSERT INTO u (email,c) VALUES ('y',1),(NULL,1)", false}, {"a", "INSERT INTO u (email,c) VALUES (NULL,1)", false}, {"a", "COMMIT", false}}},
		"two columns": {"id INT AUTO_INCREMENT PRIMARY KEY, email VARCHAR(50), c INT, UNIQUE (email, c))", []step{{"a", x, false},
			{"b", "INSERT INTO u (email,c) VALUES ('x',2)", false}, {"b", x, true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"partitions": {"id INT, email INT, c INT, UNIQUE (email)) PARTITION BY HASH(email) PARTITIONS 3", []step{{"a", "INSERT INTO u VALUES (1,7,1)", false},
			{"b", "INSERT INTO u VALUES (2,8,1)", false}, {"b", "INSERT INTO u VALUES (2,7,1)", true}, {"a", "COMMIT", false}, {"b", done, false}}},
		"deleted": {plain, []step{{"a", x, false}, {"a", "COMMIT", false}, {"a", "DELETE FROM u", false}, {"b", x, true}, {"a", "COMMIT", false}, {"b", done, false}}},
	} {
		lockScenarios["unique key, "+name] = slices.Concat([]step{{"a", "DROP TABLE IF EXISTS u", false}, {"a", "CREATE TABLE u (" + s.table, false}}, s.steps, end)
	}
}

func fillLocks(t *testing.T, c *sql.DB) {
	exec(t, c, "DROP TABLE IF EXISTS t")
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, w INT, KEY (v), KEY (w, v))")
	exec(t, c, "INSERT INTO t VALUES (1,10,1),(2,20,2),(3,30,2),(4,40,3)")
}

// play runs a scenario and returns what each statement returned.
func play(t *testing.T, c *sql.DB, steps []step) []string {
	return playOn(t, func(string) *sql.DB { return c }, steps)
}

// playOn is play with a server per session.
func playOn(t *testing.T, server func(session string) *sql.DB, steps []step) (log []string) {
	type session struct {
		*sql.Conn
		result chan string
	}
	sessions := map[string]*session{}
	for _, s := range steps {
		x := sessions[s.session]
		if x == nil {
			conn, err := server(s.session).Conn(context.Background())
			if err != nil {
				t.Fatal(err)
			}
			defer func() { // do not reuse the connection and its settings
				conn.ExecContext(context.Background(), "ROLLBACK")
				conn.Raw(func(any) error { return driver.ErrBadConn })
			}()
			x = &session{conn, make(chan string, 1)}
			sessions[s.session] = x
			if _, err := conn.ExecContext(context.Background(), "SET autocommit=0"); err != nil {
				t.Fatal(err)
			}
		}
		if s.query != done {
			go func() { x.result <- outcome(x.Conn, s.query) }()
		}
		if s.waits {
			select {
			case r := <-x.result:
				t.Errorf("%s: %s did not wait: %s", s.session, s.query, r)
				x.result <- r
			case <-time.After(300 * time.Millisecond):
			}
			continue
		}
		select {
		case r := <-x.result:
			log = append(log, s.session+": "+s.query+": "+r)
		case <-time.After(20 * time.Second):
			t.Fatalf("%s: %s hangs", s.session, s.query)
		}
	}
	return log
}

func outcome(c *sql.Conn, query string) string {
	ctx := context.Background()
	if !strings.HasPrefix(query, "SELECT") {
		res, err := c.ExecContext(ctx, query)
		if err != nil {
			return err.Error()
		}
		n, _ := res.RowsAffected()
		return fmt.Sprint(n, " rows")
	}
	r, err := c.QueryContext(ctx, query)
	if err != nil {
		return err.Error()
	}
	defer r.Close()
	cols, _ := r.Columns()
	var out []string
	for r.Next() {
		vals, ptrs := make([]sql.NullString, len(cols)), make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		if err := r.Scan(ptrs...); err != nil {
			return err.Error()
		}
		out = append(out, fmt.Sprint(vals))
	}
	if r.Err() != nil {
		return r.Err().Error()
	}
	return strings.Join(out, " ")
}

// Not parallel: DDL of other tests would abort its transactions.
func TestLocksAgainstMySQL(t *testing.T) {
	if os.Getenv("MYSQL_DSN") == "" {
		t.Skip("MYSQL_DSN is not set")
	}
	c, m := open(t, false), mysqlForTest(t, scratch("fundb_locks"))
	for name, steps := range lockScenarios {
		t.Run(name, func(t *testing.T) {
			fillLocks(t, c)
			fillLocks(t, m)
			got, expected := play(t, c, steps), play(t, m, steps)
			for i := range got {
				if got[i] != expected[i] {
					t.Errorf("FunDB %s\nMySQL %s", got[i], expected[i])
				}
			}
		})
	}
}

// Not parallel: DDL of other tests would abort its transactions.
func TestDeadlock(t *testing.T) {
	c := open(t, false)
	fillLocks(t, c)
	log := play(t, c, []step{
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", true},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false}, // rolled back
		{"a", done, false},
		{"a", "COMMIT", false},
	})
	if !strings.Contains(log[2], "1213") {
		t.Errorf("no deadlock: %q", log)
	}
	want(t, c, []string{"11", "21", "30", "40"}, "SELECT v FROM t ORDER BY id")

	// What was read with a lock must not change, not even by rows appearing.
	log = play(t, c, []step{
		{"a", "SELECT COUNT(*) FROM t FOR UPDATE", false},
		{"a", "UPDATE t SET v=1 WHERE id=1", false},
		{"b", "INSERT INTO t VALUES (8,8,8)", false},
		{"b", "COMMIT", false},
		{"a", "COMMIT", false},
	})
	if !strings.Contains(log[4], "1213") {
		t.Errorf("phantom: %q", log)
	}
}

// TestTransfers moves money between a few accounts in many sessions. Every
// snapshot must show the same total.
//
// Not parallel: DDL of other tests would abort its transactions.
func TestTransfers(t *testing.T) {
	t.Run("FunDB", func(t *testing.T) { transfers(t, open(t, false)) })
	t.Run("two servers", func(t *testing.T) {
		c := open(t, false)
		c2, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/TestTransfers_two_servers", addr2))
		if err != nil {
			t.Fatal(err)
		}
		defer c2.Close()
		transfers(t, c, c2)
	})
	t.Run("MySQL", func(t *testing.T) { transfers(t, mysqlForTest(t, "fundb_transfers")) })
}

func transfers(t *testing.T, servers ...*sql.DB) {
	c := servers[0]
	const accounts, sessions, total = 6, 12, 6000
	exec(t, c, "DROP TABLE IF EXISTS t, log")
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))")
	for i := range accounts {
		exec(t, c, "INSERT INTO t VALUES (?,?)", i, total/accounts)
	}
	exec(t, c, "CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, v INT)")
	var wg sync.WaitGroup
	var mu sync.Mutex
	retries := 0
	ctx := context.Background()
	transfer := func(c *sql.DB, r *rand.Rand) error {
		tx, err := c.BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		defer tx.Rollback()
		check := func() error {
			q := []string{"SELECT SUM(v), COUNT(*) FROM t", "SELECT SUM(v), COUNT(*) FROM t WHERE v > -1000000"}[r.IntN(2)]
			var sum, n int
			if err := tx.QueryRowContext(ctx, q).Scan(&sum, &n); err != nil {
				return err
			}
			if sum != total || n != accounts {
				t.Errorf("snapshot with a total of %d in %d accounts", sum, n)
			}
			return nil
		}
		early := r.IntN(2) == 0
		if early {
			if err := check(); err != nil {
				return err
			}
		}
		ids := r.Perm(accounts)[:2]
		if r.IntN(4) > 0 {
			slices.Sort(ids) // no deadlocks
		}
		var v int
		amount := r.IntN(50)
		if r.IntN(2) == 0 {
			if err := tx.QueryRowContext(ctx, "SELECT v FROM t WHERE id=? FOR UPDATE", ids[0]).Scan(&v); err != nil {
				return err
			}
			if _, err := tx.ExecContext(ctx, "UPDATE t SET v=? WHERE id=?", v-amount, ids[0]); err != nil {
				return err
			}
		} else if _, err := tx.ExecContext(ctx, "UPDATE t SET v=v-? WHERE id=?", amount, ids[0]); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, "UPDATE t SET v=v+? WHERE id=?", amount, ids[1]); err != nil {
			return err
		}
		// With an earlier snapshot, only the rows changed here are current.
		if !early {
			if err := check(); err != nil {
				return err
			}
		}
		if _, err := tx.ExecContext(ctx, "INSERT INTO log (v) VALUES (1)"); err != nil {
			return err
		}
		return tx.Commit()
	}
	for i := range sessions {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(i), 1))
			for range 40 {
				for {
					err := transfer(servers[i%len(servers)], r)
					if err == nil {
						break
					}
					if !hasCode(err, 1213) {
						t.Error(err)
						return
					}
					mu.Lock()
					retries++
					mu.Unlock()
				}
			}
		})
	}
	wg.Wait()
	want(t, c, []string{"6000|6|480"}, "SELECT SUM(v), COUNT(*), (SELECT COUNT(*) FROM log) FROM t")
	t.Logf("%d retries", retries)
	if retries > 480 && len(servers) == 1 {
		t.Errorf("%d retries of 480 transactions", retries)
	}
}

// TestJobQueue lets several workers take jobs with SKIP LOCKED: each job is done
// once, and no transaction fails.
func TestJobQueue(t *testing.T) {
	c := open(t, false)
	exec(t, c, "DROP TABLE IF EXISTS jobs, finished")
	exec(t, c, "CREATE TABLE jobs (id INT PRIMARY KEY, state INT NOT NULL, KEY (state))")
	exec(t, c, "CREATE TABLE finished (id INT PRIMARY KEY, worker INT)")
	const jobs = 120
	for i := range jobs {
		exec(t, c, "INSERT INTO jobs VALUES (?, 0)", i)
	}
	var wg sync.WaitGroup
	for w := range 6 {
		wg.Go(func() {
			for {
				tx, err := c.Begin()
				if err != nil {
					t.Error(err)
					return
				}
				var id int
				err = tx.QueryRow("SELECT id FROM jobs WHERE state=0 ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED").Scan(&id)
				if err == sql.ErrNoRows {
					tx.Rollback()
					return
				}
				for _, q := range []string{"UPDATE jobs SET state=1 WHERE id=?", "INSERT INTO finished VALUES (?, " + fmt.Sprint(w) + ")"} {
					if err == nil {
						_, err = tx.Exec(q, id)
					}
				}
				if err == nil {
					err = tx.Commit()
				}
				if err != nil {
					t.Error(err)
					tx.Rollback()
					return
				}
			}
		})
	}
	wg.Wait()
	var n, open int
	if err := c.QueryRow("SELECT COUNT(*), (SELECT COUNT(*) FROM jobs WHERE state=0) FROM finished").Scan(&n, &open); err != nil {
		t.Fatal(err)
	}
	if n != jobs || open != 0 {
		t.Errorf("%d jobs are finished and %d open, not %d and 0", n, open, jobs)
	}
}
