package test

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// loadDirectory is that of the servers for LOAD DATA without LOCAL.
var loadDirectory = filepath.Join(os.TempDir(), fmt.Sprintf("fundb-load-%d", os.Getpid()))

// loadFile makes a file for LOAD DATA.
func loadFile(t *testing.T, name, text string) {
	t.Helper()
	if err := os.MkdirAll(loadDirectory, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(loadDirectory) })
	if err := os.WriteFile(filepath.Join(loadDirectory, name), []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
}

// local returns the statement that loads what r has, sent by the client.
func local(t *testing.T, r io.Reader, rest string) string {
	name := t.Name()
	mysql.RegisterReaderHandler(name, func() io.Reader { return r })
	t.Cleanup(func() { mysql.DeregisterReaderHandler(name) })
	return "LOAD DATA LOCAL INFILE 'Reader::" + name + "' " + rest
}

func manyLines(from, to int) string {
	var b strings.Builder
	for i := from; i <= to; i++ {
		fmt.Fprintf(&b, "%d\tname %d\t%d\n", i, i, i%10)
	}
	return b.String()
}

func allowLocal(t *testing.T, c *sql.DB) {
	exec(t, c, "SET GLOBAL local_infile = ON")
	t.Cleanup(func() { exec(t, c, "SET GLOBAL local_infile = OFF") })
}

func TestLoadData(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT NOT NULL DEFAULT 7, twice INT AS (n * 2), KEY (n))")
	load := func(text, rest string) error {
		t.Helper()
		loadFile(t, "f", text)
		_, err := c.ExecContext(context.Background(), "LOAD DATA INFILE 'f' "+rest)
		return err
	}
	good := func(text, rest string, expected ...string) {
		t.Helper()
		exec(t, c, "DELETE FROM t")
		if err := load(text, rest); err != nil {
			t.Errorf("%s: %v", rest, err)
		}
		want(t, c, append([]string{}, expected...), "SELECT id, name, n, twice FROM t ORDER BY id")
	}
	bad := func(code uint16, text, rest string) {
		t.Helper()
		exec(t, c, "DELETE FROM t")
		wantCode(t, load(text, rest), code, rest)
		want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	}
	good("1\ta\t10\n2\t\\N\t20\n", "INTO TABLE t", "1|a|10|20", "2|NULL|20|40")
	good("id,name\r\n1,\"a, \"\"b\"\"\",5\r\n2,NULL,6\r\n", `INTO TABLE t FIELDS TERMINATED BY ',' OPTIONALLY ENCLOSED BY '"' LINES TERMINATED BY '\r\n' IGNORE 1 ROWS`, `1|a, "b"|5|10`, "2|NULL|6|12")
	good("1\ta\n2\tb\n", "INTO TABLE t (id, name)", "1|a|7|14", "2|b|7|14")
	good("1\ta\n2\tb\n", "INTO TABLE t (id, @x) SET name = CONCAT(@x, id), n = id + 1", "1|a1|2|4", "2|b2|3|6")
	good("1\ta\t1\n", "INTO TABLE t (id, name, @skip) SET n = DEFAULT", "1|a|7|14")
	good("1\ta\t1\n1\tb\t2\n", "REPLACE INTO TABLE t", "1|b|2|4")
	good("1\ta\t1\n1\tb\t2\n2\n3\tc\tx\n", "IGNORE INTO TABLE t", "1|a|1|2", "2|NULL|0|0", "3|c|0|0")
	good("1\tcaf\xe9\t1\n", "INTO TABLE t CHARACTER SET latin1", "1|café|1|2")
	good("", "INTO TABLE t")

	bad(1261, "1\ta\t1\n2\tb\n", "INTO TABLE t")
	bad(1262, "1\ta\t1\t1\n", "INTO TABLE t")
	bad(1263, "1\ta\t\\N\n", "INTO TABLE t")
	bad(1366, "1\ta\tx\n", "INTO TABLE t")
	bad(1062, "1\ta\t1\n1\tb\t2\n", "INTO TABLE t")
	bad(1300, "1\tcaf\xe9\t1\n", "INTO TABLE t")
	bad(1054, "1\n", "INTO TABLE t (nope)")
	bad(1083, "1\n", "INTO TABLE t FIELDS ENCLOSED BY 'ab'")
	fails(t, c, 13, "LOAD DATA INFILE 'none' INTO TABLE t")
	fails(t, c, 1290, "LOAD DATA INFILE '/etc/passwd' INTO TABLE t")
	fails(t, c, 1290, "LOAD DATA INFILE '../f' INTO TABLE t")
	if err := os.Symlink("/etc/passwd", filepath.Join(loadDirectory, "link")); err != nil {
		t.Fatal(err)
	}
	fails(t, c, 29, "LOAD DATA INFILE 'link' INTO TABLE t")

	// It is part of a transaction like any other statement.
	exec(t, c, "BEGIN")
	exec(t, c, "LOAD DATA INFILE 'f' INTO TABLE t (id)")
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")

	// The file of a client needs both sides.
	_, err := c.ExecContext(context.Background(), local(t, strings.NewReader("1\ta\t1\n"), "INTO TABLE t"))
	wantCode(t, err, 3948, "LOCAL")
	allowLocal(t, c)
	affected(t, c, 1, local(t, strings.NewReader("1\ta\t1\n1\tb\t2\n"), "INTO TABLE t"))
	want(t, c, []string{"1|a|1|2"}, "SELECT * FROM t")
	// After an error the connection goes on where the client does.
	_, err = c.ExecContext(context.Background(), local(t, strings.NewReader(manyLines(1, 50000)), "REPLACE INTO TABLE t (id, @x) SET n = NULL"))
	wantCode(t, err, 1048, "NULL")
	want(t, c, []string{"1|a|1|2"}, "SELECT * FROM t")
}

func TestLoadDataRights(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY)")
	loadFile(t, "f", "1\n")
	exec(t, c, "DROP USER IF EXISTS loader")
	exec(t, c, "CREATE USER loader IDENTIFIED BY 'x'")
	defer exec(t, c, "DROP USER loader")
	exec(t, c, "GRANT SELECT ON "+t.Name()+".* TO loader")
	u, err := sql.Open("mysql", "loader:x@tcp("+addr+")/"+t.Name())
	if err != nil {
		t.Fatal(err)
	}
	defer u.Close()
	fails(t, u, 1142, "LOAD DATA INFILE 'f' INTO TABLE t")
	exec(t, c, "GRANT INSERT ON "+t.Name()+".* TO loader")
	fails(t, u, 1227, "LOAD DATA INFILE 'f' INTO TABLE t")
	exec(t, c, "GRANT FILE ON *.* TO loader")
	exec(t, u, "LOAD DATA INFILE 'f' INTO TABLE t")
}

// TestLoadInParts checks that COMMIT EVERY commits as it goes, and that nothing else does.
func TestLoadInParts(t *testing.T) {
	c := open(t, true)
	allowLocal(t, c)
	one, err := c.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer one.Close()
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT)")
	const count = "SELECT COUNT(*), COALESCE(SUM(id), 0) FROM t"
	lines := manyLines(1, 20000) + "x\ty\tz\n" + manyLines(20001, 20100)
	// An error leaves nothing of a file, or with COMMIT EVERY what the message says.
	loadFile(t, "f", lines)
	fails(t, one, 1366, "LOAD DATA INFILE 'f' INTO TABLE t")
	want(t, c, []string{"0|0"}, count)
	_, err = one.ExecContext(context.Background(), "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY 3000 ROWS")
	if !hasCode(err, 1366) || !strings.Contains(err.Error(), "at row 20001; the first 18000 lines are committed, IGNORE 18000 LINES goes on") {
		t.Error(err)
	}
	want(t, c, []string{"18000|162009000"}, count)
	loadFile(t, "f", manyLines(1, 20100))
	affected(t, one, 2100, "LOAD DATA INFILE 'f' INTO TABLE t IGNORE 18000 LINES COMMIT EVERY AUTO")
	want(t, c, []string{"20100|202015050"}, count)
	exec(t, c, "TRUNCATE TABLE t")

	fails(t, one, 1064, "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY")
	fails(t, one, 1064, "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY 0 ROWS")
	fails(t, one, 1064, "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY 5 ROWS (id)")
	fails(t, one, 1231, "SET fundb_load_commit = 'often'")
	exec(t, one, "BEGIN")
	fails(t, one, 1179, "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY AUTO")
	exec(t, one, "SET fundb_load_commit = '1000 ROWS OR 1 SECOND'")
	exec(t, one, "LOAD DATA INFILE 'f' INTO TABLE t") // a part of the transaction
	exec(t, one, "ROLLBACK")
	want(t, c, []string{"0|0"}, count)

	// The setting is for tools that write their own statement. What a slow client has sent
	// is committed after the time given.
	r, w := io.Pipe()
	done := make(chan error)
	statement := local(t, r, "INTO TABLE t")
	go func() {
		_, err := one.ExecContext(context.Background(), statement)
		done <- err
	}()
	t.Cleanup(func() { r.Close() })
	fmt.Fprint(w, manyLines(1, 10))
	deadline := time.Now().Add(20 * time.Second)
	for rows(t, c, count)[0] != "10|55" {
		if time.Now().After(deadline) {
			t.Fatal("nothing is committed")
		}
		time.Sleep(50 * time.Millisecond)
	}
	fmt.Fprint(w, manyLines(11, 20))
	w.Close()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"20|210"}, count)
	exec(t, one, "SET fundb_load_commit = DEFAULT")

	// More than fits into a transaction.
	exec(t, c, "TRUNCATE TABLE t")
	exec(t, c, "ALTER TABLE t MODIFY name VARCHAR(2000)")
	var b strings.Builder
	for i := range 12000 {
		fmt.Fprintf(&b, "%d\t%s\t1\n", i, strings.Repeat("x", 1000))
	}
	loadFile(t, "f", b.String())
	exec(t, one, "SET fundb_fast_load = OFF")
	_, err = one.ExecContext(context.Background(), "LOAD DATA INFILE 'f' INTO TABLE t")
	var my *mysql.MySQLError
	if !errors.As(err, &my) || my.Number != 1197 && my.Number != 1213 || !strings.Contains(my.Message, "COMMIT EVERY AUTO") {
		t.Error(err)
	}
	want(t, c, []string{"0|0"}, count)
	affected(t, one, 12000, "LOAD DATA INFILE 'f' INTO TABLE t COMMIT EVERY 12000 ROWS")
	want(t, c, []string{"12000|71994000"}, count)
	affected(t, one, 0, "LOAD DATA INFILE 'f' IGNORE INTO TABLE t COMMIT EVERY AUTO")
	// A row that is there already counts once, as in MySQL, and one that differs twice.
	affected(t, one, 12000, "LOAD DATA INFILE 'f' REPLACE INTO TABLE t COMMIT EVERY AUTO")
	exec(t, c, "UPDATE t SET n = 2 WHERE id < 100")
	affected(t, one, 12100, "LOAD DATA INFILE 'f' REPLACE INTO TABLE t COMMIT EVERY AUTO")
}

// TestFractions: which types round numbers and which cut them off. MySQL and MariaDB do the same.
func TestFractions(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (n INT, b BIT(1), b8 BIT(3), e ENUM('a','b','c'), s SET('a','b','c'), y YEAR, i INT)")
	exec(t, c, "INSERT INTO t VALUES (1, 1.9e0, 2.5e0, 3.9e0, 3.9e0, 2001.9e0, 1.9e0), (2, -0.5e0, 3.7, 1.5, 3.9, 2001.9, 1.5), (3, 0.4, 7.6e0, 1.5e0, 0.9, NULL, -1.5)")
	want(t, c, []string{"1|1|2|c|3|2001|2", "2|0|4|a|3|2002|2", "3|0|7|a|0|0|-2"}, "SELECT n, b+0, b8+0, e, s+0, IFNULL(y,0), i FROM t ORDER BY n")
	fails(t, c, 1406, "INSERT INTO t (b) VALUES (1.9)")
	fails(t, c, 1406, "INSERT INTO t (b8) VALUES (7.6)")
	fails(t, c, 1406, "INSERT INTO t (b) VALUES (-1e0)")
	fails(t, c, 1265, "INSERT INTO t (e) VALUES (0.9e0)")
	fails(t, c, 1265, "INSERT INTO t (e) VALUES ('2.7')")
}

// TestUnknownInsertColumn: such a name once meant the first column.
func TestUnknownInsertColumn(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v INT)")
	fails(t, c, 1054, "INSERT INTO t (nope) VALUES (1)")
	fails(t, c, 1054, "INSERT INTO t (id, nope) VALUES (1, 2)")
	fails(t, c, 1054, "REPLACE INTO t SET nope = 1")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")

	// The new table gets the rows, not the temporary one that hides it.
	s := session(t, c)
	exec(t, s, "CREATE TEMPORARY TABLE same (a INT)")
	exec(t, s, "INSERT INTO same VALUES (7)")
	exec(t, s, "CREATE TABLE same AS SELECT a, 1 AS b FROM same")
	want(t, s, []string{"7"}, "SELECT * FROM same")
	exec(t, s, "DROP TABLE same")
	want(t, s, []string{"7|1"}, "SELECT * FROM same")
}

// TestIgnoreInOneStatement has rows of a statement in each other's way.
func TestIgnoreInOneStatement(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, u INT, v INT, UNIQUE KEY (u))")
	exec(t, c, "INSERT INTO t VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3)")
	affected(t, c, 1, "INSERT IGNORE INTO t VALUES (1, 9, 9), (4, 2, 9), (5, 5, 5), (5, 6, 9), (6, 5, 9)")
	want(t, c, []string{"1|1|1", "2|2|2", "3|3|3", "5|5|5"}, "SELECT * FROM t ORDER BY id")
	affected(t, c, 6, "REPLACE INTO t VALUES (1, 2, 7), (7, 7, 7), (7, 8, 8)")
	want(t, c, []string{"1|2|7", "3|3|3", "5|5|5", "7|8|8"}, "SELECT * FROM t ORDER BY id")
	exec(t, c, "INSERT INTO t VALUES (1, 20, 1), (8, 3, 1), (9, 9, 1), (9, 10, 1) ON DUPLICATE KEY UPDATE v = v + 100")
	want(t, c, []string{"1|2|107", "3|3|103", "5|5|5", "7|8|8", "9|9|101"}, "SELECT * FROM t ORDER BY id")
}
