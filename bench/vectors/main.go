// Command vectors loads a set of real vectors into a table and measures how many of the
// nearest rows ORDER BY distance LIMIT n finds, and how fast.
//
// The files have the fvecs format: for each vector the number of dimensions in 4 bytes,
// and then as many float32.
package main

import (
	"database/sql"
	"encoding/binary"
	"flag"
	"fmt"
	"io"
	"log"
	"os"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	_ "github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/vector"
)

func main() {
	dsn := flag.String("dsn", "root@tcp(127.0.0.1:3306)/test?maxAllowedPacket=0&interpolateParams=true", "where the database is")
	base := flag.String("base", "", "file with the vectors for the table")
	asked := flag.String("queries", "", "file with those to search for")
	rows := flag.Int("rows", 100000, "how many vectors the table gets")
	queries := flag.Int("searches", 200, "how many different ones to search for")
	want := flag.Int("limit", 10, "LIMIT")
	metric := flag.String("metric", "euclidean", "euclidean or cosine")
	load := flag.Bool("load", true, "create the table and fill it")
	plain := flag.Bool("exact", false, "search without the index")
	late := flag.Bool("late", false, "create the index after the rows")
	batch := flag.Int("batch", 100, "rows in an INSERT")
	threads := flag.Int("threads", 16, "connections that load, and that search")
	recalls := flag.String("recall", "0.8,0.9,0.95,0.99", "values of fundb_vector_recall to try")
	seconds := flag.Int("seconds", 10, "how long to search with each")
	where := flag.String("where", "", "condition for the searches; column c has the numbers 0 to 99 in turn")
	flag.Parse()
	vectors, asks := read(*base, *rows), read(*asked, *queries)
	db, err := sql.Open("mysql", *dsn)
	check(err)
	db.SetMaxIdleConns(*threads + 1)
	key := "VECTOR KEY (v) DISTANCE=" + *metric
	if *load {
		exec(db, "DROP TABLE IF EXISTS vectors")
		create := "CREATE TABLE vectors (id INT PRIMARY KEY, c INT NOT NULL, v VECTOR(" + strconv.Itoa(len(vectors[0])/4) + ") NOT NULL"
		if !*late {
			create += ", " + key
		}
		exec(db, create+")")
		start := time.Now()
		var next atomic.Int64
		parallel(*threads, func() {
			for {
				from := int(next.Add(int64(*batch))) - *batch
				if from >= len(vectors) {
					return
				}
				var b strings.Builder
				b.WriteString("INSERT INTO vectors VALUES ")
				for i := from; i < min(from+*batch, len(vectors)); i++ {
					if i > from {
						b.WriteByte(',')
					}
					fmt.Fprintf(&b, "(%d,%d,x'%x')", i, i%100, vectors[i])
				}
				exec(db, b.String())
			}
		})
		fmt.Printf("load: %.0f rows/s\n", float64(len(vectors))/time.Since(start).Seconds())
		if *late {
			start = time.Now()
			exec(db, "ALTER TABLE vectors ADD "+key)
			fmt.Printf("index: %.0f rows/s\n", float64(len(vectors))/time.Since(start).Seconds())
		}
	}
	for before := int64(-1); *load; time.Sleep(2 * time.Second) { // until the index is in order
		now := status(db)[0]
		if now-before < 100 {
			break
		}
		before = now
	}
	truth := make([][]float64, len(asks))
	var next atomic.Int64
	keep := func(int) bool { return true }
	if n, found := strings.CutPrefix(*where, "c<"); found {
		most, err := strconv.Atoi(n)
		check(err)
		keep = func(i int) bool { return i%100 < most }
	} else if *where != "" {
		log.Fatal("-where: only c<n")
	}
	parallel(runtime.NumCPU(), func() {
		for i := int(next.Add(1)) - 1; i < len(asks); i = int(next.Add(1)) - 1 {
			var all []float64
			for j, v := range vectors {
				if keep(j) {
					all = append(all, distance(v, asks[i], *metric))
				}
			}
			slices.Sort(all)
			truth[i] = all[:min(*want, len(all))]
		}
	})
	condition := ""
	if *where != "" {
		condition = " WHERE " + *where
	}
	hint := ""
	if *plain {
		hint = " IGNORE INDEX (v)"
	}
	query := "SELECT id FROM vectors" + hint + condition + " ORDER BY DISTANCE(v, x'%x', '" + *metric + "') LIMIT " + strconv.Itoa(*want)
	var plan [12]sql.NullString
	var to []any
	for i := range plan {
		to = append(to, &plan[i])
	}
	check(db.QueryRow("EXPLAIN FORMAT=TRADITIONAL " + fmt.Sprintf(query, asks[0])).Scan(to...))
	fmt.Println("plan:", plan[4].String, plan[6].String, plan[11].String)
	for _, r := range strings.Split(*recalls, ",") {
		exec(db, "SET GLOBAL fundb_vector_recall = "+r)
		db.SetMaxIdleConns(0) // new sessions take the new value
		db.SetMaxIdleConns(*threads + 1)
		var found, expected atomic.Int64
		one := func(i int) time.Duration {
			start := time.Now()
			rows, err := db.Query(fmt.Sprintf(query, asks[i]))
			check(err)
			defer rows.Close()
			var ids []int
			for rows.Next() {
				var id int
				check(rows.Scan(&id))
				ids = append(ids, id)
			}
			check(rows.Err())
			took := time.Since(start)
			for _, id := range ids {
				if distance(vectors[id], asks[i], *metric) <= truth[i][len(truth[i])-1]*(1+1e-9) {
					found.Add(1)
				}
			}
			expected.Add(int64(len(truth[i])))
			return took
		}
		var alone []time.Duration
		before := status(db)
		for i := range asks {
			alone = append(alone, one(i))
		}
		slices.Sort(alone)
		after := status(db)
		recall := float64(found.Load()) / float64(expected.Load())
		var searches atomic.Int64
		start := time.Now()
		parallel(*threads, func() {
			for time.Since(start) < time.Duration(*seconds)*time.Second {
				one(int(searches.Add(1)) % len(asks))
			}
		})
		fmt.Printf("asked %s: recall %.3f, %d requests, %d entries and rows, %d KB; one client: median %.1f ms, 95%% within %.1f ms; %d clients: %.0f searches/s\n", r, recall,
			(after[0]-before[0])/int64(len(asks)), (after[1]-before[1])/int64(len(asks)), (after[2]-before[2])/int64(len(asks))/1000,
			ms(alone[len(alone)/2]), ms(alone[len(alone)*95/100]), *threads, float64(searches.Load())/time.Since(start).Seconds())
	}
}

// status returns how much the server has read.
func status(db *sql.DB) (n [3]int64) {
	for i, name := range []string{"Fundb_read_requests", "Innodb_rows_read", "Fundb_bytes_read"} {
		var what string
		check(db.QueryRow("SHOW GLOBAL STATUS LIKE '"+name+"'").Scan(&what, &n[i]))
	}
	return n
}

func ms(d time.Duration) float64 { return float64(d.Microseconds()) / 1000 }

func distance(a, b, metric string) float64 {
	sums := vector.SumsOf(a, b)
	if metric != "cosine" {
		return sums.Square
	}
	c, _ := sums.Cosine()
	return c
}

func parallel(n int, fn func()) {
	var wg sync.WaitGroup
	for range n {
		wg.Go(fn)
	}
	wg.Wait()
}

func read(name string, most int) (list []string) {
	f, err := os.Open(name)
	check(err)
	defer f.Close()
	var head [4]byte
	for len(list) < most {
		if _, err := io.ReadFull(f, head[:]); err == io.EOF {
			break
		} else {
			check(err)
		}
		v := make([]byte, 4*binary.LittleEndian.Uint32(head[:]))
		_, err := io.ReadFull(f, v)
		check(err)
		list = append(list, string(v))
	}
	return list
}

func exec(db *sql.DB, query string) {
	_, err := db.Exec(query)
	check(err)
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
