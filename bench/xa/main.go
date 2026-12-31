// xa compares XA transactions with ordinary ones, and ordinary ones without and with others
// around that are prepared, on FunDB or MySQL.
//
//	go run ./bench/xa -dsn 'root@tcp(127.0.0.1:3306)/' [-threads 32] [-seconds 5] [-rounds 5] [-prepared 1000]
//
// A transaction changes one row of a table with 1 million and inserts one into another. The
// kinds run in turn, and the median of the rounds is what counts. On a machine that has
// other work, compare servers at the same time: with -align they all begin at the next full
// minute. -pid tells the processor time of a server as well.
package main

import (
	"context"
	"database/sql"
	"flag"
	"fmt"
	"log"
	"math/rand/v2"
	"os"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	_ "github.com/go-sql-driver/mysql"
)

const rows = 1_000_000

var (
	dsn      = flag.String("dsn", "root@tcp(127.0.0.1:3306)/", "server")
	threads  = flag.Int("threads", 32, "connections")
	seconds  = flag.Int("seconds", 5, "per kind and round")
	rounds   = flag.Int("rounds", 5, "how often to repeat all kinds")
	prepared = flag.Int("prepared", 0, "how many transactions to prepare first, each with 10 rows")
	kinds    = flag.String("kinds", "ordinary,one-phase,xa,select", "what to measure")
	pid      = flag.Int("pid", 0, "process of the server, for its processor time")
	align    = flag.Bool("align", false, "begin at the next full minute")
	next     atomic.Int64
)

func must(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

func run(ctx context.Context, c *sql.Conn, list ...string) {
	for _, q := range list {
		_, err := c.ExecContext(ctx, q)
		if err != nil {
			log.Fatal(q, ": ", err)
		}
	}
}

// used returns the milliseconds of processor time that the server has used.
func used() float64 {
	if *pid == 0 {
		return 0
	}
	b, err := os.ReadFile(fmt.Sprintf("/proc/%d/stat", *pid))
	must(err)
	f := strings.Fields(string(b[strings.LastIndexByte(string(b), ')'):]))
	user, err := strconv.Atoi(f[12])
	must(err)
	system, err := strconv.Atoi(f[13])
	must(err)
	return float64(user+system) * 10
}

// one runs a transaction of a kind.
func one(ctx context.Context, c *sql.Conn, kind string) {
	id := next.Add(1)
	if kind == "select" {
		var v int
		must(c.QueryRowContext(ctx, "SELECT v FROM t WHERE id = ?", 1+rand.IntN(rows)).Scan(&v))
		return
	}
	work := []string{fmt.Sprintf("UPDATE t SET v = v + 1 WHERE id = %d", id*7919%(rows-100_000)), fmt.Sprintf("INSERT INTO n VALUES (%d, 'something')", id)}
	x := fmt.Sprintf("'b%d'", id)
	switch kind {
	case "ordinary":
		work = slices.Concat([]string{"BEGIN"}, work, []string{"COMMIT"})
	case "one-phase":
		work = slices.Concat([]string{"XA START " + x}, work, []string{"XA END " + x, "XA COMMIT " + x + " ONE PHASE"})
	case "xa":
		work = slices.Concat([]string{"XA START " + x}, work, []string{"XA END " + x, "XA PREPARE " + x, "XA COMMIT " + x})
	default:
		log.Fatal("unknown kind ", kind)
	}
	run(ctx, c, work...)
}

func main() {
	flag.Parse()
	ctx := context.Background()
	sep := "?"
	if strings.Contains(*dsn, "?") {
		sep = "&"
	}
	admin, err := sql.Open("mysql", *dsn+sep+"interpolateParams=true")
	must(err)
	c, err := admin.Conn(ctx)
	must(err)
	run(ctx, c, "DROP DATABASE IF EXISTS xabench", "CREATE DATABASE xabench", "USE xabench", "CREATE TABLE t (id INT PRIMARY KEY, v INT NOT NULL, pad CHAR(100) NOT NULL)", "CREATE TABLE n (id BIGINT PRIMARY KEY, s VARCHAR(20))")
	for at := 0; at < rows; at += 10_000 {
		var b strings.Builder
		for i := range 10_000 {
			fmt.Fprintf(&b, ",(%d,0,'padding')", at+i+1)
		}
		run(ctx, c, "INSERT INTO t VALUES "+b.String()[1:])
	}
	db, err := sql.Open("mysql", strings.Replace(*dsn, ")/", ")/xabench", 1)+sep+"interpolateParams=true")
	must(err)
	list := make([]*sql.Conn, *threads)
	for i := range list {
		list[i], err = db.Conn(ctx)
		must(err)
	}
	var names []string
	for i := range *prepared {
		names = append(names, fmt.Sprintf("'p%d'", i))
		x := names[i]
		var in strings.Builder
		for k := range 10 {
			fmt.Fprintf(&in, ",%d", rows-100_000+1+(i*10+k)%100_000)
		}
		run(ctx, c, "XA START "+x, "UPDATE t SET v = v + 1 WHERE id IN ("+in.String()[1:]+")", "XA END "+x, "XA PREPARE "+x)
	}
	results := map[string][]float64{}
	times := map[string][]float64{}
	cpu := map[string][]float64{}
	if *align {
		time.Sleep(time.Until(time.Now().Truncate(time.Minute).Add(time.Minute)))
	}
	all := strings.Split(*kinds, ",")
	for range *rounds {
		for _, kind := range all {
			var n atomic.Int64
			var wg sync.WaitGroup
			var mu sync.Mutex
			var took []float64
			begin, before := time.Now(), used()
			for _, c := range list {
				wg.Go(func() {
					var mine []float64
					for time.Since(begin) < time.Duration(*seconds)*time.Second {
						at := time.Now()
						one(ctx, c, kind)
						mine = append(mine, float64(time.Since(at).Microseconds())/1000)
						n.Add(1)
					}
					mu.Lock()
					took = append(took, mine...)
					mu.Unlock()
				})
			}
			wg.Wait()
			slices.Sort(took)
			results[kind] = append(results[kind], float64(n.Load())/time.Since(begin).Seconds())
			times[kind] = append(times[kind], took[len(took)/2])
			cpu[kind] = append(cpu[kind], (used()-before)/float64(n.Load()))
		}
	}
	for _, kind := range all {
		r, t := results[kind], times[kind]
		slices.Sort(r)
		slices.Sort(t)
		if u := cpu[kind]; *pid != 0 {
			slices.Sort(u)
			fmt.Printf("%.3f ms of the processor each (%.3f to %.3f), ", u[len(u)/2], u[0], u[len(u)-1])
		}
		fmt.Printf("%-10s prepared=%-6d threads=%-4d %8.0f per second (%.0f to %.0f), median %.2f ms\n", kind, *prepared, *threads, r[len(r)/2], r[0], r[len(r)-1], t[len(t)/2])
	}
	for _, x := range names {
		run(ctx, c, "XA ROLLBACK "+x)
	}
	run(ctx, c, "DROP DATABASE xabench")
}
