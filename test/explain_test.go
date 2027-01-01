package test

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	fsql "github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// measuredStep is a step in EXPLAIN ANALYZE FORMAT=JSON.
type measuredStep struct {
	Operation string         `json:"operation"`
	Access    string         `json:"access_type"`
	Heading   string         `json:"heading"`
	JoinType  string         `json:"join_type"`
	Algorithm string         `json:"join_algorithm"`
	Rows      *float64       `json:"actual_rows"`
	Loops     *float64       `json:"actual_loops"`
	First     float64        `json:"actual_first_row_ms"`
	Last      float64        `json:"actual_last_row_ms"`
	Own       map[string]any `json:"fundb"`
	Inputs    []measuredStep `json:"inputs"`
	Selects   []measuredStep `json:"inputs_from_select_list"`
}

func (s *measuredStep) total() float64 {
	if s.Rows == nil {
		return 0
	}
	return math.Round(*s.Rows * *s.Loops)
}

func (s *measuredStep) walk(fn func(*measuredStep)) {
	fn(s)
	for i := range s.Inputs {
		s.Inputs[i].walk(fn)
	}
	for i := range s.Selects {
		s.Selects[i].walk(fn)
	}
}

type measuredPlan struct {
	Plan measuredStep   `json:"query_plan"`
	Own  map[string]any `json:"fundb"`
}

func analyzed(t *testing.T, q *sql.DB, query string) *measuredPlan {
	t.Helper()
	var text string
	if err := q.QueryRow("EXPLAIN ANALYZE FORMAT=JSON " + query).Scan(&text); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	p := &measuredPlan{}
	if err := json.Unmarshal([]byte(text), p); err != nil {
		t.Fatalf("%s: %v\n%s", query, err, text)
	}
	return p
}

// checkAnalysis compares what EXPLAIN ANALYZE counts with the number of rows that the query
// returned, and the steps with each other.
func checkAnalysis(t *testing.T, q *sql.DB, query string, returned int) {
	t.Helper()
	p := analyzed(t, q, query)
	bad := func(s *measuredStep, what string) {
		t.Helper()
		var tree string
		q.QueryRow("EXPLAIN ANALYZE FORMAT=TREE " + query).Scan(&tree)
		t.Fatalf("%s\n%s: %s\n%s", query, s.Operation, what, tree)
	}
	if p.Plan.total() != float64(returned) {
		bad(&p.Plan, fmt.Sprintf("%v rows, but the query returns %d", p.Plan.total(), returned))
	}
	limited := map[*measuredStep]bool{} // what is below a limit can stop before the end
	p.Plan.walk(func(s *measuredStep) {
		for i := range s.Inputs {
			limited[&s.Inputs[i]] = limited[s] || s.Access == "limit"
		}
		if s.Loops == nil {
			if len(s.Inputs) > 0 || s.Access == "table" || s.Access == "index" {
				if !strings.Contains(s.Operation, "elsewhere") {
					bad(s, "not measured")
				}
			}
			return
		}
		if s.First > s.Last {
			bad(s, "the first row after the last one")
		}
		if s.Access == "filter" && s.total() > s.Inputs[0].total() {
			bad(s, "more rows than its input has")
		}
		if s.Access == "join" && s.Algorithm == "nested_loop" && len(s.Inputs) == 2 && !limited[s] {
			outer, inner := &s.Inputs[0], &s.Inputs[1]
			if *inner.Loops != outer.total() {
				bad(s, "looked up more or less often than there are rows")
			}
			if s.JoinType == "inner join" && s.total() != inner.total() {
				bad(s, "other rows than were found")
			}
		}
	})
}

// stepNumbers are what tree leaves out.
var stepNumbers = regexp.MustCompile(`  ?\((cost|rows|actual|never|requests|workers|after)[^)]*\)`)

func tree(t *testing.T, q *sql.DB, query string) string {
	t.Helper()
	var text string
	if err := q.QueryRow(query).Scan(&text); err != nil {
		t.Fatalf("%s: %v", query, err)
	}
	text, _, _ = strings.Cut(text, "Statement: ")
	return strings.TrimSpace(stepNumbers.ReplaceAllString(text, ""))
}

func explainTables(t *testing.T, c *sql.DB) {
	t.Helper()
	exec(t, c, "CREATE TABLE c (id INT PRIMARY KEY, name VARCHAR(50), city VARCHAR(30), KEY city (city))")
	exec(t, c, "CREATE TABLE o (id INT PRIMARY KEY, cid INT, amount DECIMAL(10,2), KEY cid (cid))")
	exec(t, c, "SET SESSION cte_max_recursion_depth=10000")
	exec(t, c, "INSERT INTO c WITH RECURSIVE s AS (SELECT 1 n UNION ALL SELECT n+1 FROM s WHERE n<200) SELECT n, CONCAT('name',n), CONCAT('city',n%10) FROM s")
	exec(t, c, "INSERT INTO o WITH RECURSIVE s AS (SELECT 1 n UNION ALL SELECT n+1 FROM s WHERE n<2000) SELECT n, n%200+1, n*1.5 FROM s")
	exec(t, c, "ANALYZE TABLE c, o")
}

func TestExplainTree(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	explainTables(t, c)
	// The second tree is as good: with the names of tables, or read from an index that has all columns.
	for _, x := range []struct{ query, tree, other string }{
		{"SELECT * FROM c", "-> Table scan on c", ""},
		{"SELECT 1", "-> Rows fetched before execution", ""},
		{"SELECT * FROM c WHERE 1=0", "-> Zero rows (Impossible WHERE)", ""},
		{"SELECT COUNT(*) FROM c", "-> Count rows in c", ""},
		{"SELECT * FROM c WHERE id=5", "-> Single-row index lookup on c using PRIMARY (id = 5)", ""},
		{"SELECT id FROM o WHERE cid=3 AND amount>10", "-> Filter: (amount > 10)\n    -> Index lookup on o using cid (cid = 3)", "-> Filter: (o.amount > 10)\n    -> Index lookup on o using cid (cid = 3)"},
		{"SELECT * FROM c LIMIT 3 OFFSET 2", "-> Limit/Offset: 3/2 row(s)\n    -> Table scan on c", ""},
		{"SELECT id FROM c WHERE id BETWEEN 5 AND 9 ORDER BY name DESC", "-> Sort: c.name DESC\n    -> Index range scan on c using PRIMARY over (5 <= id) AND (id <= 9)", ""},
		{"SELECT name, COUNT(*) FROM c GROUP BY name HAVING COUNT(*)>1", "-> Filter: (count(0) > 1)\n    -> Table scan on <temporary>\n        -> Aggregate using temporary table\n            -> Table scan on c", ""},
		{"SELECT DISTINCT name FROM c", "-> Table scan on <temporary>\n    -> Temporary table with deduplication\n        -> Table scan on c", ""},
		{"SELECT c.name FROM c JOIN o ON o.cid=c.id WHERE c.id=7", "-> Nested loop inner join\n    -> Single-row index lookup on c using PRIMARY (id = 7)\n    -> Filter: (o.cid = 7)\n        -> Covering index lookup on o using cid (cid = c.id)", "-> Inner hash join (o.cid = c.id)\n    -> Covering index lookup on o using cid (cid = 7)\n    -> Hash\n        -> Filter: (c.id = 7)\n            -> Single-row index lookup on c using PRIMARY (id = 7)"},
		{"SELECT c.id FROM c LEFT JOIN o ON c.id+0=o.amount", "-> Left hash join (c.id + 0 = o.amount)\n    -> Table scan on c\n    -> Hash\n        -> Table scan on o", "-> Left hash join ((c.id + 0) = o.amount)\n    -> Covering index scan on c using city\n    -> Hash\n        -> Table scan on o"},
		{"SELECT id FROM c UNION SELECT 2", "-> Table scan on <union temporary>\n    -> Union materialize with deduplication\n        -> Table scan on c\n        -> Rows fetched before execution", "-> Table scan on <union temporary>\n    -> Union materialize with deduplication\n        -> Covering index scan on c using city\n        -> Rows fetched before execution"},
		{"WITH RECURSIVE s AS (SELECT 1 n UNION ALL SELECT n+1 FROM s WHERE n<10) SELECT * FROM s", "-> Table scan on s\n    -> Materialize recursive CTE s\n        -> Rows fetched before execution\n        -> Repeat until convergence\n            -> Filter: (n < 10)\n                -> Scan new records on s", "-> Table scan on s\n    -> Materialize recursive CTE s\n        -> Rows fetched before execution\n        -> Repeat until convergence\n            -> Filter: (s.n < 10)\n                -> Scan new records on s"},
		{"SELECT id, (SELECT SUM(amount) FROM o WHERE o.cid=c.id) FROM c WHERE id<3", "-> Index range scan on c using PRIMARY over (id < 3)\n-> Select #2 (subquery in projection; dependent)\n    -> Aggregate: sum(amount)\n        -> Index lookup on o using cid (cid = c.id)", "-> Index range scan on c using PRIMARY over (id < 3)\n-> Select #2 (subquery in projection; dependent)\n    -> Aggregate: sum(o.amount)\n        -> Index lookup on o using cid (cid = c.id)"},
		{"SELECT id, ROW_NUMBER() OVER (ORDER BY name) FROM c", "-> Window aggregate: row_number() over (order by name)\n    -> Table scan on c", "-> Window aggregate: row_number() over (order by c.name)\n    -> Table scan on c"},
		{"UPDATE c SET name='x' WHERE id=3", "-> Update c (buffered)\n    -> Single-row index lookup on c using PRIMARY (id = 3)", ""},
		{"DELETE FROM o WHERE cid=3", "-> Delete from o (buffered)\n    -> Index lookup on o using cid (cid = 3)", ""},
		{"INSERT INTO c VALUES (1000,'a','b')", "-> Insert into c\n    -> Rows fetched before execution", ""},
		{"REPLACE INTO c SELECT * FROM c WHERE id=1", "-> Replace into c\n    -> Single-row index lookup on c using PRIMARY (id = 1)", ""},
	} {
		for _, how := range []string{"EXPLAIN ", "EXPLAIN FORMAT=TREE ", "EXPLAIN ANALYZE "} {
			if got := tree(t, c, how+x.query); got != x.tree && got != x.other {
				t.Errorf("%s%s:\n%s\nwant\n%s", how, x.query, got, x.tree)
			}
		}
		for _, version := range []int{1, 2} {
			exec(t, c, fmt.Sprintf("SET explain_json_format_version=%d", version))
			var text string
			var all map[string]any
			if err := c.QueryRow("EXPLAIN FORMAT=JSON " + x.query).Scan(&text); err != nil || json.Unmarshal([]byte(text), &all) != nil {
				t.Fatalf("%s: %v, %s", x.query, err, text)
			}
			if key := []string{"query_block", "query_plan"}[version-1]; all[key] == nil {
				t.Errorf("%s: version %d without %s: %s", x.query, version, key, text)
			}
		}
	}
	// nothing was written
	want(t, c, []string{"200|name3"}, "SELECT COUNT(*), (SELECT name FROM c WHERE id=3) FROM c")
	want(t, c, []string{"2000"}, "SELECT COUNT(*) FROM o")
}

// TestExplainAnalyze compares the numbers of queries that run in different ways with their
// results: on several cores, with nested blocks, with hash tables.
func TestExplainAnalyze(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	explainTables(t, c)
	exec(t, c, "CREATE TABLE big (id INT PRIMARY KEY, a INT, b INT, pad VARCHAR(100), KEY a (a))")
	for i := range 6 {
		exec(t, c, fmt.Sprintf("INSERT INTO big WITH RECURSIVE s AS (SELECT 1 n UNION ALL SELECT n+1 FROM s WHERE n<9000) SELECT n+%d, n%%700, n%%13, REPEAT('x',80) FROM s", i*9000))
	}
	exec(t, c, "ANALYZE TABLE big")
	parallel := false
	for _, q := range []string{
		"SELECT id FROM big WHERE b=3",
		"SELECT a, COUNT(*), SUM(b) FROM big WHERE b<9 GROUP BY a",
		"SELECT a, COUNT(*) n FROM big GROUP BY a HAVING n>77 ORDER BY n, a",
		"SELECT DISTINCT b FROM big",
		"SELECT x.id FROM big x JOIN big y ON y.id=x.a WHERE x.b=3 AND y.b<5",
		"SELECT x.id, o.id FROM big x LEFT JOIN o ON o.cid=x.a AND o.amount<100 WHERE x.b=1",
		"SELECT x.id FROM big x LEFT JOIN o ON o.cid=x.a WHERE x.b=1 AND o.id IS NULL",
		"SELECT id FROM big WHERE b=(SELECT MAX(id) FROM c WHERE city='city3')-190",
		"SELECT id FROM c WHERE EXISTS (SELECT 1 FROM o WHERE o.cid=c.id AND o.amount<c.id*3)",
		"SELECT id, (SELECT COUNT(*) FROM o WHERE o.cid=c.id AND o.amount<c.id*30) FROM c",
		"SELECT id, (SELECT SUM(b) FROM big WHERE big.a=c.id) FROM c",
		"SELECT id FROM c WHERE id IN (SELECT a FROM big WHERE b=2)",
		"SELECT * FROM (SELECT a, COUNT(*) n FROM big GROUP BY a) x JOIN (SELECT cid, COUNT(*) m FROM o GROUP BY cid) y ON x.a=y.cid",
		"WITH x AS (SELECT city, COUNT(*) n FROM c GROUP BY city) SELECT * FROM x p JOIN x q ON p.n=q.n",
		"SELECT id FROM c UNION ALL SELECT cid FROM o",
		"SELECT id FROM c UNION SELECT cid FROM o ORDER BY 1",
		"SELECT id FROM c EXCEPT SELECT cid FROM o WHERE amount<100",
		"WITH RECURSIVE s AS (SELECT 1 n UNION ALL SELECT n+1 FROM s WHERE n<50) SELECT s.n, c.id FROM s JOIN c ON c.id=s.n",
		"SELECT id, RANK() OVER (PARTITION BY city ORDER BY name) FROM c",
		"SELECT x.id FROM c x JOIN c y ON x.id<y.id AND y.id<20",
		"SELECT id FROM big ORDER BY a DESC, id LIMIT 7",
		"SELECT id FROM big WHERE b=2 LIMIT 9 OFFSET 3",
		"SELECT MAX(id) FROM big",
		"SELECT COUNT(*) FROM big",
		"SELECT * FROM c WHERE 1=0",
		"SELECT c.id, d.id FROM c, LATERAL (SELECT id FROM o WHERE o.cid=c.id ORDER BY amount DESC LIMIT 2) d",
	} {
		found := rows(t, c, q)
		checkAnalysis(t, c, q, len(found))
		analyzed(t, c, q).Plan.walk(func(s *measuredStep) {
			parallel = parallel || s.Own["pieces"] != nil
		})
	}
	if !parallel {
		t.Error("no query ran on several cores")
	}
	// what was read, and that the parts are not longer than the whole
	p := analyzed(t, c, "SELECT a, COUNT(*) FROM big WHERE b<9 GROUP BY a")
	if n := p.Own["rows_read"].(float64); n != 54000 {
		t.Errorf("%v rows read", n)
	}
	if whole := p.Own["time_ms"].(float64); p.Plan.Last > whole {
		t.Errorf("the plan took %v ms, the statement %v", p.Plan.Last, whole)
	}
	p = analyzed(t, c, "SELECT id FROM c WHERE id<4 AND SLEEP(0.05)=0")
	if ms := p.Plan.Last; ms < 150 || ms > 1000 {
		t.Errorf("sleeping took %v ms", ms)
	}
	var scan *measuredStep
	if p.Plan.walk(func(s *measuredStep) {
		if s.Access == "index" {
			scan = s
		}
	}); scan == nil || scan.Last > 100 {
		t.Errorf("the time of the condition is in the wrong step: %+v", scan)
	}
}

// TestExplainWrites has EXPLAIN ANALYZE look only for the rows that a statement would change,
// and MariaDB's ANALYZE change them.
func TestExplainWrites(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY AUTO_INCREMENT, a INT, KEY (a))")
	exec(t, c, "INSERT INTO t (a) VALUES (1),(2),(3)")
	for _, q := range []string{"UPDATE t SET a=9", "DELETE FROM t WHERE a>1", "INSERT INTO t (a) SELECT a FROM t", "REPLACE INTO t SELECT id, 7 FROM t",
		"INSERT INTO t (a) VALUES (4)", "DELETE x FROM t x JOIN t y ON x.a=y.id"} {
		rows(t, c, "EXPLAIN ANALYZE "+q)
		want(t, c, []string{"1|1", "2|2", "3|3"}, "SELECT * FROM t ORDER BY id")
	}
	exec(t, c, "BEGIN")
	rows(t, c, "EXPLAIN ANALYZE DELETE FROM t")
	exec(t, c, "COMMIT")
	want(t, c, []string{"3"}, "SELECT COUNT(*) FROM t")
	rows(t, c, "ANALYZE UPDATE t SET a=9 WHERE id=1")
	rows(t, c, "ANALYZE FORMAT=JSON DELETE FROM t WHERE id=2")
	rows(t, c, "ANALYZE INSERT INTO t VALUES (10,10)")
	want(t, c, []string{"1|9", "3|3", "10|10"}, "SELECT * FROM t ORDER BY id")
	exec(t, c, "BEGIN")
	rows(t, c, "ANALYZE DELETE FROM t")
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"3"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "SET TRANSACTION READ ONLY")
	exec(t, c, "BEGIN")
	fails(t, c, 1792, "ANALYZE DELETE FROM t")
	rows(t, c, "EXPLAIN ANALYZE SELECT * FROM t")
	exec(t, c, "ROLLBACK")
}

func TestExplainMariaDB(t *testing.T) {
	if fsql.ParallelCost == 0 {
		t.Skip("all plans have parallel workers")
	}
	addr, db := inMode(t, store.MariaDB)
	c := openAt(t, addr, db, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT)")
	exec(t, c, "INSERT INTO t VALUES (1,1),(2,2),(3,3),(4,3)")
	exec(t, c, "ANALYZE TABLE t")
	want(t, c, []string{"1|SIMPLE|t|ALL|NULL|NULL|NULL|NULL|4|4|50|50|Using where"}, "ANALYZE SELECT * FROM t WHERE a=3")
	want(t, c, []string{"1|SIMPLE|t|range|PRIMARY|PRIMARY|4|NULL|2|2|100|100|Using where"}, "ANALYZE SELECT * FROM t WHERE id IN (1,2)")
	var all struct {
		Block struct {
			ID    int     `json:"select_id"`
			Loops int     `json:"r_loops"`
			Time  float64 `json:"r_total_time_ms"`
			Join  []struct {
				Table struct {
					Name     string  `json:"table_name"`
					Rows     float64 `json:"r_rows"`
					Filtered float64 `json:"r_filtered"`
					Cond     string  `json:"attached_condition"`
				}
			} `json:"nested_loop"`
		} `json:"query_block"`
	}
	var text string
	if err := c.QueryRow("ANALYZE FORMAT=JSON SELECT * FROM t WHERE a=3").Scan(&text); err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal([]byte(text), &all); err != nil {
		t.Fatal(err)
	}
	b := all.Block
	if b.ID != 1 || b.Loops != 1 || b.Time <= 0 || len(b.Join) != 1 || b.Join[0].Table.Name != "t" || b.Join[0].Table.Rows != 4 || b.Join[0].Table.Filtered != 50 || !slices.Contains([]string{"a = 3", "t.a = 3"}, b.Join[0].Table.Cond) {
		t.Errorf("%+v\n%s", b, text)
	}
	next := 1000
	for _, q := range []string{"SELECT a, COUNT(*) FROM t GROUP BY a", "SELECT id FROM t UNION SELECT 9", "UPDATE t SET a=1 WHERE id=9", "DELETE x FROM t x JOIN t y ON x.id=y.a+100", "INSERT INTO t VALUES (NEW,1)",
		"SELECT (SELECT MAX(a) FROM t y WHERE y.id<x.id) FROM t x", "SELECT * FROM t x JOIN t y ON x.a=y.a"} {
		for _, how := range []string{"EXPLAIN", "ANALYZE", "EXPLAIN EXTENDED", "EXPLAIN PARTITIONS"} {
			next++
			q := strings.Replace(q, "NEW", fmt.Sprint(next), 1)
			if rows(t, c, how+" "+q); strings.Contains(how, " ") {
				continue
			}
			next++
			q = strings.Replace(q, "VALUES ("+fmt.Sprint(next-1), "VALUES ("+fmt.Sprint(next), 1)
			var v any
			if err := c.QueryRow(how + " FORMAT=JSON " + q).Scan(&text); err != nil || json.Unmarshal([]byte(text), &v) != nil {
				t.Errorf("%s %s: %v, %s", how, q, err, text)
			}
		}
	}
	fails(t, c, 1791, "EXPLAIN FORMAT=foo SELECT 1")
	fails(t, c, 1193, "SELECT @@explain_format")
	fails(t, c, 1094, "SHOW EXPLAIN FOR 99999999")
}

// TestExplainConnection explains what another connection runs.
func TestExplainConnection(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, KEY a (a))")
	exec(t, c, "INSERT INTO t VALUES (1,1),(2,2),(3,3)")
	exec(t, c, "CREATE PROCEDURE p(n INT) BEGIN DO 1; SELECT COUNT(*) FROM t WHERE a=n AND SLEEP(2)=0; END")
	ctx := context.Background()
	other, err := c.Conn(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer other.Close()
	var id int
	if err := other.QueryRowContext(ctx, "SELECT CONNECTION_ID()").Scan(&id); err != nil {
		t.Fatal(err)
	}
	during := func(query, plan string, args ...any) {
		t.Helper()
		done := make(chan error, 1)
		go func() {
			r, err := other.QueryContext(ctx, query, args...)
			if err == nil {
				err = r.Close()
			}
			done <- err
		}()
		time.Sleep(700 * time.Millisecond)
		if got := tree(t, c, fmt.Sprintf("EXPLAIN FORMAT=TREE FOR CONNECTION %d", id)); !strings.Contains(got, plan) {
			t.Errorf("%s: %s", query, got)
		}
		if err := <-done; err != nil {
			t.Fatal(err)
		}
	}
	during("SELECT id FROM t WHERE a=2 AND SLEEP(2)=0", "Covering index lookup on t using a (a = 2)")
	during("SELECT id FROM t WHERE a=? AND SLEEP(2)=0", "index lookup on t using a", 3)
	during("CALL p(2)", "index lookup on t using a")
	if got := rows(t, c, fmt.Sprintf("EXPLAIN FOR CONNECTION %d", id)); len(got) != 0 {
		t.Errorf("an idle connection has a plan: %q", got)
	}
	go c.Exec("DO SLEEP(2)")
	time.Sleep(500 * time.Millisecond)
	if busy := rows(t, c, "SELECT ID FROM information_schema.PROCESSLIST WHERE INFO LIKE 'DO SLEEP%'"); len(busy) == 1 {
		fails(t, c, 3012, "EXPLAIN FOR CONNECTION "+busy[0])
	} else {
		t.Errorf("%q", busy)
	}
	fails(t, c, 1094, "EXPLAIN FOR CONNECTION 99999999")

	exec(t, c, "CREATE USER explainer IDENTIFIED BY 'secret'")
	defer exec(t, c, "DROP USER explainer")
	exec(t, c, "GRANT SELECT ON *.* TO explainer")
	u, err := sql.Open("mysql", "explainer:secret@tcp("+addr+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer u.Close()
	fails(t, u, 1045, fmt.Sprintf("EXPLAIN FOR CONNECTION %d", id))
	exec(t, c, "GRANT PROCESS ON *.* TO explainer")
	rows(t, u, fmt.Sprintf("EXPLAIN FOR CONNECTION %d", id))
}

// TestExplainOwn has the facts that only FunDB has.
func TestExplainOwn(t *testing.T) {
	c := open(t, true)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE v (id INT PRIMARY KEY, txt TEXT, e VECTOR(3) NOT NULL, FULLTEXT KEY txt (txt), VECTOR KEY e (e))")
	var list []string
	for i := range 3000 {
		list = append(list, fmt.Sprintf("(%d,'word%d other',STRING_TO_VECTOR('[%d,%d,%d]'))", i, i%50, i%17, i%31, i%7))
	}
	for part := range slices.Chunk(list, 500) {
		exec(t, c, "INSERT INTO v VALUES "+strings.Join(part, ","))
	}
	exec(t, c, "ANALYZE TABLE v")
	const near = "SELECT id FROM v FORCE INDEX (e) ORDER BY DISTANCE(e, STRING_TO_VECTOR('[1,2,3]'), 'EUCLIDEAN') LIMIT 5"
	if got := tree(t, c, "EXPLAIN ANALYZE "+near); !strings.Contains(got, "Vector index search on v using e") {
		t.Error(got)
	}
	checkAnalysis(t, c, near, 5)
	const text = "SELECT id FROM v WHERE MATCH(txt) AGAINST('word7')"
	if got := tree(t, c, "EXPLAIN ANALYZE "+text); !strings.Contains(got, "Full-text index search on v using txt (txt = 'word7')") {
		t.Error(got)
	}
	checkAnalysis(t, c, text, 60)
	p := analyzed(t, c, "SELECT * FROM v WHERE id<100")
	for _, key := range []string{"requests", "rows_read", "bytes_read", "attempts"} {
		if n, _ := p.Own[key].(float64); n < 1 {
			t.Errorf("%s is %v", key, p.Own[key])
		}
	}
}

// TestExplainSpatial checks how searches in a SPATIAL index are shown, and what is measured of them.
func TestExplainSpatial(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE s (id INT PRIMARY KEY, p POINT NOT NULL SRID 0, SPATIAL KEY places (p))")
	for from := 0; from < 6000; from += 1000 {
		var b strings.Builder
		for i := from; i < from+1000; i++ {
			fmt.Fprintf(&b, ",(%d,POINT(%d,%d))", i, i%100, i/100)
		}
		exec(t, c, "INSERT INTO s VALUES "+b.String()[1:])
	}
	exec(t, c, "ANALYZE TABLE s")
	for q, texts := range map[string][]string{
		"SELECT id FROM s WHERE MBRContains(ST_MakeEnvelope(POINT(1, 1), POINT(3, 3)), p)": {"Spatial index search on s using places (at st_makeenvelope", "rows=9 "},
		"SELECT id FROM s ORDER BY ST_Distance(p, POINT(50, 30)) LIMIT 5":                  {"Spatial index search on s using places (nearest to point(50, 30))", "rows=5 "},
	} {
		text := single(t, c, "EXPLAIN ANALYZE "+q)
		for _, want := range texts {
			if !strings.Contains(text, want) {
				t.Errorf("%s: no %q in\n%s", q, want, text)
			}
		}
		if strings.Contains(text, "Sort") || strings.Contains(text, "Table scan") {
			t.Errorf("%s:\n%s", q, text)
		}
		var plan map[string]any
		if err := json.Unmarshal([]byte(single(t, c, "EXPLAIN FORMAT=JSON "+q)), &plan); err != nil {
			t.Error(err)
		}
	}
}

// TestExplainFunctions: the optimizer tries conditions on sampled rows; stored
// functions are left out of that, also behind a view.
func TestExplainFunctions(t *testing.T) {
	c := open(t, true)
	for _, q := range []string{
		"CREATE TABLE xf (c1 INT, INDEX (c1))",
		"INSERT INTO xf VALUES (1), (2), (3), (4), (5)",
		"CREATE FUNCTION xf1() RETURNS INT DETERMINISTIC RETURN 2",
		"CREATE VIEW xfv AS SELECT c1 FROM xf",
		"ANALYZE TABLE xf",
	} {
		exec(t, c, q)
	}
	for _, q := range []string{"SELECT * FROM xf WHERE c1 = xf1()", "SELECT * FROM xfv WHERE c1 = xf1()", "SELECT * FROM (SELECT c1 + 1 AS c FROM xf) d WHERE c IN (xf1(), 7)"} {
		for _, how := range []string{"EXPLAIN ", "EXPLAIN FORMAT=TREE ", "EXPLAIN ANALYZE ", ""} {
			exec(t, c, how+q)
		}
	}
}

// TestFewerThanNearest looks for the nearest places where there are fewer than wanted: the
// search must not go on with larger and larger areas.
func TestFewerThanNearest(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE few (id INT PRIMARY KEY, kind INT, p POINT NOT NULL SRID 0, SPATIAL KEY p (p))")
	exec(t, c, "INSERT INTO few WITH RECURSIVE n AS (SELECT 0 i UNION ALL SELECT i+1 FROM n WHERE i<299) SELECT i, i%100, POINT(i%17, i%19) FROM n")
	exec(t, c, "ANALYZE TABLE few")
	asked := regexp.MustCompile(`Statement: .*requests=(\d+)`)
	for _, x := range []struct {
		change, where string
		found         int
	}{{"DO 1", "kind=5", 3}, {"DELETE FROM few WHERE id>3", "1=1", 4}, {"UPDATE few SET p=POINT(id*1e7, 1) WHERE id>1", "1=1", 4}, {"DELETE FROM few", "1=1", 0}} {
		exec(t, c, x.change)
		q := "SELECT id FROM few FORCE INDEX (p) WHERE " + x.where + " ORDER BY ST_Distance(p, POINT(3, 4)) LIMIT 10"
		if got := rows(t, c, q); len(got) != x.found {
			t.Errorf("%s: %v", q, got)
		}
		m := asked.FindStringSubmatch(strings.Join(rows(t, c, "EXPLAIN ANALYZE "+q), ""))
		if m == nil || len(m[1]) > 3 {
			t.Errorf("%s after %s: requests %v", q, x.change, m)
		}
	}
}
