package test

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
	"sync"
	"testing"
)

// TestCounts checks the number of rows that tables keep while many sessions
// change them, and that it can be found out for a table without one meanwhile.
func TestCounts(t *testing.T) {
	c := open(t, false)
	ctx := context.Background()
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT)")
	for round := range 5 {
		exec(t, c, "TRUNCATE TABLE t")
		for part := range 6 {
			q := "INSERT INTO t VALUES (-1,0)"
			if part > 0 {
				q = fmt.Sprintf("INSERT INTO t VALUES (%d,0)", part*10000)
			}
			for i := 1; i < 4000; i++ {
				q += fmt.Sprintf(",(%d,0)", part*10000+i)
			}
			exec(t, c, q)
		}
		if db.inner != nil { // the table is as one from before there were counts
			if err := db.store().Uncount(t.Name(), "t"); err != nil {
				t.Fatal(err)
			}
		}
		var wg sync.WaitGroup
		stop := make(chan struct{})
		for w := range 8 {
			wg.Go(func() {
				s, err := c.Conn(ctx)
				if err != nil {
					t.Error(err)
					return
				}
				defer s.Close()
				for i := 0; ; i++ {
					select {
					case <-stop:
						return
					default:
					}
					id := 5000 + w*100 + i%50 + (i%6)*10000
					var err error
					switch i % 4 {
					case 0:
						_, err = s.ExecContext(ctx, "REPLACE INTO t VALUES (?,1)", id)
					case 1:
						_, err = s.ExecContext(ctx, "DELETE FROM t WHERE id=?", (id*7)%60000)
					case 2:
						_, err = s.ExecContext(ctx, "UPDATE IGNORE t SET id=? WHERE id=?", 60000+w*1000+i%900, id)
					case 3:
						var tx *sql.Tx
						if tx, err = s.BeginTx(ctx, nil); err != nil {
							break
						}
						for _, q := range []string{"DELETE FROM t WHERE id BETWEEN %d AND %[1]d+3", "SAVEPOINT a", "REPLACE INTO t VALUES (%d,2)", "ROLLBACK TO a", "REPLACE INTO t VALUES (%d+1,2)"} {
							if strings.Contains(q, "%") {
								q = fmt.Sprintf(q, id)
							}
							if _, err = tx.ExecContext(ctx, q); err != nil {
								break
							}
						}
						if err != nil {
							tx.Rollback()
						} else {
							err = tx.Commit()
						}
					}
					if err != nil && !hasCode(err, 1213) && !hasCode(err, 1412) {
						t.Error(err)
						return
					}
				}
			})
		}
		exec(t, c, "ANALYZE TABLE t")
		close(stop)
		wg.Wait()
		n := one(t, c, "SELECT SUM(id > -100) FROM t")
		if db.open() {
			got, err := db.examine(t.Name(), "t")
			if err != nil || len(got.bad) > 0 {
				t.Fatalf("round %d: %v %v", round, err, got.bad)
			}
			if got.uncounted > 0 {
				t.Errorf("round %d: not counted", round)
			}
			n = fmt.Sprint(got.rows)
		}
		want(t, c, []string{n}, "SELECT COUNT(*) FROM t")
		want(t, c, []string{n}, "SELECT COUNT(*) FROM t FORCE INDEX (PRIMARY) WHERE id > -100")
	}
}

// TestCountSnapshot checks that COUNT(*) belongs to the transaction's snapshot.
func TestCountSnapshot(t *testing.T) {
	c := open(t, false)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY)")
	exec(t, c, "INSERT INTO t VALUES (1),(2)")
	tx, err := c.Begin()
	if err != nil {
		t.Fatal(err)
	}
	defer tx.Rollback()
	want(t, tx, []string{"2"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "INSERT INTO t VALUES (3),(4)")
	want(t, tx, []string{"2"}, "SELECT COUNT(*) FROM t")
	exec(t, tx, "INSERT INTO t VALUES (5)")
	want(t, tx, []string{"3"}, "SELECT COUNT(*) FROM t")
	exec(t, tx, "DELETE FROM t WHERE id=3")
	want(t, tx, []string{"3"}, "SELECT COUNT(*) FROM t")
	if err := tx.Commit(); err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"4"}, "SELECT COUNT(*) FROM t")
}
