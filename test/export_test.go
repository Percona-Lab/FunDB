package test

import (
	"compress/gzip"
	"context"
	"database/sql"
	"encoding/pem"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/klauspost/compress/zstd"

	"github.com/Percona-Lab/FunDB/internal/export/fakestorage"
)

// exported returns the content of a file that INTO OUTFILE has written.
func exported(t *testing.T, name string) string {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(loadDirectory, name))
	if err != nil {
		t.Error(err)
	}
	return string(b)
}

// exportTable makes a table with n rows and returns its text without separators other
// than the usual.
func exportTable(t *testing.T, c querier, n int) string {
	t.Helper()
	exec(t, c, "CREATE TABLE big (id INT PRIMARY KEY, name VARCHAR(100), n INT, KEY (n))")
	loadFile(t, "big.in", manyLines(1, n))
	exec(t, c, "LOAD DATA INFILE 'big.in' INTO TABLE big COMMIT EVERY AUTO")
	return manyLines(1, n)
}

func TestExportFiles(t *testing.T) {
	loadFile(t, "x", "")
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		dir := strings.ReplaceAll(t.Name(), "/", "-") + "-"
		os.WriteFile(filepath.Join(loadDirectory, dir+"exists"), []byte("x"), 0o644)
		out := func(name string) string { return "INTO OUTFILE '" + dir + name + "' " }
		content := func(name, want string) {
			t.Helper()
			if got := exported(t, dir+name); got != want {
				t.Errorf("%s: %q, want %q", name, got, want)
			}
		}
		c.SetMaxOpenConns(1)
		exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(50), b BLOB, d DATETIME, n DECIMAL(5,2))")
		exec(t, c, `INSERT INTO t VALUES (1,'a\tb\\\n"c"',x'00ff5c',NOW(),1.5),(2,NULL,'',NULL,NULL),(3,'','ü',NULL,-2)`)
		affected(t, c, 3, "SELECT * FROM t "+out("all"))
		affected(t, c, 1, "SELECT id, v "+out("one")+"FROM t WHERE id = ?", 2)
		content("one", "2\t\\N\n")
		affected(t, c, 2, "SELECT id FROM t UNION SELECT 7 ORDER BY 1 DESC LIMIT 2 "+out("union"))
		content("union", "7\n3\n")
		affected(t, c, 1, "SELECT b, v FROM t WHERE id = 1 INTO DUMPFILE '"+dir+"dump'")
		content("dump", "\x00\xff\\a\tb\\\n\"c\"")

		// What was written can be read again.
		exec(t, c, "CREATE TABLE u LIKE t")
		for i, format := range []string{"", `FIELDS TERMINATED BY ',' ENCLOSED BY '"'`, `FIELDS TERMINATED BY '||' OPTIONALLY ENCLOSED BY '''' ESCAPED BY '#' LINES STARTING BY '>' TERMINATED BY 'xy'`} {
			name := fmt.Sprint("again", i)
			exec(t, c, "SELECT * FROM t "+out(name)+format)
			exec(t, c, "DELETE FROM u")
			affected(t, c, 3, "LOAD DATA INFILE '"+dir+name+"' INTO TABLE u CHARACTER SET binary "+format)
			want(t, c, []string{"3"}, "SELECT COUNT(*) FROM t JOIN u USING (id) WHERE t.v <=> u.v AND t.b <=> u.b AND t.d <=> u.d AND t.n <=> u.n")
		}

		// Exports are reads of the transaction.
		exec(t, c, "BEGIN")
		exec(t, c, "INSERT INTO t (id) VALUES (4)")
		exec(t, c, "SELECT id FROM t WHERE id > 2 "+out("trx"))
		exec(t, c, "ROLLBACK")
		content("trx", "3\n4\n")

		exec(t, c, "CREATE PROCEDURE p(x INT) SELECT id, x FROM t WHERE id > x "+out("proc"))
		exec(t, c, "CALL p(2)")
		content("proc", "3\t2\n")
		fails(t, c, 1086, "CALL p(2)")

		for _, e := range []struct {
			code  uint16
			query string
		}{
			{1086, "SELECT 1 " + out("exists")},
			{1290, "SELECT 1 INTO OUTFILE '/etc/x'"},
			{1290, "SELECT 1 INTO OUTFILE '../x'"},
			{1, "SELECT 1 " + out("no/x")},
			{1172, "SELECT id FROM t INTO DUMPFILE '" + dir + "bad'"},
			{1242, "SELECT (SELECT id FROM t AS i WHERE i.id >= t.id) FROM t ORDER BY id DESC " + out("bad")},
			{1146, "SELECT * FROM nothing " + out("bad")},
			{1083, "SELECT 1 " + out("bad") + "FIELDS ENCLOSED BY 'ab'"},
			{1115, "SELECT 1 " + out("bad") + "CHARACTER SET nothing"},
			{3954, "SELECT (SELECT 1 " + out("bad") + ")"},
			{3954, "SELECT 1 " + out("bad") + "UNION SELECT 2"},
			{3953, "SELECT 1 " + out("bad") + out("bad")},
			{1350, "CREATE VIEW v AS SELECT 1 " + out("bad")},
			{1064, "INSERT INTO t (id) SELECT 9 " + out("bad")},
			{1064, "SELECT 1 " + out("bad") + "FIELDS"},
			{1064, "SELECT 1 " + out("bad") + "FORMAT XML"},
			{1064, "SELECT 1 " + out("bad") + "FORMAT CSV FORMAT CSV"},
			{1064, "SELECT 1 " + out("bad") + "MANIFEST ON"},
			{1210, "SELECT 1 " + out("bad") + "COMPRESSION GZIP LEVEL 10"},
			{1210, "SELECT 1 " + out("bad") + "COMPRESSION SNAPPY"},
			{1210, "SELECT 1 " + out("bad") + "FORMAT PARQUET HEADER"},
			{1210, "SELECT 1 " + out("bad") + "FORMAT DUCKDB COMPRESSION ZSTD"},
			{1210, "SELECT 1 " + out("bad") + "MAX_FILE_SIZE 0"},
		} {
			fails(t, c, e.code, e.query)
			if _, err := os.Stat(filepath.Join(loadDirectory, dir+"bad")); err == nil {
				t.Errorf("%s: there is a file", e.query)
				os.Remove(filepath.Join(loadDirectory, dir+"bad"))
			}
		}
		content("exists", "x")
		rows(t, c, "EXPLAIN SELECT * FROM t "+out("bad"))
		if _, err := os.Stat(filepath.Join(loadDirectory, dir+"bad")); err == nil {
			t.Error("EXPLAIN writes a file")
		}
	})
}

func TestExportFormats(t *testing.T) {
	c := open(t, true)
	text := exportTable(t, c, 60_000)
	unzip := func(r io.Reader) (io.Reader, error) { return gzip.NewReader(r) }
	unzstd := func(r io.Reader) (io.Reader, error) { return zstd.NewReader(r) }
	csv := "id,name,n\n" + strings.ReplaceAll(text, "\t", ",")
	for i, e := range []struct {
		options, want string
		open          func(io.Reader) (io.Reader, error)
	}{
		{"", text, nil},
		{"COMPRESSION GZIP", text, unzip},
		{"COMPRESSION = ZSTD LEVEL 5", text, unzstd},
		{"FORMAT CSV HEADER COMPRESSION GZIP LEVEL 1", csv, unzip},
		{"FORMAT CSV HEADER FIELDS TERMINATED BY ';'", strings.ReplaceAll(csv, ",", ";"), nil},
		{"FORMAT TEXT HEADER FIELDS TERMINATED BY ','", csv, nil},
	} {
		name := fmt.Sprint("f", i)
		affected(t, c, 60_000, "SELECT * FROM big INTO OUTFILE '"+name+"' "+e.options)
		var r io.Reader = strings.NewReader(exported(t, name))
		if e.open != nil {
			var err error
			if r, err = e.open(r); err != nil {
				t.Fatal(err)
			}
		}
		if got, err := io.ReadAll(r); err != nil || string(got) != e.want {
			t.Errorf("%s: %d bytes that differ, %v", e.options, len(got), err)
		}
	}
	exec(t, c, "SELECT * FROM big INTO OUTFILE 'parts.txt' MAX_FILE_SIZE 200K")
	all := ""
	for n := range 6 {
		part := exported(t, fmt.Sprintf("parts.part_%05d.txt", n))
		if len(part) < 1000 || len(part) > 201<<10 || !strings.HasSuffix(part, "\n") {
			t.Error(n, len(part))
		}
		all += part
	}
	if len(all) != len(text) && !strings.HasPrefix(text, all) {
		t.Error("the parts are not the table")
	}
	exec(t, c, "SELECT * FROM big INTO OUTFILE 'big.parquet' FORMAT PARQUET")
	if got := exported(t, "big.parquet"); !strings.HasPrefix(got, "PAR1") || !strings.HasSuffix(got, "PAR1") {
		t.Error("no Parquet")
	}
	if os.Getenv("DUCKDB_LIBRARY") != "" {
		exec(t, c, "SELECT * FROM big INTO OUTFILE 'big.duckdb' FORMAT DUCKDB")
		if got := exported(t, "big.duckdb"); len(got) < 100_000 || got[8:12] != "DUCK" {
			t.Error("no DuckDB database")
		}
	} else if _, err := c.Exec("SELECT * FROM big INTO OUTFILE 'big.duckdb' FORMAT DUCKDB"); err != nil && !strings.Contains(err.Error(), "-duckdb-library") {
		t.Error(err)
	}
}

func TestExportGeometry(t *testing.T) {
	c := open(t, true)
	loadFile(t, "x", "") // makes the directory
	exec(t, c, "CREATE TABLE places (id INT PRIMARY KEY, g GEOMETRY SRID 4326, h GEOMETRY)")
	exec(t, c, "INSERT INTO places VALUES (1,ST_GeomFromText('POINT(52 13)',4326),POINT(1,2)),(2,NULL,ST_GeomFromText('POINT(3 4)',3857)),(3,ST_GeomFromText('LINESTRING(1 2,3 4)',4326),NULL)")
	wkb := rows(t, c, "SELECT ST_AsWKB(g,'axis-order=long-lat') FROM places WHERE id=3")[0]
	for _, x := range []struct{ name, options string }{{"p.parquet", "FORMAT PARQUET COMPRESSION NONE"}, {"p.duckdb", "FORMAT DUCKDB"}} {
		if strings.HasSuffix(x.name, "duckdb") && os.Getenv("DUCKDB_LIBRARY") == "" {
			continue
		}
		exec(t, c, "SELECT * FROM places INTO OUTFILE '"+x.name+"' "+x.options)
		got := exported(t, x.name)
		if at := strings.Index(got, wkb); at < 0 || strings.HasPrefix(got[max(at-4, 0):], "\xe6\x10\x00\x00") {
			t.Errorf("%s: no WKB without the SRID", x.name)
		}
		if geo := `{"columns":{"g":{"encoding":"WKB","geometry_types":[],"srid":4326},"h":{"crs":null,"encoding":"WKB","geometry_types":[]}},"primary_column":"g","version":"1.1.0"}`; strings.HasSuffix(x.name, "parquet") && !strings.Contains(got, geo) {
			t.Errorf("%s: not the metadata of GeoParquet", x.name)
		}
	}
	// The text is what LOAD DATA reads.
	exec(t, c, "SELECT * FROM places INTO OUTFILE 'p.txt' CHARACTER SET binary")
	exec(t, c, "CREATE TABLE again LIKE places")
	exec(t, c, "LOAD DATA INFILE 'p.txt' INTO TABLE again CHARACTER SET binary")
	want(t, c, []string{"3"}, "SELECT COUNT(*) FROM places a JOIN again b ON a.id = b.id AND a.g <=> b.g AND a.h <=> b.h")
	exec(t, c, "SELECT id, ST_AsText(g), ST_SRID(h), ST_AsText(h) FROM places INTO OUTFILE 'wkt.txt'")
	exec(t, c, "TRUNCATE TABLE again")
	exec(t, c, "LOAD DATA INFILE 'wkt.txt' INTO TABLE again (id, @g, @s, @h) SET g=ST_GeomFromText(@g,4326), h=ST_GeomFromText(@h,@s)")
	want(t, c, []string{"3"}, "SELECT COUNT(*) FROM places a JOIN again b ON a.id = b.id AND a.g <=> b.g AND a.h <=> b.h")
}

// storageServer has a statement make the server s3 for the storage, in the bucket b.
func storageServer(t *testing.T, c querier, s *fakestorage.Storage, name string) {
	t.Helper()
	exec(t, c, fmt.Sprintf("CREATE OR REPLACE SERVER %s FOREIGN DATA WRAPPER s3 OPTIONS (HOST '%s', DATABASE 'b/%s', USER '%s', PASSWORD '%s', REGION '%s')", name, s.URL, name, fakestorage.Key, fakestorage.Secret, fakestorage.Region))
	t.Cleanup(func() { exec(t, c, "DROP SERVER IF EXISTS "+name) })
}

func TestExportStorage(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	text := exportTable(t, c, 100_000)
	s := fakestorage.New(t)
	storageServer(t, c, s, "lake")
	object := func(name, want string) {
		t.Helper()
		if got := string(s.Object("b/lake/" + name)); got != want {
			t.Errorf("%s: %d bytes: %.100q", name, len(got), got)
		}
	}
	affected(t, c, 100_000, "SELECT * FROM big INTO OUTFILE S3 's3://lake/dir/big file.txt'")
	object("dir/big file.txt", text)
	fails(t, c, 1086, "SELECT 1 INTO OUTFILE S3 's3://lake/dir/big file.txt'")
	exec(t, c, "SELECT 1 INTO OUTFILE S3 's3-eu-test-1://LAKE/dir/big file.txt' OVERWRITE ON ENCRYPTION SSE_KMS 'key'")
	object("dir/big file.txt", "1\n")
	if h := s.Header("b/lake/dir/big file.txt"); h.Get("X-Amz-Server-Side-Encryption-Aws-Kms-Key-Id") != "key" {
		t.Error(h)
	}
	exec(t, c, "SELECT * FROM big WHERE id <= 30000 INTO OUTFILE S3 's3://lake/p.csv' FORMAT CSV MAX_FILE_SIZE 500K MANIFEST ON")
	object("p.csv.manifest", `{"entries":[{"url":"s3://lake/p.part_00000.csv"},{"url":"s3://lake/p.part_00001.csv"}]}`)
	object("p.part_00001.csv", strings.ReplaceAll(manyLines(1, 30000), "\t", ",")[len(s.Object("b/lake/p.part_00000.csv")):])
	exec(t, c, "SELECT * FROM big INTO OUTFILE S3 's3://lake/big.parquet' FORMAT PARQUET")
	if !strings.HasSuffix(string(s.Object("b/lake/big.parquet")), "PAR1") {
		t.Error("no Parquet")
	}
	before := s.Names()
	for _, e := range []struct {
		code  uint16
		query string
	}{
		{1477, "SELECT 1 INTO OUTFILE S3 's3://nowhere/x'"},
		{1210, "SELECT 1 INTO OUTFILE S3 's3-us-east-1://lake/x'"},
		{1210, "SELECT 1 INTO OUTFILE S3 'lake/x'"},
		{1210, "SELECT 1 INTO OUTFILE S3 'https://example.com/x'"},
		{1242, "SELECT (SELECT id FROM big AS i WHERE i.id >= big.id ORDER BY id LIMIT 2) FROM big INTO OUTFILE S3 's3://lake/x' MANIFEST ON"},
	} {
		fails(t, c, e.code, e.query)
	}
	s.Fail = func(r *http.Request) int {
		if r.Method == "PUT" {
			return 403
		}
		return 0
	}
	_, err := c.Exec("SELECT 1 INTO OUTFILE S3 's3://lake/x'")
	if wantCode(t, err, 63985, "denied"); err != nil && !strings.Contains(err.Error(), "S3 API returned error: the storage answered 403 AccessDenied: this is AccessDenied") {
		t.Error(err)
	}
	// The files before the one that fails go away.
	s.Fail = func(r *http.Request) int {
		if strings.Contains(r.URL.Path, "00001") && r.Method == "PUT" {
			return 403
		}
		return 0
	}
	fails(t, c, 63985, "SELECT * FROM big WHERE id <= 30000 INTO OUTFILE S3 's3://lake/q' MAX_FILE_SIZE 200K MANIFEST ON")
	s.Fail = nil
	if after := s.Names(); !slices.Equal(before, after) || s.Uploads() > 0 {
		t.Error("failures leave objects or uploads: ", after)
	}

	fails(t, c, 1476, "CREATE SERVER lake FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h')")
	exec(t, c, "CREATE SERVER IF NOT EXISTS lake FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h')")
	fails(t, c, 1235, "CREATE SERVER x FOREIGN DATA WRAPPER mysql OPTIONS (HOST 'h')")
	fails(t, c, 1210, "CREATE SERVER x FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'file:///etc')")
	fails(t, c, 1477, "ALTER SERVER x OPTIONS (HOST 'h')")
	exec(t, c, "ALTER SERVER lake OPTIONS (DATABASE 'other')")
	exec(t, c, "SELECT 1 INTO OUTFILE S3 's3://lake/x'")
	if string(s.Object("other/x")) != "1\n" {
		t.Error("not in the other bucket")
	}
	want(t, c, []string{"lake|" + s.URL + "|other|" + fakestorage.Key + "|<secret>|s3"}, "SELECT Server_name, Host, Db, Username, Password, Wrapper FROM mysql.servers WHERE Server_name = 'lake'")
	exec(t, c, "CREATE SERVER local1 FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'http://169.254.169.254', USER 'a', PASSWORD 'b')")
	if _, err := c.Exec("SELECT 1 INTO OUTFILE S3 's3://local1/x'"); err == nil || !strings.Contains(err.Error(), "local link") {
		t.Error(err)
	}
	exec(t, c, "DROP SERVER local1")
	fails(t, c, 1477, "DROP SERVER local1")
	exec(t, c, "DROP SERVER IF EXISTS local1")
}

// Large objects go to the storage while they are written, in parts, and KILL ends that.
func TestExportKill(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE wide (id INT PRIMARY KEY, v LONGTEXT)")
	for i := range 15 {
		exec(t, c, "INSERT INTO wide VALUES (?, REPEAT(?, 1500000))", i, string(rune('a'+i)))
	}
	s := fakestorage.New(t)
	storageServer(t, c, s, "killed")
	exec(t, c, "SELECT * FROM wide INTO OUTFILE S3 's3://killed/whole'")
	if n := len(s.Object("b/killed/whole")); n != 15*1500000+10*3+5*4 {
		t.Error(n)
	}
	if !slices.ContainsFunc(s.Calls(), func(s string) bool { return strings.Contains(s, "partNumber=3") }) {
		t.Error("there were no parts")
	}
	x, err := c.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer x.Close()
	id := rows(t, x, "SELECT CONNECTION_ID()")[0]
	var killed atomic.Bool
	s.Fail = func(r *http.Request) int {
		if r.URL.Query().Has("partNumber") {
			if killed.CompareAndSwap(false, true) {
				exec(t, c, "KILL QUERY "+id)
			}
			time.Sleep(50 * time.Millisecond)
			return 503 // for as long as it tries
		}
		return 0
	}
	begin := time.Now()
	_, err = x.ExecContext(context.Background(), "SELECT * FROM wide INTO OUTFILE S3 's3://killed/not'")
	if wantCode(t, err, 1317, "killed"); time.Since(begin) > 5*time.Second {
		t.Error("it took", time.Since(begin))
	}
	if s.Uploads() > 0 || len(s.Names()) != 1 {
		t.Error(s.Uploads(), s.Names())
	}
}

func TestExportPrivileges(t *testing.T) {
	c := open(t, true)
	schema := one(t, c, "SELECT DATABASE()")
	loadFile(t, "x", "")
	s := fakestorage.New(t)
	storageServer(t, c, s, "guarded")
	user := func(grant string) *sql.DB {
		t.Helper()
		name := fmt.Sprintf("exp%d", time.Now().UnixNano()%1e9)
		exec(t, c, "CREATE USER "+name+" IDENTIFIED BY 'pw'")
		t.Cleanup(func() { exec(t, c, "DROP USER "+name) })
		exec(t, c, "GRANT SELECT ON `"+schema+"`.* TO "+name)
		if grant != "" {
			exec(t, c, "GRANT "+grant+" ON *.* TO "+name)
		}
		u, err := sql.Open("mysql", fmt.Sprintf("%s:pw@tcp(%s)/%s", name, addr, schema))
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { u.Close() })
		return u
	}
	const create = "CREATE SERVER evil FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'http://127.0.0.1:1')"
	none, file, s3 := user(""), user("FILE"), user("S3_EXPORT")
	for _, u := range []*sql.DB{none, file, s3} {
		fails(t, u, 1227, create)
		fails(t, u, 1227, "ALTER SERVER guarded OPTIONS (HOST 'http://127.0.0.1:1')")
		fails(t, u, 1227, "DROP SERVER guarded")
		if _, err := u.Query("SELECT * FROM mysql.servers"); !hasCode(err, 1142) {
			t.Error(err)
		}
	}
	fails(t, none, 1227, "SELECT 1 INTO OUTFILE 'n1'")
	fails(t, none, 1227, "SELECT 1 INTO DUMPFILE 'n1'")
	fails(t, none, 1227, "SELECT 1 INTO OUTFILE S3 's3://guarded/n1'")
	fails(t, none, 1227, "SELECT 1 INTO OUTFILE S3 's3://unknown/n1'")
	exec(t, file, "SELECT 1 INTO OUTFILE 'f1'")
	exec(t, file, "SELECT 1 INTO OUTFILE S3 's3://guarded/f1'")
	fails(t, s3, 1227, "SELECT 1 INTO OUTFILE 's1'")
	exec(t, s3, "SELECT 1 INTO OUTFILE S3 's3://guarded/s1'")
	if got := s.Names(); !slices.Equal(got, []string{"b/guarded/f1", "b/guarded/s1"}) {
		t.Error(got)
	}
}

// The keys of a storage are nowhere to be seen.
func TestExportSecrets(t *testing.T) {
	c := open(t, true)
	statistics(t, c)
	const secret = "VERY-secret-8472"
	texts := []string{
		"CREATE SERVER hidden FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'http://127.0.0.1:1', USER 'KEY', PASSWORD '" + secret + "', SESSION_TOKEN '" + secret + "')",
		"ALTER SERVER hidden OPTIONS (PASSWORD '" + secret + "')",
		"CREATE SERVER hidden2 FOREIGN DATA WRAPPER s3 OPTIONS (PASSWORD '" + secret + "' HOST 'x')",
		"CREATE SERVER hidden2 FOREIGN DATA WRAPPER s3 OPTIONS (PASWORD '" + secret + "')",
		"CREATE SERVER hidden2 FOREIGN DATA WRAPPER s3 OPTIONS (PORT '" + secret + "')",
	}
	for i, q := range texts {
		if _, err := c.Exec(q); (err == nil) != (i < 2) || err != nil && strings.Contains(err.Error(), secret) {
			t.Error(q, err)
		}
	}
	t.Cleanup(func() { exec(t, c, "DROP SERVER hidden") })
	exec(t, c, "ALTER SERVER hidden OPTIONS (HOST 'http://127.0.0.1:1')")
	_, err := c.Exec("SELECT 1 INTO OUTFILE S3 's3://hidden/x'")
	if wantCode(t, err, 63985, "nobody listens"); err != nil && strings.Contains(err.Error(), secret) {
		t.Error(err)
	}
	var places []string
	for _, q := range []string{"SELECT CONCAT('`', table_schema, '`.`', table_name, '`') FROM information_schema.tables WHERE table_schema IN ('performance_schema', 'mysql', 'information_schema', 'sys')"} {
		for _, p := range rows(t, c, q) {
			places = append(places, "SELECT * FROM "+p)
		}
	}
	places = append(places, "SHOW FULL PROCESSLIST", "SELECT * FROM mysql.servers", "SELECT * FROM performance_schema.events_statements_summary_by_digest", "SELECT * FROM performance_schema.processlist")
	seen := 0
	for _, q := range places {
		r, err := c.Query(q)
		if err != nil {
			continue
		}
		r.Close()
		for _, line := range rows(t, c, q) {
			if strings.Contains(line, secret) {
				t.Errorf("%s: %s", q, line)
			}
			if strings.Contains(strings.ToLower(line), "hidden") {
				seen++
			}
		}
	}
	if seen < 2 {
		t.Error("the statements were not found at all")
	}
}

func TestExportTenants(t *testing.T) {
	// These are the credentials of the machine.
	t.Setenv("AWS_ACCESS_KEY_ID", fakestorage.Key)
	t.Setenv("AWS_SECRET_ACCESS_KEY", fakestorage.Secret)
	ops, _, _ := operators(t)
	port := freePort(t)
	exec(t, ops[0], fmt.Sprintf("CREATE TENANT exporter ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", port))
	c := tenant(t, "127.0.0.1", port, "ann:one", "")
	s := fakestorage.NewTLS(t)
	storageServer(t, c, s, "mine")
	exec(t, c, "SELECT 1 INTO OUTFILE S3 's3://mine/x'")
	if string(s.Object("b/mine/x")) != "1\n" {
		t.Error("nothing arrived")
	}
	want(t, ops[0], []string{}, "SELECT * FROM mysql.servers")
	fails(t, c, 1290, "SELECT 1 INTO OUTFILE 'x'")
	fails(t, c, 1290, "SELECT 1 INTO DUMPFILE 'x'")
	fails(t, c, 1290, "SELECT 1 INTO OUTFILE S3 's3://mine/y' FORMAT DUCKDB")
	fails(t, c, 1290, "CREATE SERVER x FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'http://127.0.0.1')")
	fails(t, c, 1290, "CREATE SERVER x FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'https://10.0.0.1')")
	fails(t, c, 1290, "ALTER SERVER mine OPTIONS (HOST 'https://127.0.1.1')")
	fails(t, c, 1290, "CREATE SERVER x FOREIGN DATA WRAPPER s3 OPTIONS (REGION 'us-east-1')")
	// The credentials of the machine are not for tenants.
	options := fmt.Sprintf("FOREIGN DATA WRAPPER s3 OPTIONS (HOST '%s', DATABASE 'b', REGION '%s')", s.URL, fakestorage.Region)
	exec(t, c, "CREATE SERVER anonymous "+options)
	fails(t, c, 63985, "SELECT 1 INTO OUTFILE S3 's3://anonymous/z'")
	exec(t, ops[0], "CREATE SERVER anonymous "+options)
	exec(t, ops[0], "SELECT 1 INTO OUTFILE S3 's3://anonymous/z'")
}

// trustTests makes clients accept the certificate of httptest, which NewTLS uses.
func trustTests() {
	s := httptest.NewTLSServer(nil)
	defer s.Close()
	name := filepath.Join(os.TempDir(), fmt.Sprintf("fundb-cert-%d", os.Getpid()))
	os.WriteFile(name, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: s.Certificate().Raw}), 0o600)
	os.Setenv("SSL_CERT_FILE", name)
}
