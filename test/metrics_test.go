package test

import (
	"os"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"testing"
)

// TestMetrics checks that the dashboard and the alarms use only what servers tell, and what
// the numbers are after some statements.
func TestMetrics(t *testing.T) {
	if external == "" {
		t.Skip("these are the metrics of the version in Rust")
	}
	t.Parallel()
	c := session(t, open(t, true))
	value := func(text, name string) float64 {
		t.Helper()
		_, rest, found := strings.Cut(text, "\n"+name+" ")
		v, err := strconv.ParseFloat(strings.SplitN(rest, "\n", 2)[0], 64)
		if !found || err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		return v
	}
	before := metrics(t)
	exec(t, c, "CREATE TABLE t (id INT PRIMARY KEY, a VARCHAR(5000))")
	exec(t, c, "INSERT INTO t VALUES (1, REPEAT('x', 5000))")
	exec(t, c, "BEGIN")
	exec(t, c, "INSERT INTO t VALUES (2, 'y')")
	during := metrics(t)
	exec(t, c, "COMMIT")
	fails(t, c, 1062, "INSERT INTO t VALUES (2, 'y')")
	after := metrics(t)
	if n := value(during, `fundb_sessions{tenant="",state="idle_in_transaction"}`); n < 1 {
		t.Errorf("%v sessions with an open transaction", n)
	}
	if value(during, `fundb_oldest_transaction_seconds{tenant=""}`) <= 0 {
		t.Error("no transaction is open")
	}
	for name, least := range map[string]float64{
		`fundb_failures_total{tenant="",reason="other"}`:                            1,
		`fundb_transaction_bytes_count{tenant=""}`:                                  3,
		`fundb_transaction_bytes_sum{tenant=""}`:                                    5000,
		`fundb_written_bytes_total{tenant="",kind="insert"}`:                        5000,
		`fundb_wait_seconds_count{tenant="",for="commit"}`:                          3,
		`fundb_wait_seconds_count{tenant="",for="read"}`:                            1,
		`fundb_statement_time_seconds_total{tenant="",kind="insert",part="commit"}`: 1e-6,
		`fundb_statement_time_seconds_total{tenant="",kind="commit",part="commit"}`: 1e-6,
		`fundb_statement_time_seconds_total{tenant="",kind="insert",part="work"}`:   1e-6,
	} {
		old := 0.0
		if strings.Contains(before, "\n"+name+" ") {
			old = value(before, name)
		}
		if n := value(after, name) - old; n < least {
			t.Errorf("%s grew by %v, want %v", name, n, least)
		}
	}
	// The parts of the memory are all of it, and those of the time too.
	sum := func(begin string) (all float64) {
		for _, line := range strings.Split(after, "\n") {
			if strings.HasPrefix(line, begin) {
				v, _ := strconv.ParseFloat(line[strings.LastIndex(line, " ")+1:], 64)
				all += v
			}
		}
		return all
	}
	if a, b := sum("fundb_memory_bytes{"), sum("process_resident_memory_bytes "); a < b*0.99 || a > b*1.01 {
		t.Errorf("parts with %v bytes of %v", a, b)
	}
	if a, b := sum("fundb_statement_time_seconds_total{"), sum("fundb_statement_seconds_sum{"); a < b*0.99 || a > b*1.01 {
		t.Errorf("parts with %v seconds of %v", a, b)
	}

	for _, file := range []string{"grafana/dashboards/fundb.json", "alerts.yml"} {
		text, err := os.ReadFile("../monitoring/" + file)
		if err != nil {
			t.Fatal(err)
		}
		names := regexp.MustCompile(`\b(fundb|process)_[a-z_]+`).FindAllString(string(text), -1)
		slices.Sort(names)
		for _, name := range slices.Compact(names) {
			if regexp.MustCompile("^fundb_(tenant|account|replica|binlog)").MatchString(name) {
				continue // other tests have them
			}
			base := regexp.MustCompile("_(bucket|count|sum)$").ReplaceAllString(name, "")
			if !strings.Contains(after, "# TYPE "+name+" ") && !strings.Contains(after, "# TYPE "+base+" histogram") {
				t.Errorf("%s uses %s, which no server has", file, name)
			}
		}
	}
}
