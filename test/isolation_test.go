package test

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"fmt"
	"math/rand/v2"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// snapshotScenarios are about innodb_snapshot_isolation.
var snapshotScenarios = map[string][]step{
	"lost update": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"earlier changes after the error": {
		{"a", "UPDATE t SET v=100 WHERE id=4", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=4", false},
		{"b", "ROLLBACK", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"no read before": {
		{"a", "UPDATE t SET v=100 WHERE id=4", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"waiting": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", true},
		{"b", "COMMIT", false},
		{"a", done, false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"waiting for a rollback": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", true},
		{"b", "ROLLBACK", false},
		{"a", done, false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"waiting without a read": {
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", true},
		{"b", "COMMIT", false},
		{"a", done, false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"for update": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=2 FOR UPDATE", false},
		{"a", "SELECT v FROM t WHERE id=1 FOR UPDATE", false},
		{"a", "ROLLBACK", false},
	},
	"share mode": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=1 LOCK IN SHARE MODE", false},
		{"a", "ROLLBACK", false},
	},
	"skip locked and nowait": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "SELECT id, v FROM t ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED", false},
		{"a", "SELECT v FROM t WHERE id=1 FOR UPDATE NOWAIT", false},
		{"a", "ROLLBACK", false},
	},
	"other rows": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=3", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"scanned but no match": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET w=7 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE w+0=1", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"new row in the range": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "INSERT INTO t VALUES (7,70,7)", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id>3", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"new row by key": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "INSERT INTO t VALUES (7,70,7)", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=7", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"deleted row": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "DELETE FROM t WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
		{"a", "COMMIT", false},
	},
	"insert a duplicate of a new row": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "INSERT INTO t VALUES (7,70,7)", false},
		{"b", "COMMIT", false},
		{"a", "INSERT INTO t VALUES (7,71,7)", false},
		{"a", "INSERT IGNORE INTO t VALUES (7,71,7)", false},
		{"a", "COMMIT", false},
	},
	"insert where a row was deleted": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "DELETE FROM t WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "INSERT INTO t VALUES (2,71,7)", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"on duplicate key update": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "INSERT INTO t VALUES (1,1,1) ON DUPLICATE KEY UPDATE v=v+10", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"replace": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "REPLACE INTO t VALUES (1,1,1)", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"by an index": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE v=21", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"by an index, the old value": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE v=20", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"changed and changed back": {
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"b", "UPDATE t SET v=v-1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "COMMIT", false},
	},
	"own change, then a snapshot": {
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"start with a snapshot": {
		{"a", "START TRANSACTION WITH CONSISTENT SNAPSHOT", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"start without a snapshot": {
		{"a", "START TRANSACTION", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"a", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "COMMIT", false},
	},
	"read committed": {
		{"a", "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", true},
		{"b", "COMMIT", false},
		{"a", done, false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"serializable": {
		{"a", "SET SESSION TRANSACTION ISOLATION LEVEL SERIALIZABLE", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=2", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=2", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
	"switched off": {
		{"a", "SET SESSION innodb_snapshot_isolation=OFF", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"a", "COMMIT", false},
	},
	"savepoint": {
		{"a", "UPDATE t SET v=100 WHERE id=4", false},
		{"a", "SAVEPOINT s", false},
		{"a", "SELECT v FROM t WHERE id=1", false},
		{"b", "UPDATE t SET v=v+1 WHERE id=1", false},
		{"b", "COMMIT", false},
		{"a", "UPDATE t SET v=v+10 WHERE id=1", false},
		{"a", "ROLLBACK TO s", false},
		{"a", "COMMIT", false},
		{"a", "SELECT * FROM t ORDER BY id", false},
	},
}

// serverAt returns a database of a server that a variable names, to compare with.
func serverAt(t *testing.T, variable, schema string) *sql.DB {
	dsn := os.Getenv(variable)
	if dsn == "" {
		return nil
	}
	admin, err := sql.Open("mysql", dsn)
	if err != nil {
		t.Fatal(err)
	}
	must(t, admin, "DROP DATABASE IF EXISTS "+schema, "CREATE DATABASE "+schema)
	c, err := sql.Open("mysql", dsn+schema)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		c.Close()
		admin.Exec("DROP DATABASE " + schema)
		admin.Close()
	})
	return c
}

// differently has the scenarios in which FunDB does not do the same as MariaDB,
// although the transactions are as isolated.
var differently = map[string][]string{
	// Nothing tells about new rows before the commit.
	"insert a duplicate of a new row": {"[{10 true}]", "1 rows", "0 rows", "1 rows", deadlock, "0 rows"},
	"new row in the range":            {"[{10 true}]", "1 rows", "0 rows", "1 rows", deadlock, "any"},
	// The row that had the value counts as read.
	"by an index, the old value": {"[{10 true}]", "1 rows", "0 rows", "Error 1020 (HY000): Record has changed since last read in table 't'; try restarting transaction", "0 rows", "any"},
	// They can have run one after another.
	"serializable": {"0 rows", "[{10 true}]", "1 rows", "0 rows", "1 rows", "0 rows", "[{1 true} {10 true} {1 true}] [{2 true} {31 true} {2 true}] [{3 true} {30 true} {2 true}] [{4 true} {40 true} {3 true}]"},
}

const deadlock = "Error 1213 (40001): Deadlock found when trying to get lock; try restarting transaction"

// TestSnapshotIsolation compares innodb_snapshot_isolation with MariaDB.
func TestSnapshotIsolation(t *testing.T) {
	m := serverAt(t, "MARIADB_DSN", scratch("fundb_isolation"))
	if m == nil {
		t.Skip("MARIADB_DSN is not set")
	}
	addr, d := inMode(t, store.MariaDB)
	c := openAt(t, addr, d, false)
	for name, steps := range snapshotScenarios {
		t.Run(name, func(t *testing.T) {
			fillLocks(t, c)
			fillLocks(t, m)
			got, expected := play(t, c, steps), play(t, m, steps)
			for i := range got {
				if own := differently[name]; own != nil {
					expected[i] = steps[i].session + ": " + steps[i].query + ": " + own[i]
				}
				if got[i] != expected[i] && !strings.HasSuffix(expected[i], ": any") {
					t.Errorf("FunDB   %s\nMariaDB %s", got[i], expected[i])
				}
			}
		})
	}
}

// An anomaly is something that cannot happen if transactions run one after
// another. Its steps are run in their order. A statement that waits does so while
// others go on, and a transaction that fails is over.
type anomaly struct {
	name  string
	steps []step
	// happened looks at the results of the steps, "" for those of failed transactions,
	// and at the final rows. It is not asked if fewer transactions than needed succeed.
	happened func(r []string, final string) bool
	needed   int
}

const guard = "SELECT v FROM t WHERE id=1 FOR UPDATE"

var anomalies = []anomaly{
	{"dirty write", []step{{"a", "UPDATE t SET v=11 WHERE id=1", false}, {"b", "UPDATE t SET v=12 WHERE id=1", false}, {"b", "UPDATE t SET v=22 WHERE id=2", false},
		{"a", "UPDATE t SET v=21 WHERE id=2", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(_ []string, final string) bool { return final != "1:11 2:21" && final != "1:12 2:22" }, 2},
	{"dirty read", []step{{"a", "UPDATE t SET v=101 WHERE id=1", false}, {"b", "SELECT v FROM t WHERE id=1", false}, {"a", "ROLLBACK", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[1] == "101" }, 0},
	{"intermediate read", []step{{"a", "UPDATE t SET v=101 WHERE id=1", false}, {"b", "SELECT v FROM t WHERE id=1", false}, {"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[1] == "101" }, 0},
	{"circular reads", []step{{"a", "UPDATE t SET v=11 WHERE id=1", false}, {"b", "UPDATE t SET v=22 WHERE id=2", false}, {"a", "SELECT v FROM t WHERE id=2", false},
		{"b", "SELECT v FROM t WHERE id=1", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[2] == "22" && r[3] == "11" }, 2},
	{"non-repeatable read", []step{{"a", "SELECT v FROM t WHERE id=1", false}, {"b", "UPDATE t SET v=11 WHERE id=1", false}, {"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE id=1", false}, {"a", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] != r[3] }, 2},
	{"phantom", []step{{"a", "SELECT v FROM t WHERE v>=20", false}, {"b", "INSERT INTO t VALUES (3,30)", false}, {"b", "COMMIT", false},
		{"a", "SELECT v FROM t WHERE v>=20", false}, {"a", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] != r[3] }, 2},
	{"read skew", []step{{"a", "SELECT v FROM t WHERE id=1", false}, {"b", "UPDATE t SET v=12 WHERE id=1", false}, {"b", "UPDATE t SET v=18 WHERE id=2", false},
		{"b", "COMMIT", false}, {"a", "SELECT v FROM t WHERE id=2", false}, {"a", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] == "10" && r[4] == "18" }, 2},
	{"lost update", []step{{"a", "SELECT v FROM t WHERE id=1", false}, {"b", "SELECT v FROM t WHERE id=1", false}, {"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"b", "UPDATE t SET v=12 WHERE id=1", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] == "10" && r[1] == "10" }, 2},
	{"write skew", []step{{"a", "SELECT v FROM t WHERE id<3", false}, {"b", "SELECT v FROM t WHERE id<3", false}, {"a", "UPDATE t SET v=11 WHERE id=1", false},
		{"b", "UPDATE t SET v=21 WHERE id=2", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] == "10 20" && r[1] == "10 20" }, 2},
	{"write skew by a phantom", []step{{"a", "SELECT v FROM t WHERE v>=30", false}, {"b", "SELECT v FROM t WHERE v>=30", false}, {"a", "INSERT INTO t VALUES (3,30)", false},
		{"b", "INSERT INTO t VALUES (4,40)", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] == "" && r[1] == "" }, 2},
	{"the same, reading FOR UPDATE", []step{{"a", "SELECT v FROM t WHERE v>=30 FOR UPDATE", false}, {"b", "SELECT v FROM t WHERE v>=30 FOR UPDATE", false},
		{"a", "INSERT INTO t VALUES (3,30)", false}, {"b", "INSERT INTO t VALUES (4,40)", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[0] == "" && r[1] == "" }, 2},
	{"both in spite of a locked row", []step{{"a", guard, false}, {"b", guard, false}, {"a", "SELECT v FROM t WHERE v>=30", false}, {"b", "SELECT v FROM t WHERE v>=30", false},
		{"a", "INSERT INTO t VALUES (3,30)", false}, {"b", "INSERT INTO t VALUES (4,40)", false}, {"a", "COMMIT", false}, {"b", "COMMIT", false}},
		func(r []string, _ string) bool { return r[2] == "" && r[3] == "" }, 2},
}

const failed = "failed"

// provoke runs the steps of an anomaly and reports whether it happened.
func provoke(t *testing.T, x anomaly, server func(session string) *sql.DB, before ...string) bool {
	must(t, server("a"), "DROP TABLE IF EXISTS t", "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, KEY (v))", "INSERT INTO t VALUES (1,10),(2,20)")
	type session struct {
		*sql.Conn
		todo chan int
		over bool
	}
	ctx := context.Background()
	sessions, results, finished := map[string]*session{}, make([]string, len(x.steps)), make([]chan struct{}, len(x.steps))
	var wg sync.WaitGroup
	for _, name := range []string{"a", "b"} {
		conn, err := server(name).Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Raw(func(any) error { return driver.ErrBadConn })
		for _, q := range append(before, "SET autocommit=0") {
			if _, err := conn.ExecContext(ctx, q); err != nil {
				t.Fatalf("%s: %v", q, err)
			}
		}
		s := &session{Conn: conn, todo: make(chan int, len(x.steps))}
		sessions[name] = s
		wg.Go(func() {
			for i := range s.todo {
				if s.over {
					results[i] = failed
				} else if r := outcome(s.Conn, x.steps[i].query); strings.HasPrefix(r, "Error") {
					if !strings.Contains(r, "1213") && !strings.Contains(r, "1020") {
						t.Errorf("%s: %s: %s", x.name, x.steps[i].query, r)
					}
					s.over, results[i] = true, failed
					s.ExecContext(ctx, "ROLLBACK")
				} else {
					results[i] = strings.NewReplacer("[{", "", " true}]", "").Replace(r)
				}
				close(finished[i])
			}
		})
	}
	for i, s := range x.steps {
		finished[i] = make(chan struct{})
		sessions[s.session].todo <- i
		select {
		case <-finished[i]:
		case <-time.After(150 * time.Millisecond): // it waits for a lock
		}
	}
	succeeded := 0
	for _, s := range sessions {
		close(s.todo)
	}
	wg.Wait()
	for _, s := range sessions {
		if !s.over {
			succeeded++
		}
	}
	var final []string
	for _, r := range rows(t, server("a"), "SELECT CONCAT(id,':',v) FROM t ORDER BY id") {
		final = append(final, strings.Trim(r, "[]{} "))
	}
	return succeeded >= x.needed && x.happened(results, strings.Join(final, " "))
}

var levels = []string{"READ UNCOMMITTED", "READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"}

const pinned = "SET SESSION innodb_snapshot_isolation=ON"

// TestAnomalies checks which anomalies can happen at each isolation level, with both
// sessions on one server and on two, in all lock modes. None may that MySQL prevents,
// and with innodb_snapshot_isolation none that MariaDB does.
func TestAnomalies(t *testing.T) {
	servers, _ := peerServers(t, 2, "PESSIMISTIC")
	my, maria := serverAt(t, "MYSQL_DSN", scratch("fundb_anomalies")), serverAt(t, "MARIADB_DSN", scratch("fundb_anomalies"))
	for _, x := range anomalies {
		line := ""
		for _, level := range append(levels[:4:4], "snapshot") {
			before := []string{"SET SESSION TRANSACTION ISOLATION LEVEL " + level}
			other := my
			if level == "snapshot" {
				before, other = []string{"SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ", pinned}, maria
			}
			expected := false
			if other != nil {
				expected = provoke(t, x, func(string) *sql.DB { return other }, before...)
			}
			line += fmt.Sprintf(" | %s: %v", level, expected)
			for _, mode := range []string{"PESSIMISTIC", "LOCAL", "OPTIMISTIC"} {
				for n := 1; n <= 2; n++ {
					got := provoke(t, x, func(session string) *sql.DB { return servers[int(session[0]-'a')%n] }, append(before, "SET SESSION fundb_lock_mode="+mode)...)
					if got {
						line += fmt.Sprintf(" %.1s%d", mode, n)
					}
					if got && !expected && other != nil {
						t.Errorf("%s at %s, %s, %d servers", x.name, level, mode, n)
					}
				}
			}
		}
		t.Log(x.name + line)
	}
}

// The rest of the file checks random transactions that run at the same time, in the
// way of Elle: each key has a list to which transactions append numbers that are used
// only once. So whatever a transaction reads tells which others it comes after, and
// which it comes before. Circles of these are what isolation levels forbid.

// event is something that a transaction has done with a key.
type event struct {
	key    int
	append int   // the number, or 0 for a read
	saw    []int // by the read
	// locking tells that the read was FOR UPDATE.
	locking bool
}

type history struct {
	begin, end time.Duration // of the transaction, as the client saw it
	events     []event
	state      int // committed, aborted, or unknown
	server     int
}

const (
	aborted = iota
	committed
	unknown
)

func numbers(text string) (list []int) {
	for f := range strings.SplitSeq(text, ",") {
		if f != "" {
			var n int
			fmt.Sscan(f, &n)
			list = append(list, n)
		}
	}
	return list
}

// mix describes the transactions of a run.
type mix struct {
	level string
	setup []string
	modes []string // lock modes, of which each transaction has one
	time  time.Duration
}

// transactions runs random ones on the servers for a while and returns what they did
// along with the final lists.
func transactions(t *testing.T, servers []*sql.DB, m mix) (all []*history, final map[int][]int) {
	const table = "h"
	for _, q := range []string{"DROP TABLE IF EXISTS " + table, "CREATE TABLE IF NOT EXISTS " + table + " (k INT PRIMARY KEY, v VARCHAR(4000) NOT NULL, n INT NOT NULL, KEY (n))"} {
		_, err := servers[0].Exec(q)
		for try := 0; hasCode(err, 1180) && try < 5; try++ { // FoundationDB's processes can be killed meanwhile
			_, err = servers[0].Exec(q)
		}
		if err != nil {
			t.Fatal(q, err)
		}
	}
	const sessions, keys, perKey = 9, 4, 25
	var mu sync.Mutex
	var next int
	begin := time.Now()
	var wg sync.WaitGroup
	for i := range sessions {
		wg.Go(func() {
			ctx := context.Background()
			conn, err := servers[i%len(servers)].Conn(ctx)
			if err != nil {
				t.Error(err)
				return
			}
			defer conn.Raw(func(any) error { return driver.ErrBadConn })
			do := func(q string) (err error) {
				_, err = conn.ExecContext(ctx, q)
				return err
			}
			for _, q := range append([]string{"SET SESSION TRANSACTION ISOLATION LEVEL " + m.level}, m.setup...) {
				if err := do(q); err != nil {
					t.Error(q, err)
					return
				}
			}
			read := func(h *history, from, to int, how string) error {
				r, err := conn.QueryContext(ctx, fmt.Sprintf("SELECT k, v FROM %s WHERE k BETWEEN %d AND %d%s", table, from, to, how))
				if err != nil {
					return err
				}
				defer r.Close()
				found := map[int][]int{}
				for r.Next() {
					var k int
					var v string
					if err := r.Scan(&k, &v); err != nil {
						return err
					}
					found[k] = numbers(v)
				}
				for k := from; k <= to; k++ {
					h.events = append(h.events, event{key: k, saw: found[k], locking: how != ""})
				}
				return r.Err()
			}
			for time.Since(begin) < m.time {
				if m.modes != nil {
					if err := do("SET fundb_lock_mode=" + m.modes[rand.IntN(len(m.modes))]); err != nil {
						t.Error(err)
						return
					}
				}
				h := &history{begin: time.Since(begin), server: i % len(servers)}
				err := do("START TRANSACTION")
				for range 1 + rand.IntN(5) {
					if err != nil {
						break
					}
					mu.Lock()
					next++
					n := next
					mu.Unlock()
					first := n / (keys * perKey) * keys // the keys in use change
					k := first + rand.IntN(keys)
					switch rand.IntN(8) {
					case 0, 1:
						err = read(h, k, k, "")
					case 2:
						err = read(h, first, first+keys-1, "")
					case 3:
						err = read(h, k, k, " FOR UPDATE")
					case 4:
						err = read(h, first, first+1, " FOR UPDATE")
					case 5, 6:
						h.events = append(h.events, event{key: k, append: n})
						err = do(fmt.Sprintf("INSERT INTO %s VALUES (%d, '%d', 1) ON DUPLICATE KEY UPDATE v=CONCAT(v, ',%d'), n=n+1", table, k, n, n))
					case 7: // a program that writes what it has read
						if err = read(h, k, k, " FOR UPDATE"); err == nil {
							saw := h.events[len(h.events)-1].saw
							text := strings.ReplaceAll(strings.Trim(fmt.Sprint(append(slices.Clone(saw), n)), "[]"), " ", ",")
							h.events = append(h.events, event{key: k, append: n})
							err = do(fmt.Sprintf("REPLACE INTO %s VALUES (%d, '%s', %d)", table, k, text, len(saw)+1))
						}
					}
				}
				if err == nil && rand.IntN(12) == 0 {
					do("ROLLBACK")
				} else if err == nil {
					if err = do("COMMIT"); err == nil {
						h.state = committed
					} else if hasCode(err, 1180) || !isMySQL(err) {
						h.state = unknown
					}
				}
				if err != nil {
					if !hasCode(err, 1213) && !hasCode(err, 1020) && !hasCode(err, 1205) && !hasCode(err, 1180) {
						t.Error(err)
						return
					}
					do("ROLLBACK")
				}
				h.end = time.Since(begin)
				mu.Lock()
				all = append(all, h)
				mu.Unlock()
			}
		})
	}
	wg.Wait()
	final = map[int][]int{}
	for _, r := range rows(t, servers[0], "SELECT k, v FROM "+table) {
		k, v, _ := strings.Cut(r, "|")
		final[numbers(k)[0]] = numbers(v)
	}
	return all, final
}

// Kinds of dependencies: the second transaction has overwritten what the first has
// written, has read it, or has overwritten what the first has read.
const (
	ww = 1 << iota
	wr
	rw       // read without a lock
	rwLocked // read FOR UPDATE
	later    // it began after the first had ended
)

type graph struct {
	edges []map[int]int // from, to: kinds
}

func (g *graph) add(from, to, kind int) {
	if from != to {
		if g.edges[from] == nil {
			g.edges[from] = map[int]int{}
		}
		g.edges[from][to] |= kind
	}
}

// path finds one from a to b that uses only some kinds of edges.
func (g *graph) path(a, b, kinds int) []int {
	before := map[int]int{a: a}
	for queue := []int{a}; len(queue) > 0; queue = queue[1:] {
		for to, kind := range g.edges[queue[0]] {
			if _, seen := before[to]; seen || kind&kinds == 0 {
				continue
			}
			before[to] = queue[0]
			if to == b {
				list := []int{b}
				for at := b; at != a; at = before[at] {
					list = append(list, before[at])
				}
				slices.Reverse(list)
				return list
			}
			queue = append(queue, to)
		}
	}
	return nil
}

// circles returns the parts of the graph within which everything is reachable from
// everything else, over edges of some kinds.
func (g *graph) circles(kinds int) (parts [][]int) {
	index, low, on := make([]int, len(g.edges)), make([]int, len(g.edges)), make([]bool, len(g.edges))
	var stack []int
	n := 0
	var visit func(int)
	visit = func(a int) {
		n++
		index[a], low[a], on[a] = n, n, true
		stack = append(stack, a)
		for b, kind := range g.edges[a] {
			if kind&kinds == 0 {
				continue
			}
			if index[b] == 0 {
				visit(b)
				low[a] = min(low[a], low[b])
			} else if on[b] {
				low[a] = min(low[a], index[b])
			}
		}
		if low[a] == index[a] {
			i := slices.Index(stack, a)
			if len(stack)-i > 1 {
				parts = append(parts, slices.Clone(stack[i:]))
			}
			for _, b := range stack[i:] {
				on[b] = false
			}
			stack = stack[:i]
		}
	}
	for a := range g.edges {
		if index[a] == 0 {
			visit(a)
		}
	}
	return parts
}

// judge looks for what isolation levels forbid and returns examples by kind.
func judge(all []*history, final map[int][]int) map[string][]string {
	found := map[string][]string{}
	g := &graph{edges: make([]map[int]int, len(all))}
	say := func(kind, format string, args ...any) {
		found[kind] = append(found[kind], fmt.Sprintf(format, args...))
	}
	show := func(list []int) string {
		var b strings.Builder
		for _, i := range list {
			fmt.Fprintf(&b, "\n   server %d, %v to %v: %+v", all[i].server, all[i].begin, all[i].end, all[i].events)
		}
		return b.String()
	}
	writer, last := map[int]int{}, map[[2]int]int{} // of numbers; the last one of a transaction for a key
	for i, h := range all {
		for _, e := range h.events {
			if e.append != 0 {
				writer[e.append] = i
				last[[2]int{i, e.key}] = e.append
			}
		}
	}
	times := map[int]int{}
	for k, list := range final {
		for i, n := range list {
			times[n]++
			w := writer[n]
			if all[w].state == aborted {
				say("aborted write", "key %d has %d of an aborted transaction", k, n)
			}
			if i > 0 {
				g.add(writer[list[i-1]], w, ww)
			}
		}
	}
	for i, h := range all {
		for _, e := range h.events {
			if e.append != 0 && h.state == committed && times[e.append] != 1 {
				say("lost write", "%d of key %d is there %d times%s", e.append, e.key, times[e.append], show([]int{i}))
			}
		}
	}
	type read struct {
		from int // whose write it saw
		to   int // whose write it did not see, or -1
	}
	plain := map[int][]read{}
	for i, h := range all {
		wrote := map[int]bool{}
		for _, e := range h.events {
			if e.append != 0 {
				wrote[e.key] = true
				continue
			}
			saw := slices.DeleteFunc(slices.Clone(e.saw), func(n int) bool { return writer[n] == i })
			list := slices.DeleteFunc(slices.Clone(final[e.key]), func(n int) bool { return writer[n] == i })
			if len(saw) > len(list) || !slices.Equal(saw, list[:len(saw)]) {
				say("dirty read", "key %d is %v at last%s", e.key, final[e.key], show([]int{i}))
				continue
			}
			if h.state == aborted {
				continue
			}
			r := read{-1, -1}
			if len(saw) > 0 {
				n := saw[len(saw)-1]
				r.from = writer[n]
				if last[[2]int{r.from, e.key}] != n {
					say("intermediate read", "%d of key %d%s", n, e.key, show([]int{i, r.from}))
				}
				g.add(r.from, i, wr)
			}
			if len(saw) < len(list) {
				r.to = writer[list[len(saw)]]
				if e.locking {
					g.add(i, r.to, rwLocked)
				} else if !wrote[e.key] {
					g.add(i, r.to, rw)
				}
			}
			if !e.locking && !wrote[e.key] {
				plain[i] = append(plain[i], r)
			}
		}
	}
	// Real time: one node for each end, so that there are few edges.
	order := make([]int, 0, len(all))
	for i, h := range all {
		if h.state == committed {
			order = append(order, i)
		}
	}
	slices.SortFunc(order, func(a, b int) int { return int(all[a].end - all[b].end) })
	base := len(all)
	g.edges = append(g.edges, make([]map[int]int, len(order))...)
	for n, i := range order {
		g.add(i, base+n, later)
		if n > 0 {
			g.add(base+n-1, base+n, later)
		}
	}
	for i, h := range all {
		if n, _ := slices.BinarySearchFunc(order, h.begin, func(o int, at time.Duration) int { return int(all[o].end - at) }); n > 0 && h.state == committed {
			g.add(base+n-1, i, later)
		}
	}
	real := func(list []int) (out []int) {
		for _, i := range list {
			if i < base {
				out = append(out, i)
			}
		}
		return out
	}
	circle := func(kind string, kinds int) {
		for _, part := range g.circles(kinds) {
			for _, b := range part {
				if g.edges[part[0]][b]&kinds != 0 {
					if way := g.path(b, part[0], kinds); way != nil {
						say(kind, "%s", show(real(way)))
						break
					}
				}
			}
		}
	}
	circle("circular writes and reads", ww|wr|later)
	circle("changed in spite of a lock", ww|wr|rwLocked|later)
	circle("not serializable", ww|wr|rw|rwLocked|later)
	for i := range all {
		for to, kind := range g.edges[i] {
			if to < base && kind&rw != 0 {
				if way := g.path(to, i, ww|wr|later); way != nil {
					say("not a snapshot", "%s", show(real(way)))
				}
			}
		}
		for _, r := range plain[i] {
			if r.to < 0 || r.to == i {
				continue
			}
			for _, o := range plain[i] {
				if o.from >= 0 && o.from != i && (o.from == r.to || g.path(r.to, o.from, ww|wr) != nil) {
					say("reads of different times", "%s", show([]int{i, r.to, o.from}))
				}
			}
			if all[r.to].state == committed && all[r.to].end < all[i].begin {
				say("old data", "%s", show([]int{i, r.to}))
			}
		}
	}
	return found
}

// forbidden is what must not happen at the levels.
var forbidden = map[string][]string{
	"READ UNCOMMITTED": {"aborted write", "lost write"},
	"READ COMMITTED":   {"aborted write", "lost write", "dirty read", "intermediate read", "circular writes and reads", "old data"},
	"REPEATABLE READ": {"aborted write", "lost write", "dirty read", "intermediate read", "circular writes and reads", "old data", "reads of different times",
		"changed in spite of a lock"},
	"snapshot": {"aborted write", "lost write", "dirty read", "intermediate read", "circular writes and reads", "old data", "reads of different times",
		"changed in spite of a lock", "not a snapshot"},
	"SERIALIZABLE": {"aborted write", "lost write", "dirty read", "intermediate read", "circular writes and reads", "old data", "reads of different times",
		"changed in spite of a lock", "not a snapshot", "not serializable"},
}

func judged(t *testing.T, name string, servers []*sql.DB, m mix) map[string][]string {
	all, final := transactions(t, servers, m)
	found := judge(all, final)
	n, counts := [3]int{}, map[string]int{}
	for _, h := range all {
		n[h.state]++
	}
	for kind, list := range found {
		counts[kind] = len(list)
	}
	t.Logf("%s: %d committed, %d not, %d unknown; %v", name, n[committed], n[aborted], n[unknown], counts)
	return found
}

// TestHistories checks what random transactions see that run on three servers, at each
// isolation level and in all lock modes. The checker is tried on MySQL and MariaDB.
func TestHistories(t *testing.T) {
	const lasting = time.Second
	check := func(name, level string, found map[string][]string) {
		for _, kind := range forbidden[level] {
			if list := found[kind]; len(list) > 0 {
				t.Errorf("%s: %s, %d times. The first:%s", name, kind, len(list), list[0])
			}
		}
	}
	of := func(level string) (string, []string) {
		if level == "snapshot" {
			return "REPEATABLE READ", []string{pinned}
		}
		return level, nil
	}
	missed := map[string]bool{"not a snapshot": true, "reads of different times": true, "not serializable": true}
	for _, x := range []struct{ variable, levels string }{{"MYSQL_DSN", "READ UNCOMMITTED,READ COMMITTED,REPEATABLE READ,SERIALIZABLE"}, {"MARIADB_DSN", "snapshot"}} {
		c := serverAt(t, x.variable, scratch("fundb_histories"))
		if c == nil {
			continue
		}
		for level := range strings.SplitSeq(x.levels, ",") {
			l, setup := of(level)
			found := judged(t, x.variable+" "+level, []*sql.DB{c}, mix{l, setup, nil, lasting})
			for kind := range found {
				delete(missed, kind)
			}
			if strings.HasPrefix(level, "READ") {
				// Reading FOR UPDATE that a row does not exist locks nothing there,
				// so REPLACE can wipe out the row of somebody else.
				delete(found, "lost write")
				delete(found, "dirty read")
			}
			check(x.variable+" "+level, level, found)
		}
		if x.variable == "MYSQL_DSN" && len(missed) > 0 {
			t.Error("the checker has not noticed", missed)
		}
	}
	servers, stores := peerServers(t, 3, "PESSIMISTIC")
	for _, level := range append(levels[1:4:4], "snapshot") {
		l, setup := of(level)
		for _, modes := range []string{"PESSIMISTIC", "LOCAL", "OPTIMISTIC", "PESSIMISTIC,LOCAL,OPTIMISTIC"} {
			name := level + " " + modes
			check(name, level, judged(t, name, servers, mix{l, setup, strings.Split(modes, ","), lasting}))
		}
	}
	if external != "" {
		return
	}
	// Locks get lost with the server that keeps them.
	for i, level := range []string{"SERIALIZABLE", "snapshot"} {
		l, setup := of(level)
		time.AfterFunc(lasting/2, func() { stores[2-i].Peers().Leave() })
		name := level + " while a server leaves"
		check(name, level, judged(t, name, servers, mix{l, setup, nil, lasting}))
	}
}

func isMySQL(err error) bool {
	var my *mysql.MySQLError
	return errors.As(err, &my)
}
