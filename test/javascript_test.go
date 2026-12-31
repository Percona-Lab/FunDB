package test

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"fmt"
	"net"
	"os"
	command "os/exec"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/go-mysql-org/go-mysql/client"
)

// TestScriptAccounts checks who may create and run scripts, and that what the scripts of one
// account leave behind is not there for those of another.
func TestScriptAccounts(t *testing.T) {
	c := open(t, true)
	exec1 := func(q string) { t.Helper(); exec(t, c, q) }
	schema := t.Name()
	exec1("CREATE USER js_a IDENTIFIED BY 'a'")
	exec1("GRANT CREATE ROUTINE, EXECUTE, ALTER ROUTINE ON " + schema + ".* TO js_a")
	exec1("CREATE USER js_b IDENTIFIED BY 'b'")
	a := as(t, "js_a", "a", schema)
	for _, kind := range []string{"FUNCTION f() RETURNS INT", "PROCEDURE f()"} {
		for _, language := range []string{"JS", "JAVASCRIPT"} {
			fails(t, a, 1227, "CREATE "+kind+" LANGUAGE "+language+" AS $$ return $$")
		}
	}
	exec1("GRANT CREATE_JS_ROUTINE ON *.* TO js_a")
	want(t, c, []string{"js_a|CREATE_JS_ROUTINE"}, "SELECT user, priv FROM mysql.global_grants WHERE user='js_a'")
	a = as(t, "js_a", "a", schema)
	exec(t, a, "CREATE FUNCTION mine() RETURNS INT SQL SECURITY DEFINER LANGUAGE JS AS $$ globalThis.n = (globalThis.n || 0) + 1; return n $$")
	exec(t, a, "CREATE FUNCTION yours() RETURNS INT SQL SECURITY INVOKER LANGUAGE JS AS $$ globalThis.n = (globalThis.n || 0) + 1; return n $$")
	exec(t, a, "CREATE PROCEDURE who(OUT x TEXT) SQL SECURITY DEFINER LANGUAGE JAVASCRIPT AS $$ x = session.runSql('SELECT CURRENT_USER()').fetchOne()[0] $$")
	b := as(t, "js_b", "b", "")
	fails(t, b, 1370, "SELECT "+schema+".mine()")
	exec1("GRANT EXECUTE ON FUNCTION mine TO js_b")
	exec1("GRANT EXECUTE ON FUNCTION yours TO js_b")
	exec1("GRANT EXECUTE ON PROCEDURE who TO js_b")
	b = as(t, "js_b", "b", "")
	want(t, b, []string{"1"}, "SELECT "+schema+".mine()")
	want(t, b, []string{"1"}, "SELECT "+schema+".yours()")
	want(t, b, []string{"2|2"}, "SELECT "+schema+".mine(), "+schema+".yours()")
	want(t, a, []string{"1|2"}, "SELECT mine(), yours()") // both as js_a
	exec(t, b, "CALL "+schema+".who(@x)")
	want(t, b, []string{"js_a@%"}, "SELECT @x")
	fails(t, b, 1370, "DROP FUNCTION "+schema+".mine")
	// The rights to a table are those of the definer.
	exec1("CREATE TABLE secret (id INT PRIMARY KEY)")
	exec1("INSERT INTO secret VALUES (7)")
	exec1("CREATE PROCEDURE peek(OUT x INT) LANGUAGE JAVASCRIPT AS $$ x = session.runSql('SELECT id FROM secret').fetchOne()[0] $$")
	exec1("CREATE PROCEDURE peek2(OUT x INT) SQL SECURITY INVOKER LANGUAGE JAVASCRIPT AS $$ x = session.runSql('SELECT id FROM secret').fetchOne()[0] $$")
	exec(t, a, "CALL peek(@x)")
	want(t, a, []string{"7"}, "SELECT @x")
	fails(t, a, 1142, "CALL peek2(@x)")

	// Libraries need EXECUTE.
	exec1("CREATE DATABASE js_libs")
	t.Cleanup(func() { c.Exec("DROP DATABASE js_libs") })
	exec1("CREATE LIBRARY js_libs.l LANGUAGE JAVASCRIPT AS $$ export const one = 1 $$")
	if _, err := a.Exec("CREATE FUNCTION uses() RETURNS INT LANGUAGE JAVASCRIPT USING (js_libs.l) AS $$ return l.one $$"); err == nil {
		t.Error("a library may be used without EXECUTE")
	}
	exec1("GRANT EXECUTE ON LIBRARY js_libs.l TO js_a")
	a = as(t, "js_a", "a", schema)
	exec(t, a, "CREATE FUNCTION uses() RETURNS INT LANGUAGE JAVASCRIPT USING (js_libs.l) AS $$ return l.one $$")
	want(t, a, []string{"1"}, "SELECT uses()")
	want(t, a, []string{"js_libs|l"}, "SELECT library_schema, library_name FROM information_schema.libraries")
	fails(t, a, 1370, "DROP LIBRARY js_libs.l")
	exec1("DROP USER js_a")
	exec1("DROP USER js_b")
}

// TestScriptStopped stops scripts by KILL and by time, in a loop, in native code and in SQL
// that they run, and checks that nothing of the statement stays.
func TestScriptStopped(t *testing.T) {
	c := open(t, true)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY)")
	exec(t, c, "CREATE FUNCTION spin(n INT) RETURNS INT LANGUAGE JS AS $$ if (n < 0) return n; try { for (;;); } catch (e) { return 1 } finally { return 2 } $$")
	exec(t, c, "CREATE FUNCTION native() RETURNS INT LANGUAGE JS AS $$ const a = {length: 2 ** 53}; try { Array.prototype.reverse.call(a) } catch (e) {} return 1 $$")
	exec(t, c, "CREATE PROCEDURE waits() LANGUAGE JAVASCRIPT AS $$ session.startTransaction(); session.runSql('INSERT INTO t VALUES (1)'); try { session.runSql('SELECT SLEEP(100)') } catch (e) { } session.runSql('INSERT INTO t VALUES (2)'); session.commit() $$")
	exec(t, c, "CREATE PROCEDURE spins() LANGUAGE JAVASCRIPT AS $$ for (;;) try { for (;;) session.runSql('SELECT 1') } catch (e) { } $$")
	for _, q := range []string{"SELECT spin(1)", "SELECT native()", "INSERT INTO t SELECT spin(id) FROM (SELECT 1 id) x", "CALL waits()", "CALL spins()"} {
		s := session(t, c)
		var id int
		if err := s.QueryRowContext(t.Context(), "SELECT CONNECTION_ID()").Scan(&id); err != nil {
			t.Fatal(err)
		}
		if !strings.Contains(q, "spin(") { // to see that the context goes on
			exec(t, s, "SELECT 1")
		}
		done := make(chan error, 1)
		begin := time.Now()
		go func() { _, err := s.ExecContext(context.Background(), q); done <- err }()
		time.Sleep(300 * time.Millisecond)
		exec(t, c, fmt.Sprintf("KILL QUERY %d", id))
		select {
		case err := <-done:
			if !hasCode(err, 1317) {
				t.Errorf("%s: %v", q, err)
			}
		case <-time.After(20 * time.Second):
			t.Fatalf("%s: not killed", q)
		}
		t.Log(q, time.Since(begin)-300*time.Millisecond)
		exec(t, s, "ROLLBACK")
		want(t, s, []string{"-1"}, "SELECT spin(-1)")
		want(t, c, []string{}, "SELECT * FROM t")
	}
	fails(t, c, 3024, "SELECT /*+ MAX_EXECUTION_TIME(200) */ spin(1)")
	fails(t, c, 3024, "SELECT /*+ MAX_EXECUTION_TIME(200) */ native()")
	exec(t, c, "CREATE PROCEDURE turns() BEGIN DECLARE i INT DEFAULT 0; WHILE i >= 0 DO SET i = 1; END WHILE; END")
	limited := session(t, c)
	exec(t, limited, "SET max_statement_time = 0.2")
	for _, q := range []string{"CALL spins()", "CALL turns()", "CALL waits()"} {
		fails(t, limited, 3024, q)
	}
	want(t, c, []string{}, "SELECT * FROM t")
	// A client that has gone.
	x, err := sql.Open("mysql", strings.Replace(fmt.Sprintf("root:secret@tcp(%s)/%s", addr, t.Name()), "/", "/", 1))
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 300*time.Millisecond)
	defer cancel()
	x.ExecContext(ctx, "SELECT spin(1)")
	x.Close()
	for until := time.Now().Add(20 * time.Second); ; time.Sleep(100 * time.Millisecond) {
		if n := one(t, c, "SELECT COUNT(*) FROM information_schema.processlist WHERE info LIKE 'SELECT spin(1)%'"); n == "0" {
			break
		} else if time.Now().After(until) {
			t.Fatal("still running")
		}
	}
}

// TestScriptMemory checks the limit of a context and that contexts count for the memory that a
// server may use.
func TestScriptMemory(t *testing.T) {
	const limit = 400 // MB
	p := startFunDB(t, "-memory", fmt.Sprint(limit<<20))
	exec(t, p, "CREATE DATABASE m")
	exec(t, p, "CREATE FUNCTION m.eat(mb INT) RETURNS INT LANGUAGE JS AS $$ const l = []; for (let i = 0; i < mb; i++) l.push(new Uint8Array(1 << 20).fill(1)); return l.length $$")
	exec(t, p, "CREATE FUNCTION m.keep(mb INT) RETURNS INT LANGUAGE JS AS $$ globalThis.l = globalThis.l || []; for (let i = 0; i < mb; i++) l.push(new Uint8Array(1 << 20).fill(1)); return l.length $$")
	s := session(t, p.DB)
	want(t, s, []string{"4"}, "SELECT m.eat(4)")
	fails(t, s, 6000, "SELECT m.eat(20)")
	want(t, s, []string{"Memory limit exceeded."}, "SELECT js_get_last_error()")
	want(t, s, []string{"4"}, "SELECT m.eat(4)")
	fails(t, s, 1229, "SET js_lang.max_mem_size = 100000000")
	exec(t, p, "SET GLOBAL js_lang.max_mem_size = 104857600")
	for one(t, p.DB, "SELECT @@js_lang.max_mem_size") != "104857600" {
		time.Sleep(50 * time.Millisecond)
	}
	s = session(t, p.DB)
	want(t, s, []string{"60"}, "SELECT m.eat(60)")
	// Many sessions that keep more than the server has: some get an error, the server goes on.
	var wg sync.WaitGroup
	var mu sync.Mutex
	good, bad := 0, map[string]int{}
	for range 16 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			s, err := p.Conn(context.Background())
			if err != nil {
				t.Error(err)
				return
			}
			defer s.Close()
			for range 6 {
				_, err := s.ExecContext(context.Background(), "SELECT m.keep(10)")
				mu.Lock()
				if err == nil {
					good++
				} else {
					bad[err.Error()]++
				}
				mu.Unlock()
			}
			time.Sleep(time.Second)
		}()
	}
	wg.Wait()
	mb := p.peak(t)
	t.Logf("%d of 96 calls succeeded, at most %d MB for %d MB, errors %v", good, mb, limit, bad)
	if len(bad) == 0 || good == 0 || mb > limit*5/4 {
		t.Error("the memory of scripts is not limited")
	}
	want(t, s, []string{"4"}, "SELECT m.eat(4)")
}

// TestScriptWorkers compares functions that several workers evaluate with the same in SQL.
func TestScriptWorkers(t *testing.T) {
	bothProtocols(t, func(t *testing.T, c *sql.DB) {
		exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a INT, s VARCHAR(40))")
		exec(t, c, "SET cte_max_recursion_depth=100000")
		for from := 1; from <= 30000; from += 10000 { // with long transactions one would be too large
			exec(t, c, fmt.Sprintf("INSERT INTO t WITH RECURSIVE n AS (SELECT %d i UNION ALL SELECT i+1 FROM n WHERE i<%d) SELECT i, IF(i%%7=0, NULL, i*37%%1000), CONCAT('s', i*31%%5000) FROM n", from, from+9999))
		}
		exec(t, c, "CREATE FUNCTION f(a INT) RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ return a === null ? null : a * 3 + 1 $$")
		exec(t, c, "CREATE FUNCTION g(s VARCHAR(40)) RETURNS VARCHAR(40) DETERMINISTIC LANGUAGE JS AS $$ return s.toUpperCase().split('').reverse().join('') $$")
		exec(t, c, "CREATE FUNCTION e(a INT) RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ if (a == 999) throw new Error('no'); return a $$")
		exec(t, c, "CREATE FUNCTION seq() RETURNS INT LANGUAGE JS AS $$ return globalThis.i = (globalThis.i || 0) + 1 $$")
		for _, x := range [][2]string{
			{"SELECT SUM(f(a)), COUNT(f(a)) FROM t", "SELECT SUM(a*3+1), COUNT(a) FROM t"},
			{"SELECT f(a) k, COUNT(*) FROM t GROUP BY k ORDER BY k", "SELECT a*3+1 k, COUNT(*) FROM t GROUP BY k ORDER BY k"},
			{"SELECT id, g(s) FROM t WHERE f(a) > 2900 ORDER BY id", "SELECT id, REVERSE(UPPER(s)) FROM t WHERE a*3+1 > 2900 ORDER BY id"},
			{"SELECT COUNT(DISTINCT g(s)) FROM t", "SELECT COUNT(DISTINCT s) FROM t"},
			{"SELECT x.id, y.id FROM t x JOIN t y ON f(x.a)=f(y.a) AND y.id<50 WHERE x.id<500 ORDER BY 1,2", "SELECT x.id, y.id FROM t x JOIN t y ON x.a=y.a AND y.id<50 WHERE x.id<500 ORDER BY 1,2"},
		} {
			want(t, c, rows(t, c, x[1]), x[0])
		}
		fails(t, c, 6000, "SELECT SUM(e(a)) FROM t")
		for q, parallel := range map[string]bool{"SELECT SUM(f(a)) FROM t": true, "SELECT SUM(seq()+a) FROM t": false, "SELECT f(a) FROM t WHERE id=5": false} {
			if plan := rows(t, c, "EXPLAIN FORMAT=TRADITIONAL "+q)[0]; runtime.GOMAXPROCS(0) > 1 && strings.Contains(plan, "parallel workers") != parallel {
				t.Error(q, plan)
			}
		}
		s := session(t, c)
		want(t, s, []string{"30000|30000"}, "SELECT COUNT(DISTINCT n), MAX(n) FROM (SELECT seq() n FROM t) x")
		var wg sync.WaitGroup
		for range 8 {
			wg.Go(func() {
				for range 5 {
					want(t, c, []string{"30000"}, "SELECT COUNT(g(s)) FROM t")
				}
			})
		}
		wg.Wait()
	})
}

// TestScriptSessions checks what ends with a session, what another server sees and what a
// changed routine or library does to sessions that have used it.
func TestScriptSessions(t *testing.T) {
	c := both(t)
	a, b := session(t, c[0]), session(t, c[1])
	exec(t, a, "CREATE FUNCTION n() RETURNS INT LANGUAGE JS AS $$ globalThis.i = (globalThis.i || 0) + 1; console.log(i); return i $$")
	want(t, a, []string{"1", "2"}, "SELECT n() UNION ALL SELECT n()")
	want(t, b, []string{"1"}, "SELECT n()")
	exec(t, a, "CREATE LIBRARY l LANGUAGE JAVASCRIPT AS $$ export let c = 0; export function next() { return ++c } $$")
	exec(t, a, "CREATE FUNCTION u() RETURNS INT LANGUAGE JAVASCRIPT USING (l) AS $$ return l.next() $$")
	exec(t, a, "CREATE FUNCTION u2() RETURNS INT LANGUAGE JAVASCRIPT USING (l AS k) AS $$ return k.next() $$")
	want(t, b, []string{"1|2"}, "SELECT u(), u2()") // the library is loaded once
	exec(t, a, "DROP LIBRARY l")
	fails(t, b, 6113, "SELECT u()")
	exec(t, a, "CREATE LIBRARY l LANGUAGE JAVASCRIPT AS $$ export function next() { return 77 } $$")
	want(t, b, []string{"77|77"}, "SELECT u(), u2()")
	exec(t, a, "DROP FUNCTION u")
	exec(t, a, "CREATE FUNCTION u() RETURNS VARCHAR(9) LANGUAGE JS AS $$ return 'new' $$")
	want(t, b, []string{"new"}, "SELECT u()")

	// COM_RESET_CONNECTION forgets all.
	p, err := client.Connect(addr, "root", "secret", t.Name())
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	is := func(q, want string) {
		t.Helper()
		r, err := p.Execute(q)
		if err != nil {
			t.Fatal(err)
		}
		if got, _ := r.GetString(0, 0); got != want {
			t.Errorf("%s: got %q, want %q", q, got, want)
		}
	}
	is("SELECT n()", "1")
	is("SELECT js_get_console_log()", "1\n")
	is("SELECT n()", "2")
	p.ResetSequence()
	if err := p.WritePacket([]byte{0, 0, 0, 0, 31}); err != nil {
		t.Fatal(err)
	}
	if _, err := p.ReadOKPacket(); err != nil {
		t.Fatal(err)
	}
	is("SELECT js_get_console_log() IS NULL", "1")
	is("SELECT n()", "1")

	// Contexts end with their sessions.
	count := func() (n int) {
		fmt.Sscan(strings.Split(rows(t, c[0], "SHOW GLOBAL STATUS LIKE 'Js_lang_contexts'")[0], "|")[1], &n)
		return n
	}
	before := count()
	var list []*sql.Conn
	for range 20 {
		s, err := c[0].Conn(t.Context())
		if err != nil {
			t.Fatal(err)
		}
		exec(t, s, "SELECT n()")
		list = append(list, s)
	}
	if n := count(); n < before+20 {
		t.Errorf("%d contexts, had %d", n, before)
	}
	for _, s := range list {
		s.Raw(func(any) error { return driver.ErrBadConn })
		s.Close()
	}
	for until := time.Now().Add(10 * time.Second); count() > before; time.Sleep(50 * time.Millisecond) {
		if time.Now().After(until) {
			t.Fatalf("%d contexts, had %d", count(), before)
		}
	}
}

// TestScriptTransactions has scripts in transactions: conflicts, locks and errors within.
func TestScriptTransactions(t *testing.T) {
	c := both(t)
	exec(t, c[0], "CREATE TABLE acc (id INT PRIMARY KEY, v INT)")
	exec(t, c[0], "INSERT INTO acc VALUES (1,1000),(2,1000),(3,1000)")
	exec(t, c[0], `CREATE PROCEDURE move(a INT, b INT, n INT) LANGUAGE JAVASCRIPT AS $$
		for (;;) {
			session.startTransaction();
			try {
				const v = session.runSql('SELECT v FROM acc WHERE id=? FOR UPDATE', [a]).fetchOne()[0];
				if (v < n) { session.rollback(); return }
				session.runSql('UPDATE acc SET v=v-? WHERE id=?', [n, a]);
				session.runSql('UPDATE acc SET v=v+? WHERE id=?', [n, b]);
				session.commit();
				return;
			} catch (e) {
				if (e.errno !== 1213 && e.errno !== 1205) throw e;
				session.rollback();
			}
		} $$`)
	var wg sync.WaitGroup
	for w := range 8 {
		wg.Go(func() {
			for i := range 25 {
				if _, err := c[w%2].Exec("CALL move(?, ?, ?)", (w+i)%3+1, (w+i+1+i%2)%3+1, i); err != nil {
					t.Error(err)
				}
			}
		})
	}
	wg.Wait()
	want(t, c[0], []string{"3000|1"}, "SELECT SUM(v), MIN(v)>=0 FROM acc")

	// In a trigger and in a function there is no commit, and a failing statement leaves nothing.
	exec(t, c[0], "CREATE PROCEDURE commits() LANGUAGE JAVASCRIPT AS $$ session.commit() $$")
	exec(t, c[0], "CREATE TRIGGER tr BEFORE INSERT ON acc FOR EACH ROW CALL commits()")
	fails(t, c[0], 1422, "INSERT INTO acc VALUES (4,1)")
	exec(t, c[0], "DROP TRIGGER tr")
	exec(t, c[0], "CREATE PROCEDURE adds(n INT) LANGUAGE JAVASCRIPT AS $$ session.runSql('INSERT INTO acc VALUES (?, 0)', [n]); if (n > 101) throw new Error('late') $$")
	exec(t, c[0], "CREATE TABLE src (id INT PRIMARY KEY)")
	exec(t, c[0], "CREATE TRIGGER tr AFTER INSERT ON src FOR EACH ROW CALL adds(NEW.id)")
	fails(t, c[0], 6113, "INSERT INTO src VALUES (100),(101),(102)")
	want(t, c[0], []string{"0|3"}, "SELECT (SELECT COUNT(*) FROM src), (SELECT COUNT(*) FROM acc)")
	exec(t, c[0], "INSERT INTO src VALUES (100),(101)")
	want(t, c[0], []string{"2|5"}, "SELECT (SELECT COUNT(*) FROM src), (SELECT COUNT(*) FROM acc)")
	exec(t, c[0], "CREATE FUNCTION own() RETURNS INT BEGIN CALL adds2(); RETURN 1; END")
	exec(t, c[0], "CREATE PROCEDURE adds2() LANGUAGE JAVASCRIPT AS $$ session.runSql('DELETE FROM acc') $$")
	fails(t, c[0], 1442, "SELECT own() FROM acc")
	fails(t, c[0], 1442, "UPDATE acc SET v=own()")

	// Results of more than one kind, and prepared statements.
	exec(t, c[0], "CREATE PROCEDURE lists(n INT) LANGUAGE JAVASCRIPT AS $$ for (let i = 1; i <= n; i++) session.runSql('SELECT id, v*0+? AS x FROM acc WHERE id<=? ORDER BY id', [i, i], {passResultToClient: true}) $$")
	r, err := c[0].Query("CALL lists(3)")
	if err != nil {
		t.Fatal(err)
	}
	var got []string
	for more := true; more; more = r.NextResultSet() {
		for r.Next() {
			var id, x int
			if err := r.Scan(&id, &x); err != nil {
				t.Fatal(err)
			}
			got = append(got, fmt.Sprint(id, x))
		}
		got = append(got, "end")
	}
	if err := r.Err(); err != nil {
		t.Fatal(err)
	}
	if s := strings.Join(got, ","); s != "1 1,end,1 2,2 2,end,1 3,2 3,3 3,end" && s != "1 1,end,1 2,2 2,end,1 3,2 3,3 3,end,end" {
		t.Error(s)
	}
	p, err := c[0].Prepare("CALL lists(?)")
	if err != nil {
		t.Fatal(err)
	}
	defer p.Close()
	for range 3 {
		r, err := p.Query(2)
		if err != nil {
			t.Fatal(err)
		}
		n := 0
		for more := true; more; more = r.NextResultSet() {
			for r.Next() {
				var id, x int
				if err := r.Scan(&id, &x); err != nil {
					t.Fatal(err)
				}
				n += x
			}
		}
		r.Close()
		if n != 5 {
			t.Error(n)
		}
	}
}

// TestScriptBranch has scripts in tenants, snapshots and branches.
func TestScriptBranch(t *testing.T) {
	ops, system, _ := operators(t)
	op := ops[0]
	exec(t, op, "CREATE DATABASE d")
	exec(t, op, "CREATE LIBRARY d.l LANGUAGE JAVASCRIPT AS $$ export const n = 1 $$")
	exec(t, op, "CREATE FUNCTION d.f() RETURNS INT LANGUAGE JAVASCRIPT USING (d.l) AS $$ return l.n $$")
	exec(t, op, "CREATE SNAPSHOT s")
	exec(t, op, "DROP LIBRARY d.l")
	exec(t, op, "CREATE LIBRARY d.l LANGUAGE JAVASCRIPT AS $$ export const n = 2 $$")
	port := freePort(t)
	exec(t, op, fmt.Sprintf("CREATE BRANCH b FROM SNAPSHOT s ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", port))
	b := tenant(t, "127.0.0.1", port, "ann:one", "d")
	want(t, b, []string{"1"}, "SELECT f()")
	want(t, op, []string{"2"}, "SELECT d.f()")
	exec(t, b, "CREATE FUNCTION g() RETURNS INT LANGUAGE JS AS $$ return 5 $$")
	want(t, b, []string{"5"}, "SELECT g()")
	fails(t, op, 1305, "SELECT d.g()")
	exec(t, op, "DROP BRANCH b")
	exec(t, op, "DROP SNAPSHOT s")
	check(t, system, "d")
}

// TestScriptBinlog has a FunDB server replicate scripts from one, once as comments and once as
// plain statements.
func TestScriptBinlog(t *testing.T) {
	from, to := newCluster(t, 1), newCluster(t, 1)
	a, b := from.conns[0], to.conns[0]
	exec(t, a, "SET GLOBAL fundb_binlog = COPY")
	for one(t, a, "SELECT @@fundb_binlog") != "ON" {
		time.Sleep(50 * time.Millisecond)
	}
	exec(t, a, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, a, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	exec(t, a, "CREATE DATABASE d")
	host, port, _ := net.SplitHostPort(from.addrs[0])
	exec(t, b, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	exec(t, b, "START REPLICA")
	s := session(t, a)
	exec(t, s, "USE d")
	exec(t, s, "SET collation_connection=utf8mb4_0900_ai_ci")
	makeScripts(t, s)
	exec(t, s, "SET GLOBAL fundb_binlog_javascript = ON")
	for one(t, a, "SELECT @@fundb_binlog_javascript") != "1" {
		time.Sleep(50 * time.Millisecond)
	}
	exec(t, s, "CREATE FUNCTION plain() RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ /* x */ return 8 $$")
	caughtUp(t, a, b, "d")
	sameTables(t, b, a, "d")
	sameDefinitions(t, b, a, "d")
	const l = "SELECT library_schema, library_name, library_definition, language, sql_mode, library_comment FROM information_schema.libraries"
	want(t, b, rows(t, a, l), l)
	want(t, b, []string{"8"}, "SELECT d.plain()")
	want(t, b, rows(t, s, "SELECT quotes('x'), uses(3)"), "SELECT d.quotes('x'), d.uses(3)")
}

// TestScriptsToMySQL checks that MySQL servers without JavaScript go on when they get scripts.
func TestScriptsToMySQL(t *testing.T) {
	for _, my := range replicaServers(t) {
		c := newCluster(t, 1)
		fun := c.conns[0]
		exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
		exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
		exec(t, fun, "SET GLOBAL fundb_binlog = COPY")
		for one(t, fun, "SELECT @@fundb_binlog") != "ON" {
			time.Sleep(50 * time.Millisecond)
		}
		exec(t, fun, "CREATE DATABASE d")
		follow(t, my, c.addrs[0], "SOURCE_AUTO_POSITION=1")
		s := session(t, fun)
		exec(t, s, "USE d")
		makeScripts(t, s)
		exec(t, s, "DROP TRIGGER tr") // calls a function that is not there
		exec(t, s, "UPDATE t SET n = n + 1")
		exec(t, s, "GRANT EXECUTE ON FUNCTION uses TO repl")
		exec(t, s, "DROP FUNCTION uses")
		exec(t, s, "DROP PROCEDURE fill")
		exec(t, s, "INSERT INTO t VALUES (100, quotes('z'), 1)")
		upToDate(t, fun, my)
		sameTables(t, fun, my, "d")
		want(t, my, []string{}, "SELECT routine_name FROM information_schema.routines WHERE routine_schema='d'")
		exec(t, my, "STOP REPLICA")
		exec(t, my, "RESET REPLICA ALL")
	}
}

// makeScripts creates routines with what is not easy to log or dump, and rows that they make.
func makeScripts(t *testing.T, s querier) {
	t.Helper()
	exec(t, s, "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(40), n INT)")
	exec(t, s, "CREATE LIBRARY l COMMENT 'it''s' LANGUAGE JAVASCRIPT AS $$ /* a */ export const twice = n => 2 * n $$")
	exec(t, s, "CREATE FUNCTION quotes(v VARCHAR(40)) RETURNS VARCHAR(80) DETERMINISTIC COMMENT 'a \\\\ '' */ b' LANGUAGE JS AS $x$ /* '1' */ return v + \"$$\" + '\\'\\\\\\n*/' + `ä€😀*\\\\/` // end\n $x$")
	exec(t, s, "CREATE FUNCTION uses(n INT) RETURNS INT NO SQL DETERMINISTIC LANGUAGE JAVASCRIPT USING (l AS lib) AS $$ return lib.twice(n) $$")
	exec(t, s, "CREATE PROCEDURE fill() LANGUAGE JAVASCRIPT AS $$ for (let i = 1; i < 5; i++) session.runSql('INSERT INTO t VALUES (?, quotes(?), uses(?))', [i, 'r' + i, i]) $$")
	exec(t, s, "CREATE TRIGGER tr BEFORE UPDATE ON t FOR EACH ROW SET NEW.n = uses(NEW.n)")
	exec(t, s, "CALL fill()")
	exec(t, s, "UPDATE t SET n = n + 1 WHERE id < 3")
	exec(t, s, "ALTER FUNCTION uses COMMENT 'changed'")
	exec(t, s, "CREATE FUNCTION gone() RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ return 1 $$")
	exec(t, s, "DROP FUNCTION gone")
	exec(t, s, "ALTER LIBRARY l COMMENT 'other'")
	exec(t, s, "CREATE LIBRARY gone LANGUAGE JAVASCRIPT AS $$ $$")
	exec(t, s, "DROP LIBRARY gone")
	want(t, s, []string{"1|6", "2|10", "3|6", "4|8"}, "SELECT id, n FROM t")
}

// TestScriptDump dumps routines with mysqldump and loads them again.
func TestScriptDump(t *testing.T) {
	tool, err := exec2("mysqldump")
	if err != nil {
		t.Skip(err)
	}
	client, err := exec2("mysql")
	if err != nil {
		t.Skip(err)
	}
	c := open(t, true)
	makeScripts(t, c)
	host, port, _ := net.SplitHostPort(addr)
	login := []string{"-h" + host, "-P" + port, "-uroot", "-psecret", "--default-character-set=utf8mb4"}
	out, err := command.Command(tool, append(login, "--routines", "--triggers", "--set-gtid-purged=OFF", t.Name())...).Output()
	if err != nil {
		t.Fatal(err)
	}
	exec(t, c, "CREATE DATABASE js_dump")
	t.Cleanup(func() { c.Exec("DROP DATABASE js_dump") })
	if !strings.Contains(string(out), "CREATE LIBRARY") {
		t.Log("mysqldump has no libraries")
		exec(t, c, "CREATE LIBRARY js_dump.l COMMENT 'other' LANGUAGE JAVASCRIPT AS $$ /* a */ export const twice = n => 2 * n $$")
	}
	file := t.TempDir() + "/dump.sql"
	if err := os.WriteFile(file, out, 0o600); err != nil {
		t.Fatal(err)
	}
	in, err := os.Open(file)
	if err != nil {
		t.Fatal(err)
	}
	defer in.Close()
	load := command.Command(client, append(login, "js_dump")...)
	load.Stdin = in
	if text, err := load.CombinedOutput(); err != nil {
		t.Fatalf("%v: %s\n%s", err, text, out)
	}
	sameTables(t, c, c, "js_dump")
	want(t, c, rows(t, c, "SELECT * FROM t"), "SELECT * FROM js_dump.t")
	want(t, c, rows(t, c, "SELECT quotes('x'), uses(3)"), "SELECT js_dump.quotes('x'), js_dump.uses(3)")
	for _, f := range []string{"FUNCTION quotes", "FUNCTION uses", "PROCEDURE fill"} {
		kind, name, _ := strings.Cut(f, " ")
		g, w := one(t, c, "SHOW CREATE "+kind+" js_dump."+name), one(t, c, "SHOW CREATE "+f)
		if g = strings.ReplaceAll(g, "js_dump", t.Name()); g != w {
			t.Errorf("%s\n%s", g, w)
		}
	}
}

// TestScriptsFromPercona replicates scripts from Percona Server.
func TestScriptsFromPercona(t *testing.T) {
	dsn := os.Getenv("PERCONA_DSN")
	if dsn == "" {
		t.Skip("set PERCONA_DSN to a Percona Server with the component js_lang")
	}
	t.Setenv("MYSQL_DSN", dsn)
	schema := scratch("fundb_repl_js")
	my := mysqlForTest(t, schema)
	c := newCluster(t, 1)
	fun := c.conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	replicateFrom(t, my, fun, schema, false)
	exec(t, my, "CREATE TABLE t (id INT PRIMARY KEY, n INT)")
	my.SetMaxOpenConns(1)
	exec(t, my, "SET collation_connection=utf8mb4_0900_ai_ci")
	exec(t, my, "CREATE FUNCTION f(n INT) RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ return n * 2 /* '; */ $$")
	exec(t, my, "CREATE PROCEDURE p(OUT x INT) COMMENT 'c' LANGUAGE JS AS $a$ x = 5 // $$\n $a$")
	exec(t, my, "INSERT INTO t VALUES (1, f(1)), (2, f(2))")
	exec(t, my, "CREATE FUNCTION g() RETURNS INT DETERMINISTIC LANGUAGE JS AS $$ return 1 $$")
	exec(t, my, "DROP FUNCTION g")
	exec(t, my, "ALTER FUNCTION f COMMENT 'changed'")
	caughtUp(t, my, fun, schema)
	sameTables(t, fun, my, schema)
	sameDefinitions(t, fun, my, schema)
	want(t, fun, []string{"14"}, "SELECT "+schema+".f(7)")
}

func exec2(name string) (string, error) { return command.LookPath(name) }
