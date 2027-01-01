// Statements runs the same generated statements on several servers and compares what they answer:
// rows, the types of columns, warnings, errors, and the tables after changes.
//
//	statements [-seed N] [-count N] [-kinds LIST] [-show N] NAME=DSN NAME=DSN...
//	statements -file PATH [-show N] NAME=DSN NAME=DSN...
//
// With a file it runs the statements that are its lines instead, where a line that begins with no
// word of SQL is an expression. With one server it shows the answers. The first server is the one that is tested. The last one is right where they disagree. What
// the first one does not support yet is only counted.
package main

import (
	"maps"
	"context"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"math"
	"math/rand/v2"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"

	driver "github.com/go-sql-driver/mysql"
)

type server struct {
	name string
	c    *sql.Conn
}

// answer is what a server says to a statement.
type answer struct {
	code     uint16
	text     string
	columns  []string
	floats   []bool
	rows     [][]string
	done     string
	warnings []string
}

var atRow = regexp.MustCompile(` at row [0-9]+`)

var types = flag.Bool("types", false, "compare the types of columns too")

func main() {
	seed := flag.Uint64("seed", 1, "of the random numbers")
	count := flag.Int("count", 1000, "how many statements")
	show := flag.Int("show", 40, "how many differences are shown")
	each := flag.Int("each", 0, "how many differences of the same kind are shown; 0: all")
	kinds := flag.String("kinds", "", "the kinds of statements, separated by commas; all without it")
	database := flag.String("database", "statements", "the database, which is made anew")
	explain := flag.Bool("explain", false, "check the plans of the first server instead, which has to be FunDB")
	file := flag.String("file", "", "the statements, one in a line")
	results := flag.String("results", "", "a file for the kinds, each with how many were the same, of how many")
	flag.Parse()
	var all []server
	for _, a := range flag.Args() {
		name, dsn, _ := strings.Cut(a, "=")
		db, err := sql.Open("mysql", dsn)
		check(err)
		c, err := db.Conn(context.Background())
		check(err)
		all = append(all, server{name, c})
	}
	if *file != "" {
		fromFile(*file, all, *show)
		return
	}
	g := &generator{Rand: rand.New(rand.NewPCG(*seed, 7))}
	for _, s := range all {
		for _, q := range slices.Concat(setup, fill, joinedSetup(&generator{Rand: rand.New(rand.NewPCG(99, 8))}), zonesSetup(&generator{Rand: rand.New(rand.NewPCG(*seed, 9))}), viewsSetup) {
			if strings.Contains(q, "DATABASE") || strings.HasPrefix(q, "USE") {
				q = strings.ReplaceAll(q, "statements", *database)
			}
			if a := s.run(q); a.code != 0 {
				fmt.Printf("%s: %s\n  %d %s\n", s.name, q, a.code, a.text)
				os.Exit(1)
			}
		}
	}
	chosen := statements
	if *kinds != "" {
		chosen = nil
		for _, k := range statements {
			if slices.Contains(strings.Split(*kinds, ","), k.name) {
				chosen = append(chosen, k)
			}
		}
	}
	same, unsupported, shown := map[string]int{}, map[string]int{}, 0
	wrong, made := map[string]int{}, map[string]int{}
	why, seen := map[string]int{}, map[string]int{}
	for range *count {
		k := chosen[g.IntN(len(chosen))]
		q := k.make(g)
		if *explain {
			s := all[0]
			if k.name == "define" {
				continue
			}
			s.run("BEGIN")
			a, d := s.run(q), ""
			s.run("ROLLBACK")
			if a.code == 0 {
				d = s.explained(q, a, k.changes)
			}
			if d == "" {
				same[k.name]++
				continue
			}
			wrong[k.name]++
			if shown++; shown <= *show {
				fmt.Printf("%s\n  %s\n", q, d)
			}
			continue
		}
		made[k.name]++
		answers := make([]answer, len(all))
		for i, s := range all {
			if k.name == "define" {
				answers[i] = s.runDefinition(q)
				continue
			}
			if k.name == "views" {
				answers[i] = s.runView(q)
				continue
			}
			if !k.changes {
				answers[i] = s.run(q)
				if k.name == "joins" && strings.Contains(q, " LIMIT ") {
					// Which of the texts that are equal come first is open.
					for _, r := range answers[i].rows {
						for c, v := range r {
							r[c] = strings.ToLower(v)
						}
					}
				}
				continue
			}
			s.run("BEGIN")
			a := s.run(q)
			after := s.run(map[string]string{
				"i": "SELECT LEAST(id, 101) AS id, k, v, n FROM i1 ORDER BY i1.id",
				"u": "SELECT * FROM u1 ORDER BY id",
				"d": "SELECT * FROM d1 ORDER BY id",
				"j": "SELECT 1 AS t, id, b FROM j1 UNION ALL SELECT 2, id, b FROM j2 UNION ALL SELECT 3, id, b FROM j3 ORDER BY t, id",
				"z": "SELECT id, ts + 0, t3 + 0, dt, d + 0, k FROM z1 UNION ALL SELECT -1, ts + 0, 0, 0, g, n FROM z2",
			}[changed(k.name, q)])
			s.run("ROLLBACK")
			if strings.Contains(q, "(SELECT") || k.name[0] == 'v' && strings.Contains(q, "IGNORE") {
				// MySQL counts from the rows of the query that it has read last, and does not count
				// those that a view leaves out.
				a.text = atRow.ReplaceAllString(a.text, "")
				for i, w := range a.warnings {
					a.warnings[i] = atRow.ReplaceAllString(w, "")
				}
			}
			a.columns, a.rows, a.floats = after.columns, after.rows, after.floats
			answers[i] = a
		}
		if answers[0].code == 1235 {
			unsupported[k.name]++
			why[answers[0].text]++
			continue
		}
		right := answers[len(answers)-1]
		d := difference(answers[0], right)
		if d == "" {
			same[k.name]++
			for i := 1; i < len(all)-1; i++ {
				if d := difference(answers[i], right); d != "" {
					wrong["only "+all[i].name]++
					if os.Getenv("OTHERS") != "" {
						fmt.Printf("only %s: %s\n  %s\n", all[i].name, q, d)
					}
				}
			}
			continue
		}
		who := all[0].name
		for i := 1; i < len(all)-1; i++ {
			if difference(answers[i], right) != "" {
				who += " and " + all[i].name
			}
			if difference(answers[0], answers[i]) == "" {
				who += " alike"
			}
		}
		wrong[k.name+": "+who]++
		if first, _, _ := strings.Cut(strings.TrimPrefix(q, "SELECT id, "), "("); *each > 0 {
			kind := first + " " + d[:strings.Index(d, " ")]
			if seen[kind]++; seen[kind] > *each {
				continue
			}
		}
		if shown++; shown <= *show {
			fmt.Printf("%s: %s\n  %s\n", who, q, d)
		}
	}
	if *results != "" {
		var out strings.Builder
		for _, name := range slices.Sorted(maps.Keys(made)) {
			fmt.Fprintf(&out, "%s\t%d\t%d\n", name, same[name], made[name])
		}
		if err := os.WriteFile(*results, []byte(out.String()), 0o644); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	fmt.Println("same:", same)
	fmt.Println("unsupported:", unsupported, why)
	fmt.Println("different:", wrong)
}

// changed tells which tables a statement changes.
func changed(kind, q string) string {
	if t := changedTable.FindString(strings.ReplaceAll(q, "v_", "")); kind[0] == 'v' && t != "" {
		return t[:1]
	}
	return kind[:1]
}

var words = []string{"SELECT", "SET", "CREATE", "DROP", "INSERT", "UPDATE", "DELETE", "(SELECT", "ALTER", "DO", "TRUNCATE", "USE", "REPLACE"}

func fromFile(path string, all []server, show int) {
	text, err := os.ReadFile(path)
	check(err)
	count := map[string]int{}
	for q := range strings.Lines(string(text)) {
		q = strings.TrimSpace(q)
		if q == "" || strings.HasPrefix(q, "#") {
			continue
		}
		if first, _, _ := strings.Cut(q, " "); !slices.Contains(words, strings.ToUpper(first)) {
			q = "SELECT " + q
		}
		answers := make([]answer, len(all))
		for i, s := range all {
			answers[i] = s.run(q)
		}
		got, right := answers[0], answers[len(all)-1]
		d := difference(got, right)
		switch {
		case len(all) == 1:
			fmt.Printf("%s\n  ", strings.TrimPrefix(q, "SELECT "))
			if got.code != 0 {
				fmt.Println(got.code, got.text)
				continue
			}
			fmt.Println(got.rows, got.done, strings.Join(got.warnings, "; "))
			if *types {
				fmt.Println(" ", strings.Join(got.columns, "; "))
			}
		case d == "":
			count["same"]++
		case got.code == 1235:
			count["unsupported"]++
			fmt.Printf("unsupported: %s\n  %s\n", q, got.text)
		default:
			if count["different"]++; count["different"] <= show {
				fmt.Printf("%s\n  %s\n", q, d)
			}
		}
	}
	if len(all) > 1 {
		fmt.Println(count)
	}
}

func check(err error) {
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

var (
	hasRows    = regexp.MustCompile(`(?i)^\(*(SELECT|WITH)\b`)
	withChange = regexp.MustCompile(`^WITH .*\) (UPDATE|DELETE|INSERT) `)
)

func (s server) run(q string) (a answer) {
	ctx := context.Background()
	failed := func(err error) answer {
		var e *driver.MySQLError
		if !errors.As(err, &e) {
			fmt.Printf("%s: %s\n  %v\n", s.name, q, err)
			os.Exit(1)
		}
		a.code, a.text = e.Number, expression(e.Message)
		return a
	}
	if !hasRows.MatchString(q) || withChange.MatchString(q) {
		r, err := s.c.ExecContext(ctx, q)
		if err != nil {
			return failed(err)
		}
		n, _ := r.RowsAffected()
		id, _ := r.LastInsertId()
		a.done = fmt.Sprint(n, " rows, id ", min(id, 101))
	} else {
		r, err := s.c.QueryContext(ctx, q)
		if err != nil {
			return failed(err)
		}
		defer r.Close()
		of, _ := r.ColumnTypes()
		for _, t := range of {
			null, _ := t.Nullable()
			p, sc, _ := t.DecimalSize()
			a.columns = append(a.columns, fmt.Sprintf("%s %s null=%v %d %d", t.Name(), t.DatabaseTypeName(), null, p, sc))
			a.floats = append(a.floats, t.DatabaseTypeName() == "DOUBLE" || t.DatabaseTypeName() == "FLOAT")
		}
		for r.Next() {
			values, ptrs := make([]sql.RawBytes, len(of)), make([]any, len(of))
			for i := range ptrs {
				ptrs[i] = &values[i]
			}
			if err := r.Scan(ptrs...); err != nil { // the value is none of the column's type
				return answer{code: math.MaxUint16, text: err.Error()}
			}
			row := make([]string, len(of))
			for i, v := range values {
				if row[i] = "NULL"; v != nil {
					row[i] = strconv.Quote(string(v))
				}
			}
			a.rows = append(a.rows, row)
		}
		if err := r.Err(); err != nil {
			a.rows = nil
			return failed(err)
		}
		r.Close()
		slices.SortFunc(a.rows, func(x, y []string) int { return slices.Compare(x, y) })
	}
	r, err := s.c.QueryContext(ctx, "SHOW WARNINGS")
	check(err)
	defer r.Close()
	for r.Next() {
		var level, code, text string
		check(r.Scan(&level, &code, &text))
		// MySQL's optimizer warns about limits that a TIMESTAMP column cannot have.
		limit := strings.Contains(q, "time_zone=") && (q[:3] == "SEL" || q[:3] == "DEL") && strings.Contains(text, "for column")
		if !slices.Contains(advice, code) && !limit {
			a.warnings = append(a.warnings, level+" "+code+" "+expression(text))
		}
	}
	return a
}

// advice are warnings about what will not be there in future versions.
var advice = []string{"1287", "4095", "4096"}

var shownExpression = regexp.MustCompile(`out of range in '.*'|Out of range value for column '.*'|'.*' for function (inet_ntoa|.*_pico_time)`)

// expression leaves out how an expression is shown in a message, which is not compared.
func expression(text string) string {
	return shownExpression.ReplaceAllStringFunc(text, func(s string) string {
		return s[:strings.Index(s, "'")+1] + "...'"
	})
}

// difference describes the first difference between what a server says and what is right.
func difference(got, right answer) string {
	if got.code != right.code {
		return fmt.Sprintf("error %d %q, right is %d %q", got.code, got.text, right.code, right.text)
	}
	if got.text != right.text && right.code != 1064 && right.code != 1235 {
		return fmt.Sprintf("text %q, right is %q", got.text, right.text)
	}
	if got.code != 0 {
		return ""
	}
	if g, r := strings.Split(got.done, "\n"), strings.Split(right.done, "\n"); len(g) > 1 && len(g) == len(r) {
		for i, l := range g {
			if l != r[i] {
				return fmt.Sprintf("line %q, right is %q", l, r[i])
			}
		}
	}
	if got.done != right.done {
		return fmt.Sprintf("done %q, right is %q", got.done, right.done)
	}
	if len(got.columns) != len(right.columns) || len(got.rows) != len(right.rows) {
		return fmt.Sprintf("%d rows, right are %d", len(got.rows), len(right.rows))
	}
	for i := range got.rows {
		for j, v := range got.rows[i] {
			if r := right.rows[i][j]; v != r && !(right.floats[j] && near(v, r)) {
				return fmt.Sprintf("row %d column %s: %s, right is %s", i+1, got.columns[j], v, r)
			}
		}
	}
	if *types && !slices.Equal(got.columns, right.columns) {
		for i, c := range got.columns {
			if c != right.columns[i] {
				return fmt.Sprintf("column %q, right is %q", c, right.columns[i])
			}
		}
	}
	// The number of equal warnings depends on how often something is evaluated.
	if g, r := slices.Compact(slices.Sorted(slices.Values(got.warnings))), slices.Compact(slices.Sorted(slices.Values(right.warnings))); !slices.Equal(g, r) {
		return fmt.Sprintf("warnings %q, right are %q", g, r)
	}
	return ""
}

func near(a, b string) bool {
	x, err := strconv.ParseFloat(strings.Trim(a, `"`), 64)
	y, err2 := strconv.ParseFloat(strings.Trim(b, `"`), 64)
	return err == nil && err2 == nil && math.Abs(x-y) <= 1e-13*math.Max(math.Abs(x), math.Abs(y))
}
