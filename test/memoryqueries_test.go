package test

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"
)

// TestMemoryOfQueries has all kinds of queries that keep rows in memory do so with several
// GB. Each may fail, but the server has to stay below its limit and go on.
func TestMemoryOfQueries(t *testing.T) {
	const limit = 400 // MB
	p := startFunDB(t, "-memory", fmt.Sprint(limit<<20))
	do := func(q string) { t.Helper(); exec(t, p.DB, q) }
	do("SET GLOBAL fundb_long_transactions = ON")
	do("SET GLOBAL fundb_large_transactions = ON")
	do("SET GLOBAL cte_max_recursion_depth = 100000000")
	do("SET GLOBAL group_concat_max_len = 4000000000")
	do("CREATE DATABASE m")
	do("CREATE TABLE m.a (id INT PRIMARY KEY, pad VARCHAR(1100))")
	do("CREATE TABLE m.n (i INT PRIMARY KEY)")
	do("CREATE TABLE m.e (id INT PRIMARY KEY, pad VARCHAR(1200))")
	do("CREATE TABLE m.parent (id INT PRIMARY KEY)")
	do("CREATE TABLE m.child (id INT PRIMARY KEY, p INT, pad VARCHAR(1100), FOREIGN KEY (p) REFERENCES m.parent (id) ON DELETE CASCADE)")
	do("CREATE PROCEDURE m.cur() BEGIN DECLARE x LONGTEXT; DECLARE c CURSOR FOR SELECT CONCAT(pad, id, ',', i) FROM m.a, m.n; OPEN c; FETCH c INTO x; CLOSE c; SELECT LENGTH(x) > 0; END")
	do("CREATE PROCEDURE m.vars() BEGIN DECLARE k INT DEFAULT 0; WHILE k < 100 DO SET @s = CONCAT('SET @v', k, ' = REPEAT(\"x\", 30000000)'); PREPARE s FROM @s; EXECUTE s; SET k = k + 1; END WHILE; SELECT 1; END")
	time.Sleep(12 * time.Second) // until there is enough history
	const rows = "WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < %d) SELECT i%s, REPEAT(CHAR(97 + i %% 26), 1000) FROM n"
	do("INSERT INTO m.a " + fmt.Sprintf(rows, 30000-1, ""))
	do("INSERT INTO m.n WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i + 1 FROM n WHERE i < 99) SELECT i FROM n")
	do("INSERT INTO m.parent VALUES (1)")
	do("INSERT INTO m.child " + fmt.Sprintf(rows, 60000-1, ", 1"))

	const big = "SELECT CONCAT(pad, id, ',', i) k, id, i FROM m.a, m.n" // 3 GB
	for _, c := range []struct {
		name, query string
		done        bool // it does not need much
	}{
		{"stream", big, true},
		{"stream of a join", "SELECT a.pad, b.pad, i FROM m.a JOIN m.n JOIN m.a b ON b.id = a.id", true},
		{"stream of long values", "SELECT REPEAT(pad, 20000) FROM m.a LIMIT 200", true},
		{"one row first", "SELECT CONCAT(a.pad, x.i), n.i FROM (SELECT 7 i) x, m.a, m.n", true},
		{"group_concat of little", "SELECT i, LENGTH(GROUP_CONCAT(pad ORDER BY id DESC)) FROM m.a, m.n GROUP BY i", true},
		{"order and small limit", big + " ORDER BY k LIMIT 10", true},
		{"order", big + " ORDER BY k", false},
		{"order and limit", big + " ORDER BY k LIMIT 2000000", false},
		{"group", "SELECT k, COUNT(*) FROM (" + big + ") x GROUP BY k", false},
		{"rollup", "SELECT k, i, COUNT(*) FROM (" + big + ") x GROUP BY k, i WITH ROLLUP", false},
		{"distinct", "SELECT DISTINCT k FROM (" + big + ") x", false},
		{"count distinct", "SELECT COUNT(DISTINCT k) FROM (" + big + ") x", false},
		{"group_concat", "SELECT LENGTH(GROUP_CONCAT(k)) FROM (" + big + ") x", false},
		{"group_concat in order", "SELECT LENGTH(GROUP_CONCAT(k ORDER BY i, id)) FROM (" + big + ") x", false},
		{"group_concat of distinct", "SELECT LENGTH(GROUP_CONCAT(DISTINCT k)) FROM (" + big + ") x", false},
		{"group_concat over", "SELECT i, LENGTH(GROUP_CONCAT(k)) FROM (" + big + ") x GROUP BY i", false},
		{"json_arrayagg", "SELECT JSON_LENGTH(JSON_ARRAYAGG(k)) FROM (" + big + ") x", false},
		{"json_objectagg", "SELECT JSON_LENGTH(JSON_OBJECTAGG(k, i)) FROM (" + big + ") x", false},
		{"max of each", "SELECT id, i, MAX(k) FROM (" + big + ") x GROUP BY id, i", false},
		{"window", "SELECT ROW_NUMBER() OVER (ORDER BY k) FROM (" + big + ") x", false},
		{"window over parts", "SELECT k, SUM(id) OVER (PARTITION BY i) FROM (" + big + ") x", false},
		{"window without order", "SELECT k, COUNT(*) OVER () FROM (" + big + ") x", false},
		{"lead", "SELECT LEAD(k, 1000) OVER (ORDER BY i, id) FROM (" + big + ") x", false},
		{"union", big + " UNION " + big, false},
		{"union all in order", "(" + big + ") UNION ALL (" + big + ") ORDER BY k", false},
		{"except", big + " EXCEPT SELECT 'a', 1, 1", false},
		{"intersect", big + " INTERSECT " + big, false},
		{"hash join", "SELECT COUNT(*) FROM (" + big + ") x JOIN (" + big + ") y ON x.k = y.k", false},
		{"left join", "SELECT COUNT(*) FROM (" + big + ") x LEFT JOIN (" + big + ") y ON x.k = y.k", false},
		{"nested loops", "SELECT COUNT(*) FROM (" + big + ") x JOIN (" + big + ") y ON x.k < y.k", false},
		{"in", "SELECT COUNT(*) FROM m.a WHERE pad IN (SELECT k FROM (" + big + ") x)", false},
		{"not in", "SELECT COUNT(*) FROM m.a WHERE pad NOT IN (SELECT k FROM (" + big + ") x)", false},
		{"not exists", "SELECT COUNT(*) FROM m.a WHERE NOT EXISTS (SELECT 1 FROM (" + big + ") x WHERE x.k = a.pad)", false},
		{"for each row", "SELECT COUNT(*) FROM (SELECT a.id, i, (SELECT CONCAT(b.pad, a.id, n.i) FROM m.a b WHERE b.id = a.id) z FROM m.a, m.n ORDER BY z) x", false},
		{"cte used twice", "WITH x AS (" + big + ") SELECT COUNT(*) FROM x JOIN x y ON x.k = y.k", false},
		{"recursive", "WITH RECURSIVE x AS (SELECT 1 i, REPEAT('a', 1000) p UNION ALL SELECT i + 1, REPEAT(CHAR(97 + i % 26), 1000) FROM x WHERE i < 3000000) SELECT COUNT(*) FROM x", false},
		{"recursive distinct", "WITH RECURSIVE x AS (SELECT 1 i, REPEAT('a', 1000) p UNION SELECT i + 1, REPEAT(CHAR(97 + i % 26), 1000) FROM x WHERE i < 3000000) SELECT COUNT(*) FROM x", false},
		{"doubling", "WITH RECURSIVE x AS (SELECT 1 i, REPEAT('a', 1000) p UNION ALL SELECT i + 1, p FROM x, (SELECT 1 UNION ALL SELECT 2) two WHERE i < 24) SELECT COUNT(*) FROM x", false},
		{"long values", "SELECT COUNT(*) FROM (SELECT DISTINCT CONCAT(REPEAT(pad, 20000), id) FROM m.a) x", false},
		{"long value in each row", "SELECT LENGTH(REPEAT(pad, 20000)) FROM m.a LIMIT 1000", true},
		{"json_table", "SELECT COUNT(*) FROM m.n, JSON_TABLE(CONCAT('[1', REPEAT(',1', 1000000), ']'), '$[*]' COLUMNS (v INT PATH '$')) j", true},
		{"union of shapes", "SELECT ST_NumGeometries(ST_Union(@h, @v))", false},
		{"relation of shapes", "SELECT ST_Crosses(@h, @v)", false},
		{"buffer", "SELECT ST_AsText(ST_Buffer(@h, 0.1, ST_Buffer_Strategy('join_round', 65000)))", false},
		{"buffer of a track", "SELECT LENGTH(ST_Buffer(@track, 40)) > 1000", true},
		{"shapes collected", "SELECT LENGTH(ST_Collect(POINT(i, id))) FROM (" + big + ") x", false},
		{"cursor", "CALL m.cur()", false},
		{"variables", "CALL m.vars()", false},
		{"insert", "INSERT INTO m.e SELECT id * 100 + i, k FROM (" + big + ") x", false},
		{"update", "UPDATE m.a, m.n SET a.pad = CONCAT(LEFT(a.pad, 1000), 'x')", true},
		{"temporary table", "CREATE TEMPORARY TABLE m.temp AS " + big, false},
		{"cascade", "DELETE FROM m.parent", true},
		{"lock", "SELECT id, i FROM m.a, m.n FOR UPDATE", false},
	} {
		t.Run(c.name, func(t *testing.T) {
			if err := os.WriteFile(fmt.Sprintf("/proc/%d/clear_refs", p.cmd.Process.Pid), []byte("5"), 0); err != nil {
				t.Fatal(err)
			}
			before := p.peak(t)
			ctx, cancel := context.WithTimeout(t.Context(), 40*time.Second)
			defer cancel()
			begin := time.Now()
			s, err := p.Conn(ctx)
			if err != nil {
				t.Fatal(err)
			}
			if strings.HasSuffix(c.name, " of little") {
				exec(t, s, "SET group_concat_max_len = 1024")
			}
			if strings.Contains(c.query, "@") && strings.Contains(c.query, "ST_") {
				exec(t, s, `SET @h = (SELECT ST_GeomFromText(CONCAT('MULTILINESTRING(', GROUP_CONCAT('(-1 ', id, ',3000 ', id, ')'), ')')) FROM m.a WHERE id < 2000),
					@v = (SELECT ST_GeomFromText(CONCAT('MULTILINESTRING(', GROUP_CONCAT('(', id, ' -1,', id, ' 3000)'), ')')) FROM m.a WHERE id < 2000),
					@track = (SELECT ST_GeomFromText(CONCAT('LINESTRING(', GROUP_CONCAT(id / 10 + id % 7, ' ', id % 5 ORDER BY id), ')')) FROM m.a WHERE id < 3000)`)
			}
			n, err := drain(ctx, s, c.query)
			s.Raw(func(any) error { return driver.ErrBadConn }) // a new connection for the next one
			s.Close()
			peak, end := p.peak(t), "done"
			var known *mysql.MySQLError
			switch {
			case errors.As(err, &known):
				if end = fmt.Sprint("error ", known.Number); known.Number != 3170 && known.Number != 1197 {
					t.Errorf("%.200s", err)
				}
			case ctx.Err() != nil:
				end = "stopped"
			case err != nil:
				end = "lost"
				t.Error(err)
			}
			if c.done && err != nil {
				t.Errorf("%.200s", err)
			}
			if t.Logf("%-26s %4d to %4d MB, %d rows, %.1f s, %s", c.name, before, peak, n, time.Since(begin).Seconds(), end); peak > limit*3/2 {
				t.Errorf("the server has used %d MB", peak)
			}
			for begin := time.Now(); ; time.Sleep(50 * time.Millisecond) {
				var one int
				if err := p.QueryRow("SELECT COUNT(*) FROM m.n").Scan(&one); err == nil {
					break
				} else if time.Since(begin) > 10*time.Second {
					t.Fatal(err)
				}
			}
		})
	}
}

// drain reads a result without keeping it.
func drain(ctx context.Context, c *sql.Conn, q string) (n int, err error) {
	r, err := c.QueryContext(ctx, q)
	if err != nil {
		return 0, err
	}
	defer r.Close()
	for r.Next() {
		n++
	}
	return n, r.Err()
}
