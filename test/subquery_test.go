package test

import (
	"database/sql"
	"fmt"
	mrand "math/rand/v2"
	"os"
	"reflect"
	"slices"
	"strconv"
	"strings"
	"testing"
)

// TestSubqueriesAgainstMySQL compares random queries and changes with IN and
// EXISTS, which FunDB turns into joins in several ways.
func TestSubqueriesAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_subqueries"))
	// MySQL 8.4.13 sometimes returns rows several times where a semi-join
	// meets a LEFT JOIN.
	my.SetMaxOpenConns(1)
	exec(t, my, "SET optimizer_switch='semijoin=off', max_execution_time=2000")
	skipped := 0
	fun := open(t, true)
	seed, _ := strconv.Atoi(os.Getenv("FUNDB_TEST_SEED"))
	r := mrand.New(mrand.NewPCG(7, uint64(seed)))
	pick := func(list ...string) string { return list[r.IntN(len(list))] }
	both := func(q string) {
		t.Helper()
		exec(t, my, q)
		exec(t, fun, q)
	}
	for i, n := range []int{400, 60, 12} {
		both(fmt.Sprintf("CREATE TABLE t%d (id INT PRIMARY KEY, a INT, b INT NOT NULL, d DECIMAL(6,1), s VARCHAR(10), KEY a (a), KEY s (s, b))", i))
		var vals []string
		for id := range n {
			a, d, s := fmt.Sprint(r.IntN(40)), fmt.Sprintf("%d.%d", r.IntN(40), 5*r.IntN(2)), "'"+pick("x", "X", "é", "e", "", "yy", "Yy ")+"'"
			if r.IntN(8) == 0 {
				a = "NULL"
			}
			if r.IntN(8) == 0 {
				d = "NULL"
			}
			if r.IntN(8) == 0 {
				s = "NULL"
			}
			vals = append(vals, fmt.Sprintf("(%d,%s,%d,%s,%s)", id*(1+i*3), a, r.IntN(30), d, s))
		}
		both(fmt.Sprintf("INSERT INTO t%d VALUES %s", i, strings.Join(vals, ",")))
	}
	cond := func(x string) string {
		return pick(x+".b<15", x+".a>10", x+".id<100", x+".s='x'", x+".d IS NOT NULL", x+".a=5", "1=1", "1=1")
	}
	var subquery func(outer string, depth int) string
	subquery = func(outer string, depth int) string {
		in := fmt.Sprintf("i%d", depth)
		table := fmt.Sprintf("t%d %s", r.IntN(3), in)
		where := cond(in)
		if r.IntN(3) == 0 {
			where += " AND " + in + "." + pick("b<", "a=", "id>", "b<>") + outer + "." + pick("a", "b")
		}
		if depth < 2 && r.IntN(3) == 0 {
			where += " AND " + subquery(in, depth+1)
		}
		not := pick("", "", "", "NOT ")
		col := pick("a", "b", "d", "s", "id")
		if r.IntN(8) == 0 { // the outer row is used inside FROM
			from := fmt.Sprintf(pick("(SELECT k.a, k.b FROM t1 k WHERE k.b>%[2]s.b) %[1]s", "(SELECT %[2]s.a, k.b FROM t2 k) %[1]s",
				"t2 k LEFT JOIN (SELECT a, b FROM t1 WHERE a>%[2]s.b) %[1]s ON %[1]s.b=k.b", "t2 k JOIN LATERAL (SELECT a, b FROM t1 WHERE a>%[2]s.b AND b>k.b) %[1]s"), in, outer)
			return fmt.Sprintf(pick("%[1]s.a %[2]sIN (SELECT %[3]s.a FROM %[4]s)", "%[2]sEXISTS (SELECT 1 FROM %[4]s WHERE %[3]s.a=%[1]s.a)",
				"%[2]s%[1]s.b<(SELECT MAX(%[3]s.b) FROM %[4]s WHERE %[3]s.a=%[1]s.a)"), outer, not, in, from)
		}
		switch r.IntN(6) {
		case 0, 1:
			return fmt.Sprintf("%sEXISTS (SELECT 1 FROM %s WHERE %s.%s=%s.%s AND %s)", not, table, in, col, outer, col, where)
		case 2:
			return fmt.Sprintf("%s.%s %sIN (SELECT %s FROM %s WHERE %s GROUP BY %s HAVING COUNT(*)>1)", outer, col, not, in+"."+col, table, cond(in), in+"."+col)
		case 3:
			return fmt.Sprintf("(%s.a,%s.b) %sIN (SELECT %s.a,%s.b FROM %s WHERE %s)", outer, outer, not, in, in, table, where)
		case 4:
			return fmt.Sprintf("%s.%s %sIN (SELECT %s.%s FROM %s WHERE %s)", outer, pick("a", "b", "id"), not, in, pick("a", "b", "d", "id"), table, where)
		}
		return fmt.Sprintf("%s.%s %sIN (SELECT %s.%s FROM %s JOIN t1 j%d ON j%d.a=%s.a WHERE %s)", outer, col, not, in, col, table, depth, depth, in, where)
	}
	where := func(x string) string {
		w := cond(x) + " AND " + subquery(x, 0)
		if r.IntN(3) == 0 {
			w += pick(" AND ", " AND ", " OR ") + subquery(x, 0)
		}
		return w
	}
	compare := func(q string) {
		t.Helper()
		if _, err := my.Exec(q); err != nil && strings.Contains(err.Error(), "maximum statement execution time") {
			if skipped++; skipped > 5 {
				t.Fatal("MySQL needs too long for too many queries")
			}
			rows(t, fun, q)
			return
		}
		a, b := rows(t, my, q), rows(t, fun, q)
		slices.Sort(a)
		slices.Sort(b)
		if !reflect.DeepEqual(a, b) {
			t.Fatalf("%s:\nMySQL %q\nFunDB %q", q, a, b)
		}
		checkAnalysis(t, fun, q, len(b))
	}
	for _, q := range []string{ // these once failed
		"SELECT MIN(a), MAX(a) FROM t2 WHERE a IN (SELECT a FROM (SELECT t2.a FROM t1) x)",
		"SELECT x.b FROM (SELECT * FROM t1) y JOIN (SELECT * FROM t2) x JOIN t2 z ON x.b < (SELECT MAX(b) FROM t2) ON TRUE",
		"SELECT * FROM t2 WHERE b IN (SELECT x FROM (SELECT b x FROM t1 WHERE t1.a>t2.a UNION SELECT 3) u WHERE u.x=t2.b)",
	} {
		compare(q)
	}
	for i := range 500 {
		x := fmt.Sprintf("t%d", r.IntN(3))
		var q string
		switch r.IntN(5) {
		case 0:
			q = fmt.Sprintf("SELECT o.id, p.id FROM %s o JOIN t1 p ON p.a=o.a WHERE %s", x, where("o"))
		case 1:
			q = fmt.Sprintf("SELECT o.id, p.id FROM %s o LEFT JOIN t2 p ON p.b=o.b AND p.a>5 WHERE %s", x, where(pick("o", "o", "p")))
		case 2:
			q = fmt.Sprintf("SELECT o.a, COUNT(*), SUM(o.b) FROM %s o WHERE %s GROUP BY o.a", x, where("o"))
		case 3:
			q = fmt.Sprintf("SELECT o.*, %s FROM %s o WHERE %s ORDER BY o.id LIMIT 7", subquery("o", 0), x, where("o"))
		default:
			q = fmt.Sprintf("SELECT o.* FROM %s o WHERE %s", x, where("o"))
		}
		compare(q)
		if i%10 == 0 { // the changed table cannot be in the subquery, in MySQL
			sub := strings.NewReplacer("t0 ", "t1 ", "1=1", "o.b>3").Replace(where("o"))
			change := func(d *sql.DB) (n int64) {
				t.Helper()
				tx, err := d.Begin()
				if err != nil {
					t.Fatal(err)
				}
				defer tx.Rollback()
				for _, q := range []string{"UPDATE t0 o SET o.b=o.b+1 WHERE " + sub, "DELETE FROM o USING t0 o WHERE " + sub, "DELETE FROM t0 o WHERE o.id<300 AND " + sub} {
					res, err := tx.Exec(q)
					if err != nil {
						t.Fatal(q, err)
					}
					m, _ := res.RowsAffected()
					n = n*1000 + m
				}
				return n
			}
			if a, b := change(my), change(fun); a != b {
				t.Fatalf("changes WHERE %s: MySQL %d, FunDB %d", sub, a, b)
			}
		}
	}
}
