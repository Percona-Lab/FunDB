package test

import (
	"context"
	"database/sql"
	"fmt"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// mariaCluster has servers in the mode of MariaDB, each with a session in a schema d and
// sql_mode=ORACLE.
func mariaCluster(t *testing.T, servers int) (c *cluster, list []*sql.DB) {
	t.Helper()
	c = newCluster(t, 1)
	if err := c.db.SetCompat(store.MariaDB); err != nil {
		t.Fatal(err)
	}
	for len(c.conns) < servers+1 {
		c.start(t)
	}
	exec(t, c.conns[1], "CREATE DATABASE d")
	for _, d := range c.conns[1:] {
		d.SetMaxOpenConns(1)
		exec(t, d, "USE d")
		exec(t, d, "SET sql_mode = ORACLE")
		list = append(list, d)
	}
	return c, list
}

const counterSpec = "CREATE OR REPLACE PACKAGE k AS PROCEDURE add(n INT); FUNCTION one RETURN INT; FUNCTION total RETURN INT; FUNCTION kept(i INT) RETURN INT; END;"

// counterBody is a package that counts the calls of one() in a variable and an array.
func counterBody(start int) string {
	return fmt.Sprintf("CREATE OR REPLACE PACKAGE BODY k AS c INT := 0; TYPE list IS TABLE OF INT INDEX BY INT; l list; "+
		"PROCEDURE add(n INT) AS BEGIN c := c + n; END; FUNCTION one RETURN INT AS BEGIN c := c + 1; l(1) := l(1) + 1; RETURN 1; END; "+
		"FUNCTION total RETURN INT AS BEGIN RETURN c; END; FUNCTION kept(i INT) RETURN INT AS BEGIN RETURN l(i); END; BEGIN c := %d; l(1) := 0; END;", start)
}

// TestPackagesOfSeveralServers has another server use and replace a package.
func TestPackagesOfSeveralServers(t *testing.T) {
	_, s := mariaCluster(t, 2)
	exec(t, s[0], counterSpec)
	fails(t, s[1], 1305, "CALL k.add(1)")
	exec(t, s[0], counterBody(0))
	exec(t, s[1], "CALL k.add(5)")
	exec(t, s[0], "CALL k.add(1)")
	want(t, s[1], []string{"5"}, "SELECT k.total()")
	want(t, s[0], []string{"1"}, "SELECT k.total()")
	exec(t, s[0], counterBody(100)) // the variables of all sessions begin again
	want(t, s[1], []string{"100"}, "SELECT k.total()")
	want(t, s[0], []string{"100"}, "SELECT k.total()")
	exec(t, s[1], "DROP PACKAGE k")
	fails(t, s[0], 1305, "CALL k.add(1)")
	want(t, s[0], []string{"0"}, "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema = 'd'")
}

// TestPackageAfterConflict repeats statements that conflict, which change the variables of a
// package only once.
func TestPackageAfterConflict(t *testing.T) {
	_, s := mariaCluster(t, 2)
	exec(t, s[0], counterSpec)
	exec(t, s[0], counterBody(0))
	exec(t, s[0], "CREATE TABLE t (id INT PRIMARY KEY, n INT)")
	exec(t, s[0], "INSERT INTO t VALUES (1, 0), (2, 0)")
	const each = 100
	var wg sync.WaitGroup
	for _, d := range s {
		wg.Go(func() {
			for range each {
				if _, err := d.ExecContext(context.Background(), "UPDATE t SET n = n + k.one()"); err != nil {
					t.Error(err)
				}
			}
		})
	}
	wg.Wait()
	want(t, s[0], []string{"1|200", "2|200"}, "SELECT * FROM t ORDER BY id")
	for _, d := range s {
		want(t, d, []string{"200|200"}, "SELECT k.total(), k.kept(1)")
	}
}

// TestPackageRights checks who may use a package.
func TestPackageRights(t *testing.T) {
	c, s := mariaCluster(t, 1)
	root := s[0]
	exec(t, root, counterSpec)
	exec(t, root, counterBody(0))
	exec(t, root, "CREATE TABLE secret (a INT)")
	exec(t, root, "INSERT INTO secret VALUES (7)")
	exec(t, root, "CREATE PACKAGE own AS FUNCTION f RETURN INT; END;")
	exec(t, root, "CREATE PACKAGE BODY own AS FUNCTION f RETURN INT AS r INT; BEGIN SELECT a INTO r FROM secret; RETURN r; END; END;")
	exec(t, root, "CREATE PACKAGE theirs SQL SECURITY INVOKER AS FUNCTION f RETURN INT; END;")
	exec(t, root, "CREATE PACKAGE BODY theirs SQL SECURITY INVOKER AS FUNCTION f RETURN INT AS r INT; BEGIN SELECT a INTO r FROM secret; RETURN r; END; END;")
	exec(t, root, "CREATE USER u IDENTIFIED BY 'x'")
	exec(t, root, "GRANT USAGE ON *.* TO u")
	u, err := sql.Open("mysql", "u:x@tcp("+c.addrs[1]+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer u.Close()
	fails(t, u, 1370, "CALL d.k.add(1)")
	fails(t, u, 1370, "SELECT d.own.f()")
	for _, p := range []string{"k", "own", "theirs"} {
		exec(t, root, "GRANT EXECUTE ON PACKAGE d."+p+" TO u")
		exec(t, root, "GRANT EXECUTE ON PACKAGE BODY d."+p+" TO u")
	}
	exec(t, u, "CALL d.k.add(1)")
	want(t, u, []string{"7"}, "SELECT d.own.f()")
	fails(t, u, 1142, "SELECT d.theirs.f()")
	fails(t, u, 1370, "DROP PACKAGE d.k")
	exec(t, root, "REVOKE EXECUTE ON PACKAGE BODY d.own FROM u")
	fails(t, u, 1370, "SELECT d.own.f()")
}

// TestProgramMemory lets arrays of a program and of a package grow until the limit.
func TestProgramMemory(t *testing.T) {
	p := startFunDB(t, "-memory", fmt.Sprint(400<<20), "-compatibility", "mariadb")
	p.SetMaxOpenConns(1)
	exec(t, p.DB, "CREATE DATABASE d")
	for _, q := range []string{
		"DECLARE TYPE list IS TABLE OF VARCHAR(16000) INDEX BY INT; l list; BEGIN FOR i IN 1..10000000 LOOP l(i) := REPEAT('x', 16000); END LOOP; END;",
		"CREATE PACKAGE k AS PROCEDURE fill(n INT); END;",
		"CREATE PACKAGE BODY k AS TYPE list IS TABLE OF VARCHAR(16000) INDEX BY INT; l list; PROCEDURE fill(n INT) AS BEGIN FOR i IN 1..n LOOP l(i) := REPEAT('y', 16000); END LOOP; END; END;",
		"CALL k.fill(1000)",
		"CALL k.fill(10000000)",
	} {
		conn, err := p.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		for _, set := range []string{"USE d", "SET sql_mode = ORACLE"} {
			if _, err := conn.ExecContext(context.Background(), set); err != nil {
				t.Fatal(err)
			}
		}
		_, err = conn.ExecContext(context.Background(), q)
		if strings.Contains(q, "10000000") {
			if err == nil || !strings.Contains(err.Error(), "emory") {
				t.Errorf("%s: %v", q, err)
			}
		} else if err != nil {
			t.Errorf("%s: %v", q, err)
		}
		conn.Close()
	}
	want(t, p.DB, []string{"1"}, "SELECT 1 FROM DUAL")
}

// TestPackagesInBranches restores packages from a snapshot.
func TestPackagesInBranches(t *testing.T) {
	ops, _, _ := operators(t)
	op := ops[0]
	p1, p2 := freePort(t), freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d COMPATIBILITY 'mariadb'", p1))
	shop := tenant(t, "127.0.0.1", p1, "ann:one", "")
	shop.SetMaxOpenConns(1)
	exec(t, shop, "CREATE DATABASE d")
	exec(t, shop, "USE d")
	exec(t, shop, "SET sql_mode = ORACLE")
	exec(t, shop, counterSpec)
	exec(t, shop, counterBody(3))
	exec(t, op, "CREATE SNAPSHOT s OF TENANT shop")
	exec(t, shop, counterBody(4))
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s OF TENANT shop PORT %d ADMIN 'ann' IDENTIFIED BY 'one'", p2))
	dev := tenant(t, "127.0.0.1", p2, "ann:one", "d")
	want(t, dev, []string{"3"}, "SELECT k.total()")
	want(t, shop, []string{"4"}, "SELECT k.total()")
}

// TestOracleSource follows a MariaDB server whose clients use sql_mode=ORACLE.
func TestOracleSource(t *testing.T) {
	schema := scratch("fundb_oracle_source")
	d, fun := followMariaDB(t, schema)
	for _, q := range []string{
		"SET sql_mode = ORACLE",
		"CREATE TABLE t (a NUMBER(5), b VARCHAR2(10) DEFAULT ('x' || 'y'), c DATE, d RAW(3), e CLOB)",
		"INSERT INTO t VALUES (1, 'b' || NULL, '2020-01-01 10:11:12', 'abc', 'e'), (2, '', NULL, NULL, NULL)", "INSERT INTO t (a) VALUES (3)",
		"CREATE PROCEDURE p (n INT) AS BEGIN UPDATE t SET b = b || n WHERE a = n; END;", "CALL p(1)",
		"CREATE PACKAGE k AS PROCEDURE q(n INT); END;",
		"CREATE PACKAGE BODY k AS v INT := 5; PROCEDURE q(n INT) AS BEGIN INSERT INTO t (a) VALUES (n + v); END; END;", "CALL k.q(2)",
		"CREATE VIEW v AS SELECT a || b AS x FROM t",
		"ALTER TABLE t ADD f VARCHAR2(5)", "DELETE FROM t WHERE a = 2",
	} {
		exec(t, d, q)
	}
	caughtUp(t, d, fun, schema)
	want(t, fun, rows(t, d, "SELECT * FROM t ORDER BY a"), "SELECT * FROM "+schema+".t ORDER BY a")
	want(t, fun, rows(t, d, "SELECT * FROM v ORDER BY x"), "SELECT * FROM "+schema+".v ORDER BY x")
	routines := "SELECT routine_name, routine_type, routine_definition FROM information_schema.routines WHERE routine_schema = '" + schema + "' ORDER BY 1, 2"
	want(t, fun, rows(t, d, routines), routines)
}

// TestOracleInMySQL has MySQL follow a server whose clients use sql_mode=ORACLE.
func TestOracleInMySQL(t *testing.T) {
	for _, my := range replicaServers(t) {
		c, list := mariaCluster(t, 1)
		s, fun := list[0], c.conns[1]
		exec(t, s, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
		exec(t, s, "GRANT REPLICATION SLAVE ON *.* TO repl")
		run := func(n string) {
			t.Helper()
			for _, q := range []string{
				"CREATE TABLE t%s (a NUMBER(5), b VARCHAR2(10) DEFAULT ('x' || 'y'), c DATE, d RAW(3), e CLOB)",
				"INSERT INTO t%s VALUES (1, 'b' || NULL, '2020-01-01 10:11:12', 'abc', 'e'), (2, '', NULL, NULL, NULL)", "INSERT INTO t%s (a) VALUES (3)",
				"BEGIN FOR r IN (SELECT a FROM t%s) LOOP UPDATE t%s SET b = b || r.a WHERE a = r.a; END LOOP; END;",
				"CREATE VIEW v%s AS SELECT a || b || NULL AS x, NULL || c AS n, SUBSTR(b, 0, 1) AS s, TRIM(LEADING 'b' FROM b) AS u, LTRIM(b) AS l, RPAD(b, 5) AS r, REPLACE(b, 'b', NULL) AS p, REPLACE(b, b, NULL) AS o, REPLACE(b, NULL, 'x') AS m, DECODE(a, 1, 'one', NULL, 'null', 'other') AS d, REGEXP_REPLACE(b, '[xy]', 'z') AS g FROM t%s",
				"CREATE TABLE g%s (a INT PRIMARY KEY, b VARCHAR2(20), c VARCHAR2(30) COLLATE utf8mb4_bin AS (LPAD(b || a, 4, '-')) STORED, d DATE DEFAULT TRUNC(SYSDATE), CHECK (b || a <> '77'))",
				"INSERT INTO g%s (a, b) VALUES (1, 'x'), (2, NULL)",
				"SET sql_mode = 'STRICT_ALL_TABLES'", "CREATE FUNCTION f%s (a VARCHAR(20)) RETURNS VARCHAR(20) DETERMINISTIC RETURN CONCAT(a, 'f')", "CREATE PROCEDURE p%s () UPDATE g%s SET b = f%s(b)", "CALL p%s()", "SET sql_mode = ORACLE",
				"ALTER TABLE t%s ADD f VARCHAR2(5) DEFAULT 'q'", "DELETE FROM t%s WHERE a = 2",
			} {
				exec(t, s, strings.ReplaceAll(q, "%s", n))
			}
		}
		run("1")
		exec(t, s, "SET GLOBAL fundb_binlog=COPY")
		follow(t, my, c.addrs[1], "SOURCE_AUTO_POSITION=1")
		for one(t, fun, "SELECT @@fundb_binlog") != "ON" {
			time.Sleep(50 * time.Millisecond)
		}
		upToDate(t, fun, my)
		run("2")
		upToDate(t, fun, my)
		for _, q := range []string{"SELECT * FROM d.t1 ORDER BY a", "SELECT * FROM d.t2 ORDER BY a", "SELECT * FROM d.v1 ORDER BY x", "SELECT * FROM d.v2 ORDER BY x", "SELECT * FROM d.g1 ORDER BY a", "SELECT * FROM d.g2 ORDER BY a", "SELECT d.f1('a'), d.f2('b')"} {
			want(t, my, rows(t, fun, q), q)
		}
		exec(t, fun, "INSERT INTO d.t2 (a) VALUES (9)")
		exec(t, my, "INSERT INTO d.t1 (a) VALUES (9)")
		want(t, my, []string{"xy"}, "SELECT b FROM d.t1 WHERE a = 9")
		exec(t, my, "INSERT INTO d.g1 (a, b) VALUES (9, 'q')")
		want(t, my, []string{"--q9"}, "SELECT c FROM d.g1 WHERE a = 9")
	}
}
