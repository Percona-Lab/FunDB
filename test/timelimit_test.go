package test

import (
	"testing"
	"time"
)

// TestTimeLimits checks what ends statements after a time.
func TestTimeLimits(t *testing.T) {
	d := open(t, false)
	c := session(t, d)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT)")
	exec(t, c, "INSERT INTO t WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) SELECT i, i FROM n")
	const long = "COUNT(*) FROM t a JOIN t b JOIN t c WHERE a.v + b.v + c.v = -1"
	ended := func(q string) {
		t.Helper()
		began := time.Now()
		var n int
		wantCode(t, c.QueryRowContext(t.Context(), q).Scan(&n), 3024, q)
		if d := time.Since(began); d > 5*time.Second {
			t.Errorf("%s ended after %v", q, d)
		}
	}
	ended("SELECT /*+ MAX_EXECUTION_TIME(20) */ " + long)
	ended("SELECT /*+ MAX_EXECUTION_TIME(20) */ " + long + " UNION ALL SELECT 1")
	exec(t, c, "SET max_execution_time = 20")
	ended("SELECT " + long)
	var n int
	// the hint counts instead of the variable
	if err := c.QueryRowContext(t.Context(), "SELECT /*+ MAX_EXECUTION_TIME(60000) */ SLEEP(0.2)").Scan(&n); err != nil || n != 0 {
		t.Errorf("a longer limit in the hint: %d, %v", n, err)
	}
	exec(t, c, "SET max_execution_time = 0")
	exec(t, c, "SET max_statement_time = 0.02")
	ended("SELECT /*+ MAX_EXECUTION_TIME(60000) */ " + long)
	exec(t, c, "SET max_statement_time = 0")
	if err := c.QueryRowContext(t.Context(), "SELECT COUNT(*) FROM t").Scan(&n); err != nil || n != 1000 {
		t.Errorf("without a limit: %d, %v", n, err)
	}
}
