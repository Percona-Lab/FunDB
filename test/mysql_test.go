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

// The statements sysbench's oltp_read_only and oltp_read_write use, plus
// variations, all on table q (id, k, u, c, v).
var queries = []string{
	"SELECT c FROM q WHERE id BETWEEN ? AND ?",
	"SELECT SUM(k) FROM q WHERE id BETWEEN ? AND ?",
	"SELECT c FROM q WHERE id BETWEEN ? AND ? ORDER BY c, id",
	"SELECT DISTINCT k FROM q WHERE id BETWEEN ? AND ? ORDER BY k",
	"SELECT DISTINCT k FROM q WHERE id BETWEEN ? AND ? ORDER BY k DESC LIMIT 3 OFFSET 1",
	"SELECT id, v FROM q WHERE id BETWEEN ? AND ? ORDER BY v DESC, id DESC",
	"SELECT id, k AS z FROM q WHERE id BETWEEN ? AND ? ORDER BY z, 1 DESC LIMIT 7",
	"SELECT id FROM q WHERE id BETWEEN ? AND ? ORDER BY id DESC LIMIT 5",
	"SELECT id FROM q WHERE id BETWEEN ? AND ? ORDER BY u, id",
	"SELECT id FROM q WHERE id BETWEEN ? AND ? ORDER BY id, c LIMIT 2 OFFSET 3",
	"SELECT COUNT(*), COUNT(k), SUM(k), MIN(k), MAX(k), SUM(u), MIN(u), MAX(u) FROM q WHERE id BETWEEN ? AND ?",
	"SELECT SUM(k) FROM q WHERE id BETWEEN ? AND ? ORDER BY id LIMIT 1",
	"SELECT DISTINCT * FROM q WHERE id BETWEEN ? AND ? ORDER BY id",
}

// How many different values DISTINCT keeps is fixed; which spelling of equal
// ones is not. These are compared by collation-insensitive properties.
var distinctText = "SELECT DISTINCT c FROM q WHERE id BETWEEN ? AND ? ORDER BY c"

const createQ = "CREATE TABLE q (id INT PRIMARY KEY, k INT, u BIGINT UNSIGNED, c CHAR(40) NOT NULL, v VARCHAR(40))"

// text returns strings that are hard to sort: accents, case, punctuation,
// scripts, combining marks, contractions and characters outside the BMP.
func text(r *rand.Rand) string {
	alphabet := []rune("aAáÄbBcCčzZ09 -_.,'ßæœøĳñłİıΩωСсжאب中文日本ーかカがガ한글\u0301\u0308\u200d😀🏳𝒳ﬁⅣ①")
	var b strings.Builder
	for range r.IntN(6) {
		b.WriteRune(alphabet[r.IntN(len(alphabet))])
	}
	return b.String()
}

func fillQ(t *testing.T, n int, dbs ...*sql.DB) {
	r := rand.New(rand.NewPCG(1, 2))
	null := func(v any) any {
		if r.IntN(8) == 0 {
			return nil
		}
		return v
	}
	for i := 1; i <= n; i += 50 {
		var args []any
		for j := range 50 {
			args = append(args, i+j, null(r.IntN(2000)-1000), null(uint64(r.IntN(4))*(1<<62)+uint64(r.IntN(9))), text(r), null(text(r)))
		}
		for _, d := range dbs {
			exec(t, d, "INSERT INTO q VALUES (?,?,?,?,?)"+strings.Repeat(",(?,?,?,?,?)", 49), args...)
		}
	}
}

func TestQueries(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, createQ)
		want(t, c, []string{"0|NULL|NULL"}, "SELECT COUNT(*), SUM(k), MAX(u) FROM q")
		exec(t, c, `INSERT INTO q VALUES (1,5,18446744073709551615,'b','x'),(2,NULL,18446744073709551615,'B',NULL),
			(3,-7,1,'á','y'),(4,5,NULL,'a','x'),(5,2147483647,0,'','X')`)
		want(t, c, []string{"2147483650"}, "SELECT SUM(k) FROM q WHERE id BETWEEN ? AND ?", 1, 5)
		want(t, c, []string{"36893488147419103231"}, "SELECT SUM(u) FROM q")
		want(t, c, []string{"5|4|-7|2147483647|0|18446744073709551615"}, "SELECT COUNT(*),COUNT(k),MIN(k),MAX(k),MIN(u),MAX(u) FROM q")
		want(t, c, []string{"", "á", "a", "b", "B"}, "SELECT c FROM q WHERE id BETWEEN ? AND ? ORDER BY c", 1, 5)
		want(t, c, []string{"", "á", "b"}, "SELECT DISTINCT c FROM q WHERE id BETWEEN ? AND ? ORDER BY c", 1, 5)
		want(t, c, []string{"5", "4", "1", "3", "2"}, "SELECT id FROM q ORDER BY k DESC, id DESC")
		want(t, c, []string{"NULL", "x"}, "SELECT DISTINCT v FROM q ORDER BY v LIMIT 2")
		want(t, c, []string{"4", "5"}, "SELECT id FROM q ORDER BY 1 LIMIT 2 OFFSET 3")
		fails(t, c, 1054, "SELECT id FROM q ORDER BY nope")
		fails(t, c, 1054, "SELECT id FROM q ORDER BY 2")
	})
}

// TestAgainstMySQL compares results with a MySQL server, given as a
// go-sql-driver DSN without a database, for example root@tcp(127.0.0.1:3307)/
func TestAgainstMySQL(t *testing.T) {
	dsn := os.Getenv("MYSQL_DSN")
	if dsn == "" {
		t.Skip("set MYSQL_DSN to compare with MySQL")
	}
	admin, err := sql.Open("mysql", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	exec(t, admin, "CREATE DATABASE IF NOT EXISTS "+scratch("fundb_compare"))
	defer admin.Exec("DROP DATABASE " + scratch("fundb_compare"))
	my, err := sql.Open("mysql", dsn+scratch("fundb_compare"))
	if err != nil {
		t.Fatal(err)
	}
	defer my.Close()
	fun := open(t, false)
	const n = 5000
	for _, d := range []*sql.DB{my, fun} {
		exec(t, d, createQ)
	}
	fillQ(t, n, my, fun)
	compared := 0
	for range 150 {
		lo := rand.IntN(n)
		hi := lo + rand.IntN(200)
		for _, q := range queries {
			a, b := rows(t, my, q, lo, hi), rows(t, fun, q, lo, hi)
			compared += len(a)
			if !reflect.DeepEqual(a, b) {
				for i := range a {
					if i >= len(b) || a[i] != b[i] {
						t.Fatalf("%s [%d,%d]: row %d of %d/%d: MySQL %q, FunDB %q", q, lo, hi, i, len(a), len(b), a[i], b[min(i, len(b)-1)])
					}
				}
				t.Fatalf("%s [%d,%d]: MySQL %d rows, FunDB %d", q, lo, hi, len(a), len(b))
			}
		}
		a, b := rows(t, my, distinctText, lo, hi), rows(t, fun, distinctText, lo, hi)
		if len(a) != len(b) {
			t.Fatalf("%s [%d,%d]: MySQL %d rows, FunDB %d", distinctText, lo, hi, len(a), len(b))
		}
		for i := range a {
			if a[i] == b[i] {
				continue
			}
			var same int
			if err := my.QueryRow("SELECT CAST(? AS CHAR(40)) = CAST(? AS CHAR(40))", a[i], b[i]).Scan(&same); err != nil || same != 1 {
				t.Fatalf("%s: row %d: MySQL %q, FunDB %q (%v)", distinctText, i, a[i], b[i], err)
			}
		}
	}
	// The same through result metadata: type and nullability of every column.
	for _, q := range queries {
		if a, b := types(t, my, q), types(t, fun, q); !slices.Equal(a, b) {
			t.Errorf("%s: column types %v in MySQL, %v in FunDB", q, a, b)
		}
	}
	t.Logf("%d result rows identical", compared)
}

func types(t *testing.T, d *sql.DB, q string) []string {
	r, err := d.Query(q, 1, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer r.Close()
	cols, _ := r.ColumnTypes()
	var out []string
	for _, c := range cols {
		null, _ := c.Nullable()
		out = append(out, fmt.Sprintf("%s %s null=%v", c.Name(), c.DatabaseTypeName(), null))
	}
	return out
}
