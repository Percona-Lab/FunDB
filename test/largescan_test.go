package test

import (
	"database/sql"
	"fmt"
	"testing"
)

// TestHugeScan changes all rows right after a large transaction, whose changes are still
// being moved: none may be missed.
func TestHugeScan(t *testing.T) {
	for i := range 2 {
		t.Run(fmt.Sprint(i), func(t *testing.T) {
			t.Parallel()
			_, one, two := largeServers(t)
			for range 2 {
				exec(t, one, "DROP TABLE IF EXISTS a")
				exec(t, one, "CREATE TABLE a (id INT PRIMARY KEY, k INT NOT NULL, v INT NOT NULL, u VARCHAR(50), pad TEXT, KEY (k), KEY (v), UNIQUE KEY (u))")
				s := session(t, []*sql.DB{one, two}[i])
				exec(t, s, "SET cte_max_recursion_depth = 1000000")
				affected(t, s, largeRows, "INSERT INTO a "+fmt.Sprintf(manyRows, largeRows-1))
				for n := range 3 {
					exec(t, s, "BEGIN")
					res, err := s.ExecContext(t.Context(), "UPDATE a SET v = v + 1, u = CONCAT(u, '-x')")
					if err != nil {
						t.Fatal(err)
					}
					if got, _ := res.RowsAffected(); got != largeRows {
						t.Errorf("round %d: %d rows", n, got)
					}
					exec(t, s, "ROLLBACK")
				}
			}
		})
	}
}
