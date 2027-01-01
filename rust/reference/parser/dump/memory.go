package main

import (
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"time"

	"github.com/pingcap/tidb/pkg/parser/ast"
)

// The statements of the measurements. benches/speed.rs in the crate has the same.
var benchmarks = [][2]string{
	{"point select", "SELECT c FROM sbtest1 WHERE id=5"},
	{"update", "UPDATE sbtest1 SET k=k+1 WHERE id=4711"},
	{"insert", "INSERT INTO sbtest1 (id, k, c, pad) VALUES (4711, 5023, '68487932199-96439406143-93774651418-41631865787-96406072701-20604855487-25459966574-28203206787-41238978918-19503783441', '22195207048-70116052123-74140395089-76317954521-98694025897')"},
	{"long query", longQuery},
}

const longQuery = `SELECT /*+ MAX_EXECUTION_TIME(1000) */ c.customer_id, c.first_name, c.last_name, COUNT(DISTINCT o.order_id) AS orders,
       SUM(l.quantity * l.unit_price * (1 - l.discount)) AS revenue, MAX(o.created_at) AS last_order,
       CASE WHEN SUM(l.quantity * l.unit_price) > 10000 THEN 'gold' WHEN SUM(l.quantity * l.unit_price) > 1000 THEN 'silver' ELSE 'none' END AS level,
       ROW_NUMBER() OVER (PARTITION BY c.country ORDER BY SUM(l.quantity) DESC) AS place
FROM customers AS c
JOIN orders o ON o.customer_id = c.customer_id AND o.status IN ('paid', 'shipped', 'returned')
JOIN order_lines l ON l.order_id = o.order_id
LEFT JOIN (SELECT product_id, AVG(rating) AS rating FROM reviews WHERE created_at > '2026-01-01' GROUP BY product_id) r ON r.product_id = l.product_id
WHERE o.created_at BETWEEN '2026-01-01 00:00:00' AND '2026-12-31 23:59:59'
  AND (c.country = 'DE' OR c.country = 'FR' OR c.email LIKE '%@example.com')
  AND NOT EXISTS (SELECT 1 FROM blocked b WHERE b.customer_id = c.customer_id AND b.until > NOW())
  AND l.product_id NOT IN (SELECT product_id FROM products WHERE discontinued = 1 AND price < 9.99)
GROUP BY c.customer_id, c.first_name, c.last_name, c.country
HAVING SUM(l.quantity) >= 3 AND COUNT(*) > 1
ORDER BY revenue DESC, c.last_name ASC
LIMIT 100 OFFSET 20`

func live() uint64 {
	runtime.GC()
	runtime.GC()
	var m runtime.MemStats
	runtime.ReadMemStats(&m)
	return m.HeapAlloc
}

func measure(what string) {
	p := newParser()
	if what == "bench" {
		for _, x := range benchmarks {
			for range 20000 { // warm
				_, _, err := p.ParseSQL(x[1])
				check(err)
			}
			n := 0
			var a, b runtime.MemStats
			runtime.ReadMemStats(&a)
			t := time.Now()
			for time.Since(t) < 3*time.Second {
				for range 1000 {
					_, _, err := p.ParseSQL(x[1])
					check(err)
				}
				n += 1000
			}
			d := time.Since(t)
			runtime.ReadMemStats(&b)
			c := cpu()
			for range n {
				p.ParseSQL(x[1])
			}
			c = cpu() - c
			const kept = 10000
			trees := make([]ast.StmtNode, 0, kept)
			before := live()
			for range kept {
				// A text of its own, as it comes from a client.
				s, _, _ := p.ParseSQL(strings.Clone(x[1]))
				trees = append(trees, s[0])
			}
			held := live() - before
			runtime.KeepAlive(trees)
			fmt.Printf("%-13s %5d bytes: %7.0f ns, %7.0f ns CPU, %4d allocations, %6d bytes; a kept tree with its text has %d bytes\n", x[0], len(x[1]), float64(d.Nanoseconds())/float64(n), float64(c)/float64(n), (b.Mallocs-a.Mallocs)/uint64(n), (b.TotalAlloc-a.TotalAlloc)/uint64(n), held/kept)
		}
		return
	}
	mb, err := strconv.Atoi(what)
	check(err)
	s := bigInsert(mb)
	base, rss := live(), status("VmRSS")
	var a, b runtime.MemStats
	runtime.ReadMemStats(&a)
	t := time.Now()
	n, _, err := p.ParseSQL(s)
	d := time.Since(t)
	check(err)
	runtime.ReadMemStats(&b)
	peak := status("VmHWM")
	p = nil
	size := uint64(len(s))
	held := live() - base
	runtime.KeepAlive(s)
	runtime.KeepAlive(n)
	f := func(x uint64) float64 { return float64(x) / float64(size) }
	fmt.Printf("INSERT with %d bytes: %v, allocated %.1f x the text, resident memory grew by %.1f x at the peak, the tree holds %.1f x\n", size, d, f(b.TotalAlloc-a.TotalAlloc), f((peak-rss)*1024), f(held))
}

// bigInsert is an INSERT with mb megabytes of rows as sysbench writes them, but short.
func bigInsert(mb int) string {
	var b strings.Builder
	b.WriteString("INSERT INTO sbtest1 (id, k, c) VALUES ")
	for i := 1; b.Len() < mb<<20; i++ {
		if i > 1 {
			b.WriteString(", ")
		}
		fmt.Fprintf(&b, "(%d, %d, 'row %d of a long statement')", i, i*7%1000, i)
	}
	return strings.Clone(b.String())
}

// status reads a number in kilobytes from /proc.
func status(name string) uint64 {
	b, err := os.ReadFile("/proc/self/status")
	check(err)
	for _, l := range strings.Split(string(b), "\n") {
		if f := strings.Fields(l); len(f) > 1 && f[0] == name+":" {
			n, _ := strconv.ParseUint(f[1], 10, 64)
			return n
		}
	}
	return 0
}
