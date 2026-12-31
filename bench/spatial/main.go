// Command spatial makes a table of places, which are close together around cities, and one
// of areas, and measures how fast a server finds and changes places. It runs the same
// statements on FunDB, MySQL and MariaDB, and prints how many rows they found.
package main

import (
	"database/sql"
	"flag"
	"fmt"
	"log"
	"math"
	"math/rand/v2"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	_ "github.com/go-sql-driver/mysql"
)

// point is a longitude and a latitude.
type point struct{ x, y float64 }

type city struct {
	at   point
	size float64 // degrees
}

// world has the places and areas, the same ones each time.
type world struct {
	cities []city
	maria  bool
}

func newWorld(maria bool) *world {
	r := rand.New(rand.NewPCG(1, 1))
	w := &world{maria: maria}
	for range 400 {
		w.cities = append(w.cities, city{point{-10 + 40*r.Float64(), 36 + 24*r.Float64()}, 0.02 + 0.1*math.Pow(r.Float64(), 3)})
	}
	return w
}

// place returns a random place, more often in a large city.
func (w *world) place(r *rand.Rand) point {
	c := w.cities[int(float64(len(w.cities))*math.Pow(r.Float64(), 2))]
	return point{c.at.x + r.NormFloat64()*c.size, c.at.y + r.NormFloat64()*c.size}
}

// area returns a polygon with n corners around p, about km wide.
func area(r *rand.Rand, p point, km float64, n int) []point {
	var out []point
	for i := range n {
		a := 2 * math.Pi * float64(i) / float64(n)
		d := km / 2 / 111 * (0.7 + 0.3*r.Float64())
		out = append(out, point{p.x + d*math.Cos(a)/math.Cos(p.y*math.Pi/180), p.y + d*math.Sin(a)})
	}
	return append(out, out[0])
}

func (w *world) from(text string) string {
	if w.maria {
		return "ST_GeomFromText('" + text + "', 4326)"
	}
	return "ST_GeomFromText('" + text + "', 4326, 'axis-order=long-lat')"
}

func (w *world) point(p point) string { return w.from(fmt.Sprintf("POINT(%.6f %.6f)", p.x, p.y)) }

func (w *world) polygon(list []point) string {
	var b strings.Builder
	for i, p := range list {
		if i > 0 {
			b.WriteByte(',')
		}
		fmt.Fprintf(&b, "%.6f %.6f", p.x, p.y)
	}
	return w.from("POLYGON((" + b.String() + "))")
}

// around returns the rectangle that has all places not farther than m metres from p.
func (w *world) around(p point, m float64) string {
	dy := m / 111000
	dx := dy / math.Cos(p.y*math.Pi/180)
	return w.polygon([]point{{p.x - dx, p.y - dy}, {p.x + dx, p.y - dy}, {p.x + dx, p.y + dy}, {p.x - dx, p.y + dy}, {p.x - dx, p.y - dy}})
}

func main() {
	dsn := flag.String("dsn", "root@tcp(127.0.0.1:3306)/test", "where the database is")
	places := flag.Int("places", 1000000, "rows of the table of places")
	areas := flag.Int("areas", 10000, "rows of the table of areas")
	load := flag.Bool("load", true, "create the tables and fill them")
	threads := flag.String("threads", "1,16", "connections, one run for each number")
	seconds := flag.Float64("seconds", 10, "for each measurement")
	only := flag.String("only", "", "measure only what has this in its name")
	flag.Parse()
	db, err := sql.Open("mysql", *dsn+"?maxAllowedPacket=0&interpolateParams=true")
	check(err)
	db.SetMaxIdleConns(100)
	var version string
	check(db.QueryRow("SELECT VERSION()").Scan(&version))
	w := newWorld(strings.Contains(version, "MariaDB"))
	fmt.Println("server:", version)
	srid := "SRID 4326"
	if w.maria {
		srid = "REF_SYSTEM_ID=4326"
	}
	if *load {
		for _, q := range []string{
			"DROP TABLE IF EXISTS places, areas",
			"CREATE TABLE places (id INT PRIMARY KEY, kind INT NOT NULL, name VARCHAR(40) NOT NULL, place POINT " + adjusted(srid, w.maria) + ", SPATIAL INDEX (place))",
			"CREATE TABLE areas (id INT PRIMARY KEY, area POLYGON " + adjusted(srid, w.maria) + ", SPATIAL INDEX (area))",
		} {
			run(db, q)
		}
		took := fill(db, *places, 500, "places", func(r *rand.Rand, id int) string {
			return fmt.Sprintf("(%d,%d,'place number %d',%s)", id, id%20, id, w.point(w.place(r)))
		})
		fmt.Printf("%-34s %9.0f rows/s\n", "load places, 16 threads", float64(*places)/took.Seconds())
		took = fill(db, *areas, 50, "areas", func(r *rand.Rand, id int) string {
			return fmt.Sprintf("(%d,%s)", id, w.polygon(area(r, w.place(r), 3, 40)))
		})
		fmt.Printf("%-34s %9.0f rows/s\n", "load areas of 40 corners", float64(*areas)/took.Seconds())
		start := time.Now()
		run(db, "ALTER TABLE places DROP INDEX place")
		run(db, "ALTER TABLE places ADD SPATIAL INDEX (place)")
		fmt.Printf("%-34s %9.0f rows/s\n", "add the index again", float64(*places)/time.Since(start).Seconds())
		for _, t := range []string{"places", "areas"} {
			run(db, "ANALYZE TABLE "+t)
		}
	}
	distance := "ST_Distance_Sphere(place, %s)"
	fresh := &atomic.Int64{}
	fresh.Store(time.Now().UnixMilli() % 1000000000 * 2)
	tests := []struct {
		name  string
		write bool
		query func(r *rand.Rand) string
	}{
		{"in a rectangle of 1 km", false, func(r *rand.Rand) string {
			return "SELECT id, name FROM places WHERE MBRContains(" + w.around(w.place(r), 500) + ", place)"
		}},
		{"in an area of 3 km, 40 corners", false, func(r *rand.Rand) string {
			return "SELECT COUNT(*) FROM places WHERE ST_Contains(" + w.polygon(area(r, w.place(r), 3, 40)) + ", place)"
		}},
		{"within 500 m, rectangle first", false, func(r *rand.Rand) string {
			p := w.place(r)
			return "SELECT id, name FROM places WHERE MBRContains(" + w.around(p, 500) + ", place) AND " + fmt.Sprintf(distance, w.point(p)) + " <= 500"
		}},
		{"within 500 m, distance alone", false, func(r *rand.Rand) string {
			return "SELECT id, name FROM places WHERE " + fmt.Sprintf(distance, w.point(w.place(r))) + " <= 500"
		}},
		{"the 10 nearest", false, func(r *rand.Rand) string {
			return "SELECT id, name FROM places ORDER BY " + fmt.Sprintf(distance, w.point(w.place(r))) + " LIMIT 10"
		}},
		{"the 10 nearest of one kind", false, func(r *rand.Rand) string {
			return fmt.Sprintf("SELECT id, name FROM places WHERE kind = %d ORDER BY ", r.IntN(20)) + fmt.Sprintf(distance, w.point(w.place(r))) + " LIMIT 10"
		}},
		{"which areas have a point", false, func(r *rand.Rand) string {
			return "SELECT id FROM areas WHERE ST_Contains(area, " + w.point(w.place(r)) + ")"
		}},
		{"places in 20 areas, join", false, func(r *rand.Rand) string {
			n := r.IntN(*areas - 20)
			return fmt.Sprintf("SELECT a.id, COUNT(*) FROM areas a JOIN places p ON ST_Contains(a.area, p.place) WHERE a.id BETWEEN %d AND %d GROUP BY a.id", n, n+19)
		}},
		{"a place by its key", false, func(r *rand.Rand) string {
			return fmt.Sprintf("SELECT name, ST_AsText(place) FROM places WHERE id = %d", r.IntN(*places))
		}},
		{"move a place", true, func(r *rand.Rand) string {
			return fmt.Sprintf("UPDATE places SET place = %s WHERE id = %d", w.point(w.place(r)), r.IntN(*places))
		}},
		{"insert a place", true, func(r *rand.Rand) string {
			id := 100000000 + fresh.Add(1)
			return fmt.Sprintf("INSERT INTO places VALUES (%d,%d,'new',%s)", id, r.IntN(20), w.point(w.place(r)))
		}},
	}
	fmt.Printf("%-34s %8s %10s %9s %9s %10s\n", "", "threads", "per second", "median ms", "99% ms", "rows")
	for _, t := range tests {
		if !strings.Contains(t.name, *only) {
			continue
		}
		rows := int64(0)
		if !t.write { // the same 100 for all servers, or as many as there is time for
			r, begin := rand.New(rand.NewPCG(7, 7)), time.Now()
			n := 0
			for ; n < 100 && time.Since(begin) < 5*time.Second; n++ {
				rows += count(db, t.query(r))
			}
			if n < 100 {
				rows = -rows
			}
		}
		for _, text := range strings.Split(*threads, ",") {
			var n int
			fmt.Sscan(text, &n)
			took := measure(db, n, time.Duration(*seconds*float64(time.Second)), t.query)
			slices.Sort(took.times)
			ms := func(d time.Duration) float64 { return d.Seconds() * 1000 }
			fmt.Printf("%-34s %8d %10.0f %9.2f %9.2f %10d\n", t.name, n, float64(len(took.times))/took.elapsed.Seconds(),
				ms(took.times[len(took.times)/2]), ms(took.times[len(took.times)*99/100]), rows)
		}
	}
}

// adjusted returns what follows the type of a column.
func adjusted(srid string, maria bool) string {
	if maria {
		return srid + " NOT NULL"
	}
	return "NOT NULL " + srid
}

type result struct {
	times   []time.Duration
	elapsed time.Duration
}

func measure(db *sql.DB, threads int, d time.Duration, query func(r *rand.Rand) string) (out result) {
	var mu sync.Mutex
	var wg sync.WaitGroup
	begin := time.Now()
	for i := range threads {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(i)+100, uint64(begin.UnixNano())))
			var times []time.Duration
			for time.Since(begin) < d {
				q := query(r)
				start := time.Now()
				count(db, q)
				times = append(times, time.Since(start))
			}
			mu.Lock()
			out.times = append(out.times, times...)
			mu.Unlock()
		})
	}
	wg.Wait()
	out.elapsed = time.Since(begin)
	return out
}

// count runs a statement and returns the number of rows, repeating it after a deadlock.
func count(db *sql.DB, q string) (n int64) {
	for {
		rows, err := db.Query(q)
		if err == nil {
			for n = 0; rows.Next(); n++ {
			}
			err = rows.Err()
			rows.Close()
		}
		if err != nil && strings.Contains(err.Error(), "1213") {
			continue
		}
		check(err)
		return n
	}
}

func fill(db *sql.DB, n, batch int, table string, row func(r *rand.Rand, id int) string) time.Duration {
	begin := time.Now()
	var next atomic.Int64
	var wg sync.WaitGroup
	for range 16 {
		wg.Go(func() {
			for {
				from := int(next.Add(int64(batch))) - batch
				if from >= n {
					return
				}
				r := rand.New(rand.NewPCG(2, uint64(from)))
				var list []string
				for id := from; id < min(from+batch, n); id++ {
					list = append(list, row(r, id))
				}
				run(db, "INSERT INTO "+table+" VALUES "+strings.Join(list, ","))
			}
		})
	}
	wg.Wait()
	return time.Since(begin)
}

func run(db *sql.DB, q string) {
	for {
		_, err := db.Exec(q)
		if err == nil || !strings.Contains(err.Error(), "1213") {
			check(err)
			return
		}
	}
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
