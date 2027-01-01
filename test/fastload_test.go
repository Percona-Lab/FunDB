package test

import (
	"context"
	"database/sql"
	"fmt"
	"os"
	"strings"
	"testing"
	"time"
)

func fastLoads(t *testing.T, c *sql.DB) string {
	t.Helper()
	return rows(t, c, "SHOW GLOBAL STATUS LIKE 'Fundb_fast_loads'")[0]
}

func intact(t *testing.T, table string) {
	t.Helper()
	if _, bad, err := checkTable(db, strings.ReplaceAll(t.Name(), "/", "_"), table); err != nil || len(bad) > 0 {
		t.Errorf("%s: %v %v", table, err, bad[:min(len(bad), 5)])
	}
}

// littleMemory lets loads keep almost no index entries.
func littleMemory(t *testing.T) {
	if !db.open() {
		return
	}
	before := db.do(t, "/load-memory", map[string]string{"bytes": "200000"})
	t.Cleanup(func() { db.do(t, "/load-memory", map[string]string{"bytes": before}) })
}

// TestFastLoad fills tables of all kinds with and without fast loading.
func TestFastLoad(t *testing.T) {
	const n = 12000
	line := func(i int) string {
		return fmt.Sprintf("%d\t%d\tname %d\t%s\t%d.5\n", i, i%50, i*7919%n, strings.Repeat("word"+fmt.Sprint(i%90)+" ", i%9), i)
	}
	var sorted, mixed strings.Builder
	for i := range n {
		sorted.WriteString(line(i + 1))
		mixed.WriteString(line((i*7919)%n + 1))
	}
	loadFile(t, "sorted", sorted.String())
	loadFile(t, "mixed", mixed.String())
	const cols = "k INT, name VARCHAR(40), words TEXT, d DOUBLE"
	for kind, def := range map[string]string{
		"plain":     "id INT PRIMARY KEY, " + cols,
		"indexes":   "id INT AUTO_INCREMENT PRIMARY KEY, " + cols + ", twice INT AS (k * 2) STORED, UNIQUE (name), KEY (k, name), KEY (twice), KEY ((k + 1)), CHECK (k >= 0)",
		"no_key":    "id INT, " + cols + ", KEY (id), UNIQUE (name)",
		"words":     "id INT PRIMARY KEY, " + cols + ", FULLTEXT (words)",
		"places":    "id INT PRIMARY KEY, " + cols + ", p POINT NOT NULL SRID 0, SPATIAL INDEX (p)",
		"parts":     "id INT PRIMARY KEY, " + cols + ", KEY (k)",
		"composite": "id INT, " + cols + ", PRIMARY KEY (k, id)",
	} {
		t.Run(kind, func(t *testing.T) {
			c := open(t, true)
			c.SetMaxOpenConns(1)
			set, end := "", ")"
			if kind == "places" {
				set = " (id, k, name, words, d) SET p = POINT(id, k)"
			} else if kind == "indexes" {
				set = " (id, k, name, words, d)"
			}
			if kind == "parts" {
				end = ") PARTITION BY HASH (id) PARTITIONS 5"
			}
			content := func(table string) string {
				return strings.Join(rows(t, c, "SELECT COUNT(*), SUM(id), SUM(CRC32(CONCAT_WS('/', id, k, name, words, d))) FROM "+table), ";")
			}
			exec(t, c, "CREATE TABLE slow ("+def+end)
			exec(t, c, "SET fundb_fast_load = OFF, fundb_load_commit = 'AUTO'")
			exec(t, c, "LOAD DATA INFILE 'sorted' INTO TABLE slow"+set)
			exec(t, c, "SET fundb_fast_load = ON, fundb_load_commit = 'OFF'")
			for i, file := range []string{"sorted", "mixed", "sorted", "mixed"} {
				if i >= 2 { // entries have to be stored in many runs
					littleMemory(t)
				}
				exec(t, c, "DROP TABLE IF EXISTS t")
				exec(t, c, "CREATE TABLE t ("+def+end)
				affected(t, c, n, "LOAD DATA INFILE '"+file+"' INTO TABLE t"+set)
				if a, b := content("t"), content("slow"); a != b {
					t.Errorf("%s: %s, not %s", file, a, b)
				}
				intact(t, "t")
				if kind == "places" {
					exec(t, c, "INSERT INTO t (id, k, name, p) VALUES (100001, 1, 'more', POINT(1, 1))")
				} else {
					exec(t, c, "INSERT INTO t (id, k, name) VALUES (100001, 1, 'more')")
				}
				exec(t, c, "ALTER TABLE t ADD last INT DEFAULT 3")
				want(t, c, []string{"12001"}, "SELECT COUNT(*) FROM t WHERE last = 3")
				intact(t, "t")
			}
			if kind == "indexes" { // goes on after the largest
				exec(t, c, "INSERT INTO t (k, name) VALUES (1, 'next')")
				want(t, c, []string{"1"}, "SELECT id > 100001 FROM t WHERE name = 'next'")
			}
		})
	}
}

// TestFastLoadFails: after an error the table is empty, and as good as before.
func TestFastLoadFails(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT, UNIQUE (name))")
	text := manyLines(1, 30000)
	usable := func() {
		t.Helper()
		want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
		exec(t, c, "INSERT INTO t VALUES (1, 'a', 1)")
		exec(t, c, "ALTER TABLE t ADD x INT, DROP n")
		exec(t, c, "ALTER TABLE t ADD n INT, DROP x")
		exec(t, c, "DELETE FROM t")
		intact(t, "t")
	}
	lines := []string{"30000\tb\t1\n", "7\tb\t1\n", "30001\tname 30000\t1\n", "30001\tname 7\t1\n"} // close to the row with the same key, and far away
	for i, last := range append(lines, lines...) {
		if i == len(lines) {
			littleMemory(t)
		}
		loadFile(t, "f", text+last)
		fails(t, c, 1062, "LOAD DATA INFILE 'f' INTO TABLE t")
		usable()
	}
	loadFile(t, "f", text+"x\ty\t1\n")
	fails(t, c, 1366, "LOAD DATA INFILE 'f' INTO TABLE t")
	usable()
	loadFile(t, "f", text)
	before := fastLoads(t, c)
	exec(t, c, "LOAD DATA INFILE 'f' INTO TABLE t")
	if fastLoads(t, c) == before {
		t.Error("the load was not a fast one")
	}
	fails(t, c, 1062, "LOAD DATA INFILE 'f' INTO TABLE t") // not empty any more
	want(t, c, []string{"30000"}, "SELECT COUNT(*) FROM t")
}

// TestFastLoadLocal: files of the client are only loaded fast if a transaction cannot take them.
func TestFastLoadLocal(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	allowLocal(t, c)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT NOT NULL, KEY (name), KEY (n, name))")
	load := func(text string, fast bool, options string) error {
		t.Helper()
		before := fastLoads(t, c)
		_, err := c.ExecContext(context.Background(), local(t, strings.NewReader(text), "INTO TABLE t"+options))
		if (fastLoads(t, c) != before) != fast {
			t.Errorf("fast: %v, wanted %v (%v)", !fast, fast, err)
		}
		return err
	}
	again := "5\tagain\t1\n"
	for _, x := range []struct {
		rows int
		fast bool
	}{{1000, false}, {150000, true}, {550000, true}} { // the second one has less than 10 MB, but its changes have more
		if err := load(manyLines(1, x.rows), x.fast, ""); err != nil {
			t.Fatal(x.rows, err)
		}
		want(t, c, []string{fmt.Sprintf("%d|%d", x.rows, x.rows*(x.rows+1)/2)}, "SELECT COUNT(*), SUM(id) FROM t")
		if x.rows < 500_000 || os.Getenv("FUNDB_TEST_PARALLEL") == "" { // it reads all in one transaction, for which the race detector is too slow
			intact(t, "t")
		}
		exec(t, c, "TRUNCATE t")
	}
	if err := load(manyLines(1, 1000)+again, false, ""); err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"name 5"}, "SELECT name FROM t WHERE id = 5")
	if err := load(manyLines(1001, 200000), false, ""); err == nil || !strings.Contains(err.Error(), "COMMIT EVERY AUTO") { // too much, or too long
		t.Error("into a table with rows:", err)
	}
	exec(t, c, "TRUNCATE t")
	err := load(manyLines(1, 550000)+again, false, "")
	wantCode(t, err, 1062, "the same key twice")
	if err != nil && !strings.Contains(err.Error(), "COMMIT EVERY AUTO") {
		t.Error(err)
	}
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	if err := load(manyLines(1, 150000)+again, false, " COMMIT EVERY AUTO"); err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"name 5|150000"}, "SELECT name, (SELECT COUNT(*) FROM t) FROM t WHERE id = 5")
}

// TestLargeInserts: statements of a dump that are too large for a transaction are divided if
// the table cannot be loaded at once.
func TestLargeInserts(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT, c INT, KEY (a), KEY (b), KEY (c), KEY (a, b, c), KEY (c, b, a))")
	exec(t, c, "INSERT INTO t VALUES (0, 0, 0, 0)")
	statement := func(from int) string {
		var b strings.Builder
		b.WriteString("INSERT INTO `t` VALUES ")
		for i := range 40000 {
			if i > 0 {
				b.WriteByte(',')
			}
			fmt.Fprintf(&b, "(%d,%d,%d,%d)", from+i, i, i%100, i%7)
		}
		return b.String()
	}
	_, err := c.Exec(statement(1))
	if err == nil || !strings.Contains(err.Error(), "FoundationDB's") {
		t.Fatal(err)
	}
	want(t, c, []string{"1"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "SET fundb_bulk_load = ON")
	affected(t, c, 40000, statement(1))
	exec(t, c, "SET fundb_bulk_load = OFF, unique_checks = 0, foreign_key_checks = 0")
	exec(t, c, "ALTER TABLE t DISABLE KEYS")
	affected(t, c, 40000, statement(40001))
	exec(t, c, "ALTER TABLE t ENABLE KEYS")
	want(t, c, []string{"80001|80000"}, "SELECT COUNT(*), MAX(id) FROM t")
	intact(t, "t")
	if _, err := c.Exec(statement(80001)); err == nil {
		t.Error("divided after the dump")
	}
}

// inserts returns statements like those of mysqldump for rows from..to of (id, name, n).
func inserts(from, to int) (out []string) {
	for from <= to {
		var b strings.Builder
		b.WriteString("INSERT INTO `t` VALUES ")
		for first := true; from <= to && b.Len() < 300<<10; from++ {
			if !first {
				b.WriteByte(',')
			}
			first = false
			fmt.Fprintf(&b, "(%d,'name %d',%d)", from, from, from%10)
		}
		out = append(out, b.String())
	}
	return out
}

// TestFastDump sends what mysqldump writes.
func TestFastDump(t *testing.T) {
	servers := both(t)
	other := servers[1]
	ctx := context.Background()
	session := func() *sql.Conn {
		c, err := servers[0].Conn(ctx)
		if err != nil {
			t.Fatal(err)
		}
		return c
	}
	c := session()
	defer c.Close()
	begin := func(c *sql.Conn) {
		exec(t, c, "DROP TABLE IF EXISTS t")
		exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT, UNIQUE (name), KEY (n))")
		exec(t, c, "/*!40014 SET @OLD_UNIQUE_CHECKS=@@UNIQUE_CHECKS, UNIQUE_CHECKS=0 */")
		exec(t, c, "/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */")
		exec(t, c, "LOCK TABLES `t` WRITE")
		exec(t, c, "/*!40000 ALTER TABLE `t` DISABLE KEYS */")
	}
	const n = 40000
	send := func(c *sql.Conn, from, to int) {
		t.Helper()
		for _, q := range inserts(from, to) {
			exec(t, c, q)
		}
	}
	before := fastLoads(t, servers[0])
	begin(c)
	send(c, 1, n)
	want(t, other, []string{"0"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "/*!40000 ALTER TABLE `t` ENABLE KEYS */")
	want(t, other, []string{fmt.Sprint(n)}, "SELECT COUNT(*) FROM t")
	exec(t, c, "UNLOCK TABLES")
	if fastLoads(t, servers[0]) == before {
		t.Error("the load was not a fast one")
	}
	intact(t, "t")

	// A statement of another kind sees all rows.
	begin(c)
	send(c, 1, n)
	want(t, c, []string{fmt.Sprint(n)}, "SELECT COUNT(*) FROM t")
	send(c, n+1, n+10)
	exec(t, c, "INSERT INTO t VALUES (0, 'zero', 0)")
	exec(t, c, "UNLOCK TABLES")
	want(t, c, []string{fmt.Sprint(n + 11)}, "SELECT COUNT(*) FROM t")
	intact(t, "t")

	// The end tells what is wrong.
	begin(c)
	send(c, 1, n)
	send(c, 5, 6)
	fails(t, c, 1062, "ALTER TABLE t ENABLE KEYS")
	exec(t, c, "UNLOCK TABLES")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")

	// Others have written to the table.
	begin(c)
	send(c, 1, n)
	exec(t, other, "INSERT INTO t VALUES (3, 'other', 1)")
	fails(t, c, 1412, "ALTER TABLE t ENABLE KEYS")
	exec(t, c, "UNLOCK TABLES")
	want(t, c, []string{"3"}, "SELECT id FROM t")
	intact(t, "t")

	// The client goes away.
	gone := session()
	begin(gone)
	id := rows(t, gone, "SELECT CONNECTION_ID()")[0]
	send(gone, 1, n)
	exec(t, servers[0], "KILL "+id)
	gone.Close()
	for end := time.Now().Add(10 * time.Second); ; time.Sleep(20 * time.Millisecond) {
		_, err := other.Exec("ALTER TABLE t ADD x INT")
		if err == nil {
			break
		}
		if time.Now().After(end) {
			t.Fatal(err)
		}
	}
	want(t, other, []string{"0"}, "SELECT COUNT(*) FROM t")
}
