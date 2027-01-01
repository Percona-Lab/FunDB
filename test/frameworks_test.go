package test

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
	"github.com/go-mysql-org/go-mysql/mysql"
	driver "github.com/go-sql-driver/mysql"
)

// Here is what the test suites of drivers and frameworks have found.

// TestTablesAsked checks that sizes in information_schema are the same whether all tables are
// asked about or only some, as sizes of others are not computed then.
func TestTablesAsked(t *testing.T) {
	db := open(t, true)
	for _, n := range []string{"alpha", "Beta", "gamma"} {
		exec(t, db, fmt.Sprintf("CREATE TABLE %s (id INT PRIMARY KEY, v VARCHAR(20), KEY (v))", n))
		exec(t, db, fmt.Sprintf("INSERT INTO %s VALUES (1,'a'),(2,'b')", n))
	}
	exec(t, db, "CREATE VIEW one AS SELECT 1")
	for _, from := range []string{"TABLES", "PARTITIONS"} {
		cols := "table_name, table_rows, data_length+index_length > 0"
		all := rowsIn(t, db, "SELECT "+cols+" FROM information_schema."+from+" WHERE concat(table_schema,'')=database() ORDER BY table_name")
		if want := map[string]int{"TABLES": 4, "PARTITIONS": 3}[from]; len(all) != want {
			t.Fatal(all)
		}
		for _, x := range []struct {
			where string
			want  []string
		}{
			{"table_schema=database()", all},
			{"table_schema IN (database(),'x')", all},
			{"table_schema='x'", nil},
			{"table_schema=database() AND table_name='alpha'", all[:1]},
			{"table_schema=database() AND table_name IN ('alpha','Beta')", all[:2]},
			{"table_schema=database() AND (table_name='alpha' OR table_rows=2 AND table_name='Beta')", all[:2]},
			{"table_schema=database() AND table_name='alpha' AND table_name='Beta'", nil},
			{"table_schema=NULL", nil},
		} {
			if got := rowsIn(t, db, "SELECT "+cols+" FROM information_schema."+from+" WHERE "+x.where+" ORDER BY table_name"); !slices.Equal(got, x.want) {
				t.Errorf("%s WHERE %s: %q, want %q", from, x.where, got, x.want)
			}
		}
	}
}

// slowFile gives a few lines and then nothing until it is told to end.
type slowFile struct {
	text io.Reader
	end  chan struct{}
}

func (f *slowFile) Read(b []byte) (int, error) {
	if n, err := f.text.Read(b); err == nil {
		return n, nil
	}
	<-f.end
	return 0, io.EOF
}

// TestKillLoad ends a connection whose client does not send the rest of its file.
//
// Not parallel: it allows LOAD DATA LOCAL for all.
func TestKillLoad(t *testing.T) {
	db := open(t, true)
	allowLocal(t, db)
	exec(t, db, "CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(20), n INT)")
	c, err := db.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	var id int
	if err := c.QueryRowContext(context.Background(), "SELECT connection_id()").Scan(&id); err != nil {
		t.Fatal(err)
	}
	f := &slowFile{strings.NewReader(manyLines(1, 100)), make(chan struct{})}
	query, failed := local(t, f, "INTO TABLE t"), make(chan error, 1)
	go func() {
		_, err := c.ExecContext(context.Background(), query)
		failed <- err
	}()
	here := fmt.Sprintf("SELECT count(*) FROM information_schema.processlist WHERE id=%d AND info LIKE 'LOAD%%'", id)
	count := func() (n int) {
		if err := db.QueryRow(here).Scan(&n); err != nil {
			t.Fatal(err)
		}
		return n
	}
	await := func(n int, what string) {
		for i := 0; count() != n; i++ {
			if i > 100 {
				t.Fatal(what)
			}
			time.Sleep(50 * time.Millisecond)
		}
	}
	await(1, "LOAD DATA does not run")
	exec(t, db, fmt.Sprintf("KILL %d", id))
	await(0, "the connection is still there 5 s after KILL")
	close(f.end)
	if err := <-failed; err == nil {
		t.Error("LOAD DATA succeeded after KILL")
	}
	want(t, db, []string{"0"}, "SELECT count(*) FROM t")
}

// TestSetOption turns several statements per query on and off while connected, as
// mysql_set_server_option does. Where there is a MySQL, its answers have to be the same.
func TestSetOption(t *testing.T) {
	db := open(t, true)
	play := func(address, user, password, schema string) (log []string) {
		p, err := client.Connect(address, user, password, schema)
		if err != nil {
			t.Fatal(err)
		}
		defer p.Close()
		option := func(data ...byte) {
			p.ResetSequence()
			if err := p.WritePacket(append([]byte{0, 0, 0, 0, mysql.COM_SET_OPTION}, data...)); err != nil {
				t.Fatal(err)
			}
			r, err := p.ReadPacket()
			if err != nil {
				t.Fatal(err)
			}
			if r[0] == mysql.ERR_HEADER {
				log = append(log, fmt.Sprint("option ", data, ": ", string(r[3:])))
			} else {
				log = append(log, fmt.Sprintf("option %v: header %x, %d bytes", data, r[0], len(r)))
			}
		}
		query := func() {
			n, code := 0, uint16(0)
			p.ExecuteMultiple("SELECT 1; SELECT 2", func(_ *mysql.Result, err error) {
				var e *mysql.MyError
				if errors.As(err, &e) {
					code = e.Code
				} else {
					n++
				}
			})
			log = append(log, fmt.Sprintf("%d results, error %d", n, code))
		}
		query()
		option(0, 0)
		query()
		option(1, 0)
		query()
		option(2, 0)
		option(0)
		query()
		return log
	}
	got := play(addr, "root", "secret", t.Name())
	const no, yes = "0 results, error 1064", "2 results, error 0"
	if results := []string{got[0], got[2], got[4], got[7]}; !slices.Equal(results, []string{no, yes, no, no}) {
		t.Errorf("%q", got)
	}
	want(t, db, []string{"1"}, "SELECT 1")
	if dsn := os.Getenv("MYSQL_DSN"); dsn != "" {
		c, err := driver.ParseDSN(dsn)
		if err != nil {
			t.Fatal(err)
		}
		if my := play(c.Addr, c.User, c.Passwd, ""); !slices.Equal(got, my) {
			t.Errorf("FunDB %q\nMySQL %q", got, my)
		}
	}
}

// wire runs f with a raw connection to FunDB and to MySQL, if there is one, and compares
// what it returns.
func wire(t *testing.T, f func(address string, connect func() *client.Conn) []string) []string {
	t.Helper()
	on := func(address, user, password string) []string {
		return f(address, func() *client.Conn {
			p, err := client.Connect(address, user, password, "")
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { p.Close() })
			return p
		})
	}
	got := on(addr, "root", "secret")
	if dsn := os.Getenv("MYSQL_DSN"); dsn != "" {
		c, err := driver.ParseDSN(dsn)
		if err != nil {
			t.Fatal(err)
		}
		my := on(c.Addr, c.User, c.Passwd)
		if len(got) != len(my) {
			t.Fatalf("FunDB %q\nMySQL %q", got, my)
		}
		for i := range got {
			if got[i] != my[i] {
				t.Errorf("FunDB %s\nMySQL %s", got[i], my[i])
			}
		}
	}
	return got
}

// TestStatusFlags checks what clients are told about quoting and autocommit, as they quote
// texts by that.
//
// Not parallel: it changes the global SQL mode.
func TestStatusFlags(t *testing.T) {
	open(t, true)
	const both = mysql.SERVER_STATUS_AUTOCOMMIT | mysql.SERVER_STATUS_NO_BACKSLASH_ESCAPED
	got := wire(t, func(address string, connect func() *client.Conn) (log []string) {
		note := func(what string, status uint16) { log = append(log, fmt.Sprintf("%s: %x", what, status&both)) }
		run := func(p *client.Conn, query string) uint16 {
			r, err := p.Execute(query)
			if err != nil {
				t.Fatal(query, ": ", err)
			}
			return r.Status
		}
		greeting := func() uint16 {
			c, err := net.Dial("tcp", address)
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			b := make([]byte, 200)
			n, err := io.ReadAtLeast(c, b, 60)
			if err != nil {
				t.Fatal(err)
			}
			_, rest, _ := bytes.Cut(b[5:n], []byte{0}) // after the version: id, salt, 0, capabilities, collation
			return binary.LittleEndian.Uint16(rest[4+8+1+2+1:])
		}
		admin := connect()
		note("greeting", greeting())
		note("connected", run(admin, "SET @old=@@GLOBAL.sql_mode"))
		defer run(admin, "SET GLOBAL sql_mode=@old")
		note("SET GLOBAL", run(admin, "SET GLOBAL sql_mode='NO_BACKSLASH_ESCAPES'"))
		note("new greeting", greeting())
		p := connect()
		note("new connection", run(p, "DO 1"))
		run(p, "SET sql_mode=''")
		note("both off", run(p, "SET autocommit=0"))
		p.ResetSequence()
		if err := p.WritePacket([]byte{0, 0, 0, 0, mysql.COM_RESET_CONNECTION}); err != nil {
			t.Fatal(err)
		}
		if r, err := p.ReadPacket(); err != nil || r[0] != mysql.OK_HEADER {
			t.Fatal(r, err)
		}
		note("reset", run(p, "DO 1"))
		return log
	})
	if want := []string{"greeting: 2", "connected: 2", "SET GLOBAL: 2", "new greeting: 202", "new connection: 202", "both off: 0", "reset: 202"}; !slices.Equal(got, want) {
		t.Errorf("%q", got)
	}
}

// TestParameterTypes checks what clients are told about the parameters of LIMIT, and that
// they can be sent in that way.
func TestParameterTypes(t *testing.T) {
	db := open(t, true)
	got := wire(t, func(_ string, connect func() *client.Conn) (log []string) {
		p := connect()
		for _, q := range []string{"SELECT 1 LIMIT ?", "SELECT 1 LIMIT ?, ?", "SELECT ? LIMIT ? OFFSET ?", "(SELECT ? LIMIT ?) UNION (SELECT 2 LIMIT ?) LIMIT ?", "SELECT (SELECT ? LIMIT ?)", "SELECT concat(?, '?')"} {
			st, err := p.Prepare(q)
			if err != nil {
				t.Fatal(q, ": ", err)
			}
			fields, err := st.GetParamFields()
			if err != nil {
				t.Fatal(err)
			}
			line := q
			for _, f := range fields {
				line += fmt.Sprintf(" [%s type %d flags %x length %d decimals %d]", f.Name, f.Type, f.Flag, f.ColumnLength, f.Decimal)
			}
			log = append(log, line)
			st.Close()
		}
		return log
	})
	if len(got) != 6 || strings.Count(got[3], "type 8 flags a0") != 3 {
		t.Errorf("%q", got)
	}
	want(t, db, []string{"1"}, "SELECT 1")
}

// TestIndexOnEmpty adds indexes to an empty table, which is one step, at the moment in which
// others insert the first rows.
func TestIndexOnEmpty(t *testing.T) {
	db := open(t, true)
	one, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s?interpolateParams=true", addr2, t.Name())) // the sessions are on two servers
	if err != nil {
		t.Fatal(err)
	}
	defer one.Close()
	for round := range 15 {
		exec(t, db, "DROP TABLE IF EXISTS t")
		exec(t, db, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, a INT, b INT)"+[]string{"", " PARTITION BY HASH(id) PARTITIONS 3"}[round%2])
		var wg sync.WaitGroup
		var rows atomic.Int64
		begin := make(chan struct{})
		for w := range 8 {
			wg.Go(func() {
				c := []*sql.DB{db, one}[w%2]
				<-begin
				time.Sleep(time.Duration(w*round) * time.Millisecond)
				for i := range 10 {
					_, err := c.Exec("INSERT INTO t (a, b) VALUES (?, ?)", w*1000+i, i%3)
					if err != nil {
						t.Error(err)
						return
					}
					rows.Add(1)
				}
			})
		}
		close(begin)
		exec(t, db, "ALTER TABLE t ADD INDEX a (a)")
		if _, err := db.Exec("CREATE INDEX b ON t (b, a)"); err != nil {
			t.Error(err)
		}
		wg.Wait()
		n := fmt.Sprint(rows.Load())
		want(t, db, []string{n}, "SELECT count(*) FROM t FORCE INDEX (PRIMARY)")
		want(t, db, []string{n}, "SELECT count(*) FROM t FORCE INDEX (a) WHERE a>=0")
		want(t, db, []string{n}, "SELECT count(*) FROM t FORCE INDEX (b) WHERE b>=0")
		want(t, db, []string{}, "SELECT x.id FROM t x FORCE INDEX (PRIMARY) LEFT JOIN t y FORCE INDEX (b) ON y.b=x.b AND y.a=x.a AND y.id=x.id WHERE y.id IS NULL")
		want(t, one, []string{"2"}, "SELECT count(*) FROM information_schema.statistics WHERE table_schema=database() AND table_name='t' AND seq_in_index=1 AND index_name IN ('a','b')")
	}
	// Either the index finds two equal rows, or one of the rows finds the index.
	complete := 0
	for round := range 20 {
		exec(t, db, "DROP TABLE IF EXISTS t")
		exec(t, db, "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, a INT)")
		var wg sync.WaitGroup
		for w := range 6 {
			wg.Go(func() {
				time.Sleep(time.Duration(round) * time.Millisecond)
				if _, err := []*sql.DB{db, one}[w%2].Exec("INSERT INTO t (a) VALUES (1)"); err != nil {
					wantCode(t, err, 1062, "INSERT")
				}
			})
		}
		_, err := db.Exec("ALTER TABLE t ADD UNIQUE u (a)")
		wg.Wait()
		var n int
		if err := db.QueryRow("SELECT count(*) FROM t FORCE INDEX (PRIMARY)").Scan(&n); err != nil {
			t.Fatal(err)
		}
		if err != nil {
			wantCode(t, err, 1062, "ADD UNIQUE")
		} else if complete++; n != 1 {
			t.Errorf("%d equal rows in a unique index", n)
		}
	}
	t.Logf("the unique index was added in %d of 20 rounds", complete)
}

// TestEnumDefault checks what a column ENUM NOT NULL without a default gets, and the order of
// foreign keys, beside MySQL if there is one.
func TestEnumDefault(t *testing.T) {
	db := open(t, true)
	play := func(c *sql.DB) (log []string) {
		for _, q := range []string{
			"CREATE TABLE a (id INT PRIMARY KEY, b INT, UNIQUE (b))",
			"CREATE TABLE z (id INT PRIMARY KEY, x INT, y INT, w INT, CONSTRAINT zz FOREIGN KEY (x) REFERENCES a (id), CONSTRAINT aa FOREIGN KEY (y) REFERENCES a (b), FOREIGN KEY (w) REFERENCES a (id))",
			"SHOW CREATE TABLE z",
			"CREATE TABLE e (id INT PRIMARY KEY, e ENUM('q','r') NOT NULL, s SET('m','n') NOT NULL DEFAULT 'n', f ENUM('u','v'))",
			"INSERT INTO e (id) VALUES (1)", "SHOW WARNINGS", "INSERT INTO e (id, e) VALUES (2, DEFAULT), (3, 'r')", "INSERT INTO e VALUES (4, NULL, 'm', NULL)", "INSERT INTO e (id) SELECT 5",
			"UPDATE e SET e=DEFAULT WHERE id=3", "SELECT DEFAULT(e) FROM e", "REPLACE INTO e (id) VALUES (1)", "INSERT INTO e (id, e) VALUES (1, 'r') ON DUPLICATE KEY UPDATE e=DEFAULT, f='v'",
			"CREATE VIEW v AS SELECT id FROM e", "INSERT INTO v VALUES (7)",
			"CREATE TRIGGER tr BEFORE INSERT ON e FOR EACH ROW SET NEW.f=IF(NEW.e='q','u','v')", "INSERT INTO e (id) VALUES (8)", "INSERT INTO e (id, e) VALUES (9, NULL)",
			"CREATE TABLE s (id INT, s SET('m') NOT NULL)", "INSERT INTO s (id) VALUES (1)", "SELECT * FROM e ORDER BY id",
		} {
			if !strings.HasPrefix(q, "S") {
				if _, err := c.Exec(q); err != nil {
					q += ": " + err.Error()
				}
				log = append(log, q)
				continue
			}
			r, err := c.Query(q)
			if err != nil {
				log = append(log, q+": "+err.Error())
				continue
			}
			r.Close()
			log = append(log, append([]string{q}, rows(t, c, q)...)...)
		}
		return log
	}
	got := play(db)
	all := strings.ReplaceAll(strings.Join(got, "\n"), "FoundationDB", "InnoDB")
	if !strings.Contains(all, "1 q n v") && !strings.Contains(all, "[1 q n v]") {
		t.Log(all)
	}
	if os.Getenv("MYSQL_DSN") != "" {
		if my := strings.Join(play(mysqlForTest(t, scratch("fundb_enum"))), "\n"); my != all {
			t.Errorf("FunDB:\n%s\nMySQL:\n%s", all, my)
		}
	}
	want(t, db, []string{"6"}, "SELECT count(*) FROM e WHERE e='q'")
}

// TestTemporalParameters sends dates and times in binary and looks at what they become.
func TestTemporalParameters(t *testing.T) {
	db := open(t, true)
	date := []byte{0xe9, 0x07, 9, 19} // 2025-09-19
	second := append(slices.Clone(date), 10, 1, 42)
	micro := append(slices.Clone(second), 0x20, 0xa1, 7, 0) // .5
	day := []byte{0, 0, 0, 0, 0, 10, 1, 42}
	values := []struct {
		name string
		mysql.TypedBytes
	}{
		{"DATE", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATE, Bytes: date}},
		{"DATE with a time", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATE, Bytes: second}},
		{"no DATE", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATE}},
		{"DATETIME without a time", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATETIME, Bytes: date}},
		{"DATETIME", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATETIME, Bytes: second}},
		{"DATETIME(6)", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_DATETIME, Bytes: micro}},
		{"TIMESTAMP", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_TIMESTAMP, Bytes: second}},
		{"TIME", mysql.TypedBytes{Type: mysql.MYSQL_TYPE_TIME, Bytes: day}},
	}
	got := wire(t, func(_ string, connect func() *client.Conn) (log []string) {
		p := connect()
		for _, q := range []string{"SELECT CAST(? AS CHAR)", "SELECT CONCAT(?, '')", "SELECT CONCAT(? = '2025-09-19', '')", "SELECT CONCAT(CAST('2025-09-19' AS DATE) = ?, '')",
			"SELECT CONCAT(CAST(? AS DATE), '')", "SELECT CONCAT(CAST(? AS DATETIME), '')", "SELECT CONCAT(DATE_ADD(?, INTERVAL 1 DAY), '')", "SELECT CONCAT(COALESCE(?, 1), '')"} {
			st, err := p.Prepare(q)
			if err != nil {
				t.Fatal(q, ": ", err)
			}
			for _, v := range values {
				// MySQL 9.7.4 writes 31 digits after the seconds here, in the wrong places, and has NULL for no date.
				if strings.Contains(q, "AS CHAR") && v.Type != mysql.MYSQL_TYPE_DATE || strings.Contains(q, "? AS DATE)") && v.name == "no DATE" {
					continue
				}
				line := q + " " + v.name + ": "
				if r, err := st.Execute(v.TypedBytes); err != nil {
					line += err.Error()
				} else if s, err := r.GetString(0, 0); err != nil {
					t.Fatal(err)
				} else {
					line += s
				}
				log = append(log, line)
			}
			st.Close()
		}
		return log
	})
	if got[0] != "SELECT CAST(? AS CHAR) DATE: 2025-09-19" {
		t.Error(got[0])
	}
	want(t, db, []string{"1"}, "SELECT 1")
}

// TestLockReadOnly checks where FOR UPDATE is refused in transactions that only read.
func TestLockReadOnly(t *testing.T) {
	open(t, true)
	got := wire(t, func(_ string, connect func() *client.Conn) (log []string) {
		p := connect()
		must := func(q string) {
			if _, err := p.Execute(q); err != nil {
				t.Fatal(q, ": ", err)
			}
		}
		for _, q := range []string{"DROP DATABASE IF EXISTS lockro", "CREATE DATABASE lockro", "USE lockro", "CREATE TABLE t (id INT PRIMARY KEY)", "CREATE TABLE u (id INT PRIMARY KEY)",
			"INSERT INTO t VALUES (1)", "CREATE VIEW v AS SELECT * FROM t", "CREATE VIEW w AS SELECT id, COUNT(*) FROM t GROUP BY id", "CREATE TEMPORARY TABLE tt (id INT)"} {
			must(q)
		}
		for _, mode := range [][2]string{{"START TRANSACTION READ ONLY", "COMMIT"}, {"SET SESSION TRANSACTION READ ONLY", "SET SESSION TRANSACTION READ WRITE"}, {"START TRANSACTION", "COMMIT"}} {
			must(mode[0])
			for _, q := range []string{"SELECT * FROM t FOR UPDATE", "SELECT * FROM t WHERE 0 FOR UPDATE", "SELECT * FROM t WHERE id = 7 FOR UPDATE", "SELECT * FROM t FOR UPDATE SKIP LOCKED", "SELECT * FROM t FOR UPDATE NOWAIT",
				"SELECT * FROM t FOR SHARE", "SELECT * FROM t FOR SHARE SKIP LOCKED", "SELECT * FROM tt FOR UPDATE", "SELECT 1 FOR UPDATE", "SELECT * FROM v FOR UPDATE", "SELECT * FROM w FOR UPDATE",
				"SELECT * FROM t, tt FOR UPDATE", "SELECT * FROM t, tt FOR UPDATE OF tt", "SELECT * FROM t, tt FOR UPDATE OF t", "SELECT * FROM tt LEFT JOIN (t JOIN u USING (id)) ON 1 FOR UPDATE OF u",
				"SELECT * FROM (SELECT * FROM t) x FOR UPDATE", "SELECT * FROM (SELECT * FROM t FOR UPDATE) x", "SELECT (SELECT COUNT(*) FROM t FOR UPDATE)", "WITH c AS (SELECT * FROM t) SELECT * FROM c FOR UPDATE",
				"EXPLAIN SELECT * FROM t FOR UPDATE", "EXPLAIN ANALYZE SELECT * FROM t FOR UPDATE"} {
				line := mode[0] + ": " + q + ": "
				if r, err := p.Execute(q); err != nil {
					line += err.Error()
				} else if strings.HasPrefix(q, "EXPLAIN") {
					line += "a plan"
				} else {
					line += fmt.Sprint(r.RowNumber(), " rows")
				}
				log = append(log, line)
			}
			must(mode[1])
		}
		must("DROP DATABASE lockro")
		return log
	})
	if !strings.Contains(got[0], "ERROR 1792 (25006)") {
		t.Error(got[0])
	}
}
