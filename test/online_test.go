package test

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"math/rand/v2"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// both returns the test's database through each of the two servers.
func both(t *testing.T) [2]*sql.DB {
	a := open(t, true)
	b, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s?interpolateParams=true", addr2, strings.ReplaceAll(t.Name(), "/", "_")))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { b.Close() })
	return [2]*sql.DB{a, b}
}

// fillBig makes a table of more data than fits in one transaction.
func fillBig(t *testing.T, c *sql.DB, table string, rows int) {
	var b strings.Builder
	for from := 0; from < rows; from += 1000 {
		b.Reset()
		fmt.Fprintf(&b, "INSERT INTO %s VALUES ", table)
		for id := from; id < min(from+1000, rows); id++ {
			if id > from {
				b.WriteByte(',')
			}
			fmt.Fprintf(&b, "(%d, %d, %d, '%s')", id, id, id%100, strings.Repeat("x", 600))
		}
		exec(t, c, b.String())
	}
}

type bigRow struct{ u, n int }

// TestOnlineAlter changes a table in ways that need all rows to be converted
// while clients of two servers write. In the end the rows have to be what these
// have been told.
func TestOnlineAlter(t *testing.T) {
	servers := both(t)
	const rows, writers = 20000, 8
	exec(t, servers[0], "CREATE TABLE b (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000), UNIQUE KEY u (u), KEY n (n))")
	fillBig(t, servers[0], "b", rows)

	stop, conflicts, written := make(chan struct{}), atomic.Int64{}, atomic.Int64{}
	var slowest atomic.Int64
	models := make([]map[int]bigRow, writers)
	var wg sync.WaitGroup
	for w := range writers {
		model := map[int]bigRow{} // of the rows with ids and u that are w modulo writers
		for id := w; id < rows; id += writers {
			model[id] = bigRow{id, id % 100}
		}
		models[w] = model
		wg.Go(func() {
			c, r, next := servers[w%2], rand.New(rand.NewPCG(uint64(w), 1)), rows+w
			// try runs a transaction until it succeeds.
			try := func(statements ...string) bool {
				for begin := time.Now(); ; {
					err := func() error {
						if len(statements) == 1 {
							_, err := c.Exec(statements[0])
							return err
						}
						tx, err := c.Begin()
						if err != nil {
							return err
						}
						defer tx.Rollback()
						for _, s := range statements {
							if _, err := tx.Exec(s); err != nil {
								return err
							}
						}
						return tx.Commit()
					}()
					if err == nil {
						written.Add(1)
						slowest.Store(max(slowest.Load(), int64(time.Since(begin))))
						return true
					}
					if !hasCode(err, 1213) {
						t.Errorf("%s: %v", statements, err)
						return false
					}
					conflicts.Add(1)
				}
			}
			some := func() int {
				for id := range model {
					return id
				}
				return -1
			}
			for ok := true; ok; {
				select {
				case <-stop:
					return
				default:
				}
				switch id := some(); r.IntN(5) {
				case 0: // the same few rows again and again
					id = w
					if _, there := model[id]; !there {
						continue
					}
					if ok = try(fmt.Sprintf("UPDATE b SET n = n + 1 WHERE id = %d", id)); ok {
						model[id] = bigRow{model[id].u, model[id].n + 1}
					}
				case 1:
					if ok = try(fmt.Sprintf("DELETE FROM b WHERE id = %d", id)); ok {
						delete(model, id)
					}
				case 2:
					if ok = try(fmt.Sprintf("INSERT INTO b (id, u, n, pad) VALUES (%d, %d, 5, 'new')", next, next)); ok {
						model[next] = bigRow{next, 5}
						next += writers
					}
				case 3: // another primary key
					if ok = try(fmt.Sprintf("UPDATE b SET id = %d WHERE id = %d", next, id)); ok {
						model[next] = model[id]
						delete(model, id)
						next += writers
					}
				case 4: // two rows swap their unique values
					o := some()
					if o == id {
						continue
					}
					x, y := model[id], model[o]
					if ok = try(fmt.Sprintf("UPDATE b SET u = %d WHERE id = %d", -1-w, id), fmt.Sprintf("UPDATE b SET u = %d WHERE id = %d", x.u, o),
						fmt.Sprintf("UPDATE b SET u = %d WHERE id = %d", y.u, id)); ok {
						model[id], model[o] = bigRow{y.u, x.n}, bigRow{x.u, y.n}
					}
				}
			}
		})
	}
	for i, q := range []string{
		"ALTER TABLE b MODIFY n VARCHAR(20)",
		"ALTER TABLE b DROP PRIMARY KEY, ADD PRIMARY KEY (u), ADD UNIQUE KEY id (id)",
		"ALTER TABLE b MODIFY n INT, DROP PRIMARY KEY",
		"ALTER TABLE b ADD PRIMARY KEY (id), DROP KEY id",
		"ALTER TABLE b ADD KEY pn (pad(10), n)",
		"ALTER TABLE b ADD COLUMN g INT AS (n * 2) STORED",
	} {
		begin, before := time.Now(), written.Load()
		exec(t, servers[i%2], q)
		t.Logf("%s: %v, %d writes meanwhile", q, time.Since(begin).Round(time.Millisecond), written.Load()-before)
	}
	close(stop)
	wg.Wait()
	t.Logf("%d writes, %d conflicts, slowest %v", written.Load(), conflicts.Load(), time.Duration(slowest.Load()))
	want := map[int]bigRow{}
	for _, m := range models {
		for id, r := range m {
			want[id] = r
		}
	}
	for _, c := range servers {
		q, err := c.Query("SELECT id, u, n, g FROM b")
		if err != nil {
			t.Fatal(err)
		}
		got, bad := 0, 0
		for q.Next() {
			var id, g int
			var r bigRow
			if err := q.Scan(&id, &r.u, &r.n, &g); err != nil {
				t.Fatal(err)
			}
			if got++; (want[id] != r || g != 2*r.n) && bad < 5 {
				bad++
				t.Errorf("row %d: %v and %d, want %v", id, r, g, want[id])
			}
		}
		if q.Close(); q.Err() != nil || got != len(want) {
			t.Errorf("%d rows, want %d (%v)", got, len(want), q.Err())
		}
	}
	noOrphans(t)
}

func noOrphans(t *testing.T) {
	t.Helper()
	db.none(t, "orphans")
}

// TestOnlineAlterFails checks that a table remains as it was if a change cannot
// be completed.
func TestOnlineAlterFails(t *testing.T) {
	c := both(t)
	exec(t, c[0], "CREATE TABLE f (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	fillBig(t, c[0], "f", 12000)
	definition := rows(t, c[0], "SHOW CREATE TABLE f")
	exec(t, c[0], "UPDATE f SET u = 5 WHERE id = 11999")
	fails(t, c[0], 1062, "ALTER TABLE f DROP PRIMARY KEY, ADD PRIMARY KEY (u)")
	exec(t, c[0], "UPDATE f SET pad = 'text' WHERE id = 11998")
	fails(t, c[0], 1366, "ALTER TABLE f MODIFY pad INT")
	// KILL QUERY
	conn, err := c[0].Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	id := rows(t, conn, "SELECT CONNECTION_ID()")[0]
	go func() {
		time.Sleep(60 * time.Millisecond)
		c[0].Exec("KILL QUERY " + id)
	}()
	if _, err := conn.ExecContext(context.Background(), "ALTER TABLE f MODIFY n VARCHAR(20)"); !hasCode(err, 1317) {
		t.Errorf("killed statement: %v", err)
	}
	want(t, c[1], definition, "SHOW CREATE TABLE f")
	want(t, c[1], []string{"12000|12000"}, "SELECT COUNT(*), COUNT(DISTINCT id) FROM f")
	noOrphans(t)

	// Another statement for the table waits for the first.
	var wg sync.WaitGroup
	for i, q := range []string{"ALTER TABLE f MODIFY n VARCHAR(20)", "ALTER TABLE f ADD KEY n (n)", "ALTER TABLE f ADD COLUMN x INT DEFAULT 3"} {
		wg.Go(func() {
			if _, err := c[i%2].Exec(q); err != nil {
				t.Errorf("%s: %v", q, err)
			}
		})
	}
	wg.Wait()
	want(t, c[1], []string{"120|360"}, "SELECT COUNT(*), SUM(x) FROM f WHERE n = '7'")
	// So does DROP TABLE not.
	done := make(chan error)
	go func() {
		_, err := c[0].Exec("ALTER TABLE f MODIFY n INT")
		done <- err
	}()
	time.Sleep(60 * time.Millisecond)
	exec(t, c[1], "DROP TABLE f")
	if err := <-done; err == nil {
		t.Error("ALTER TABLE succeeded on a dropped table")
	}
	noOrphans(t)
}

// TestLostServer checks what becomes of the work on tables of a server that is
// gone: another one completes indexes and undoes changes of tables.
func TestLostServer(t *testing.T) {
	c := both(t)
	lost := started(t, keyspace, "secret", how{outside: true})
	d := beside(t, c[0], lost)
	exec(t, c[0], "CREATE TABLE a (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	exec(t, c[0], "CREATE TABLE i (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	const count = 40000
	fillBig(t, c[0], "a", count)
	fillBig(t, c[0], "i", count)
	definition := rows(t, c[0], "SHOW CREATE TABLE a")
	var failed, built chan error
	begin := time.Now()
	// The server stops in the middle of both. How long they take depends on the machine.
	for _, after := range []time.Duration{300, 150, 600, 75, 1200, 40, 0} {
		if after == 0 {
			t.Fatal("the server never stops in the middle")
		}
		failed, built = make(chan error, 1), make(chan error, 1)
		go func() { _, err := d.Exec("ALTER TABLE a FORCE"); failed <- err }()
		go func() { _, err := d.Exec("CREATE INDEX n ON i (n)"); built <- err }()
		time.Sleep(after * time.Millisecond)
		lost.pause(t)
		if len(failed)+len(built) == 0 {
			exec(t, c[1], "UPDATE a SET n = 1000 WHERE id < 50") // both remain in use
			exec(t, c[1], "UPDATE i SET n = 1000 WHERE id < 50")
			begin = time.Now()
			exec(t, c[1], "ALTER TABLE a COMMENT = 'waits until the change is undone'")
			if time.Since(begin) > 2*time.Second {
				break
			}
			exec(t, c[1], "ALTER TABLE a COMMENT = ''")
		}
		lost.goOn(t)
		<-failed
		<-built
		c[0].Exec("DROP INDEX n ON i")
	}
	t.Logf("undone after %v", time.Since(begin).Round(time.Second))
	for len(rows(t, c[1], "SELECT 1 FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = 'i' AND index_name = 'n'")) == 0 ||
		!strings.Contains(fmt.Sprint(rows(t, c[1], "EXPLAIN FORMAT=TRADITIONAL SELECT id FROM i WHERE n = 1000")), "n") {
		if time.Sleep(200 * time.Millisecond); time.Since(begin) > 60*time.Second {
			t.Fatal("the index is not built")
		}
	}
	time.Sleep(3 * time.Second)
	lost.goOn(t) // the server was only slow
	if err := <-failed; err == nil {
		t.Error("ALTER TABLE of the lost server succeeded")
	} else {
		t.Log("ALTER TABLE of the lost server:", err)
	}
	if err := <-built; err != nil {
		t.Errorf("CREATE INDEX of the lost server: %v", err)
	}
	exec(t, c[0], "ALTER TABLE a COMMENT = ''")
	want(t, c[0], definition, "SHOW CREATE TABLE a")
	for _, table := range []string{"a", "i"} {
		want(t, c[0], []string{fmt.Sprintf("%d|50", count)}, "SELECT COUNT(*), SUM(n = 1000) FROM "+table)
	}
	want(t, c[0], []string{"50"}, "SELECT COUNT(*) FROM i FORCE INDEX (n) WHERE n = 1000")
	noOrphans(t)
}

// TestLostServerInside checks what becomes of the work on tables of a server that is
// gone at a certain step: another one completes indexes and undoes changes of tables.
func TestLostServerInside(t *testing.T) {
	inside(t)
	c := both(t)
	exec(t, c[0], "CREATE TABLE a (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	exec(t, c[0], "CREATE TABLE i (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	fillBig(t, c[0], "a", 12000)
	fillBig(t, c[0], "i", 12000)
	definition := rows(t, c[0], "SHOW CREATE TABLE a")
	hang := make(chan struct{})
	// after returns a server that hangs before it takes a further step.
	after := func(steps int) *store.DB {
		return db.store().Peer().Stoppable(func() error {
			if steps--; steps < 0 {
				<-hang
			}
			return nil
		}, nil)
	}
	failed, built := make(chan error, 1), make(chan error, 1)
	go func() {
		failed <- after(3).AlterTable(t.Name(), "a", func(tab *store.Table) (*store.Change, error) {
			def := *tab
			return &store.Change{Def: &def, Convert: func(r store.Row) (store.Row, error) { return r, nil }}, nil
		})
	}()
	go func() {
		built <- after(2).CreateIndex(t.Name(), "i", func(tab *store.Table) (store.Index, error) {
			return store.Index{Name: "n", Columns: []int{2}}, nil
		})
	}()
	time.Sleep(time.Second)
	exec(t, c[1], "UPDATE a SET n = 1000 WHERE id < 50") // both remain in use
	exec(t, c[1], "UPDATE i SET n = 1000 WHERE id < 50")
	begin := time.Now()
	exec(t, c[1], "ALTER TABLE a COMMENT = 'waits until the change is undone'")
	t.Logf("undone after %v", time.Since(begin).Round(time.Second))
	for len(rows(t, c[1], "SELECT 1 FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = 'i' AND index_name = 'n'")) == 0 ||
		!strings.Contains(fmt.Sprint(rows(t, c[1], "EXPLAIN FORMAT=TRADITIONAL SELECT id FROM i WHERE n = 1000")), "n") {
		if time.Sleep(200 * time.Millisecond); time.Since(begin) > 40*time.Second {
			t.Fatal("the index is not built")
		}
	}
	time.Sleep(3 * time.Second)
	close(hang) // the server was only slow
	if err := <-failed; !errors.Is(err, store.ErrTableChanged) {
		t.Errorf("ALTER TABLE of the lost server: %v", err)
	}
	if err := <-built; err != nil {
		t.Errorf("CREATE INDEX of the lost server: %v", err)
	}
	exec(t, c[0], "ALTER TABLE a COMMENT = ''")
	want(t, c[0], definition, "SHOW CREATE TABLE a")
	for _, table := range []string{"a", "i"} {
		want(t, c[0], []string{"12000|50"}, "SELECT COUNT(*), SUM(n = 1000) FROM "+table)
	}
	want(t, c[0], []string{"50"}, "SELECT COUNT(*) FROM i FORCE INDEX (n) WHERE n = 1000")
	noOrphans(t)
}

// TestAlterCounters checks that automatic values go on after a table was
// rewritten, on every server.
func TestAlterCounters(t *testing.T) {
	c := both(t)
	for _, big := range []bool{false, true} {
		exec(t, c[0], "DROP TABLE IF EXISTS k")
		exec(t, c[0], "CREATE TABLE k (id INT PRIMARY KEY, u INT, n INT, pad VARCHAR(1000))")
		if big {
			fillBig(t, c[0], "k", 12000)
			exec(t, c[0], "UPDATE k SET id = 12000 WHERE id = 0")
		}
		exec(t, c[0], "ALTER TABLE k MODIFY id INT AUTO_INCREMENT")
		insert := func(n int) {
			for i := range 2 * n {
				if _, err := c[i%2].Exec("INSERT INTO k (u) VALUES (-1)"); err != nil {
					var e *mysql.MySQLError
					errors.As(err, &e)
					t.Fatalf("big %v: %v", big, err)
				}
			}
		}
		insert(3)
		for _, q := range []string{
			"ALTER TABLE k MODIFY u BIGINT, MODIFY n VARCHAR(20)", "ALTER TABLE k DROP PRIMARY KEY, ADD KEY (id)", "ALTER TABLE k DROP KEY id, DROP COLUMN id",
			"ALTER TABLE k ADD COLUMN id INT AUTO_INCREMENT PRIMARY KEY FIRST", "ALTER TABLE k MODIFY n INT",
		} {
			exec(t, c[0], q)
			insert(3)
		}
		want(t, c[1], []string{"36"}, "SELECT COUNT(*) FROM k WHERE u = -1")
	}
	noOrphans(t)
}

// TestAlterAutoIncrement sets the counter of a table that has not used it yet, which
// both servers have to notice.
func TestAlterAutoIncrement(t *testing.T) {
	c := both(t)
	exec(t, c[0], "CREATE TABLE a (id INT PRIMARY KEY AUTO_INCREMENT, v INT)")
	for i, n := range []int{100, 50000, 50000} {
		exec(t, c[0], fmt.Sprintf("ALTER TABLE a AUTO_INCREMENT = %d", n))
		r := exec(t, c[i%2], "INSERT INTO a (v) VALUES (1)")
		if id, _ := r.LastInsertId(); id < int64(n) {
			t.Errorf("%d after AUTO_INCREMENT = %d", id, n)
		}
	}
}

// TestAlterFunctionalIndex: the hidden column of a functional index goes with
// the last index that uses it, so its columns can be dropped afterwards.
func TestAlterFunctionalIndex(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE fx (a INT, b INT, UNIQUE KEY one ((a + b)), KEY two ((a + b)))")
	exec(t, c, "INSERT INTO fx VALUES (1, 2), (3, 4)")
	exec(t, c, "ALTER TABLE fx DROP INDEX one")
	exec(t, c, "INSERT INTO fx VALUES (2, 1)")
	if _, err := c.Exec("ALTER TABLE fx DROP COLUMN b"); err == nil {
		t.Error("a column that a functional index needs was dropped")
	}
	exec(t, c, "ALTER TABLE fx DROP INDEX two")
	exec(t, c, "ALTER TABLE fx RENAME COLUMN a TO c, DROP COLUMN b")
	exec(t, c, "ALTER TABLE fx ADD CHECK (c > 0)")
	exec(t, c, "INSERT INTO fx VALUES (5)")
	exec(t, c, "ALTER TABLE fx ADD KEY again ((c * 2)), ADD PRIMARY KEY (c)")
	var n int
	if err := c.QueryRow("SELECT SUM(c) FROM fx WHERE c * 2 > 2").Scan(&n); err != nil || n != 10 {
		t.Error(n, err)
	}
}
