package test

import (
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// cluster is a keyspace of its own with several FunDB servers.
type cluster struct {
	keyspace string
	db       *store.DB
	stops    []func() // kill the servers
	conns    []*sql.DB
	addrs    []string
	servers  []*server.Server
}

func newCluster(t *testing.T, servers int) *cluster {
	t.Helper()
	c := &cluster{keyspace: fmt.Sprintf("replica-%d", time.Now().UnixNano())}
	if external == "" {
		c.db = db.Within(c.keyspace)
		if _, err := server.Prepare(c.db, "root", "", "caching_sha2_password", false); err != nil {
			t.Fatal(err)
		}
	}
	for range servers {
		c.start(t)
	}
	t.Cleanup(func() {
		for i := range c.stops {
			c.stops[i]()
			c.conns[i].Close()
		}
	})
	return c
}

func (c *cluster) start(t *testing.T) *sql.DB {
	if external != "" {
		a, stop := launched(t, c.keyspace, "")
		conn, err := sql.Open("mysql", "root@tcp("+a+")/?interpolateParams=true")
		if err != nil {
			t.Fatal(err)
		}
		c.conns, c.addrs, c.stops = append(c.conns, conn), append(c.addrs, a), append(c.stops, stop)
		return conn
	}
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	s, err := server.New(c.db.Peer(), "caching_sha2_password", nil)
	if err != nil {
		t.Fatal(err)
	}
	done := make(chan struct{})
	go func() { s.Serve(l); close(done) }()
	var once sync.Once
	c.stops = append(c.stops, func() { once.Do(func() { l.Close(); <-done }) })
	conn, err := sql.Open("mysql", "root@tcp("+l.Addr().String()+")/?interpolateParams=true")
	if err != nil {
		t.Fatal(err)
	}
	c.conns, c.addrs, c.servers = append(c.conns, conn), append(c.addrs, l.Addr().String()), append(c.servers, s)
	return conn
}

// replicaColumns has values at the edges of what each type can hold.
var replicaColumns = []struct {
	def  string
	vals []string
}{
	{"TINYINT", []string{"-128", "127", "0"}}, {"TINYINT UNSIGNED", []string{"255", "200"}},
	{"SMALLINT", []string{"-32768", "32767"}}, {"SMALLINT UNSIGNED", []string{"65535"}},
	{"MEDIUMINT", []string{"-8388608", "8388607"}}, {"MEDIUMINT UNSIGNED", []string{"16777215"}},
	{"INT", []string{"-2147483648", "2147483647"}}, {"INT UNSIGNED", []string{"4294967295"}},
	{"BIGINT", []string{"-9223372036854775808", "9223372036854775807"}}, {"BIGINT UNSIGNED", []string{"18446744073709551615"}},
	{"DECIMAL(30,10)", []string{"-12345678901234567890.0123456789", "0.0000000001", "-0.5"}}, {"DECIMAL(5,0)", []string{"-99999", "7"}}, {"DECIMAL(65,30)", []string{"99999999999999999999999999999999999.999999999999999999999999999999"}},
	{"FLOAT", []string{"1.5", "-3.4e38", "0.1"}}, {"DOUBLE", []string{"1.7976931348623157e308", "-0.1", "1e-300"}},
	{"DATE", []string{"'1000-01-01'", "'9999-12-31'"}}, {"DATETIME", []string{"'2026-12-29 01:02:03'"}}, {"DATETIME(3)", []string{"'2026-12-29 01:02:03.456'"}}, {"DATETIME(6)", []string{"'1000-01-01 00:00:00.000001'"}},
	{"TIMESTAMP(6) NULL", []string{"'2038-01-19 03:14:07.499999'", "'1970-01-01 00:00:01'"}}, {"TIMESTAMP NULL", []string{"'2026-07-01 12:00:00'"}},
	{"TIME", []string{"'-838:59:59'", "'838:59:59'"}}, {"TIME(6)", []string{"'-00:00:00.000001'", "'12:34:56.789012'", "'-01:00:00.5'"}}, {"TIME(1)", []string{"'-10:11:12.3'"}}, {"YEAR", []string{"1901", "2155", "0"}},
	{"CHAR(10)", []string{"'abc'", "''", "'ü€😀'"}}, {"VARCHAR(300)", []string{"REPEAT('é',300)", "'a  '"}}, {"VARCHAR(20) CHARACTER SET latin1", []string{"'café €'"}},
	{"BINARY(6)", []string{"x'0001000000'", "'a'"}}, {"VARBINARY(20)", []string{"x'00ff00'", "''"}},
	{"TINYBLOB", []string{"x'00'"}}, {"BLOB", []string{"REPEAT(x'00ff',20000)"}}, {"MEDIUMBLOB", []string{"REPEAT('b',200000)"}}, {"LONGBLOB", []string{"'l'"}},
	{"TINYTEXT", []string{"'t'"}}, {"TEXT", []string{"REPEAT('ж',20000)"}}, {"MEDIUMTEXT", []string{"'m'"}}, {"LONGTEXT", []string{"REPEAT('x',300000)"}},
	{"ENUM('a','b','ü')", []string{"'a'", "'ü'"}}, {"SET('x','y','z','q')", []string{"'x,z'", "''", "'q'"}},
	{"BIT(1)", []string{"1", "0"}}, {"BIT(12)", []string{"b'101010101010'"}}, {"BIT(64)", []string{"18446744073709551615"}},
	{"JSON", []string{`'{"a": [1, -2, 3.5, true, null, "x\\"y"], "b": {"c": 18446744073709551615, "d": 1e100}}'`, "'[]'", "'\"text\"'", "'null'", "'70000'", "CONCAT('[\"',REPEAT('j',70000),'\"]')", "JSON_OBJECT('d', CAST(1.25 AS DECIMAL(10,2)), 't', TIMESTAMP'2026-01-02 03:04:05')"}},
	{"GEOMETRY", []string{"ST_GeomFromText('GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))')", "ST_GeomFromText('POINT(10 20)',4326)", "ST_GeomFromText('GEOMETRYCOLLECTION EMPTY')"}},
	{"POINT SRID 4326", []string{"ST_GeomFromText('POINT(10 20)',4326)"}}, {"POLYGON", []string{"ST_Buffer(POINT(1,1),5,ST_Buffer_Strategy('point_circle',5000))"}},
}

// spatialChanges are statements about places, for a replica.
var spatialChanges = []string{
	"CREATE TABLE places (id INT PRIMARY KEY, g GEOMETRY NOT NULL SRID 4326, p POINT DEFAULT (POINT(1,2)), SPATIAL KEY (g))",
	"INSERT INTO places (id,g) VALUES (1,ST_GeomFromText('POINT(1 2)',4326)),(2,ST_GeomFromText('POLYGON((0 0,0 5,5 5,0 0))',4326)),(3,ST_GeomFromText('GEOMETRYCOLLECTION EMPTY',4326))",
	"UPDATE places SET g=ST_GeomFromText('POINT(3 2)',4326) WHERE ST_Contains(ST_GeomFromText('POLYGON((0 0,0 3,3 3,3 0,0 0))',4326),g)", "UPDATE places SET p=NULL WHERE id=2",
	"CREATE TABLE plain (id INT PRIMARY KEY, g POINT NOT NULL)", "INSERT INTO plain VALUES (1,POINT(1,1)),(2,ST_SRID(POINT(2,2),3857))", "DELETE FROM plain WHERE id=2",
	"ALTER TABLE plain MODIFY g POINT NOT NULL SRID 0", "CREATE SPATIAL INDEX near ON plain (g)", "INSERT INTO plain VALUES (3,POINT(3,3))", "ALTER TABLE plain ADD COLUMN l LINESTRING FIRST, RENAME INDEX near TO nearer",
	"CREATE SPATIAL REFERENCE SYSTEM IF NOT EXISTS 990099 NAME 'of a test' DEFINITION 'PROJCS[\"x\",GEOGCS[\"y\",DATUM[\"z\",SPHEROID[\"s\",6378137,298.25]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.017453292519943278],AXIS[\"Lon\",EAST],AXIS[\"Lat\",NORTH]],PROJECTION[\"Transverse Mercator\",AUTHORITY[\"EPSG\",\"9807\"]],PARAMETER[\"Latitude of natural origin\",0,AUTHORITY[\"EPSG\",\"8801\"]],PARAMETER[\"Longitude of natural origin\",9,AUTHORITY[\"EPSG\",\"8802\"]],PARAMETER[\"Scale factor at natural origin\",0.9996,AUTHORITY[\"EPSG\",\"8805\"]],PARAMETER[\"False easting\",500000,AUTHORITY[\"EPSG\",\"8806\"]],PARAMETER[\"False northing\",0,AUTHORITY[\"EPSG\",\"8807\"]],UNIT[\"metre\",1],AXIS[\"E\",EAST],AXIS[\"N\",NORTH]]'",
	"CREATE TABLE own (id INT PRIMARY KEY, g POINT SRID 990099)", "INSERT INTO own VALUES (1,ST_GeomFromText('POINT(5 6)',990099))", "DROP TABLE own", "DROP SPATIAL REFERENCE SYSTEM 990099",
	"CREATE VIEW near AS SELECT id, ST_AsText(g) t, ST_Distance(g,ST_GeomFromText('POINT(1 1)',4326)) d FROM places",
}

// replicaTypes fills a table t with these values and changes some rows.
func replicaTypes(t *testing.T, c *sql.DB) (statements []string) {
	defs, most := []string{"id INT PRIMARY KEY"}, 0
	for i, x := range replicaColumns {
		defs = append(defs, fmt.Sprintf("c%d %s", i, x.def))
		most = max(most, len(x.vals))
	}
	q := []string{"CREATE TABLE types (" + strings.Join(defs, ", ") + ")", "INSERT INTO types (id) VALUES (0)"}
	for n := range most {
		vals := []string{fmt.Sprint(n + 1)}
		for _, x := range replicaColumns {
			vals = append(vals, x.vals[n%len(x.vals)])
		}
		q = append(q, "INSERT INTO types VALUES ("+strings.Join(vals, ", ")+")")
	}
	for i, x := range replicaColumns {
		q = append(q, fmt.Sprintf("UPDATE types SET c%d=%s WHERE id=0", i, x.vals[0]), fmt.Sprintf("UPDATE types SET c%d=NULL WHERE id=1", i))
	}
	return q
}

// sameTables compares all tables of a schema.
func sameTables(t *testing.T, a, b *sql.DB, schema string) {
	t.Helper()
	names := func(c *sql.DB) []string {
		return rows(t, c, "SELECT table_name FROM information_schema.tables WHERE table_schema=? AND table_type='BASE TABLE' ORDER BY 1", schema)
	}
	x, y := names(a), names(b)
	if !slices.Equal(x, y) {
		t.Fatalf("tables %q and %q", x, y)
	}
	for _, n := range x {
		q := "SELECT * FROM " + name(schema) + "." + name(n)
		p, r := rows(t, a, q), rows(t, b, q)
		slices.Sort(p)
		slices.Sort(r)
		if !slices.Equal(p, r) {
			for i := range max(len(p), len(r)) {
				if i >= len(p) || i >= len(r) || p[i] != r[i] {
					g, w := "(none)", "(none)"
					if i < len(p) {
						g = p[i]
					}
					if i < len(r) {
						w = r[i]
					}
					at := 0
					for at < min(len(g), len(w)) && g[at] == w[at] {
						at++
					}
					cut := func(s string) string { return s[max(0, min(at-40, len(s))):min(len(s), at+80)] }
					t.Errorf("%s: %d and %d rows; row %d differs at %d:\n %q\n %q", n, len(p), len(r), i, at, cut(g), cut(w))
					break
				}
			}
		}
	}
}

func one(t *testing.T, c *sql.DB, q string) string {
	t.Helper()
	r := rows(t, c, q)
	if len(r) != 1 {
		t.Fatalf("%s: %d rows", q, len(r))
	}
	return r[0]
}

// statusOf returns one column of SHOW REPLICA STATUS.
func statusOf(t *testing.T, c *sql.DB, column string) string {
	t.Helper()
	r, err := c.Query("SHOW REPLICA STATUS")
	if err != nil {
		t.Fatal(err)
	}
	defer r.Close()
	names, _ := r.Columns()
	vals, to := make([]sql.NullString, len(names)), make([]any, len(names))
	for i := range vals {
		to[i] = &vals[i]
	}
	for r.Next() {
		if err := r.Scan(to...); err != nil {
			t.Fatal(err)
		}
	}
	return vals[slices.Index(names, column)].String
}

// caughtUp waits until a row that is written to the source now has arrived, as long as the
// replica gets further.
func caughtUp(t *testing.T, source, replica *sql.DB, schema string) {
	t.Helper()
	n := rand.Int64()
	exec(t, source, "CREATE TABLE IF NOT EXISTS `"+schema+"`.caught_up (n BIGINT PRIMARY KEY)")
	exec(t, source, "INSERT INTO `"+schema+"`.caught_up VALUES (?)", n)
	begin, at := time.Now(), ""
	for until := begin.Add(40 * time.Second); time.Now().Before(until) && time.Since(begin) < 5*time.Minute; time.Sleep(50 * time.Millisecond) {
		var got int64
		if replica.QueryRow("SELECT n FROM `"+schema+"`.caught_up WHERE n=?", n).Scan(&got) == nil {
			if took := time.Since(begin); took > 5*time.Second {
				t.Logf("caught up after %.1f s", took.Seconds())
			}
			return
		}
		if now := statusOf(t, replica, "Relay_Source_Log_File") + statusOf(t, replica, "Exec_Source_Log_Pos"); now != at {
			until, at = time.Now().Add(40*time.Second), now
		}
		if e := statusOf(t, replica, "Last_SQL_Error"); e != "" {
			t.Fatal(e)
		}
	}
	t.Fatalf("not replicated in time: %s, %s", statusOf(t, replica, "Replica_IO_State"), statusOf(t, replica, "Last_IO_Error"))
}

// replicateFrom makes a cluster replicate one schema of the MySQL server.
func replicateFrom(t *testing.T, my, fun *sql.DB, schema string, gtid bool) {
	t.Helper()
	c, err := mysql.ParseDSN(os.Getenv("MYSQL_DSN"))
	if err != nil {
		t.Fatal(err)
	}
	host, port, _ := net.SplitHostPort(c.Addr)
	exec(t, my, "CREATE USER IF NOT EXISTS repl IDENTIFIED BY 'repl-secret'")
	exec(t, my, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	at := strings.Split(one(t, my, "SHOW BINARY LOG STATUS"), "|")
	q := fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, GET_SOURCE_PUBLIC_KEY=1, ", host, port)
	if gtid {
		exec(t, fun, "SET GLOBAL gtid_purged=?", one(t, my, "SELECT @@global.gtid_executed"))
		q += "SOURCE_AUTO_POSITION=1"
	} else {
		q += fmt.Sprintf("SOURCE_LOG_FILE='%s', SOURCE_LOG_POS=%s", at[0], at[1])
	}
	exec(t, fun, q)
	exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
	exec(t, fun, "START REPLICA")
}

func TestReplicaOfMySQL(t *testing.T) {
	for _, gtid := range []bool{false, true} {
		t.Run(fmt.Sprintf("gtid=%v", gtid), func(t *testing.T) {
			schema := scratch("fundb_repl")
			if gtid {
				schema += "_g"
			}
			my := mysqlForTest(t, schema)
			if gtid && one(t, my, "SELECT @@global.gtid_mode") != "ON" {
				t.Skip("the server has gtid_mode=OFF")
			}
			c := newCluster(t, 2)
			fun := c.conns[0]
			exec(t, fun, "CREATE DATABASE "+schema)
			replicateFrom(t, my, fun, schema, gtid)
			exec(t, my, "DROP DATABASE "+schema)
			exec(t, my, "CREATE DATABASE "+schema)
			my.SetMaxOpenConns(1)
			exec(t, my, "USE "+schema)
			for _, q := range replicaTypes(t, my) {
				exec(t, my, q)
			}
			for _, q := range []string{
				"CREATE TABLE a (id INT AUTO_INCREMENT PRIMARY KEY, u INT UNIQUE, v VARCHAR(20), g INT AS (u*2) VIRTUAL, s INT AS (u+1) STORED, KEY(g))",
				"INSERT INTO a (u,v) VALUES (1,'a'),(2,'b'),(3,'c')",
				"UPDATE a SET u=u+10 ORDER BY u DESC", "UPDATE a SET id=id+100", "DELETE FROM a WHERE u=12", "REPLACE INTO a (id,u,v) VALUES (101,13,'r')",
				"INSERT INTO a (u,v) VALUES (50,'x') ON DUPLICATE KEY UPDATE v='y'",
				"BEGIN", "INSERT INTO a (u) VALUES (60)", "SAVEPOINT s", "INSERT INTO a (u) VALUES (61)", "ROLLBACK TO s", "UPDATE a SET v='in trx' WHERE u=60", "COMMIT",
				"CREATE TABLE nokey (x INT, y VARCHAR(10), KEY(x))", "INSERT INTO nokey VALUES (1,'a'),(1,'a'),(1,NULL),(NULL,'n'),(2,'b')",
				"DELETE FROM nokey WHERE x=1 LIMIT 1", "UPDATE nokey SET y='z' WHERE x IS NULL",
				"CREATE TABLE parent (id INT PRIMARY KEY)",
				"CREATE TABLE child (id INT PRIMARY KEY, p INT, FOREIGN KEY (p) REFERENCES parent(id) ON DELETE CASCADE ON UPDATE SET NULL)",
				"INSERT INTO parent VALUES (1),(2),(3)", "INSERT INTO child VALUES (1,1),(2,1),(3,2),(4,3)", "DELETE FROM parent WHERE id=1", "UPDATE parent SET id=20 WHERE id=2",
				"CREATE TABLE copy AS SELECT id, u FROM a", "CREATE TABLE copy2 LIKE a", "INSERT INTO copy2 (u,v) SELECT u,v FROM a",
				"ALTER TABLE a ADD COLUMN extra INT NOT NULL DEFAULT 7 AFTER id, DROP COLUMN v", "INSERT INTO a (u) VALUES (70)", "UPDATE a SET extra=8 WHERE u=70",
				"RENAME TABLE copy TO copied", "CREATE INDEX i ON copied (u)", "TRUNCATE copy2", "CREATE VIEW w AS SELECT * FROM a",
				"CREATE TRIGGER trg AFTER INSERT ON copied FOR EACH ROW INSERT INTO nokey VALUES (NEW.id,'trg')", "INSERT INTO copied VALUES (900,900)",
				"SET binlog_row_image=MINIMAL", "UPDATE a SET extra=9 WHERE u=70", "INSERT INTO a (u) VALUES (71)", "DELETE FROM a WHERE u=60", "SET binlog_row_image=FULL",
				"SET binlog_transaction_compression=ON", "INSERT INTO a (u) VALUES (80)", "UPDATE types SET id=id+100", "SET binlog_transaction_compression=OFF",
				"SET sql_mode='ANSI_QUOTES'", `CREATE TABLE "quoted" ("x y" INT PRIMARY KEY)`, "INSERT INTO quoted VALUES (1)", "SET sql_mode=DEFAULT",
				"CREATE TABLE gone (id INT)", "DROP TABLE gone", "CREATE TEMPORARY TABLE tmp (id INT)", "INSERT INTO tmp VALUES (1)", "DROP TEMPORARY TABLE tmp",
			} {
				exec(t, my, q)
			}
			for _, q := range slices.Concat(spatialChanges, dividedStatements) {
				exec(t, my, q)
			}
			begin := time.Now()
			caughtUp(t, my, fun, schema)
			t.Log("caught up in", time.Since(begin))
			c.upToDateSays(t)
			begin = time.Now()
			sameTables(t, fun, my, schema)
			// More rows than fit into one transaction of FoundationDB.
			exec(t, my, "SET cte_max_recursion_depth=100000")
			exec(t, my, "CREATE TABLE large (id INT PRIMARY KEY, v VARCHAR(500), KEY (v(20)))")
			exec(t, my, "INSERT INTO large WITH RECURSIVE n AS (SELECT 1 i UNION ALL SELECT i+1 FROM n WHERE i<40000) SELECT i, REPEAT(CHAR(65+i%26),400) FROM n")
			exec(t, my, "UPDATE large SET v=CONCAT(id,v) WHERE id%3=0")
			t.Log("source took", time.Since(begin))
			begin = time.Now()
			// The server that does it stops, and another goes on.
			before := statusOf(t, fun, "Replicating_Server")
			for i, stop := range c.stops {
				if strings.Contains(before, c.addrs[i]) {
					stop()
					fun = c.conns[1-i]
					break
				}
			}
			t.Log("stopped in", time.Since(begin))
			exec(t, my, "DELETE FROM large WHERE id%5=0")
			caughtUp(t, my, fun, schema)
			t.Log("large transactions after", time.Since(begin))
			sameTables(t, fun, my, schema)
			if now := statusOf(t, fun, "Replicating_Server"); now == before {
				t.Errorf("still %s", now)
			}
			for _, n := range []string{"a", "types", "nokey", "parent", "child", "large", "places", "plain", "divided", "hashed", "listed", "later_divided"} {
				if _, bad, err := checkTable(c.db, schema, n); err != nil || len(bad) > 0 {
					t.Errorf("%s: %v %v", n, err, bad)
				}
			}
			// Stopping, starting, an error and how to skip it.
			exec(t, fun, "STOP REPLICA")
			exec(t, my, "CREATE DATABASE "+schema+"_else")
			t.Cleanup(func() { my.Exec("DROP DATABASE " + schema + "_else") })
			exec(t, my, "CREATE TABLE "+schema+"_else.t (id INT AUTO_INCREMENT PRIMARY KEY)")
			exec(t, my, "INSERT INTO "+schema+"_else.t VALUES ()") // sql_replica_skip_counter does not count this
			exec(t, my, "INSERT INTO parent VALUES (77)")
			exec(t, fun, "INSERT INTO "+schema+".parent VALUES (77)")
			exec(t, fun, "START REPLICA")
			for i := 0; statusOf(t, fun, "Last_SQL_Errno") != "1062"; i++ {
				if i > 200 {
					t.Fatal("no error")
				}
				time.Sleep(50 * time.Millisecond)
			}
			exec(t, fun, "SET GLOBAL sql_replica_skip_counter=1")
			exec(t, fun, "START REPLICA")
			caughtUp(t, my, fun, schema)
			sameTables(t, fun, my, schema)
			exec(t, fun, "STOP REPLICA")
			exec(t, fun, "RESET REPLICA ALL")
			want(t, fun, []string{}, "SHOW REPLICA STATUS")
		})
	}
}
