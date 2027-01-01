package test

import (
	"database/sql"
	"fmt"
	"net"
	"os"
	"regexp"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// replicaServers returns empty MySQL servers that can reach the test's servers.
// The test wipes them.
func replicaServers(t *testing.T) (list []*sql.DB) {
	t.Helper()
	all := os.Getenv("REPLICA_DSN")
	if all == "" {
		t.Skip("REPLICA_DSN names no MySQL servers to use as replicas")
	}
	for _, dsn := range strings.Split(all, ",") {
		if _, err := mysql.ParseDSN(dsn); err != nil {
			t.Fatal(err)
		}
		c, err := sql.Open("mysql", dsn)
		if err != nil {
			t.Fatal(err)
		}
		list = append(list, c)
	}
	return list
}

// follow makes an emptied MySQL server a replica of a FunDB server.
func follow(t *testing.T, my *sql.DB, address, how string, inherited ...string) {
	t.Helper()
	exec(t, my, "STOP REPLICA")
	exec(t, my, "RESET REPLICA ALL")
	for _, n := range rows(t, my, "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('mysql','sys','performance_schema','information_schema')") {
		exec(t, my, "DROP DATABASE "+name(n))
	}
	exec(t, my, "RESET BINARY LOGS AND GTIDS")
	for _, set := range inherited {
		exec(t, my, "SET GLOBAL gtid_purged='"+set+"'")
	}
	host, port, _ := net.SplitHostPort(address)
	exec(t, my, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_HEARTBEAT_PERIOD=1, GET_SOURCE_PUBLIC_KEY=1, SOURCE_SSL=0, %s", host, port, how))
	exec(t, my, "START REPLICA")
}

// upToDate waits until a MySQL server has everything that FunDB has logged.
func upToDate(t *testing.T, fun, my *sql.DB) {
	t.Helper()
	set := one(t, fun, "SELECT @@global.gtid_executed")
	for until := time.Now().Add(40 * time.Second); time.Now().Before(until); {
		if one(t, my, "SELECT WAIT_FOR_EXECUTED_GTID_SET('"+set+"', 0.2)") == "0" {
			return
		}
		if e := statusOf(t, my, "Last_SQL_Error"); e != "" {
			more := rows(t, my, "SELECT last_error_message FROM performance_schema.replication_applier_status_by_worker WHERE last_error_message<>''")
			t.Fatal(e, more)
		}
		if e := statusOf(t, my, "Last_IO_Error"); e != "" && !strings.Contains(e, "retry") && !strings.Contains(e, "reconnect") {
			t.Fatal(e)
		}
	}
	t.Fatalf("not replicated in time: has %s of %s: %s", one(t, my, "SELECT @@global.gtid_executed"), set, statusOf(t, my, "Replica_IO_State"))
}

func name(s string) string { return "`" + strings.ReplaceAll(s, "`", "``") + "`" }

var ownWords = regexp.MustCompile(`ENGINE=\w+| AUTO_INCREMENT=\d+|    READS SQL DATA\n`)

// ownInclude is what other servers take for a comment.
var ownInclude = regexp.MustCompile(` /\*F! INCLUDE [^*]*\*/`)

// sameDefinitions compares what SHOW CREATE says.
func sameDefinitions(t *testing.T, a, b *sql.DB, schema string) {
	t.Helper()
	inFunDB := strings.Contains(one(t, b, "SELECT VERSION()"), "FunDB")
	for _, x := range []struct{ kind, list string }{
		{"TABLE", "SELECT table_name FROM information_schema.tables WHERE table_type='BASE TABLE' AND table_schema=? ORDER BY 1"},
		{"VIEW", "SELECT table_name FROM information_schema.views WHERE table_schema=? ORDER BY 1"},
		{"TRIGGER", "SELECT trigger_name FROM information_schema.triggers WHERE trigger_schema=? ORDER BY event_object_table, action_timing, event_manipulation, action_order"},
		{"FUNCTION", "SELECT routine_name FROM information_schema.routines WHERE routine_type='FUNCTION' AND routine_schema=? ORDER BY 1"},
		{"PROCEDURE", "SELECT routine_name FROM information_schema.routines WHERE routine_type='PROCEDURE' AND routine_schema=? ORDER BY 1"},
	} {
		p, q := rows(t, a, x.list, schema), rows(t, b, x.list, schema)
		if !slices.Equal(p, q) {
			t.Errorf("%s: %q and %q", x.kind, p, q)
			continue
		}
		for _, n := range p {
			show := func(c *sql.DB) string {
				s := one(t, c, "SHOW CREATE "+x.kind+" "+name(schema)+"."+name(n))
				if x.kind == "TRIGGER" { // without the time
					s = s[:strings.LastIndex(s, "|")]
				}
				if x.kind == "VIEW" {
					s = strings.ReplaceAll(s, name(schema)+".", "")
				}
				s = strings.NewReplacer(`\'`, "''", " CHARACTER SET utf8mb4", "", `"`, "`").Replace(s) // different ways to say the same
				if !inFunDB {
					s = ownInclude.ReplaceAllString(s, "")
				}
				return ownWords.ReplaceAllString(s, "")
			}
			if g, w := show(a), show(b); g != w {
				t.Errorf("%s %s\n%s\n%s", x.kind, n, g, w)
			}
		}
	}
}

func TestSourceOfMySQL(t *testing.T) {
	servers := replicaServers(t)
	for i, my := range servers {
		t.Run(strings.SplitN(one(t, my, "SELECT version()"), "-", 2)[0], func(t *testing.T) { t.Parallel(); testSource(t, my, i == 0) })
	}
}

func testSource(t *testing.T, my *sql.DB, long bool) {
	c := newCluster(t, 2)
	fun := c.conns[0]
	exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "CREATE DATABASE `odd ``name` COLLATE utf8mb4_bin")
	one1, err := fun.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer one1.Close()
	exec(t, one1, "USE d")
	run := func(list ...string) {
		t.Helper()
		for _, q := range list {
			exec(t, one1, q)
		}
	}
	// What is there before the log is on.
	run(replicaTypes(t, fun)...)
	run("SET cte_max_recursion_depth=100000", "SET fundb_bulk_load=1",
		"CREATE TABLE big (id INT AUTO_INCREMENT PRIMARY KEY, n INT, v VARCHAR(500), KEY(n))",
		"INSERT INTO big (n,v) WITH RECURSIVE n AS (SELECT 1 i UNION ALL SELECT i+1 FROM n WHERE i<10000) SELECT i, REPEAT(CHAR(65+i%26),300) FROM n",
		"INSERT INTO big (n,v) SELECT n+10000,v FROM big", "SET fundb_bulk_load=0",
		"CREATE TABLE `odd ``name`.`t ``x` (`a ``b` INT, UNIQUE KEY `k ``y` (`a ``b`)) COMMENT='it''s, (\\n'", "INSERT INTO `odd ``name`.`t ``x` VALUES (1),(NULL),(NULL)",
		"CREATE VIEW z AS SELECT n, COUNT(*) c FROM big GROUP BY n", "CREATE VIEW a AS SELECT * FROM z WHERE n<10",
		"CREATE TABLE audit (id INT AUTO_INCREMENT PRIMARY KEY, what VARCHAR(50))",
		"CREATE TRIGGER t2 AFTER INSERT ON types FOR EACH ROW INSERT INTO audit (what) VALUES (CONCAT('t2 ',NEW.id))",
		"CREATE TRIGGER t1 AFTER INSERT ON types FOR EACH ROW FOLLOWS t2 INSERT INTO audit (what) VALUES (CONCAT('t1 ',NEW.id))",
		"CREATE FUNCTION f(x INT) RETURNS INT RETURN x+1", "CREATE PROCEDURE p(OUT x INT) COMMENT 'a ''b''' BEGIN SELECT COUNT(*) INTO x FROM audit; END",
		"CREATE TABLE parent (id INT PRIMARY KEY)", "CREATE TABLE child (id INT PRIMARY KEY, p INT, CONSTRAINT fk FOREIGN KEY (p) REFERENCES parent(id) ON DELETE CASCADE)",
		"INSERT INTO parent VALUES (1),(2)", "INSERT INTO child VALUES (1,1),(2,1),(3,2)", "CREATE SEQUENCE sq",
		"CREATE TABLE covering (id INT PRIMARY KEY, a VARCHAR(20), b INT, KEY a (a) INCLUDE (b))", "INSERT INTO covering VALUES (1,'One',1),(2,'two',2)",
		"CREATE TABLE old_parts (id INT PRIMARY KEY, v INT) PARTITION BY RANGE (id) (PARTITION p0 VALUES LESS THAN (100), PARTITION p1 VALUES LESS THAN MAXVALUE)", "INSERT INTO old_parts SELECT id, n FROM big WHERE id<200")
	for i := range 8 {
		run(fmt.Sprintf("CREATE TABLE c%d (id INT PRIMARY KEY, v VARCHAR(300))", i), fmt.Sprintf("INSERT INTO c%d SELECT id, v FROM big WHERE id<=2000", i))
	}
	want(t, fun, []string{"OFF|0"}, "SELECT @@fundb_binlog, @@log_bin")
	// FunDB got its data from another server, and the replica learns that it has these transactions.
	const inherited = "5f0c8e2a-0000-11f0-8000-000000000001:1-500"
	exec(t, fun, "SET GLOBAL gtid_purged='"+inherited+"'")
	// The copy begins while an index is being built.
	var building sync.WaitGroup
	building.Go(func() {
		if _, err := c.conns[1].Exec("CREATE INDEX late ON d.big (v(100), n)"); err != nil {
			t.Error(err)
		}
	})
	defer building.Wait()
	for begin := time.Now(); one(t, fun, "SELECT COUNT(*) FROM information_schema.statistics WHERE table_name='big' AND index_name='late'") == "0"; {
		if time.Since(begin) > 5*time.Second {
			t.Fatal("no index")
		}
	}
	exec(t, fun, "SET GLOBAL fundb_binlog=COPY")
	want(t, fun, []string{inherited}, "SELECT @@global.gtid_purged")
	follow(t, my, c.addrs[0], "SOURCE_AUTO_POSITION=1", inherited)

	// Changes while the data is being copied.
	var wg sync.WaitGroup
	done := make(chan struct{})
	for w := range 4 {
		wg.Go(func() {
			db := c.conns[w%2]
			for i := 0; ; i++ {
				select {
				case <-done:
					return
				default:
				}
				for _, q := range []string{
					fmt.Sprintf("UPDATE d.big SET v=CONCAT('w%d-%d',id) WHERE id=%d", w, i, (i*7919+w)%20000+1),
					fmt.Sprintf("DELETE FROM d.big WHERE id=%d", (i*104729+w)%20000+1),
					fmt.Sprintf("INSERT INTO d.big (n,v) VALUES (%d,'new')", i),
					fmt.Sprintf("UPDATE d.big SET id=id+100000 WHERE id=%d", (i*31+w)%20000+1),
				} {
					if _, err := db.Exec(q); err != nil && !strings.Contains(err.Error(), "1213") && !strings.Contains(err.Error(), "1062") {
						t.Errorf("%s: %v", q, err)
						return
					}
				}
			}
		})
	}
	begin := time.Now()
	run("ALTER TABLE old_parts TRUNCATE PARTITION p0", "ALTER TABLE old_parts REORGANIZE PARTITION p1 INTO (PARTITION p1 VALUES LESS THAN (150), PARTITION pm VALUES LESS THAN MAXVALUE)")
	run("CREATE TABLE while_copying (id INT PRIMARY KEY)", "INSERT INTO while_copying VALUES (1)", "CREATE DATABASE later", "CREATE TABLE later.x (id INT PRIMARY KEY)")
	for i := range 8 { // in each state of being copied
		at := func(q string) string { return strings.ReplaceAll(q, "#", fmt.Sprint(i)) }
		switch i % 4 {
		case 0:
			run(at("RENAME TABLE c# TO d#"), at("UPDATE d# SET v='renamed' WHERE id%7=0"))
		case 1:
			run(at("TRUNCATE TABLE c#"), at("INSERT INTO c# VALUES (5,'after')"))
		case 2:
			run(at("ALTER TABLE c# ADD COLUMN n INT DEFAULT 6, ADD KEY (v(10))"), at("UPDATE c# SET n=7 WHERE id%5=0"), at("CREATE TRIGGER g# BEFORE INSERT ON c# FOR EACH ROW SET NEW.n=1"))
		case 3:
			run(at("DROP TABLE c#"), at("CREATE TABLE c# (a INT PRIMARY KEY)"), at("INSERT INTO c# VALUES (1)"))
		}
		time.Sleep(100 * time.Millisecond)
	}
	for one(t, fun, "SELECT @@fundb_binlog") != "ON" {
		if time.Since(begin) > 30*time.Second {
			t.Fatal("not copied in time")
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Log("copied after", time.Since(begin))
	time.Sleep(300 * time.Millisecond)
	close(done)
	wg.Wait()
	upToDate(t, fun, my)
	t.Log("up to date after", time.Since(begin))
	same := func() {
		t.Helper()
		upToDate(t, fun, my)
		for _, s := range []string{"d", "later", "odd `name"} {
			sameDefinitions(t, fun, my, s)
			sameTables(t, fun, my, s)
		}
	}
	run("DROP SEQUENCE sq")
	same()
	run("INSERT INTO types (id) VALUES (500)", "UPDATE types SET id=id+1000 WHERE id<5", "DELETE FROM types WHERE id=1003",
		"DELETE FROM parent WHERE id=1", "UPDATE parent SET id=3 WHERE id=2 AND NOT EXISTS (SELECT 1 FROM child WHERE p=2)",
		"BEGIN", "INSERT INTO while_copying VALUES (2),(3)", "SAVEPOINT s", "INSERT INTO while_copying VALUES (4)", "ROLLBACK TO s", "UPDATE while_copying SET id=5 WHERE id=3", "COMMIT",
		"BEGIN", "INSERT INTO while_copying VALUES (6)", "ROLLBACK",
		"CREATE TABLE a1 (id INT PRIMARY KEY AUTO_INCREMENT, u INT UNIQUE, v VARCHAR(20) NOT NULL DEFAULT 'it''s, `x`', g INT AS (u*2) VIRTUAL, s INT AS (u+1) STORED, KEY kg (g), KEY fx ((u+5)), CONSTRAINT c1 CHECK (u<1000)) AUTO_INCREMENT=50",
		"INSERT INTO a1 (u) VALUES (1),(2),(3)", "INSERT INTO a1 (u,v) VALUES (1,'x') ON DUPLICATE KEY UPDATE v='dup'", "REPLACE INTO a1 (u,v) VALUES (2,'rep')",
		"INSERT INTO a1 (u) VALUES (4),(5) RETURNING id",
		"ALTER TABLE a1 ADD COLUMN n1 INT NOT NULL DEFAULT 3 AFTER id, ADD COLUMN n2 DATETIME(3) NULL COMMENT 'a, b', RENAME COLUMN v TO w",
		"ALTER TABLE a1 MODIFY n2 DATETIME(3) FIRST, DROP COLUMN s, ADD KEY kw (w(5), n1 DESC), ALTER INDEX kg INVISIBLE",
		"ALTER TABLE a1 RENAME INDEX kw TO kw2, DROP KEY fx, DROP CHECK c1, ADD CONSTRAINT c2 CHECK (u<2000) NOT ENFORCED, COMMENT='new', MODIFY w VARCHAR(30) DEFAULT 'q'",
		"ALTER TABLE a1 RENAME COLUMN n1 TO n2x, RENAME COLUMN n2 TO n1", "ALTER TABLE a1 ALTER CHECK c2 ENFORCED", "ALTER TABLE a1 ADD FULLTEXT KEY ft (w)",
		"INSERT INTO a1 (u,w) VALUES (9,'full text')", "ALTER TABLE a1 DROP KEY ft, CHANGE n1 z DATE", "ALTER TABLE a1 CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_bin",
		"ALTER TABLE a1 MODIFY id BIGINT NOT NULL, DROP PRIMARY KEY, ADD PRIMARY KEY (u, id)", "ALTER TABLE a1 RENAME TO a2, ADD COLUMN last INT",
		"CREATE INDEX i1 ON a2 (z) INCLUDE (u)", "DROP INDEX i1 ON a2", "ALTER TABLE child DROP FOREIGN KEY fk", "ALTER TABLE child ADD CONSTRAINT fk2 FOREIGN KEY (p) REFERENCES parent(id) ON UPDATE SET NULL",
		"RENAME TABLE while_copying TO later.moved, a2 TO a1, audit TO audit2", "CREATE OR REPLACE TABLE a1 (x INT)", "INSERT INTO a1 VALUES (1),(1),(2)", "DELETE FROM a1 WHERE x=1 LIMIT 1", "ALTER TABLE a1 ADD PRIMARY KEY (x)", "ALTER TABLE a1 DROP PRIMARY KEY",
		"CREATE TABLE cs AS SELECT id, n FROM big WHERE id<50", "CREATE TABLE lk LIKE types", "INSERT INTO lk SELECT * FROM types", "TRUNCATE TABLE cs",
		"CREATE OR REPLACE VIEW a AS SELECT 1 one", "ALTER VIEW a AS SELECT 'x\\'y' AS `two ``2`", "DROP VIEW z", "DROP TRIGGER t2", "DROP FUNCTION f", "CREATE FUNCTION f(x VARCHAR(10)) RETURNS VARCHAR(20) DETERMINISTIC RETURN CONCAT(x,'\\n')",
		"CREATE TRIGGER t0 BEFORE INSERT ON types FOR EACH ROW SET NEW.c0=1", "CREATE TRIGGER t00 BEFORE INSERT ON types FOR EACH ROW PRECEDES t0 SET NEW.c0=2",
		"DROP TRIGGER t1", "ALTER DATABASE later COLLATE utf8mb4_bin", "CREATE TABLE later.y (v VARCHAR(10))", "INSERT INTO types (id) VALUES (600)",
		"SET sql_mode='ANSI_QUOTES,NO_BACKSLASH_ESCAPES,PIPES_AS_CONCAT'", `CREATE TABLE "q" ("x y" VARCHAR(10) DEFAULT 'a\b' COMMENT 'c\')`, `CREATE PROCEDURE "p2"() SELECT "x y" || 'a\' FROM "q"`, `CREATE VIEW "v2" AS SELECT "x y" || '\' AS c FROM "q"`, "SET sql_mode=DEFAULT",
		"CREATE TEMPORARY TABLE tmp (id INT)", "INSERT INTO tmp VALUES (1)", "INSERT INTO a1 SELECT id+10 FROM tmp", "DROP TEMPORARY TABLE tmp",
		"SET timestamp=1700000000", "CREATE TABLE ts (id INT PRIMARY KEY, t TIMESTAMP(6) DEFAULT CURRENT_TIMESTAMP(6) ON UPDATE CURRENT_TIMESTAMP(6))", "INSERT INTO ts (id) VALUES (1)", "SET timestamp=DEFAULT", "UPDATE ts SET id=2",
		"CREATE TABLE gone (id INT)", "DROP TABLE gone, lk", "CREATE DATABASE gone", "DROP DATABASE gone",
	)
	run(spatialChanges...)
	same()
	run(dividedStatements...)
	run("CREATE TABLE conv (a INT PRIMARY KEY, b INT) PARTITION BY RANGE (a) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20), PARTITION p2 VALUES LESS THAN (30))", "INSERT INTO conv VALUES (1,1),(12,2),(22,3)",
		"ALTER TABLE conv CONVERT PARTITION p2 TO TABLE conv2", "UPDATE conv2 SET b=4", "ALTER TABLE conv CONVERT PARTITION p1 TO TABLE conv1", "ALTER TABLE conv CONVERT TABLE conv1 TO PARTITION p1 VALUES LESS THAN (25)")
	same()
	if t.Failed() {
		return
	}

	// Only the keys and what changes.
	exec(t, fun, "SET GLOBAL binlog_row_image=MINIMAL")
	want(t, fun, []string{"MINIMAL"}, "SELECT @@binlog_row_image")
	run("CREATE TABLE m1 (a INT, b VARCHAR(20), c INT, d TEXT, e INT UNIQUE, f JSON, g INT AS (c*2) STORED, h INT AS (c*3) VIRTUAL, KEY (h), PRIMARY KEY (c, a))",
		"INSERT INTO m1 (a,b,c,d,e) VALUES (1,'x',1,NULL,1),(2,NULL,1,'d',NULL),(3,'z',2,'e',3),(4,'w',2,'f',4)", "UPDATE m1 SET b='y' WHERE a=1", "UPDATE m1 SET b=NULL, d='q' WHERE a IN (1,3)",
		"UPDATE m1 SET b=IF(a=1,'one',b), e=IF(a=2,20,e), f=JSON_OBJECT('a',a)", "UPDATE m1 SET c=c+5 WHERE a<3", "UPDATE m1 SET a=a+10, d=NULL WHERE c=2", "DELETE FROM m1 WHERE a=2", "UPDATE m1 SET b=b",
		"INSERT INTO m1 (a,b,c) VALUES (1,'again',6) ON DUPLICATE KEY UPDATE b='again'", "REPLACE INTO m1 (a,c,e) VALUES (77,7,3)",
		"BEGIN", "UPDATE m1 SET b='t1' WHERE a=1", "UPDATE m1 SET d='t2' WHERE a=1", "DELETE FROM m1 WHERE a=1", "INSERT INTO m1 (a,c,b) VALUES (1,6,'t3')", "UPDATE m1 SET e=99 WHERE a=1", "COMMIT",
		"UPDATE types SET id=id+5000, c0=NULL WHERE id>400", "UPDATE types SET c1=c1", "UPDATE types SET c4=5", "DELETE FROM types WHERE id=5500",
		"CREATE TABLE m2 (a INT, b INT)", "INSERT INTO m2 VALUES (1,1),(1,1),(2,NULL)", "UPDATE m2 SET b=3 WHERE a=2", "DELETE FROM m2 WHERE a=1 LIMIT 1", "DELETE FROM parent WHERE id=3")
	same()
	exec(t, fun, "SET GLOBAL binlog_row_image=FULL")

	// Without the log, and the errors of a replica that lacks something.
	run("SET sql_log_bin=0", "CREATE TABLE secret (id INT)", "INSERT INTO a1 VALUES (99)", "DROP TABLE secret", "DELETE FROM a1 WHERE x=99", "SET sql_log_bin=1")
	same()

	// The other server goes on when the first one stops.
	if h := one(t, fun, "SHOW REPLICAS"); !strings.Contains(h, one(t, my, "SELECT @@server_uuid")) {
		t.Error(h)
	}
	exec(t, my, "STOP REPLICA")
	host, port, _ := net.SplitHostPort(c.addrs[1])
	exec(t, my, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s", host, port))
	exec(t, my, "START REPLICA")
	c.stops[0]()
	one1.Close()
	fun = c.conns[1]
	exec(t, fun, "INSERT INTO d.a1 VALUES (1234)")
	same()

	if long {
		// More than fits into one entry of FoundationDB, and new files.
		exec(t, fun, "CREATE TABLE d.wide (id INT PRIMARY KEY, b LONGTEXT)")
		for i := range 5 {
			exec(t, fun, fmt.Sprintf("INSERT INTO d.wide VALUES (%d, REPEAT('%d', 900000))", i, i))
		}
		same()
	}
	at := strings.Split(one(t, fun, "SHOW BINARY LOG STATUS"), "|")
	if files := rows(t, fun, "SHOW BINARY LOGS"); files[len(files)-1] != at[0]+"|"+at[1]+"|No" {
		t.Error(files, at)
	}
	// By position
	follow(t, my, c.addrs[1], fmt.Sprintf("SOURCE_AUTO_POSITION=0, SOURCE_LOG_FILE='%s', SOURCE_LOG_POS=%s", at[0], at[1]))
	exec(t, fun, "CREATE DATABASE bypos")
	exec(t, fun, "CREATE TABLE bypos.x (id INT PRIMARY KEY)")
	exec(t, fun, "INSERT INTO bypos.x VALUES (3)")
	for i := 0; ; i++ {
		var n int
		if my.QueryRow("SELECT id FROM bypos.x").Scan(&n) == nil && n == 3 {
			break
		}
		if i > 200 {
			t.Fatal("not replicated by position: ", statusOf(t, my, "Last_IO_Error"), statusOf(t, my, "Last_SQL_Error"))
		}
		time.Sleep(50 * time.Millisecond)
	}
	// A log that begins anew does not have what an empty replica needs.
	exec(t, fun, "SET GLOBAL fundb_binlog=OFF")
	exec(t, fun, "INSERT INTO bypos.x VALUES (4)")
	exec(t, fun, "SET GLOBAL fundb_binlog=ON")
	follow(t, my, c.addrs[1], "SOURCE_AUTO_POSITION=1")
	for i := 0; statusOf(t, my, "Last_IO_Errno") != "13114" && statusOf(t, my, "Last_IO_Errno") != "1236"; i++ {
		if i > 200 {
			t.Fatal("no error: ", statusOf(t, my, "Last_IO_Error"))
		}
		time.Sleep(50 * time.Millisecond)
	}
	exec(t, my, "STOP REPLICA")
}

func TestReplicaOfFunDB(t *testing.T) {
	from, to := newCluster(t, 1), newCluster(t, 2)
	a, b := from.conns[0], to.conns[0]
	exec(t, a, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, a, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	exec(t, a, "CREATE DATABASE d")
	conn, err := a.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	exec(t, conn, "USE d")
	for _, q := range replicaTypes(t, a) {
		exec(t, conn, q)
	}
	exec(t, a, "SET GLOBAL fundb_binlog=COPY")
	exec(t, b, "SET GLOBAL fundb_binlog=ON")
	exec(t, a, "SET GLOBAL binlog_row_image=MINIMAL")
	host, port, _ := net.SplitHostPort(from.addrs[0])
	exec(t, b, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	exec(t, b, "START REPLICA")
	for _, q := range []string{"CREATE TABLE y (id INT PRIMARY KEY, a VARCHAR(20), b INT, KEY a (a) INCLUDE (b), KEY none (a) INCLUDE NONE)", "INSERT INTO y VALUES (1,'One',1)", "UPDATE y SET b=2", "ALTER TABLE y DROP KEY a, ADD KEY a (a), ADD KEY b (b) INCLUDE (a)", "CREATE TABLE x (id INT PRIMARY KEY, v INT)", "BEGIN", "INSERT INTO x VALUES (1,1),(2,2)", "UPDATE x SET v=3 WHERE id=1", "COMMIT", "ALTER TABLE x ADD w INT DEFAULT 4 FIRST", "UPDATE types SET id=id+100 WHERE id<4", "UPDATE types SET c0=1, c30=NULL", "DELETE FROM types WHERE id=101", "DELETE FROM x WHERE id=2"} {
		exec(t, conn, q)
	}
	for _, q := range append(slices.Clone(dividedStatements), "CREATE TABLE conv (a INT PRIMARY KEY, b INT) PARTITION BY LIST (a) (PARTITION p0 VALUES IN (1), PARTITION p1 VALUES IN (2))", "INSERT INTO conv VALUES (1,1),(2,2)", "ALTER TABLE conv CONVERT PARTITION p1 TO TABLE conv1") {
		exec(t, conn, q)
	}
	for one(t, a, "SELECT @@fundb_binlog") != "ON" {
		time.Sleep(50 * time.Millisecond)
	}
	caughtUp(t, a, b, "d")
	sameDefinitions(t, a, b, "d")
	sameTables(t, a, b, "d")
	// Its own log has the transactions with their original numbers.
	if set := one(t, a, "SELECT @@gtid_executed"); one(t, b, "SELECT GTID_SUBSET('"+set+"', @@gtid_executed)") != "1" {
		t.Error(set, one(t, b, "SELECT @@gtid_executed"))
	}
	exec(t, b, "STOP REPLICA")
}
