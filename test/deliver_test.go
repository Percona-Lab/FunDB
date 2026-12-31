package test

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

const wideRows = 24_000 // of more than 1 kB

// wide makes a table whose rows do not go to the client at once. Amounts have the sum 0.
func wide(t *testing.T, c *sql.DB) {
	t.Helper()
	exec(t, c, "CREATE TABLE w (id INT PRIMARY KEY, k INT NOT NULL, amount INT NOT NULL, pad VARCHAR(1500) NOT NULL, KEY (k))")
	var wg sync.WaitGroup
	for from := 0; from < wideRows; from += 4000 {
		wg.Go(func() {
			s := session(t, c)
			exec(t, s, "SET cte_max_recursion_depth = 10000")
			if _, err := s.ExecContext(context.Background(), fmt.Sprintf("INSERT INTO w WITH RECURSIVE n AS (SELECT %d i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i, i %% 100, 0, REPEAT(MD5(i), 34) FROM n", from, from+3999)); err != nil {
				t.Error(err)
			}
			s.Close()
		})
	}
	wg.Wait()
	exec(t, c, "ANALYZE TABLE w")
}

type wideRow struct {
	id, k, amount int
	pad           string
}

// readWide reads rows of w and calls each for every one.
func readWide(q querier, query string, each func(n int, r *wideRow), args ...any) (n int, err error) {
	rows, err := q.QueryContext(context.Background(), query, args...)
	if err != nil {
		return 0, err
	}
	defer rows.Close()
	for ; rows.Next(); n++ {
		var r wideRow
		if err := rows.Scan(&r.id, &r.k, &r.amount, &r.pad); err != nil {
			return n, err
		}
		each(n, &r)
	}
	return n, rows.Err()
}

// TestResultsInParts has a client that takes longer for a result than FoundationDB keeps
// versions, while others change the table.
func TestResultsInParts(t *testing.T) {
	t.Parallel()
	_, one, two := longServers(t)
	wide(t, one)
	done, stop := &atomic.Int64{}, make(chan struct{})
	var others sync.WaitGroup
	defer others.Wait()
	defer close(stop)
	for i, c := range []*sql.DB{one, two, one, two} {
		others.Go(func() {
			for n := i; ; n += 7 {
				select {
				case <-stop:
					return
				default:
				}
				tx, err := c.Begin()
				if err != nil {
					continue
				}
				a, b := n*31%wideRows, (n*77+5)%wideRows
				_, err = tx.Exec("UPDATE w SET amount = amount + 1, k = k + 1 WHERE id = ?", a)
				if err == nil {
					_, err = tx.Exec("UPDATE w SET amount = amount - 1, k = k - 1 WHERE id = ?", b)
				}
				if err != nil || a == b {
					tx.Rollback()
				} else if tx.Commit() == nil {
					done.Add(1)
				}
			}
		})
	}
	var readers sync.WaitGroup
	read := func(what string, c querier, query string, pause bool, args ...any) {
		sum, keys, begin := 0, 0, time.Now()
		n, err := readWide(c, query, func(n int, r *wideRow) {
			want := n
			if strings.Contains(query, "DESC") {
				want = wideRows - 1 - n
			}
			if !strings.Contains(query, "k >=") && r.id != want {
				t.Errorf("%s: row %d is %d", what, n, r.id)
			}
			if len(r.pad) != 34*32 {
				t.Errorf("%s: row %d has %d bytes", what, r.id, len(r.pad))
			}
			sum, keys = sum+r.amount, keys+r.k
			if pause && n%2000 == 0 {
				time.Sleep(700 * time.Millisecond)
			}
		}, args...)
		if err != nil || n != wideRows || sum != 0 || keys != wideRows/100*4950 {
			t.Errorf("%s: %d rows, sums %d and %d, %v", what, n, sum, keys, err)
		}
		if took := time.Since(begin); pause && took < tooLate {
			t.Errorf("%s: only %v", what, took)
		}
	}
	for i, c := range []*sql.DB{one, two} {
		for _, pause := range []bool{false, true} {
			readers.Go(func() { read("all", c, "SELECT * FROM w", pause) })
			readers.Go(func() { read("prepared", c, "SELECT * FROM w WHERE id >= ? ORDER BY id", pause, 0) })
			readers.Go(func() { read("backwards", c, "SELECT * FROM w ORDER BY id DESC", pause) })
			readers.Go(func() { read("by index", c, "SELECT * FROM w FORCE INDEX (k) WHERE k >= -1000000", pause) })
		}
		readers.Go(func() {
			s := session(t, c)
			exec(t, s, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
			var want string
			for n := range 3 {
				read("in a transaction", s, "SELECT * FROM w", n == 0)
				got := strings.Join(rows(t, s, "SELECT SUM(k * id), SUM(amount * id) FROM w"), "")
				if want == "" {
					want = got
				}
				if got != want {
					t.Errorf("server %d: %s became %s", i, want, got)
				}
			}
			exec(t, s, "COMMIT")
		})
	}
	readers.Wait()
	if n := done.Load(); n < 100 {
		t.Errorf("only %d transactions have changed anything", n)
	}
}

// TestResultEnds has results that end early for several reasons.
func TestResultEnds(t *testing.T) {
	t.Parallel()
	_, one, _ := longServers(t)
	wide(t, one)
	ignore := func(int, *wideRow) {}
	pid := func(s *sql.Conn) (id int) {
		if err := s.QueryRowContext(context.Background(), "SELECT CONNECTION_ID()").Scan(&id); err != nil {
			t.Fatal(err)
		}
		return id
	}
	gone := func(id int, what string) {
		for end := time.Now().Add(10 * time.Second); ; time.Sleep(50 * time.Millisecond) {
			if n := len(rows(t, one, "SELECT id FROM information_schema.processlist WHERE id = ?", id)); n == 0 {
				return
			}
			if time.Now().After(end) {
				t.Errorf("%s: the connection is still there", what)
				return
			}
		}
	}
	t.Run("error", func(t *testing.T) {
		t.Parallel()
		s := session(t, one)
		n, err := readWide(s, "SELECT id, IF(id = 20000, (SELECT k FROM w x WHERE x.id < w.id - 19990), k), amount, pad FROM w", ignore)
		wantCode(t, err, 1242, "a subquery with several rows")
		if n == 0 || n > 20000 {
			t.Errorf("%d rows before the error", n)
		}
		want(t, s, []string{"1"}, "SELECT 1")
	})
	t.Run("limit", func(t *testing.T) {
		t.Parallel()
		for _, q := range []string{"SELECT * FROM w LIMIT 9000", "SELECT * FROM w ORDER BY id DESC LIMIT 100, 9000", "SELECT w.* FROM w JOIN w x ON x.id = w.id ORDER BY w.id LIMIT 9000"} {
			if n, err := readWide(one, q, ignore); n != 9000 || err != nil {
				t.Errorf("%s: %d rows, %v", q, n, err)
			}
		}
		s := session(t, one)
		if n, err := readWide(s, "SELECT SQL_CALC_FOUND_ROWS * FROM w LIMIT 5000", ignore); n != 5000 || err != nil {
			t.Errorf("%d rows, %v", n, err)
		}
		want(t, s, []string{fmt.Sprint(wideRows)}, "SELECT FOUND_ROWS()")
	})
	t.Run("union", func(t *testing.T) {
		t.Parallel()
		if n, err := readWide(one, "SELECT * FROM w UNION ALL SELECT * FROM w", ignore); n != 2*wideRows || err != nil {
			t.Errorf("%d rows, %v", n, err)
		}
	})
	t.Run("function", func(t *testing.T) {
		t.Parallel()
		exec(t, one, "CREATE TABLE calls (n INT)")
		exec(t, one, "INSERT INTO calls VALUES (0)")
		exec(t, one, "CREATE FUNCTION counted(i INT) RETURNS INT BEGIN IF i % 6000 = 0 THEN UPDATE calls SET n = n + 1; END IF; RETURN i; END")
		if n, err := readWide(one, "SELECT id, counted(id), amount, pad FROM w", ignore); n != wideRows || err != nil {
			t.Errorf("%d rows, %v", n, err)
		}
		want(t, one, []string{"4"}, "SELECT n FROM calls")
	})
	for _, how := range []string{"QUERY", "CONNECTION"} {
		t.Run("kill "+how, func(t *testing.T) {
			t.Parallel()
			s := session(t, one)
			id := pid(s)
			r, err := s.QueryContext(context.Background(), "SELECT * FROM w JOIN (SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3) x")
			if err != nil || !r.Next() {
				t.Fatal(err)
			}
			time.Sleep(time.Second) // now the server waits for the client
			want(t, one, []string{"Query Sending to client"}, "SELECT CONCAT(command, ' ', state) FROM information_schema.processlist WHERE id = ?", id)
			exec(t, one, fmt.Sprintf("KILL %s %d", how, id))
			if how == "CONNECTION" {
				gone(id, "KILL")
			}
			n := 1
			for r.Next() {
				n++
			}
			if r.Close(); r.Err() == nil || n == 3*wideRows {
				t.Errorf("%d rows, %v", n, r.Err())
			}
			if how == "QUERY" {
				wantCode(t, r.Err(), 1317, "KILL QUERY")
				want(t, s, []string{"1"}, "SELECT 1")
			}
		})
	}
	t.Run("timeout", func(t *testing.T) {
		t.Parallel()
		s := session(t, one)
		id := pid(s)
		exec(t, s, "SET net_write_timeout = 2")
		r, err := s.QueryContext(context.Background(), "SELECT * FROM w JOIN (SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3) x")
		if err != nil || !r.Next() {
			t.Fatal(err)
		}
		gone(id, "net_write_timeout")
		r.Close()
	})
	t.Run("client leaves", func(t *testing.T) {
		t.Parallel()
		s := session(t, one)
		id := pid(s)
		ctx, cancel := context.WithCancel(context.Background())
		r, err := s.QueryContext(ctx, "SELECT * FROM w JOIN (SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3) x")
		if err != nil || !r.Next() {
			t.Fatal(err)
		}
		cancel()
		gone(id, "client left")
		r.Close()
	})
	t.Run("definition", func(t *testing.T) {
		t.Parallel()
		exec(t, one, "CREATE TABLE other LIKE w")
		for i := range 6 {
			exec(t, one, "INSERT INTO other SELECT * FROM w WHERE id BETWEEN ? AND ?", i*4000, i*4000+3999)
		}
		exec(t, one, "ANALYZE TABLE other")
		var once sync.Once
		n, err := readWide(one, "SELECT * FROM other", func(_ int, r *wideRow) {
			once.Do(func() {
				exec(t, one, "ALTER TABLE other DROP COLUMN k, ADD COLUMN k INT DEFAULT -1")
				time.Sleep(tooLate)
			})
			if r.k != r.id%100 {
				t.Errorf("row %d has k %d", r.id, r.k)
			}
		})
		if err != nil {
			wantCode(t, err, 1412, "ALTER TABLE meanwhile")
		} else if n != wideRows {
			t.Errorf("%d rows", n)
		}
	})
}

// TestResultsWithoutLong does the same with only five seconds for all reads.
func TestResultsWithoutLong(t *testing.T) {
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		wide(t, c)
		for _, q := range []string{"SELECT * FROM w", "SELECT * FROM w ORDER BY pad", "SELECT * FROM w ORDER BY k, id"} {
			first := true
			if n, err := readWide(c, q, func(int, *wideRow) {
				if first { // all of it has been read
					first = false
					time.Sleep(tooLate)
				}
			}); n != wideRows || err != nil {
				t.Errorf("%s: %d rows, %v", q, n, err)
			}
		}
	})
}

func TestSeveralResults(t *testing.T) {
	c := open(t, true)
	wide(t, c)
	var name string
	if err := c.QueryRow("SELECT DATABASE()").Scan(&name); err != nil {
		t.Fatal(err)
	}
	m, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s?multiStatements=true", addr, name))
	if err != nil {
		t.Fatal(err)
	}
	defer m.Close()
	r, err := m.Query("SELECT id, pad FROM w; SELECT 7, 'x'; SELECT id, pad FROM w WHERE id < 5000; SELECT id, pad FROM nothing")
	if err != nil {
		t.Fatal(err)
	}
	defer r.Close()
	var got []int
	for more := true; more; more = r.NextResultSet() {
		n := 0
		for r.Next() {
			n++
		}
		got = append(got, n)
	}
	if fmt.Sprint(got[:3]) != fmt.Sprintf("[%d 1 5000]", wideRows) {
		t.Error(got)
	}
	wantCode(t, r.Err(), 1146, "the last statement")
}
