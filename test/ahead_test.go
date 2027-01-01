package test

import (
	"database/sql"
	"fmt"
	"reflect"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
)

// TestJoinsAgainstMySQL compares random joins whose rows are asked for ahead, and which change to
// reading a table once while they run.
func TestJoinsAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_ahead"))
	my.SetMaxOpenConns(1)
	fun := open(t, true)
	fun.SetMaxOpenConns(1)
	both := func(q string) {
		t.Helper()
		exec(t, my, q)
		exec(t, fun, q)
	}
	r := randomForTest()
	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	sizes := map[string]int{"o": 900, "few": 3, "b": 2500, "w": 400}
	names := []string{"o", "few", "b", "w"}
	for _, x := range names {
		both("CREATE TABLE " + x + " (id INT PRIMARY KEY, k INT, n INT, u INT, s VARCHAR(40), v TEXT, KEY (k), KEY (n, u), UNIQUE KEY (u))")
		for from := 0; from < sizes[x]; from += 300 {
			var rows []string
			for i := from; i < min(from+300, sizes[x]); i++ {
				wide := 5
				if x == "w" {
					wide = 40 + i%7*300
				}
				k, n := fmt.Sprint(r.IntN(600)), fmt.Sprint(r.IntN(40))
				if r.IntN(12) == 0 {
					k = "NULL"
				}
				rows = append(rows, fmt.Sprintf("(%d,%s,%s,%d,'t%d',REPEAT('%d',%d))", i*2, k, n, i*3, i%50, i%10, wide))
			}
			both("INSERT INTO " + x + " VALUES " + strings.Join(rows, ","))
		}
	}
	both("ANALYZE TABLE o, few, b, w")
	type runner interface {
		Exec(string, ...any) (sql.Result, error)
	}
	look := func(m, f runner) {
		t.Helper()
		x, y, z := pick(names...), pick(names...), pick(names...)
		on := func(a, b string) string {
			return pick(a+".id="+b+".id", a+".k="+b+".k", a+".n="+b+".id", a+".k="+b+".u", a+".n="+b+".n AND "+a+".u="+b+".u", a+".s="+b+".s AND "+a+".k="+b+".k",
				"("+a+".id="+b+".k OR "+a+".u="+b+".k)")
		}
		q := "SELECT " + pick("x.id, y.id", "x.id, y.id, y.v", "x.id, y.s, sha2(y.v,256)", "x.id, y.k, y.id") + " FROM " + x + " x " + pick("JOIN ", "LEFT JOIN ") + y + " y ON " + on("y", "x") +
			pick("", " AND y.n<30", " AND y.v>'3'")
		if r.IntN(3) == 0 {
			q = strings.Replace(q, " FROM", ", z.id, z.v FROM", 1) + " " + pick("JOIN ", "LEFT JOIN ") + z + " z ON " + on("z", pick("x", "y"))
		}
		q += pick("", " WHERE x.id<400", " WHERE x.n=7", " WHERE x.k IN (3,9,27,30,44,81,205)", " WHERE x.v LIKE '%3'")
		sorted := r.IntN(2) == 0
		if sorted {
			q += " ORDER BY x.id" + pick("", " DESC") + ", y.id"
			if strings.Contains(q, "z.id") {
				q += ", z.id"
			}
			q += pick("", " LIMIT 1", " LIMIT 7", " LIMIT 60 OFFSET 30", " LIMIT 900")
		}
		if r.IntN(8) == 0 {
			q += " FOR UPDATE"
		}
		a, b := rowsIn(t, m, q), rowsIn(t, f, q)
		if !sorted {
			slices.Sort(a)
			slices.Sort(b)
		}
		if !reflect.DeepEqual(a, b) {
			t.Fatalf("%s: %d and %d rows\nMySQL %.1000q\nFunDB %.1000q", q, len(a), len(b), a, b)
		}
		if r.IntN(3) == 0 { // whether there is anything does not depend on the order
			q = "SELECT 1 FROM " + x + " x LEFT JOIN " + y + " y ON " + on("y", "x") + " WHERE y.id IS NULL AND x.v>'" + pick("2", "9") + "' LIMIT 1"
			if a, b := rowsIn(t, m, q), rowsIn(t, f, q); !reflect.DeepEqual(a, b) {
				t.Fatalf("%s:\nMySQL %q\nFunDB %q", q, a, b)
			}
		}
	}
	for range 400 {
		look(my, fun)
	}
	// Rows that the transaction itself has changed count, too.
	for range 6 {
		one, err := my.Begin()
		if err != nil {
			t.Fatal(err)
		}
		two, err := fun.Begin()
		if err != nil {
			t.Fatal(err)
		}
		for range 8 {
			x := pick(names...)
			q := pick("UPDATE "+x+" SET k=k+1 WHERE n="+fmt.Sprint(r.IntN(40)), "DELETE FROM "+x+" WHERE k="+fmt.Sprint(r.IntN(600)), "UPDATE "+x+" SET v=REPEAT('8',300) WHERE id<60")
			for _, c := range []runner{one, two} {
				if _, err := c.Exec(q); err != nil {
					t.Fatal(q, err)
				}
			}
			look(one, two)
		}
		if one.Rollback() != nil || two.Rollback() != nil {
			t.Fatal("no rollback")
		}
	}
}

// TestSmallTableReadOnce checks that a statement with LIMIT does not look up the same few rows
// again and again.
func TestSmallTableReadOnce(t *testing.T) {
	db := open(t, true)
	exec(t, db, "CREATE TABLE person (id INT PRIMARY KEY, name VARCHAR(20))")
	exec(t, db, "INSERT INTO person VALUES (1,'a'),(2,'b')")
	exec(t, db, "CREATE TABLE trip (id INT PRIMARY KEY, person_id INT, n INT)")
	exec(t, db, "INSERT INTO trip WITH RECURSIVE s AS (SELECT 1 i UNION ALL SELECT i+1 FROM s WHERE i<500) SELECT i, 1+i%2, i FROM s")
	exec(t, db, "ANALYZE TABLE person, trip")
	asked := regexp.MustCompile(`Statement: .*requests=(\d+)`)
	for _, join := range []string{"JOIN", "LEFT JOIN"} {
		q := "SELECT t.id FROM trip t " + join + " person p ON p.id=t.person_id WHERE t.n+length(p.name)>100000 ORDER BY t.id LIMIT 1"
		if got := rowsIn(t, db, q); len(got) != 0 {
			t.Fatal(got)
		}
		plan := strings.Join(rowsIn(t, db, "EXPLAIN ANALYZE "+q), "\n")
		m := asked.FindStringSubmatch(plan)
		if m == nil {
			t.Fatal(plan)
		}
		if n, _ := strconv.Atoi(m[1]); n > 50 {
			t.Errorf("%s: %d requests\n%s", join, n, plan)
		}
	}
}

// TestNoLateChange checks that a join whose number of rows is known does not change to reading the
// table once: that would be when it is nearly done.
func TestNoLateChange(t *testing.T) {
	db := open(t, true)
	exec(t, db, "CREATE TABLE town (id INT PRIMARY KEY, name VARCHAR(300))")
	exec(t, db, "INSERT INTO town WITH RECURSIVE s AS (SELECT 1 i UNION ALL SELECT i+1 FROM s WHERE i<1000) SELECT i, repeat('x',250) FROM s")
	exec(t, db, "INSERT INTO town SELECT id+1000, name FROM town")
	exec(t, db, "CREATE TABLE house (id INT PRIMARY KEY, town_id INT)")
	exec(t, db, "INSERT INTO house WITH RECURSIVE s AS (SELECT 1 i UNION ALL SELECT i+1 FROM s WHERE i<1000) SELECT i, i*2 FROM s")
	exec(t, db, "ANALYZE TABLE town, house")
	after := regexp.MustCompile(`after_lookups=(\d+)`)
	lookups := 0
	for n := 50; n <= 1000; n += 10 {
		for _, join := range []string{"JOIN", "LEFT JOIN"} {
			q := fmt.Sprintf("EXPLAIN ANALYZE SELECT count(t.name) FROM house h %s town t ON t.id=h.town_id WHERE h.id<=%d", join, n)
			plan := strings.Join(rowsIn(t, db, q), "\n")
			if strings.Contains(plan, "index lookup on t") {
				lookups++
				if m := after.FindStringSubmatch(plan); m != nil {
					if done, _ := strconv.Atoi(m[1]); done > n/2 {
						t.Errorf("%d rows:\n%s", n, plan)
					}
				}
			}
		}
	}
	if lookups < 4 {
		t.Errorf("only %d joins with lookups", lookups)
	}
}

// TestManyBegin checks that transactions which share a read version see all that was committed
// before they began, also changes of definitions.
func TestManyBegin(t *testing.T) {
	db := open(t, true)
	db.SetMaxOpenConns(64)
	db.SetMaxIdleConns(64)
	exec(t, db, "CREATE TABLE c (id INT PRIMARY KEY, n INT)")
	exec(t, db, "CREATE TABLE x (id INT PRIMARY KEY)")
	const all = 48
	for i := range all {
		exec(t, db, fmt.Sprintf("INSERT INTO c VALUES (%d, 0)", i))
	}
	var group sync.WaitGroup
	for i := range all {
		group.Go(func() {
			for n := 1; n <= 60; n++ {
				if _, err := db.Exec(fmt.Sprintf("UPDATE c SET n=n+1 WHERE id=%d", i)); err != nil {
					t.Error(err)
					return
				}
				var got int // on any other connection
				if err := db.QueryRow(fmt.Sprintf("SELECT n FROM c WHERE id=%d", i)).Scan(&got); err != nil || got != n {
					t.Errorf("row %d: %d instead of %d, %v", i, got, n, err)
					return
				}
			}
		})
	}
	// Transactions that continue at a version that they know already.
	for i := range 8 {
		group.Go(func() {
			c, err := db.Conn(t.Context())
			if err != nil {
				t.Error(err)
				return
			}
			defer c.Close()
			for n := range 15 {
				id := fmt.Sprintf("'many%d-%d'", i, n)
				for _, q := range []string{"XA START " + id, fmt.Sprintf("INSERT INTO x VALUES (%d)", 100*i+n), "XA END " + id, "XA PREPARE " + id, "XA COMMIT " + id} {
					if _, err := c.ExecContext(t.Context(), q); err != nil {
						t.Errorf("%s: %v", q, err)
						return
					}
				}
			}
		})
	}
	group.Go(func() {
		for n := range 5 {
			if _, err := db.Exec(fmt.Sprintf("ALTER TABLE c ADD COLUMN x%d INT DEFAULT %d", n, n)); err != nil {
				t.Error(err)
				return
			}
			var got int
			if err := db.QueryRow(fmt.Sprintf("SELECT x%d FROM c WHERE id=1", n)).Scan(&got); err != nil || got != n {
				t.Errorf("new column: %d, %v", got, err)
				return
			}
		}
	})
	group.Wait()
}

// TestReadsThatStop compares reads that stop after any number of rows with what is there.
func TestReadsThatStop(t *testing.T) {
	db := open(t, true)
	exec(t, db, "CREATE TABLE r (id INT PRIMARY KEY, k INT, v VARCHAR(600), KEY (k))")
	for from := 0; from < 6000; from += 1000 {
		exec(t, db, fmt.Sprintf("INSERT INTO r WITH RECURSIVE s AS (SELECT %d i UNION ALL SELECT i+1 FROM s WHERE i<%d) SELECT i, i*7%%6000, REPEAT('x', i%%600) FROM s", from, from+999))
	}
	for _, n := range []int{1, 5, 17, 18, 60, 127, 128, 129, 400, 1500, 5999, 6000, 7000} {
		for _, q := range []struct {
			sql string
			at  func(i int) int
		}{
			{"SELECT id FROM r ORDER BY id LIMIT %d", func(i int) int { return i }},
			{"SELECT id FROM r ORDER BY id DESC LIMIT %d", func(i int) int { return 5999 - i }},
			{"SELECT id FROM r WHERE length(v)>=0 ORDER BY id LIMIT %d", func(i int) int { return i }},
			{"SELECT k FROM r FORCE INDEX (k) WHERE length(v)>=0 ORDER BY k LIMIT %d", func(i int) int { return i }},
			{"SELECT k FROM r FORCE INDEX (k) WHERE length(v)>=0 ORDER BY k DESC LIMIT %d", func(i int) int { return 5999 - i }},
		} {
			got := rowsIn(t, db, fmt.Sprintf(q.sql, n))
			if len(got) != min(n, 6000) {
				t.Fatalf(q.sql+": %d rows", n, len(got))
			}
			for i, v := range got {
				if !strings.Contains(v, fmt.Sprint(q.at(i))) {
					t.Fatalf(q.sql+": row %d is %s", n, i, v)
				}
			}
		}
	}
}

// TestSearchReadOnce has joins change to reading once what a MATCH finds.
func TestSearchReadOnce(t *testing.T) {
	db := open(t, true)
	exec(t, db, "CREATE TABLE doc (id INT PRIMARY KEY, body VARCHAR(100), FULLTEXT KEY (body))")
	exec(t, db, "CREATE TABLE ref (id INT PRIMARY KEY, doc INT)")
	exec(t, db, "INSERT INTO doc WITH RECURSIVE s AS (SELECT 1 i UNION ALL SELECT i+1 FROM s WHERE i<900) SELECT i, IF(i%3=0, 'green apple', 'yellow lemon') FROM s")
	exec(t, db, "INSERT INTO ref WITH RECURSIVE s AS (SELECT 1 i UNION ALL SELECT i+1 FROM s WHERE i<900) SELECT i, 1+i*7%900 FROM s")
	for _, n := range []int{1, 3, 30, 200, 900} {
		for _, join := range []string{"JOIN doc ON doc.id=ref.doc AND MATCH (body) AGAINST ('apple')", "JOIN doc ON doc.id=ref.doc WHERE MATCH (body) AGAINST ('+green' IN BOOLEAN MODE)",
			"LEFT JOIN doc ON doc.id=ref.doc AND MATCH (body) AGAINST ('apple')", "STRAIGHT_JOIN doc ON doc.id=ref.doc AND MATCH (body) AGAINST ('apple')"} {
			where := " AND "
			if !strings.Contains(join, "WHERE") {
				where = " WHERE "
			}
			want := 0
			for i := 1; i <= n; i++ {
				if (1+i*7%900)%3 == 0 {
					want++
				}
			}
			for _, order := range []string{"", " ORDER BY ref.id LIMIT 1000"} {
				got := 0
				for _, v := range rowsIn(t, db, "SELECT ref.id, doc.id, body FROM ref "+join+where+fmt.Sprintf("ref.id<=%d", n)+order) {
					if strings.Contains(v, "green apple") {
						got++
					} else if strings.Contains(v, "yellow") || !strings.HasPrefix(join, "LEFT") {
						t.Fatalf("%s: %s", join, v)
					}
				}
				if got != want {
					t.Errorf("%s%s, %d rows: %d instead of %d", join, order, n, got, want)
				}
			}
		}
	}
}
