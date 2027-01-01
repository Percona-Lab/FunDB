package test

import (
	"fmt"
	"maps"
	"net"
	"net/http/httptest"
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/Percona-Lab/FunDB/internal/server"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// scraped are the values of metrics by name{labels}.
type scraped map[string]float64

func scrape(t *testing.T, s *server.Server, prefixes ...string) scraped {
	t.Helper()
	w := httptest.NewRecorder()
	(&server.Metrics{Server: s}).ServeHTTP(w, httptest.NewRequest("GET", "/metrics", nil))
	out := scraped{}
	for _, line := range strings.Split(w.Body.String(), "\n") {
		if i := strings.LastIndexByte(line, ' '); i > 0 && slices.ContainsFunc(prefixes, func(p string) bool { return strings.HasPrefix(line, p) }) {
			v, err := strconv.ParseFloat(line[i+1:], 64)
			if _, twice := out[line[:i]]; err != nil || twice {
				t.Fatalf("bad line %q (%v)", line, err)
			}
			out[line[:i]] = v
		}
	}
	return out
}

// channel returns a value of the default channel of the operator's instance.
func (m scraped) channel(name string, labels ...string) (float64, bool) {
	v, has := m["fundb_replica_"+name+`{`+strings.Join(append([]string{`tenant=""`, `channel=""`}, labels...), ",")+`}`]
	return v, has
}

func (m scraped) state() string {
	found := ""
	for _, s := range []string{"replicating", "connecting", "unattended", "stopped", "failed"} {
		if v, _ := m.channel("state", `state="`+s+`"`); v == 1 {
			found += s
		}
	}
	return found
}

// observer returns a server that does nothing but answer for metrics.
func (c *cluster) observer(t *testing.T) *server.Server {
	s, err := server.New(c.db.Peer(), "", nil)
	if err != nil {
		t.Fatal(err)
	}
	return s
}

// upToDateSays checks that metrics tell that there is no lag.
func (c *cluster) upToDateSays(t *testing.T) {
	t.Helper()
	s := c.observer(t)
	for until := time.Now().Add(10 * time.Second); ; time.Sleep(100 * time.Millisecond) {
		m := scrape(t, s, "fundb_replica")
		lag, known := m.channel("lag_seconds")
		if known && lag == 0 && m.state() == "replicating" {
			return
		}
		if time.Now().After(until) {
			t.Errorf("the lag is %v (%v)", lag, known)
			return
		}
	}
}

func TestReplicationMetrics(t *testing.T) {
	inside(t)
	from, to := newCluster(t, 1), newCluster(t, 2)
	a, b := from.conns[0], to.conns[0]
	watch, source := to.observer(t), from.observer(t)
	if m := scrape(t, watch, "fundb_replica", "fundb_binlog"); len(m) != 1 || m[`fundb_binlog_replicas{tenant=""}`] != 0 {
		t.Error("nothing is replicated, but there is", m)
	}
	exec(t, a, "CREATE USER repl IDENTIFIED BY 'repl-secret'")
	exec(t, a, "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO repl")
	exec(t, a, "SET GLOBAL fundb_binlog=ON")
	exec(t, b, "SET GLOBAL gtid_purged='"+one(t, a, "SELECT @@gtid_purged")+"'")
	host, port, _ := net.SplitHostPort(from.addrs[0])
	exec(t, b, fmt.Sprintf("CHANGE REPLICATION SOURCE TO SOURCE_HOST='%s', SOURCE_PORT=%s, SOURCE_USER='repl', SOURCE_PASSWORD='wrong', SOURCE_CONNECT_RETRY=1, SOURCE_AUTO_POSITION=1", host, port))
	all := func() (list []scraped) {
		for _, s := range append(slices.Clone(to.servers), watch) {
			list = append(list, scrape(t, s, "fundb_replica"))
		}
		return list
	}
	// become waits for a state, which all servers have to tell.
	become := func(state string) scraped {
		t.Helper()
		var got []string
		for until := time.Now().Add(25 * time.Second); time.Now().Before(until); time.Sleep(100 * time.Millisecond) {
			got = nil
			list := all()
			for _, m := range list {
				got = append(got, m.state())
			}
			if slices.Equal(got, slices.Repeat([]string{state}, len(got))) {
				return list[0]
			}
		}
		t.Fatalf("not %s, but %q", state, got)
		return nil
	}
	expect := func(m scraped, name string, want float64, labels ...string) {
		t.Helper()
		if v, has := m.channel(name, labels...); !has && want >= 0 || has && v != want {
			t.Errorf("%s is %v (%v), not %v", name, v, has, want)
		}
	}
	const none = -1
	m := become("stopped")
	expect(m, "applying", 0)
	expect(m, "lag_seconds", none)
	expect(m, "current_until_timestamp_seconds", none)

	// Channels of tenants are there, too, also if nobody serves the tenant.
	shop, err := to.db.CreateTenant(store.Tenant{Name: "shop", User: "shop"}, 0)
	if err != nil {
		t.Fatal(err)
	}
	if err := to.db.Tenant(shop).ChangeChannel("east", func(*store.Channel, *string) (*store.Channel, error) {
		return &store.Channel{Name: "east", Source: store.ReplicaSource{Host: "h", Port: 1, Running: true}}, nil
	}); err != nil {
		t.Fatal(err)
	}
	if m := scrape(t, watch, "fundb_replica"); m[`fundb_replica_state{tenant="shop",channel="east",state="unattended"}`] != 1 || m[`fundb_replica_info{tenant="shop",channel="east",source="h:1",server=""}`] != 1 {
		t.Error("the channel of a tenant:", m)
	}

	// A source that does not let it in.
	exec(t, b, "START REPLICA")
	for until := time.Now().Add(15 * time.Second); ; time.Sleep(100 * time.Millisecond) {
		m = become("connecting")
		if v, _ := m.channel("connection_errors_total"); v >= 2 {
			break
		}
		if time.Now().After(until) {
			t.Fatal("connection errors are not counted")
		}
	}
	expect(m, "last_error_number", 1045, `part="receiving"`)
	expect(m, "last_error_number", 0, `part="applying"`)
	expect(m, "applying", 1)
	expect(m, "receiving", 0)
	expect(m, "lag_seconds", none)
	expect(m, "connections_total", 0)
	exec(t, b, "STOP REPLICA")
	exec(t, b, "CHANGE REPLICATION SOURCE TO SOURCE_PASSWORD='repl-secret'")
	exec(t, b, "START REPLICA")
	m = become("replicating")
	expect(m, "last_error_number", 0, `part="receiving"`)
	expect(m, "receiving", 1)
	expect(m, "connections_total", 1)

	// It counts once, whoever does it. Exactly one says that it works.
	exec(t, a, "CREATE DATABASE d")
	exec(t, a, "CREATE TABLE d.t (id INT PRIMARY KEY, v INT)")
	exec(t, a, "INSERT INTO d.t VALUES (1,1),(2,2),(3,3)")
	exec(t, a, "UPDATE d.t SET v=v+1 WHERE id>1")
	caughtUp(t, a, b, "d") // creates a table and writes a row
	for _, m := range all() {
		expect(m, "transactions_total", 6)
		expect(m, "rows_total", 6)
	}
	working := func() (n float64) {
		for _, m := range all() {
			v, _ := m.channel("working")
			n += v
		}
		return n
	}
	if n := working(); n != 1 {
		t.Errorf("%v servers work", n)
	}

	// The source is idle: no lag, for as long as it lasts.
	for range 25 {
		time.Sleep(200 * time.Millisecond)
		m = scrape(t, watch, "fundb_replica")
		if lag, known := m.channel("lag_seconds"); !known || lag > 0 {
			t.Fatalf("a lag of %v (%v) without anything to do", lag, known)
		}
		if at, _ := m.channel("current_until_timestamp_seconds"); time.Since(time.UnixMilli(int64(at*1000))) > 4*time.Second {
			t.Fatalf("current until %v", at)
		}
	}
	// The other end sees the replica.
	m = scrape(t, from.servers[0], "fundb_binlog")
	if n := m[`fundb_binlog_replicas{tenant=""}`]; n != 1 {
		t.Errorf("%v replicas", n)
	}
	for name := range m {
		if strings.HasPrefix(name, "fundb_binlog_replica_lag_seconds{") && m[name] != 0 || strings.HasPrefix(name, "fundb_binlog_replica_sent_bytes_total{") && m[name] < 1000 {
			t.Errorf("%s is %v", name, m[name])
		}
	}
	other := scrape(t, source, "fundb_binlog")
	if age := time.Since(time.Unix(int64(other[`fundb_binlog_oldest_timestamp_seconds{tenant=""}`]), 0)); age < 0 || age > time.Minute || other[`fundb_binlog_expire_seconds{tenant=""}`] != store.DefaultLogExpire {
		t.Error(other)
	}
	if n := other[`fundb_binlog_replicas{tenant=""}`]; n != 0 {
		t.Errorf("%v replicas at a server that has none", n)
	}

	// A replica that is late on purpose is behind until it applies.
	exec(t, b, "STOP REPLICA")
	before := become("stopped")
	expect(before, "lag_seconds", none)
	expect(before, "applying", 0)
	expect(before, "working", 0)
	exec(t, b, "CHANGE REPLICATION SOURCE TO SOURCE_DELAY=4")
	exec(t, b, "START REPLICA")
	become("replicating")
	exec(t, a, "INSERT INTO d.t VALUES (4,4)")
	most := 0.0
	for until := time.Now().Add(20 * time.Second); ; time.Sleep(100 * time.Millisecond) {
		m = scrape(t, watch, "fundb_replica")
		lag, _ := m.channel("lag_seconds")
		if most = max(most, lag); most > 0 && lag == 0 {
			break
		}
		if time.Now().After(until) {
			t.Fatal("the lag stays at", lag)
		}
	}
	if most < 2 || most > 6 {
		t.Errorf("a delay of 4 s had a lag of %v", most)
	}
	exec(t, b, "STOP REPLICA")
	exec(t, b, "CHANGE REPLICATION SOURCE TO SOURCE_DELAY=0")

	// An error stops it, which is another state than a user who does.
	exec(t, b, "INSERT INTO d.t VALUES (5,0)")
	exec(t, a, "INSERT INTO d.t VALUES (5,5)")
	exec(t, b, "START REPLICA")
	m = become("failed")
	expect(m, "last_error_number", 1062, `part="applying"`)
	expect(m, "applying", 0)
	expect(m, "lag_seconds", none)
	exec(t, b, "DELETE FROM d.t WHERE id=5")
	exec(t, b, "START REPLICA")
	become("replicating")
	caughtUp(t, a, b, "d")

	// A server dies, and the numbers go on where they were.
	m = scrape(t, watch, "fundb_replica")
	done, _ := m.channel("transactions_total")
	connects, _ := m.channel("connections_total")
	first := slices.IndexFunc(to.servers, func(s *server.Server) bool {
		v, _ := scrape(t, s, "fundb_replica").channel("working")
		return v == 1
	})
	to.stops[first]()
	exec(t, a, "INSERT INTO d.t VALUES (6,6)")
	for until := time.Now().Add(20 * time.Second); ; time.Sleep(100 * time.Millisecond) {
		m = scrape(t, watch, "fundb_replica")
		if n, _ := m.channel("transactions_total"); n == done+1 && m.state() == "replicating" {
			break
		}
		if time.Now().After(until) {
			t.Fatal("nobody took over: ", m)
		}
	}
	if n, _ := m.channel("connections_total"); n != connects+1 {
		t.Errorf("%v connections after %v", n, connects)
	}
	if v, _ := scrape(t, to.servers[1-first], "fundb_replica").channel("working"); v != 1 {
		t.Error("the other server does not work")
	}

	// The last one hangs: it has the channel, but says nothing any more.
	list, _, err := to.db.Replication()
	if err != nil {
		t.Fatal(err)
	}
	to.stops[1-first]()
	if list, _, err = to.db.Replication(); err != nil {
		t.Fatal(err)
	}
	c := list[0]
	if c.Claim, err = to.db.Claim(c, "hanging"); err != nil {
		t.Fatal(err)
	}
	c.Status.Epoch, c.Status.Connected = c.Claim.Epoch, true
	if err := to.db.Report(c); err != nil {
		t.Fatal(err)
	}
	if s := scrape(t, watch, "fundb_replica").state(); s != "replicating" {
		t.Error("a server that has just reported is", s)
	}
	// Without other commits FoundationDB's versions are up to 2 seconds old, and metrics may be as old as 5.
	time.Sleep(6 * time.Second)
	for end := time.Now().Add(15 * time.Second); ; time.Sleep(time.Second) {
		if m = scrape(t, watch, "fundb_replica"); m.state() == "unattended" {
			break
		}
		if time.Now().After(end) {
			t.Fatal("a silent server is", m.state())
		}
	}
	expect(m, "lag_seconds", none)
	if at, _ := m.channel("current_until_timestamp_seconds"); time.Since(time.UnixMilli(int64(at*1000))) < 5*time.Second {
		t.Error("nobody replicates, but it is current until", at)
	}

	// The dashboard and the rules for alarms use only what exists.
	exists := maps.Clone(m)
	maps.Copy(exists, scrape(t, from.servers[0], "fundb_binlog"))
	maps.Copy(exists, other)
	exists["fundb_replica_lag_seconds"] = 0
	exists["fundb_binlog_replica_lag_seconds"], exists["fundb_binlog_replica_sent_bytes_total"] = 0, 0
	for _, file := range []string{"grafana/dashboards/fundb.json", "alerts.yml"} {
		text, err := os.ReadFile("../monitoring/" + file)
		if err != nil {
			t.Fatal(err)
		}
		names := regexp.MustCompile(`\bfundb_(replica|binlog)_[a-z_]+`).FindAllString(string(text), -1)
		if slices.Sort(names); len(names) == 0 {
			t.Errorf("%s has nothing about replication", file)
		}
		for _, name := range slices.Compact(names) {
			if !slices.ContainsFunc(slices.Collect(maps.Keys(exists)), func(k string) bool { return k == name || strings.HasPrefix(k, name+"{") }) {
				t.Errorf("%s uses %s, which no server has", file, name)
			}
		}
	}
}
