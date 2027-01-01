package test

import (
	"fmt"
	"reflect"
	"slices"
	"strings"
	"testing"
)

// TestIncludeAgainstMySQL reads texts and included columns from indexes while rows change, and
// compares with MySQL, which reads the rows.
func TestIncludeAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_include"))
	my.SetMaxOpenConns(1)
	fun := session(t, open(t, true))
	r := randomForTest()
	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	text := func() string {
		return "'" + pick("", "a", "slug", "Zug", "é", "ß", "ss", "x ", "日本", "A-b_c") + pick("", "", "1", "2", "3", "É", " ") + pick("", "", "x", "Y") + "'"
	}
	orNull := func(s string) string {
		if r.IntN(8) == 0 {
			return "NULL"
		}
		return s
	}
	tables := []string{
		"id VARCHAR(30) PRIMARY KEY, s VARCHAR(40), b VARCHAR(40) COLLATE utf8mb4_bin, n INT, v VARBINARY(20), e ENUM('x','Y'), d DATETIME(3), KEY s (s, n)%s, KEY n (n)%s, KEY b (b, v)%s, KEY d (d)%s, KEY p (s(2), b)%s",
		"id INT PRIMARY KEY, s VARCHAR(40) COLLATE utf8mb4_0900_as_cs, b VARCHAR(40) COLLATE utf8mb4_0900_bin, n INT, v VARBINARY(20), e ENUM('x','Y'), d DATETIME(3), KEY s (s, n)%s, KEY n (n, e)%s, UNIQUE KEY b (b, v, id)%s, KEY d (d)%s, KEY p (s(2), b)%s",
		"id CHAR(20) COLLATE utf8mb4_bin, s CHAR(40), b VARCHAR(40), n INT NOT NULL, v BINARY(5), e ENUM('x','Y'), d DATETIME(3), PRIMARY KEY (n, id), KEY s (s, n)%s, KEY n (n)%s, KEY b (b, v)%s, KEY d (d)%s, KEY p (s(2), b)%s, UNIQUE KEY u (id, n, s)",
	}
	includes := []string{" INCLUDE (e, d, n)", "", " INCLUDE (`b`, v)", " INCLUDE NONE", " INCLUDE (id, s, b, n, v, e, d)", ""}
	only := 0
	for i, def := range tables {
		name := fmt.Sprintf("t%d", i)
		var mine, theirs []any
		for range 5 {
			mine, theirs = append(mine, pick(includes...)), append(theirs, "")
		}
		exec(t, my, "CREATE TABLE "+name+" ("+fmt.Sprintf(def, theirs...)+")")
		exec(t, fun, "CREATE TABLE "+name+" ("+fmt.Sprintf(def, mine...)+")"+pick("", " PARTITION BY KEY () PARTITIONS 3"))
		shown := rows(t, fun, "SHOW CREATE TABLE "+name)[0]
		// What is shown makes the same table.
		exec(t, fun, "RENAME TABLE "+name+" TO old")
		exec(t, fun, strings.SplitN(shown, "|", 2)[1])
		want(t, fun, []string{shown}, "SHOW CREATE TABLE "+name)
		exec(t, fun, "DROP TABLE old")
		value := func(col string) string {
			switch col {
			case "id":
				if i == 1 {
					return fmt.Sprint(r.IntN(300))
				}
				return text()
			case "n":
				if i == 2 {
					return fmt.Sprint(r.IntN(40))
				}
				return orNull(fmt.Sprint(r.IntN(40)))
			case "e":
				return orNull(pick("'x'", "'Y'"))
			case "d":
				return orNull(fmt.Sprintf("'2026-01-%02d 10:00:00.%d'", 1+r.IntN(28), r.IntN(1000)))
			case "v":
				return orNull(pick("'a'", "'A'", "X'00'", "X'00FF'", "'b '"))
			}
			return orNull(text())
		}
		cols := []string{"id", "s", "b", "n", "v", "e", "d"}
		change := func() {
			var q string
			switch r.IntN(6) {
			case 0:
				q = "DELETE FROM " + name + " WHERE n=" + value("n")
			case 1, 2:
				a, b := pick(cols[1:]...), pick(cols[1:]...)
				if q = "UPDATE IGNORE " + name + " SET " + a + "=" + value(a); a != b {
					q += ", " + b + "=" + value(b)
				}
				q += " WHERE " + pick("n="+value("n"), "s>"+text()+" AND n<9")
				if strings.Contains(q, "n=NULL,") || strings.Contains(q, "n=NULL WHERE") {
					return
				}
				q += " ORDER BY id, n, s, b"
			default:
				var list []string
				for range 1 + r.IntN(6) {
					var vals []string
					for _, c := range cols {
						vals = append(vals, value(c))
					}
					list = append(list, "("+strings.Join(vals, ",")+")")
				}
				q = pick("INSERT IGNORE", "REPLACE") + " INTO " + name + " (id,s,b,n,v,e,d) VALUES " + strings.Join(list, ",")
			}
			exec(t, my, q)
			exec(t, fun, q)
		}
		check := func() {
			for range 60 {
				var list []string
				for _, c := range cols {
					if r.IntN(3) == 0 {
						list = append(list, c)
					}
				}
				if list == nil {
					list = []string{"id"}
				}
				q := "SELECT " + strings.Join(list, ",") + " FROM " + name + " WHERE " +
					pick("n>"+value("n"), "s>="+text(), "s="+text(), "b="+text(), "b IS NULL", "n<20 AND s LIKE 'a%'", "s LIKE 'z%' AND BINARY s LIKE 'Z%'", "d>'2026-01-10'", "s<>b", "TRUE") + pick("", "", " ORDER BY s", " ORDER BY b", " ORDER BY d")
				// MySQL does not find 'ß2' as 'ss2' in an index of two characters.
				a, b := rows(t, my, strings.Replace(q, " WHERE ", " IGNORE INDEX (p) WHERE ", 1)), rows(t, fun, q)
				slices.Sort(a)
				slices.Sort(b)
				if !reflect.DeepEqual(a, b) {
					t.Fatalf("%s:\nMySQL %.1500q\nFunDB %.1500q\n%s", q, a, b, shown)
				}
				if strings.Contains(strings.Join(rows(t, fun, "EXPLAIN "+q), ""), "overing index") {
					only++
				}
			}
			if _, bad, err := checkTable(db, t.Name(), name); err != nil || len(bad) > 0 {
				t.Fatal(err, bad)
			}
		}
		for range 150 {
			change()
		}
		check()
		for _, q := range []string{"ALTER TABLE " + name + " ADD x INT FIRST", "CREATE INDEX later ON " + name + " (b) INCLUDE (x, s)", "ALTER TABLE " + name + " DROP COLUMN x",
			"ALTER TABLE " + name + " FORCE", "ALTER TABLE " + name + " MODIFY b VARCHAR(50) COLLATE utf8mb4_0900_ai_ci", "ALTER TABLE " + name + " RENAME COLUMN e TO f, RENAME COLUMN f TO e"} {
			if strings.Contains(q, "MODIFY b") && i == 1 || strings.Contains(q, "RENAME") {
				continue
			}
			exec(t, fun, q)
			if strings.Contains(q, "MODIFY b") {
				exec(t, my, q)
			} else if strings.Contains(q, "later") {
				exec(t, my, "CREATE INDEX later ON "+name+" (b)")
			}
			for range 30 {
				change()
			}
			check()
		}
	}
	if t.Log(only, "queries read only an index"); only < 50 {
		t.Error("too few queries read only an index")
	}
}

// TestIncludeDefinitions is about what can be said, and what is shown.
func TestIncludeDefinitions(t *testing.T) {
	c := session(t, open(t, true))
	exec(t, c, "CREATE TABLE t (id VARCHAR(20) PRIMARY KEY, a VARCHAR(20), b INT, `c``d` VARCHAR(20), e TEXT, g INT AS (b+1), KEY a (a) INCLUDE (b, `c``d`) COMMENT 'x', UNIQUE KEY b (b) /*F! INCLUDE (a) */, KEY plain (a))")
	shown := rows(t, c, "SHOW CREATE TABLE t")[0]
	for _, part := range []string{"KEY `a` (`a`) /*F! INCLUDE (`b`,`c``d`) */ COMMENT 'x'", "UNIQUE KEY `b` (`b`) /*F! INCLUDE (`a`) */,", "KEY `plain` (`a`)\n"} {
		if !strings.Contains(shown, part) {
			t.Errorf("%q is not in %s", part, shown)
		}
	}
	usesIndex := func(yes bool, q string) {
		t.Helper()
		if plan := strings.Join(rows(t, c, "EXPLAIN "+q), "\n"); strings.Contains(plan, "overing index") != yes {
			t.Errorf("%s: %s", q, plan)
		}
	}
	exec(t, c, "INSERT INTO t (id, a, b, `c``d`, e) VALUES ('Key', 'Zug', 1, 'D', 'long'), ('k2', 'low', 2, NULL, NULL)")
	usesIndex(true, "SELECT id, a, b, `c``d` FROM t WHERE a='zug'")
	want(t, c, []string{"Key|Zug|1|D"}, "SELECT id, a, b, `c``d` FROM t WHERE a='zug'")
	usesIndex(true, "SELECT id, a FROM t WHERE b=1")
	exec(t, c, "CREATE TABLE plain (id VARCHAR(20) PRIMARY KEY, a VARCHAR(20), b INT, KEY (a))")
	exec(t, c, "INSERT INTO plain SELECT value, value, 1 FROM (WITH RECURSIVE n AS (SELECT 1 value UNION ALL SELECT value+1 FROM n WHERE value<200) SELECT * FROM n) n")
	usesIndex(true, "SELECT id, a FROM plain WHERE a='zug'")
	usesIndex(false, "SELECT id, b FROM plain WHERE a='zug'")
	usesIndex(false, "SELECT e FROM t WHERE a='zug'")
	exec(t, c, "UPDATE t SET `c``d`='New' WHERE id='key'")
	want(t, c, []string{"New"}, "SELECT `c``d` FROM t WHERE a='zug'")
	exec(t, c, "ALTER TABLE t DROP COLUMN `c``d`")
	want(t, c, []string{"Key|Zug|1"}, "SELECT id, a, b FROM t WHERE a='zug'")
	if s := rows(t, c, "SHOW CREATE TABLE t")[0]; !strings.Contains(s, "INCLUDE (`b`) */") {
		t.Error(s)
	}
	exec(t, c, "SET fundb_index_texts = OFF")
	exec(t, c, "CREATE INDEX bare ON t (a)")
	exec(t, c, "SET fundb_index_texts = DEFAULT")
	exec(t, c, "ALTER TABLE t ADD KEY none (a) INCLUDE NONE, ADD KEY num (b) INCLUDE NONE")
	exec(t, c, "ALTER TABLE t DROP KEY a, DROP KEY plain")
	usesIndex(false, "SELECT a FROM t WHERE a='zug'")
	exec(t, c, "ALTER TABLE t FORCE")
	usesIndex(false, "SELECT a FROM t WHERE a='zug'")
	exec(t, c, "CREATE TABLE same LIKE t")
	if a, b := rows(t, c, "SHOW CREATE TABLE t")[0], rows(t, c, "SHOW CREATE TABLE same")[0]; a[1:] != strings.Replace(b[4:], "`same`", "`t`", 1) || strings.Count(a, "INCLUDE NONE") != 3 {
		t.Error(a, b)
	}
	for q, code := range map[string]uint16{
		"ALTER TABLE t DROP KEY bare, DROP KEY none, MODIFY a TEXT": 1221, "ALTER TABLE t DROP KEY b, MODIFY a INT AS (b+1) STORED, ADD KEY w (b) INCLUDE (a)": 1235,
		"CREATE INDEX x ON t (a) INCLUDE (none_such)": 1072, "CREATE INDEX x ON t (a) INCLUDE (b, b)": 1060, "CREATE INDEX x ON t (a) INCLUDE (e)": 1221,
		"CREATE INDEX x ON t (a) INCLUDE (g)": 1235, "CREATE TABLE u (a INT, b INT, PRIMARY KEY (a) INCLUDE (b))": 1221, "CREATE INDEX x ON t (a) INCLUDE ()": 1064,
		"CREATE FULLTEXT INDEX x ON t (a) INCLUDE (b)": 1221} {
		fails(t, c, code, q)
	}
}

// TestIncludeElsewhere goes through the other ways to make and change tables.
func TestIncludeElsewhere(t *testing.T) {
	c := session(t, open(t, true))
	covered := func(q string, result ...string) {
		t.Helper()
		if plan := strings.Join(rows(t, c, "EXPLAIN "+q), "\n"); !strings.Contains(plan, "overing index") {
			t.Errorf("%s: %s", q, plan)
		}
		want(t, c, result, q)
	}
	// Partitions: changes inside, a move between them, and an exchange.
	exec(t, c, "CREATE TABLE p (id INT, a VARCHAR(20), b INT, PRIMARY KEY (id), KEY a (a) INCLUDE (b)) PARTITION BY RANGE (id) (PARTITION p0 VALUES LESS THAN (1000), PARTITION p1 VALUES LESS THAN MAXVALUE)")
	exec(t, c, "INSERT INTO p SELECT value, CONCAT('Name', value), 1 FROM (WITH RECURSIVE n AS (SELECT 1 value UNION ALL SELECT value+1 FROM n WHERE value<300) SELECT * FROM n) n")
	exec(t, c, "UPDATE p SET id=2000, b=7 WHERE id=5")
	covered("SELECT id, a, b FROM p WHERE a='name5'", "2000|Name5|7")
	exec(t, c, "CREATE TABLE x LIKE p")
	exec(t, c, "ALTER TABLE x REMOVE PARTITIONING")
	exec(t, c, "INSERT INTO x VALUES (3000, 'Other', 9)")
	exec(t, c, "ALTER TABLE p EXCHANGE PARTITION p1 WITH TABLE x")
	covered("SELECT id, a, b FROM p WHERE a='other'", "3000|Other|9")
	covered("SELECT id, a, b FROM x WHERE a='name5'", "2000|Name5|7")
	exec(t, c, "ALTER TABLE x DROP KEY a, ADD KEY a (a)")
	fails(t, c, 1736, "ALTER TABLE p EXCHANGE PARTITION p1 WITH TABLE x")
	exec(t, c, "ALTER TABLE p REORGANIZE PARTITION p0 INTO (PARTITION a VALUES LESS THAN (100), PARTITION b VALUES LESS THAN (1000))")
	covered("SELECT id, a, b FROM p WHERE a='name200'", "200|Name200|1")

	// A temporary table, and changes that the transaction itself reads.
	exec(t, c, "CREATE TEMPORARY TABLE tmp (id INT PRIMARY KEY, a VARCHAR(20), b INT, KEY a (a) INCLUDE (b))")
	exec(t, c, "INSERT INTO tmp SELECT id, a, b FROM p")
	exec(t, c, "UPDATE tmp SET b=8, a='NEW' WHERE id=7")
	covered("SELECT a, b FROM tmp WHERE a='new'", "NEW|8")
	exec(t, c, "BEGIN")
	exec(t, c, "UPDATE p SET b=8, a='NEW' WHERE id=7")
	covered("SELECT a, b FROM p WHERE a='new'", "NEW|8")
	exec(t, c, "ROLLBACK")
	covered("SELECT a, b FROM p WHERE a='name7'", "Name7|1")

	// Old versions of rows.
	exec(t, c, "CREATE TABLE v (id INT PRIMARY KEY, a VARCHAR(20), b INT, KEY a (a) INCLUDE (b)) WITH SYSTEM VERSIONING")
	exec(t, c, "INSERT INTO v SELECT id, a, b FROM p")
	exec(t, c, "UPDATE v SET b=2, a='NAME9' WHERE id=9")
	covered("SELECT a, b FROM v WHERE a='name9'", "NAME9|2")
	want(t, c, []string{"NAME9|2", "Name9|1"}, "SELECT a, b FROM v FOR SYSTEM_TIME ALL WHERE a='name9' ORDER BY b DESC")

	// Foreign keys change rows without a statement of their own.
	exec(t, c, "CREATE TABLE parent (id VARCHAR(20) PRIMARY KEY)")
	exec(t, c, "CREATE TABLE child (id INT PRIMARY KEY, p VARCHAR(20), b INT, KEY p (p) INCLUDE (b), KEY b (b) INCLUDE (p), FOREIGN KEY (p) REFERENCES parent (id) ON UPDATE CASCADE ON DELETE SET NULL)")
	exec(t, c, "INSERT INTO parent VALUES ('One'), ('Two')")
	exec(t, c, "INSERT INTO child SELECT id, IF(id=3, 'One', 'Two'), id FROM p WHERE id<300")
	exec(t, c, "UPDATE parent SET id='ONE' WHERE id='one'")
	covered("SELECT p FROM child WHERE b=3", "ONE")
	exec(t, c, "DELETE FROM parent WHERE id='one'")
	covered("SELECT p FROM child WHERE b=3", "NULL")
	for _, table := range []string{"p", "x", "v", "child"} {
		if _, bad, err := checkTable(db, t.Name(), table); err != nil || len(bad) > 0 {
			t.Error(table, err, bad)
		}
	}
}
