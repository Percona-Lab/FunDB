package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// copyFrom has a cluster copy a schema of the server that a variable names, and replicate it.
func copyFrom(t *testing.T, variable string, source, fun *sql.DB, schema, options string) {
	t.Helper()
	c, err := mysql.ParseDSN(os.Getenv(variable))
	if err != nil {
		t.Fatal(err)
	}
	host, port, _ := net.SplitHostPort(c.Addr)
	exec(t, source, "CREATE USER IF NOT EXISTS copier IDENTIFIED BY 'copy-secret'")
	exec(t, source, "GRANT SELECT, SHOW VIEW, TRIGGER, EVENT, LOCK TABLES, REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO copier")
	if variable == "MYSQL_DSN" {
		exec(t, source, "GRANT SHOW_ROUTINE ON *.* TO copier")
	}
	exec(t, fun, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='copier', SOURCE_PASSWORD='copy-secret', SOURCE_CONNECT_RETRY=1, GET_SOURCE_PUBLIC_KEY=1, FUNDB_COPY_DATA=1%s", host, port, options))
	exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
	exec(t, fun, "START REPLICA")
}

// copyTables are of the kinds that are copied in different ways. The last two have no primary
// key by which they can be read in parts.
var copyTables = []string{
	"CREATE TABLE numbers (id INT AUTO_INCREMENT PRIMARY KEY, u INT UNIQUE, v VARCHAR(60), g INT AS (u*2) VIRTUAL, s INT AS (u+1) STORED, KEY (g), KEY (v))",
	"CREATE TABLE pairs (a INT, b VARCHAR(20) COLLATE utf8mb4_unicode_ci, c DECIMAL(12,3), v INT, PRIMARY KEY (a,b,c), KEY (v))",
	"CREATE TABLE names (n VARCHAR(40) CHARACTER SET latin1 PRIMARY KEY, v INT)",
	"CREATE TABLE raw (k BINARY(4) PRIMARY KEY, d DATETIME(6), v INT)",
	"CREATE TABLE days (d DATE, n INT, v INT, PRIMARY KEY (d,n)) PARTITION BY RANGE (YEAR(d)) (PARTITION a VALUES LESS THAN (2020), PARTITION b VALUES LESS THAN MAXVALUE)",
	"CREATE TABLE parent (id INT PRIMARY KEY, v INT)",
	"CREATE TABLE child (id INT PRIMARY KEY, p INT, q INT, KEY (p), FOREIGN KEY (p) REFERENCES parent (id) ON DELETE CASCADE, FOREIGN KEY (q) REFERENCES parent (id) ON DELETE SET NULL ON UPDATE CASCADE)",
	"CREATE TABLE nokey (x INT, y VARCHAR(20), KEY (x))",
	"CREATE TABLE kinds (k ENUM('one','two','three'), n INT, v INT, PRIMARY KEY (k,n))",
	"CREATE TABLE void (id INT PRIMARY KEY, v INT)",
}

// fillCopy puts rows into them, n into the largest.
func fillCopy(t *testing.T, c *sql.DB, n int) {
	t.Helper()
	exec(t, c, "CREATE TABLE digits (d INT PRIMARY KEY)")
	exec(t, c, "INSERT INTO digits VALUES (0),(1),(2),(3),(4),(5),(6),(7),(8),(9)")
	exec(t, c, "CREATE TABLE seq (i INT PRIMARY KEY)")
	exec(t, c, "INSERT INTO seq SELECT a.d+10*b.d+100*c.d+1000*d.d+10000*e.d+100000*f.d i FROM digits a, digits b, digits c, digits d, digits e, digits f HAVING i < "+fmt.Sprint(n))
	for _, q := range []string{
		"INSERT INTO numbers (id,u,v) SELECT i+1, i*2, CONCAT(REPEAT(CHAR(65+i%26),40),i) FROM seq",
		"INSERT INTO pairs SELECT i%100, CONCAT('n',i DIV 100), i/8, i FROM seq",
		"INSERT INTO names SELECT CONCAT(_utf8mb4'é',i), i FROM seq WHERE i%4=0",
		"INSERT INTO raw SELECT UNHEX(LPAD(HEX(i*7919),8,'0')), '2020-01-01' + INTERVAL i MICROSECOND, i FROM seq WHERE i%4=0",
		"INSERT INTO days SELECT '2015-01-01' + INTERVAL i%4000 DAY, i, i FROM seq WHERE i%4=0",
		"INSERT INTO parent SELECT i, i FROM seq WHERE i%10=0", "INSERT INTO child SELECT i, i-i%10, IF(i%3=0,NULL,(i*10)%(SELECT MAX(id) FROM parent) DIV 10*10) FROM seq WHERE i%2=0",
		"INSERT INTO nokey SELECT i%1000, IF(i%7=0,NULL,CONCAT('y',i%50)) FROM seq WHERE i%4=0",
		"INSERT INTO kinds SELECT 1+i%3, i, i FROM seq WHERE i%8=0",
	} {
		exec(t, c, q)
	}
}

// keepChanging writes to these tables until stop is closed, in many ways and in several sessions.
func keepChanging(t *testing.T, c *sql.DB, n int, stop chan struct{}) (done *atomic.Int64, wait func()) {
	var g sync.WaitGroup
	done = &atomic.Int64{}
	for w := range 6 {
		g.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 7))
			for {
				select {
				case <-stop:
					return
				default:
				}
				i, j := r.IntN(n), r.IntN(n)
				var list []string
				switch r.IntN(14) {
				case 0: // unique values go from row to row
					list = []string{fmt.Sprintf("DELETE FROM numbers WHERE u=%d", i*2), fmt.Sprintf("UPDATE numbers SET u=%d WHERE id=%d", i*2, j+1)}
				case 1:
					list = []string{fmt.Sprintf("UPDATE numbers SET u=NULL WHERE id=%d", i+1), fmt.Sprintf("REPLACE INTO numbers (id,u,v) VALUES (%d,%d,'replaced')", j+1, i*2)}
				case 2:
					list = []string{fmt.Sprintf("INSERT INTO numbers (u,v) VALUES (%d,'new') ON DUPLICATE KEY UPDATE v=CONCAT('again',id)", r.IntN(4*n))}
				case 3: // primary keys too
					list = []string{fmt.Sprintf("UPDATE IGNORE numbers SET id=%d WHERE id=%d", r.IntN(3*n), i+1)}
				case 4:
					list = []string{fmt.Sprintf("DELETE FROM pairs WHERE a=%d AND b='n%d'", i%100, i/100), fmt.Sprintf("REPLACE INTO pairs VALUES (%d,'N%d',%d.125,%d)", j%100, j/100, i, i)}
				case 5:
					list = []string{fmt.Sprintf("UPDATE pairs SET v=v+1 WHERE a=%d AND b<'n2'", i%100)}
				case 6:
					list = []string{fmt.Sprintf("REPLACE INTO names VALUES (CONCAT(_utf8mb4'É',%d),%d)", i, j), fmt.Sprintf("DELETE FROM raw WHERE v=%d", j)}
				case 7:
					list = []string{fmt.Sprintf("UPDATE days SET d=d+INTERVAL 1 YEAR WHERE d='2019-01-01'+INTERVAL %d DAY", i%700), fmt.Sprintf("DELETE FROM kinds WHERE n=%d", i/8*8)}
				case 8: // rows follow their parents, which come back
					p := i / 10 * 10
					list = []string{fmt.Sprintf("DELETE FROM parent WHERE id=%d", p), fmt.Sprintf("INSERT IGNORE INTO parent VALUES (%d,-1)", p), fmt.Sprintf("INSERT IGNORE INTO child VALUES (%d,%d,%d)", p, p, p)}
				case 9:
					list = []string{fmt.Sprintf("DELETE FROM parent WHERE id=%d", i/10*10), fmt.Sprintf("INSERT IGNORE INTO parent VALUES (%d,-2)", j/10*10)}
				case 10:
					list = []string{fmt.Sprintf("INSERT INTO nokey VALUES (%d,'n'),(%d,'n')", i%1000, i%1000), fmt.Sprintf("DELETE FROM nokey WHERE x=%d LIMIT 3", j%1000)}
				case 11:
					list = []string{fmt.Sprintf("UPDATE nokey SET y='u' WHERE x=%d LIMIT 2", j%1000)}
				case 12:
					list = []string{fmt.Sprintf("REPLACE INTO void VALUES (%d,%d)", i%50, j), fmt.Sprintf("DELETE FROM void WHERE id=%d", j%50)}
				case 13:
					list = []string{fmt.Sprintf("UPDATE kinds SET k='two' WHERE n=%d", i/8*8), fmt.Sprintf("UPDATE raw SET k=UNHEX(LPAD(HEX(%d),8,'0')) WHERE k=UNHEX(LPAD(HEX(%d),8,'0'))", i*7919+1, i/4*4*7919)}
				}
				tx, err := c.BeginTx(context.Background(), nil)
				if err != nil {
					t.Error(err)
					return
				}
				for _, q := range list {
					if _, err = tx.Exec(q); err != nil {
						break
					}
				}
				if err != nil { // a deadlock or a key that exists
					tx.Rollback()
				} else if tx.Commit() == nil {
					done.Add(1)
				}
			}
		})
	}
	return done, g.Wait
}

// copyDone waits until a cluster has the copy and what has changed since.
func copyDone(t *testing.T, source, fun *sql.DB, schema string) {
	t.Helper()
	begin, last := time.Now(), ""
	for time.Since(begin) < 100*time.Second {
		if e := statusOf(t, fun, "Last_Error"); e != "" {
			t.Fatal(e)
		}
		s := statusOf(t, fun, "Replica_IO_State")
		if s != last {
			t.Logf("%.1f s: %s", time.Since(begin).Seconds(), s)
		}
		if last = s; s == "Waiting for source to send event" {
			caughtUp(t, source, fun, schema)
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	t.Fatal("the copy takes too long: ", last)
}

func (c *cluster) checkCopy(t *testing.T, source, fun *sql.DB, schema string) {
	t.Helper()
	sameTables(t, fun, source, schema)
	for _, n := range rows(t, fun, "SELECT table_name FROM information_schema.tables WHERE table_schema=? AND table_type='BASE TABLE'", schema) {
		if _, bad, err := checkTable(c.db, schema, n); err != nil || len(bad) > 0 {
			t.Errorf("%s: %v %.300v", n, err, bad)
		}
	}
}

// objectsToCopy are not tables. The view and the function need what comes later.
var objectsToCopy = []string{
	"CREATE FUNCTION twice (n INT) RETURNS INT DETERMINISTIC RETURN n*2",
	"CREATE VIEW a_view AS SELECT id, v, twice(id) t FROM z_view",
	"CREATE PROCEDURE p () SELECT COUNT(*) FROM numbers",
	"CREATE TRIGGER before_void BEFORE INSERT ON void FOR EACH ROW SET NEW.v=IFNULL(NEW.v,1)",
	"CREATE EVENT e ON SCHEDULE EVERY 1 DAY DO DELETE FROM void",
}

func testCopy(t *testing.T, variable, options string, rowsOf int, during func(c *cluster, source *sql.DB, schema string)) {
	schema := scratch("fundb_copy")
	source := mysqlForTest(t, schema)
	if variable != "MYSQL_DSN" {
		if source = serverAt(t, variable, schema); source == nil {
			t.Skip(variable + " is not set")
		}
	}
	for _, q := range copyTables {
		exec(t, source, q)
	}
	fillCopy(t, source, rowsOf)
	if variable == "MYSQL_DSN" {
		source.SetMaxIdleConns(10)
		one := func() *sql.Conn { c, _ := source.Conn(context.Background()); return c }()
		for _, q := range replicaTypes(t, source) {
			if _, err := one.ExecContext(context.Background(), q); err != nil {
				t.Fatal(q, err)
			}
		}
		one.Close()
	}
	exec(t, source, "CREATE VIEW z_view AS SELECT id, v FROM numbers")
	for _, q := range objectsToCopy {
		exec(t, source, q)
	}
	c := newCluster(t, 2)
	fun := c.conns[0]
	if variable != "MYSQL_DSN" {
		exec(t, fun, "SET GLOBAL fundb_compatibility = 'mariadb'")
		fun = anew(t, c.addrs[0], "")
	}
	stop := make(chan struct{})
	done, wait := keepChanging(t, source, rowsOf, stop)
	time.Sleep(300 * time.Millisecond)
	copyFrom(t, variable, source, fun, schema, options)
	if during != nil {
		during(c, source, schema)
	}
	for i := 0; !strings.HasPrefix(statusOf(t, c.conns[1], "Replica_IO_State"), "Waiting") && statusOf(t, c.conns[1], "Last_Error") == "" && i < 300; i++ {
		time.Sleep(100 * time.Millisecond)
	}
	close(stop)
	wait()
	t.Log(done.Load(), "transactions meanwhile")
	copyDone(t, source, c.conns[1], schema)
	c.checkCopy(t, source, c.conns[1], schema)
	fun = c.conns[1]
	if got, want := one(t, fun, "SELECT COUNT(*), SUM(t) FROM "+schema+".a_view"), one(t, source, "SELECT COUNT(*), SUM(t) FROM "+schema+".a_view"); got != want {
		t.Errorf("view: %s, not %s", got, want)
	}
	for _, q := range []string{"SELECT COUNT(*) FROM information_schema.triggers WHERE trigger_schema=?", "SELECT COUNT(*) FROM information_schema.events WHERE event_schema=?", "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema=?", "SELECT GROUP_CONCAT(index_name,column_name,non_unique ORDER BY table_name,index_name,seq_in_index) FROM information_schema.statistics WHERE table_schema=?"} {
		if got, want := rows(t, fun, q, schema), rows(t, source, q, schema); got[0] != want[0] {
			t.Errorf("%s: %s, not %s", q, got, want)
		}
	}
}

func TestCopyMySQL(t *testing.T) { testCopy(t, "MYSQL_DSN", "", 100000, nil) }
func TestCopyMySQLGTID(t *testing.T) {
	testCopy(t, "MYSQL_DSN", ", SOURCE_AUTO_POSITION=1, FUNDB_COPY_THREADS=3", 50000, nil)
}
func TestCopyMariaDB(t *testing.T) { testCopy(t, "MARIADB_DSN", "", 100000, nil) }

// TestCopyRedefined has definitions change during the copy.
func TestCopyRedefined(t *testing.T) {
	testCopy(t, "MYSQL_DSN", "", 100000, func(c *cluster, source *sql.DB, schema string) {
		for _, q := range []string{
			"ALTER TABLE numbers ADD COLUMN extra INT NOT NULL DEFAULT 5 AFTER id", "CREATE TABLE late (id INT PRIMARY KEY, v INT)", "INSERT INTO late VALUES (1,1),(2,2)",
			"RENAME TABLE pairs TO pairs2, late TO later", "INSERT INTO later VALUES (3,3)", "CREATE TABLE pairs LIKE pairs2", "TRUNCATE void", "DROP TABLE seq", "ALTER TABLE parent ADD KEY (v)",
			"CREATE VIEW new_view AS SELECT * FROM later", "DROP PROCEDURE p", "CREATE PROCEDURE p2 () SELECT 1", "ALTER TABLE names DROP COLUMN v, ADD COLUMN v INT FIRST",
		} {
			exec(t, source, q)
			time.Sleep(200 * time.Millisecond)
		}
	})
}

// TestCopyLostServer stops the server that copies, twice.
func TestCopyLostServer(t *testing.T) {
	testCopy(t, "MYSQL_DSN", "", 120000, func(c *cluster, source *sql.DB, schema string) {
		for range 2 {
			time.Sleep(800 * time.Millisecond)
			state, at := statusOf(t, c.conns[1], "Replica_IO_State"), statusOf(t, c.conns[1], "Replicating_Server")
			t.Log(state, "by", at)
			exec(t, c.conns[1], "STOP REPLICA")
			time.Sleep(200 * time.Millisecond)
			exec(t, c.conns[1], "START REPLICA")
		}
		time.Sleep(time.Second)
		if at := statusOf(t, c.conns[1], "Replicating_Server"); strings.Contains(at, c.addrs[0]) {
			c.stops[0]()
		}
	})
}
