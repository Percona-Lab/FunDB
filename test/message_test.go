package test

import (
	"os"
	"strings"
	"testing"

	"github.com/go-mysql-org/go-mysql/client"
	"github.com/go-mysql-org/go-mysql/mysql"
	driver "github.com/go-sql-driver/mysql"
)

// TestMessages compares the message after a statement, which mysql_info() returns, and the
// number of affected rows with those of MySQL, also for clients that count the rows an UPDATE
// has found, as Connector/J does.
func TestMessages(t *testing.T) {
	dsn := os.Getenv("MYSQL_DSN")
	if dsn == "" {
		t.Skip("MYSQL_DSN is not set")
	}
	c, err := driver.ParseDSN(dsn)
	if err != nil {
		t.Fatal(err)
	}
	for _, found := range []bool{false, true} {
		connect := func(address, user, password string) *client.Conn {
			conn, err := client.Connect(address, user, password, "", func(c *client.Conn) error {
				if found {
					return c.SetCapability(mysql.CLIENT_FOUND_ROWS)
				}
				return nil
			})
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { conn.Close() })
			return conn
		}
		ours, theirs := connect(addr, "root", "secret"), connect(c.Addr, c.User, c.Passwd)
		for _, q := range strings.Split(messageStatements, "\n") {
			if q = strings.TrimSpace(q); q == "" {
				continue
			}
			a, err1 := ours.Execute(q)
			b, err2 := theirs.Execute(q)
			if err1 != nil || err2 != nil {
				t.Fatalf("%s: %v, MySQL: %v", q, err1, err2)
			}
			if a.StatusMessage != b.StatusMessage || a.AffectedRows != b.AffectedRows || a.InsertId != b.InsertId || a.Warnings != b.Warnings {
				t.Errorf("found rows %t: %s\nFunDB %d rows, id %d, %d warnings, %q\nMySQL %d rows, id %d, %d warnings, %q", found, q, a.AffectedRows, a.InsertId, a.Warnings,
					a.StatusMessage, b.AffectedRows, b.InsertId, b.Warnings, b.StatusMessage)
			}
		}
	}
}

const messageStatements = `
	DROP DATABASE IF EXISTS messages
	CREATE DATABASE messages
	USE messages
	CREATE TABLE t (a INT PRIMARY KEY, b INT)
	INSERT INTO t VALUES (1, 1)
	INSERT INTO t VALUES (2, 1), (3, 1)
	INSERT IGNORE INTO t VALUES (2, 1), (3, 1), (4, 4)
	INSERT IGNORE INTO t VALUES (2, 1)
	INSERT INTO t VALUES (2, 1), (3, 1), (5, 5) ON DUPLICATE KEY UPDATE b = b + 1
	INSERT INTO t VALUES (2, 1), (3, 1) ON DUPLICATE KEY UPDATE b = b
	INSERT INTO t VALUES (2, 1) ON DUPLICATE KEY UPDATE b = b
	INSERT INTO t VALUES (2, 1), (3, 1) ON DUPLICATE KEY UPDATE b = IF(a = 2, 7, b)
	SELECT ROW_COUNT()
	REPLACE INTO t VALUES (2, 1), (3, 1), (6, 1)
	REPLACE INTO t VALUES (9, 9)
	REPLACE INTO t VALUES (9, 8)
	INSERT INTO t SELECT a + 100, b FROM t ORDER BY a LIMIT 2
	INSERT INTO t SELECT a + 100, b FROM t WHERE a = 0
	INSERT IGNORE INTO t SELECT 1, 1
	INSERT INTO t SET a = 77
	UPDATE t SET b = 3
	UPDATE t SET b = 3
	DO ROW_COUNT()
	UPDATE t SET b = 3 WHERE a = 1
	UPDATE t SET b = 3 WHERE a = 1000
	UPDATE t SET b = 4 WHERE a < 3
	UPDATE t, t x SET t.b = 9 WHERE t.a = x.a
	UPDATE IGNORE t SET a = 2 WHERE a = 1
	DELETE FROM t WHERE a > 5
	ALTER TABLE t ADD c INT
	ALTER TABLE t ADD INDEX (b)
	CREATE INDEX x ON t (c)
	DROP INDEX x ON t
	CREATE TABLE u SELECT * FROM t
	CREATE TABLE v LIKE t
	ALTER TABLE v RENAME w
	TRUNCATE TABLE u
	DROP TABLE u
	CREATE TABLE d (a INT PRIMARY KEY, b DATE)
	CREATE TABLE au (a INT AUTO_INCREMENT PRIMARY KEY, b INT UNIQUE)
	INSERT INTO au (b) VALUES (1), (2)
	INSERT INTO au (b) VALUES (1) ON DUPLICATE KEY UPDATE b = 1
	INSERT INTO au (b) VALUES (2) ON DUPLICATE KEY UPDATE a = LAST_INSERT_ID(a), b = 2
	CREATE PROCEDURE p() UPDATE t SET b = 9
	CALL p()
	DROP DATABASE messages
`
