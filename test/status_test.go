package test

import (
	"database/sql"
	"strconv"
	"testing"
)

// TestStatus checks the counters that HammerDB and monitoring tools read.
func TestStatus(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	c.SetMaxOpenConns(1)
	read := func(name string) int64 {
		t.Helper()
		var n, v string
		if err := c.QueryRow("SHOW STATUS LIKE '"+name+"'").Scan(&n, &v); err != nil {
			t.Fatal(name, err)
		}
		i, err := strconv.ParseInt(v, 10, 64)
		if err != nil {
			t.Fatal(name, v)
		}
		return i
	}
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY)")
	exec(t, c, "CREATE PROCEDURE p() BEGIN INSERT INTO t VALUES (7); COMMIT; END")
	before := map[string]int64{}
	want := map[string]int64{"Com_insert": 3, "Com_commit": 2, "Com_rollback": 1, "Com_begin": 2, "Com_call_procedure": 1, "Com_select": 0}
	for name := range want {
		before[name] = read(name)
	}
	for _, q := range []string{"BEGIN", "INSERT INTO t VALUES (1)", "COMMIT", "BEGIN", "INSERT INTO t VALUES (2)", "ROLLBACK", "CALL p()"} {
		exec(t, c, q)
	}
	for name, n := range want {
		if got := read(name) - before[name]; got != n {
			t.Errorf("%s grew by %d, want %d", name, got, n)
		}
	}
	// HammerDB expects exactly these two rows in this order.
	rows, err := c.Query("SHOW GLOBAL STATUS WHERE Variable_name = 'Com_commit' OR Variable_name = 'Com_rollback'")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	var names []string
	for rows.Next() {
		var name string
		var v sql.NullString
		if err := rows.Scan(&name, &v); err != nil {
			t.Fatal(err)
		}
		names = append(names, name)
	}
	if len(names) != 2 || names[0] != "Com_commit" || names[1] != "Com_rollback" {
		t.Error(names)
	}
}

// TestLatin1 checks that definitions in latin1 are accepted with a warning.
func TestLatin1(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a VARCHAR(9) COLLATE latin1_bin) CHARSET=latin1")
	var level, text string
	var code int
	if err := c.QueryRow("SHOW WARNINGS").Scan(&level, &code, &text); err != nil || level != "Warning" {
		t.Error(level, text, err)
	}
	exec(t, c, "INSERT INTO t VALUES (1, 'é')")
	var n int
	if err := c.QueryRow("SELECT COUNT(*) FROM t WHERE a = 'é' AND a <> 'E'").Scan(&n); err != nil || n != 1 {
		t.Error(n, err)
	}
}
