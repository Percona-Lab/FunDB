package test

import (
	"database/sql"
	"fmt"
	"maps"
	"net"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// eventually waits for a result.
func eventually(t *testing.T, c querier, limit time.Duration, expected []string, query string) {
	t.Helper()
	var got []string
	for until := time.Now().Add(limit); time.Now().Before(until); time.Sleep(50 * time.Millisecond) {
		if got = rows(t, c, query); slices.Equal(got, expected) {
			return
		}
	}
	t.Fatalf("%s after %s:\n got %q\nwant %q", query, limit, got, expected)
}

// schemaIn makes a database in all of the servers' pools.
func schemaIn(t *testing.T, c *cluster) {
	exec(t, c.conns[0], "CREATE DATABASE d")
	for i, a := range c.addrs {
		c.conns[i].Close()
		x, err := sql.Open("mysql", "root@tcp("+a+")/d?interpolateParams=true")
		if err != nil {
			t.Fatal(err)
		}
		c.conns[i] = x
	}
}

// TestEventsOnce lets several servers execute the same events: every execution that is due
// has to be there once.
func TestEventsOnce(t *testing.T) {
	t.Parallel()
	c := newCluster(t, 3)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n INT, at DATETIME(6))")
	const recurring, once = 15, 60
	at := one(t, fun, "SELECT NOW() + INTERVAL 12 SECOND")
	for i := range recurring {
		exec(t, c.conns[i%3], fmt.Sprintf("CREATE EVENT r%d ON SCHEDULE EVERY 1 SECOND STARTS '%s' ENDS '%s' + INTERVAL 5 SECOND ON COMPLETION PRESERVE DO INSERT INTO log (n, at) VALUES (%d, NOW(6))", i, at, at, i))
	}
	for i := range once {
		exec(t, c.conns[i%3], fmt.Sprintf("CREATE EVENT o%d ON SCHEDULE AT '%s' DO INSERT INTO log (n, at) VALUES (%d, NOW(6))", i, at, 1000+i))
	}
	eventually(t, fun, 50*time.Second, []string{"15|0"}, "SELECT SUM(status='DISABLED'), SUM(status='ENABLED') FROM information_schema.events")
	time.Sleep(time.Second)
	want(t, fun, []string{"15|6|6"}, "SELECT COUNT(*), MIN(k), MAX(k) FROM (SELECT COUNT(*) k FROM log WHERE n<1000 GROUP BY n) x")
	want(t, fun, []string{"60|60"}, "SELECT COUNT(*), COUNT(DISTINCT n) FROM log WHERE n>=1000")
	want(t, fun, []string{"15|6|0|0"}, "SELECT COUNT(*), MIN(executions), SUM(errors), SUM(missed+repeated) FROM information_schema.fundb_events")
	t.Log("latest after", rows(t, fun, "SELECT n<1000, MAX(TIMESTAMPDIFF(MICROSECOND, ?, at))/1000 FROM log GROUP BY 1", at), "ms")
}

// daily is a calendar for tests: events are due every second.
func everySecond(e *store.Event, after time.Time) time.Time {
	if next := after.Truncate(time.Second).Add(time.Second); !next.After(*e.Ends) {
		return next
	}
	return time.Time{}
}

// TestEventClocks has servers whose clocks differ execute events. What is due has to be
// executed once.
func TestEventClocks(t *testing.T) {
	t.Parallel()
	c := &cluster{keyspace: fmt.Sprintf("clocks-%d", time.Now().UnixNano())}
	for _, ahead := range []time.Duration{0, 1700 * time.Millisecond, -900 * time.Millisecond} {
		c.startAs(t, how{clock: ahead, outside: true})
	}
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n INT, server INT)")
	const events, due = 5, 9 // at the start, the end and the seconds between them
	at := one(t, fun, "SELECT NOW() + INTERVAL 4 SECOND")
	for i := range events {
		exec(t, fun, fmt.Sprintf("CREATE EVENT e%d ON SCHEDULE EVERY 1 SECOND STARTS '%s' ENDS '%s' + INTERVAL 8 SECOND ON COMPLETION PRESERVE DO INSERT INTO log (n, server) VALUES (%d, @@port)", i, at, at, i))
	}
	eventually(t, fun, 40*time.Second, []string{"5"}, "SELECT SUM(status='DISABLED') FROM information_schema.events")
	eventually(t, fun, 5*time.Second, []string{"0"}, "SELECT SUM(running) FROM information_schema.fundb_events")
	// The clock that is ahead may find that the first one or two are over already.
	want(t, fun, []string{fmt.Sprintf("%d|1|1|0|0", events)}, fmt.Sprintf("SELECT COUNT(*), MIN(executions) >= %d, MAX(executions + missed) <= %d, SUM(repeated), SUM(errors) FROM information_schema.fundb_events", due-2, due))
	for i := range events {
		want(t, fun, rows(t, fun, fmt.Sprintf("SELECT executions FROM information_schema.fundb_events WHERE event_name='e%d'", i)), fmt.Sprintf("SELECT COUNT(*) FROM log WHERE n=%d", i))
	}
	t.Log("by server", rows(t, fun, "SELECT server, COUNT(*) FROM log GROUP BY server"), rows(t, fun, "SELECT executions, missed FROM information_schema.fundb_events"))
}

// TestEventServerDies has a server execute events and not be heard of for a while. Others
// start over with what has not changed anything, and when the server goes on, it cannot do
// it once more.
func TestEventServerDies(t *testing.T) {
	t.Parallel()
	c := newClusterOf(t, 1, how{outside: true})
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10), server INT)")
	exec(t, fun, "CREATE EVENT often ON SCHEDULE EVERY 1 SECOND DO INSERT INTO log (n) VALUES ('often')")
	exec(t, fun, "CREATE EVENT fresh ON SCHEDULE AT NOW() DO BEGIN DO SLEEP(6); INSERT INTO log (n, server) VALUES ('fresh', @@port); END")
	exec(t, fun, "CREATE EVENT hourly ON SCHEDULE EVERY 1 HOUR DO BEGIN DO SLEEP(6); INSERT INTO log (n, server) VALUES ('hourly', @@port); END")
	exec(t, fun, "CREATE EVENT begun ON SCHEDULE AT NOW() DO BEGIN INSERT INTO log (n) VALUES ('begun'); DO SLEEP(6); INSERT INTO log (n) VALUES ('again'); END")
	exec(t, fun, "CREATE EVENT kept ON SCHEDULE AT NOW() ON COMPLETION PRESERVE DO BEGIN INSERT INTO log (n) VALUES ('kept'); DO SLEEP(6); INSERT INTO log (n) VALUES ('again'); END")
	const others = "SELECT n FROM d.log WHERE n<>'often' ORDER BY n"
	eventually(t, fun, 5*time.Second, []string{"2"}, "SELECT SUM(running) FROM information_schema.fundb_events WHERE event_name IN ('fresh', 'hourly')")
	eventually(t, fun, 3*time.Second, []string{"begun", "kept"}, others)
	lost := c.programs[0]
	lost.pause(t)
	begin := time.Now()
	fun = c.startAs(t, how{})
	exec(t, fun, "USE d")
	before := one(t, fun, "SELECT COUNT(*) FROM d.log WHERE n='often'")
	// Others go on at once.
	eventually(t, fun, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>="+before+"+2 FROM d.log WHERE n='often'")
	want(t, fun, []string{"begun", "kept"}, others)
	eventually(t, fun, 50*time.Second, []string{"begun", "fresh", "hourly", "kept"}, others)
	t.Log("taken over after", time.Since(begin))
	eventually(t, fun, 5*time.Second, []string{"hourly|ENABLED", "kept|DISABLED", "often|ENABLED"}, "SELECT event_name, status FROM information_schema.events ORDER BY 1")
	eventually(t, fun, 5*time.Second, []string{"hourly|0|0|1|NULL", "kept|1|0|0|The server that executed the event is gone"}, "SELECT event_name, errors, running, repeated, last_error FROM information_schema.fundb_events WHERE event_name<>'often' ORDER BY 1")
	// The old server goes on where it was, and must not do them once more.
	lost.goOn(t)
	time.Sleep(8 * time.Second)
	want(t, c.conns[0], []string{"begun", "fresh", "hourly", "kept"}, others) // it serves its clients
	_, port, _ := net.SplitHostPort(c.addrs[1])
	want(t, fun, []string{port, port}, "SELECT server FROM d.log WHERE n IN ('fresh', 'hourly')")
}

// TestEventClocksInside has servers whose clocks differ take events, and looks at each execution.
func TestEventClocksInside(t *testing.T) {
	inside(t)
	t.Parallel()
	here := db.store().Within(fmt.Sprintf("clocks-%d", time.Now().UnixNano()))
	if err := here.CreateSchema("d", 0); err != nil {
		t.Fatal(err)
	}
	starts := time.Now().Add(time.Second).Truncate(time.Second)
	ends := starts.Add(8 * time.Second)
	for i := range 5 {
		if err := here.ChangeEvent("d", fmt.Sprint("e", i), time.Now(), everySecond, func(*store.Catalog, *store.Event) (*store.Event, error) {
			return &store.Event{Schema: "d", Name: fmt.Sprint("e", i), Every: 1, Unit: "SECOND", Starts: &starts, Ends: &ends}, nil
		}); err != nil {
			t.Fatal(err)
		}
	}
	new(store.EventRound).Stop() // as after an error
	var mu sync.Mutex
	taken := map[string]int{}
	by := map[int]int{}
	var wg sync.WaitGroup
	for i, ahead := range []time.Duration{0, 1700 * time.Millisecond, -900 * time.Millisecond} {
		wg.Go(func() {
			d, w := here.Peer(), store.EventWork{Server: fmt.Sprint("s", i), Room: 100, Calendar: everySecond, Ahead: ahead, Mine: map[string]bool{}}
			for time.Now().Before(ends.Add(3 * time.Second)) {
				r, err := d.EventRound(w)
				if err != nil {
					t.Error(err)
					return
				}
				r.Stop()
				w.Ended = nil
				mu.Lock()
				for _, x := range r.Runs {
					taken[fmt.Sprint(x.ID, " ", x.Due)]++
					by[i]++
					w.Mine[x.Token] = true
					w.Ended = append(w.Ended, store.EventEnd{EventRun: x})
				}
				mu.Unlock()
				time.Sleep(20 * time.Millisecond)
			}
		})
	}
	wg.Wait()
	// The clock that is ahead may find that the first one or two are over already.
	if len(taken) < 5*7 || len(taken) > 5*10 || slices.Max(slices.Collect(maps.Values(taken))) != 1 {
		t.Errorf("%d executions: %v", len(taken), taken)
	}
	t.Log("by server", by)
}

// TestEventServerDiesInside has a server take events and never be heard of again.
func TestEventServerDiesInside(t *testing.T) {
	inside(t)
	t.Parallel()
	c := newCluster(t, 1)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10))")
	exec(t, fun, "SET GLOBAL event_scheduler = OFF")
	for _, n := range []string{"fresh", "begun", "kept"} {
		preserve := ""
		if n == "kept" {
			preserve = "ON COMPLETION PRESERVE"
		}
		exec(t, fun, "CREATE EVENT "+n+" ON SCHEDULE AT NOW() + INTERVAL 1 SECOND "+preserve+" DO INSERT INTO log (n) VALUES ('"+n+"')")
	}
	exec(t, fun, "CREATE EVENT often ON SCHEDULE EVERY 1 SECOND DO INSERT INTO log (n) VALUES ('often')")
	time.Sleep(1200 * time.Millisecond)
	c.stops[0]()
	d := c.db.store().Peer()
	cal := func(*store.Event, time.Time) time.Time { return time.Now().Add(time.Second) }
	if err := d.SwitchEvents(true, cal); err != nil {
		t.Fatal(err)
	}
	runs := map[string]*store.EventRun{}
	for i := 0; len(runs) < 4; i++ {
		r, err := d.EventRound(store.EventWork{Server: "ghost", Running: len(runs) > 0, Room: 10, Calendar: cal, Mine: func() map[string]bool {
			m := map[string]bool{}
			for _, x := range runs {
				m[x.Token] = true
			}
			return m
		}()})
		if err != nil || i > 200 {
			t.Fatal(err, len(runs))
		}
		r.Stop()
		for _, x := range r.Runs {
			runs[x.Event.Name] = x
		}
		time.Sleep(50 * time.Millisecond)
	}
	// Two of them have changed something before the server died.
	for _, n := range []string{"begun", "kept"} {
		g := d.Guarded(func(t *store.Txn) error { return t.HoldEvent(runs[n]) })
		if err := g.CreateSchema("by_"+n, 0); err != nil {
			t.Fatal(err)
		}
	}
	begin := time.Now()
	fun = c.start(t)
	exec(t, fun, "USE d")
	// Others go on at once.
	eventually(t, fun, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>=2 FROM d.log WHERE n='often'")
	want(t, fun, []string{"0"}, "SELECT COUNT(*) FROM d.log WHERE n<>'often'")
	eventually(t, fun, 40*time.Second, []string{"fresh"}, "SELECT n FROM d.log WHERE n<>'often'")
	t.Log("taken over after", time.Since(begin))
	eventually(t, fun, 5*time.Second, []string{"kept|DISABLED", "often|ENABLED"}, "SELECT event_name, status FROM information_schema.events ORDER BY 1")
	eventually(t, fun, 5*time.Second, []string{"kept|1|0|0|The server that executed the event is gone", "often|0|0|1|NULL"}, "SELECT event_name, errors, running, repeated, last_error FROM information_schema.fundb_events WHERE event_name='kept' UNION ALL SELECT event_name, errors, 0, repeated, last_error FROM information_schema.fundb_events WHERE event_name='often'")
	// The old server comes back and must not do it once more.
	g := d.Guarded(func(t *store.Txn) error { return t.HoldEvent(runs["fresh"]) })
	if err := g.CreateSchema("too_late", 0); err == nil || !strings.Contains(err.Error(), store.ErrEventRunLost.Error()) {
		t.Errorf("a server that has lost its event could change something: %v", err)
	}
}

// TestEventServerStops ends a server while events run; others start over with what has not
// changed anything.
func TestEventServerStops(t *testing.T) {
	t.Parallel()
	c := newCluster(t, 1)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10))")
	exec(t, fun, "CREATE EVENT late ON SCHEDULE AT NOW() DO BEGIN DO SLEEP(3); INSERT INTO log (n) VALUES ('late'); END")
	exec(t, fun, "CREATE EVENT early ON SCHEDULE AT NOW() DO BEGIN INSERT INTO log (n) VALUES ('early'); DO SLEEP(3); INSERT INTO log (n) VALUES ('again'); END")
	eventually(t, fun, 5*time.Second, []string{"early"}, "SELECT n FROM log")
	want(t, fun, []string{"2"}, "SELECT COUNT(*) FROM information_schema.processlist WHERE command='Connect'")
	fun = c.start(t)
	begin := time.Now()
	c.stops[0]()
	if d := time.Since(begin); d > 2*time.Second {
		t.Errorf("stopping took %s", d)
	}
	eventually(t, fun, 10*time.Second, []string{"early", "late"}, "SELECT n FROM d.log ORDER BY n")
	eventually(t, fun, 5*time.Second, []string{}, "SELECT event_name FROM information_schema.events")
	want(t, fun, []string{"early", "late"}, "SELECT n FROM d.log ORDER BY n")
}

// TestEventExecution is about what an event sees and what becomes of errors.
func TestEventExecution(t *testing.T) {
	t.Parallel()
	c := newCluster(t, 1)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10), v VARCHAR(500))")
	exec(t, fun, "CREATE USER u@localhost")
	exec(t, fun, "GRANT EVENT, INSERT ON d.* TO u@localhost")
	exec(t, fun, "CREATE USER v@localhost")
	exec(t, fun, "GRANT INSERT ON d.* TO v@localhost")
	conn, err := fun.Conn(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	exec(t, conn, "SET time_zone='+03:00', sql_mode='ANSI_QUOTES,PIPES_AS_CONCAT'")
	exec(t, conn, "CREATE DEFINER=u@localhost EVENT who ON SCHEDULE AT NOW() DO INSERT INTO log (n,v) VALUES ('who', USER()||' '||CURRENT_USER()||' '||DATABASE()||' '||@@sql_mode||' '||@@time_zone||' '||@@autocommit)")
	exec(t, conn, "SET time_zone=DEFAULT, sql_mode=DEFAULT")
	exec(t, conn, "CREATE EVENT open_trx ON SCHEDULE AT NOW() DO BEGIN START TRANSACTION; INSERT INTO log (n) VALUES ('open'); END")
	exec(t, conn, "CREATE EVENT results ON SCHEDULE AT NOW() DO BEGIN SELECT * FROM log; SELECT 1; INSERT INTO log (n) VALUES ('results'); END")
	exec(t, conn, "CREATE PROCEDURE p(x INT) BEGIN SELECT x; INSERT INTO log (n, v) VALUES ('call', x); END")
	exec(t, conn, "CREATE EVENT called ON SCHEDULE AT NOW() DO CALL p(7)")
	exec(t, conn, "CREATE EVENT prepared ON SCHEDULE AT NOW() DO BEGIN PREPARE s FROM 'INSERT INTO log (n) VALUES (\"prep\")'; EXECUTE s; DEALLOCATE PREPARE s; END")
	exec(t, conn, "CREATE EVENT err ON SCHEDULE EVERY 1 HOUR DO BEGIN INSERT INTO log (n) VALUES ('before'); INSERT INTO nix VALUES (1); INSERT INTO log (n) VALUES ('after'); END")
	exec(t, conn, "CREATE EVENT handled ON SCHEDULE AT NOW() DO BEGIN DECLARE CONTINUE HANDLER FOR SQLEXCEPTION INSERT INTO log (n) VALUES ('handler'); INSERT INTO nix VALUES (1); END")
	exec(t, conn, "CREATE DEFINER=u@localhost EVENT denied ON SCHEDULE EVERY 1 HOUR DO DELETE FROM log")
	exec(t, conn, "CREATE DEFINER=v@localhost EVENT no_event ON SCHEDULE EVERY 1 HOUR DO INSERT INTO log (n) VALUES ('no')")
	exec(t, conn, "CREATE DEFINER=w@localhost EVENT nobody ON SCHEDULE EVERY 1 HOUR DO INSERT INTO log (n) VALUES ('no')")
	exec(t, conn, "CREATE EVENT self ON SCHEDULE EVERY 1 SECOND DO BEGIN INSERT INTO log (n) VALUES ('self'); DROP EVENT self; END")
	exec(t, conn, "CREATE EVENT ddl ON SCHEDULE AT NOW() DO CREATE TABLE made AS SELECT 5 AS a")
	eventually(t, conn, 10*time.Second, []string{"denied", "err", "no_event", "nobody"}, "SELECT event_name FROM information_schema.events ORDER BY 1")
	want(t, conn, []string{"before|NULL", "call|7", "handler|NULL", "prep|NULL", "results|NULL", "self|NULL", "who|event_scheduler@localhost u@localhost d PIPES_AS_CONCAT,ANSI_QUOTES +03:00 1"}, "SELECT n, v FROM log ORDER BY n")
	want(t, conn, []string{"5"}, "SELECT a FROM made")
	eventually(t, conn, 5*time.Second, []string{
		"denied|1|1|1142|DELETE command denied to user 'u'@'localhost' for table 'log'",
		"err|1|1|1146|Table 'd.nix' doesn't exist",
		"no_event|1|1|1044|Access denied for user 'v'@'localhost' to database 'd'",
		"nobody|1|1|1449|The user specified as a definer ('w'@'localhost') does not exist",
	}, "SELECT event_name, executions, errors, last_error_number, REGEXP_REPLACE(last_error, '^ERROR [0-9]+ .[0-9A-Z]+.: ', '') FROM information_schema.fundb_events ORDER BY 1")

	// Executions that take longer than the interval overlap, and can be stopped.
	exec(t, conn, "DELETE FROM log")
	exec(t, conn, "CREATE EVENT slow ON SCHEDULE EVERY 1 SECOND DO BEGIN DO SLEEP(30); INSERT INTO log (n) VALUES ('slow'); END")
	eventually(t, conn, 10*time.Second, []string{"1"}, "SELECT COUNT(*)>=3 FROM information_schema.processlist WHERE command='Connect' AND db='d'")
	want(t, conn, []string{"1"}, "SELECT running>=3 FROM information_schema.fundb_events WHERE event_name='slow'")
	exec(t, conn, "ALTER EVENT slow DISABLE")
	for _, id := range rows(t, conn, "SELECT id FROM information_schema.processlist WHERE command='Connect'") {
		exec(t, conn, "KILL "+id)
	}
	eventually(t, conn, 5*time.Second, []string{"0|1"}, "SELECT running, errors>=3 FROM information_schema.fundb_events WHERE event_name='slow'")
	want(t, conn, []string{}, "SELECT * FROM log")

	// Turned off, nothing happens, and what was due meanwhile is not made up for.
	exec(t, conn, "SET GLOBAL event_scheduler=OFF")
	exec(t, conn, "CREATE EVENT tick ON SCHEDULE EVERY 1 SECOND DO INSERT INTO log (n) VALUES ('tick')")
	time.Sleep(2500 * time.Millisecond)
	want(t, conn, []string{"0"}, "SELECT COUNT(*) FROM log")
	exec(t, conn, "SET GLOBAL event_scheduler=ON")
	eventually(t, conn, 5*time.Second, []string{"1"}, "SELECT COUNT(*) FROM log")
	exec(t, conn, "ALTER EVENT tick COMMENT 'x' ")
	exec(t, conn, "ALTER EVENT tick RENAME TO tack")
	eventually(t, conn, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>=3 FROM log")
	exec(t, conn, "DROP DATABASE d")
	time.Sleep(1500 * time.Millisecond)
	c.db.none(t, "events")
}

// TestEventLimits is about the limits of the definer's account.
func TestEventLimits(t *testing.T) {
	t.Parallel()
	c := newCluster(t, 1)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE TABLE log (id BIGINT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10))")
	exec(t, fun, "CREATE USER u@localhost WITH MAX_USER_CONNECTIONS 1")
	exec(t, fun, "GRANT ALL ON d.* TO u@localhost")
	at := one(t, fun, "SELECT NOW() + INTERVAL 2 SECOND")
	for i := range 3 {
		exec(t, fun, fmt.Sprintf("CREATE DEFINER=u@localhost EVENT e%d ON SCHEDULE AT '%s' ON COMPLETION PRESERVE DO BEGIN DO SLEEP(1.5); INSERT INTO log (n) VALUES ('x'); END", i, at))
	}
	eventually(t, fun, 10*time.Second, []string{"3|2|1226"}, "SELECT SUM(executions), SUM(errors), MAX(last_error_number) FROM information_schema.fundb_events")
	want(t, fun, []string{"1"}, "SELECT COUNT(*) FROM log")

	// Transactions have the same limits as everywhere.
	exec(t, fun, "CREATE TABLE big (id INT PRIMARY KEY, v LONGTEXT)")
	exec(t, fun, "CREATE EVENT big ON SCHEDULE EVERY 1 HOUR DO INSERT INTO big WITH RECURSIVE n AS (SELECT 1 i UNION ALL SELECT i+1 FROM n WHERE i<200) SELECT i, REPEAT('v', 100000) FROM n")
	eventually(t, fun, 30*time.Second, []string{"1|1"}, "SELECT executions, errors FROM information_schema.fundb_events WHERE event_name='big'")
	t.Log(rows(t, fun, "SELECT last_error FROM information_schema.fundb_events WHERE event_name='big'"))
	want(t, fun, []string{"0"}, "SELECT COUNT(*) FROM big")
}

// TestEventPrivileges is about who can see and change events.
func TestEventPrivileges(t *testing.T) {
	t.Parallel()
	c := newCluster(t, 1)
	schemaIn(t, c)
	fun := c.conns[0]
	exec(t, fun, "CREATE DATABASE other")
	exec(t, fun, "CREATE EVENT e ON SCHEDULE AT '2036-01-01' DO SELECT 1")
	exec(t, fun, "CREATE EVENT other.o ON SCHEDULE AT '2036-01-01' DO SELECT 1")
	exec(t, fun, "CREATE USER u IDENTIFIED BY 'p'")
	exec(t, fun, "GRANT ALL ON d.* TO u")
	exec(t, fun, "REVOKE EVENT ON d.* FROM u")
	u, err := sql.Open("mysql", "u:p@tcp("+c.addrs[0]+")/d")
	if err != nil {
		t.Fatal(err)
	}
	defer u.Close()
	for _, q := range []string{"CREATE EVENT x ON SCHEDULE AT '2036-01-01' DO SELECT 1", "ALTER EVENT e DISABLE", "DROP EVENT e", "DROP EVENT IF EXISTS nix", "SHOW CREATE EVENT e", "SHOW EVENTS"} {
		fails(t, u, 1044, q)
	}
	want(t, u, []string{}, "SELECT event_name FROM information_schema.events")
	exec(t, fun, "GRANT EVENT ON d.* TO u")
	want(t, u, []string{"e"}, "SELECT event_name FROM information_schema.events")
	want(t, u, []string{"e"}, "SELECT event_name FROM information_schema.fundb_events")
	exec(t, u, "CREATE EVENT x ON SCHEDULE AT '2036-01-01' DO SELECT 1")
	fails(t, u, 1044, "ALTER EVENT x RENAME TO other.x")
	fails(t, u, 1227, "CREATE DEFINER=root@localhost EVENT y ON SCHEDULE AT '2036-01-01' DO SELECT 1")
	fails(t, u, 1227, "SET GLOBAL event_scheduler=OFF")
	exec(t, u, "ALTER EVENT e DISABLE")
	want(t, u, []string{"e|u@%", "x|u@%"}, "SELECT event_name, definer FROM information_schema.events ORDER BY 1")
	exec(t, u, "DROP EVENT e")
}

// TestTenantEvents has tenants with and without a port, whose events nobody else sees.
func TestTenantEvents(t *testing.T) {
	ops, _, servers := operators(t)
	op := ops[0]
	exec(t, op, "CREATE TENANT small USER 'small' IDENTIFIED BY 'pw'")
	c := tenant(t, "127.0.0.1", servers[0].port(), "small:pw", "")
	exec(t, c, "CREATE DATABASE d")
	exec(t, c, "CREATE TABLE d.log (id INT AUTO_INCREMENT PRIMARY KEY, at DATETIME(6), x INT)")
	exec(t, c, "CREATE EVENT d.once ON SCHEDULE AT NOW() + INTERVAL 10 SECOND DO INSERT INTO d.log (at) VALUES (NOW(6))")
	due := one(t, c, "SELECT execute_at FROM information_schema.events")
	exec(t, c, "CREATE EVENT d.gone ON SCHEDULE AT NOW() + INTERVAL 1 HOUR DO SELECT 1")
	c.Close()
	time.Sleep(6 * time.Second) // It is no longer in memory then.
	want(t, op, []string{}, "SELECT * FROM information_schema.events")
	time.Sleep(7 * time.Second)
	c = tenant(t, "127.0.0.1", servers[0].port(), "small:pw", "")
	want(t, c, []string{"1"}, "SELECT COUNT(*) FROM d.log")
	t.Log("late by", one(t, c, "SELECT TIMESTAMPDIFF(MICROSECOND, '"+due+"', at)/1000 FROM d.log"), "ms")
	want(t, c, []string{"gone"}, "SELECT event_name FROM information_schema.events")

	// One with a port, and a copy of it.
	p1, p2 := freePort(t), freePort(t)
	exec(t, op, fmt.Sprintf("CREATE TENANT shop ADMIN 'ann' IDENTIFIED BY 'one' PORT %d", p1))
	shop := tenant(t, "127.0.0.1", p1, "ann:one", "")
	exec(t, shop, "CREATE DATABASE d")
	exec(t, shop, "CREATE TABLE d.log (id INT AUTO_INCREMENT PRIMARY KEY)")
	exec(t, shop, "CREATE EVENT d.e ON SCHEDULE EVERY 1 SECOND DO INSERT INTO d.log VALUES ()")
	eventually(t, shop, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>=2 FROM d.log")
	exec(t, op, "CREATE SNAPSHOT s OF TENANT shop")
	exec(t, op, fmt.Sprintf("CREATE BRANCH dev FROM SNAPSHOT s OF TENANT shop PORT %d", p2))
	dev := tenant(t, "127.0.0.1", p2, "ann:one", "d")
	n := one(t, dev, "SELECT COUNT(*) FROM log")
	time.Sleep(2500 * time.Millisecond)
	want(t, dev, []string{n + "|OFF"}, "SELECT COUNT(*), @@event_scheduler FROM log")
	want(t, dev, []string{"e|ENABLED"}, "SELECT event_name, status FROM information_schema.events")
	want(t, shop, []string{"ON"}, "SELECT @@event_scheduler")
	exec(t, dev, "SET GLOBAL event_scheduler=ON")
	eventually(t, dev, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>"+n+" FROM log")
	exec(t, shop, "SET GLOBAL event_scheduler=OFF")
	exec(t, op, "ALTER TENANT small SUSPEND")
	exec(t, op, "DROP TENANT dev")
	exec(t, op, "DROP TENANT shop")
	exec(t, op, "DROP TENANT small")
}

const eventList = "SELECT event_name, definer, time_zone, event_definition, sql_mode, execute_at, interval_value, interval_field, starts, ends, on_completion, event_comment, status FROM information_schema.events WHERE event_schema='%s' ORDER BY 1"

// eventChanges are statements about events for replicas, of which the first list needs time.
var eventChanges = [][]string{{
	"CREATE TABLE log (id INT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(10), at DATETIME(6))",
	"CREATE EVENT r ON SCHEDULE EVERY 1 SECOND ON COMPLETION PRESERVE COMMENT 'it''s' DO INSERT INTO log (n, at) VALUES ('r', NOW(6))",
	"CREATE EVENT once ON SCHEDULE AT NOW() + INTERVAL 1 SECOND DO INSERT INTO log (n, at) VALUES ('once', NOW(6))",
	"CREATE EVENT kept ON SCHEDULE AT NOW() + INTERVAL 1 SECOND ON COMPLETION PRESERVE DO BEGIN DECLARE x INT; SET x = 1; INSERT INTO log (n, at) VALUES ('kept', NOW(6)); END",
	"SET time_zone='+04:00', sql_mode='ANSI_QUOTES'",
	`CREATE EVENT "far off" ON SCHEDULE EVERY '1:30' HOUR_MINUTE STARTS '2036-01-01 10:00:00' ENDS '2037-01-01' DISABLE DO INSERT INTO log ("n") VALUES ('x')`,
	"SET time_zone='SYSTEM', sql_mode=DEFAULT",
	"CREATE EVENT dropped ON SCHEDULE EVERY 1 DAY DO DO 1", "DROP EVENT dropped", "DROP EVENT IF EXISTS dropped",
	"CREATE EVENT IF NOT EXISTS r ON SCHEDULE EVERY 1 DAY DO DO 1",
	"CREATE EVENT moved ON SCHEDULE EVERY 1 DAY STARTS '2036-01-01' DO DO 1",
}, {
	"ALTER EVENT r DISABLE", "ALTER EVENT moved RENAME TO there COMMENT 'new' DO DO 2",
}}

// TestReplicaOfEvents replicates events from MySQL, whose executions the replica leaves to
// the source.
func TestReplicaOfEvents(t *testing.T) {
	t.Parallel()
	schema := scratch("fundb_repl_ev")
	my := mysqlForTest(t, schema)
	c := newCluster(t, 1)
	fun := c.conns[0]
	exec(t, fun, "CREATE DATABASE "+schema)
	replicateFrom(t, my, fun, schema, false)
	my.SetMaxOpenConns(1)
	exec(t, my, "USE "+schema)
	for i, list := range eventChanges {
		for _, q := range list {
			exec(t, my, q)
		}
		if i == 0 {
			eventually(t, my, 10*time.Second, []string{"1|1|1"}, "SELECT SUM(n='kept'), SUM(n='once'), SUM(n='r')>3 FROM log")
		}
	}
	caughtUp(t, my, fun, schema)
	compareEvents(t, my, fun, schema)
	sameTables(t, fun, my, schema)
	exec(t, my, "DROP EVENT there")
	caughtUp(t, my, fun, schema)
	want(t, fun, []string{"far off", "kept", "r"}, "SELECT event_name FROM information_schema.events ORDER BY 1")
	exec(t, fun, "STOP REPLICA")
	// Somebody can have it execute them from now on.
	exec(t, fun, "ALTER EVENT "+schema+".r ENABLE")
	n := one(t, fun, "SELECT COUNT(*) FROM "+schema+".log")
	eventually(t, fun, 5*time.Second, []string{"1"}, "SELECT COUNT(*)>"+n+"+1 FROM "+schema+".log")
	exec(t, fun, "DROP DATABASE "+schema)
}

// compareEvents compares the events of a source with those of a replica, which are disabled.
func compareEvents(t *testing.T, source, replica *sql.DB, schema string) {
	t.Helper()
	a, b := rows(t, source, fmt.Sprintf(eventList, schema)), rows(t, replica, fmt.Sprintf(eventList, schema))
	if len(a) != len(b) {
		t.Fatalf("%q and %q", a, b)
	}
	for i := range a {
		if a[i] == b[i] && strings.HasSuffix(a[i], "|DISABLED") { // as a one-time event that has ended, see below
			continue
		}
		a[i], b[i] = strings.Replace(a[i], "|SYSTEM|", "|+00:00|", 1), strings.Replace(b[i], "|SYSTEM|", "|+00:00|", 1) // which is what FunDB logs
		p, q := strings.LastIndexByte(a[i], '|'), strings.LastIndexByte(b[i], '|')
		if a[i][:p] != b[i][:q] || b[i][q:] != "|REPLICA_SIDE_DISABLED" {
			t.Errorf("event\n%s\n%s", a[i], b[i])
		}
	}
}

// TestSourceOfEvents has MySQL and another FunDB replicate events and what they do.
func TestSourceOfEvents(t *testing.T) {
	c, other := newCluster(t, 2), newCluster(t, 1)
	fun := c.conns[0]
	exec(t, fun, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, fun, "GRANT REPLICATION SLAVE ON *.* TO repl")
	exec(t, fun, "CREATE DATABASE d")
	exec(t, fun, "SET GLOBAL fundb_binlog=COPY")
	eventually(t, fun, 20*time.Second, []string{"ON"}, "SELECT @@fundb_binlog")
	replicas := []*sql.DB{other.conns[0]}
	if os.Getenv("REPLICA_DSN") != "" {
		replicas = append(replicas, replicaServers(t)...)
	}
	for _, r := range replicas[1:] {
		follow(t, r, c.addrs[0], "SOURCE_AUTO_POSITION=1")
	}
	host, port, _ := net.SplitHostPort(c.addrs[0])
	exec(t, replicas[0], fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='repl-secret', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	exec(t, replicas[0], "START REPLICA")
	fun.SetMaxOpenConns(1)
	exec(t, fun, "USE d")
	for i, list := range eventChanges {
		for _, q := range list {
			exec(t, fun, q)
		}
		if i == 0 {
			eventually(t, fun, 10*time.Second, []string{"1|1|1"}, "SELECT SUM(n='kept'), SUM(n='once'), SUM(n='r')>3 FROM log")
		}
	}
	time.Sleep(1100 * time.Millisecond)
	caughtUp(t, fun, replicas[0], "d")
	for i, r := range replicas {
		if i > 0 {
			upToDate(t, fun, r)
		}
		compareEvents(t, fun, r, "d")
		sameTables(t, fun, r, "d")
	}
	exec(t, fun, "DROP EVENT there")
	exec(t, fun, "DROP DATABASE d")
	for _, r := range replicas[1:] {
		upToDate(t, fun, r)
		want(t, r, []string{}, "SELECT event_name FROM information_schema.events WHERE event_schema='d'")
		exec(t, r, "STOP REPLICA")
	}
	exec(t, replicas[0], "STOP REPLICA")
}
