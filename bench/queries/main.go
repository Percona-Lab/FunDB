// Command queries runs analytical queries on a small database in FunDB and in
// MySQL, compares the results and shows how long each query takes.
package main

import (
	"context"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"os"
	"regexp"
	"slices"
	"sort"
	"strings"
	"time"

	"github.com/go-sql-driver/mysql"
)

type query struct{ name, text string }

type server struct {
	name string
	db   *sql.DB
}

func fatal(args ...any) {
	fmt.Fprintln(os.Stderr, args...)
	os.Exit(1)
}

func open(name, dsn, database string) *server {
	c, err := mysql.ParseDSN(dsn)
	if err != nil {
		fatal(name, err)
	}
	c.DBName = database
	db, err := sql.Open("mysql", c.FormatDSN())
	if err != nil {
		fatal(name, err)
	}
	db.SetMaxOpenConns(1)
	return &server{name, db}
}

func run(s *server, text string, limit time.Duration) (rows []string, took time.Duration, err error) {
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	start := time.Now()
	r, err := s.db.QueryContext(ctx, text)
	if err != nil {
		return nil, time.Since(start), err
	}
	defer r.Close()
	columns, _ := r.Columns()
	vals := make([]sql.NullString, len(columns))
	to := make([]any, len(columns))
	for i := range vals {
		to[i] = &vals[i]
	}
	for r.Next() {
		if err := r.Scan(to...); err != nil {
			return nil, 0, err
		}
		var b strings.Builder
		for _, v := range vals {
			if !v.Valid {
				v.String = "NULL"
			}
			b.WriteString(v.String + "\t")
		}
		rows = append(rows, b.String())
	}
	return rows, time.Since(start), r.Err()
}

func main() {
	fundb := flag.String("fundb", "root@tcp(127.0.0.1:3306)/", "FunDB server")
	my := flag.String("mysql", "", "MySQL server to compare with")
	database := flag.String("db", "queries", "database")
	scale := flag.Float64("scale", 0.01, "size as a TPC-H scale factor: 0.01 has 60,000 order lines")
	doLoad := flag.Bool("load", false, "create and fill the tables first")
	copyAll := flag.Bool("copy", false, "first copy the database from FunDB to MySQL")
	indexes := flag.Bool("indexes", true, "with -load: secondary indexes on the columns that joins use")
	suite := flag.String("suite", "h", "h: TPC-H, ch: CH-benCHmark on the tables of go-tpc")
	only := flag.String("run", "", "regular expression: which queries")
	times := flag.Int("n", 3, "runs of each query; the median counts")
	limit := flag.Duration("limit", 30*time.Second, "longest time for a query")
	explain := flag.Bool("explain", false, "show FunDB's plans")
	verbose := flag.Bool("v", false, "show results that differ")
	flag.Parse()
	connect := func(database string) []*server {
		list := []*server{open("FunDB", *fundb, database)}
		if *my != "" {
			list = append(list, open("MySQL", *my, database))
		}
		return list
	}
	servers := connect(*database)
	if *copyAll {
		if len(servers) == 1 {
			fatal("-copy needs -mysql")
		}
		if err := duplicate(servers[0].db, connect("")[1].db, *database); err != nil {
			fatal(err)
		}
	}
	if *doLoad {
		for _, s := range connect("") {
			start := time.Now()
			if err := load(s.db, *database, *scale, *indexes); err != nil {
				fatal(s.name, err)
			}
			fmt.Printf("%s loaded in %.1f s\n", s.name, time.Since(start).Seconds())
		}
	}
	queries := hQueries
	if *suite == "ch" {
		queries = chQueries
	}
	wanted := regexp.MustCompile("^(?:" + *only + ")$")
	totals := make([]time.Duration, len(servers))
	bad := 0
	for _, q := range queries {
		if *only != "" && !wanted.MatchString(q.name) {
			continue
		}
		results := make([][]string, len(servers))
		line := fmt.Sprintf("%-5s", q.name)
		failed := false
		for i, s := range servers {
			var took []time.Duration
			for range *times {
				rows, t, err := run(s, q.text, *limit)
				if err != nil {
					if errors.Is(err, context.DeadlineExceeded) {
						err = fmt.Errorf("longer than %s", *limit)
					}
					line += fmt.Sprintf("  %s: %v", s.name, err)
					failed = true
					break
				}
				results[i], took = rows, append(took, t)
			}
			if took == nil {
				totals[i] += *limit
				continue
			}
			slices.Sort(took)
			median := took[len(took)/2]
			totals[i] += median
			line += fmt.Sprintf(" %8.1f ms", float64(median.Microseconds())/1000)
		}
		line += fmt.Sprintf(" %6d rows", len(results[0]))
		if !failed && len(servers) > 1 {
			if same(results[0], results[1]) {
				line += "  same"
			} else {
				line += "  DIFFERENT"
				failed = true
			}
		}
		fmt.Println(line)
		if failed {
			bad++
			if *verbose && len(servers) > 1 {
				for i, r := range results {
					fmt.Println(servers[i].name + ":\n" + strings.Join(r[:min(len(r), 10)], "\n"))
				}
			}
		}
		if *explain {
			rows, _, err := run(servers[0], "EXPLAIN "+q.text, *limit)
			fmt.Println(strings.Join(rows, "\n"), err)
		}
	}
	line := "total"
	for _, t := range totals {
		line += fmt.Sprintf(" %8.1f ms", float64(t.Microseconds())/1000)
	}
	fmt.Println(line)
	if bad > 0 {
		fatal(bad, "queries failed")
	}
}

// same compares results. Rows that ORDER BY leaves in any order may differ in it.
func same(a, b []string) bool {
	a, b = slices.Clone(a), slices.Clone(b)
	sort.Strings(a)
	sort.Strings(b)
	return slices.Equal(a, b)
}
