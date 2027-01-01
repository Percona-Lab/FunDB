package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"net"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// dictionary makes one with a name that no other test uses, and removes it at the end.
func dictionary(t *testing.T, c querier, name, text string) string {
	t.Helper()
	name = strings.NewReplacer("/", "_", "=", "_").Replace(t.Name()) + "_" + name
	exec(t, c, "CREATE COMPRESSION_DICTIONARY `"+name+"` ('"+text+"')")
	return name
}

// TestCompressedDefinitions has the answers of Percona Server 9.7, and what FunDB adds.
func TestCompressedDefinitions(t *testing.T) {
	d := open(t, true)
	c := session(t, d)
	exec(t, c, "SET @d = 'onetwothree', @`odd name` = X'00FF27'")
	for _, n := range []string{"d1", "d2", "d3", "d4", "d5", "d6", "d7"} {
		exec(t, c, "DROP COMPRESSION_DICTIONARY IF EXISTS "+n)
	}
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d1 (@d)")
	fails(t, c, 7003, "CREATE COMPRESSION_DICTIONARY d1 ('x')")
	fails(t, c, 7003, "CREATE COMPRESSION_DICTIONARY D1 ('x')")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY IF NOT EXISTS d1 ('x')")
	want(t, c, []string{"Note|7003|Compression dictionary 'd1' already exists"}, "SHOW WARNINGS")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d2 ('one' 'two')")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d3 ('')")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d4 (@nothing)")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d5 (@`odd name`)")
	exec(t, c, "SET @l = REPEAT('a', 32506)")
	exec(t, c, "CREATE COMPRESSION_DICTIONARY d6 (@l)")
	exec(t, c, "SET @l = REPEAT('a', 32507)")
	fails(t, c, 7006, "CREATE COMPRESSION_DICTIONARY d7 (@l)")
	fails(t, c, 7005, "CREATE COMPRESSION_DICTIONARY "+strings.Repeat("a", 65)+" ('x')")
	for _, wrong := range []string{"d7 ('one', 'two')", "d7 (NULL)", "d7 (123)", "d7 (CONCAT('a', 'b'))", "d7 ()", "d7", "'' ('x')", "d7 ('x') more"} {
		fails(t, c, 1064, "CREATE COMPRESSION_DICTIONARY "+wrong)
	}
	want(t, c, []string{"1|d1|onetwothree", "1|d2|onetwo", "1|d3|", "1|d4|", "1|d5|\x00\xff'"},
		"SELECT * FROM information_schema.compression_dictionary WHERE dict_name IN ('d1', 'd2', 'd3', 'd4', 'd5') ORDER BY dict_name")

	exec(t, c, `CREATE TABLE t (id INT PRIMARY KEY, a TEXT COLUMN_FORMAT COMPRESSED,
		b VARCHAR(200) COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY d1 NOT NULL DEFAULT 'x' COMMENT 'c', c JSON COLUMN_FORMAT COMPRESSED,
		d VARBINARY(20) COLUMN_FORMAT COMPRESSED, h BLOB GENERATED ALWAYS AS (a) STORED COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY D1 INVISIBLE,
		l LONGTEXT COLUMN_FORMAT COMPRESSED USING lz4, z TEXT COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY d1 USING zstd NOT NULL,
		m TEXT COMPRESSED=lz4)`)
	definition := strings.Join([]string{"CREATE TABLE `t` (", "  `id` int NOT NULL,",
		"  `a` text /*!50633 COLUMN_FORMAT COMPRESSED */,",
		"  `b` varchar(200) NOT NULL /*!50633 COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY `d1` */ DEFAULT 'x' COMMENT 'c',",
		"  `c` json /*!50633 COLUMN_FORMAT COMPRESSED */ DEFAULT NULL,",
		"  `d` varbinary(20) /*!50633 COLUMN_FORMAT COMPRESSED */ DEFAULT NULL,",
		"  `h` blob GENERATED ALWAYS AS (`a`) STORED /*!50633 COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY `d1` */ /*!80023 INVISIBLE */,",
		"  `l` longtext /*!50633 COLUMN_FORMAT COMPRESSED */ /*F! USING LZ4 */,",
		"  `z` text NOT NULL /*!50633 COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY `d1` */ /*F! USING ZSTD */,",
		"  `m` text /*!50633 COLUMN_FORMAT COMPRESSED */ /*F! USING LZ4 */,",
		"  PRIMARY KEY (`id`)"}, "\n")
	shown := func(table string) string {
		t.Helper()
		text := strings.TrimPrefix(rows(t, c, "SHOW CREATE TABLE "+table)[0], table+"|")
		text, _, _ = strings.Cut(text, "\n) ENGINE")
		return strings.Replace(text, "TABLE `"+table+"`", "TABLE `t`", 1)
	}
	if got := shown("t"); got != definition {
		t.Errorf("got\n%s\nwant\n%s", got, definition)
	}
	exec(t, c, strings.Replace(definition, "`t`", "`again`", 1)+")")
	exec(t, c, "CREATE TABLE same LIKE t")
	for _, table := range []string{"again", "same"} {
		if got := shown(table); got != definition {
			t.Errorf("%s: got\n%s", table, got)
		}
	}
	want(t, c, []string{"b", "h", "z"}, "SELECT column_name FROM information_schema.compression_dictionary_tables WHERE table_schema = DATABASE() AND table_name = 't' AND dict_name = 'd1' ORDER BY column_name")
	want(t, c, []string{"text|", "varchar(200)|"}, "SELECT column_type, extra FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = 't' AND column_name IN ('a', 'b') ORDER BY column_name")
	exec(t, c, "CREATE TABLE picked AS SELECT a, b, CONCAT(b, '') c FROM t")
	if got := shown("picked"); strings.Contains(got, "COMPRESSED") {
		t.Errorf("CREATE TABLE ... AS SELECT keeps the compression:\n%s", got)
	}

	for _, typ := range []string{"INT", "CHAR(10)", "BINARY(10)", "DATE", "ENUM('a')", "SET('a')", "BIT(9)", "DECIMAL(10,2)", "VECTOR(3)"} {
		fails(t, c, 7002, "CREATE TABLE u (a "+typ+" COLUMN_FORMAT COMPRESSED)")
	}
	fails(t, c, 7002, "CREATE TABLE u (a INT, b TEXT AS (a) VIRTUAL COLUMN_FORMAT COMPRESSED)")
	const col = "a VARCHAR(10) COLUMN_FORMAT COMPRESSED"
	for _, key := range []string{" PRIMARY KEY", " UNIQUE", ", KEY (a)", ", KEY (a(3))", ", FULLTEXT KEY (a)", ", KEY k ((UPPER(a)), a)"} {
		fails(t, c, 7001, "CREATE TABLE u ("+col+key+")")
	}
	fails(t, c, 7004, "CREATE TABLE u ("+col+" WITH COMPRESSION_DICTIONARY nope)")
	fails(t, c, 4098, "CREATE TABLE u ("+col+" USING snappy)")
	exec(t, c, "CREATE TABLE u ("+col+", KEY ((LEFT(a, 3))))")
	exec(t, c, "INSERT INTO u VALUES ('hello'), ('world')")
	want(t, c, []string{"world"}, "SELECT a FROM u WHERE LEFT(a, 3) = 'wor'")
	fails(t, c, 7001, "ALTER TABLE t ADD INDEX (b)")
	fails(t, c, 7001, "ALTER TABLE t ADD FULLTEXT INDEX (a)")
	fails(t, c, 7001, "CREATE INDEX i ON t (a(10))")
	exec(t, c, "CREATE TABLE indexed (a VARCHAR(10), KEY (a))")
	fails(t, c, 7001, "ALTER TABLE indexed MODIFY a VARCHAR(10) COLUMN_FORMAT COMPRESSED")

	fails(t, c, 7007, "DROP COMPRESSION_DICTIONARY d1")
	fails(t, c, 7004, "DROP COMPRESSION_DICTIONARY nope")
	exec(t, c, "DROP COMPRESSION_DICTIONARY IF EXISTS nope")
	want(t, c, []string{"Note|7004|Compression dictionary 'nope' does not exist"}, "SHOW WARNINGS")
	exec(t, c, "DROP TABLE again, same")
	exec(t, c, "ALTER TABLE t MODIFY b VARCHAR(200), DROP h, MODIFY z TEXT COLUMN_FORMAT DEFAULT")
	exec(t, c, "CREATE TEMPORARY TABLE tt (a TEXT COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY d2 USING lz4)")
	exec(t, c, "INSERT INTO tt VALUES (REPEAT('onetwo', 1000))")
	want(t, c, []string{"6000"}, "SELECT LENGTH(a) FROM tt")
	for _, n := range []string{"d1", "d3", "d4", "d5", "d6"} {
		exec(t, c, "DROP COMPRESSION_DICTIONARY "+n)
	}
	exec(t, c, "DROP TEMPORARY TABLE tt")
	exec(t, c, "DROP COMPRESSION_DICTIONARY d2")

	// Accounts need to be allowed to make tables, and to drop them
	exec(t, c, "CREATE USER packer IDENTIFIED BY 'p'")
	defer exec(t, d, "DROP USER packer")
	u := as(t, "packer", "p", "")
	fails(t, u, 1227, "CREATE COMPRESSION_DICTIONARY d1 ('x')")
	exec(t, c, "GRANT CREATE ON packed.* TO packer")
	exec(t, u, "CREATE COMPRESSION_DICTIONARY d1 ('x')")
	fails(t, u, 1227, "DROP COMPRESSION_DICTIONARY d1")
	exec(t, c, "DROP COMPRESSION_DICTIONARY d1")

	fails(t, c, 1229, "SET innodb_compressed_columns_zip_level = 5")
	exec(t, c, "SET GLOBAL innodb_compressed_columns_zip_level = 10")
	want(t, c, []string{"Warning|1292|Truncated incorrect innodb_compressed_columns_zip_level value: '10'"}, "SHOW WARNINGS")
	want(t, c, []string{"9"}, "SELECT @@innodb_compressed_columns_zip_level")
	exec(t, c, "SET GLOBAL innodb_compressed_columns_zip_level = 6")
}

// texts returns values that compress well, badly and not at all, of all lengths.
func texts(r *rand.Rand, longest int) string {
	words := []string{"status", "active", "customer", "\"id\":", "München", "日本", "0001", " ", ",", "{}"}
	size := int(float64(longest) * r.Float64() * r.Float64() * r.Float64())
	var b strings.Builder
	for b.Len() < size {
		if r.IntN(8) == 0 {
			fmt.Fprintf(&b, "%x", r.Uint64())
		} else {
			b.WriteString(words[r.IntN(len(words))])
		}
	}
	return b.String()
}

// packed is how much the two servers have compressed: bytes from and to, and values
// that were decompressed.
type packed struct{ from, to, unpacked float64 }

func packing(t *testing.T) (p packed) {
	t.Helper()
	for _, url := range metricsAt {
		for _, line := range strings.Split(page(t, url), "\n") {
			name, text, _ := strings.Cut(line, " ")
			v, _ := strconv.ParseFloat(text, 64)
			switch name {
			case "fundb_column_compression_input_bytes_total":
				p.from += v
			case "fundb_column_compression_output_bytes_total":
				p.to += v
			case "fundb_column_decompressions_total":
				p.unpacked += v
			}
		}
	}
	return p
}

// compressions is the number of values that a server has compressed.
func compressions(t *testing.T, c querier) string {
	t.Helper()
	return rows(t, c, "SHOW GLOBAL STATUS LIKE 'Fundb_column_compressions'")[0]
}

// TestCompressedValues does the same with a table that has compressed columns and one that
// has not, through two servers, and compares.
func TestCompressedValues(t *testing.T) {
	servers := both(t)
	c := servers[0]
	name := dictionary(t, c, "d", `{"id":"customer","status":"active"}`)
	const plain = "id INT PRIMARY KEY, n INT, a TEXT, b VARCHAR(5000), c LONGTEXT, d LONGBLOB, e MEDIUMTEXT, f MEDIUMTEXT, KEY (n)"
	packed := plain
	for column, how := range map[string]string{"a TEXT": "", "b VARCHAR(5000)": " WITH COMPRESSION_DICTIONARY " + name, "c LONGTEXT": " USING LZ4",
		"d LONGBLOB": " USING ZSTD", "e MEDIUMTEXT": " WITH COMPRESSION_DICTIONARY " + name + " USING LZ4", "f MEDIUMTEXT": " WITH COMPRESSION_DICTIONARY " + name + " USING ZSTD"} {
		packed = strings.Replace(packed, column, column+" COLUMN_FORMAT COMPRESSED"+how, 1)
	}
	exec(t, c, "CREATE TABLE plain ("+plain+")")
	exec(t, c, "CREATE TABLE packed ("+packed+")")
	before := packing(t)
	r := rand.New(rand.NewPCG(11, 12))
	value := func(longest int) any {
		if r.IntN(10) == 0 {
			return nil
		}
		return texts(r, longest)
	}
	const all = "SELECT id, n, MD5(a), MD5(b), MD5(c), MD5(d), MD5(e), MD5(f), LENGTH(c), LENGTH(d) FROM %s ORDER BY id"
	compare := func(what string) {
		t.Helper()
		for i, s := range servers {
			for _, q := range []string{all, "SELECT n, COUNT(a), COUNT(DISTINCT b), MAX(c), MIN(e) FROM %s GROUP BY n ORDER BY n",
				"SELECT id, a FROM %s WHERE f LIKE '%%customer%%' AND n < 5 ORDER BY f, id", "SELECT x.id, y.id FROM %s x JOIN plain y ON x.e = y.e ORDER BY x.id, y.id",
				"SELECT id FROM %s WHERE n = 3 ORDER BY id"} {
				a, b := rows(t, s, fmt.Sprintf(q, "plain")), rows(t, s, fmt.Sprintf(q, "packed"))
				if len(a) == 0 || strings.Join(a, "\n") != strings.Join(b, "\n") {
					t.Fatalf("%s, server %d, %s: %d and %d rows differ", what, i, q, len(a), len(b))
				}
			}
		}
	}
	change := func(q string, args ...any) {
		t.Helper()
		s := servers[r.IntN(2)]
		for _, table := range []string{"plain", "packed"} {
			exec(t, s, fmt.Sprintf(q, table), args...)
		}
	}
	for id := range 200 {
		// The last ones need several keys for a row
		change("INSERT INTO %s VALUES (?, ?, ?, ?, ?, ?, ?, ?)", id, r.IntN(10), value(3000), value(1500), value(40000), value(300000), value(300), value(120000))
	}
	compare("inserted")
	for range 100 {
		id := r.IntN(200)
		switch r.IntN(5) {
		case 0:
			change("UPDATE %s SET a = ?, n = n + 1 WHERE id = ?", value(3000), id)
		case 1:
			change("UPDATE %s SET b = LEFT(CONCAT(b, ?), 900), d = NULL WHERE id = ?", texts(r, 100), id)
		case 2:
			change("REPLACE INTO %s (id, n, c, f) VALUES (?, 3, ?, ?)", id, value(200000), value(500))
		case 3:
			change("DELETE FROM %s WHERE id = ?", id)
		case 4:
			change("UPDATE %s SET n = 3 WHERE id = ?", id) // and nothing else
		}
	}
	compare("changed")
	if n := packing(t); n.to-before.to >= (n.from-before.from)*2/3 || n.unpacked == before.unpacked {
		t.Errorf("before %+v, after %+v", before, n)
	}

	// Each change of how a column is compressed
	for i, to := range []string{"", " COLUMN_FORMAT COMPRESSED", " COLUMN_FORMAT COMPRESSED USING LZ4", " COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + name + " USING ZSTD",
		" COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + name + " USING LZ4", " COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + name, " COLUMN_FORMAT DEFAULT"} {
		exec(t, servers[i%2], "ALTER TABLE packed MODIFY a TEXT"+to+", MODIFY c LONGTEXT"+to)
		compare("changed to" + to)
	}
	exec(t, c, "ALTER TABLE packed MODIFY b VARCHAR(5000), MODIFY e MEDIUMTEXT, MODIFY f MEDIUMTEXT")
	exec(t, servers[1], "DROP COMPRESSION_DICTIONARY "+name)
	compare("without a dictionary")
	exec(t, c, "DROP TABLE plain, packed")
}

// TestCompressOnline compresses a table while clients write to it.
func TestCompressOnline(t *testing.T) {
	servers := both(t)
	name := dictionary(t, servers[0], "d", strings.Repeat("x", 100))
	exec(t, servers[0], "CREATE TABLE b (id INT PRIMARY KEY, u INT NOT NULL, n INT, pad VARCHAR(1000))")
	const count = 12000
	fillBig(t, servers[0], "b", count)
	var wg sync.WaitGroup
	var written atomic.Int64
	stop := make(chan struct{})
	for w := range 4 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 5))
			for {
				select {
				case <-stop:
					return
				default:
				}
				id := r.IntN(count)
				res, err := servers[w%2].Exec("UPDATE b SET n = n + 1, pad = CONCAT(id, REPEAT('y', 500), n) WHERE id = ?", id)
				if err != nil {
					if !hasCode(err, 1213) && !hasCode(err, 1205) {
						t.Error(err)
						return
					}
					continue
				}
				k, _ := res.RowsAffected()
				written.Add(k)
			}
		})
	}
	for i, how := range []string{" COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + name + " USING ZSTD", " COLUMN_FORMAT COMPRESSED USING LZ4", ""} {
		done := make(chan error, 1)
		before := compressions(t, servers[0])
		go func() {
			_, err := servers[i%2].Exec("ALTER TABLE b MODIFY pad VARCHAR(1000)" + how)
			done <- err
		}()
		if i == 0 {
			for compressions(t, servers[0]) == before && len(done) == 0 { // until it has begun
				time.Sleep(time.Millisecond)
			}
			fails(t, servers[1], 7007, "DROP COMPRESSION_DICTIONARY "+name)
		}
		if err := <-done; err != nil {
			t.Error(err)
		}
	}
	close(stop)
	wg.Wait()
	want(t, servers[1], []string{fmt.Sprint(count, "|", int64(count/100*4950)+written.Load())}, "SELECT COUNT(*), SUM(n) FROM b")
	want(t, servers[0], []string{"0"}, "SELECT COUNT(*) FROM b WHERE pad <> REPEAT('x', 600) AND pad <> CONCAT(id, REPEAT('y', 500), n) AND pad <> CONCAT(id, REPEAT('y', 500), n - 1)")
	if written.Load() == 0 {
		t.Error("nothing written meanwhile")
	}
}

// TestCompressedBranch reads what was compressed with a dictionary that the original has no longer.
func TestCompressedBranch(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE COMPRESSION_DICTIONARY words ('one two three four five six')")
	exec(t, op, "CREATE TABLE d.t (id INT PRIMARY KEY, a TEXT COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY words USING ZSTD, b TEXT COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY words USING LZ4)")
	exec(t, op, "INSERT INTO d.t VALUES (1, REPEAT('one two three four five six ', 5), REPEAT('one two three four five six ', 6))")
	exec(t, op, "CREATE SNAPSHOT s")
	exec(t, op, "DROP TABLE d.t")
	exec(t, op, "DROP COMPRESSION_DICTIONARY words")
	exec(t, op, "CREATE COMPRESSION_DICTIONARY words ('something else')")
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s PORT %d ADMIN 'ann' IDENTIFIED BY 'one'", port))
	dev := tenant(t, "127.0.0.1", port, "ann:one", "d")
	want(t, dev, []string{"140|168|one two"}, "SELECT LENGTH(a), LENGTH(b), LEFT(a, 7) FROM t")
	exec(t, dev, "INSERT INTO t SELECT 2, a, b FROM t")
	want(t, dev, []string{"1|words|one two three four five six"}, "SELECT * FROM information_schema.compression_dictionary WHERE dict_name = 'words' AND dict_version = 1")
	want(t, op, []string{"something else"}, "SELECT dict_data FROM information_schema.compression_dictionary")
	fails(t, dev, 7007, "DROP COMPRESSION_DICTIONARY words")
	checkAll(t, branchDB(t, system, "dev"), "d")
	promote(t, op, "dev")
	want(t, dev, []string{"1|140|168|one two", "2|140|168|one two"}, "SELECT id, LENGTH(a), LENGTH(b), LEFT(a, 7) FROM t")
	exec(t, dev, "UPDATE t SET a = CONCAT(a, 'x')")
	fails(t, dev, 7007, "DROP COMPRESSION_DICTIONARY words")
	checkAll(t, branchDB(t, system, "dev"), "d")
}

// TestCompressedInMariaDB is what its mode has.
func TestCompressedInMariaDB(t *testing.T) {
	addr, d := inMode(t, store.MariaDB)
	c := openAt(t, addr, d, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a TEXT COMPRESSED, b VARCHAR(100) COMPRESSED CHARACTER SET utf8mb4 NOT NULL DEFAULT 'x', c TEXT COMPRESSED=zlib, z BLOB COMPRESSED=zstd)")
	text := rows(t, c, "SHOW CREATE TABLE t")[0]
	for _, line := range []string{"`a` text /*M!100301 COMPRESSED*/ DEFAULT NULL,", "`b` varchar(100) /*M!100301 COMPRESSED*/ NOT NULL DEFAULT 'x',", "`c` text /*M!100301 COMPRESSED*/ DEFAULT NULL,", "`z` blob /*M!100301 COMPRESSED*/ /*F! USING ZSTD */ DEFAULT NULL,"} {
		if !strings.Contains(text, line) {
			t.Errorf("no %s in %s", line, text)
		}
	}
	exec(t, c, "INSERT INTO t VALUES (1, REPEAT('a', 1000), 'b', REPEAT('c', 1000), REPEAT('z', 1000))")
	want(t, c, []string{"1000|b|1000|1000"}, "SELECT LENGTH(a), b, LENGTH(c), LENGTH(z) FROM t")
	want(t, c, []string{"text /*M!100301 COMPRESSED*/"}, "SELECT column_type FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = 't' AND column_name = 'a'")
	fails(t, c, 4097, "ALTER TABLE t ADD KEY (b)")
	fails(t, c, 4098, "CREATE TABLE u (a TEXT COMPRESSED=lzma)")
	exec(t, c, "CREATE TABLE u AS SELECT a FROM t")
	if text := rows(t, c, "SHOW CREATE TABLE u")[0]; !strings.Contains(text, "COMPRESSED") {
		t.Error(text)
	}
	s := session(t, c)
	exec(t, s, "SET column_compression_threshold = 2000")
	before := compressions(t, s)
	count, _ := strconv.Atoi(strings.TrimPrefix(before, "Fundb_column_compressions|"))
	exec(t, s, "INSERT INTO u VALUES (REPEAT('a', 1999))")
	if n := compressions(t, s); n != before {
		t.Error("compressed below the threshold")
	}
	exec(t, s, "INSERT INTO u VALUES (REPEAT('a', 2000))")
	if n := compressions(t, s); n != fmt.Sprintf("Fundb_column_compressions|%d", count+1) {
		t.Error("not compressed at the threshold")
	}
}

// TestCompressedReplica follows a Percona Server with compressed columns.
func TestCompressedReplica(t *testing.T) {
	dsn := os.Getenv("PERCONA_DSN")
	if dsn == "" {
		t.Skip("PERCONA_DSN is not set")
	}
	t.Setenv("MYSQL_DSN", dsn)
	schema := scratch("fundb_packed")
	d := mysqlForTest(t, schema)
	d.SetMaxOpenConns(1)
	name := schema + "_d"
	cl := newCluster(t, 1)
	fun := cl.conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	replicateFrom(t, d, fun, schema, false)
	exec(t, d, "USE "+schema)
	exec(t, d, "CREATE COMPRESSION_DICTIONARY "+name+" ('active customer')")
	defer d.ExecContext(context.Background(), "DROP COMPRESSION_DICTIONARY "+name)
	for _, q := range []string{
		"CREATE TABLE t (id INT PRIMARY KEY, a TEXT COLUMN_FORMAT COMPRESSED, b VARCHAR(500) COLUMN_FORMAT COMPRESSED WITH COMPRESSION_DICTIONARY " + name + ", c JSON COLUMN_FORMAT COMPRESSED)",
		"INSERT INTO t VALUES (1, REPEAT('a', 60000), REPEAT('active customer ', 20), JSON_OBJECT('a', REPEAT('b', 1000))), (2, 'x', '', NULL)",
		"UPDATE t SET b = CONCAT(b, 'more') WHERE id = 1", "ALTER TABLE t MODIFY a TEXT", "ALTER TABLE t ADD d BLOB COLUMN_FORMAT COMPRESSED", "UPDATE t SET d = a",
	} {
		exec(t, d, q)
	}
	caughtUp(t, d, fun, schema)
	sameTables(t, fun, d, schema)
	text := rows(t, fun, "SHOW CREATE TABLE "+schema+".t")[0]
	if text != rows(t, d, "SHOW CREATE TABLE "+schema+".t")[0] && strings.Count(text, "COMPRESSED") != 3 {
		t.Error(text)
	}
	exec(t, d, "DROP TABLE t")
	exec(t, d, "DROP COMPRESSION_DICTIONARY "+name)
	caughtUp(t, d, fun, schema)
	want(t, fun, []string{"0"}, "SELECT COUNT(*) FROM information_schema.compression_dictionary")
}

// TestReplicaOfMariaDB follows a MariaDB server, also what it has in compressed columns.
func TestReplicaOfMariaDB(t *testing.T) {
	schema := scratch("fundb_repl_maria")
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
	exec(t, d, "CREATE OR REPLACE USER "+schema+" IDENTIFIED BY 'repl-secret'")
	defer d.ExecContext(context.Background(), "DROP USER "+schema)
	exec(t, d, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO "+schema)
	cl := newCluster(t, 1)
	fun := cl.conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	exec(t, fun, "SET GLOBAL gtid_slave_pos = '"+value(t, d, "SELECT @@gtid_binlog_pos")+"'")
	exec(t, fun, fmt.Sprintf("CHANGE MASTER TO MASTER_HOST='%s', MASTER_PORT=%s, MASTER_USER='%s', MASTER_PASSWORD='repl-secret', MASTER_CONNECT_RETRY=1, MASTER_USE_GTID=slave_pos", host, port, schema))
	exec(t, fun, "CHANGE REPLICATION FILTER REPLICATE_DO_DB=("+schema+")")
	exec(t, fun, "START SLAVE")
	exec(t, d, "USE "+schema)
	for _, q := range []string{
		"CREATE TABLE plain (id INT PRIMARY KEY, a TEXT, b DATETIME(3), c DECIMAL(10,3))",
		"INSERT INTO plain VALUES (1, 'x', '2026-12-31 11:22:33.456', 1.5), (2, NULL, NULL, NULL)",
		"CREATE TABLE t (id INT PRIMARY KEY, a TEXT COMPRESSED, n INT, b VARCHAR(100) COMPRESSED, c VARCHAR(500) COMPRESSED, d LONGBLOB COMPRESSED, e VARBINARY(300) COMPRESSED, z VARCHAR(20))",
		"INSERT INTO t VALUES (1, REPEAT('a', 300), 1, 'short', '', REPEAT('z', 70000), X'00FF', 'z1'), (2, 'é', 2, NULL, REPEAT('Größe ', 80), 'x', REPEAT(X'FF', 300), 'z2')",
		"SET column_compression_zlib_wrap = 1", "INSERT INTO t SELECT id + 10, a, n, b, c, d, e, z FROM t", "SET column_compression_zlib_level = 1",
		"UPDATE t SET a = CONCAT(a, a), n = 7 WHERE id = 1", "SET binlog_row_image = MINIMAL", "UPDATE t SET c = REPEAT('q', 500) WHERE id = 2", "UPDATE t SET n = 8 WHERE id = 11",
		"DELETE FROM t WHERE id = 12", "SET binlog_row_image = FULL", "INSERT INTO plain SELECT id + 5, a, NULL, n FROM t",
	} {
		exec(t, d, q)
	}
	caughtUp(t, d, fun, schema)
	cl.upToDateSays(t)
	for _, q := range []string{"SELECT * FROM t ORDER BY id", "SELECT * FROM plain ORDER BY id"} {
		want(t, fun, rows(t, d, strings.Replace(q, "FROM ", "FROM "+schema+".", 1)), strings.Replace(q, "FROM ", "FROM "+schema+".", 1))
	}
	if text := rows(t, fun, "SHOW CREATE TABLE "+schema+".t")[0]; strings.Count(text, "COLUMN_FORMAT COMPRESSED") != 5 {
		t.Error(text)
	}
}

// TestMemoryOfCompressed reads values that are a thousand times as large as what is stored.
func TestMemoryOfCompressed(t *testing.T) {
	const limit = 500 // MB
	p := startFunDB(t, "-memory", fmt.Sprint(limit<<20))
	c := session(t, p.DB)
	exec(t, c, "CREATE DATABASE m")
	exec(t, c, "USE m")
	exec(t, c, "SET cte_max_recursion_depth = 10000")
	for _, method := range []string{"ZLIB", "LZ4", "ZSTD"} {
		if method == "ZSTD" { // the same with more time
			exec(t, c, "SET GLOBAL fundb_long_transactions = ON")
			time.Sleep(12 * time.Second) // until there is enough history
		}
		table := "t" + method
		exec(t, c, "CREATE TABLE "+table+" (id INT PRIMARY KEY, n INT, a LONGTEXT COLUMN_FORMAT COMPRESSED USING "+method+", KEY (n))")
		exec(t, c, "INSERT INTO "+table+" VALUES (0, 0, REPEAT('abc', 350000))")
		for n := 1; n < 1024; n *= 2 {
			exec(t, c, fmt.Sprintf("INSERT INTO %s SELECT id + %d, 0, a FROM %s", table, n, table))
		}
		want(t, c, []string{"1024|1075200000"}, "SELECT COUNT(*), SUM(LENGTH(a)) FROM "+table)
		want(t, c, []string{"1024"}, "SELECT COUNT(*) FROM "+table+" FORCE INDEX (n) WHERE n = 0 AND a LIKE 'abc%'")
		inTime(t, func() error {
			n := 0
			r, err := c.QueryContext(t.Context(), "SELECT a FROM "+table)
			if err != nil {
				return err
			}
			defer r.Close()
			for r.Next() {
				var a sql.RawBytes
				if err := r.Scan(&a); err != nil || len(a) != 1050000 {
					t.Fatal(len(a), err)
				}
				n++
			}
			if r.Err() == nil && n != 1024 {
				t.Fatal(n)
			}
			return r.Err()
		})
		inTime(t, func() error {
			_, err := c.ExecContext(t.Context(), "UPDATE "+table+" SET a = CONCAT(a, 'x'), n = 1 WHERE id >= 512")
			return err
		})
		inTime(t, func() error {
			c.ExecContext(t.Context(), "ROLLBACK")
			exec(t, c, "BEGIN")
			if _, err := c.ExecContext(t.Context(), "UPDATE "+table+" SET a = CONCAT(a, 'y') WHERE n = 1"); err != nil {
				return err
			}
			got, err := query2(c, "SELECT CONCAT(COUNT(*), '|', MAX(LENGTH(a))) FROM "+table+" WHERE a LIKE '%xy'")
			if err != nil {
				return err
			}
			if !slices.Equal(got, []string{"512|1050002"}) {
				t.Fatal(got)
			}
			_, err = c.ExecContext(t.Context(), "COMMIT")
			return err
		})
		affected(t, c, 924, "DELETE FROM "+table+" WHERE id >= 100")
		exec(t, c, "ALTER TABLE "+table+" MODIFY a LONGTEXT")
		want(t, c, []string{"100|105000000"}, "SELECT COUNT(*), SUM(LENGTH(a)) FROM "+table)
		t.Log(method, "peak", p.peak(t), "MB")
	}
	if n := p.peak(t); n > limit*3/2 {
		t.Errorf("peak %d MB", n)
	}
}

// inTime repeats what a busy machine does not do within the 5 seconds of a transaction.
func inTime(t *testing.T, do func() error) {
	t.Helper()
	for try := 1; ; try++ {
		err := do()
		if err == nil {
			return
		}
		if !hasCode(err, 1213) || try == 10 {
			t.Fatal(err)
		}
	}
}

// TestCompressedLarge has compressed values in transactions of any size, and reads them
// while they are moved.
func TestCompressedLarge(t *testing.T) {
	d, one, two := largeServers(t)
	exec(t, one, "CREATE TABLE p (id INT PRIMARY KEY, k INT NOT NULL, a TEXT COLUMN_FORMAT COMPRESSED USING LZ4, b VARCHAR(4000) COLUMN_FORMAT COMPRESSED USING ZSTD, KEY (k))")
	s := session(t, one)
	exec(t, s, "SET cte_max_recursion_depth = 1000000")
	const count = 40000
	exec(t, s, fmt.Sprintf("INSERT INTO p WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i, i %% 10, REPEAT(SHA2(i, 512), 3), REPEAT(CONCAT(SHA2(i, 256), 'x'), 4) FROM n", count-1))
	check := func(where, a string) {
		t.Helper()
		want(t, two, []string{fmt.Sprint(count)}, "SELECT COUNT(*) FROM p WHERE a = "+a+" AND b = REPEAT(CONCAT(SHA2(id, 256), 'x'), 4)"+where)
	}
	check("", "REPEAT(SHA2(id, 512), 3)")
	reader := session(t, two)
	exec(t, reader, "START TRANSACTION WITH CONSISTENT SNAPSHOT")
	affected(t, s, count, "UPDATE p SET a = CONCAT(a, SHA2(a, 512)), k = k + 1")
	check(" AND k = id % 10 + 1", "CONCAT(REPEAT(SHA2(id, 512), 3), SHA2(REPEAT(SHA2(id, 512), 3), 512))")
	want(t, reader, []string{fmt.Sprint(count)}, "SELECT COUNT(*) FROM p WHERE a = REPEAT(SHA2(id, 512), 3) AND k = id % 10")
	exec(t, reader, "COMMIT")
	settled(t, d, one)
	check(" AND k = id % 10 + 1", "CONCAT(REPEAT(SHA2(id, 512), 3), SHA2(REPEAT(SHA2(id, 512), 3), 512))")
}
