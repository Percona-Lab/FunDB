package test

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// UUID, INET6 and INET4. What they do in statements is in testdata/mariadb/addresses.sql.

const addressTable = "CREATE TABLE t (id INT NOT NULL, u UUID NOT NULL DEFAULT UUID_v7(), a INET6 DEFAULT '::1', b INET4 DEFAULT '10.0.0.1', PRIMARY KEY (u), UNIQUE KEY (id), KEY (a, b), KEY (b))"

var addressRows = []string{
	"INSERT INTO t VALUES (1, '123e4567-e89b-12d3-a456-426655440000', '2001:db8::ff00:42:8329', '192.168.0.1'), (2, '0189d3c5-8f00-7abc-8def-0123456789ab', '::', '0.0.0.0')",
	"INSERT INTO t VALUES (3, 'f47ac10b-58cc-4372-a567-0e02b2c3d479', '::ffff:1.2.3.4', '255.255.255.255'), (4, '00000000-0000-0000-0000-000000000000', NULL, NULL), (5, '20202020-2020-2020-2020-202020202020', '2020:2020:2020:2020:2020:2020:2020:2020', '32.32.32.32')",
	"INSERT INTO t VALUES (6, 'ffffffff-ffff-ffff-ffff-ffffffffffff', 'fe80:0:0:1::', '1.2.3.0'), (7, '123e4567-e89b-12d3-a400-000000000000', '1::', '1.0.0.0')",
	"INSERT INTO t (id) VALUES (8)",
}

func TestAddressDefinitions(t *testing.T) {
	for mode, shown := range map[store.Compat][]string{
		store.MariaDB: {"`u` uuid NOT NULL DEFAULT uuid_v7()", "`a` inet6 DEFAULT '::1'", "`b` inet4 DEFAULT '10.0.0.1'", "`c` uuid DEFAULT cast(concat(_utf8mb4'0189d3c5-8f00-7abc-8def-0123456789a',`id`) as uuid)", "CHECK (`a` <> cast(_utf8mb4'::2' as inet6))"},
		store.MySQL97: {"`u` uuid NOT NULL DEFAULT (uuid_v7())", "`a` inet6 DEFAULT '::1'", "`b` inet4 DEFAULT '10.0.0.1'", "`c` uuid DEFAULT (cast(concat(_utf8mb4'0189d3c5-8f00-7abc-8def-0123456789a',`id`) as uuid))", "CHECK ((`a` <> cast(_utf8mb4'::2' as inet6)))"},
	} {
		addr, d := inMode(t, mode)
		c := openAt(t, addr, d, true)
		exec(t, c, addressTable)
		exec(t, c, "ALTER TABLE t ADD c UUID DEFAULT (CAST(CONCAT('0189d3c5-8f00-7abc-8def-0123456789a', id) AS UUID)), ADD CHECK (a <> CAST('::2' AS INET6))")
		text := one(t, c, "SHOW CREATE TABLE t")
		for _, line := range shown {
			if !strings.Contains(text, line) {
				t.Errorf("%v: no %s in %s", mode, line, text)
			}
		}
		// What a dump has makes the same table again.
		text = strings.TrimPrefix(text, "t|")
		exec(t, c, "RENAME TABLE t TO first")
		exec(t, c, text)
		if again := strings.TrimPrefix(one(t, c, "SHOW CREATE TABLE t"), "t|"); again != text {
			t.Errorf("%s\n%s", text, again)
		}
		exec(t, c, "INSERT INTO t (id) VALUES (5)")
		want(t, c, []string{"5|::1|10.0.0.1|0189d3c5-8f00-7abc-8def-0123456789a5"}, "SELECT id, a, b, c FROM t")
	}
}

func TestAddressProtocols(t *testing.T) {
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, addressTable)
		for _, q := range addressRows {
			exec(t, c, q)
		}
		const u = "123e4567-e89b-12d3-a456-426655440000"
		want(t, c, []string{"1|" + u + "|2001:db8::ff00:42:8329|192.168.0.1"}, "SELECT * FROM t WHERE u = ? AND a = ? AND b = ?", u, "2001:db8::ff00:42:8329", "192.168.0.1")
		want(t, c, []string{"1"}, "SELECT id FROM t WHERE u IN (?, ?)", u, "nonsense")
		exec(t, c, "INSERT INTO t VALUES (?, ?, ?, ?)", 20, "20000000-0000-1000-8000-000000000001", "::20", nil)
		exec(t, c, "UPDATE t SET b = ? WHERE a = ?", "20.0.0.1", "::20")
		want(t, c, []string{"20000000-0000-1000-8000-000000000001|20.0.0.1"}, "SELECT u, b FROM t WHERE id = ?", 20)
		fails(t, c, 1292, "INSERT INTO t VALUES (?, ?, ?, ?)", 21, "nonsense", "::20", nil)
		fails(t, c, 1062, "INSERT INTO t VALUES (?, ?, ?, ?)", 21, u, "::20", nil)
		r, err := c.Query("SELECT u, a, b FROM t WHERE id = 1")
		if err != nil {
			t.Fatal(err)
		}
		defer r.Close()
		types, _ := r.ColumnTypes()
		for i, kind := range []string{"CHAR", "CHAR", "CHAR"} {
			if got := types[i].DatabaseTypeName(); got != kind {
				t.Errorf("column %d is %s", i, got)
			}
		}
	})
}

func TestAddressFiles(t *testing.T) {
	loadFile(t, "addresses.in", "1\t123e4567-e89b-12d3-a456-426655440000\t::1\t1.2.3.4\n2\t123E4567E89B12D3A456426655440001\t\\N\t\\N\n")
	c := open(t, true)
	exec(t, c, addressTable)
	exec(t, c, "LOAD DATA INFILE 'addresses.in' INTO TABLE t")
	loadFile(t, "wrong.in", "3\tx\t::1\t1.2.3.4\n")
	fails(t, c, 1292, "LOAD DATA INFILE 'wrong.in' INTO TABLE t")
	const same = "1\t123e4567-e89b-12d3-a456-426655440000\t::1\t1.2.3.4\n2\t123e4567-e89b-12d3-a456-426655440001\t\\N\t\\N\n"
	os.Remove(filepath.Join(loadDirectory, "addresses.out"))
	exec(t, c, "SELECT * FROM t ORDER BY id INTO OUTFILE 'addresses.out'")
	if got := exported(t, "addresses.out"); got != same {
		t.Errorf("%q", got)
	}
	os.Remove(filepath.Join(loadDirectory, "addresses.parquet"))
	exec(t, c, "SELECT * FROM t ORDER BY id INTO OUTFILE 'addresses.parquet' FORMAT PARQUET")
	if got := exported(t, "addresses.parquet"); !strings.Contains(got, "123e4567-e89b-12d3-a456-426655440001") {
		t.Error("the file has no text of the UUID")
	}
}

// TestAddressOrder compares the order of an index with the one that sorting makes, for
// all kinds of UUIDs.
func TestAddressOrder(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (u UUID PRIMARY KEY, n INT)")
	exec(t, c, "INSERT IGNORE INTO t SELECT CONCAT(LEFT(MD5(n), 12), HEX(n % 16), MID(MD5(n), 14, 3), HEX(n DIV 16 % 16), MID(MD5(n), 18, 15)), n FROM (WITH RECURSIVE r AS (SELECT 1 n UNION ALL SELECT n + 1 FROM r WHERE n < 1000) SELECT n FROM r) x")
	byKey, sorted := rows(t, c, "SELECT u FROM t ORDER BY u"), rows(t, c, "SELECT u FROM t IGNORE INDEX (PRIMARY) ORDER BY CASE WHEN 1 THEN u END")
	if !slices.Equal(byKey, sorted) || len(byKey) < 700 {
		t.Error(len(byKey), "rows in another order")
	}
	for i := 10; i < len(byKey); i += 97 {
		want(t, c, []string{fmt.Sprintf("%d|%d", i, len(byKey)-i)}, "SELECT SUM(u < ?), SUM(u >= ?) FROM t", byKey[i], byKey[i])
		want(t, c, []string{fmt.Sprint(i)}, "SELECT COUNT(*) FROM t WHERE u < ?", byKey[i])
	}
	check(t, db, strings.ReplaceAll(t.Name(), "/", "_"))
}

// TestAddressSource follows a MariaDB server, whose log has the bytes of the values.
func TestAddressSource(t *testing.T) {
	schema := scratch("fundb_address")
	d := serverAt(t, "MARIADB_DSN", schema)
	if d == nil {
		t.Skip("MARIADB_DSN is not set")
	}
	if value(t, d, "SELECT @@log_bin = 1 AND @@binlog_format = 'ROW'") != "1" {
		t.Skip("the server has no binary log of rows")
	}
	d.SetMaxOpenConns(1)
	source, err := mysql.ParseDSN(os.Getenv("MARIADB_DSN"))
	if err != nil {
		t.Fatal(err)
	}
	host, port, _ := net.SplitHostPort(source.Addr)
	exec(t, d, "CREATE OR REPLACE USER repl_a IDENTIFIED BY 'repl-secret'")
	defer d.ExecContext(context.Background(), "DROP USER repl_a")
	exec(t, d, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl_a")
	fun := newCluster(t, 1).conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	exec(t, fun, "SET GLOBAL gtid_slave_pos = '"+value(t, d, "SELECT @@gtid_binlog_pos")+"'")
	exec(t, fun, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='repl_a', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_USE_GTID=slave_pos", host, port))
	exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
	exec(t, fun, "START SLAVE")
	exec(t, d, "USE "+schema)
	exec(t, d, addressTable)
	exec(t, d, "CREATE TABLE nokey (u UUID, a INET6, b INET4, c CHAR(36), n BINARY(16))")
	for _, q := range append(slices.Clone(addressRows), "INSERT INTO nokey SELECT u, a, b, u, a FROM t", "UPDATE t SET b = '1.1.1.1' WHERE id = 2", "SET binlog_row_image = MINIMAL",
		"UPDATE t SET a = '::9' WHERE id = 1", "DELETE FROM t WHERE id = 3", "SET binlog_row_image = FULL", "UPDATE nokey SET a = '::8' WHERE b = '255.255.255.255'",
		"SET binlog_row_metadata = FULL", "INSERT INTO nokey SELECT u, a, b, u, a FROM t", "ALTER TABLE nokey MODIFY c UUID, MODIFY u CHAR(36)", "DELETE FROM nokey WHERE b = '0.0.0.0'") {
		if strings.Contains(q, "binlog_row_metadata") {
			q = strings.Replace(q, "SET", "SET GLOBAL", 1)
			defer exec(t, d, "SET GLOBAL binlog_row_metadata = NO_LOG")
		}
		exec(t, d, q)
	}
	caughtUp(t, d, fun, schema)
	for _, q := range []string{"SELECT * FROM %s.t ORDER BY u", "SELECT u, a, b, c, HEX(n) FROM %s.nokey ORDER BY c, a, b"} {
		q = fmt.Sprintf(q, schema)
		want(t, fun, rows(t, d, q), q)
	}
}

// TestAddressesInMySQL: MySQL has text for these types.
func TestAddressesInMySQL(t *testing.T) {
	my := replicaServers(t)[0]
	c := newCluster(t, 1)
	fun := c.conns[0]
	exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
	exec(t, fun, "CREATE DATABASE d")
	conn := session(t, fun)
	exec(t, conn, "USE d")
	exec(t, conn, strings.Replace(addressTable, "TABLE t", "TABLE old", 1))
	exec(t, conn, "INSERT INTO old (id) VALUES (1)")
	exec(t, fun, "SET GLOBAL fundb_binlog = COPY")
	for until := time.Now().Add(20 * time.Second); one(t, fun, "SELECT @@global.fundb_binlog") != "ON" && time.Now().Before(until); {
		time.Sleep(50 * time.Millisecond)
	}
	follow(t, my, c.addrs[0], "SOURCE_AUTO_POSITION=1")
	exec(t, conn, addressTable)
	for _, q := range append(slices.Clone(addressRows), "CREATE TABLE g (a INET6 PRIMARY KEY, h VARCHAR(40) AS (HEX(a)) STORED, i INET6 AS (CONCAT('0::', LENGTH(h))) VIRTUAL, v UUID DEFAULT (CAST('123e4567-e89b-12d3-a456-426655440000' AS UUID)), KEY f ((LENGTH(a))), KEY (h), CHECK (a <> '::'), CHECK (h <> 'x'))",
		"INSERT INTO g (a) VALUES ('::1'), ('::ffff:1.2.3.4')", "UPDATE g SET v = '00000000-0000-0000-0000-000000000000' WHERE a = '::1'", "ALTER TABLE t ADD x UUID DEFAULT '00000000-0000-0000-0000-000000000009', DROP KEY a", "INSERT INTO t (id) VALUES (30)",
		"SET binlog_row_image = MINIMAL", "UPDATE t SET b = '1.1.1.1' WHERE id = 2", "DELETE FROM t WHERE id = 3", "ALTER TABLE g DROP KEY f", "ALTER TABLE t MODIFY x VARCHAR(50) DEFAULT NULL") {
		if strings.Contains(q, "binlog_row_image") {
			q = strings.Replace(q, "SET", "SET GLOBAL", 1)
		}
		exec(t, conn, q)
	}
	upToDate(t, fun, my)
	for _, q := range []string{"SELECT * FROM d.t ORDER BY id", "SELECT * FROM d.g ORDER BY HEX(a)", "SELECT * FROM d.old"} {
		want(t, my, rows(t, fun, q), q)
	}
	text := one(t, my, "SHOW CREATE TABLE d.t")
	for _, line := range []string{"`u` char(36) NOT NULL", "`a` varchar(39) DEFAULT '::1'", "`b` varchar(15) DEFAULT '10.0.0.1'", "PRIMARY KEY (`u`)"} {
		if !strings.Contains(text, line) {
			t.Errorf("no %s in %s", line, text)
		}
	}
}
