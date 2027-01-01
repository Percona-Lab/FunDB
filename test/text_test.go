package test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"os"
	"reflect"
	"regexp"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// words for the texts of TestTextLikeMySQL: some are common, some are stopwords or too short,
// and some differ only in case or accents or begin alike.
var vocabulary = strings.Fields(`red red red red green green green blue blue yellow of of the the in is it a x no Red RED réd rédo redo
	redgreen green_house greenhouse blues café cafe CAFÉ naïve straße strasse 42 1234 don't it's data database Datenbank データベース データ 東京都 東京 京都 emoji😀face
	alpha beta gamma delta epsilon zeta`)

func document(r *rand.Rand) string {
	var b strings.Builder
	for range r.IntN(14) {
		b.WriteString(vocabulary[r.IntN(len(vocabulary))])
		b.WriteString([]string{" ", " ", " ", " ", ", ", ". ", "-", "\n", "/", "  "}[r.IntN(10)])
	}
	return b.String()
}

// short finds a phrase with a single letter.
var short = regexp.MustCompile(`"([^"]* )?[ax]( [^"]*)?"`)

// textQuery returns a search. No word comes twice, because MySQL then counts the rows that
// have it twice and gives other ranks.
func textQuery(r *rand.Rand, boolean bool) string {
	words := slices.Clone(vocabulary)
	seen := map[string]bool{}
	word := func() string {
		for {
			w := words[r.IntN(len(words))]
			k := strings.NewReplacer("é", "e", "ï", "i", "ß", "ss", "'", " ").Replace(strings.ToLower(w))
			// MySQL does not take words apart that some characters above U+FFFF separate.
			if !seen[k] && !strings.Contains(k, " ") && !strings.Contains(k, "😀") {
				seen[k] = true
				return w
			}
		}
	}
	phrase := func() string {
		out := []string{word()}
		for range r.IntN(3) {
			out = append(out, word())
		}
		return `"` + strings.Join(out, " ") + `"`
	}
	if !boolean {
		var out []string
		for range 1 + r.IntN(4) {
			if r.IntN(6) == 0 {
				out = append(out, phrase())
			} else {
				out = append(out, word())
			}
		}
		return strings.Join(out, " ")
	}
	quoted := false
	var list func(depth int) string
	list = func(depth int) string {
		var out []string
		for range 1 + r.IntN(4) {
			x := []string{"", "", "", "", "+", "+", "+", "-", ">", "<", "~"}[r.IntN(11)]
			switch n := r.IntN(12); {
			case n == 0 && depth < 2:
				x += "(" + list(depth+1) + ")"
			case n == 1:
				x, quoted = x+phrase(), true
			case n == 2:
				x, quoted = x+phrase()+fmt.Sprint(" @", 1+r.IntN(6)), true
			case n < 5 && !quoted:
				w := []rune(word())
				p := string(w[:1+r.IntN(len(w))])
				if seen["*"+strings.ToLower(p)] || seen[strings.ToLower(p)] && p != string(w) {
					p = string(w)
				}
				x += p + "*"
			default:
				x += word()
			}
			out = append(out, x)
		}
		return strings.Join(out, " ")
	}
	return list(0)
}

// Every search has to find the same rows as in MySQL and to give them the same rank.
func TestTextLikeMySQL(t *testing.T) {
	dsn := os.Getenv("MYSQL_DSN")
	if dsn == "" {
		t.Skip("set MYSQL_DSN to compare with MySQL")
	}
	t.Parallel()
	my, err := sql.Open("mysql", dsn)
	if err != nil {
		t.Fatal(err)
	}
	defer my.Close()
	my.SetMaxOpenConns(1)
	c := open(t, true)
	other := scratch("fundb_text")
	exec(t, my, "DROP DATABASE IF EXISTS "+other)
	exec(t, my, "CREATE DATABASE "+other)
	exec(t, my, "USE "+other)
	defer my.Exec("DROP DATABASE " + other)
	for i, def := range []string{
		"a TEXT, b VARCHAR(100), FULLTEXT KEY (a)",
		"a TEXT, b VARCHAR(400), FULLTEXT KEY (a, b)",
		"a TEXT COLLATE utf8mb4_0900_as_cs, b TEXT, FULLTEXT KEY (a)",
		"a TEXT COLLATE utf8mb4_bin, b TEXT, FULLTEXT KEY (a)",
		"a TEXT, b TEXT, FULLTEXT KEY (a) WITH PARSER ngram",
	} {
		name := fmt.Sprint("t", i)
		r := rand.New(rand.NewPCG(uint64(i), 7))
		for _, d := range []*sql.DB{my, c} {
			exec(t, d, "CREATE TABLE "+name+" (id INT PRIMARY KEY, "+def+") CHARSET utf8mb4")
		}
		var more, vals = strings.Repeat(",(?,?,?)", 99), []any{}
		for id := range 100 {
			vals = append(vals, id, document(r), document(r))
			if id%30 == 7 {
				vals[len(vals)-2] = nil
			}
		}
		for _, d := range []*sql.DB{my, c} {
			exec(t, d, "INSERT INTO "+name+" VALUES (?,?,?)"+more, vals...)
		}
		exec(t, my, "ANALYZE TABLE "+name) // the number of rows counts for ranks
		cols := "a"
		if i == 1 {
			cols = "b, a" // in any order
		}
		wrong, rowsWrong := 0, 0
		compared := 0
		for n := range 600 {
			boolean, mode := n%3 != 0, ""
			if boolean {
				mode = " IN BOOLEAN MODE"
			}
			text := textQuery(r, boolean)
			if strings.Contains(text, `"`) && strings.Contains(text, "*") || i == 4 && (short.MatchString(text) || strings.Contains(text, "*")) || i == 3 && strings.Contains(text, `"`) || i == 2 && strings.ContainsAny(text, "*データ東京都") {
				// MySQL does not find any row for a prefix that comes after a phrase. With
				// a collation that tells accents apart, it misses rows with prefixes and Japanese,
				// and with a binary one some phrases. With ngrams, it finds nothing for a phrase with a single letter in it, and
				// every word is a phrase.
				continue
			}
			match := "MATCH (" + cols + ") AGAINST ('" + strings.ReplaceAll(text, "'", "''") + "'" + mode + ")"
			for n, q := range []string{
				"SELECT id FROM " + name + " WHERE " + match + " ORDER BY id",
				"SELECT id, ROUND(" + match + ", 3) FROM " + name + " ORDER BY id",
			} {
				if n == 1 && (i == 4 || strings.ContainsAny(text, "*~") || strings.Contains(text, ">(") || strings.Contains(text, "<(")) {
					break // see textSearch
				}
				compared++
				want, errMy := query(my, q)
				got, err := query(c, q)
				if (err != nil) != (errMy != nil) || !reflect.DeepEqual(got, want) {
					if len(got) != len(want) || strings.HasPrefix(q, "SELECT id FROM") {
						rowsWrong++
						for _, id := range slices.Concat(only(got, want), only(want, got)) {
							t.Logf("%q", rows(t, c, "SELECT * FROM "+name+" WHERE id = "+id))
						}
						t.Errorf("OTHER ROWS %s\n%d %v %v\nMySQL: %d %v %v", q, len(got), only(got, want), err, len(want), only(want, got), errMy)
						break
					}
					if wrong++; wrong < 12 {
						t.Errorf("%s\n%v %v\nMySQL: %v %v", q, only(got, want), err, only(want, got), errMy)
					}
					break
				}
			}
		}
		t.Logf("table %d: %d of %d results differ, %d have other rows", i, wrong+rowsWrong, compared, rowsWrong)
	}
}

// only returns what is only in a.
func only(a, b []string) (out []string) {
	for _, x := range a {
		if !slices.Contains(b, x) {
			out = append(out, x)
		}
	}
	return out
}

func query(d *sql.DB, q string) (out []string, err error) {
	r, err := d.QueryContext(context.Background(), q)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	cols, err := r.Columns()
	if err != nil {
		return nil, err
	}
	for r.Next() {
		vals, to := make([]sql.NullString, len(cols)), make([]any, len(cols))
		for i := range vals {
			to[i] = &vals[i]
		}
		if err := r.Scan(to...); err != nil {
			return nil, err
		}
		line := ""
		for _, v := range vals {
			line += v.String + " "
		}
		out = append(out, line)
	}
	return out, r.Err()
}

func TestText(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		is := func(want []string, q string, args ...any) {
			t.Helper()
			if got := rows(t, c, q, args...); !slices.Equal(got, want) {
				t.Errorf("%s: %q, want %q", q, got, want)
			}
		}
		exec(t, c, "CREATE TABLE a (id INT AUTO_INCREMENT PRIMARY KEY, title VARCHAR(200), body TEXT, kind INT, KEY (kind), FULLTEXT KEY ft (title, body))")
		exec(t, c, `INSERT INTO a (title, body, kind) VALUES ('MySQL Tutorial', 'DBMS stands for DataBase ...', 1), ('How To Use MySQL Well', 'After you went through a ...', 1),
			('Optimizing MySQL', 'In this tutorial, we show ...', 2), ('1001 MySQL Tricks', '1. Never run mysqld as root. 2. ...', 2),
			('MySQL vs. YourSQL', 'In the following database comparison ...', 3), ('MySQL Security', 'When configured properly, MySQL ...', 3), (NULL, NULL, 4)`)
		is([]string{"1", "5"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('database' IN NATURAL LANGUAGE MODE)")
		is([]string{"6", "1", "2"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST (? IN BOOLEAN MODE) LIMIT 3", "+mysql -yoursql")
		is([]string{"6"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('mysql') ORDER BY MATCH (title, body) AGAINST ('mysql') DESC LIMIT 1")
		is([]string{"6"}, "SELECT id FROM a ORDER BY MATCH (title, body) AGAINST ('mysql') DESC LIMIT 1")
		is([]string{"5"}, "SELECT COUNT(*) FROM a WHERE MATCH (title, body) AGAINST ('+mysql -yoursql' IN BOOLEAN MODE)")
		is([]string{"3"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('tutorial') AND kind = 2")
		is([]string{"1", "3", "4"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('tutorial') OR id = 4 ORDER BY id")
		is([]string{"2"}, "SELECT COUNT(*) FROM a WHERE MATCH (title, body) AGAINST ('tutorial') > 0")
		is(nil, "SELECT id FROM a WHERE MATCH (title, body) AGAINST (NULL)")
		is([]string{"1", "2"}, "SELECT kind FROM a WHERE MATCH (title, body) AGAINST ('tutorial') ORDER BY kind")
		is([]string{"1"}, "SELECT MIN(id) FROM a WHERE MATCH (title, body) AGAINST ('mysql')")
		is([]string{"6"}, "SELECT MAX(id) FROM a WHERE MATCH (title, body) AGAINST ('mysql')")
		is([]string{"1", "3", "5"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('yoursql tutorial') ORDER BY id")
		// The words of the rows found first lead to others.
		if got := rows(t, c, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('yoursql' WITH QUERY EXPANSION)"); len(got) != 6 || got[0] != "5" {
			t.Errorf("query expansion: %v", got)
		}
		exec(t, c, "CREATE TABLE k (kind INT PRIMARY KEY, name VARCHAR(20), FULLTEXT KEY (name))")
		exec(t, c, "INSERT INTO k VALUES (1, 'first kind'), (2, 'second kind'), (3, 'third kind')")
		is([]string{"1|first kind", "3|second kind"}, "SELECT a.id, k.name FROM a JOIN k USING (kind) WHERE MATCH (a.title, a.body) AGAINST ('tutorial') AND MATCH (k.name) AGAINST ('+kind' IN BOOLEAN MODE) ORDER BY a.id")
		is([]string{"1|1", "2|1", "3|0"}, "SELECT k.kind, COUNT(a.id) FROM k LEFT JOIN a ON a.kind = k.kind AND MATCH (a.title, a.body) AGAINST ('tutorial') GROUP BY k.kind ORDER BY 1")
		is([]string{"1", "2"}, "SELECT kind FROM k WHERE EXISTS (SELECT 1 FROM a WHERE a.kind = k.kind AND MATCH (title, body) AGAINST ('tutorial')) ORDER BY 1")

		fails(t, c, 1191, "SELECT * FROM a WHERE MATCH (title) AGAINST ('x')")
		fails(t, c, 1191, "SELECT * FROM a WHERE MATCH (kind) AGAINST ('x')")
		fails(t, c, 1210, "SELECT * FROM a WHERE MATCH (title, body) AGAINST (title)")
		fails(t, c, 1064, "SELECT * FROM a WHERE MATCH (title, body) AGAINST ('+-x' IN BOOLEAN MODE)")
		fails(t, c, 1064, "SELECT * FROM a WHERE MATCH (title, body) AGAINST ('(x' IN BOOLEAN MODE)")
		fails(t, c, 1283, "CREATE TABLE bad (n INT, FULLTEXT KEY (n))")
		fails(t, c, 1128, "CREATE TABLE bad (n TEXT, FULLTEXT KEY (n) WITH PARSER nosuch)")

		// Changes, also those of the transaction itself.
		one, err := c.Conn(context.Background())
		if err != nil {
			t.Fatal(err)
		}
		defer one.Close()
		found := func(q querier, word string) string {
			return strings.Join(rows(t, q, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('"+word+"') ORDER BY id"), ",")
		}
		exec(t, one, "START TRANSACTION")
		exec(t, one, "INSERT INTO a (id, title) VALUES (100, 'unicorn')")
		exec(t, one, "UPDATE a SET body = 'unicorn unicorn' WHERE id = 2")
		exec(t, one, "SAVEPOINT s")
		exec(t, one, "DELETE FROM a WHERE MATCH (title, body) AGAINST ('unicorn') AND id > 50")
		if in, out := found(one, "unicorn"), found(c, "unicorn"); in != "2" || out != "" {
			t.Errorf("own changes: %q, those of others: %q", in, out)
		}
		exec(t, one, "ROLLBACK TO s")
		if in := found(one, "unicorn"); in != "2,100" {
			t.Errorf("after ROLLBACK TO: %q", in)
		}
		exec(t, one, "COMMIT")
		if out := found(c, "unicorn"); out != "2,100" {
			t.Errorf("after COMMIT: %q", out)
		}
		exec(t, c, "UPDATE a SET id = 101, kind = 9 WHERE MATCH (title, body) AGAINST ('+unicorn' IN BOOLEAN MODE) AND id = 100")
		is([]string{"2", "101"}, "SELECT id FROM a WHERE MATCH (title, body) AGAINST ('unicorn') ORDER BY id")
		exec(t, c, "REPLACE INTO a (id, title) VALUES (101, 'dragon')")
		exec(t, c, "INSERT INTO a (id, title) VALUES (101, 'x') ON DUPLICATE KEY UPDATE title = CONCAT(title, ' phoenix')")
		if a, b := found(c, "unicorn"), found(c, "phoenix"); a != "2" || b != "101" {
			t.Errorf("after REPLACE: %q, after ON DUPLICATE KEY UPDATE: %q", a, b)
		}

		// Definitions
		exec(t, c, "ALTER TABLE a ADD COLUMN extra TEXT, ADD FULLTEXT INDEX more (body)")
		is([]string{"1"}, "SELECT id FROM a WHERE MATCH (body) AGAINST ('dbms')")
		exec(t, c, "ALTER TABLE a DROP COLUMN title")
		is([]string{"1"}, "SELECT id FROM a WHERE MATCH (body) AGAINST ('dbms')")
		exec(t, c, "ALTER TABLE a DROP INDEX ft")
		exec(t, c, "ALTER TABLE a DROP INDEX more")
		fails(t, c, 1191, "SELECT id FROM a WHERE MATCH (body) AGAINST ('dbms')")
		exec(t, c, "CREATE FULLTEXT INDEX again ON a (body) WITH PARSER ngram")
		is([]string{"1"}, "SELECT id FROM a WHERE MATCH (body) AGAINST ('dbms' IN BOOLEAN MODE)")
		if def := rows(t, c, "SHOW CREATE TABLE a")[0]; !strings.Contains(def, "FULLTEXT KEY `again` (`body`) /*!50100 WITH PARSER `ngram` */") {
			t.Error(def)
		}
		exec(t, c, "SET SESSION innodb_ft_enable_stopword = 1")
		exec(t, c, "TRUNCATE TABLE a")
		is(nil, "SELECT id FROM a WHERE MATCH (body) AGAINST ('dbms' IN BOOLEAN MODE)")
		exec(t, c, "CREATE TEMPORARY TABLE tmp (id INT PRIMARY KEY, a TEXT, FULLTEXT KEY (a))")
	})
}

// A longer list of rows is read in pieces, and phrases have to be found in long texts.
func TestTextLarge(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE TABLE l (id INT PRIMARY KEY, a MEDIUMTEXT, n INT, FULLTEXT KEY (a))")
	for i := 0; i < 12000; i += 1000 {
		var b strings.Builder
		for id := i; id < i+1000; id++ {
			fmt.Fprintf(&b, ",(%d,'common %s word%d', %d)", id, strings.Repeat("often ", id%5), id%1000, id%10)
		}
		exec(t, c, "INSERT INTO l VALUES "+b.String()[1:])
	}
	for q, want := range map[string]string{
		"+common":                  "12000",
		"+common +word77":          "12",
		"+common -often":           "2400",
		`"common often often"`:     "7200",
		`"often word123"`:          "12",
		"word1*":                   "1332",
		`+common +word77 +often`:   "12",
		`"word77 common" @3 often`: "9600",
	} {
		if got := rows(t, c, "SELECT COUNT(*) FROM l WHERE MATCH (a) AGAINST ('"+q+"' IN BOOLEAN MODE)"); got[0] != want {
			t.Errorf("%s: %v rows, want %s", q, got, want)
		}
		if got := rows(t, c, "SELECT COUNT(n) FROM l WHERE MATCH (a) AGAINST ('"+q+"' IN BOOLEAN MODE) AND n >= 0"); got[0] != want {
			t.Errorf("%s: %v rows with n, want %s", q, got, want)
		}
	}
	exec(t, c, "INSERT INTO l VALUES (20000, CONCAT(REPEAT('many times ', 100000), ' the end of it all'), 1), (20001, CONCAT(REPEAT('many times ', 100000), ' end times'), 1)")
	for q, want := range map[string]string{`"times end"`: "20001 ", `"times the end"`: "20000 ", `"many times" @2`: "20000 20001 ", `"times times"`: ""} {
		got := ""
		for _, id := range rows(t, c, "SELECT id FROM l WHERE MATCH (a) AGAINST ('"+q+"' IN BOOLEAN MODE) ORDER BY id") {
			got += id + " "
		}
		if got != want {
			t.Errorf("%s: %q, want %q", q, got, want)
		}
	}
}

// An index is built while others write, and searches are right all the time.
func TestTextOnline(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE TABLE o (id INT PRIMARY KEY, a TEXT)")
	for i := 0; i < 6000; i += 500 {
		var b strings.Builder
		for id := i; id < i+500; id++ {
			fmt.Fprintf(&b, ",(%d,'start w%03d middle w%03d')", id, id%50, id%7+100)
		}
		exec(t, c, "INSERT INTO o VALUES "+b.String()[1:])
	}
	var stop atomic.Bool
	var changes, searches atomic.Int64
	var wg sync.WaitGroup
	defer wg.Wait()
	defer stop.Store(true)
	ctx := context.Background()
	for w := range 6 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 1))
			for !stop.Load() {
				id := r.IntN(7000)
				var err error
				switch r.IntN(4) {
				case 0:
					_, err = c.ExecContext(ctx, "DELETE FROM o WHERE id = ?", id)
				case 1:
					_, err = c.ExecContext(ctx, "REPLACE INTO o VALUES (?, ?)", id, fmt.Sprintf("start w%03d", r.IntN(50)))
				default:
					_, err = c.ExecContext(ctx, "UPDATE o SET a = ? WHERE id = ?", fmt.Sprintf("other w%03d w%03d", r.IntN(50), r.IntN(9)), id)
				}
				if err != nil && !strings.Contains(err.Error(), "1213") {
					t.Error(err)
				}
				changes.Add(1)
			}
		})
	}
	same := func() {
		word := fmt.Sprintf("w%03d", searches.Add(1)%50)
		tx, err := c.BeginTx(ctx, nil)
		if err != nil {
			t.Fatal(err)
		}
		defer tx.Rollback()
		found := rows(t, tx, "SELECT id FROM o WHERE MATCH (a) AGAINST ('"+word+"') ORDER BY id")
		if want := rows(t, tx, "SELECT id FROM o WHERE a LIKE '%"+word+"%' ORDER BY id"); !reflect.DeepEqual(found, want) {
			t.Errorf("%s: %d rows found, not %d", word, len(found), len(want))
		}
	}
	for range 3 {
		exec(t, c, "CREATE FULLTEXT INDEX ft ON o (a)")
		for end := time.Now().Add(time.Second); time.Now().Before(end); {
			same()
		}
		exec(t, c, "ALTER TABLE o MODIFY id BIGINT NOT NULL") // copies the table
		same()
		exec(t, c, "ALTER TABLE o MODIFY id INT NOT NULL")
		same()
		exec(t, c, "DROP INDEX ft ON o")
	}
	exec(t, c, "ALTER TABLE o ADD FULLTEXT KEY (a)")
	stop.Store(true)
	wg.Wait()
	same()
	t.Logf("%d changes, %d searches", changes.Load(), searches.Load())
}

// What a search returns while others change the rows has to fit one moment.
func TestTextConsistent(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE TABLE m (id INT PRIMARY KEY, a TEXT, FULLTEXT KEY (a))")
	for id := range 40 {
		exec(t, c, "INSERT INTO m VALUES (?, ?)", id, []string{"ball one", "none two"}[id%2])
	}
	var wg sync.WaitGroup
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	for w := range 4 {
		wg.Go(func() { // passes the ball on
			r := rand.New(rand.NewPCG(uint64(w), 2))
			for ctx.Err() == nil {
				tx, err := c.Begin()
				if err != nil {
					t.Error(err)
					return
				}
				from, to := r.IntN(40), r.IntN(40)
				var a, b string
				err = tx.QueryRow("SELECT a FROM m WHERE id = ? FOR UPDATE", from).Scan(&a)
				if err == nil {
					err = tx.QueryRow("SELECT a FROM m WHERE id = ? FOR UPDATE", to).Scan(&b)
				}
				if err == nil {
					_, err = tx.Exec("UPDATE m SET a = CASE id WHEN ? THEN ? ELSE ? END WHERE id IN (?, ?)", from, b, a, from, to)
				}
				if err == nil {
					err = tx.Commit()
				}
				tx.Rollback()
				if err != nil && !hasCode(err, 1213) {
					t.Error(err)
				}
			}
		})
	}
	n := 0
	for ; ctx.Err() == nil; n++ {
		if got := rows(t, c, "SELECT COUNT(*), COUNT(a), SUM(a LIKE 'ball%') FROM m WHERE MATCH (a) AGAINST ('ball')"); got[0] != "20|20|20" {
			t.Fatalf("%v rows with the ball", got)
		}
	}
	wg.Wait()
	t.Logf("%d searches", n)
	// Whoever locks what a search finds has it for himself.
	one, err := c.Begin()
	if err != nil {
		t.Fatal(err)
	}
	defer one.Rollback()
	rows(t, one, "SELECT id FROM m WHERE MATCH (a) AGAINST ('ball') FOR UPDATE")
	id := rows(t, c, "SELECT id FROM m WHERE MATCH (a) AGAINST ('ball') LIMIT 1")[0]
	fails(t, c, 3572, "SELECT id FROM m WHERE id = "+id+" FOR UPDATE NOWAIT")
}

// FunDB once only remembered FULLTEXT indexes. ALTER TABLE ... FORCE builds these.
func TestTextRemembered(t *testing.T) {
	inside(t)
	t.Parallel()
	c := open(t, true)
	exec(t, c, "CREATE TABLE r (id INT PRIMARY KEY, a TEXT, FULLTEXT KEY old (a))")
	if err := db.store().AlterTable(t.Name(), "r", func(tab *store.Table) (*store.Change, error) {
		def, ix := *tab, *tab.FullText[0]
		ix.Text = nil
		def.FullText = []*store.Index{&ix}
		return &store.Change{Def: &def}, nil
	}); err != nil {
		t.Fatal(err)
	}
	exec(t, c, "INSERT INTO r VALUES (1, 'some words'), (2, 'other words')")
	fails(t, c, 1191, "SELECT id FROM r WHERE MATCH (a) AGAINST ('some')")
	exec(t, c, "ALTER TABLE r FORCE")
	if got := rows(t, c, "SELECT id FROM r WHERE MATCH (a) AGAINST ('some')"); !slices.Equal(got, []string{"1"}) {
		t.Error(got)
	}
}
