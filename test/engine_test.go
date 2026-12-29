package test

import (
	"database/sql"
	"fmt"
	"math/rand/v2"
	"os"
	"reflect"
	"slices"
	"strings"
	"testing"
)

// The tables cover what TPC-C uses: composite and missing primary keys, keys on
// text, DECIMAL and DATETIME.
var engineTables = []string{
	`CREATE TABLE cust (w INT NOT NULL, d TINYINT NOT NULL, id INT NOT NULL, first VARCHAR(16), last VARCHAR(16), bal DECIMAL(12,2),
		rate DECIMAL(4,4), since DATETIME, note TEXT, PRIMARY KEY (w, d, id), KEY byname (w, d, last, first))`,
	`CREATE TABLE ord (w INT NOT NULL, d TINYINT NOT NULL, id INT NOT NULL, c INT, carrier TINYINT, at DATETIME(3), cnt INT,
		PRIMARY KEY (w, d, id), UNIQUE KEY bycust (w, d, c, id))`,
	`CREATE TABLE line (w INT NOT NULL, d TINYINT NOT NULL, o INT NOT NULL, n INT NOT NULL, item INT, qty INT, amount DECIMAL(6,2),
		PRIMARY KEY (w, d, o, n), KEY byitem (item, qty))`,
	`CREATE TABLE hist (c INT, d TINYINT, w INT, at TIMESTAMP NULL, amount DECIMAL(6,2), data VARCHAR(24))`,
	`CREATE TABLE name (word VARCHAR(20) PRIMARY KEY, n INT, price DECIMAL(5,2), KEY (price), KEY (n))`,
}

// Statements take $w (1-3), $d (1-3), $c, $o (1-40), $n (small number), $t (text), $m (money). Results
// are compared in order if there is an ORDER BY.
var engineQueries = []string{
	// Single tables: keys, ranges, lists, text, order.
	"SELECT * FROM cust WHERE w=$w AND d=$d AND id=$c",
	"SELECT first, last, bal FROM cust WHERE w=$w AND d=$d AND last=$t ORDER BY first, id",
	"SELECT id FROM cust WHERE w=$w AND d=$d AND last=$t AND first>=$t ORDER BY id",
	"SELECT id FROM cust WHERE w=$w AND d=$d AND last>$t AND last<=$t",
	"SELECT id, note FROM cust WHERE w=$w AND last=$t",
	"SELECT COUNT(id) FROM cust WHERE w=$w AND d=$d AND last=$t",
	"SELECT id, cnt, at FROM ord WHERE w=$w AND d=$d AND c=$c ORDER BY id DESC LIMIT 1",
	"SELECT id FROM ord WHERE w=$w AND d=$d ORDER BY id DESC LIMIT 5",
	"SELECT id FROM ord WHERE w=$w AND d=$d AND id>$o ORDER BY id LIMIT 3 OFFSET 2",
	"SELECT id FROM ord WHERE w=$w AND d=$d AND id=(SELECT MAX(id) FROM ord WHERE w=$w AND d=$d AND c=$c)",
	"SELECT id FROM ord WHERE d=$d AND w=$w ORDER BY id ASC LIMIT 1 FOR UPDATE",
	"SELECT COALESCE(MIN(id),0), COALESCE(MAX(id),0) FROM ord WHERE w=$w AND d=$d AND id>$o",
	"SELECT MIN(id) FROM ord WHERE w=$w AND d=$d", "SELECT MAX(id) FROM ord WHERE w=$w AND d=$d AND id<$o",
	"SELECT MIN(c), MIN(carrier) FROM ord WHERE w=$w AND d=$d", "SELECT MAX(price) FROM name", "SELECT MIN(price) FROM name",
	"SELECT * FROM line WHERE (w,d,o) IN (($w,$d,$o),($w,$d,$o),(1,1,1)) ORDER BY w,d,o,n",
	"SELECT o, n FROM line WHERE w=$w AND d=$d AND o IN ($o,$o,$o,NULL) AND n<$n",
	"SELECT item, qty FROM line WHERE item IN ($n,$n) ORDER BY item DESC, qty DESC, w, d, o, n LIMIT 9",
	"SELECT item FROM line WHERE item=$n AND qty BETWEEN $n AND 9",
	"SELECT qty, o FROM line WHERE item=$n AND qty>=$n ORDER BY qty, w, d, o, n",
	"SELECT w, d, id FROM ord WHERE carrier IS NULL AND w=$w OR id=$o AND d<>$d",
	"SELECT id FROM ord WHERE NOT (id>$o OR carrier IS NOT NULL)",
	"SELECT * FROM name WHERE word=$t", "SELECT word FROM name WHERE word BETWEEN $t AND $t ORDER BY word",
	"SELECT word, price FROM name WHERE price>$m ORDER BY price, word LIMIT 4", "SELECT n FROM name WHERE price=$m",
	"SELECT n FROM name WHERE n>2.5 AND n<=7.0", "SELECT n FROM name WHERE n='4' OR n=3.0", "SELECT n FROM name WHERE n=2.5",
	"SELECT word FROM name WHERE n>=$n ORDER BY n DESC, word DESC LIMIT 5",
	"SELECT DISTINCT last FROM cust WHERE w=$w AND d=$d AND id<5 AND last IS NULL",
	"SELECT id FROM cust WHERE w=$w AND since<'2026-06-01' AND since>='2026-02-01 10:00:00'",
	"SELECT c, amount, at FROM hist WHERE w=$w AND amount>$m ORDER BY amount DESC, c, at, d, data",
	"SELECT COUNT(*) FROM hist", "SELECT COUNT(*) FROM hist WHERE c IS NULL",

	// Expressions and their types.
	"SELECT bal+1, bal*rate, bal/3, bal-rate, -bal, bal*2, id/7, id%7, id*1.5, bal+1e0, bal%7, id MOD 3 FROM cust WHERE w=$w AND d=$d",
	"SELECT ABS(bal), ROUND(bal,1), ROUND(bal), FLOOR(bal), CEILING(bal), POWER(id,2), ROUND(rate,2) FROM cust WHERE w=$w",
	"SELECT COALESCE(carrier,0), IFNULL(carrier,'none'), IF(carrier>3,'big',id), NULLIF(id,$o) FROM ord WHERE w=$w AND d=$d",
	"SELECT CASE WHEN carrier IS NULL THEN 0 WHEN carrier>3 THEN 1.5 ELSE carrier END, CASE d WHEN 1 THEN 'one' WHEN 2 THEN 'two' END FROM ord WHERE w=$w",
	"SELECT CONCAT(w,'-',d,'-',bal), LENGTH(last), CHAR_LENGTH(last) FROM cust WHERE w=$w",
	"SELECT id=3, id<>3, id>2 AND id<9, carrier=2 OR id=1, NOT carrier, carrier IS NULL, carrier<=>NULL FROM ord WHERE w=$w AND d=$d",
	"SELECT id FROM ord WHERE (w,d)=($w,$d) AND id BETWEEN $o-5 AND $o+5",
	"SELECT id FROM ord WHERE w=$w AND d=$d AND id>=$o-5 AND id<$o", "SELECT 1+1, 7/2, '3'+4, 1.10*3, 5%3, -7%3, 2.5+NULL, 'a'='A', 'a'='b'",

	// Aggregates and groups.
	"SELECT SUM(amount), AVG(amount), COUNT(amount), MIN(amount), MAX(amount), SUM(qty), AVG(qty) FROM line WHERE w=$w AND d=$d AND o=$o",
	"SELECT o, SUM(amount), COUNT(*) FROM line WHERE w=$w AND d=$d GROUP BY o ORDER BY o",
	"SELECT COUNT(DISTINCT (item)), COUNT(DISTINCT qty), SUM(DISTINCT qty) FROM line WHERE w=$w",
	"SELECT d, SUM(amount)*(1-0.1)*(1+0.05) FROM line WHERE w=$w GROUP BY d HAVING SUM(amount)>$m ORDER BY 2 DESC",
	"SELECT carrier, COUNT(*) AS cnt2, MAX(at) FROM ord GROUP BY carrier ORDER BY cnt2 DESC, carrier",
	"SELECT w, d, MAX(id)-MIN(id)+1-COUNT(*) AS gap FROM ord GROUP BY w, d HAVING gap<>0 ORDER BY w, d",
	"SELECT last, MIN(first) IS NULL FROM cust GROUP BY last HAVING COUNT(*)>100", "SELECT d+1 AS e, COUNT(*) FROM ord GROUP BY e ORDER BY e",
	"SELECT w, d, id, SUM(qty) FROM ord JOIN line USING_ORD GROUP BY ord.w, ord.d, ord.id HAVING SUM(qty)>20",

	// Joins.
	"SELECT cust.id, bal, ord.id, cnt FROM cust, ord WHERE cust.w=$w AND ord.w=cust.w AND ord.d=cust.d AND cust.d=$d AND c=cust.id",
	"SELECT COUNT(DISTINCT (word)) FROM line, name WHERE w=$w AND d=$d AND o<$o AND o>=$o-20 AND name.n=item AND price<$m",
	"SELECT o.id, l.n, l.amount FROM ord o JOIN line l ON l.w=o.w AND l.d=o.d AND l.o=o.id WHERE o.w=$w AND o.c=$c ORDER BY o.d, o.id, l.n",
	"SELECT o.id, l.n FROM ord o LEFT JOIN line l ON l.w=o.w AND l.d=o.d AND l.o=o.id AND l.qty>$n WHERE o.w=$w AND o.d=$d ORDER BY o.id, l.n",
	"SELECT o.d, o.id FROM ord o LEFT JOIN line l ON l.w=o.w AND l.d=o.d AND l.o=o.id AND l.n=9 WHERE o.w=$w AND l.o IS NULL",
	"SELECT o.id, l.n FROM line l RIGHT JOIN ord o ON l.w=o.w AND l.d=o.d AND l.o=o.id AND l.n=2 WHERE o.w=$w AND o.d=$d ORDER BY o.id",
	"SELECT h.c, cust.last FROM hist h LEFT JOIN cust ON cust.id=h.c AND cust.w=h.w AND cust.d=h.d ORDER BY h.c, cust.last, h.at, h.amount",
	"SELECT COUNT(*) FROM hist a, hist b WHERE a.amount=b.amount", "SELECT COUNT(*) FROM name a, name b WHERE a.n<b.n",
	"SELECT STRAIGHT_JOIN a.id, b.id FROM ord a, ord b WHERE a.w=1 AND b.w=2 AND a.d=b.d AND a.id=b.id+1 ORDER BY a.d, a.id LIMIT 5",
	"SELECT a.word, b.word FROM name a JOIN name b ON a.word=b.word", "SELECT COUNT(*) FROM cust a JOIN cust b ON a.last=b.last AND a.bal=b.bal",
	"SELECT o.*, l.amount FROM ord o JOIN line l ON o.id=l.o AND o.w=l.w AND o.d=l.d ORDER BY l.amount, o.w, o.d, o.id, l.n LIMIT 6",

	// Subqueries and derived tables.
	"SELECT w, d FROM (SELECT w, d, SUM(cnt) s FROM ord GROUP BY w, d) a WHERE s>$o ORDER BY w, d",
	"SELECT a.w, a.d, a.s, b.t FROM (SELECT w, d, SUM(cnt) s FROM ord GROUP BY w, d) a JOIN (SELECT w, d, COUNT(*) t FROM line GROUP BY w, d) b ON a.w=b.w AND a.d=b.d WHERE a.s<>b.t",
	"SELECT id FROM ord o WHERE w=$w AND d=$d AND cnt<>(SELECT COUNT(*) FROM line WHERE w=o.w AND d=o.d AND o=o.id)",
	"SELECT id, (SELECT SUM(amount) FROM line l WHERE l.w=o.w AND l.d=o.d AND l.o=o.id) FROM ord o WHERE w=$w AND d=$d",
	"SELECT id FROM cust c WHERE w=$w AND NOT EXISTS (SELECT 1 FROM ord WHERE w=c.w AND d=c.d AND c=c.id)",
	"SELECT id FROM cust c WHERE w=$w AND EXISTS (SELECT * FROM ord o WHERE o.w=c.w AND o.d=c.d AND o.c=c.id AND o.carrier>2)",
	"SELECT word FROM name WHERE n IN (SELECT item FROM line WHERE qty=$n)", "SELECT word FROM name WHERE n NOT IN (SELECT carrier FROM ord WHERE w=$w)",
	"SELECT COUNT(*) FROM (SELECT c.id, bal, (SELECT SUM(amount) FROM ord STRAIGHT_JOIN line ON line.w=ord.w AND line.d=ord.d AND o=ord.id WHERE ord.w=c.w AND ord.d=c.d AND ord.c=c.id) s1, (SELECT SUM(amount) FROM hist WHERE w=c.w AND d=c.d AND c=c.id) s2 FROM cust c WHERE w=$w) x WHERE bal<>s1-s2",
	"SELECT id, (SELECT COUNT(*) FROM line WHERE w=o.w AND d=o.d AND o=o.id AND qty>(SELECT AVG(qty) FROM line l WHERE l.w=o.w AND l.d=o.d AND l.o=o.id)) x FROM ord o WHERE w=$w ORDER BY x DESC, d, id LIMIT 7",
	// No index for these conditions: computed in one pass.
	"SELECT id, (SELECT SUM(amount) FROM hist WHERE w=x.w AND d=x.d AND c=x.id) FROM cust x WHERE w=$w AND d=$d",
	"SELECT id, (SELECT COUNT(*)+1 FROM hist WHERE w=1 AND data=x.last) FROM cust x WHERE w=$w AND d=$d",
	"SELECT id FROM cust x WHERE bal>(SELECT AVG(amount)*50 FROM hist, name WHERE hist.data=x.last AND name.word=data)",
	"SELECT id, (SELECT COALESCE(MAX(qty),-1) FROM line WHERE qty=x.carrier AND n<$n) FROM ord x WHERE w=$w",
	"SELECT id, (SELECT COUNT(*) FROM hist WHERE c>x.id AND w=x.w) FROM ord x WHERE w=$w AND d=$d AND id<6",
	"SELECT a.id FROM ord a STRAIGHT_JOIN ord b WHERE a.w=$w AND b.w=a.w AND a.d=b.d AND a.id=b.c",
	"SELECT COUNT(*) FROM (SELECT DISTINCT item, qty FROM line) x", "SELECT (SELECT COUNT(*) FROM ord), (SELECT word FROM name WHERE n=-1)",
	"SELECT c.id, SUM(l.amount)-c.bal FROM cust c, ord o, line l WHERE c.w=$w AND c.d=$d AND o.w=c.w AND o.d=c.d AND o.c=c.id AND l.w=o.w AND l.d=o.d AND l.o=o.id GROUP BY c.w, c.d, c.id",
}

var engineWrites = []string{
	"UPDATE cust SET bal=bal-$m, note=CONCAT(note,'x') WHERE w=$w AND d=$d AND id=$c",
	"UPDATE cust SET last=$t, first=$t WHERE w=$w AND d=$d AND id=$c",
	"UPDATE ord SET carrier=$n WHERE w=$w AND d=$d AND id IN ($o,$o)",
	"UPDATE ord SET id=id+100 WHERE w=$w AND d=$d AND id=$o",
	"UPDATE line SET qty=qty+$n, amount=amount*1.015 WHERE w=$w AND d=$d AND o=$o",
	"UPDATE hist SET amount=amount+0.5e0 WHERE c=$c", "UPDATE name SET n=n+1, price=price/3 WHERE n=$n",
	"DELETE FROM line WHERE w=$w AND d=$d AND o=$o AND n>2", "DELETE FROM ord WHERE w=$w AND d=$d ORDER BY id LIMIT 1",
	"DELETE FROM hist WHERE w=$w AND c=$c", "INSERT INTO hist VALUES ($c,$d,$w,'2026-05-05 05:05:05',$m,$t)",
	"INSERT INTO hist (c, amount) SELECT id, bal/100 FROM cust WHERE w=$w AND d=$d AND id<5",
	"INSERT INTO line SELECT w, d, id+200, 1, c, cnt, 1.005 FROM ord WHERE w=$w AND d=$d AND id=$o",
	"INSERT INTO name VALUES (CONCAT('w',$o),$n,$m)",
}

var words = []string{"BAR", "bar", "Bär", "OUGHT", "ABLE", "able ", "PRES", "ßuper", "", "Ésé", "日本", "zz"}

func fillParams(r *rand.Rand, q string) string {
	q = strings.ReplaceAll(q, "USING_ORD", "ON line.w=ord.w AND line.d=ord.d AND line.o=ord.id")
	q = strings.Replace(q, "SELECT w, d, id, SUM(qty) FROM ord", "SELECT ord.w, ord.d, ord.id, SUM(qty) FROM ord", 1)
	var b strings.Builder
	for i := 0; i < len(q); i++ {
		if q[i] != '$' {
			b.WriteByte(q[i])
			continue
		}
		i++
		switch q[i] {
		case 'w', 'd':
			fmt.Fprint(&b, r.IntN(3)+1)
		case 'c', 'o':
			fmt.Fprint(&b, r.IntN(40)+1)
		case 'n':
			fmt.Fprint(&b, r.IntN(12))
		case 't':
			fmt.Fprintf(&b, "'%s'", words[r.IntN(len(words))])
		case 'm':
			fmt.Fprintf(&b, "%d.%02d", r.IntN(60), r.IntN(100))
		}
	}
	return b.String()
}

// fillEngine loads the same random rows into every server.
func fillEngine(t *testing.T, r *rand.Rand, dbs ...*sql.DB) {
	orNull := func(s string) string {
		if r.IntN(7) == 0 {
			return "NULL"
		}
		return s
	}
	word := func() string { return "'" + words[r.IntN(len(words))] + "'" }
	money := func(limit int) string { return fmt.Sprintf("%d.%02d", r.IntN(2*limit)-limit, r.IntN(100)) }
	at := func() string {
		return fmt.Sprintf("'2026-%02d-%02d %02d:%02d:00.5'", r.IntN(12)+1, r.IntN(28)+1, r.IntN(24), r.IntN(60))
	}
	ins := map[string][]string{}
	add := func(table string, vals ...any) {
		s := fmt.Sprintln(vals...)
		ins[table] = append(ins[table], "("+strings.ReplaceAll(strings.TrimSpace(s), " \x00 ", ",")+")")
	}
	for w := 1; w <= 3; w++ {
		for d := 1; d <= 3; d++ {
			for id := 1; id <= 40; id++ {
				add("cust", w, "\x00", d, "\x00", id, "\x00", orNull(word()), "\x00", orNull(word()), "\x00", orNull(money(5000)), "\x00",
					fmt.Sprintf("0.%04d", r.IntN(10000)), "\x00", orNull(at()), "\x00", orNull("'"+text(r)[:0]+"n"+"'"))
				n := r.IntN(6)
				add("ord", w, "\x00", d, "\x00", id, "\x00", orNull(fmt.Sprint(r.IntN(40)+1)), "\x00", orNull(fmt.Sprint(r.IntN(9))), "\x00", orNull(at()), "\x00", n)
				for l := 1; l <= n; l++ {
					add("line", w, "\x00", d, "\x00", id, "\x00", l, "\x00", orNull(fmt.Sprint(r.IntN(12))), "\x00", orNull(fmt.Sprint(r.IntN(10))), "\x00", orNull(money(300)))
				}
			}
		}
	}
	for range 150 {
		add("hist", orNull(fmt.Sprint(r.IntN(40)+1)), "\x00", r.IntN(3)+1, "\x00", r.IntN(3)+1, "\x00", orNull(at()), "\x00", orNull(money(50)), "\x00", orNull(word()))
	}
	for i, w := range []string{"BAR", "able", "Ésé", "ßuper", "日本", "", "zz", "q1", "Q2", "q10"} {
		add("name", "'"+w+"'", "\x00", i, "\x00", orNull(money(60)))
	}
	for _, d := range dbs {
		for _, table := range []string{"cust", "ord", "line", "hist", "name"} {
			exec(t, d, "INSERT INTO "+table+" VALUES "+strings.Join(ins[table], ","))
		}
	}
}

// scratch makes the name of a database on the MySQL server unique, because
// several parts of the tests may run at the same time.
func scratch(schema string) string { return fmt.Sprintf("%s_%d", schema, os.Getpid()) }

func mysqlForTest(t *testing.T, schema string) *sql.DB {
	dsn := os.Getenv("MYSQL_DSN")
	if dsn == "" {
		t.Skip("set MYSQL_DSN to compare with MySQL")
	}
	admin, err := sql.Open("mysql", dsn)
	if err != nil {
		t.Fatal(err)
	}
	exec(t, admin, "DROP DATABASE IF EXISTS "+schema)
	exec(t, admin, "CREATE DATABASE "+schema)
	my, err := sql.Open("mysql", dsn+schema)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		my.Close()
		admin.Exec("DROP DATABASE " + schema)
		admin.Close()
	})
	return my
}

// TestEngineAgainstMySQL runs queries and writes on both servers and compares
// all results, column types and, after the writes, tables.
func TestEngineAgainstMySQL(t *testing.T) {
	my := mysqlForTest(t, scratch("fundb_engine"))
	fun := open(t, true)
	for _, c := range engineTables {
		exec(t, my, c)
		exec(t, fun, c)
	}
	r := rand.New(rand.NewPCG(3, 4))
	fillEngine(t, r, my, fun)
	compared, wrong := 0, map[string]bool{}
	compare := func(q, sent string) {
		if wrong[q] {
			return
		}
		a, b := rows(t, my, sent), rows(t, fun, sent)
		if !strings.Contains(q, "ORDER BY") {
			slices.Sort(a)
			slices.Sort(b)
		}
		compared += len(a)
		if !reflect.DeepEqual(a, b) {
			wrong[q] = true
			t.Errorf("%s\n  MySQL %d rows, FunDB %d", sent, len(a), len(b))
			for i := range max(len(a), len(b)) {
				if i >= len(a) || i >= len(b) || a[i] != b[i] {
					t.Errorf("  row %d: MySQL %q, FunDB %q", i, a[min(i, len(a)):min(i+1, len(a))], b[min(i, len(b)):min(i+1, len(b))])
					break
				}
			}
		}
	}
	round := func(n int) {
		for range n {
			for _, q := range engineQueries {
				compare(q, fillParams(r, q))
			}
		}
	}
	round(25)
	for _, q := range engineQueries {
		sent := fillParams(r, q)
		if strings.Contains(q, "GROUP BY e") {
			continue // MySQL narrows d+1 to INT when it groups in a temporary table
		}
		if a, b := typeNames(t, my, sent), typeNames(t, fun, sent); !slices.Equal(a, b) {
			t.Errorf("%s: column types\n  %v in MySQL\n  %v in FunDB", sent, a, b)
		}
	}
	for range 30 {
		for _, q := range engineWrites {
			sent := fillParams(r, q)
			ra, ea := my.Exec(sent)
			rb, eb := fun.Exec(sent)
			if (ea == nil) != (eb == nil) {
				t.Errorf("%s: MySQL %v, FunDB %v", sent, ea, eb)
			} else if ea == nil {
				na, _ := ra.RowsAffected()
				if nb, _ := rb.RowsAffected(); na != nb {
					t.Errorf("%s: %d rows affected in MySQL, %d in FunDB", sent, na, nb)
				}
			}
		}
	}
	for _, table := range []string{"cust", "ord", "line", "hist", "name"} {
		compare("SELECT * FROM "+table, "SELECT * FROM "+table)
	}
	round(5)
	t.Logf("%d result rows compared", compared)
}

func typeNames(t *testing.T, d *sql.DB, q string) (out []string) {
	r, err := d.Query(q)
	if err != nil {
		t.Fatalf("%s: %v", q, err)
	}
	defer r.Close()
	cols, _ := r.ColumnTypes()
	for _, c := range cols {
		s := c.Name() + " " + c.DatabaseTypeName()
		if p, scale, ok := c.DecimalSize(); ok && p > 0 && c.DatabaseTypeName() == "DECIMAL" {
			s += fmt.Sprintf(" scale %d", scale)
		}
		out = append(out, s)
	}
	return out
}

// TestBulkLoad checks that large transactions fail unless the client asked for
// them to be split.
//
// Not parallel: DDL of other tests would abort its transactions.
func TestBulkLoad(t *testing.T) {
	c := open(t, false)
	c.SetMaxOpenConns(1)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, s VARCHAR(10000))")
	load := func() error {
		exec(t, c, "ROLLBACK")
		exec(t, c, "BEGIN")
		for i := range 15 {
			q := "INSERT INTO t VALUES "
			for j := range 100 {
				q += fmt.Sprintf("(%d,'%s'),", i*100+j, strings.Repeat("x", 10000))
			}
			if _, err := c.Exec(q[:len(q)-1]); err != nil {
				return err
			}
		}
		_, err := c.Exec("COMMIT")
		return err
	}
	// Too large for one transaction or, on a slow machine, too slow.
	if err := load(); !hasCode(err, 1197) && !hasCode(err, 1213) {
		t.Fatalf("15 MB in one transaction: %v", err)
	}
	exec(t, c, "ROLLBACK")
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t")
	exec(t, c, "SET fundb_bulk_load = ON")
	if err := load(); err != nil {
		t.Fatal(err)
	}
	want(t, c, []string{"1500|1"}, "SELECT COUNT(*), @@fundb_bulk_load FROM t")
	fails(t, c, 1231, "SET GLOBAL fundb_bulk_load = 2")
}

// TestEngine checks a few results against fixed values, without a MySQL server.
func TestEngine(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		for _, q := range engineTables {
			exec(t, c, q)
		}
		exec(t, c, `INSERT INTO cust VALUES (1,1,1,'Zoë','BAR',10.5,0.1,'2026-01-02 03:04:05','n'),(1,1,2,'Ann','bär',-0.05,0.25,NULL,NULL),
			(1,1,3,'Bob','ABLE',0,0,NULL,NULL)`)
		exec(t, c, "INSERT INTO ord VALUES (1,1,1,1,NULL,'2026-01-01 00:00:00.123',2),(1,1,2,1,5,NULL,0),(1,1,3,2,5,NULL,1)")
		exec(t, c, "INSERT INTO line VALUES (1,1,1,1,7,5,1.25),(1,1,1,2,8,5,2.50),(1,1,3,1,7,1,NULL)")
		want(t, c, []string{"2|Ann|-0.05", "1|Zoë|10.50"}, "SELECT id, first, bal FROM cust WHERE w=? AND d=? AND last=? ORDER BY first", 1, 1, "bar")
		want(t, c, []string{"2|NULL"}, "SELECT id, at FROM ord WHERE w=1 AND d=1 AND c=? ORDER BY id DESC LIMIT 1", 1)
		want(t, c, []string{"3.75|1.875000|2"}, "SELECT SUM(amount), AVG(amount), COUNT(DISTINCT item) FROM line")
		want(t, c, []string{"1|2|3.75", "2|0|NULL", "3|1|NULL"},
			"SELECT o.id, COUNT(l.n), SUM(amount) FROM ord o LEFT JOIN line l ON l.w=o.w AND l.d=o.d AND l.o=o.id GROUP BY o.w, o.d, o.id ORDER BY o.id")
		want(t, c, []string{"3"}, "SELECT id FROM cust c WHERE NOT EXISTS (SELECT 1 FROM ord WHERE c=c.id)")

		affected(t, c, 1, "INSERT INTO hist VALUES (?,?,?,NOW(),?,?)", 1, 1, 1, 9.999, "x")
		affected(t, c, 1, "INSERT INTO hist VALUES (?,?,?,NOW(),?,?)", 1, 1, 1, "9.999", "x")
		want(t, c, []string{"1|1|1|10.00|x", "1|1|1|10.00|x"}, "SELECT c, d, w, amount, data FROM hist")
		want(t, c, []string{"2"}, "SELECT COUNT(*) FROM (SELECT * FROM hist) h WHERE at > '2026-01-01'")
		affected(t, c, 1, "DELETE FROM hist WHERE c=1 LIMIT 1")
		want(t, c, []string{"1"}, "SELECT COUNT(*) FROM hist")

		affected(t, c, 1, "UPDATE cust SET bal=bal-?, last=? WHERE w=1 AND d=1 AND id=3", 1.005, "Bar")
		want(t, c, []string{"-1.01"}, "SELECT bal FROM cust WHERE w=1 AND d=1 AND id=3")
		want(t, c, []string{"3"}, "SELECT COUNT(*) FROM cust WHERE w=1 AND d=1 AND last='BAR'")
		affected(t, c, 1, "UPDATE ord SET id=9 WHERE w=1 AND d=1 AND id=3")
		fails(t, c, 1062, "UPDATE ord SET id=9 WHERE w=1 AND d=1 AND id=2")
		exec(t, c, "INSERT INTO name VALUES ('Žluť', 1, 5)")
		fails(t, c, 1062, "INSERT INTO name VALUES ('zlut', 1, 5)")
		fails(t, c, 1242, "SELECT (SELECT id FROM ord)")
		fails(t, c, 1264, "INSERT INTO hist (amount) VALUES (10000)")
		fails(t, c, 1366, "INSERT INTO hist (amount) VALUES ('ten')")
	})
}
