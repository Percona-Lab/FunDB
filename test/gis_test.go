package test

import (
	"context"
	"database/sql"
	"fmt"
	"math"
	"math/rand/v2"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/Percona-Lab/FunDB/internal/fdb"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// ground is where the geometries of a test are.
type ground struct {
	name   string
	mode   store.Compat
	column string // what follows GEOMETRY NOT NULL
	srid   int
	w, h   float64 // from -w to w and from -h to h
}

var grounds = []ground{
	{"plane", store.MySQL97, "SRID 0", 0, 1000, 1000},
	{"globe", store.MySQL97, "SRID 4326", 4326, 180, 90},
	{"maria", store.MariaDB, "", 0, 1000, 1000},
	{"mariaglobe", store.MariaDB, "REF_SYSTEM_ID=4326", 4326, 180, 90},
}

func (g ground) geographic() bool { return g.mode == store.MySQL97 && g.srid == 4326 }

// place returns a point. Many of them are near a few places, or near an edge of the ground.
func (g ground) place(r *rand.Rand) (x, y float64) {
	switch r.IntN(6) {
	case 0:
		x, y = g.w*(2*r.Float64()-1), g.h*(2*r.Float64()-1)
	case 1: // both sides of the antimeridian
		x, y = g.w*(1-0.01*r.Float64()), g.h*(2*r.Float64()-1)
		if r.IntN(2) == 0 {
			x = -x
		}
	case 2: // the poles
		x, y = g.w*(2*r.Float64()-1), g.h*(1-0.01*r.Float64())
		if r.IntN(2) == 0 {
			y = -y
		}
	default:
		at := rand.New(rand.NewPCG(uint64(r.IntN(12)), 5))
		x = g.w * (1.8*at.Float64() - 0.9 + 0.04*r.NormFloat64())
		y = g.h * (1.8*at.Float64() - 0.9 + 0.04*r.NormFloat64())
	}
	return max(-g.w, min(g.w, x)), max(-g.h, min(g.h, y))
}

// ring returns the corners of a star around a point, in order and without the first again.
func (g ground) ring(r *rand.Rand, x, y, size float64) []string {
	n := 3 + r.IntN(5)
	out := make([]string, n)
	turn := r.Float64()
	for i := range out {
		sin, cos := math.Sincos((float64(i) + turn) * 2 * math.Pi / float64(n))
		d := size * (0.5 + r.Float64()/2)
		out[i] = g.pair(x+d*cos, max(-g.h, min(g.h, y+d*sin)))
	}
	return out
}

// pair writes a point as it is in WKT, on the other side of the antimeridian if need be.
func (g ground) pair(x, y float64) string {
	if g.geographic() {
		if x > g.w {
			x -= 2 * g.w
		} else if x <= -g.w {
			x += 2 * g.w
		}
	}
	return fmt.Sprintf("%.9f %.9f", x, y)
}

func (g ground) polygon(r *rand.Rand, size float64) string {
	x, y := g.place(r)
	if g.geographic() { // around a pole, the corners would be in disorder
		y = max(size-89, min(89-size, y))
	}
	c := g.ring(r, x, y, size)
	return "((" + strings.Join(c, ",") + "," + c[0] + "))"
}

// wkt returns a geometry of any type. size is that of the larger ones.
func (g ground) wkt(r *rand.Rand, size float64) string {
	size *= r.Float64() * r.Float64()
	point := func() string { return g.pair(g.place(r)) }
	line := func() string {
		x, y := g.place(r)
		c := g.ring(r, x, y, size+g.h/1e6)
		return "(" + strings.Join(c[:2+r.IntN(len(c)-1)], ",") + ")"
	}
	size += g.h / 1e6
	switch r.IntN(12) {
	case 0:
		return "LINESTRING" + line()
	case 1:
		return "MULTILINESTRING(" + line() + "," + line() + ")"
	case 2:
		return "MULTIPOINT(" + point() + "," + point() + ")"
	case 3, 4, 5:
		return "POLYGON" + g.polygon(r, size)
	case 6:
		return "GEOMETRYCOLLECTION(POINT(" + point() + "),LINESTRING" + line() + ")"
	case 7:
		if r.IntN(4) == 0 {
			return "GEOMETRYCOLLECTION EMPTY"
		}
	}
	return "POINT(" + point() + ")"
}

func (g ground) literal(r *rand.Rand, size float64) string { return g.read(g.wkt(r, size)) }

// read makes an expression of a WKT with the longitude first.
func (g ground) read(wkt string) string {
	if g.geographic() {
		return fmt.Sprintf("ST_GeomFromText('%s',%d,'axis-order=long-lat')", wkt, g.srid)
	}
	return fmt.Sprintf("ST_GeomFromText('%s',%d)", wkt, g.srid)
}

func (g ground) fill(t *testing.T, c querier, table string, from, to int) {
	t.Helper()
	r := rand.New(rand.NewPCG(uint64(from), 3))
	for ; from < to; from += 300 {
		var b strings.Builder
		for id := from; id < min(from+300, to); id++ {
			fmt.Fprintf(&b, ",(%d,%d,%s)", id, id%10, g.literal(r, g.h/8))
		}
		exec(t, c, "INSERT INTO "+table+" VALUES "+b.String()[1:])
	}
}

func (g ground) open(t *testing.T) (first, second *sql.DB) {
	addr, db := inMode(t, g.mode)
	first = openAt(t, addr, db, true)
	if g.mode == store.MySQL97 {
		return first, openAt(t, addr2, db, true)
	}
	return first, openAt(t, addr, db, true)
}

// condition returns one about the column col, for which an index can be of use.
func (g ground) condition(r *rand.Rand, col, other string) string {
	if n := r.IntN(8); n == 0 && !g.geographic() || n == 1 {
		most := g.h * r.Float64() * r.Float64() / 10
		if g.geographic() {
			most *= 111000
		}
		return fmt.Sprintf("ST_Distance(%s,%s) %s %g", col, other, []string{"<", "<="}[r.IntN(2)], most)
	}
	names := strings.Fields("ST_Contains ST_Within ST_Intersects ST_Intersects ST_Crosses ST_Overlaps ST_Touches ST_Equals MBRContains MBRWithin MBRIntersects MBROverlaps MBRTouches MBREquals MBRCoveredBy")
	name := names[r.IntN(len(names))]
	if g.mode == store.MariaDB && name == "MBRCoveredBy" {
		name = "MBRWithin"
	}
	if r.IntN(2) == 0 {
		return fmt.Sprintf("%s(%s,%s)", name, col, other)
	}
	return fmt.Sprintf("%s(%s,%s)", name, other, col)
}

func usesPlaces(t *testing.T, q querier, query string) bool {
	t.Helper()
	return slices.ContainsFunc(rows(t, q, "EXPLAIN "+query), func(row string) bool {
		return strings.Contains(row, "|range|") && strings.Contains(row, "|34|") || strings.Contains(row, "Using spatial index") || strings.Contains(row, "Spatial index search")
	})
}

// calculated tells whether err is that of a geometry for which there is no result, as for an
// ST_Overlaps of a collection.
func calculated(err error) bool {
	return hasCode(err, 1213) || err != nil && strings.Contains(err.Error(), "FoundationDB error 1031") || hasCode(err, 3038) || hasCode(err, 3055) || hasCode(err, 3727)
}

// lines is rows with an error.
func lines(q querier, text string) (out []string, err error) {
	r, err := q.QueryContext(context.Background(), text)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	names, _ := r.Columns()
	values, into := make([]sql.NullString, len(names)), make([]any, len(names))
	for i := range values {
		into[i] = &values[i]
	}
	for r.Next() {
		if err := r.Scan(into...); err != nil {
			return nil, err
		}
		var b strings.Builder
		for _, v := range values {
			fmt.Fprintf(&b, "|%s", v.String)
		}
		out = append(out, b.String())
	}
	return out, r.Err()
}

// TestSpatialIndex compares searches with an index to those without, while rows come, go
// and change on two servers.
func TestSpatialIndex(t *testing.T) {
	for _, g := range grounds {
		t.Run(g.name, func(t *testing.T) {
			c, other := g.open(t)
			t.Parallel()
			testSpatialIndex(t, g, c, other)
		})
	}
}

func testSpatialIndex(t *testing.T, g ground, c, other *sql.DB) {
	const start = 3000
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, c INT NOT NULL, g GEOMETRY NOT NULL "+g.column+", SPATIAL KEY places (g), KEY (c))")
	g.fill(t, c, "t", 0, start)
	exec(t, c, "ANALYZE TABLE t")
	stop := make(chan struct{})
	var writers, readers sync.WaitGroup
	var last atomic.Int64
	last.Store(start)
	for w := range 4 {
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
				switch id := r.IntN(int(last.Load())); r.IntN(7) {
				case 0, 1:
					_, err = d.Exec(fmt.Sprintf("DELETE FROM t WHERE id BETWEEN %d AND %d", id, id+8))
				case 2, 3:
					_, err = d.Exec(fmt.Sprintf("UPDATE t SET g=%s WHERE id BETWEEN %d AND %d", g.literal(r, g.h/8), id, id+3))
				case 4:
					_, err = d.Exec(fmt.Sprintf("UPDATE t SET c=c+1 WHERE %s LIMIT 5", g.condition(r, "g", g.literal(r, g.h/8))))
				case 5:
					_, err = d.Exec(fmt.Sprintf("UPDATE t SET id=-id WHERE id=%d", id))
				default:
					var b strings.Builder
					n := 20
					for at := last.Add(int64(n)); n > 0; n-- {
						fmt.Fprintf(&b, ",(%d,%d,%s)", at-int64(n), n%10, g.literal(r, g.h/8))
					}
					_, err = d.Exec("REPLACE INTO t VALUES " + b.String()[1:])
				}
				if err != nil && !calculated(err) {
					t.Error(err)
					return
				}
			}
		})
	}
	var done, used, found atomic.Int64
	rounds := 100
	if fdb.EarlyPast {
		rounds = 15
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
			r := rand.New(rand.NewPCG(uint64(w), 8))
			for range rounds {
				exec(t, conn, "START TRANSACTION")
				var err error
				change := func(q string) {
					if err == nil {
						_, err = conn.ExecContext(ctx, q)
					}
				}
				if w%2 == 1 { // sees what it writes itself
					change(fmt.Sprintf("REPLACE INTO t VALUES (%d,1,%s),(%d,2,%s)", -1000000-w, g.literal(r, g.h/3), -1000010-w, g.literal(r, g.h/100)))
					change("SAVEPOINT a")
					change(fmt.Sprintf("UPDATE t SET g=%s WHERE id IN (%d,%d)", g.literal(r, g.h/3), -1000000-w, 100*w))
					change(fmt.Sprintf("DELETE FROM t WHERE id=%d", -1000010-w))
					if r.IntN(2) == 0 {
						change("ROLLBACK TO SAVEPOINT a")
					}
				}
				size := g.h * []float64{0.001, 0.05, 0.4, 0.8}[r.IntN(4)]
				q := "SELECT id FROM t WHERE " + g.condition(r, "g", g.literal(r, size))
				switch r.IntN(6) {
				case 0:
					q += " AND c < 5"
				case 1:
					q += " OR " + g.condition(r, "g", g.literal(r, size))
				case 2:
					q += " AND " + g.condition(r, "g", g.literal(r, size))
				case 3:
					q = strings.Replace(q, "SELECT id", "SELECT ST_AsText(g), id", 1)
				}
				q += " ORDER BY id"
				if r.IntN(5) == 0 {
					q += " FOR SHARE"
				}
				if r.IntN(4) == 0 && !g.geographic() || g.geographic() && r.IntN(12) == 0 {
					q = fmt.Sprintf("SELECT id, ST_Distance(g,%s) AS d FROM t WHERE c>=0 HAVING d IS NOT NULL ORDER BY d, id LIMIT %d", g.read("POINT("+g.pair(g.place(r))+")"), 1+r.IntN(30))
				}
				var plain []string
				if err == nil {
					plain, err = lines(conn, strings.Replace(q, "FROM t", "FROM t IGNORE INDEX (places)", 1))
				}
				if err == nil {
					for _, how := range []string{"", "FORCE INDEX (places)"} {
						text := strings.Replace(q, "FROM t", "FROM t "+how, 1)
						got, err := lines(conn, text)
						if calculated(err) {
							break
						}
						if err != nil || !slices.Equal(got, plain) {
							t.Errorf("%s:\n%v %v\nwithout the index\n%v", text, got, err, plain)
						}
						if usesPlaces(t, conn, text) {
							used.Add(1)
						}
					}
					done.Add(1)
					found.Add(int64(len(plain)))
				} else if !calculated(err) {
					t.Errorf("%s: %v", q, err)
				}
				if _, err := conn.ExecContext(ctx, []string{"COMMIT", "ROLLBACK"}[r.IntN(2)]); err != nil && !calculated(err) {
					t.Error(err)
				}
			}
		})
	}
	readers.Wait()
	close(stop)
	writers.Wait()
	t.Logf("%s rows, %d searches, %d uses of the index, %d results", value(t, c, "SELECT COUNT(*) FROM t"), done.Load(), used.Load(), found.Load())
	if done.Load() < int64(rounds)*2 || used.Load() < int64(rounds) || found.Load() == 0 {
		t.Error("too few")
	}
}

// TestSpatialJoin compares joins, and statements that change rows, with an index and
// without.
func TestSpatialJoin(t *testing.T) {
	for _, g := range grounds {
		t.Run(g.name, func(t *testing.T) {
			c, _ := g.open(t)
			t.Parallel()
			for _, name := range []string{"a", "b", "plain"} {
				keys := ", SPATIAL KEY places (g)"
				if name == "plain" {
					keys = ""
				}
				exec(t, c, "CREATE TABLE "+name+" (id INT PRIMARY KEY, c INT NOT NULL, g GEOMETRY NOT NULL "+g.column+keys+")")
			}
			n, joins := 400, 40
			if g.geographic() { // without an index, this takes long
				n, joins = 150, 30
			}
			g.fill(t, c, "a", 0, n)
			g.fill(t, c, "b", 3000, 3000+2*n)
			exec(t, c, "INSERT INTO plain SELECT * FROM b")
			exec(t, c, "ANALYZE TABLE a, b, plain")
			r := rand.New(rand.NewPCG(7, 7))
			used, found := 0, 0
			for range joins {
				on := g.condition(r, "x.g", "y.g")
				var q string
				switch r.IntN(6) {
				case 0:
					q = "SELECT x.id, y.id FROM a y LEFT JOIN %s x ON " + on + " ORDER BY 1,2"
				case 1:
					q = "SELECT y.id FROM a y WHERE EXISTS (SELECT 1 FROM %s x WHERE " + on + ") ORDER BY 1"
				case 2:
					q = "SELECT y.id FROM a y WHERE NOT EXISTS (SELECT 1 FROM %s x WHERE " + on + " AND x.c<5) ORDER BY 1"
				case 3:
					q = "SELECT y.id, (SELECT COUNT(*) FROM %s x WHERE " + on + ") FROM a y ORDER BY 1"
				case 4:
					q = "SELECT y.c, COUNT(*), MIN(x.id) FROM a y JOIN %s x ON " + on + " AND x.c=y.c GROUP BY y.c ORDER BY 1"
				default:
					q = "SELECT x.id, y.id FROM a y JOIN %s x ON " + on + " ORDER BY 1,2"
				}
				q = strings.ReplaceAll(q, "%s", "\x00")
				with, without := strings.ReplaceAll(q, "\x00", "b"), strings.ReplaceAll(q, "\x00", "plain")
				got, err := lines(c, with)
				if calculated(err) {
					continue
				}
				expected, err2 := lines(c, without)
				if err != nil || err2 != nil || !slices.Equal(got, expected) {
					t.Errorf("%s: %d rows %v, without an index %d rows %v", with, len(got), err, len(expected), err2)
				}
				if usesPlaces(t, c, with) {
					used++
				}
				found += len(expected)
			}
			t.Log(used, "uses of the index,", found, "results")
			if used < joins/4 || found < 1000 {
				t.Error("too few")
			}
			for range 25 {
				where := g.condition(r, "g", g.literal(r, g.h/2))
				what := []string{"UPDATE %s SET c=c+1 WHERE ", "DELETE FROM %s WHERE ", "UPDATE %s SET g=" + g.literal(r, g.h/8) + " WHERE "}[r.IntN(3)] + where
				one, err := c.Exec(fmt.Sprintf(what, "b"))
				two, err2 := c.Exec(fmt.Sprintf(what, "plain"))
				if calculated(err) || calculated(err2) { // nothing has changed, or another row was the first
					exec(t, c, "REPLACE INTO plain SELECT * FROM b")
					exec(t, c, "DELETE FROM plain WHERE id NOT IN (SELECT id FROM b)")
					continue
				}
				if err != nil || err2 != nil {
					t.Fatal(what, err, err2)
				}
				n, _ := one.RowsAffected()
				if m, _ := two.RowsAffected(); n != m {
					t.Errorf("%s: %d rows, without an index %d", what, n, m)
				}
			}
			want(t, c, []string{"0"}, "SELECT COUNT(*) FROM b LEFT JOIN plain p USING (id) WHERE p.id IS NULL OR p.c<>b.c OR HEX(p.g)<>HEX(b.g)")
		})
	}
}

// TestSpatialBuild makes indexes for rows that are there, while others change.
func TestSpatialBuild(t *testing.T) {
	for _, g := range grounds {
		t.Run(g.name, func(t *testing.T) {
			c, other := g.open(t)
			t.Parallel()
			exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, c INT NOT NULL, g GEOMETRY NOT NULL "+g.column+")")
			g.fill(t, c, "t", 0, 6000)
			stop := make(chan struct{})
			var writers sync.WaitGroup
			for w := range 2 {
				writers.Go(func() {
					d := []*sql.DB{c, other}[w]
					r := rand.New(rand.NewPCG(uint64(w), 4))
					for {
						select {
						case <-stop:
							return
						default:
						}
						id := r.IntN(6000)
						for _, q := range []string{
							fmt.Sprintf("DELETE FROM t WHERE id=%d", id),
							fmt.Sprintf("UPDATE t SET g=%s WHERE id BETWEEN %d AND %d", g.literal(r, g.h/8), id+1, id+4),
							fmt.Sprintf("REPLACE INTO t VALUES (%d,1,%s)", id, g.literal(r, g.h/8)),
						} {
							if _, err := d.Exec(q); err != nil && !hasCode(err, 1213) {
								t.Error(q, err)
								return
							}
						}
					}
				})
			}
			r := rand.New(rand.NewPCG(4, 4))
			for i, q := range []string{
				"CREATE SPATIAL INDEX places ON t (g)",
				"ALTER TABLE t DROP INDEX places, ADD SPATIAL INDEX places (g), ADD COLUMN more INT DEFAULT 5 FIRST",
				"ALTER TABLE t DROP INDEX places, DROP COLUMN more",
				"ALTER TABLE t ADD SPATIAL INDEX places (g)",
			} {
				if i == 1 { // the statements of the writers have no list of columns
					close(stop)
					writers.Wait()
				}
				exec(t, c, q)
				if i == 2 {
					continue
				}
				for range 20 {
					q := "SELECT id FROM t FORCE INDEX (places) WHERE " + g.condition(r, "g", g.literal(r, g.h/2)) + " ORDER BY id"
					conn, err := c.Conn(context.Background())
					if err != nil {
						t.Fatal(err)
					}
					exec(t, conn, "START TRANSACTION")
					got, err := lines(conn, q)
					expected, err2 := lines(conn, strings.Replace(q, "FORCE", "IGNORE", 1))
					exec(t, conn, "ROLLBACK")
					conn.Close()
					if calculated(err) || calculated(err2) {
						continue
					}
					if err != nil || err2 != nil || !slices.Equal(got, expected) {
						t.Errorf("%s: %v %v, without the index %v %v", q, got, err, expected, err2)
					}
				}
			}
			want(t, c, []string{"t|1|places|SPATIAL"}, "SELECT table_name, seq_in_index, index_name, index_type FROM information_schema.statistics WHERE table_schema=DATABASE() AND index_name='places'")
		})
	}
}

// TestSpatialSystemRights checks who may define reference systems.
func TestSpatialSystemRights(t *testing.T) {
	c := open(t, true)
	exec(t, c, "DROP USER IF EXISTS surveyor")
	exec(t, c, "CREATE USER surveyor IDENTIFIED BY 'x'")
	defer exec(t, c, "DROP USER surveyor")
	u, err := sql.Open("mysql", "surveyor:x@tcp("+addr+")/")
	if err != nil {
		t.Fatal(err)
	}
	defer u.Close()
	const create = `CREATE SPATIAL REFERENCE SYSTEM 990001 NAME 'of the test' DEFINITION 'GEOGCS["x",DATUM["d",SPHEROID["s",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.017453292519943278],AXIS["Lat",NORTH],AXIS["Lon",EAST]]'`
	fails(t, u, 6427, create)
	exec(t, c, "GRANT CREATE_SPATIAL_REFERENCE_SYSTEM ON *.* TO surveyor")
	exec(t, u, create)
	want(t, c, []string{"990001"}, "SELECT SRS_ID FROM information_schema.ST_SPATIAL_REFERENCE_SYSTEMS WHERE SRS_NAME = 'of the test'")
	exec(t, u, "DROP SPATIAL REFERENCE SYSTEM 990001")
	exec(t, c, "REVOKE CREATE_SPATIAL_REFERENCE_SYSTEM ON *.* FROM surveyor")
	fails(t, u, 6427, "DROP SPATIAL REFERENCE SYSTEM IF EXISTS 990001")
}

// TestSpatialRoutines uses shapes as parameters, variables and results of routines, and in triggers.
func TestSpatialRoutines(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE a (id INT PRIMARY KEY, p POINT NOT NULL, g GEOMETRY, SPATIAL KEY (p))")
	exec(t, c, "CREATE TRIGGER tr BEFORE INSERT ON a FOR EACH ROW BEGIN IF NEW.g IS NULL THEN SET NEW.g = ST_GeomFromText('LINESTRING(0 0,2 6)'); END IF; END")
	exec(t, c, "CREATE PROCEDURE near(IN x DOUBLE, IN y DOUBLE, IN r DOUBLE) BEGIN DECLARE c POINT; SET c = POINT(x, y); SELECT id, ST_Distance(p, c) AS d FROM a WHERE ST_Distance(p, c) < r ORDER BY d; END")
	exec(t, c, "CREATE FUNCTION centre(g GEOMETRY) RETURNS POINT DETERMINISTIC BEGIN DECLARE e GEOMETRY; SET e = ST_Envelope(g); RETURN ST_Centroid(e); END")
	exec(t, c, "INSERT INTO a VALUES (1, POINT(1.25, -2.5), NULL), (2, POINT(3, 4), ST_GeomFromText('LINESTRING(0 0,1 1)')), (3, POINT(90, 9), NULL)")
	want(t, c, []string{"1|3.5089172119045497", "2|3.605551275463989"}, "CALL near(1, 1, 6)")
	want(t, c, []string{"1|POINT(1 3)", "2|POINT(0.5 0.5)", "3|POINT(1 3)"}, "SELECT id, ST_AsText(centre(g)) FROM a ORDER BY id")
	exec(t, c, "CREATE VIEW v AS SELECT id, ST_X(p) AS x, centre(g) AS m FROM a")
	want(t, c, []string{"3|90|3"}, "SELECT id, x, ST_Y(m) FROM v WHERE x > 50")
}
