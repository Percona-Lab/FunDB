package test

import (
	"database/sql"
	"fmt"
	mrand "math/rand/v2"
	"os"
	"reflect"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
)

func randomForTest() *mrand.Rand {
	seed, _ := strconv.Atoi(os.Getenv("FUNDB_TEST_SEED"))
	return mrand.New(mrand.NewPCG(11, uint64(seed)))
}

// TestWideRowsAgainstMySQL makes random changes to rows whose values are kept with the key,
// apart from it, or in several parts, and compares all ways to read them.
func TestWideRowsAgainstMySQL(t *testing.T) {
	for _, kind := range []struct{ name, columns, options string }{
		{"plain", "id INT PRIMARY KEY", ""},
		{"text key", "id VARCHAR(20) PRIMARY KEY", ""},
		{"partitions", "id INT PRIMARY KEY", " PARTITION BY HASH (id) PARTITIONS 3"},
		{"long transactions", "id INT PRIMARY KEY", ""},
		{"chosen", "id INT PRIMARY KEY", ""},
	} {
		t.Run(kind.name, func(t *testing.T) {
			my := mysqlForTest(t, scratch("fundb_wide"))
			my.SetMaxOpenConns(1)
			fun := open(t, true)
			fun.SetMaxOpenConns(1)
			if kind.name == "long transactions" {
				exec(t, fun, "SET GLOBAL fundb_long_transactions = ON")
				defer exec(t, fun, "SET GLOBAL fundb_long_transactions = OFF")
			}
			r := randomForTest()
			pick := func(list ...string) string { return list[r.IntN(len(list))] }
			type runner interface {
				Exec(string, ...any) (sql.Result, error)
			}
			var m, f runner = my, fun
			both := func(q string) {
				t.Helper()
				a, err := m.Exec(q)
				b, err2 := f.Exec(q)
				if err != nil || err2 != nil {
					t.Fatalf("%.300s: MySQL %v, FunDB %v", q, err, err2)
				}
				x, _ := a.RowsAffected()
				if y, _ := b.RowsAffected(); x != y {
					t.Fatalf("%.300s: %d and %d rows", q, x, y)
				}
			}
			external, inline := "", ""
			if kind.name == "chosen" { // for MySQL these are comments
				external, inline = " /*F! STORAGE EXTERNAL */", " /*F! STORAGE INLINE */"
			}
			for _, x := range []string{"t", "u"} {
				both("CREATE TABLE " + x + " (" + kind.columns + ", n INT, k INT, j LONGTEXT" + inline + ", b LONGBLOB, s VARCHAR(3000)" + external + ", d JSON" + external + ", KEY (k))" + kind.options)
			}
			value := func() string {
				if r.IntN(6) == 0 {
					return "NULL"
				}
				size := []int{0, 10, 990, 1010, 2500, 7000, 7990, 8100, 20000, 89990, 90010, 200000}[r.IntN(12)]
				return fmt.Sprintf("REPEAT('%s', %d)", pick("a", "xy", "é", "0123456789"), size/10)
			}
			short := func() string { return "REPEAT('s', " + fmt.Sprint(r.IntN(3000)) + ")" }
			doc := func() string { return "JSON_OBJECT('a', " + fmt.Sprint(r.IntN(50)) + ", 'b', " + short() + ")" }
			row := func() string {
				return fmt.Sprintf("(%d,%d,%d,%s,%s,%s,%s)", r.IntN(60), r.IntN(9), r.IntN(8), value(), value(), short(), doc())
			}
			where := func() string {
				return pick("id="+fmt.Sprint(r.IntN(60)), "k="+fmt.Sprint(r.IntN(8)), "id IN (3,9,27,30,44)", "id>30", "k>5 AND n<5", "length(j)>8000", "d->>'$.a'<10")
			}
			look := func() {
				t.Helper()
				for range 2 {
					columns := pick("id, n", "id", "count(*)", "id, sha2(j,256)", "id, sha2(b,256), n", "id, length(s), sha2(d->>'$.b',256)", "id, sha2(concat_ws('|', n, k, j, hex(b), s, d),256)", "n, k")
					order := pick("", "", " ORDER BY id", " ORDER BY id DESC", " ORDER BY k, id", " ORDER BY id LIMIT 3")
					if columns == "count(*)" {
						order = ""
					}
					q := "SELECT " + columns + " FROM " + pick("t", "t FORCE INDEX (k)", "t") + " WHERE " + where() + order
					if r.IntN(6) == 0 {
						q += " FOR UPDATE"
					}
					if r.IntN(5) == 0 {
						q = "SELECT x.id, y.id, sha2(" + pick("x.j", "y.j", "y.s") + ",256) FROM t x JOIN u y ON y." + pick("id", "k") + "=x." + pick("id", "n") + " WHERE x." + pick("k=3", "id<9")
					}
					a, b := rowsIn(t, m, q), rowsIn(t, f, q)
					if !strings.Contains(q, "ORDER") {
						slices.Sort(a)
						slices.Sort(b)
					}
					if !reflect.DeepEqual(a, b) {
						t.Fatalf("%s:\nMySQL %q\nFunDB %q", q, a, b)
					}
				}
			}
			const names = " (id, n, k, j, b, s, d) VALUES "
			change := func() {
				t.Helper()
				x := pick("t", "t", "u")
				switch r.IntN(9) {
				case 0, 1:
					both("REPLACE INTO " + x + names + row() + "," + row())
				case 2:
					both("INSERT INTO " + x + names + row() + " ON DUPLICATE KEY UPDATE " + pick("n=n+1", "j="+value(), "d="+doc()))
				case 3:
					both("INSERT IGNORE INTO " + x + names + row() + "," + row())
				case 4:
					both("UPDATE " + x + " SET n=n+1 WHERE " + where())
				case 5:
					both("UPDATE " + x + " SET " + pick("j=", "b=") + value() + " WHERE " + where())
				case 6:
					both("UPDATE " + x + " SET k=k+1, s=" + short() + " WHERE " + where())
				case 7:
					both("DELETE FROM " + x + " WHERE id=" + fmt.Sprint(r.IntN(60)))
				default:
					both("UPDATE t JOIN u ON u.id=t.id SET t.j=u.j, u.b=t.b WHERE t.k=" + fmt.Sprint(r.IntN(8)))
				}
			}
			for i := range 200 {
				if r.IntN(3) > 0 {
					change()
					look()
					continue
				}
				one, err := my.Begin()
				if err != nil {
					t.Fatal(err)
				}
				two, err := fun.Begin()
				if err != nil {
					t.Fatal(err)
				}
				m, f = one, two
				change()
				both("SAVEPOINT s")
				change()
				look()
				change()
				if r.IntN(2) == 0 {
					both("ROLLBACK TO s")
				}
				look()
				change()
				end := (*sql.Tx).Commit
				if r.IntN(3) == 0 {
					end = (*sql.Tx).Rollback
				}
				if err := end(one); err != nil {
					t.Fatal(err)
				}
				if err := end(two); err != nil {
					t.Fatal(err)
				}
				m, f = my, fun
				look()
				if i%10 == 0 {
					both(pick("ALTER TABLE t ADD KEY (s(20))", fmt.Sprintf("ALTER TABLE u ADD x%d INT DEFAULT 5, DROP KEY k, ADD KEY k (k, n)", i), "ALTER TABLE t MODIFY j LONGTEXT /*F! STORAGE "+pick("EXTERNAL", "INLINE", "DEFAULT")+" */", "ALTER TABLE t MODIFY n BIGINT", "CREATE TABLE v"+fmt.Sprint(i)+" SELECT id, j, n FROM t"))
				}
			}
			if a, b := rows(t, my, "SELECT * FROM t ORDER BY id"), rows(t, fun, "SELECT * FROM t ORDER BY id"); !reflect.DeepEqual(a, b) {
				t.Error("the tables differ")
			}
		})
	}
}

func rowsIn(t *testing.T, c interface {
	Exec(string, ...any) (sql.Result, error)
}, q string) []string {
	t.Helper()
	r, err := c.(interface {
		Query(string, ...any) (*sql.Rows, error)
	}).Query(q)
	if err != nil {
		t.Fatal(q, err)
	}
	defer r.Close()
	names, _ := r.Columns()
	var out []string
	for r.Next() {
		vals := make([]sql.NullString, len(names))
		to := make([]any, len(names))
		for i := range vals {
			to[i] = &vals[i]
		}
		if err := r.Scan(to...); err != nil {
			t.Fatal(err)
		}
		out = append(out, fmt.Sprint(vals))
	}
	if err := r.Err(); err != nil {
		t.Fatal(q, err)
	}
	return out
}

// TestAnyOfAgainstMySQL compares random queries and changes whose OR can use a different
// index for each part.
func TestAnyOfAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_any"))
	my.SetMaxOpenConns(1)
	fun := open(t, true)
	fun.SetMaxOpenConns(1)
	r := randomForTest()
	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	both := func(q string) {
		t.Helper()
		exec(t, my, q)
		exec(t, fun, q)
	}
	for i, n := range []int{5000, 700, 60, 3000} {
		keys := []string{"PRIMARY KEY (id)", "PRIMARY KEY (id)", "PRIMARY KEY (a, id)", "KEY (id)"}[i] // the last one without a primary key
		q := fmt.Sprintf("CREATE TABLE t%d (id INT NOT NULL, a INT NOT NULL, b INT, c INT, s VARCHAR(10), %s, KEY b (b), KEY c (c, a), KEY s (s), KEY a (a))", i, keys)
		if i == 3 {
			q += " PARTITION BY HASH (a) PARTITIONS 4"
		}
		both(q)
		var vals []string
		for id := range n {
			orNull := func(v string) string {
				if r.IntN(9) == 0 {
					return "NULL"
				}
				return v
			}
			vals = append(vals, fmt.Sprintf("(%d,%d,%s,%s,%s)", id, r.IntN(n), orNull(fmt.Sprint(r.IntN(n))), orNull(fmt.Sprint(r.IntN(n/3))), orNull("'"+pick("x", "X", "é", "e", "")+fmt.Sprint(r.IntN(n/2))+"'")))
		}
		both(fmt.Sprintf("INSERT INTO t%d VALUES %s", i, strings.Join(vals, ",")))
		both(fmt.Sprintf("ANALYZE TABLE t%d", i))
	}
	number := func() string { return fmt.Sprint(r.IntN(800)) }
	alone := func(x string) string {
		return pick(x+".id="+number(), x+".b="+number(), x+".c="+number(), x+".c="+number()+" AND "+x+".a>"+number(), x+".s='X"+number()+"'",
			x+".id IN ("+number()+","+number()+","+number()+")", x+".b IS NULL AND "+x+".c="+number(), x+".a BETWEEN 10 AND 20", x+".id<4", x+".b<=>NULL AND "+x+".id<90", x+".b>'"+number()+"' AND "+x+".a=5")
	}
	pair := func(x, y string) string {
		return x + "." + pick("id", "b", "c", "a") + "=" + y + "." + pick("id", "b", "c", "a") + pick("", "", " AND "+alone(x))
	}
	anyOf := func(one func() string) string {
		list := []string{one(), one()}
		for r.IntN(3) == 0 {
			list = append(list, one())
		}
		return "((" + strings.Join(list, ") OR (") + "))"
	}
	merged := 0
	for i := range 400 {
		x, y := fmt.Sprintf("t%d", r.IntN(4)), fmt.Sprintf("t%d", 1+r.IntN(2))
		single := anyOf(func() string { return alone("o") })
		joined := anyOf(func() string { return pick(pair("p", "o"), pair("p", "o"), alone("p")) })
		if r.IntN(4) == 0 {
			single += pick(" AND o.a>50", " AND o.id<>7", " AND o.c IS NOT NULL", " AND "+anyOf(func() string { return alone("o") }))
		}
		var q string
		switch r.IntN(8) {
		case 0, 1:
			q = "SELECT * FROM " + x + " o WHERE " + single
		case 2:
			q = "SELECT COUNT(*), SUM(o.a), MAX(o.id) FROM " + x + " o WHERE " + single
		case 3:
			q = "SELECT o.id, o.a FROM " + x + " o WHERE " + single + " ORDER BY " + pick("o.id, o.a", "o.a DESC, o.id") + " LIMIT 5"
		case 4:
			q = "SELECT o.id, p.id, p.s FROM " + y + " o LEFT JOIN " + x + " p ON " + joined + " WHERE o.id<60"
		case 5:
			q = "SELECT o.id, p.id, p.c FROM " + y + " o JOIN " + x + " p ON p." + pick("id", "b") + "=o.id WHERE (o.id=" + number() + " OR p.c=" + number() + pick("", " OR p.id="+number()) + ")"
		case 6:
			q = "SELECT o.id FROM " + y + " o WHERE o.id<60 AND " + pick("", "NOT ") + "EXISTS (SELECT 1 FROM " + x + " p WHERE " + joined + ")"
		default:
			q = "SELECT o.id, p.id FROM " + y + " o JOIN " + x + " p ON " + joined + " WHERE o.id<80"
		}
		a, b := rows(t, my, q), rows(t, fun, q)
		slices.Sort(a)
		slices.Sort(b)
		if !reflect.DeepEqual(a, b) {
			t.Fatalf("%s:\nMySQL %.2000q\nFunDB %.2000q\n%s", q, a, b, strings.Join(rows(t, fun, "EXPLAIN FORMAT=TREE "+q), "\n"))
		}
		for _, l := range rows(t, fun, "EXPLAIN FORMAT=TREE "+q) {
			if strings.Contains(l, "Index lookups on") {
				merged++
			}
		}
		if i%5 > 0 {
			continue
		}
		for _, q := range []string{
			"DELETE o FROM " + x + " o WHERE " + single,
			"UPDATE " + x + " o SET o.b=o.b+1, o.c=o.id WHERE " + single,
			"DELETE p FROM " + x + " p JOIN t2 o ON " + joined + " WHERE o.id<20",
			"SELECT o.id FROM " + x + " o WHERE " + single + " FOR UPDATE",
		} {
			var sums [2][]string
			for i, d := range []*sql.DB{my, fun} {
				tx, err := d.Begin()
				if err != nil {
					t.Fatal(err)
				}
				if _, err := tx.Exec(q); err != nil {
					t.Fatal(q, err)
				}
				sums[i] = rowsIn(t, tx, "SELECT COUNT(*), SUM(a), SUM(b), SUM(c), SUM(id) FROM "+x)
				end := tx.Rollback
				if r := i*0 + len(q); r%3 == 0 && !strings.Contains(q, "DELETE p") {
					end = tx.Commit
				}
				if err := end(); err != nil {
					t.Fatal(err)
				}
			}
			if !reflect.DeepEqual(sums[0], sums[1]) {
				t.Fatalf("%s: MySQL %q, FunDB %q", q, sums[0], sums[1])
			}
		}
	}
	t.Log(merged, "of the queries read several indexes")
	if merged < 40 {
		t.Error("too few queries read several indexes")
	}
}

// TestNestedConditionsAgainstMySQL compares joins with conditions that contain subqueries on
// some of the tables, which are checked before the others are read if that is fewer rows.
func TestNestedConditionsAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_nested"))
	my.SetMaxOpenConns(1)
	fun := open(t, true)
	fun.SetMaxOpenConns(1)
	r := randomForTest()
	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	both := func(q string) {
		t.Helper()
		exec(t, my, q)
		exec(t, fun, q)
	}
	for i, n := range []int{4000, 1500, 200} {
		both(fmt.Sprintf("CREATE TABLE t%d (id INT NOT NULL PRIMARY KEY, a INT, b INT, KEY a (a), KEY b (b, a))", i))
		var vals []string
		for id := range n {
			a, b := fmt.Sprint(r.IntN(n/3)), fmt.Sprint(r.IntN(400))
			if r.IntN(12) == 0 {
				a = "NULL"
			}
			vals = append(vals, fmt.Sprintf("(%d,%s,%s)", id, a, b))
		}
		both(fmt.Sprintf("INSERT INTO t%d VALUES %s", i, strings.Join(vals, ",")))
		both(fmt.Sprintf("ANALYZE TABLE t%d", i))
	}
	table := func() string { return fmt.Sprintf("t%d", r.IntN(3)) }
	about := func(x, y string) string { // y may be the same
		return pick(
			"NOT EXISTS (SELECT 1 FROM "+table()+" s WHERE s.a="+x+".id AND s.b<>"+y+".b)",
			"EXISTS (SELECT 1 FROM "+table()+" s WHERE s.a="+x+".a AND s.id>"+y+".id)",
			"(SELECT MAX(s.b) FROM "+table()+" s WHERE s.a="+x+".a)>"+fmt.Sprint(r.IntN(400)),
			"(SELECT COUNT(*) FROM "+table()+" s WHERE s.a="+x+".id)="+pick("0", "1", "3"),
			"("+x+".id<9 OR "+y+".a NOT IN (SELECT s.b FROM "+table()+" s WHERE s.a="+x+".b AND s.b IS NOT NULL))",
			"(SELECT s.id FROM "+table()+" s WHERE s.a="+x+".a ORDER BY s.id LIMIT 1) IS NULL")
	}
	nested := regexp.MustCompile(`Filter: .*\(select #`)
	early := 0
	for range 300 {
		names := []string{"o", "p", "q"}[:2+r.IntN(2)]
		one := func() string { return names[r.IntN(len(names))] }
		from := table() + " o"
		for i, x := range names[1:] {
			from += pick(" JOIN ", " JOIN ", " LEFT JOIN ") + table() + " " + x + " ON " + x + "." + pick("a", "b", "id") + "=" + names[r.IntN(i+1)] + "." + pick("id", "a", "b")
			if r.IntN(5) == 0 {
				from += " AND " + about(x, x)
			}
		}
		first := one()
		where := " WHERE " + about(first, pick(first, first, one()))
		if r.IntN(3) == 0 {
			where += " AND " + about(one(), one())
		}
		if r.IntN(2) == 0 {
			where += " AND " + one() + ".b" + pick("<", ">") + fmt.Sprint(r.IntN(400))
		}
		ids := strings.Join(names, ".id, ") + ".id"
		var q string
		switch r.IntN(4) {
		case 0:
			q = "SELECT COUNT(*), SUM(o.b), MIN(p.id) FROM " + from + where
		case 1:
			q = "SELECT " + ids + " FROM " + from + where + " ORDER BY " + ids + " LIMIT 7"
		case 2:
			q = "SELECT o.b, COUNT(*), MAX(p.a) FROM " + from + where + " GROUP BY o.b"
		default:
			q = "SELECT " + ids + ", (SELECT MIN(s.b) FROM t2 s WHERE s.a=o.a) FROM " + from + " AND o.id<300" + where
			if strings.Contains(from, "LEFT") {
				q = "SELECT " + ids + " FROM " + from + where + " AND o.id<300"
			}
		}
		a, b := rows(t, my, q), rows(t, fun, q)
		slices.Sort(a)
		slices.Sort(b)
		plan := rows(t, fun, "EXPLAIN FORMAT=TREE "+q)
		if !reflect.DeepEqual(a, b) {
			t.Fatalf("%s:\nMySQL %.2000q\nFunDB %.2000q\n%s", q, a, b, strings.Join(plan, "\n"))
		}
		_, below, _ := strings.Cut(strings.Join(plan, "\n"), " join")
		if nested.MatchString(below) {
			early++
		}
	}
	both("CREATE TABLE d AS SELECT * FROM t0")
	both("DELETE d FROM d JOIN t1 ON t1.a=d.a WHERE NOT EXISTS (SELECT 1 FROM t2 s WHERE s.a=d.id)")
	both("UPDATE d JOIN t1 ON t1.b=d.b SET d.a=-1 WHERE EXISTS (SELECT 1 FROM t2 s WHERE s.a=d.id AND s.b>d.b)")
	sums := "SELECT COUNT(*), SUM(id), SUM(a), SUM(b) FROM d"
	want(t, fun, rows(t, my, sums), sums)
	if t.Log(early, "of the queries check a subquery before a join"); early < 40 {
		t.Error("too few queries check a subquery before a join")
	}
}

// TestColumnStorage is about the option that tells where a column is stored.
func TestColumnStorage(t *testing.T) {
	c := session(t, open(t, true))
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a VARCHAR(500) NOT NULL STORAGE EXTERNAL COMMENT 'x', b BLOB COLUMN_FORMAT COMPRESSED STORAGE INLINE, d JSON STORAGE DISK, e TEXT STORAGE DEFAULT)")
	shown := rows(t, c, "SHOW CREATE TABLE t")[0]
	for _, part := range []string{"`a` varchar(500) NOT NULL /*F! STORAGE EXTERNAL */ COMMENT 'x',", "/*F! STORAGE INLINE */,\n  `d` json DEFAULT NULL,\n  `e` text,\n"} {
		if !strings.Contains(shown, strings.ReplaceAll(part, "\\n", "\n")) {
			t.Errorf("%q is not in %s", part, shown)
		}
	}
	exec(t, c, "RENAME TABLE t TO old")
	exec(t, c, strings.SplitN(shown, "|", 2)[1])
	want(t, c, []string{shown}, "SHOW CREATE TABLE t")
	fails(t, c, 1221, "CREATE TABLE u (id INT PRIMARY KEY, n INT STORAGE EXTERNAL)")
	exec(t, c, "INSERT INTO t VALUES (1, REPEAT('a', 400), REPEAT('b', 60000), '[1]', 'e'), (2, 'short', NULL, NULL, NULL)")
	read := func(q string) (n int) {
		t.Helper()
		for _, l := range rows(t, c, "EXPLAIN ANALYZE "+q) {
			if _, rest, found := strings.Cut(l, "bytes_read="); found {
				fmt.Sscan(rest, &n)
			}
		}
		return n
	}
	if small, all := read("SELECT id, e FROM t"), read("SELECT id, a FROM t"); small > 300 || all < small+400 {
		t.Errorf("%d bytes read without the external column and %d with it", small, all)
	}
	exec(t, c, "ALTER TABLE t MODIFY a VARCHAR(500) NOT NULL")
	if n := read("SELECT id, e FROM t"); n < 400 {
		t.Errorf("%d bytes read, though the column is in the row again", n)
	}
	want(t, c, []string{"1|400|60000", "2|5|NULL"}, "SELECT id, LENGTH(a), LENGTH(b) FROM t ORDER BY id")
}
