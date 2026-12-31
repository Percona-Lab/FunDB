package test

import (
	"database/sql"
	"errors"
	"fmt"
	"math/rand/v2"
	"os"
	"slices"
	"strconv"
	"strings"
	"testing"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// divided is a table for TestPartitionsRandom.
type divided struct {
	keys string // of the definition
	by   string
	// Ways to add a partition and to reorganize two; %d is a number that grows.
	kind string
}

var dividedTables = []divided{
	{"PRIMARY KEY (a, d)", "RANGE (a) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20), PARTITION p2 VALUES LESS THAN (35), PARTITION p3 VALUES LESS THAN (50))", "range"},
	{"KEY (a), KEY (b, c)", "RANGE (a) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20), PARTITION p2 VALUES LESS THAN (35), PARTITION p3 VALUES LESS THAN (50))", "range"},
	{"PRIMARY KEY (a, d), KEY (d), KEY (c, b)", "RANGE (TO_DAYS(d)) (PARTITION p0 VALUES LESS THAN (TO_DAYS('2024-02-01')), PARTITION p1 VALUES LESS THAN (TO_DAYS('2024-03-01')), PARTITION p2 VALUES LESS THAN (TO_DAYS('2024-06-01')), PARTITION pm VALUES LESS THAN MAXVALUE)", ""},
	{"KEY (d), KEY (b)", "RANGE COLUMNS (d) (PARTITION p0 VALUES LESS THAN ('2024-02-01'), PARTITION p1 VALUES LESS THAN ('2024-03-01'), PARTITION p2 VALUES LESS THAN ('2024-06-01'), PARTITION pm VALUES LESS THAN (MAXVALUE))", ""},
	{"PRIMARY KEY (c, a), UNIQUE KEY u (b, a, c), KEY (d)", "RANGE COLUMNS (a, c) (PARTITION p0 VALUES LESS THAN (10, 'm'), PARTITION p1 VALUES LESS THAN (20, 'c'), PARTITION p2 VALUES LESS THAN (20, 'x'), PARTITION pm VALUES LESS THAN (MAXVALUE, MAXVALUE))", ""},
	{"KEY (b), KEY (a, b)", "LIST (b) (PARTITION p0 VALUES IN (NULL, 0, 1), PARTITION p1 VALUES IN (2, 3, 4), PARTITION p2 VALUES IN (5, 6, 7), PARTITION p3 VALUES IN (8, 9))", "list"},
	{"PRIMARY KEY (a, c), KEY (d, b)", "LIST COLUMNS (c) (PARTITION p0 VALUES IN ('', 'a', 'b'), PARTITION p1 VALUES IN ('c', 'd', 'E'), PARTITION p2 VALUES IN ('m', 'x', 'y', 'z'))", ""},
	{"PRIMARY KEY (a, d), KEY (b), KEY (c)", "HASH (a) PARTITIONS 5", "hash"},
	{"KEY (b, a), KEY (d)", "LINEAR HASH (a + b) PARTITIONS 6", "hash"},
	{"PRIMARY KEY (d, a, c), KEY (b)", "KEY (c, a) PARTITIONS 5", "hash"},
	{"PRIMARY KEY (a, d, c), UNIQUE KEY u (c, d, a)", "LINEAR KEY () PARTITIONS 7", "hash"},
	{"PRIMARY KEY (a, d), KEY (b)", "HASH (YEAR(d) * 12 + MONTH(d)) PARTITIONS 4", "hash"},
	{"PRIMARY KEY (a, d), KEY (b), KEY (c)", "RANGE (a) SUBPARTITION BY HASH (DAYOFMONTH(d)) SUBPARTITIONS 3 (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20), PARTITION p2 VALUES LESS THAN (35), PARTITION p3 VALUES LESS THAN (50))", "range"},
	{"KEY (b), KEY (d)", "LIST (b) SUBPARTITION BY KEY (d) SUBPARTITIONS 2 (PARTITION p0 VALUES IN (NULL, 0, 1), PARTITION p1 VALUES IN (2, 3, 4), PARTITION p2 VALUES IN (5, 6, 7), PARTITION p3 VALUES IN (8, 9))", "list"},
}

// dividedStatements are for the tests of replication.
var dividedStatements = []string{
	"CREATE TABLE parts (id INT, k INT NOT NULL, v VARCHAR(20), PRIMARY KEY (id, k), KEY (v)) PARTITION BY RANGE (k) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN (20) COMMENT 'it''s', PARTITION p2 VALUES LESS THAN (30))",
	"INSERT INTO parts VALUES (1,5,'a'),(2,6,'b'),(3,15,'c'),(4,16,'d'),(5,25,'e'),(6,26,'f')",
	"CREATE TABLE parts_like LIKE parts", "INSERT INTO parts_like SELECT * FROM parts", "ALTER TABLE parts_like REMOVE PARTITIONING", "DELETE FROM parts_like WHERE k<20", "UPDATE parts_like SET id=id+10",
	"ALTER TABLE parts TRUNCATE PARTITION p0", "ALTER TABLE parts DROP PARTITION p1", "ALTER TABLE parts EXCHANGE PARTITION p2 WITH TABLE parts_like",
	"ALTER TABLE parts ADD PARTITION (PARTITION p3 VALUES LESS THAN (40), PARTITION pm VALUES LESS THAN MAXVALUE)", "INSERT INTO parts VALUES (7,5,'g'),(8,12,'h'),(9,35,'i'),(10,99,'j')",
	"ALTER TABLE parts REORGANIZE PARTITION pm INTO (PARTITION p4 VALUES LESS THAN (50), PARTITION pm VALUES LESS THAN MAXVALUE)", "ALTER TABLE parts ANALYZE PARTITION p3", "ALTER TABLE parts REBUILD PARTITION ALL",
	"DELETE FROM parts PARTITION (p3)", "UPDATE parts SET k=k+20 WHERE id=8", "ALTER TABLE parts EXCHANGE PARTITION p4 WITH TABLE parts_like WITHOUT VALIDATION", "ALTER TABLE parts TRUNCATE PARTITION p4",
	"CREATE TABLE hashed (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(20)) PARTITION BY KEY () PARTITIONS 3", "INSERT INTO hashed (v) VALUES ('a'),('b'),('c'),('d'),('e'),('f'),('g')",
	"ALTER TABLE hashed TRUNCATE PARTITION p1", "ALTER TABLE hashed ADD PARTITION PARTITIONS 2", "ALTER TABLE hashed COALESCE PARTITION 1", "ALTER TABLE hashed TRUNCATE PARTITION p2", "ALTER TABLE hashed ADD COLUMN n INT DEFAULT 3, ADD KEY (n)",
	"CREATE TABLE listed (id INT, k INT, d DATE) PARTITION BY LIST (k) SUBPARTITION BY HASH (TO_DAYS(d)) SUBPARTITIONS 2 (PARTITION a VALUES IN (1,NULL), PARTITION b VALUES IN (2,3))",
	"INSERT INTO listed VALUES (1,1,'2024-01-01'),(2,NULL,'2024-01-02'),(3,2,'2024-01-03'),(4,3,NULL)", "ALTER TABLE listed TRUNCATE PARTITION asp0", "UPDATE listed SET k=3 WHERE k IS NULL",
	"ALTER TABLE listed REORGANIZE PARTITION b INTO (PARTITION b VALUES IN (2), PARTITION c VALUES IN (3,4))",
	"CREATE TABLE later_divided (id INT PRIMARY KEY, v INT)", "INSERT INTO later_divided VALUES (1,1),(2,2),(3,3)", "ALTER TABLE later_divided ADD COLUMN w INT DEFAULT 5 PARTITION BY RANGE COLUMNS (id) (PARTITION p0 VALUES LESS THAN (2), PARTITION p1 VALUES LESS THAN (MAXVALUE))",
	"ALTER TABLE later_divided TRUNCATE PARTITION p1", "ALTER TABLE parts RENAME TO divided", "ALTER TABLE divided PARTITION BY HASH (k) PARTITIONS 4", "ALTER TABLE divided DROP PRIMARY KEY, ADD PRIMARY KEY (k, id)",
}

// TestPartitionsRandom does the same on a table with partitions, on one without and on one
// with partitions in MySQL.
func TestPartitionsRandom(t *testing.T) {
	seeds, steps := 1, 220
	if n, err := strconv.Atoi(os.Getenv("PARTITION_SEEDS")); err == nil {
		seeds = n
	}
	for i, d := range dividedTables {
		for seed := range seeds {
			t.Run(fmt.Sprintf("%d-%d", i, seed), func(t *testing.T) {
				t.Parallel()
				testDivided(t, d, rand.New(rand.NewPCG(uint64(i), uint64(seed+1))), steps)
			})
		}
	}
}

func testDivided(t *testing.T, d divided, r *rand.Rand, steps int) {
	my, fun := mysqlForTest(t, scratch("fundb_"+strings.NewReplacer("/", "_", "-", "_").Replace(strings.ToLower(t.Name())))), both(t)
	my.SetMaxOpenConns(1)
	columns := "(a INT NOT NULL, b INT, c VARCHAR(20) NOT NULL, d DATE NOT NULL, " + d.keys + ")"
	exec(t, my, "CREATE TABLE t "+columns+" PARTITION BY "+d.by)
	exec(t, fun[0], "CREATE TABLE t "+columns+" PARTITION BY "+d.by)
	exec(t, fun[0], "CREATE TABLE u "+columns)

	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	number := func() string { return strconv.Itoa(r.IntN(50)) }
	small := func() string {
		if r.IntN(8) == 0 {
			return "NULL"
		}
		return strconv.Itoa(r.IntN(10))
	}
	word := func() string { return "'" + pick("", "a", "b", "c", "d", "E", "e", "m", "x", "y", "z") + "'" }
	date := func() string { return fmt.Sprintf("'2024-%02d-%02d'", 1+r.IntN(8), 1+r.IntN(28)) }
	row := func() string { return "(" + number() + "," + small() + "," + word() + "," + date() + ")" }
	values := func() string {
		var list []string
		for range 1 + r.IntN(8) {
			list = append(list, row())
		}
		return strings.Join(list, ",")
	}
	one := func() string {
		switch r.IntN(16) {
		case 0:
			return "a = " + number()
		case 1:
			return "a IN (" + number() + "," + number() + "," + number() + ")"
		case 2:
			n := r.IntN(45)
			return fmt.Sprintf("a BETWEEN %d AND %d", n, n+r.IntN(15))
		case 3:
			return "a " + pick("<", "<=", ">", ">=", "<>") + " " + number()
		case 4:
			return "b = " + pick("0", "1", "2", "5", "9")
		case 5:
			return "b IS " + pick("", "NOT ") + "NULL"
		case 6:
			return "b IN (" + pick("0", "1", "2") + "," + pick("3", "6", "7") + ")"
		case 7:
			return "c = " + word()
		case 8:
			return "c " + pick("<", ">=") + " " + word()
		case 9:
			return "d = " + date()
		case 10:
			return "d BETWEEN " + date() + " AND " + date()
		case 11:
			return "d " + pick("<", ">", "<=", ">=") + " " + date()
		case 12:
			return "YEAR(d) = 2024 AND MONTH(d) = " + strconv.Itoa(1+r.IntN(8))
		case 13:
			return "(a, c) " + pick("=", "<", ">=") + " (" + number() + "," + word() + ")"
		case 14:
			return "a + 0 = " + number()
		}
		return "b <=> " + small()
	}
	where := func() string {
		switch r.IntN(6) {
		case 0, 1:
			return one()
		case 2, 3:
			return one() + " AND " + one()
		case 4:
			return "(" + one() + " OR " + one() + ")"
		}
		return "(" + one() + " OR " + one() + " AND " + one() + ") AND " + one()
	}
	parts := func() (out []string) {
		list, err := query(my, "SELECT DISTINCT PARTITION_NAME FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 't'")
		if err != nil {
			t.Fatal(err)
		}
		for _, n := range list {
			out = append(out, strings.TrimSpace(n))
		}
		return out
	}
	code := func(err error) uint16 {
		var e *mysql.MySQLError
		if errors.As(err, &e) {
			return e.Number
		} else if err != nil {
			t.Fatal(err)
		}
		return 0
	}
	statements, compared, failed := 0, 0, 0
	same, more, less := 0, 0, 0 // parts that FunDB reads, compared to MySQL
	var definitions []string
	defer func() {
		if t.Failed() {
			t.Logf("PARTITION BY %s\n%s", d.by, strings.Join(definitions, "\n"))
		}
	}()
	read := func(q string, plain bool) {
		t.Helper()
		a, ea := query(my, q)
		c := fun[r.IntN(2)]
		b, eb := query(c, q)
		if code(ea) != code(eb) {
			t.Fatalf("%s: MySQL %v, FunDB %v", q, ea, eb)
		}
		ordered := strings.Contains(q, "ORDER BY")
		same := func(a, b []string) bool {
			if !ordered {
				a, b = slices.Sorted(slices.Values(a)), slices.Sorted(slices.Values(b))
			}
			return slices.Equal(a, b)
		}
		if !same(a, b) {
			t.Fatalf("%s\nMySQL %q\nFunDB %q", q, a, b)
		}
		if plain {
			u, err := query(c, strings.NewReplacer("t x", "u x", "t y", "u y").Replace(q))
			if err != nil || !same(a, u) {
				t.Fatalf("%s without partitions: %v\nMySQL %q\nFunDB %q", q, err, a, u)
			}
		}
		statements++
		compared += len(a)
	}
	pruned := func(w string) {
		t.Helper()
		find := func(c *sql.DB) []string {
			var list sql.NullString
			var x any
			to := []any{&x, &x, &x, &list, &x, &x, &x, &x, &x, &x, &x, &x}
			conn, err := c.Conn(t.Context())
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			exec(t, conn, "SET explain_format = TRADITIONAL")
			if err := conn.QueryRowContext(t.Context(), "EXPLAIN FORMAT=TRADITIONAL SELECT * FROM t WHERE "+w).Scan(to...); err != nil {
				t.Fatal(err)
			}
			if list.String == "" {
				return nil
			}
			return strings.Split(list.String, ",")
		}
		a, b := find(my), find(fun[0])
		switch {
		case slices.Equal(a, b):
			same++
		case len(b) > len(a):
			more++
		default:
			less++
		}
	}
	again := func(c querier) { // have the table without partitions the same rows
		exec(t, c, "DELETE FROM u")
		exec(t, c, "INSERT INTO u SELECT * FROM t")
	}
	write := func(c querier, m querier, q string) bool {
		t.Helper()
		ra, ea := m.ExecContext(t.Context(), q)
		rb, eb := c.ExecContext(t.Context(), q)
		if statements++; !strings.HasPrefix(q, "INSERT") {
			definitions = append(definitions, q)
		}
		// Of two errors of an INSERT, FunDB can report the other one.
		if both := []uint16{code(ea), code(eb)}; both[0] != both[1] && !(slices.Contains(both, 1062) && slices.Contains(both, 1526)) {
			t.Fatalf("%s: MySQL %v, FunDB %v", q, ea, eb)
		}
		if ea != nil {
			failed++
			return false
		}
		na, _ := ra.RowsAffected()
		if nb, _ := rb.RowsAffected(); na != nb && !strings.HasPrefix(q, "ALTER") {
			t.Fatalf("%s: %d rows affected in MySQL, %d in FunDB", q, na, nb)
		}
		return true
	}
	change := func(c querier, m querier) {
		q, whole := "", true
		switch r.IntN(10) {
		case 0, 1, 2:
			q = "INSERT INTO t x VALUES " + values()
			q = strings.Replace(q, "t x", "t", 1)
		case 3:
			q, whole = "INSERT IGNORE INTO t VALUES "+values(), false
		case 4:
			q = "REPLACE INTO t VALUES " + row()
		case 5:
			q = "INSERT INTO t VALUES " + row() + " ON DUPLICATE KEY UPDATE b = 3, a = a + 1"
		case 6:
			q = "UPDATE t SET " + pick("b = "+small(), "c = "+word(), "b = 9 - b", "d = d + INTERVAL 40 DAY", "d = "+date()) + " WHERE " + where()
			if strings.Contains(q, "INTERVAL") { // no two rows are the same in between
				q += " ORDER BY d DESC"
			}
		case 7:
			q = "UPDATE t SET a = a + " + strconv.Itoa(r.IntN(9)) + " WHERE " + where() + " ORDER BY a DESC, b, c, d"
		case 8:
			q = "DELETE FROM t WHERE " + where()
			if r.IntN(2) == 0 {
				q += " AND " + where()
			}
		case 9:
			p := pick(parts2(parts(), r)...)
			q, whole = pick("DELETE FROM t PARTITION ("+p+") WHERE "+where(), "INSERT INTO t PARTITION ("+p+") VALUES "+row(), "UPDATE t PARTITION ("+p+") SET b = 1 WHERE "+where()), false
		}
		if !write(c, m, q) {
			return
		}
		if !whole {
			again(c)
			return
		}
		exec(t, c, strings.NewReplacer("INTO t ", "INTO u ", "UPDATE t ", "UPDATE u ", "FROM t ", "FROM u ").Replace(q))
	}
	grown := 0
	define := func() {
		names := parts()
		p := pick(names...)
		grown++
		list := []string{"ANALYZE TABLE t", "ALTER TABLE t TRUNCATE PARTITION " + p, "ALTER TABLE t REBUILD PARTITION " + p, "ALTER TABLE t ADD KEY k" + strconv.Itoa(grown) + " (c, a)",
			"ALTER TABLE t ENGINE = InnoDB", "ALTER TABLE t MODIFY b BIGINT", "EXCHANGE"}
		switch d.kind {
		case "range":
			last := 50 + grown
			list = append(list, fmt.Sprintf("ALTER TABLE t ADD PARTITION (PARTITION n%d VALUES LESS THAN (%d))", grown, last), "ALTER TABLE t DROP PARTITION "+p)
			if n := len(names); n >= 2 && names[0] == "p0" && names[1] == "p1" {
				list = append(list, "ALTER TABLE t REORGANIZE PARTITION p0, p1 INTO (PARTITION p0 VALUES LESS THAN (4), PARTITION p01 VALUES LESS THAN (13), PARTITION p1 VALUES LESS THAN (20))",
					"ALTER TABLE t REORGANIZE PARTITION p0, p1 INTO (PARTITION p1 VALUES LESS THAN (20))")
			}
		case "list":
			list = append(list, fmt.Sprintf("ALTER TABLE t ADD PARTITION (PARTITION n%d VALUES IN (%d))", grown, 20+grown), "ALTER TABLE t DROP PARTITION "+p)
			if slices.Contains(names, "p2") && slices.Contains(names, "p3") {
				list = append(list, "ALTER TABLE t REORGANIZE PARTITION p2, p3 INTO (PARTITION p2 VALUES IN (5, 8), PARTITION p3 VALUES IN (6, 7, 9))")
			}
		case "hash":
			list = append(list, "ALTER TABLE t ADD PARTITION PARTITIONS 2", "ALTER TABLE t COALESCE PARTITION 1", "ALTER TABLE t COALESCE PARTITION 2")
		}
		q := pick(list...)
		if q == "EXCHANGE" {
			sub, err := query(my, "SELECT COALESCE(SUBPARTITION_NAME, PARTITION_NAME) FROM information_schema.PARTITIONS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 't'")
			if err != nil {
				t.Fatal(err)
			}
			p := strings.TrimSpace(pick(sub...))
			for _, c := range []*sql.DB{my, fun[r.IntN(2)]} {
				exec(t, c, "DROP TABLE IF EXISTS x")
				exec(t, c, "CREATE TABLE x LIKE t")
				exec(t, c, "ALTER TABLE x REMOVE PARTITIONING")
				exec(t, c, "INSERT INTO x SELECT a, b, c, d FROM t PARTITION ("+p+") WHERE a % 3 = 0")
			}
			if r.IntN(3) == 0 {
				c := row()
				_, ea := my.Exec("INSERT INTO x VALUES " + c)
				_, eb := fun[0].Exec("INSERT INTO x VALUES " + c)
				if code(ea) != code(eb) {
					t.Fatalf("x: MySQL %v, FunDB %v", ea, eb)
				}
			}
			q = "ALTER TABLE t EXCHANGE PARTITION " + p + " WITH TABLE x"
			if write(fun[r.IntN(2)], my, q) {
				read("SELECT * FROM x", false)
			}
		} else {
			write(fun[r.IntN(2)], my, q)
		}
		again(fun[r.IntN(2)])
	}
	exec(t, my, "INSERT IGNORE INTO t VALUES (1,1,'a','2024-01-05')")
	exec(t, fun[0], "INSERT IGNORE INTO t VALUES (1,1,'a','2024-01-05')")
	again(fun[0])
	for range steps {
		switch n := r.IntN(100); {
		case n < 35:
			change(fun[r.IntN(2)], my)
		case n < 40: // a transaction
			c, err := fun[r.IntN(2)].Begin()
			if err != nil {
				t.Fatal(err)
			}
			m, err := my.Begin()
			if err != nil {
				t.Fatal(err)
			}
			for range 1 + r.IntN(4) {
				ps := "INSERT INTO t VALUES " + values()
				if r.IntN(2) == 0 {
					ps = "DELETE FROM t WHERE " + one()
				}
				if write(c, m, ps) {
					exec(t, c, strings.NewReplacer("INTO t ", "INTO u ", "FROM t ", "FROM u ").Replace(ps))
				}
				a, b := rows(t, m, "SELECT COUNT(*), SUM(a), MIN(d), MAX(d) FROM t"), rows(t, c, "SELECT COUNT(*), SUM(a), MIN(d), MAX(d) FROM t")
				if !slices.Equal(a, b) {
					t.Fatalf("in a transaction: MySQL %q, FunDB %q", a, b)
				}
			}
			if r.IntN(2) == 0 {
				err = errors.Join(c.Commit(), m.Commit())
			} else {
				err = errors.Join(c.Rollback(), m.Rollback())
			}
			if err != nil {
				t.Fatal(err)
			}
		case n < 47:
			define()
		case n < 53:
			p := strings.Join(parts2(parts(), r), ", ")
			read("SELECT * FROM t PARTITION ("+p+") WHERE "+where(), false)
			read("SELECT COUNT(*) FROM t PARTITION ("+p+")", false)
		default:
			w := where()
			switch r.IntN(12) {
			case 0, 1, 2, 3:
				read("SELECT * FROM t x WHERE "+w, true)
				pruned(w)
			case 4:
				read("SELECT * FROM t x WHERE "+w+" ORDER BY "+pick("a, b, c, d", "b DESC, a, c, d", "d, a, c, b", "d DESC, a DESC, c DESC, b DESC", "c, b, a, d")+pick("", " LIMIT 5", " LIMIT 3, 4"), true)
			case 5:
				read("SELECT "+pick("COUNT(*)", "MIN(a)", "MAX(d)", "MIN(b), MAX(b)", "MAX(LOWER(c))", "COUNT(DISTINCT b), SUM(a)")+" FROM t x"+pick("", " WHERE "+w), true)
			case 6:
				k := pick("a", "b", "LOWER(c)", "d", "a, LOWER(c)")
				read("SELECT "+k+", COUNT(*), MIN(d) FROM t x WHERE "+w+" GROUP BY "+k, true)
			case 7:
				read("SELECT x.a, x.b, y.c, y.d FROM t x JOIN t y ON "+pick("x.a = y.a", "x.b = y.b AND x.d = y.d", "y.d = x.d", "y.c = x.c AND y.a = x.a")+" WHERE x."+strings.TrimPrefix(pick("a < 20", "b = 3", "c = 'a'"), ""), true)
			case 8:
				read("SELECT DISTINCT "+pick("a", "b", "LOWER(c)", "b, LOWER(c)")+" FROM t x WHERE "+w, true)
			case 9:
				read("SELECT a, c FROM t x WHERE EXISTS (SELECT 1 FROM t y WHERE y.a = x.b) AND "+w, true)
			case 10:
				read("SELECT "+pick("a", "b", "d")+" FROM t x ORDER BY 1"+pick("", " DESC")+" LIMIT "+strconv.Itoa(1+r.IntN(9)), true)
			case 11:
				read("SELECT x.a, (SELECT MAX(y.d) FROM t y WHERE y.a = x.a) m FROM t x WHERE "+w, true)
			}
		}
	}
	read("SELECT * FROM t x", true)
	t.Logf("%d statements, %d of them with an error, %d result rows compared; the same partitions as MySQL %d times, more %d times, fewer %d times", statements, failed, compared, same, more, less)
}

// divided returns some of names.
func parts2(names []string, r *rand.Rand) (out []string) {
	for _, n := range names {
		if r.IntN(3) == 0 {
			out = append(out, n)
		}
	}
	if out == nil {
		out = names[:1]
	}
	return out
}

// TestPartitionsWithShapes checks that geometry is refused in tables with partitions as in MySQL, and works as in MariaDB.
func TestPartitionsWithShapes(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE plain (id INT PRIMARY KEY, p POINT NOT NULL)")
	exec(t, c, "CREATE TABLE divided (id INT PRIMARY KEY) PARTITION BY HASH (id) PARTITIONS 2")
	for _, q := range []string{"CREATE TABLE x (id INT PRIMARY KEY, p POINT) PARTITION BY HASH (id) PARTITIONS 2", "ALTER TABLE plain PARTITION BY HASH (id) PARTITIONS 2", "ALTER TABLE divided ADD g GEOMETRY"} {
		fails(t, c, 1178, q)
	}
	at, d := inMode(t, store.MariaDB)
	m := openAt(t, at, d, true)
	exec(t, m, "CREATE TABLE d (id INT PRIMARY KEY, p POINT NOT NULL) PARTITION BY HASH (id) PARTITIONS 3")
	exec(t, m, "INSERT INTO d VALUES (1, POINT(1, 2)), (2, POINT(3, 4)), (3, POINT(5, 6)), (4, POINT(7, 8))")
	want(t, m, []string{"2|POINT(3 4)", "3|POINT(5 6)"}, "SELECT id, ST_AsText(p) FROM d WHERE ST_Within(p, ST_GeomFromText('POLYGON((2 2,6 2,6 7,2 7,2 2))')) ORDER BY id")
	exec(t, m, "ALTER TABLE d PARTITION BY RANGE (id) (PARTITION a VALUES LESS THAN (3), PARTITION b VALUES LESS THAN MAXVALUE)")
	want(t, m, []string{"4|7"}, "SELECT id, ST_X(p) FROM d PARTITION (b) WHERE ST_X(p) > 6")
	fails(t, m, 1235, "ALTER TABLE d ADD SPATIAL INDEX (p)")
}
