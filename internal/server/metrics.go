package server

import (
	"fmt"
	"io"
	"net/http"
	"os"
	"runtime"
	"runtime/debug"
	"runtime/metrics"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"time"

	"github.com/Percona-Lab/FunDB/internal/memory"
	"github.com/Percona-Lab/FunDB/internal/sql"
	"github.com/Percona-Lab/FunDB/internal/store"
)

// Metrics answers HTTP requests for /metrics in the text format of Prometheus. It
// has numbers of two kinds. Those about this process and the instances that it
// serves differ from server to server and are to be added up. Those that begin with
// fundb_tenant are about a tenant on all servers, and every server tells the same, as
// it does about replication.
type Metrics struct {
	Server *Server // of the operator's instance, maybe with Tenants

	reports recent[[]store.TenantReport]
	// snapshots are those of the operator's instance and of all tenants.
	snapshots   recent[[]store.InstanceSnapshots]
	long        recent[[]store.InstanceLong]
	replication recent[[]store.InstanceReplication]
}

var escapeLabel = strings.NewReplacer(`\`, `\\`, `"`, `\"`, "\n", `\n`)

type sample struct {
	labels string // as in name{labels}
	value  float64
}

// printer writes samples of one name together, as the format asks for.
type printer struct{ w io.Writer }

func (p printer) print(name, kind, help string, samples ...sample) {
	if len(samples) == 0 {
		return
	}
	fmt.Fprintf(p.w, "# HELP %s %s\n# TYPE %s %s\n", name, help, name, kind)
	for _, s := range samples {
		if s.labels != "" {
			s.labels = "{" + s.labels + "}"
		}
		fmt.Fprintf(p.w, "%s%s %s\n", name, s.labels, strconv.FormatFloat(s.value, 'g', -1, 64))
	}
}

// prints begins an answer.
func prints(w http.ResponseWriter) printer {
	w.Header().Set("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
	return printer{w}
}

func label(name, value string) string { return name + `="` + escapeLabel.Replace(value) + `"` }

// instance is what this process serves.
type instance struct {
	labels string
	server *Server
}

func (x *Metrics) instances() []instance {
	list := []instance{{label("tenant", ""), x.Server}}
	if t := x.Server.Tenants; t != nil {
		t.mu.Lock()
		defer t.mu.Unlock()
		for _, r := range t.running {
			select {
			case <-r.ready:
				if r.err == nil {
					list = append(list, instance{label("tenant", r.name), r.server})
				}
			default:
			}
		}
	}
	slices.SortFunc(list, func(a, b instance) int { return strings.Compare(a.labels, b.labels) })
	return list
}

func (x *Metrics) ServeHTTP(w http.ResponseWriter, _ *http.Request) {
	p := prints(w)
	x.process(p)
	x.serving(p)
	largeMetrics(p, x.instances())
	preparedMetrics(p, x.instances())
	accountMetrics(p, x.instances())
	sourceMetrics(p, x.instances())
	reports, took, answered := x.reports.get(func() ([]store.TenantReport, error) {
		return x.Server.DB.TenantReports(store.EveryTenant)
	})
	available := 0.0
	if answered {
		available = 1
	}
	p.print("fundb_database_available", "gauge", "Whether FoundationDB answers.", sample{"", available})
	if answered {
		p.print("fundb_database_answer_seconds", "gauge", "How long the last look at the list of tenants took.", sample{"", took.Seconds()})
		tenantMetrics(p, reports)
		tenants := make([]*store.Tenant, len(reports))
		for i := range reports {
			tenants[i] = reports[i].Tenant
		}
		if list, _, answered := x.snapshots.get(func() ([]store.InstanceSnapshots, error) {
			return x.Server.DB.AllSnapshots(tenants)
		}); answered {
			snapshotMetrics(p, reports, list)
		}
		if list, _, answered := x.long.get(func() ([]store.InstanceLong, error) {
			return x.Server.DB.LongStates(tenants)
		}); answered {
			longMetrics(p, reports, list)
		}
		if list, _, answered := x.replication.get(func() ([]store.InstanceReplication, error) {
			return x.Server.DB.ReplicationStates(tenants)
		}); answered {
			replicaMetrics(p, reports, list, x.instances())
			logMetrics(p, reports, list)
		}
	}
}

// process tells about this process, with the names that are usual.
func (x *Metrics) process(p printer) {
	_, since := x.Server.settings.Running()
	version := x.Server.Version()
	if b, ok := debug.ReadBuildInfo(); ok {
		version += `",` + label("go", b.GoVersion)
		version = strings.TrimSuffix(version, `"`)
	}
	p.print("fundb_info", "gauge", "The version of the server.", sample{`version="` + version + `"`, 1})
	p.print("process_start_time_seconds", "gauge", "When the process started, in seconds since 1970.", sample{"", float64(since.UnixMilli()) / 1000})
	var u syscall.Rusage
	if syscall.Getrusage(syscall.RUSAGE_SELF, &u) == nil {
		p.print("process_cpu_seconds_total", "counter", "Time of all processors.", sample{"", float64(u.Utime.Nano()+u.Stime.Nano()) / 1e9})
	}
	if b, err := os.ReadFile("/proc/self/statm"); err == nil {
		var size, resident float64
		if _, err := fmt.Sscan(string(b), &size, &resident); err == nil {
			p.print("process_resident_memory_bytes", "gauge", "Memory in use.", sample{"", resident * float64(os.Getpagesize())})
		}
	}
	p.print("go_goroutines", "gauge", "Goroutines, which are light threads.", sample{"", float64(runtime.NumGoroutine())})
	gc := []metrics.Sample{{Name: "/gc/cycles/total:gc-cycles"}, {Name: "/gc/heap/live:bytes"}}
	metrics.Read(gc)
	if gc[0].Value.Kind() == metrics.KindUint64 && gc[1].Value.Kind() == metrics.KindUint64 {
		p.print("fundb_gc_cycles_total", "counter", "Garbage collections.", sample{"", float64(gc[0].Value.Uint64())})
		p.print("fundb_gc_live_bytes", "gauge", "Memory that the last garbage collection left.", sample{"", float64(gc[1].Value.Uint64())})
	}
	p.print("fundb_memory_limit_bytes", "gauge", "How much memory the server may use.", sample{"", float64(x.Server.Memory)})
	use := memory.Now()
	p.print("fundb_memory_used_bytes", "gauge", "What counts for that limit.", sample{"", float64(use.Used)})
	p.print("fundb_memory_other_bytes", "gauge", "The part of it that FoundationDB's client and other libraries use.", sample{"", float64(use.Other)})
	p.print("fundb_memory_failures_total", "counter", "Statements that failed because they needed too much memory.", sample{"", float64(sql.MemoryFailures())})
	packed := store.PackingCounts()
	p.print("fundb_column_compressions_total", "counter", "Values of compressed columns that were stored.", sample{"", float64(packed.Packed)})
	p.print("fundb_column_compression_input_bytes_total", "counter", "Their size before compression.", sample{"", float64(packed.PackedFrom)})
	p.print("fundb_column_compression_output_bytes_total", "counter", "Their size after it.", sample{"", float64(packed.PackedTo)})
	p.print("fundb_column_decompressions_total", "counter", "Compressed values that were read.", sample{"", float64(packed.Unpacked)})
	p.print("fundb_column_decompression_output_bytes_total", "counter", "Their size after decompression.", sample{"", float64(packed.UnpackedTo)})
}

// serving tells about the instances on this server.
func (x *Metrics) serving(p printer) {
	var open, running, commands []sample
	totals := map[string][]sample{}
	for _, i := range x.instances() {
		g := &i.server.settings
		n, _ := g.Running()
		open = append(open, sample{i.labels, float64(g.Connections())})
		running = append(running, sample{i.labels, float64(n)})
		g.EachStatus(func(name string, n int64) {
			if command, is := strings.CutPrefix(name, "Com_"); !is {
				totals[name] = append(totals[name], sample{i.labels, float64(n)})
			} else if n > 0 {
				commands = append(commands, sample{i.labels + "," + label("command", command), float64(n)})
			}
		})
	}
	p.print("fundb_connections", "gauge", "Clients that are connected to this server.", open...)
	p.print("fundb_statements_running", "gauge", "Statements that run on this server.", running...)
	for _, t := range [][3]string{
		{"Connections", "fundb_connections_total", "Attempts to connect."},
		{"Questions", "fundb_statements_total", "Statements from clients."},
		{"Fundb_conflicts", "fundb_conflicts_total", "Statements that failed with a conflict, error 1213."},
		{"Fundb_fast_loads", "fundb_fast_loads_total", "Empty tables filled by a fast load."},
		{"Fundb_lock_timeouts", "fundb_lock_timeouts_total", "Statements that waited too long for a lock, error 1205."},
		{"Slow_queries", "fundb_slow_statements_total", "Statements that took longer than long_query_time."},
		{"Fundb_events", "fundb_events_total", "Executions of events on this server."},
		{"Fundb_event_errors", "fundb_event_errors_total", "Those that failed."},
		{"Fundb_retries", "fundb_retries_total", "Statements that ran again by themselves after a conflict."},
	} {
		p.print(t[1], "counter", t[2], totals[t[0]]...)
	}
	x.work(p)
	p.print("fundb_commands_total", "counter", "Statements by kind, like Com_... of SHOW STATUS.", commands...)
}

// work tells what the statements took and did on this server.
func (x *Metrics) work(p printer) {
	const seconds = "fundb_statement_seconds"
	fmt.Fprintf(p.w, "# HELP %s How long statements took, without sending the result.\n# TYPE %s histogram\n", seconds, seconds)
	counters := []struct {
		name, help string
		value      func(*sql.Tally) float64
		samples    []sample
	}{
		{"statement_errors_total", "Statements that failed.", func(t *sql.Tally) float64 { return float64(t.Errors) }, nil},
		{"rows_examined_total", "Rows and index entries read.", func(t *sql.Tally) float64 { return float64(t.Examined) }, nil},
		{"rows_sent_total", "Rows sent to clients.", func(t *sql.Tally) float64 { return float64(t.Sent) }, nil},
		{"rows_affected_total", "Rows changed.", func(t *sql.Tally) float64 { return float64(t.Affected) }, nil},
		{"read_requests_total", "Requests to FoundationDB for reading.", func(t *sql.Tally) float64 { return float64(t.Requests) }, nil},
		{"read_bytes_total", "Bytes read from FoundationDB.", func(t *sql.Tally) float64 { return float64(t.Bytes) }, nil},
		{"lock_waits_total", "Times that statements waited for a row lock.", func(t *sql.Tally) float64 { return float64(t.Waits) }, nil},
		{"lock_wait_seconds_total", "Time that they waited.", func(t *sql.Tally) float64 { return t.Lock.Seconds() }, nil},
	}
	var waiting, received, sent []sample
	for _, i := range x.instances() {
		g := &i.server.settings
		waiting = append(waiting, sample{i.labels, float64(g.Waiting())})
		var in, out int64
		g.EachKind(func(kind string, t *sql.Tally) {
			if t.Count == 0 {
				return
			}
			in, out = in+t.Received, out+t.Returned
			labels := i.labels + "," + label("kind", kind)
			for j := range counters {
				counters[j].samples = append(counters[j].samples, sample{labels, counters[j].value(t)})
			}
			n := int64(0)
			for j, k := range t.Times {
				n += k
				// From 128 us to 67 s, each bound twice the one before.
				if b := sql.Bound(j); j%4 == 3 && b >= 128*time.Microsecond && b <= 70*time.Second {
					fmt.Fprintf(p.w, "%s_bucket{%s,le=\"%v\"} %d\n", seconds, labels, b.Seconds(), n)
				}
			}
			fmt.Fprintf(p.w, "%s_bucket{%s,le=\"+Inf\"} %d\n%s_sum{%s} %v\n%s_count{%s} %d\n", seconds, labels, t.Count, seconds, labels, t.Time.Seconds(), seconds, labels, t.Count)
		})
		received, sent = append(received, sample{i.labels, float64(in)}), append(sent, sample{i.labels, float64(out)})
	}
	for _, c := range counters {
		p.print("fundb_"+c.name, "counter", c.help, c.samples...)
	}
	p.print("fundb_lock_waiting", "gauge", "Statements that wait for a row lock now.", waiting...)
	p.print("fundb_received_bytes_total", "counter", "Bytes from clients.", received...)
	p.print("fundb_sent_bytes_total", "counter", "Bytes to clients.", sent...)
}

// nameOf returns the name of a tenant, or nothing for the operator's instance.
func nameOf(reports []store.TenantReport, id int64) string {
	for _, r := range reports {
		if r.ID == id {
			return r.Name
		}
	}
	return ""
}

// largeMetrics tells about transactions with more changes than FoundationDB takes at once.
func largeMetrics(p printer, list []instance) {
	p.print("fundb_large_commits_total", "counter", "Large transactions that this server has committed.", sample{"", float64(store.LargeCommits.Load())})
	p.print("fundb_large_failed_total", "counter", "Large transactions that could not commit.", sample{"", float64(store.LargeFailed.Load())})
	p.print("fundb_large_bytes_total", "counter", "Keys and values that they have written.", sample{"", float64(store.LargeBytes.Load())})
	var moving, bytes []sample
	for _, i := range list {
		s := i.server.DB.LargeState()
		moving, bytes = append(moving, sample{i.labels, float64(s.Transactions)}), append(bytes, sample{i.labels, float64(s.Bytes)})
	}
	p.print("fundb_large_moving", "gauge", "Large transactions whose changes are being moved to where they belong.", moving...)
	p.print("fundb_large_moving_bytes", "gauge", "How much they had at the beginning.", bytes...)
}

// preparedMetrics tells about XA transactions that wait for their second step, the same
// on all servers.
func preparedMetrics(p printer, list []instance) {
	var count, bytes, oldest []sample
	for _, i := range list {
		s, err := i.server.DB.PreparedState()
		if err != nil {
			continue
		}
		age := 0.0
		if s.Count > 0 {
			age = max(0, time.Since(s.Oldest).Seconds())
		}
		count, bytes, oldest = append(count, sample{i.labels, float64(s.Count)}), append(bytes, sample{i.labels, float64(s.Bytes)}), append(oldest, sample{i.labels, age})
	}
	p.print("fundb_prepared_transactions", "gauge", "XA transactions that are prepared, and neither committed nor rolled back.", count...)
	p.print("fundb_prepared_bytes", "gauge", "Keys and values that they are going to write.", bytes...)
	p.print("fundb_prepared_oldest_seconds", "gauge", "How long ago the oldest of them was prepared, 0 if there is none.", oldest...)
}

// longMetrics tells about long transactions where they are on, the same on all servers.
func longMetrics(p printer, reports []store.TenantReport, list []store.InstanceLong) {
	var history, most, reach, oldest []sample
	for _, x := range list {
		labels := label("tenant", nameOf(reports, x.Tenant))
		history = append(history, sample{labels, float64(x.History)})
		most = append(most, sample{labels, float64(x.MaxHistory)})
		reach = append(reach, sample{labels, x.Reach.Seconds()})
		oldest = append(oldest, sample{labels, x.Oldest.Seconds()})
	}
	p.print("fundb_long_history_bytes", "gauge", "Old values that are kept for long transactions, one copy.", history...)
	p.print("fundb_long_max_history_bytes", "gauge", "The limit at which the oldest ones go, whoever needs them.", most...)
	p.print("fundb_long_history_seconds", "gauge", "How old a transaction can be.", reach...)
	p.print("fundb_long_oldest_seconds", "gauge", "How old the oldest transaction is, 0 if none is older than a few seconds.", oldest...)
}

// snapshotMetrics tells about snapshots, the same on all servers.
func snapshotMetrics(p printer, reports []store.TenantReport, list []store.InstanceSnapshots) {
	var history, most, lost []sample
	for _, in := range list {
		of := nameOf(reports, in.Tenant)
		for _, x := range in.List {
			labels := label("tenant", of) + "," + label("snapshot", x.Name)
			history = append(history, sample{labels, float64(x.History)})
			if x.MaxHistory > 0 {
				most = append(most, sample{labels, float64(x.MaxHistory)})
			}
			gone := 0.0
			if x.Lost != nil {
				gone = 1
			}
			lost = append(lost, sample{labels, gone})
		}
	}
	p.print("fundb_snapshot_history_bytes", "gauge", "Old values that are kept for a snapshot, one copy.", history...)
	p.print("fundb_snapshot_max_history_bytes", "gauge", "The limit at which the snapshot is given up.", most...)
	p.print("fundb_snapshot_lost", "gauge", "1 if the snapshot was given up.", lost...)
}

// usageMetrics are the counters of store.UsageKinds without the storage.
var usageMetrics = []struct {
	name, help string
	unit       float64
}{
	{"request_units_total", "Request units used.", 1000},
	{"statements_total", "Statements from clients.", 1},
	{"read_requests_total", "Requests to FoundationDB for reading.", 1},
	{"rows_read_total", "Rows read.", 1},
	{"read_bytes_total", "Bytes read.", 1},
	{"write_transactions_total", "Transactions that wrote something.", 1},
	{"written_bytes_total", "Bytes written, with keys and indexes.", 1},
	{"throttled_seconds_total", "Time that statements waited because the request units were used up.", 1000},
}

// accountMetrics tells about accounts that have logged in here, and only what they did
// on this server.
func accountMetrics(p printer, list []instance) {
	type one struct {
		labels string
		*store.AccountMeter
		counts []int64
	}
	var all []one
	for _, x := range list {
		for _, m := range x.server.settings.Accounts.All() {
			all = append(all, one{x.labels + "," + label("user", m.Name.User) + "," + label("host", m.Name.Host), m, m.Usage.Counts()})
		}
	}
	print := func(name, kind, help string, value func(one) (float64, bool)) {
		var out []sample
		for _, m := range all {
			if v, has := value(m); has {
				out = append(out, sample{m.labels, v})
			}
		}
		p.print("fundb_account_"+name, kind, help, out...)
	}
	for i, t := range usageMetrics {
		print(t.name, "counter", t.help, func(m one) (float64, bool) { return float64(m.counts[i]) / t.unit, true })
	}
	print("connections", "gauge", "Clients of the account that are connected to this server.", func(m one) (float64, bool) { return float64(m.Connections()), true })
	print("max_connections", "gauge", "The limit of connections to all servers.", func(m one) (float64, bool) {
		n := m.Limits().Connections
		return float64(n), n > 0
	})
	print("max_request_units", "gauge", "Request units earned per second, on all servers.", func(m one) (float64, bool) {
		n := m.Limits().Units
		return float64(n), n > 0
	})
}

// tenantMetrics tells about tenants on all servers.
func tenantMetrics(p printer, reports []store.TenantReport) {
	print := func(name, kind, help string, value func(*store.TenantReport) (float64, bool)) {
		var list []sample
		for i := range reports {
			if reports[i].State == store.TenantDropping {
				continue
			}
			if v, has := value(&reports[i]); has {
				list = append(list, sample{label("tenant", reports[i].Name), v})
			}
		}
		p.print("fundb_tenant_"+name, kind, help, list...)
	}
	for i, t := range usageMetrics {

		print(t.name, "counter", t.help, func(r *store.TenantReport) (float64, bool) { return float64(r.Totals[i]) / t.unit, true })
	}
	limit := func(n int64) (float64, bool) { return float64(n), n > 0 }
	print("storage_bytes", "gauge", "Size of the data, one copy.", func(r *store.TenantReport) (float64, bool) { return float64(r.Totals[len(r.Totals)-1]), true })
	print("connections", "gauge", "Clients that are connected to all servers.", func(r *store.TenantReport) (float64, bool) { return float64(r.Connections), true })
	print("servers", "gauge", "Servers that serve the tenant.", func(r *store.TenantReport) (float64, bool) { return float64(r.Servers), true })
	print("active", "gauge", "1, or 0 if the tenant is suspended.", func(r *store.TenantReport) (float64, bool) {
		if r.State == store.TenantActive {
			return 1, true
		}
		return 0, true
	})
	print("saved_request_units", "gauge", "Request units saved up, for tenants with a limit.", func(r *store.TenantReport) (float64, bool) { return float64(r.Saved), r.Limits.Units > 0 })
	print("max_saved_request_units", "gauge", "How many can be saved up.", func(r *store.TenantReport) (float64, bool) { return limit(r.Limits.MostSaved()) })
	print("max_request_units", "gauge", "Request units earned per second.", func(r *store.TenantReport) (float64, bool) { return limit(r.Limits.Units) })
	print("max_storage_bytes", "gauge", "The limit of the storage.", func(r *store.TenantReport) (float64, bool) { return limit(r.Limits.Storage) })
	print("max_connections", "gauge", "The limit of connections.", func(r *store.TenantReport) (float64, bool) { return limit(int64(r.Limits.Connections)) })
}
