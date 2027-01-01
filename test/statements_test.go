package test

import (
	"context"
	"database/sql"
	"strings"
	"sync"
	"testing"
	"time"
)

var statisticsMu sync.Mutex

// statistics empties the statistics about statements for a test that needs them. All
// tests together have more kinds of statements than a server tells apart.
func statistics(t *testing.T, c *sql.DB) {
	statisticsMu.Lock()
	t.Cleanup(statisticsMu.Unlock)
	exec(t, c, "TRUNCATE TABLE performance_schema.events_statements_summary_by_digest")
}

// TestStatements checks the statistics about statements, tables and lock waits.
func TestStatements(t *testing.T) {
	t.Parallel()
	server := started(t, keyspace, "secret", how{metrics: true})
	c := beside(t, open(t, true), server)
	schema := one(t, c, "SELECT DATABASE()")
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT, KEY a (a), KEY unused (b))")
	exec(t, c, "INSERT INTO t VALUES (1,1,1),(2,2,2),(3,3,3)")
	exec(t, c, "INSERT INTO t VALUES (4,4,4),(5,5,5)")
	for _, id := range []string{"1", "2", "3", "4"} {
		one(t, c, "SELECT a FROM t WHERE id = "+id)
		one(t, c, "select  a from `t` /* again */ where id="+id)
	}
	one(t, c, "SELECT SUM(a) FROM t WHERE a > 0")
	if _, err := c.Exec("SELECT nothing FROM t"); err == nil {
		t.Error("no error")
	}
	if _, err := c.Exec("INSERT INTO t VALUES (1,1,1)"); err == nil {
		t.Error("no error")
	}
	exec(t, c, "UPDATE t SET b = b + 1 WHERE id = 1")
	exec(t, c, "DELETE FROM t WHERE id = 5")

	const list = " FROM information_schema.FUNDB_STATEMENTS WHERE SCHEMA_NAME = DATABASE() AND DIGEST_TEXT = "
	for _, x := range [][3]string{
		{"EXECUTIONS", "SELECT a FROM t WHERE id = ?", "8"},
		{"ROWS_SENT", "SELECT a FROM t WHERE id = ?", "8"},
		{"ROWS_EXAMINED >= 8", "SELECT a FROM t WHERE id = ?", "1"},
		{"READ_REQUESTS >= 8 AND BYTES_READ > 100 AND TOTAL_MS > 0 AND MIN_MS <= P50_MS AND P50_MS <= P95_MS AND P95_MS <= P99_MS AND P99_MS <= MAX_MS AND LAST_SEEN >= FIRST_SEEN", "SELECT a FROM t WHERE id = ?", "1"},
		{"CONCAT(ROWS_AFFECTED, ' ', ERRORS, ' ', EXECUTIONS)", "INSERT INTO t VALUES (...), ...", "5 0 2"},
		{"ERRORS", "INSERT INTO t VALUES (...)", "1"},
		{"ERRORS", "SELECT nothing FROM t", "1"},
		{"SAMPLE_TEXT", "DELETE FROM t WHERE id = ?", "DELETE FROM t WHERE id = 5"},
	} {
		if got := one(t, c, "SELECT "+x[0]+list+"'"+x[1]+"'"); got != x[2] {
			t.Errorf("%s of %s: %s, want %s", x[0], x[1], got, x[2])
		}
	}
	mine := "FROM performance_schema.events_statements_summary_by_digest WHERE SCHEMA_NAME = DATABASE() AND DIGEST_TEXT = 'SELECT a FROM t WHERE id = ?'"
	if got := one(t, c, "SELECT CONCAT(COUNT_STAR, SUM_TIMER_WAIT > 1000000, LENGTH(DIGEST), SUM_TIMER_WAIT >= MAX_TIMER_WAIT) "+mine); got != "81641" {
		t.Error(got)
	}
	// A prepared statement sees new numbers each time.
	p, err := c.Prepare("SELECT EXECUTIONS" + list + "?")
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"8", "9"} {
		var got string
		if err := p.QueryRow("SELECT a FROM t WHERE id = ?").Scan(&got); err != nil || got != want {
			t.Error(got, err)
		}
		one(t, c, "SELECT a FROM t WHERE id = 1")
	}

	const uses = "FROM performance_schema.table_io_waits_summary_by_index_usage WHERE OBJECT_SCHEMA = DATABASE() AND OBJECT_NAME = 't' AND INDEX_NAME = "
	if got := one(t, c, "SELECT COUNT_READ >= 4 "+uses+"'a'"); got != "1" {
		t.Error("index a", got)
	}
	if got := one(t, c, "SELECT COUNT_STAR "+uses+"'unused'"); got != "0" {
		t.Error("index unused", got)
	}
	if got := one(t, c, "SELECT COUNT_INSERT >= 5 AND COUNT_UPDATE >= 1 AND COUNT_DELETE >= 1 FROM performance_schema.table_io_waits_summary_by_table WHERE OBJECT_SCHEMA = DATABASE() AND OBJECT_NAME = 't'"); got != "1" {
		t.Error("table", got)
	}

	// Who waits for whom.
	ctx := context.Background()
	holder, err := c.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Close()
	if _, err := holder.ExecContext(ctx, "BEGIN"); err != nil {
		t.Fatal(err)
	}
	if _, err := holder.ExecContext(ctx, "UPDATE t SET b = 0 WHERE id = 2"); err != nil {
		t.Fatal(err)
	}
	done := make(chan error, 1)
	go func() { _, err := c.Exec("UPDATE t SET b = 1 WHERE id = 2"); done <- err }()
	const waits = " FROM information_schema.FUNDB_LOCK_WAITS WHERE WAITING_STATEMENT = 'UPDATE t SET b = 1 WHERE id = 2' AND TABLE_SCHEMA = DATABASE()"
	for end := time.Now().Add(10 * time.Second); one(t, c, "SELECT COUNT(*)"+waits) != "1"; time.Sleep(20 * time.Millisecond) {
		if time.Now().After(end) {
			t.Fatal("no wait is shown")
		}
	}
	var id, blocking, table string
	if err := holder.QueryRowContext(ctx, "SELECT CONNECTION_ID()").Scan(&id); err != nil {
		t.Fatal(err)
	}
	if err := c.QueryRow("SELECT BLOCKING_ID, TABLE_NAME"+waits+" AND BLOCKING_IDLE_MS >= 0").Scan(&blocking, &table); err != nil || blocking != id || table != "t" {
		t.Error(id, blocking, table, err)
	}
	if got := one(t, c, "SELECT STATE FROM information_schema.PROCESSLIST WHERE INFO = 'UPDATE t SET b = 1 WHERE id = 2'"); got != "Waiting for row lock" {
		t.Error(got)
	}
	time.Sleep(20 * time.Millisecond)
	if _, err := holder.ExecContext(ctx, "COMMIT"); err != nil {
		t.Fatal(err)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	if got := one(t, c, "SELECT LOCK_WAIT_MS >= 20"+list+"'UPDATE t SET b = ? WHERE id = ?'"); got != "1" {
		t.Error("lock wait", got)
	}

	// Passwords are not shown, and what others do only with a privilege.
	exec(t, c, "CREATE USER 'watcher_"+schema+"' IDENTIFIED BY 'Hidden-123'")
	defer exec(t, c, "DROP USER 'watcher_"+schema+"'")
	if got := one(t, c, "SELECT COUNT(*) FROM information_schema.FUNDB_STATEMENTS WHERE SAMPLE_TEXT LIKE '%Hidden%' AND SAMPLE_TEXT NOT LIKE '%FUNDB_STATEMENTS%'"); got != "0" {
		t.Error("a password is shown")
	}
	w1, err := sql.Open("mysql", "watcher_"+schema+":Hidden-123@tcp("+server.addr+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer w1.Close()
	for _, table := range []string{"information_schema.FUNDB_STATEMENTS", "information_schema.FUNDB_LOCK_WAITS", "performance_schema.events_statements_summary_by_digest"} {
		if _, err := w1.Exec("SELECT * FROM " + table); err == nil || !strings.Contains(err.Error(), "1227") {
			t.Error(table, err)
		}
	}

	for _, name := range []string{"Bytes_received", "Bytes_sent", "Innodb_rows_read", "Innodb_rows_inserted", "Innodb_row_lock_waits", "Innodb_row_lock_time"} {
		if got := one(t, c, "SELECT VARIABLE_VALUE > 0 FROM performance_schema.global_status WHERE VARIABLE_NAME = '"+name+"'"); got != "1" {
			t.Errorf("%s: %s", name, got)
		}
	}
	told := page(t, server.metrics+"/metrics")
	waited := `fundb_lock_wait_seconds_total{tenant="",kind="update"} `
	if external != "" {
		waited = `fundb_statement_time_seconds_total{tenant="",kind="update",part="lock"} 0.0`
	}
	for _, line := range []string{`fundb_statement_seconds_bucket{tenant="",kind="select",le="+Inf"} `, `fundb_statement_seconds_bucket{tenant="",kind="insert",le="0.001024"} `,
		`fundb_statement_seconds_count{tenant="",kind="update"} `, `fundb_rows_examined_total{tenant="",kind="select"} `, waited, `fundb_sent_bytes_total{tenant=""} `} {
		if !strings.Contains(told, "\n"+line) {
			t.Errorf("metrics have no %s", line)
		}
	}
}

// TestReplaceParent: REPLACE deletes the old row, also for rows that refer to it. MySQL 9.7
// says so too, but with innodb_native_foreign_keys=OFF, its default, it leaves them alone if
// the new row has the same key. MySQL 8.0, 8.4 and MariaDB do what is tested here.
func TestReplaceParent(t *testing.T) {
	c := both(t)[0]
	exec(t, c, "CREATE TABLE p (id INT PRIMARY KEY, e INT UNIQUE, day DATE)")
	exec(t, c, "INSERT INTO p VALUES (1, 1, '2026-01-01'), (2, 2, '2026-01-02'), (3, 3, '2026-01-03'), (5, 5, '2026-01-05')")
	exec(t, c, "CREATE TABLE k (p INT, FOREIGN KEY (p) REFERENCES p (id) ON DELETE CASCADE)")
	exec(t, c, "CREATE TABLE n (p INT, FOREIGN KEY (p) REFERENCES p (id) ON DELETE SET NULL)")
	exec(t, c, "CREATE TABLE r (p INT, FOREIGN KEY (p) REFERENCES p (id))")
	exec(t, c, "INSERT INTO k VALUES (1), (2), (3), (5)")
	exec(t, c, "INSERT INTO n VALUES (1), (2), (3), (5)")
	exec(t, c, "INSERT INTO r VALUES (5)")
	const left = "SELECT (SELECT GROUP_CONCAT(p ORDER BY p) FROM k), (SELECT GROUP_CONCAT(p ORDER BY p) FROM n)"
	affected(t, c, 2, "REPLACE INTO p VALUES (1, 1, '2026-01-01')")
	want(t, c, []string{"2,3,5|2,3,5"}, left)
	affected(t, c, 2, "REPLACE INTO p VALUES (2, 2, '2026-05-05')")
	want(t, c, []string{"3,5|3,5"}, left)
	affected(t, c, 2, "REPLACE INTO p VALUES (4, 3, '2026-05-05')")
	want(t, c, []string{"5|5"}, left)
	fails(t, c, 1451, "REPLACE INTO p VALUES (5, 5, '2026-01-05')")
	want(t, c, []string{"5|5"}, left)
}
