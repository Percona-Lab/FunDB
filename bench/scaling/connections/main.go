// Command connections opens many connections to a server and keeps them. Each
// reads one row by its key every few seconds. It prints how long that took.
package main

import (
	"context"
	"database/sql/driver"
	"flag"
	"fmt"
	"io"
	"math/rand/v2"
	"os"
	"slices"
	"sync"
	"sync/atomic"
	"time"

	"github.com/go-sql-driver/mysql"
)

func main() {
	dsn := flag.String("dsn", "", "user:password@tcp(host:port)/schema")
	query := flag.String("query", "SELECT c FROM sbtest1 WHERE id = %d", "with a place for the key")
	rows := flag.Int("rows", 1000000, "largest key")
	n := flag.Int("n", 1000, "connections")
	opening := flag.Int("opening", 64, "how many are opened at the same time")
	every := flag.Duration("every", 5*time.Second, "time between the queries of a connection")
	hold := flag.Duration("for", 60*time.Second, "how long to go on when all are open")
	report := flag.Duration("report", 10*time.Second, "time between reports")
	flag.Parse()
	c, err := mysql.MySQLDriver{}.OpenConnector(*dsn)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}
	var mu sync.Mutex
	var took []time.Duration
	var failed, refused, open atomic.Int64
	var first atomic.Pointer[error]
	note := func(count *atomic.Int64, err error) {
		count.Add(1)
		first.CompareAndSwap(nil, &err)
	}
	stop := make(chan struct{})
	var wg, opened sync.WaitGroup
	slots := make(chan struct{}, *opening)
	begin := time.Now()
	for range *n {
		opened.Add(1)
		slots <- struct{}{}
		wg.Go(func() {
			conn, err := c.Connect(context.Background())
			<-slots
			opened.Done()
			if err != nil {
				note(&refused, err)
				return
			}
			open.Add(1)
			defer conn.Close()
			timer := time.NewTimer(rand.N(*every))
			for {
				select {
				case <-stop:
					return
				case <-timer.C:
				}
				t := time.Now()
				if err := read(conn, fmt.Sprintf(*query, 1+rand.IntN(*rows))); err != nil {
					note(&failed, err)
					open.Add(-1)
					return
				}
				d := time.Since(t)
				mu.Lock()
				took = append(took, d)
				mu.Unlock()
				timer.Reset(*every - d%*every)
			}
		})
	}
	opened.Wait()
	fmt.Printf("%d connections open after %.1f s, %d refused\n", open.Load(), time.Since(begin).Seconds(), refused.Load())
	for end := time.Now().Add(*hold); time.Now().Before(end); {
		mu.Lock()
		took = nil
		mu.Unlock()
		time.Sleep(*report)
		mu.Lock()
		l := slices.Clone(took)
		mu.Unlock()
		slices.Sort(l)
		at := func(q float64) float64 {
			if len(l) == 0 {
				return 0
			}
			return float64(l[int(q*float64(len(l)-1))].Microseconds()) / 1000
		}
		fmt.Printf("%d open  %.0f queries/s  ms: p50 %.2f  p95 %.2f  p99 %.2f  p99.9 %.2f  max %.1f  failed %d\n", open.Load(), float64(len(l))/report.Seconds(), at(.5), at(.95), at(.99), at(.999), at(1), failed.Load())
	}
	if err := first.Load(); err != nil {
		fmt.Println("first error:", *err)
	}
	close(stop)
	wg.Wait()
}

func read(c driver.Conn, query string) error {
	r, err := c.(driver.QueryerContext).QueryContext(context.Background(), query, nil)
	if err != nil {
		return err
	}
	defer r.Close()
	row := make([]driver.Value, len(r.Columns()))
	for {
		if err := r.Next(row); err == io.EOF {
			return nil
		} else if err != nil {
			return err
		}
	}
}
