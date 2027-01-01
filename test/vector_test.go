package test

import (
	"context"
	"database/sql"
	"encoding/hex"
	"fmt"
	"math"
	"math/rand/v2"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/vector"
)

const vectorDims = 24

// somewhere returns a vector near one of a few places, as real ones are.
func somewhere(r *rand.Rand) string {
	places := rand.New(rand.NewPCG(uint64(r.IntN(40)), 5))
	v := make([]float32, vectorDims)
	for i := range v {
		v[i] = float32(places.NormFloat64()*3 + r.NormFloat64())
	}
	return string(vector.Append(nil, v))
}

// vectorTable makes a table t with n rows. more is what follows the columns id, c and v.
func vectorTable(t *testing.T, c *sql.DB, n int, more string) {
	t.Helper()
	exec(t, c, fmt.Sprintf("CREATE TABLE t (id INT PRIMARY KEY, c INT NOT NULL, v VECTOR(%d) NOT NULL%s)", vectorDims, more))
	addVectors(t, c, 0, n)
}

func addVectors(t *testing.T, c querier, from, to int) {
	t.Helper()
	r := rand.New(rand.NewPCG(uint64(from), 3))
	for ; from < to; from += 500 {
		var b strings.Builder
		for id := from; id < min(from+500, to); id++ {
			fmt.Fprintf(&b, ",(%d,%d,x'%x')", id, id%10, somewhere(r))
		}
		exec(t, c, "INSERT INTO t VALUES "+b.String()[1:])
	}
}

// nearestTo is a search. how is a condition, or nothing.
func nearestTo(v, how, metric string, limit int) string {
	return fmt.Sprintf("SELECT id FROM t %s ORDER BY DISTANCE(v, x'%x', '%s'), id LIMIT %d", how, v, metric, limit)
}

func usesVectors(t *testing.T, q querier, query string) bool {
	t.Helper()
	return strings.Contains(rows(t, q, "EXPLAIN FORMAT=TRADITIONAL "+query)[0], "Using vector index")
}

// orderly waits until the background has nothing to do for an index.
func orderly(t *testing.T, schema, table, index string) (clusters int) {
	t.Helper()
	db.needed(t)
	open, closed, entries := 0, 0, 0
	for i := range 180 {
		var err error
		before := entries
		text := db.get(t, "/clusters", map[string]string{"schema": schema, "table": table, "index": index})
		if _, err = fmt.Sscan(text, &open, &closed, &entries); err != nil {
			t.Fatal(text, err)
		}
		if closed == 0 && entries == before {
			return open
		}
		if i%20 == 0 {
			t.Logf("index %s: %d open clusters, %d closed ones, %d entries", index, open, closed, entries)
		}
		time.Sleep(500 * time.Millisecond)
	}
	t.Errorf("index %s: %d open clusters, %d closed ones", index, open, closed)
	return open
}

// TestVectorSearch compares searches with an index to those without. In the meantime rows
// come, go and change on two servers.
func TestVectorSearch(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	other := openAt(t, addr2, db, true)
	vectorTable(t, c, 6000, ", VECTOR KEY far (v), VECTOR KEY turned (v) DISTANCE=cosine")
	exec(t, c, "ANALYZE TABLE t")
	if !usesVectors(t, c, nearestTo(somewhere(rand.New(rand.NewPCG(1, 1))), "", "euclidean", 10)) {
		t.Fatal("no use of the index")
	}
	stop := make(chan struct{})
	var writers, readers sync.WaitGroup
	var last atomic.Int64
	last.Store(6000)
	for w := range 6 {
		writers.Go(func() {
			d := []*sql.DB{c, other}[w%2]
			r := rand.New(rand.NewPCG(uint64(w), 9))
			for {
				select {
				case <-stop:
					return
				default:
				}
				var err error
				switch id := r.IntN(int(last.Load())); r.IntN(6) {
				case 0:
					_, err = d.Exec(fmt.Sprintf("DELETE FROM t WHERE id=%d", id))
				case 1, 2:
					_, err = d.Exec(fmt.Sprintf("UPDATE t SET v=x'%x' WHERE id BETWEEN %d AND %d", somewhere(r), id, id+3))
				case 3:
					_, err = d.Exec(fmt.Sprintf("UPDATE t SET c=c+1 WHERE id=%d", id))
				default:
					var b strings.Builder
					n := 40
					for at := last.Add(int64(n)); n > 0; n-- {
						fmt.Fprintf(&b, ",(%d,%d,x'%x')", at-int64(n), n%10, somewhere(r))
					}
					_, err = d.Exec("REPLACE INTO t VALUES " + b.String()[1:])
				}
				if err != nil && !hasCode(err, 1213) {
					t.Error(err)
					return
				}
			}
		})
	}
	var done, found, expected atomic.Int64
	rounds := 60
	if fdb.EarlyPast { // slow, while the writers are not
		rounds = 6
	}
	for w := range 4 {
		readers.Go(func() {
			ctx := context.Background()
			conn, err := []*sql.DB{c, other}[w%2].Conn(ctx)
			if err != nil {
				t.Error(err)
				return
			}
			defer conn.Close()
			all := w < 2 // clusters are read, so that the result has to be exact
			if all {
				exec(t, conn, "SET fundb_vector_recall = 1")
			}
			r := rand.New(rand.NewPCG(uint64(w), 8))
			for range rounds {
				exec(t, conn, "START TRANSACTION")
				if w%2 == 1 { // sees what it writes itself
					exec(t, conn, fmt.Sprintf("REPLACE INTO t VALUES (%d,1,x'%x'),(%d,2,x'%x')", -w, somewhere(r), -w-10, somewhere(r)))
					exec(t, conn, "SAVEPOINT a")
					exec(t, conn, fmt.Sprintf("UPDATE t SET v=x'%x' WHERE id IN (%d,%d)", somewhere(r), -w, 100*w))
					exec(t, conn, fmt.Sprintf("DELETE FROM t WHERE id=%d", -w-10))
					if r.IntN(2) == 0 {
						exec(t, conn, "ROLLBACK TO SAVEPOINT a")
					}
				}
				metric := []string{"euclidean", "euclidean_squared", "cosine"}[r.IntN(3)]
				how := []string{"", "", "WHERE c < 3", "WHERE id % 2 = 0"}[r.IntN(4)]
				q := nearestTo(somewhere(r), how, metric, 1+r.IntN(20))
				got, err := query2(conn, q)
				if err == nil {
					var exact []string
					if exact, err = query2(conn, strings.Replace(q, "FROM t", "FROM t IGNORE INDEX (far, turned)", 1)); err == nil {
						if all && !slices.Equal(got, exact) {
							t.Errorf("%.40s...: %v, exactly %v", q, got, exact)
						}
						if len(got) != len(exact) {
							t.Errorf("%d rows instead of %d", len(got), len(exact))
						}
						for _, id := range got {
							if slices.Contains(exact, id) {
								found.Add(1)
							}
						}
						expected.Add(int64(len(exact)))
						done.Add(1)
					}
				}
				if err != nil && !hasCode(err, 1213) {
					t.Error(err)
				}
				if _, err := conn.ExecContext(ctx, []string{"COMMIT", "ROLLBACK"}[r.IntN(2)]); err != nil && !hasCode(err, 1213) {
					t.Error(err)
				}
			}
		})
	}
	readers.Wait()
	close(stop)
	writers.Wait()
	if recall := float64(found.Load()) / float64(expected.Load()); recall < 0.93 || done.Load() < int64(rounds)*5/2 {
		t.Errorf("%d searches, recall %.3f", done.Load(), recall)
	}
	t.Log(value(t, c, "SELECT COUNT(*) FROM t"), "rows,", done.Load(), "searches")
	far, turned := orderly(t, t.Name(), "t", "far"), orderly(t, t.Name(), "t", "turned")
	t.Log(far, "and", turned, "clusters")
	if far < 12 || turned < 12 {
		t.Errorf("%d and %d clusters", far, turned)
	}
	// An index with few rows needs few clusters.
	for affected := int64(1); affected > 0; {
		affected, _ = exec(t, c, "DELETE FROM t WHERE id > 100 LIMIT 2000").RowsAffected()
	}
	want(t, c, []string{"0"}, "SELECT COUNT(*) FROM t WHERE id > 100")
}

func query2(q querier, text string) (out []string, err error) {
	r, err := q.QueryContext(context.Background(), text)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	for r.Next() {
		var s string
		if err := r.Scan(&s); err != nil {
			return nil, err
		}
		out = append(out, s)
	}
	return out, r.Err()
}

// TestVectorPlans checks when a search uses an index, and that the result does not depend
// on it.
func TestVectorPlans(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		vectorTable(t, c, 5000, ", KEY (c), VECTOR KEY (v)")
		exec(t, c, "SET GLOBAL fundb_vector_recall = 0.95")
		c.SetMaxOpenConns(1)
		exec(t, c, "SET fundb_vector_recall = 1")
		exec(t, c, "ANALYZE TABLE t")
		v := somewhere(rand.New(rand.NewPCG(4, 4)))
		of := func(metric string) string { return fmt.Sprintf("DISTANCE(v, x'%x', '%s')", v, metric) }
		d := of("euclidean")
		for _, x := range []struct {
			query string
			uses  bool
		}{
			{"SELECT id FROM t ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM t ORDER BY " + d + ", id LIMIT 7 OFFSET 5", true},
			{"SELECT id FROM t FORCE INDEX (v) ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM t FORCE INDEX (v) WHERE c = 3 ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM t USE INDEX (c) ORDER BY " + d + " LIMIT 7", false},
			{"SELECT id FROM t IGNORE INDEX (v) ORDER BY " + d + " LIMIT 7", false},
			{"SELECT id, " + d + " d, c FROM t ORDER BY d LIMIT 7", true},
			{"SELECT id FROM t ORDER BY " + of("euclidean_squared") + " LIMIT 7", true},
			{fmt.Sprintf("SELECT id FROM t ORDER BY VEC_DISTANCE_EUCLIDEAN(x'%x', v) LIMIT 7", v), true},
			{fmt.Sprintf("SELECT id FROM t ORDER BY VEC_DISTANCE(v, x'%x') LIMIT 7", v), true},
			{"SELECT id FROM t ORDER BY " + of("cosine") + " LIMIT 7", false},
			{"SELECT id FROM t ORDER BY " + of("dot") + " LIMIT 7", false},
			{"SELECT id FROM t ORDER BY " + d + " DESC LIMIT 7", false},
			{"SELECT id FROM t ORDER BY " + d + ", c LIMIT 7", false},
			{"SELECT id FROM t ORDER BY " + d, false},
			{"SELECT DISTINCT id, " + d + " d FROM t ORDER BY d LIMIT 3", false},
			{"SELECT c, COUNT(*) FROM t GROUP BY c, " + d + " ORDER BY " + d + " LIMIT 7", false},
			{"SELECT id FROM t WHERE id BETWEEN 7 AND 60 ORDER BY " + d + " LIMIT 7", false},
			{"SELECT id FROM t WHERE c < 9 ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM t WHERE id = 3 ORDER BY " + d + " LIMIT 7", false},
			{"SELECT id FROM t WHERE " + d + " < 5 ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id, " + d + " d FROM t HAVING d < 5 ORDER BY d LIMIT 7", true},
			{"SELECT id FROM t WHERE " + d + " < 0.01 ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM t WHERE " + d + " < NULL ORDER BY " + d + " LIMIT 7", true},
			{"SELECT id FROM (SELECT id, v FROM t ORDER BY " + d + " LIMIT 7) q", false}, // the outer one
			{"SELECT id FROM t ORDER BY " + d + " LIMIT 0", false},
		} {
			got := rows(t, c, x.query)
			exact := rows(t, c, strings.Replace(x.query, "FROM t ", "FROM t IGNORE INDEX (v) ", 1))
			if strings.Contains(x.query, "WHERE c = 3") {
				exact = rows(t, c, "SELECT id FROM t IGNORE INDEX (v) WHERE c = 3 ORDER BY "+d+" LIMIT 7")
			} else if strings.Contains(x.query, "INDEX (") {
				exact = rows(t, c, "SELECT id FROM t IGNORE INDEX (v) ORDER BY "+d+" LIMIT 7")
			}
			if strings.HasSuffix(x.query, "'euclidean')") {
				slices.Sort(got) // all rows; some are at the same distance
				slices.Sort(exact)
			}
			if !slices.Equal(got, exact) {
				t.Errorf("%s: %v, exactly %v", strings.ReplaceAll(x.query, hex.EncodeToString([]byte(v)), "..."), got, exact)
			}
			if plan := rows(t, c, "EXPLAIN FORMAT=TRADITIONAL "+x.query)[0]; strings.Contains(plan, "Using vector index") != x.uses {
				t.Errorf("%s: %s", strings.ReplaceAll(x.query, hex.EncodeToString([]byte(v)), "..."), plan)
			}
		}
		// The vector as a parameter, and one per row of another table
		want(t, c, rows(t, c, "SELECT id FROM t ORDER BY "+d+" LIMIT 7"), "SELECT id FROM t ORDER BY DISTANCE(v, ?, 'EUCLIDEAN') LIMIT 7", []byte(v))
		exec(t, c, "CREATE TABLE q (n INT PRIMARY KEY, w VECTOR(24) NOT NULL)")
		exec(t, c, "INSERT INTO q SELECT id, v FROM t WHERE id < 5")
		want(t, c, []string{"0|0", "1|1", "2|2", "3|3", "4|4"}, "SELECT n, (SELECT id FROM t ORDER BY DISTANCE(v, w, 'EUCLIDEAN') LIMIT 1) FROM q ORDER BY n")
		want(t, c, []string{"0|3", "1|3", "2|3", "3|3", "4|3"}, "SELECT n, k.c FROM q, LATERAL (SELECT COUNT(*) c FROM (SELECT id FROM t ORDER BY DISTANCE(v, w, 'EUCLIDEAN') LIMIT 3) z) k ORDER BY n")
		// A vector without a direction, and with other dimensions
		exec(t, c, "ALTER TABLE t ADD VECTOR KEY k (v) DISTANCE=cosine")
		zero := fmt.Sprintf("x'%048x%048x%048x%048x'", 0, 0, 0, 0)
		exec(t, c, "INSERT INTO t VALUES (-1, 0, "+zero+")")
		want(t, c, []string{"-1|NULL"}, "SELECT id, "+of("cosine")+" FROM t ORDER BY "+of("cosine")+" LIMIT 1")
		if n := len(rows(t, c, "SELECT id FROM t ORDER BY DISTANCE(v, "+zero+", 'cosine') LIMIT 9")); n != 9 {
			t.Errorf("%d rows", n)
		}
		if _, err := c.Exec("SELECT id FROM t ORDER BY DISTANCE(v, TO_VECTOR('[1,2]'), 'euclidean') LIMIT 1"); !hasCode(err, 1210) {
			t.Error(err)
		}
	})
}

// TestVectorDDL changes a table that is in use.
func TestVectorDDL(t *testing.T) {
	t.Parallel()
	c := open(t, true)
	vectorTable(t, c, 4000, "")
	stop := make(chan struct{})
	var wg sync.WaitGroup
	var next atomic.Int64
	next.Store(10000)
	for w := range 4 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(w), 2))
			for {
				select {
				case <-stop:
					return
				default:
				}
				id := next.Add(1)
				for _, q := range []string{fmt.Sprintf("INSERT INTO t (id, c, v) VALUES (%d, 1, x'%x')", id, somewhere(r)),
					fmt.Sprintf("UPDATE t SET v=x'%x' WHERE id=%d", somewhere(r), r.IntN(4000)), fmt.Sprintf("DELETE FROM t WHERE id=%d", id-200-int64(r.IntN(2)))} { // so that the table does not grow
					if _, err := c.Exec(q); err != nil && !hasCode(err, 1213) && !hasCode(err, 1412) {
						t.Error(err)
						return
					}
				}
			}
		})
	}
	right := func(index string) {
		t.Helper()
		if _, bad, err := checkTable(db, t.Name(), "t"); err != nil || len(bad) > 0 {
			t.Fatalf("%s: %v %v", index, err, bad[:min(len(bad), 5)])
		}
	}
	exec(t, c, "ALTER TABLE t ADD VECTOR INDEX a (v)")
	right("a")
	exec(t, c, "CREATE VECTOR INDEX b ON t (v) DISTANCE=cosine")
	right("b")
	exec(t, c, "ALTER TABLE t ADD d INT, ADD INDEX (c)")
	right("other changes")
	exec(t, c, "ALTER TABLE t DROP INDEX a")
	exec(t, c, "ALTER TABLE t FORCE")
	right("force")
	exec(t, c, "ALTER TABLE t DROP PRIMARY KEY, ADD PRIMARY KEY (id, c)")
	right("primary key")
	close(stop)
	wg.Wait()
	exec(t, c, "RENAME TABLE t TO u")
	exec(t, c, "CREATE TABLE t LIKE u")
	exec(t, c, "INSERT INTO t SELECT * FROM u WHERE id < 2000")
	right("copy")
	exec(t, c, "TRUNCATE TABLE t")
	right("truncate")
	want(t, c, []string{}, "SELECT id FROM t ORDER BY DISTANCE(v, x'"+strings.Repeat("0000803f", vectorDims)+"', 'cosine') LIMIT 3")
	fails(t, c, 1210, "ALTER TABLE u MODIFY v VECTOR(25) NOT NULL")
	fails(t, c, 1252, "ALTER TABLE u MODIFY v VECTOR(24)")
	exec(t, c, "ALTER TABLE u DROP COLUMN v")
	exec(t, c, "DROP TABLE t")
}

// TestVectorTakeOver stops the server that divides clusters and lets another one go on.
func TestVectorTakeOver(t *testing.T) {
	db.needed(t)
	t.Parallel()
	c := open(t, true)
	exec(t, c, fmt.Sprintf("CREATE TABLE t (id INT PRIMARY KEY, c INT NOT NULL, v VECTOR(%d) NOT NULL, VECTOR KEY (v))", vectorDims))
	// These servers know nothing of each other. The first ones are never asked again, and
	// what they do in the background may stop at any point.
	for n := range 5 {
		p := started(t, keyspace, "secret", how{})
		crashed := p.db.fail(t, "vectors", 3*(n+1))
		d := openAt(t, p.addr, db, true)
		addVectors(t, d, 3000*n, 3000*(n+1))
		for end := time.Now().Add(time.Minute); !crashed(); time.Sleep(20 * time.Millisecond) {
			if time.Now().After(end) {
				t.Fatal("no work on clusters")
			}
		}
	}
	exec(t, c, "SET fundb_vector_recall = 1")
	r := rand.New(rand.NewPCG(6, 6))
	for range 20 {
		q := nearestTo(somewhere(r), "", "euclidean", 10)
		want(t, c, rows(t, c, strings.Replace(q, "FROM t", "FROM t IGNORE INDEX (v)", 1)), q)
	}
	if n := orderly(t, t.Name(), "t", "v"); n < 30 {
		t.Errorf("%d clusters", n)
	}
}

// TestVectorValues has what the type and the functions do at their limits.
func TestVectorValues(t *testing.T) {
	t.Parallel()
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, v VECTOR(3))")
		exec(t, c, "INSERT INTO t VALUES (1, TO_VECTOR('[1, 2.5, -3e2]')), (2, NULL), (3, TO_VECTOR('[7]'))")
		exec(t, c, "INSERT INTO t VALUES (4, ?)", vector.Append(nil, []float32{1, 2, float32(math.Pi)}))
		want(t, c, []string{"1|[1.00000e+00,2.50000e+00,-3.00000e+02]|3", "2|NULL|NULL", "3|[7.00000e+00]|1", "4|[1.00000e+00,2.00000e+00,3.14159e+00]|3"},
			"SELECT id, FROM_VECTOR(v), VECTOR_DIM(v) FROM t ORDER BY id")
		fails(t, c, 1406, "INSERT INTO t VALUES (5, TO_VECTOR('[1,2,3,4]'))")
		fails(t, c, 6136, "INSERT INTO t VALUES (5, 'abcd')")
		fails(t, c, 6136, "INSERT INTO t VALUES (5, 1)")
		fails(t, c, 6136, "INSERT INTO t VALUES (5, x'0000c07f')")
		fails(t, c, 6138, "INSERT INTO t VALUES (5, TO_VECTOR('[1,a]'))")
		fails(t, c, 1210, "SELECT v + 1 FROM t")
		fails(t, c, 1210, "SELECT * FROM t WHERE v = 'abcd'")
		fails(t, c, 6134, "CREATE INDEX i ON t (v)")
		fails(t, c, 1252, "CREATE VECTOR INDEX i ON t (v)")
		fails(t, c, 6137, "CREATE TABLE u (v VECTOR(16384))")
		most := "[" + strings.TrimSuffix(strings.Repeat("0.5,", 16383), ",") + "]"
		exec(t, c, "CREATE TABLE u (v VECTOR(16383))")
		exec(t, c, "INSERT INTO u VALUES (TO_VECTOR(?))", most)
		want(t, c, []string{strconv.Itoa(4 * 16383)}, "SELECT LENGTH(v) FROM u")
	})
}

// TestVectorOutliers has many vectors close together, and then small groups that are far
// from them. Clusters with such a group have to be divided as well, and only once.
func TestVectorOutliers(t *testing.T) {
	c := open(t, true)
	vectorTable(t, c, 0, ", VECTOR KEY v (v)")
	r := rand.New(rand.NewPCG(3, 3))
	add := func(from, n int, distance float32) {
		t.Helper()
		var b strings.Builder
		for id := from; id < from+n; id++ {
			v := make([]float32, vectorDims)
			for i := range v {
				v[i] = float32(r.NormFloat64())
			}
			v[from%vectorDims] += distance
			fmt.Fprintf(&b, ",(%d,%d,x'%x')", id, id%10, vector.Append(nil, v))
		}
		exec(t, c, "INSERT INTO t VALUES "+b.String()[1:])
	}
	for id := 0; id < 8000; id += 500 {
		add(id, 500, 0)
	}
	orderly(t, t.Name(), "t", "v")
	for i := range 20 {
		add(10000+i*11, 10, 50)
	}
	for id := 20000; id < 28000; id += 500 {
		add(id, 500, 0)
	}
	if n := orderly(t, t.Name(), "t", "v"); n > 16000/16 {
		t.Errorf("%d clusters", n)
	}
	want(t, c, []string{"10"}, fmt.Sprintf("SELECT COUNT(*) FROM (SELECT id FROM t ORDER BY DISTANCE(v, x'%x', 'EUCLIDEAN') LIMIT 10) x WHERE id BETWEEN 10000 AND 10009",
		vector.Append(nil, append(append(make([]float32, 10000%vectorDims), 50), make([]float32, vectorDims-10000%vectorDims-1)...))))
}
