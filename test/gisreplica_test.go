package test

import (
	"context"
	"database/sql"
	"fmt"
	"net"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// mariaPlaces are statements about places as MariaDB writes them.
var mariaPlaces = []string{
	"CREATE TABLE places (id INT PRIMARY KEY, g GEOMETRY REF_SYSTEM_ID=4326 NOT NULL, p POINT DEFAULT (POINT(1,2)), n INT DEFAULT srid(g), SPATIAL KEY (g), KEY (p))",
	"INSERT INTO places (id,g) VALUES (1,GeomFromText('POINT(1 2)',4326)),(2,ST_GeometryFromText('POLYGON((0 0,0 5,5 5,0 0))',4326)),(3,GeomFromText('GEOMETRYCOLLECTION EMPTY'))",
	"UPDATE places SET g=PointFromText('POINT(3 2)',101), p=POINT(7,7) WHERE Within(g,GeomFromText('POLYGON((0 0,0 3,3 3,3 0,0 0))'))",
	"UPDATE places SET p=NULL WHERE id=2", "INSERT INTO places (id,g,p) VALUES (4,LINESTRING(POINT(200,1),POINT(300,2)),POINT(7,7))", "DELETE FROM places WHERE p=POINT(1,2)",
	"ALTER TABLE places ADD COLUMN l LINESTRING FIRST, ADD COLUMN c GEOMETRYCOLLECTION", "UPDATE places SET l=LineString(Point(1,1),Point(2,2)), c=GeometryCollection(Point(1,1))",
	"CREATE TABLE plain (id INT PRIMARY KEY, g POINT NOT NULL)", "INSERT INTO plain VALUES (1,POINT(1,1)),(2,GeomFromText('POINT(2 2)',3857))",
	"CREATE SPATIAL INDEX near ON plain (g)", "INSERT INTO plain VALUES (3,POINT(3,3))", "ALTER TABLE plain DROP INDEX near, MODIFY g GEOMETRY NOT NULL", "UPDATE plain SET g=MultiPoint(Point(1,1),Point(4,4)) WHERE id=3",
	"CREATE TABLE names (a VARCHAR(20), b VARCHAR(20) COLLATE utf8mb4_bin, c ENUM('x','y'), UNIQUE KEY (a))", "INSERT INTO names VALUES ('a','b','x')",
	"ALTER TABLE names ADD d VARCHAR(10) COLLATE utf8mb4_bin, MODIFY b TEXT", "ALTER TABLE names CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_bin, ADD KEY (d)",
	"ALTER TABLE names DEFAULT COLLATE utf8mb4_uca1400_ai_ci, ADD e VARCHAR(9)",
	"CREATE VIEW near AS SELECT id, AsText(l) t, X(p) x, ST_Distance(g,GeomFromText('POINT(1 1)')) d, NumGeometries(c) n FROM places",
	"CREATE FUNCTION far(a POINT) RETURNS DOUBLE DETERMINISTIC RETURN GLength(LineString(a,Point(0,0)))",
	"CREATE TRIGGER moved BEFORE INSERT ON plain FOR EACH ROW SET NEW.g=Centroid(Envelope(NEW.g))", "INSERT INTO plain VALUES (4,GeomFromText('LINESTRING(0 0,4 2)'))",
}

// samePlaces compares what two servers have after mariaPlaces.
func samePlaces(t *testing.T, a, b *sql.DB, schema string, definitions bool) {
	t.Helper()
	for i, q := range []string{
		"SELECT table_name, index_name, index_type FROM information_schema.statistics WHERE table_schema='#' AND table_name IN ('plain','places') ORDER BY 1, 2",
		"SELECT table_name, column_name, data_type, is_nullable FROM information_schema.columns WHERE table_schema='#' AND table_name IN ('plain','places') ORDER BY 1, ordinal_position",
		"SELECT id, HEX(g), HEX(p), n, HEX(l), HEX(c) FROM #.places ORDER BY id", "SELECT id, HEX(g) FROM #.plain ORDER BY id",
		"SELECT id, t, x, n FROM #.near ORDER BY id", "SELECT #.far(POINT(3,4))", "SELECT id FROM #.places WHERE p=POINT(7,7) ORDER BY id",
		"SELECT * FROM #.names", "SELECT column_name, REPLACE(collation_name,'uca1400','0900') FROM information_schema.columns WHERE table_schema='#' AND table_name='names' ORDER BY ordinal_position",
	} {
		if i < 2 && !definitions {
			continue // GEOMETRYCOLLECTION is another type in MySQL, and keys on geometries are always spatial there
		}
		q = strings.ReplaceAll(q, "#", schema)
		want(t, b, rows(t, a, q), q)
	}
}

// anew connects to a FunDB server whose mode has changed.
func anew(t *testing.T, addr, schema string) *sql.DB {
	t.Helper()
	c, err := sql.Open("mysql", "root@tcp("+addr+")/"+schema)
	if err != nil {
		t.Fatal(err)
	}
	c.SetMaxOpenConns(1)
	t.Cleanup(func() { c.Close() })
	return c
}

// TestPlacesFromMariaDB follows a MariaDB server that has geometries, in both kinds of modes.
func TestPlacesFromMariaDB(t *testing.T) {
	for _, mode := range []string{"mariadb", "mysql9.7"} {
		t.Run(mode, func(t *testing.T) {
			schema := scratch("fundb_places_" + mode[:5])
			d := serverAt(t, "MARIADB_DSN", schema)
			if d == nil {
				t.Skip("MARIADB_DSN is not set")
			}
			d.SetMaxOpenConns(1)
			source, err := mysql.ParseDSN(os.Getenv("MARIADB_DSN"))
			if err != nil {
				t.Fatal(err)
			}
			host, port, _ := net.SplitHostPort(source.Addr)
			user := "places" + mode[:5]
			exec(t, d, "CREATE OR REPLACE USER "+user+" IDENTIFIED BY 'repl-secret'")
			defer d.ExecContext(context.Background(), "DROP USER "+user)
			exec(t, d, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO "+user)
			cl := newCluster(t, 1)
			exec(t, cl.conns[0], "SET GLOBAL fundb_compatibility = '"+mode+"'")
			fun := anew(t, cl.addrs[0], "")
			exec(t, fun, "CREATE DATABASE "+schema)
			exec(t, fun, "SET GLOBAL gtid_slave_pos = '"+value(t, d, "SELECT @@gtid_binlog_pos")+"'")
			exec(t, fun, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='%s', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_USE_GTID=slave_pos", host, port, user))
			exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
			exec(t, fun, "START SLAVE")
			for _, q := range mariaPlaces {
				if mode != "mariadb" { // where indexes on geometries are always spatial
					q = strings.Replace(q, ", KEY (p))", ")", 1)
				}
				exec(t, d, q)
			}
			caughtUp(t, d, fun, schema)
			samePlaces(t, d, fun, schema, mode == "mariadb")
		})
	}
}

// TestPlacesToReplicas has a FunDB in MariaDB's mode as the source of MySQL and of MariaDB.
func TestPlacesToReplicas(t *testing.T) {
	c := newCluster(t, 1)
	exec(t, c.conns[0], "SET GLOBAL fundb_compatibility = 'mariadb'")
	fun := anew(t, c.addrs[0], "")
	exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "SET GLOBAL fundb_binlog=COPY")
	for one(t, fun, "SELECT @@fundb_binlog") != "ON" {
		time.Sleep(50 * time.Millisecond)
	}
	servers := replicaServers(t)
	for _, my := range servers {
		follow(t, my, c.addrs[0], "SOURCE_AUTO_POSITION=1")
	}
	var maria *sql.DB
	if dsn := os.Getenv("MARIADB_REPLICA_DSN"); dsn != "" {
		var err error
		if maria, err = sql.Open("mysql", dsn); err != nil {
			t.Fatal(err)
		}
		defer maria.Close()
		host, port, _ := net.SplitHostPort(c.addrs[0])
		exec(t, maria, "STOP SLAVE")
		exec(t, maria, "RESET SLAVE ALL")
		exec(t, maria, "DROP DATABASE IF EXISTS d")
		exec(t, maria, "CREATE DATABASE d")
		at := one(t, fun, "SHOW MASTER STATUS")
		var file, pos string
		if n, _ := fmt.Sscanf(strings.ReplaceAll(at, "|", " "), "%s %s", &file, &pos); n != 2 {
			t.Fatal(at)
		}
		exec(t, maria, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='repl', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_SSL=0, MASTER_USE_GTID=no, MASTER_LOG_FILE='%s', MASTER_LOG_POS=%s", host, port, file, pos))
		exec(t, maria, "START SLAVE")
	}
	conn := anew(t, c.addrs[0], "d")
	for _, q := range mariaPlaces {
		exec(t, conn, q)
	}
	for _, my := range servers {
		upToDate(t, fun, my)
		samePlaces(t, fun, my, "d", false)
		exec(t, my, "STOP REPLICA")
	}
	if maria != nil {
		caughtUp(t, fun, maria, "d")
		samePlaces(t, fun, maria, "d", false)
		exec(t, maria, "STOP SLAVE")
	}
}
