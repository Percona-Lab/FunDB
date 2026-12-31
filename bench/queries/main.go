// Command queries runs analytical queries on a small database in FunDB and in
// MySQL, compares the results and shows how long each query takes.
package main

import (
	"context"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"math"
	"os"
	"regexp"
	"slices"
	"sort"
	"strconv"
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
	suite := flag.String("suite", "h", "h: TPC-H, ch: CH-benCHmark on the tables of go-tpc, ssb: Star Schema Benchmark, ds: TPC-DS from -dir")
	dir := flag.String("dir", "", "with -suite ds: what bench/tpcds.sh has put there")
	which := flag.String("run", "", "regular expression: which queries")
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
			var err error
			switch *suite {
			case "ssb":
				err = load(s.db, *database, starTables, *indexes, newStar(*scale).all)
			case "ds":
				var tables []table
				if tables, err = dsTables(*dir); err == nil {
					err = load(s.db, *database, tables, *indexes, func(emit func(table, row string) error) error { return dsRows(*dir, tables, emit) })
				}
			default:
				err = load(s.db, *database, hTables, *indexes, func(emit func(table, row string) error) error { return newGenerator(*scale, emit).all() })
			}
			if err != nil {
				fatal(s.name, err)
			}
			fmt.Printf("%s loaded in %.1f s\n", s.name, time.Since(start).Seconds())
		}
	}
	queries := map[string][]query{"h": hQueries, "ch": chQueries, "ssb": starQueries}[*suite]
	if *suite == "ds" {
		var err error
		if queries, err = dsQueries(*dir); err != nil {
			fatal(err)
		}
	}
	wanted := regexp.MustCompile("^(?:" + *which + ")$")
	totals := make([]time.Duration, len(servers))
	bad := 0
	for _, q := range queries {
		if *which != "" && !wanted.MatchString(q.name) {
			continue
		}
		results := make([][]string, len(servers))
		line := fmt.Sprintf("%-5s", q.name)
		failed, only := false, false
		for i, s := range servers {
			var took []time.Duration
			for range *times {
				rows, t, err := run(s, q.text, *limit)
				if err != nil {
					if errors.Is(err, context.DeadlineExceeded) {
						err = fmt.Errorf("longer than %s", *limit)
					}
					line += fmt.Sprintf("  %s: %.80s", s.name, strings.ReplaceAll(err.Error(), "\n", " "))
					failed = failed || i == 0
					only = i == 1 // FunDB can do more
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
		if only && !failed {
			line += "  only FunDB"
		} else if !failed && len(servers) > 1 {
			if same(results[0], results[1]) {
				line += "  same"
			} else if all := limitAtEnd.ReplaceAllString(q.text, ""); all != q.text && sameOnBoth(servers, all, *limit) {
				line += "  same (which of equal rows LIMIT keeps differs)"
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
			rows, _, err := run(servers[0], "EXPLAIN FORMAT=TRADITIONAL "+q.text, *limit)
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

var limitAtEnd = regexp.MustCompile(`(?i)\s+limit\s+\d+\s*;?\s*$`)

func sameOnBoth(servers []*server, text string, limit time.Duration) bool {
	a, _, err := run(servers[0], text, limit)
	b, _, err2 := run(servers[1], text, limit)
	return err == nil && err2 == nil && same(a, b)
}

// long matches numbers of more digits than a DOUBLE has for certain.
var long = regexp.MustCompile(`-?\d+\.\d{8,}(e[-+]?\d+)?`)

// same compares results. Rows that ORDER BY leaves in any order may differ in it.
func same(a, b []string) bool {
	a, b = slices.Clone(a), slices.Clone(b)
	for _, list := range [][]string{a, b} {
		for i, row := range list {
			list[i] = long.ReplaceAllStringFunc(row, func(n string) string {
				f, _ := strconv.ParseFloat(n, 64)
				return strconv.FormatFloat(f, 'g', 9, 64)
			})
		}
	}
	sort.Strings(a)
	sort.Strings(b)
	return slices.EqualFunc(a, b, func(x, y string) bool {
		if x == y {
			return true
		}
		// MySQL rounds sums of quotients on the way, depending on its plan.
		p, q := strings.Split(x, "\t"), strings.Split(y, "\t")
		return slices.EqualFunc(p, q, func(u, v string) bool {
			f, err := strconv.ParseFloat(u, 64)
			g, err2 := strconv.ParseFloat(v, 64)
			_, digits, _ := strings.Cut(u, ".")
			return u == v || err == nil && err2 == nil && len(digits) >= 6 && math.Abs(f-g) < 1e-5
		})
	})
}
