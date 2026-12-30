package server

import (
	"encoding/json"
	"maps"
	"net/http"
	"slices"

	"github.com/Percona-Lab/FunDB/internal/store"
)

// ClusterMetrics answers HTTP requests for metrics of FoundationDB, which has none for
// Prometheus itself. They come from its status document, tell about the whole cluster
// and are the same on every server, so one server is enough to ask.
//
// FoundationDB's counters are sums of what the processes counted that run now. Such a
// sum falls when a process leaves, which Prometheus would take for a new start
// from 0. So these metrics have the rates that FoundationDB measures itself.
type ClusterMetrics struct {
	DB *store.DB

	status recent[document]
}

// document is a part of FoundationDB's status.
type document map[string]any

func (d document) at(path ...string) any {
	var v any = map[string]any(d)
	for _, name := range path {
		m, _ := v.(map[string]any)
		v = m[name] // nil if there is none
	}
	return v
}

func (d document) part(path ...string) document {
	m, _ := d.at(path...).(map[string]any)
	return m
}

func (d document) list(path ...string) (parts []document) {
	l, _ := d.at(path...).([]any)
	for _, v := range l {
		if m, is := v.(map[string]any); is {
			parts = append(parts, m)
		}
	}
	return parts
}

func (d document) text(path ...string) string {
	s, _ := d.at(path...).(string)
	return s
}

// number returns a number or truth, and false if FoundationDB does not tell it. Parts
// of the status are missing while something does not answer.
func (d document) number(path ...string) (float64, bool) {
	switch v := d.at(path...).(type) {
	case float64:
		return v, true
	case bool:
		if v {
			return 1, true
		}
		return 0, true
	}
	return 0, false
}

// family is a metric with its samples.
type family struct {
	name, kind, help string
	samples          []sample
}

// families keeps metrics in the order in which they were first added.
type families struct {
	list []*family
	byN  map[string]*family
}

func (f *families) add(name, kind, help, labels string, value float64) {
	m := f.byN[name]
	if m == nil {
		m = &family{name: name, kind: kind, help: help}
		f.byN[name], f.list = m, append(f.list, m)
	}
	m.samples = append(m.samples, sample{labels, value})
}

// gauge adds a number of the document if it is there.
func (f *families) gauge(name, help, labels string, d document, path ...string) {
	if v, has := d.number(path...); has {
		f.add(name, "gauge", help, labels, v)
	}
}

func (x *ClusterMetrics) ServeHTTP(w http.ResponseWriter, _ *http.Request) {
	p := prints(w)
	status, _, answered := x.status.get(func() (d document, err error) {
		b, err := x.DB.ClusterStatus()
		if err != nil {
			return nil, err
		}
		return d, json.Unmarshal(b, &d)
	})
	if !answered {
		status = nil
	}
	for _, f := range clusterFamilies(status) {
		p.print("foundationdb_"+f.name, f.kind, f.help, f.samples...)
	}
}

func clusterFamilies(status document) []*family {
	f := &families{byN: map[string]*family{}}
	available, _ := status.number("client", "database_status", "available")
	f.add("database_available", "gauge", "Whether transactions can commit.", "", available)
	c := status.part("cluster")
	f.cluster(status, c)
	f.backups(c.part("layers", "backup"))
	processes := c.part("processes")
	for _, id := range slices.Sorted(maps.Keys(processes)) {
		f.process(processes.part(id))
	}
	return f.list
}

func (f *families) cluster(status, c document) {
	if v := c.text("configuration", "redundancy_mode"); v != "" {
		f.add("info", "gauge", "How the cluster is configured.",
			label("redundancy", v)+","+label("storage_engine", c.text("configuration", "storage_engine")), 1)
	}
	if list := status.list("client", "coordinators", "coordinators"); len(list) > 0 {
		reachable := 0.0
		for _, d := range list {
			n, _ := d.number("reachable")
			reachable += n
		}
		f.add("coordinators", "gauge", "Coordinators in the cluster file.", "", float64(len(list)))
		f.add("coordinators_reachable", "gauge", "Coordinators that answer.", "", reachable)
	}
	data := c.part("data")
	f.gauge("data_healthy", "Whether there are as many copies of all data as there should be.", "", data, "state", "healthy")
	if v := data.text("state", "name"); v != "" {
		f.add("data_state", "gauge", "What FoundationDB does with the copies.", label("state", v), 1)
	}
	f.gauge("data_min_replicas", "Copies that the data with the fewest has.", "", data, "state", "min_replicas_remaining")
	const failures = "Machines, or zones, that may fail without losing this."
	f.gauge("failures_tolerated", failures, label("keeping", "data"), c, "fault_tolerance", "max_zone_failures_without_losing_data")
	f.gauge("failures_tolerated", failures, label("keeping", "availability"), c, "fault_tolerance", "max_zone_failures_without_losing_availability")
	f.gauge("data_bytes", "Size of keys and values, one copy.", "", data, "total_kv_size_bytes")
	f.gauge("disk_used_bytes", "Space that all copies take.", "", data, "total_disk_used_bytes")
	f.gauge("shards", "Ranges of keys into which the data is divided.", "", data, "partitions_count")
	const moving = "Data that is moved between storage servers."
	f.gauge("moving_bytes", moving, label("state", "in flight"), data, "moving_data", "in_flight_bytes")
	f.gauge("moving_bytes", moving, label("state", "queued"), data, "moving_data", "in_queue_bytes")
	const space = "Space that the server with the least has left, before FoundationDB slows down writes."
	f.gauge("least_free_bytes", space, label("role", "storage"), data, "least_operating_space_bytes_storage_server")
	f.gauge("least_free_bytes", space, label("role", "log"), data, "least_operating_space_bytes_log_server")

	for _, kind := range []string{"started", "committed", "conflicted"} {
		f.gauge("transactions_per_second", "Transactions; those that only read do not count as committed.", label("result", kind), c, "workload", "transactions", kind, "hz")
	}
	f.gauge("transactions_per_second", "", label("result", "rejected"), c, "workload", "transactions", "rejected_for_queued_too_long", "hz")
	for _, kind := range []string{"reads", "writes"} {
		f.gauge("operations_per_second", "Reads, each of a key or a range, and changed keys.", label("kind", kind), c, "workload", "operations", kind, "hz")
	}
	for _, kind := range []string{"read", "written"} {
		f.gauge("bytes_per_second", "Bytes that clients read and write.", label("kind", kind), c, "workload", "bytes", kind, "hz")
	}
	const probe = "How long a transaction of FoundationDB itself needed for this step."
	f.gauge("probe_seconds", probe, label("step", "start"), c, "latency_probe", "transaction_start_seconds")
	f.gauge("probe_seconds", probe, label("step", "read"), c, "latency_probe", "read_seconds")
	f.gauge("probe_seconds", probe, label("step", "commit"), c, "latency_probe", "commit_seconds")

	qos := c.part("qos")
	if v := qos.text("performance_limited_by", "name"); v != "" {
		f.add("limited_by", "gauge", "What limits the transactions; workload means that nothing does.", label("reason", v), 1)
	}
	f.gauge("transactions_limit_per_second", "Transactions that may start now.", "", qos, "transactions_per_second_limit")
	const queue = "The longest queue of a server: what it has only in memory, or for logs what storage servers have yet to fetch."
	f.gauge("worst_queue_bytes", queue, label("role", "storage"), qos, "worst_queue_bytes_storage_server")
	f.gauge("worst_queue_bytes", queue, label("role", "log"), qos, "worst_queue_bytes_log_server")
	f.gauge("worst_data_lag_seconds", "How far the slowest storage server is behind the logs.", "", qos, "worst_data_lag_storage_server", "seconds")
	f.gauge("worst_durability_lag_seconds", "The oldest change that a storage server has not written to disk; 5 seconds are normal.", "", qos, "worst_durability_lag_storage_server", "seconds")

	f.gauge("clients", "Clients that are connected, such as FunDB's servers.", "", c, "clients", "count")
	f.gauge("degraded_processes", "Processes that others find slow.", "", c, "degraded_processes")
	f.gauge("generation", "Rises when the transaction system starts anew, such as after a failure.", "", c, "generation")
	f.gauge("cache_hit_ratio", "Pages that storage servers find in memory.", "", c, "page_cache", "storage_hit_rate")
	if c != nil {
		f.add("messages", "gauge", "Problems in the messages part of the status.", "", float64(len(c.list("messages"))))
	}
}

func (f *families) backups(b document) {
	tags := b.part("tags")
	for _, tag := range slices.Sorted(maps.Keys(tags)) {
		labels := label("tag", tag)
		f.gauge("backup_running", "Whether a backup runs.", labels, tags, tag, "running_backup")
		f.gauge("backup_restorable", "Whether the running backup can be restored already.", labels, tags, tag, "running_backup_is_restorable")
		f.gauge("backup_lag_seconds", "Age of the last state that can be restored.", labels, tags, tag, "last_restorable_seconds_behind")
	}
}

func (f *families) process(p document) {
	address := label("process", p.text("address"))
	labels := address + "," + label("class", p.text("class_type"))
	f.gauge("process_uptime_seconds", "Time since the process started.", labels, p, "uptime_seconds")
	f.gauge("process_cpu_cores", "Processor cores in use; a process cannot use much more than 1.", labels, p, "cpu", "usage_cores")
	f.gauge("process_run_loop_busy_ratio", "Part of the time in which the main thread works.", labels, p, "run_loop_busy")
	f.gauge("process_resident_memory_bytes", "Memory in use.", labels, p, "memory", "rss_bytes")
	f.gauge("process_memory_limit_bytes", "Memory at which the process ends itself.", labels, p, "memory", "limit_bytes")
	f.gauge("process_disk_busy_ratio", "Part of the time in which the disk of the process works, also for others.", labels, p, "disk", "busy")
	f.gauge("process_disk_free_bytes", "Free space of that disk.", labels, p, "disk", "free_bytes")
	f.gauge("process_disk_size_bytes", "Size of that disk.", labels, p, "disk", "total_bytes")
	f.gauge("process_excluded", "Whether the process is excluded.", labels, p, "excluded")
	const roles = "What the process does."
	for _, r := range p.list("roles") {
		role := r.text("role")
		id := address + "," + label("id", r.text("id"))
		f.add("role", "gauge", roles, id+","+label("role", role), 1)
		switch role {
		case "storage":
			f.gauge("storage_queries_per_second", "Reads that a storage server answers.", id, r, "finished_queries", "hz")
			f.gauge("storage_read_bytes_per_second", "Bytes that it reads for them.", id, r, "bytes_queried", "hz")
			f.gauge("storage_written_bytes_per_second", "Bytes that it is given to write.", id, r, "mutation_bytes", "hz")
			f.gauge("storage_data_bytes", "Size of its keys and values.", id, r, "stored_bytes")
			f.gauge("storage_data_lag_seconds", "How far it is behind the logs.", id, r, "data_lag", "seconds")
			f.gauge("storage_durability_lag_seconds", "The oldest change that it has not written to disk; 5 seconds are normal.", id, r, "durability_lag", "seconds")
			f.queue("storage_queue_bytes", "Changes that it has only in memory.", id, r)
			f.latency("storage_read_seconds", "How long reads take in a storage server.", id, r, "read_latency_statistics")
		case "log":
			f.queue("log_queue_bytes", "Changes that storage servers have not written to disk yet.", id, r)
			f.gauge("log_disk_queue_bytes", "Size of the log's files.", id, r, "queue_disk_used_bytes")
		case "grv_proxy":
			f.latency("start_seconds", "How long transactions wait for their version.", id, r, "grv_latency_statistics", "default")
		case "commit_proxy":
			f.latency("commit_seconds", "How long commits take.", id, r, "commit_latency_statistics")
		}
	}
}

func (f *families) queue(name, help, labels string, r document) {
	in, has := r.number("input_bytes", "counter")
	done, too := r.number("durable_bytes", "counter")
	if has && too {
		f.add(name, "gauge", help, labels, max(in-done, 0))
	}
}

// latency adds percentiles, which FoundationDB computes from a sample of the last
// minutes. They cannot be summed up, only compared.
func (f *families) latency(name, help, labels string, r document, path ...string) {
	r = r.part(path...)
	if n, _ := r.number("count"); n == 0 {
		return
	}
	for _, q := range [][2]string{{"0.5", "median"}, {"0.99", "p99"}} {
		f.gauge(name, help, labels+","+label("quantile", q[0]), r, q[1])
	}
}
