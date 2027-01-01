package test

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"math/rand/v2"
	"net/http/httptest"
	"reflect"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-sql-driver/mysql"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// branchDB returns the store of a branch or tenant.
func branchDB(t *testing.T, system *store.DB, name string) *store.DB {
	t.Helper()
	list, err := system.Tenants()
	if err != nil {
		t.Fatal(err)
	}
	for _, x := range list {
		if x.Name == name {
			return system.Tenant(x)
		}
	}
	t.Fatalf("no tenant %s", name)
	return nil
}

func checkAll(t *testing.T, db *store.DB, schema string) {
	t.Helper()
	if _, err := db.Current(); err != nil {
		t.Fatal(err)
	}
	check(t, db, schema)
}

func TestBranches(t *testing.T) {
	inside(t)
	ops, system, addresses := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.t (id INT AUTO_INCREMENT PRIMARY KEY, v VARCHAR(100), n INT, KEY (n))")
	exec(t, op, "CREATE TABLE d.other (id INT PRIMARY KEY)")
	exec(t, op, "CREATE VIEW d.w AS SELECT id, v FROM d.t WHERE n > 1")
	exec(t, op, "CREATE FUNCTION d.twice(x INT) RETURNS INT DETERMINISTIC RETURN 2 * x")
	exec(t, op, "CREATE USER app IDENTIFIED BY 'pw'")
	exec(t, op, "GRANT ALL ON d.* TO app")
	exec(t, op, "INSERT INTO d.t (v, n) VALUES ('a', 1), ('b', 2), ('c', 3)")
	exec(t, op, "INSERT INTO d.other VALUES (1), (2)")

	exec(t, op, "CREATE SNAPSHOT nightly MAX_HISTORY 1G EXPIRE 30 DAY")
	exec(t, op, "CREATE SNAPSHOT IF NOT EXISTS nightly")
	fails(t, op, 1210, "CREATE SNAPSHOT Nightly")
	fails(t, op, 1210, "CREATE BRANCH x FROM SNAPSHOT weekly")
	fails(t, op, 1210, "CREATE BRANCH x OF TENANT nobody")
	fails(t, op, 1210, "DROP SNAPSHOT weekly")
	fails(t, op, 1210, "DROP BRANCH x")
	fails(t, op, 1064, "ALTER SNAPSHOT nightly")
	exec(t, op, "DROP SNAPSHOT IF EXISTS weekly")
	exec(t, op, "DROP BRANCH IF EXISTS x")

	// What happens later is not in the snapshot.
	exec(t, op, "UPDATE d.t SET v = 'changed' WHERE id = 1")
	exec(t, op, "DELETE FROM d.t WHERE id = 2")
	exec(t, op, "INSERT INTO d.t (v, n) VALUES ('d', 4)")
	exec(t, op, "DROP TABLE d.other")
	exec(t, op, "DROP FUNCTION d.twice")
	exec(t, op, "ALTER TABLE d.t ADD COLUMN extra INT DEFAULT 7, DROP INDEX n")
	exec(t, op, "SET PASSWORD FOR app = 'new'")

	p1 := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT nightly PORT %d ADMIN 'ann' IDENTIFIED BY 'one'", p1))
	exec(t, op, "CREATE BRANCH IF NOT EXISTS dev FROM SNAPSHOT nightly")
	fails(t, op, 1210, "CREATE BRANCH dev FROM SNAPSHOT nightly")
	fails(t, op, 1210, "CREATE BRANCH Dev")
	want(t, op, []string{"nightly|NULL|ACTIVE|1"}, "SELECT snapshot_name, tenant_name, state, branches FROM information_schema.fundb_snapshots")
	dev := tenant(t, "127.0.0.1", p1, "ann:one", "d")
	want(t, dev, []string{"1|a|1", "2|b|2", "3|c|3"}, "SELECT * FROM t")
	want(t, dev, []string{"3|c|3", "2|b|2"}, "SELECT * FROM t WHERE n >= 2 ORDER BY n DESC")
	want(t, dev, []string{"3"}, "SELECT COUNT(*) FROM t")
	want(t, dev, []string{"2|b", "3|c"}, "SELECT * FROM w")
	want(t, dev, []string{"4"}, "SELECT twice(2)")
	want(t, dev, []string{"1", "2"}, "SELECT * FROM other")
	app := tenant(t, "127.0.0.1", p1, "app:pw", "d") // with the password of the snapshot
	want(t, app, []string{"3"}, "SELECT COUNT(*) FROM t")
	if c, _ := sql.Open("mysql", fmt.Sprintf("app:new@tcp(127.0.0.1:%d)/", p1)); !hasCode(c.Ping(), 1045) {
		t.Error("a password from after the snapshot is good for a branch")
	}

	w := httptest.NewRecorder()
	(&server.Metrics{Server: operating.Load()}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
	for _, line := range []string{`fundb_snapshot_max_history_bytes{tenant="",snapshot="nightly"} 1`, `fundb_snapshot_lost{tenant="",snapshot="nightly"} 0`, `fundb_snapshot_history_bytes{tenant="",snapshot="nightly"} `, `fundb_tenant_max_request_units{tenant="dev"} 1000`} {
		if !strings.Contains(w.Body.String(), line) {
			t.Errorf("metrics have no %s", line)
		}
	}

	// Neither sees what the other does.
	exec(t, dev, "INSERT INTO t (v, n) VALUES ('mine', 9)")
	exec(t, dev, "DELETE FROM t WHERE id = 1")
	exec(t, dev, "UPDATE t SET n = 20 WHERE id = 2")
	exec(t, dev, "ALTER TABLE t ADD COLUMN more VARCHAR(10) DEFAULT 'x', RENAME COLUMN v TO w")
	exec(t, dev, "CREATE INDEX by_w ON t (w)")
	exec(t, dev, "CREATE TABLE fresh (id INT PRIMARY KEY)")
	exec(t, dev, "INSERT INTO fresh VALUES (5)")
	exec(t, dev, "TRUNCATE TABLE other")
	exec(t, op, "CREATE INDEX by_v ON d.t (v)")
	exec(t, op, "CREATE TABLE d.fresh (id INT PRIMARY KEY)")
	exec(t, op, "INSERT INTO d.fresh VALUES (6)")
	want(t, dev, []string{"b|20|x", "c|3|x", "mine|9|x"}, "SELECT w, n, more FROM t")
	want(t, dev, []string{"mine|9|x"}, "SELECT w, n, more FROM t FORCE INDEX (by_w) WHERE w = 'mine'")
	want(t, dev, []string{"b", "c", "mine"}, "SELECT w FROM t FORCE INDEX (by_w) ORDER BY w")
	want(t, dev, []string{"5"}, "SELECT * FROM fresh")
	want(t, dev, []string{"0"}, "SELECT COUNT(*) FROM other")
	want(t, op, []string{"1|changed|1|7", "3|c|3|7", "4|d|4|7"}, "SELECT * FROM d.t")
	want(t, op, []string{"6"}, "SELECT * FROM d.fresh")
	checkAll(t, branchDB(t, system, "dev"), "d")
	checkAll(t, system, "d")

	// Temporary tables have nothing to do with snapshots.
	one, err := op.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	exec(t, one, "CREATE TEMPORARY TABLE d.temp (id INT PRIMARY KEY, n INT, KEY (n))")
	exec(t, one, "INSERT INTO d.temp VALUES (1, 1), (2, 2)")
	exec(t, op, "CREATE SNAPSHOT later")
	exec(t, one, "UPDATE d.temp SET n = 5")
	exec(t, one, "ALTER TABLE d.temp DROP INDEX n")
	exec(t, one, "ALTER TABLE d.temp MODIFY n VARCHAR(10)")
	exec(t, one, "DROP TABLE d.temp")
	one.Close()
	exec(t, op, "DROP SNAPSHOT later")

	// Who may only read cannot do this.
	reader, err := op.Conn(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	exec(t, reader, "SET SESSION TRANSACTION READ ONLY")
	for _, q := range []string{"CREATE SNAPSHOT x", "CREATE BRANCH x", "RESET BRANCH dev", "DROP BRANCH dev", "DROP SNAPSHOT nightly", "DROP TENANT dev"} {
		fails(t, reader, 1792, q)
	}
	exec(t, reader, "SET SESSION TRANSACTION READ WRITE")
	reader.Close()

	// Tenants and branches cannot do this themselves.
	fails(t, dev, 1290, "CREATE SNAPSHOT x")
	fails(t, dev, 1290, "CREATE BRANCH x")
	want(t, dev, []string{"dev|nightly"}, "SELECT branch_name, snapshot_name FROM information_schema.fundb_branches")
	want(t, dev, []string{}, "SELECT * FROM information_schema.fundb_snapshots")

	// A branch of the present, for a user at the common port, after some statements.
	exec(t, op, "CREATE BRANCH qa USER 'quinn' IDENTIFIED BY 'two' EXPIRE NEVER RUN 'UPDATE d.t SET v = ''masked''; DELETE FROM d.t WHERE id = 4;'")
	qa, err := sql.Open("mysql", fmt.Sprintf("quinn:two@tcp(%s)/d", addresses[0]))
	if err != nil {
		t.Fatal(err)
	}
	defer qa.Close()
	for i := 0; qa.Ping() != nil && i < 50; i++ {
		time.Sleep(100 * time.Millisecond)
	}
	want(t, qa, []string{"1|masked|1|7", "3|masked|3|7"}, "SELECT * FROM t")
	want(t, op, []string{"dev|ACTIVE|0", "qa|ACTIVE|1"}, "SELECT branch_name, state, expires IS NULL FROM information_schema.fundb_branches")
	want(t, op, []string{"2"}, "SELECT COUNT(*) FROM information_schema.fundb_snapshots")
	fails(t, op, 1105, "CREATE BRANCH bad RUN 'UPDATE d.nothing SET v = 1'")
	want(t, op, []string{"2"}, "SELECT COUNT(*) FROM information_schema.fundb_snapshots")
	want(t, op, []string{"2"}, "SELECT COUNT(*) FROM information_schema.fundb_branches")

	// Back to the start, with the accounts.
	exec(t, op, "RESET BRANCH dev")
	time.Sleep(1500 * time.Millisecond)
	dev = tenant(t, "127.0.0.1", p1, "ann:one", "d")
	want(t, dev, []string{"1|a|1", "2|b|2", "3|c|3"}, "SELECT * FROM t")
	exec(t, op, "RESET BRANCH dev TO NOW")
	time.Sleep(1500 * time.Millisecond)
	dev = tenant(t, "127.0.0.1", p1, "ann:one", "d")
	want(t, dev, []string{"1|changed|1|7", "3|c|3|7", "4|d|4|7"}, "SELECT * FROM t")
	want(t, op, []string{"0"}, "SELECT branches FROM information_schema.fundb_snapshots WHERE snapshot_name = 'nightly'")

	exec(t, op, "ALTER BRANCH DEFAULT REQUEST_UNITS 200 EXPIRE 1 HOUR MAX_HISTORY 2G")
	want(t, op, []string{"2147483648|3600|10737418240|100|200|800|900"}, "SHOW BRANCH DEFAULT")
	exec(t, op, "ALTER BRANCH dev MAX_STORAGE 1G EXPIRE 1 HOUR")
	exec(t, op, "RESET BRANCH dev TO SNAPSHOT nightly")
	fails(t, op, 1210, "DROP SNAPSHOT nightly")
	exec(t, op, "DROP BRANCH dev")
	exec(t, op, "DROP BRANCH qa")
	exec(t, op, "DROP SNAPSHOT nightly")
	want(t, op, []string{}, "SHOW SNAPSHOTS")
	want(t, op, []string{}, "SHOW BRANCHES")
	if n, err := system.HistoryKeys(); err != nil || n != 0 {
		t.Errorf("%d keys of history are left, %v", n, err)
	}
	if n, err := system.Orphans(); err != nil || n != 0 {
		t.Errorf("%d keys are left of dropped tables, %v", n, err)
	}
}

// twin is an instance and a plain copy of it that gets the same statements.
type twin struct {
	name       string
	real, copy *sql.DB
	of         *store.DB
	promoting  bool // or done
	tenant     bool // independent by now
}

func newTwin(t *testing.T, name string, real *sql.DB, of *store.DB) *twin {
	t.Helper()
	schema := scratch("twin_" + name)
	admin, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/", addr))
	if err != nil {
		t.Fatal(err)
	}
	defer admin.Close()
	exec(t, admin, "DROP DATABASE IF EXISTS "+schema)
	exec(t, admin, "CREATE DATABASE "+schema)
	c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/%s", addr, schema))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Close() })
	return &twin{name: name, real: real, copy: c, of: of}
}

// drop drops a branch, or the tenant that was one.
func (w *twin) drop(t *testing.T, op *sql.DB) {
	t.Helper()
	_, name, _ := strings.Cut(w.name, "_")
	exec(t, op, "DROP TENANT "+name)
}

// fill copies what the instance has.
func (w *twin) fill(t *testing.T, from *sql.DB) {
	t.Helper()
	for _, name := range rows(t, from, "SHOW TABLES") {
		var create string
		if err := from.QueryRow("SHOW CREATE TABLE `"+name+"`").Scan(&name, &create); err != nil {
			t.Fatal(err)
		}
		exec(t, w.copy, create)
		r, err := from.Query("SELECT * FROM `" + name + "`")
		if err != nil {
			t.Fatal(err)
		}
		cols, _ := r.Columns()
		for r.Next() {
			vals, ptrs := make([]any, len(cols)), make([]any, len(cols))
			for i := range vals {
				ptrs[i] = &vals[i]
			}
			if err := r.Scan(ptrs...); err != nil {
				t.Fatal(err)
			}
			exec(t, w.copy, "INSERT INTO `"+name+"` VALUES (?"+strings.Repeat(", ?", len(cols)-1)+")", vals...)
		}
		if err := r.Err(); err != nil {
			t.Fatal(err)
		}
	}
}

// do runs a statement on both and expects the same.
func (w *twin) do(t *testing.T, query string) {
	t.Helper()
	code := func(err error) uint16 {
		var my *mysql.MySQLError
		if errors.As(err, &my) {
			return my.Number
		} else if err != nil {
			t.Fatalf("%s: %s: %v", w.name, query, err)
		}
		return 0
	}
	a, errA := w.real.Exec(query)
	b, errB := w.copy.Exec(query)
	if code(errA) != code(errB) {
		t.Fatalf("%s: %.200s: %v, but in the copy %v", w.name, query, errA, errB)
	}
	if errA == nil {
		n, _ := a.RowsAffected()
		m, _ := b.RowsAffected()
		if n != m {
			t.Fatalf("%s: %.200s: %d rows, but in the copy %d", w.name, query, n, m)
		}
	}
}

// compare reads both in many ways.
func (w *twin) compare(t *testing.T, r *rand.Rand) {
	t.Helper()
	same := func(query string) []string {
		a, b := rows(t, w.real, query), rows(t, w.copy, query)
		if !reflect.DeepEqual(a, b) {
			i := 0
			for i < min(len(a), len(b)) && a[i] == b[i] {
				i++
			}
			t.Fatalf("%s: %s: %d rows, but in the copy %d; the first %d are the same, then\n%.300q\n%.300q", w.name, query, len(a), len(b), i, a[i:min(i+3, len(a))], b[i:min(i+3, len(b))])
		}
		return a
	}
	for _, name := range same("SHOW TABLES") {
		same("SHOW CREATE TABLE " + name)
		same("SELECT * FROM " + name + " ORDER BY id")
		same("SELECT COUNT(*) FROM " + name)
		if len(same("SHOW INDEX FROM "+name+" WHERE key_name = 'words'")) > 0 {
			for _, text := range []string{"word1 aaa", "+word2 -word3", "+word* +b*", `"ccc word4 ccc"`} {
				same("SELECT id, ROUND(MATCH (s) AGAINST ('" + text + "' IN BOOLEAN MODE), 3) FROM " + name + " WHERE MATCH (s) AGAINST ('" + text + "' IN BOOLEAN MODE) ORDER BY id")
			}
		}
		if len(same("SHOW INDEX FROM "+name+" WHERE key_name = 'near'")) > 0 {
			ctx := context.Background()
			query := "SELECT id FROM " + name + " FORCE INDEX (near) ORDER BY DISTANCE(v, " + smallVector(r) + ", 'EUCLIDEAN'), id LIMIT 7"
			var got [2][]string
			for i, d := range []*sql.DB{w.real, w.copy} {
				c, err := d.Conn(ctx)
				if err != nil {
					t.Fatal(err)
				}
				exec(t, c, "SET fundb_vector_recall = 1")
				got[i] = rows(t, c, query)
				exec(t, c, "SET fundb_vector_recall = DEFAULT")
				c.Close()
			}
			if !slices.Equal(got[0], got[1]) {
				t.Fatalf("%s: %s: %v, but in the copy %v", w.name, query, got[0], got[1])
			}
		}
		if len(same("SHOW INDEX FROM "+name+" WHERE key_name = 'places'")) > 0 {
			same("SELECT id, ST_AsText(g) FROM " + name + " FORCE INDEX (places) WHERE MBRIntersects(g, " + smallShape(r) + ") ORDER BY id")
			x, y := r.IntN(100), r.IntN(100)
			same(fmt.Sprintf("SELECT id FROM %s FORCE INDEX (places) ORDER BY ST_Distance(g, POINT(%d, %d)), id LIMIT 7", name, x, y))
		}
		k := r.IntN(300)
		same(fmt.Sprintf("SELECT * FROM %s WHERE id > %d ORDER BY id LIMIT 7", name, k))
		same(fmt.Sprintf("SELECT * FROM %s WHERE id < %d ORDER BY id DESC LIMIT 7", name, k))
		same(fmt.Sprintf("SELECT * FROM %s WHERE id = %d", name, k))
		for _, ix := range same("SELECT index_name, MIN(column_name) FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = '" + name + "' AND index_name <> 'PRIMARY' AND index_type = 'BTREE' GROUP BY 1 ORDER BY 1") {
			ix, col, _ := strings.Cut(ix, "|")
			same(fmt.Sprintf("SELECT %s, id FROM %s FORCE INDEX (%s) WHERE %[1]s IS NOT NULL ORDER BY %[1]s, id", col, name, ix))
			same(fmt.Sprintf("SELECT * FROM %s FORCE INDEX (%s) WHERE %s >= %d ORDER BY %[3]s DESC, id DESC LIMIT 5", name, ix, col, k))
		}
	}
	checkAll(t, w.of, "d")
}

func smallVector(r *rand.Rand) string {
	return fmt.Sprintf("TO_VECTOR('[%d,%d,%d,%d]')", r.IntN(9), r.IntN(9), r.IntN(9), r.IntN(9))
}

// smallShape returns a point, a line or a square.
func smallShape(r *rand.Rand) string {
	x, y, n := r.IntN(100), r.IntN(100), 1+r.IntN(20)
	switch r.IntN(4) {
	case 0:
		return fmt.Sprintf("LINESTRING(POINT(%d, %d), POINT(%d, %d))", x, y, x+n, y-n)
	case 1:
		return fmt.Sprintf("ST_MakeEnvelope(POINT(%d, %d), POINT(%d, %d))", x, y, x+n, y+n)
	}
	return fmt.Sprintf("POINT(%d, %d)", x, y)
}

// change returns a random statement. Its result does not depend on the order of rows.
func change(r *rand.Rand) string {
	table := []string{"a", "b", "c"}[r.IntN(3)]
	id := r.IntN(300)
	switch n := r.IntN(100); {
	case n < 25:
		var vals []string
		for range 1 + r.IntN(20) {
			vals = append(vals, fmt.Sprintf("(%d, %d, %d, REPEAT('%c%[4]c%[4]c word%d ', %d), %s, %s)", r.IntN(300), r.IntN(300), r.IntN(1000000), 'a'+r.IntN(26), r.IntN(20), r.IntN(10), smallVector(r), smallShape(r)))
		}
		return "REPLACE INTO " + table + " (id, n, u, s, v, g) VALUES " + strings.Join(vals, ", ")
	case n < 40:
		return fmt.Sprintf("UPDATE %s SET n = n + %d WHERE id BETWEEN %d AND %d", table, r.IntN(10), id, id+r.IntN(40))
	case n < 50:
		return fmt.Sprintf("DELETE FROM %s WHERE id BETWEEN %d AND %d", table, id, id+r.IntN(30))
	case n < 55:
		return fmt.Sprintf("DELETE FROM %s WHERE n BETWEEN %d AND %d", table, id, id+r.IntN(30))
	case n < 60:
		return fmt.Sprintf("UPDATE %s SET s = CONCAT(REPEAT('%c', %d), ' word1') WHERE id = %d", table, 'a'+r.IntN(26), 100000+r.IntN(200000), id)
	case n < 61:
		return fmt.Sprintf("UPDATE %s SET g = %s WHERE id BETWEEN %d AND %d", table, smallShape(r), id, id+r.IntN(9))
	case n < 62:
		return fmt.Sprintf("UPDATE %s SET v = %s WHERE id BETWEEN %d AND %d", table, smallVector(r), id, id+r.IntN(9))
	case n < 65:
		return fmt.Sprintf("UPDATE %s SET id = id + 300 WHERE id = %d", table, id)
	case n < 68:
		return fmt.Sprintf("UPDATE %s SET id = id - 300 WHERE id >= 300 AND id < %d", table, 300+id)
	case n < 71:
		return "TRUNCATE TABLE " + table
	case n < 74:
		return "DROP TABLE " + table
	case n < 82:
		return "CREATE TABLE " + table + " (id INT PRIMARY KEY, n INT, u INT, s MEDIUMTEXT, UNIQUE KEY (u), FULLTEXT KEY words (s), v VECTOR(4) NOT NULL, VECTOR KEY near (v), g GEOMETRY NOT NULL SRID 0, SPATIAL KEY places (g))"
	case n < 86:
		return "CREATE INDEX x" + fmt.Sprint(r.IntN(2)) + " ON " + table + " (n)"
	case n < 87:
		return "DROP INDEX " + []string{"words", "near", "places"}[r.IntN(3)] + " ON " + table
	case n < 88:
		switch r.IntN(3) {
		case 0:
			return "CREATE VECTOR INDEX near ON " + table + " (v)"
		case 1:
			return "CREATE SPATIAL INDEX places ON " + table + " (g)"
		}
		return "CREATE FULLTEXT INDEX words ON " + table + " (s)"
	case n < 89:
		return "DROP INDEX x" + fmt.Sprint(r.IntN(2)) + " ON " + table
	case n < 91:
		return fmt.Sprintf("ALTER TABLE %s ADD COLUMN e%d INT DEFAULT %d", table, r.IntN(2), r.IntN(100))
	case n < 93:
		return fmt.Sprintf("ALTER TABLE %s DROP COLUMN e%d", table, r.IntN(2))
	case n < 95:
		return "ALTER TABLE " + table + " MODIFY n " + []string{"INT", "BIGINT"}[r.IntN(2)]
	case n < 97:
		return fmt.Sprintf("RENAME TABLE %s TO moved, %s TO %[1]s, moved TO %[2]s", table, "d")
	default:
		return "INSERT IGNORE INTO " + table + " (id, n, u, v, g) SELECT id + 1, n, u + 1, v, g FROM " + []string{"a", "b", "c", "d"}[r.IntN(4)]
	}
}

// TestBranchesLikeCopies compares branches with full copies while both they and the
// instance change.
func TestBranchesLikeCopies(t *testing.T) {
	inside(t)
	for part := range 3 {
		t.Run(fmt.Sprint(part), func(t *testing.T) {
			t.Parallel()
			seed := uint64(time.Now().UnixNano())
			t.Logf("seed %d", seed)
			r := rand.New(rand.NewPCG(seed, 0))
			ops, system, addresses := operators(t)
			op := ops[0]
			exec(t, op, "CREATE DATABASE d")
			real, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/d", addresses[0]))
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { real.Close() })
			main := newTwin(t, fmt.Sprint(part), real, system)
			for _, name := range []string{"a", "b", "c", "d"} {
				main.do(t, "CREATE TABLE "+name+" (id INT PRIMARY KEY, n INT, u INT, s MEDIUMTEXT, UNIQUE KEY (u), KEY x0 (n), FULLTEXT KEY words (s), v VECTOR(4) NOT NULL, VECTOR KEY near (v), g GEOMETRY NOT NULL SRID 0, SPATIAL KEY places (g))")
			}
			for range 30 {
				main.do(t, change(r))
			}
			var branches []*twin
			var snapshots []string
			made, promoted := 0, 0
			branch := func(snapshot string, from *sql.DB) {
				made++
				name, port := fmt.Sprintf("b%d", made), freePort(t)
				exec(t, op, fmt.Sprintf("CREATE BRANCH %s FROM SNAPSHOT %s PORT %d REQUEST_UNITS 0", name, snapshot, port))
				b := newTwin(t, fmt.Sprintf("%d_%s", part, name), tenant(t, "127.0.0.1", port, "root:secret", "d"), branchDB(t, system, name))
				b.fill(t, from)
				branches = append(branches, b)
			}
			// What a snapshot had, for branches that come later.
			states := map[string]*twin{}
			begin := time.Now()
			for round := 0; time.Since(begin) < 45*time.Second; round++ {
				if n := r.IntN(10); n < 3 && len(snapshots) < 4 {
					name := fmt.Sprintf("s%d", round)
					exec(t, op, "CREATE SNAPSHOT "+name)
					snapshots = append(snapshots, name)
					states[name] = newTwin(t, fmt.Sprintf("%d_%s", part, name), nil, nil)
					states[name].fill(t, main.copy)
				} else if n < 6 && len(snapshots) > 0 && len(branches) < 5 {
					name := snapshots[r.IntN(len(snapshots))]
					branch(name, states[name].copy)
				} else if n == 6 && len(branches) > 2 {
					i := r.IntN(len(branches))
					branches[i].drop(t, op)
					branches = slices.Delete(branches, i, i+1)
				} else if n == 8 && len(branches) > 0 {
					if b := branches[r.IntN(len(branches))]; !b.promoting {
						_, name, _ := strings.Cut(b.name, "_")
						exec(t, op, "PROMOTE BRANCH "+name)
						b.promoting = true
						promoted++
					}
				} else if n == 7 && len(snapshots) > 1 {
					i := r.IntN(len(snapshots))
					_, err := op.Exec("DROP SNAPSHOT " + snapshots[i])
					if err == nil {
						snapshots = slices.Delete(snapshots, i, i+1)
					} else {
						wantCode(t, err, 1210, "DROP SNAPSHOT")
					}
				}
				for range 5 {
					main.do(t, change(r))
				}
				for _, b := range branches {
					for range r.IntN(5) {
						b.do(t, change(r))
					}
					if b.compare(t, r); b.promoting && !b.tenant {
						_, name, _ := strings.Cut(b.name, "_")
						if b.tenant = len(rows(t, op, "SELECT 1 FROM information_schema.fundb_branches WHERE branch_name = '"+name+"'")) == 0; b.tenant {
							b.compare(t, r) // as a server that has not noticed
							b.of = branchDB(t, system, name)
							b.compare(t, r)
						}
					}
				}
				main.compare(t, r)
			}
			t.Logf("%d branches, %d promoted", made, promoted)
			for _, b := range branches {
				if b.tenant {
					b.compare(t, r)
				}
				b.drop(t, op)
			}
			for _, name := range snapshots {
				exec(t, op, "DROP SNAPSHOT "+name)
			}
			if n, err := system.HistoryKeys(); err != nil || n != 0 {
				t.Errorf("%d keys of history are left, %v", n, err)
			}
			if n, err := system.Orphans(); err != nil || n != 0 {
				t.Errorf("%d keys are left of dropped tables, %v", n, err)
			}
		})
	}
}

// TestSnapshotsUnderLoad takes snapshots while many sessions move amounts between
// accounts. Each has to show a moment between two transactions.
func TestSnapshotsUnderLoad(t *testing.T) {
	inside(t)
	ops, system, addresses := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.accounts (id INT PRIMARY KEY, amount INT, KEY (amount))")
	exec(t, op, "CREATE TABLE d.moves (id INT AUTO_INCREMENT PRIMARY KEY, from_id INT, to_id INT, amount INT, KEY (from_id))")
	for i := range 200 {
		exec(t, op, "INSERT INTO d.accounts VALUES (?, 1000)", i)
	}
	stop := make(chan struct{})
	var wg sync.WaitGroup
	var moved, repeated atomic.Int64
	for i := range 16 {
		wg.Go(func() {
			r := rand.New(rand.NewPCG(uint64(i), 7))
			c, err := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/d", addresses[i%2]))
			if err != nil {
				t.Error(err)
				return
			}
			defer c.Close()
			for {
				select {
				case <-stop:
					return
				default:
				}
				a, b, n := r.IntN(200), r.IntN(200), r.IntN(20)
				if a > b {
					a, b, n = b, a, -n
				}
				err := func() error {
					tx, err := c.BeginTx(context.Background(), nil)
					if err != nil {
						return err
					}
					defer tx.Rollback()
					for _, q := range []string{
						fmt.Sprintf("UPDATE accounts SET amount = amount - %d WHERE id = %d", n, a),
						fmt.Sprintf("UPDATE accounts SET amount = amount + %d WHERE id = %d", n, b),
						fmt.Sprintf("INSERT INTO moves (from_id, to_id, amount) VALUES (%d, %d, %d)", a, b, n),
					} {
						if _, err := tx.Exec(q); err != nil {
							return err
						}
					}
					if r.IntN(10) == 0 {
						_, err := tx.Exec("DELETE FROM moves WHERE from_id = ? AND amount = 0", a)
						if err != nil {
							return err
						}
					}
					return tx.Commit()
				}()
				switch {
				case err == nil:
					moved.Add(1)
				case hasCode(err, 1213):
					repeated.Add(1)
				default:
					t.Error(err)
					return
				}
			}
		})
	}
	const correct = "SELECT SUM(amount - 1000), COUNT(*) FROM accounts UNION ALL SELECT (SELECT COUNT(*) FROM (SELECT a.id FROM accounts a LEFT JOIN (SELECT id, SUM(n) n FROM (SELECT from_id id, -amount n FROM moves UNION ALL SELECT to_id, amount FROM moves) x GROUP BY id) m ON a.id = m.id WHERE a.amount <> 1000 + COALESCE(m.n, 0)) bad), (SELECT COUNT(*) = (SELECT COALESCE(SUM(1), 0) FROM moves) FROM moves)"
	var checks sync.WaitGroup
	for i := range 6 {
		name, port := fmt.Sprintf("s%d", i), freePort(t)
		exec(t, op, "CREATE SNAPSHOT "+name)
		time.Sleep(time.Second)
		exec(t, op, fmt.Sprintf("CREATE BRANCH b%d FROM SNAPSHOT %s PORT %d REQUEST_UNITS 0", i, name, port))
		checks.Go(func() {
			b := tenant(t, "127.0.0.1", port, "root:secret", "d")
			for range 5 {
				got := rows(t, b, correct)
				if !reflect.DeepEqual(got, []string{"0|200", "0|1"}) {
					t.Errorf("branch %s: %v", name, got)
				}
				time.Sleep(300 * time.Millisecond)
			}
			// It can go on from there.
			exec(t, b, "INSERT INTO moves (from_id, to_id, amount) VALUES (1, 2, 5), (3, 4, 0)")
			exec(t, b, "UPDATE accounts SET amount = amount + IF(id = 1, -5, 5) WHERE id IN (1, 2)")
			want(t, b, []string{"0|200", "0|1"}, correct)
			checkAll(t, branchDB(t, system, fmt.Sprintf("b%d", i)), "d")
		})
	}
	checks.Wait()
	close(stop)
	wg.Wait()
	real, _ := sql.Open("mysql", fmt.Sprintf("root:secret@tcp(%s)/d", addresses[0]))
	defer real.Close()
	want(t, real, []string{"0|200", "0|1"}, correct)
	checkAll(t, system, "d")
	t.Logf("%d moves, %d had to be repeated", moved.Load(), repeated.Load())
	if moved.Load() < 100 {
		t.Error("there was no load")
	}
}

// TestSnapshotLimit gives up a snapshot with a large history while the instance
// goes on.
func TestSnapshotLimit(t *testing.T) {
	inside(t)
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE TABLE d.t (id INT PRIMARY KEY, v MEDIUMTEXT)")
	exec(t, op, "CREATE TABLE d.big (id INT PRIMARY KEY, v MEDIUMTEXT)")
	fill := func(table, letter string) {
		for i := range 40 {
			exec(t, op, "REPLACE INTO d."+table+" VALUES (?, REPEAT(?, 1000000))", i, letter)
		}
	}
	fill("t", "a")
	fill("big", "b")
	p1, p2 := freePort(t), freePort(t)
	exec(t, op, "CREATE SNAPSHOT small MAX_HISTORY 10M")
	exec(t, op, fmt.Sprintf("CREATE BRANCH one FROM SNAPSHOT small PORT %d REQUEST_UNITS 0", p1))
	exec(t, op, fmt.Sprintf("CREATE BRANCH two PORT %d MAX_HISTORY 1G REQUEST_UNITS 0", p2))
	one, two := tenant(t, "127.0.0.1", p1, "root:secret", "d"), tenant(t, "127.0.0.1", p2, "root:secret", "d")
	want(t, one, []string{"40|a"}, "SELECT COUNT(*), MAX(LEFT(v, 1)) FROM t")
	exec(t, op, "DROP TABLE d.big") // which only the snapshots need now
	fill("t", "c")
	end := time.Now().Add(30 * time.Second)
	for {
		if got := rows(t, op, "SELECT state FROM information_schema.fundb_snapshots WHERE snapshot_name = 'small'"); got[0] == "LOST" {
			break
		} else if time.Now().After(end) {
			t.Fatalf("the snapshot is still there: %v", rows(t, op, "SHOW SNAPSHOTS"))
		}
		time.Sleep(500 * time.Millisecond)
	}
	fails(t, one, 1105, "INSERT INTO t VALUES (1000, 'x')")
	fails(t, op, 1210, "RESET BRANCH one")
	want(t, two, []string{"40|a"}, "SELECT COUNT(*), MAX(LEFT(v, 1)) FROM t")
	want(t, two, []string{"40|b"}, "SELECT COUNT(*), MAX(LEFT(v, 1)) FROM big")
	want(t, op, []string{"40|c"}, "SELECT COUNT(*), MAX(LEFT(v, 1)) FROM d.t")
	exec(t, op, "RESET BRANCH one TO NOW")
	time.Sleep(1500 * time.Millisecond)
	one = tenant(t, "127.0.0.1", p1, "root:secret", "d")
	want(t, one, []string{"40|c"}, "SELECT COUNT(*), MAX(LEFT(v, 1)) FROM t")
	exec(t, op, "DROP BRANCH one")
	exec(t, op, "DROP BRANCH two")
	exec(t, op, "DROP SNAPSHOT small")
	if n, err := system.HistoryKeys(); err != nil || n != 0 {
		t.Errorf("%d keys of history are left, %v", n, err)
	}
	if n, err := system.Orphans(); err != nil || n != 0 {
		t.Errorf("%d keys are left of dropped tables, %v", n, err)
	}
}

// TestTenantBranch branches a tenant, and lets time pass for a branch.
func TestTenantBranch(t *testing.T) {
	inside(t)
	ops, system, _ := operators(t)
	op := ops[0]
	p1, p2 := freePort(t), freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d COMPATIBILITY 'mariadb'", p1))
	shop := tenant(t, "127.0.0.1", p1, "ann:one", "")
	exec(t, shop, "CREATE DATABASE d")
	exec(t, shop, "CREATE TABLE d.t (id INT PRIMARY KEY)")
	exec(t, shop, "INSERT INTO d.t VALUES (1)")
	exec(t, op, "CREATE SNAPSHOT s OF TENANT shop")
	exec(t, shop, "INSERT INTO d.t VALUES (2)")
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s OF TENANT shop PORT %d EXPIRE 1 HOUR", p2))
	dev := tenant(t, "127.0.0.1", p2, "ann:one", "d")
	want(t, dev, []string{"1"}, "SELECT * FROM t")
	want(t, op, []string{"shop|mariadb", "dev|mariadb"}, "SELECT tenant_name, compatibility FROM information_schema.fundb_tenants")
	want(t, op, []string{"s|shop|1"}, "SELECT snapshot_name, tenant_name, branches FROM information_schema.fundb_snapshots")
	fails(t, op, 1210, "CREATE SNAPSHOT x OF TENANT dev")
	fails(t, op, 1210, "DROP TENANT shop")
	if err := system.ChangeTenant("dev", func(x *store.Tenant) error {
		past := time.Now().Add(-time.Second)
		x.Branch.Expires = &past
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	exec(t, op, "ALTER SNAPSHOT s OF TENANT shop EXPIRE 1 MINUTE")
	if err := system.CareForBranches(); err != nil {
		t.Fatal(err)
	}
	want(t, op, []string{}, "SHOW BRANCHES")
	exec(t, op, "DROP TENANT shop")
}
