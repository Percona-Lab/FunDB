//! Metrics of FoundationDB, which has none for Prometheus itself. They come from its status
//! document, tell about the whole cluster and are the same on every server, so one server is
//! enough to ask.
//!
//! FoundationDB's counters are sums of what the processes counted that run now. Such a sum falls
//! when a process leaves, which Prometheus would take for a new start from 0. So these metrics
//! have the rates that FoundationDB measures itself.

use crate::metrics::{Page, Sample, label};
use serde_json::Value;

/// A metric with its samples.
struct Family {
    name: &'static str,
    help: &'static str,
    samples: Vec<Sample>,
}

/// Metrics in the order in which they were first added. All of them are gauges.
#[derive(Default)]
struct Families(Vec<Family>);

/// A part of the document. Parts are missing while something does not answer.
fn at<'v>(v: &'v Value, path: &str) -> &'v Value {
    path.split('.').fold(v, |v, name| &v[name])
}

fn text<'v>(v: &'v Value, path: &str) -> &'v str {
    at(v, path).as_str().unwrap_or_default()
}

/// A number or truth, or nothing if FoundationDB does not tell it.
fn number(v: &Value, path: &str) -> Option<f64> {
    let v = at(v, path);
    v.as_f64().or(v.as_bool().map(|b| b as u8 as f64))
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |l| l)
}

/// The parts of an object in the order of their names.
fn parts(v: &Value) -> Vec<(&str, &Value)> {
    let mut all: Vec<_> = v.as_object().into_iter().flatten().collect();
    all.sort_by_key(|p| p.0);
    all.into_iter().map(|(k, v)| (k.as_str(), v)).collect()
}

impl Families {
    fn add(&mut self, name: &'static str, help: &'static str, labels: String, value: f64) {
        let at = self.0.iter().position(|f| f.name == name);
        let at = at.unwrap_or_else(|| {
            let samples = vec![];
            self.0.push(Family {
                name,
                help,
                samples,
            });
            self.0.len() - 1
        });
        self.0[at].samples.push((labels, value));
    }

    /// Adds a number of the document if it is there.
    fn gauge(&mut self, name: &'static str, help: &'static str, labels: &str, v: &Value, p: &str) {
        if let Some(n) = number(v, p) {
            self.add(name, help, labels.into(), n);
        }
    }

    fn cluster(&mut self, status: &Value) {
        let c = &status["cluster"];
        let mode = text(c, "configuration.redundancy_mode");
        if !mode.is_empty() {
            let engine = text(c, "configuration.storage_engine");
            let labels = [label("redundancy", mode), label("storage_engine", engine)].join(",");
            self.add("info", "How the cluster is configured.", labels, 1.0);
        }
        let all = list(at(status, "client.coordinators.coordinators"));
        if !all.is_empty() {
            let reachable = all.iter().filter_map(|d| number(d, "reachable")).sum();
            let help = "Coordinators in the cluster file.";
            self.add("coordinators", help, String::new(), all.len() as f64);
            let help = "Coordinators that answer.";
            self.add("coordinators_reachable", help, String::new(), reachable);
        }
        let data = &c["data"];
        let help = "Whether there are as many copies of all data as there should be.";
        self.gauge("data_healthy", help, "", data, "state.healthy");
        let state = text(data, "state.name");
        if !state.is_empty() {
            let help = "What FoundationDB does with the copies.";
            self.add("data_state", help, label("state", state), 1.0);
        }
        let help = "Copies that the data with the fewest has.";
        let path = "state.min_replicas_remaining";
        self.gauge("data_min_replicas", help, "", data, path);
        for (what, path) in [
            ("data", "max_zone_failures_without_losing_data"),
            (
                "availability",
                "max_zone_failures_without_losing_availability",
            ),
        ] {
            let help = "Machines, or zones, that may fail without losing this.";
            let part = &c["fault_tolerance"];
            self.gauge(
                "failures_tolerated",
                help,
                &label("keeping", what),
                part,
                path,
            );
        }
        for (name, help, path) in [
            (
                "data_bytes",
                "Size of keys and values, one copy.",
                "total_kv_size_bytes",
            ),
            (
                "disk_used_bytes",
                "Space that all copies take.",
                "total_disk_used_bytes",
            ),
            (
                "shards",
                "Ranges of keys into which the data is divided.",
                "partitions_count",
            ),
        ] {
            self.gauge(name, help, "", data, path);
        }
        for (state, path) in [
            ("in flight", "moving_data.in_flight_bytes"),
            ("queued", "moving_data.in_queue_bytes"),
        ] {
            let help = "Data that is moved between storage servers.";
            self.gauge("moving_bytes", help, &label("state", state), data, path);
        }
        for (role, path) in [
            ("storage", "least_operating_space_bytes_storage_server"),
            ("log", "least_operating_space_bytes_log_server"),
        ] {
            let help = "Space that the server with the least has left, before FoundationDB slows \
                down writes.";
            self.gauge("least_free_bytes", help, &label("role", role), data, path);
        }
        self.workload(c);
    }

    fn workload(&mut self, c: &Value) {
        for (result, path) in [
            ("started", "transactions.started.hz"),
            ("committed", "transactions.committed.hz"),
            ("conflicted", "transactions.conflicted.hz"),
            ("rejected", "transactions.rejected_for_queued_too_long.hz"),
        ] {
            let help = "Transactions; those that only read do not count as committed.";
            let labels = label("result", result);
            self.gauge(
                "transactions_per_second",
                help,
                &labels,
                &c["workload"],
                path,
            );
        }
        for (name, help, kind, path) in [
            (
                "operations_per_second",
                "Reads, each of a key or a range, and changed keys.",
                "reads",
                "operations.reads.hz",
            ),
            (
                "operations_per_second",
                "",
                "writes",
                "operations.writes.hz",
            ),
            (
                "bytes_per_second",
                "Bytes that clients read and write.",
                "read",
                "bytes.read.hz",
            ),
            ("bytes_per_second", "", "written", "bytes.written.hz"),
        ] {
            self.gauge(name, help, &label("kind", kind), &c["workload"], path);
        }
        for (step, path) in [
            ("start", "latency_probe.transaction_start_seconds"),
            ("read", "latency_probe.read_seconds"),
            ("commit", "latency_probe.commit_seconds"),
        ] {
            let help = "How long a transaction of FoundationDB itself needed for this step.";
            self.gauge("probe_seconds", help, &label("step", step), c, path);
        }

        let qos = &c["qos"];
        let limit = text(qos, "performance_limited_by.name");
        if !limit.is_empty() {
            let help = "What limits the transactions; workload means that nothing does.";
            self.add("limited_by", help, label("reason", limit), 1.0);
        }
        let help = "Transactions that may start now.";
        let path = "transactions_per_second_limit";
        self.gauge("transactions_limit_per_second", help, "", qos, path);
        for (role, path) in [
            ("storage", "worst_queue_bytes_storage_server"),
            ("log", "worst_queue_bytes_log_server"),
        ] {
            let help = "The longest queue of a server: what it has only in memory, or for logs \
                what storage servers have yet to fetch.";
            self.gauge("worst_queue_bytes", help, &label("role", role), qos, path);
        }
        let help = "How far the slowest storage server is behind the logs.";
        let path = "worst_data_lag_storage_server.seconds";
        self.gauge("worst_data_lag_seconds", help, "", qos, path);
        let help = "The oldest change that a storage server has not written to disk; 5 seconds \
            are normal.";
        let path = "worst_durability_lag_storage_server.seconds";
        self.gauge("worst_durability_lag_seconds", help, "", qos, path);

        for (name, help, path) in [
            (
                "clients",
                "Clients that are connected, such as FunDB's servers.",
                "clients.count",
            ),
            (
                "degraded_processes",
                "Processes that others find slow.",
                "degraded_processes",
            ),
            (
                "generation",
                "Rises when the transaction system starts anew, such as after a failure.",
                "generation",
            ),
            (
                "cache_hit_ratio",
                "Pages that storage servers find in memory.",
                "page_cache.storage_hit_rate",
            ),
        ] {
            self.gauge(name, help, "", c, path);
        }
        if c.is_object() {
            let help = "Problems in the messages part of the status.";
            let n = list(&c["messages"]).len();
            self.add("messages", help, String::new(), n as f64);
        }
    }

    fn backups(&mut self, tags: &Value) {
        for (tag, b) in parts(tags) {
            let labels = label("tag", tag);
            for (name, help, path) in [
                ("backup_running", "Whether a backup runs.", "running_backup"),
                (
                    "backup_restorable",
                    "Whether the running backup can be restored already.",
                    "running_backup_is_restorable",
                ),
                (
                    "backup_lag_seconds",
                    "Age of the last state that can be restored.",
                    "last_restorable_seconds_behind",
                ),
            ] {
                self.gauge(name, help, &labels, b, path);
            }
        }
    }

    fn process(&mut self, p: &Value) {
        let address = label("process", text(p, "address"));
        let labels = format!("{address},{}", label("class", text(p, "class_type")));
        for (name, help, path) in [
            (
                "process_uptime_seconds",
                "Time since the process started.",
                "uptime_seconds",
            ),
            (
                "process_cpu_cores",
                "Processor cores in use; a process cannot use much more than 1.",
                "cpu.usage_cores",
            ),
            (
                "process_run_loop_busy_ratio",
                "Part of the time in which the main thread works.",
                "run_loop_busy",
            ),
            (
                "process_resident_memory_bytes",
                "Memory in use.",
                "memory.rss_bytes",
            ),
            (
                "process_memory_limit_bytes",
                "Memory at which the process ends itself.",
                "memory.limit_bytes",
            ),
            (
                "process_disk_busy_ratio",
                "Part of the time in which the disk of the process works, also for others.",
                "disk.busy",
            ),
            (
                "process_disk_free_bytes",
                "Free space of that disk.",
                "disk.free_bytes",
            ),
            (
                "process_disk_size_bytes",
                "Size of that disk.",
                "disk.total_bytes",
            ),
            (
                "process_excluded",
                "Whether the process is excluded.",
                "excluded",
            ),
        ] {
            self.gauge(name, help, &labels, p, path);
        }
        for r in list(&p["roles"]) {
            let role = text(r, "role");
            let id = format!("{address},{}", label("id", text(r, "id")));
            let labels = format!("{id},{}", label("role", role));
            self.add("role", "What the process does.", labels, 1.0);
            self.role(role, &id, r);
        }
    }

    fn role(&mut self, role: &str, id: &str, r: &Value) {
        match role {
            "storage" => {
                for (name, help, path) in [
                    (
                        "storage_queries_per_second",
                        "Reads that a storage server answers.",
                        "finished_queries.hz",
                    ),
                    (
                        "storage_read_bytes_per_second",
                        "Bytes that it reads for them.",
                        "bytes_queried.hz",
                    ),
                    (
                        "storage_written_bytes_per_second",
                        "Bytes that it is given to write.",
                        "mutation_bytes.hz",
                    ),
                    (
                        "storage_data_bytes",
                        "Size of its keys and values.",
                        "stored_bytes",
                    ),
                    (
                        "storage_data_lag_seconds",
                        "How far it is behind the logs.",
                        "data_lag.seconds",
                    ),
                    (
                        "storage_durability_lag_seconds",
                        "The oldest change that it has not written to disk; 5 seconds are normal.",
                        "durability_lag.seconds",
                    ),
                ] {
                    self.gauge(name, help, id, r, path);
                }
                let help = "Changes that it has only in memory.";
                self.queue("storage_queue_bytes", help, id, r);
                let help = "How long reads take in a storage server.";
                let of = &r["read_latency_statistics"];
                self.latency("storage_read_seconds", help, id, of);
            }
            "log" => {
                let help = "Changes that storage servers have not written to disk yet.";
                self.queue("log_queue_bytes", help, id, r);
                let help = "Size of the log's files.";
                let path = "queue_disk_used_bytes";
                self.gauge("log_disk_queue_bytes", help, id, r, path);
            }
            "grv_proxy" => {
                let help = "How long transactions wait for their version.";
                let of = at(r, "grv_latency_statistics.default");
                self.latency("start_seconds", help, id, of);
            }
            "commit_proxy" => {
                let of = &r["commit_latency_statistics"];
                self.latency("commit_seconds", "How long commits take.", id, of);
            }
            _ => {}
        }
    }

    fn queue(&mut self, name: &'static str, help: &'static str, labels: &str, r: &Value) {
        let of = |path| number(r, path);
        if let (Some(all), Some(done)) = (of("input_bytes.counter"), of("durable_bytes.counter")) {
            self.add(name, help, labels.into(), (all - done).max(0.0));
        }
    }

    /// Adds percentiles, which FoundationDB computes from a sample of the last minutes. They
    /// cannot be summed up, only compared.
    fn latency(&mut self, name: &'static str, help: &'static str, labels: &str, r: &Value) {
        if number(r, "count").unwrap_or(0.0) == 0.0 {
            return;
        }
        for (q, path) in [("0.5", "median"), ("0.99", "p99")] {
            let labels = format!("{labels},{}", label("quantile", q));
            self.gauge(name, help, &labels, r, path);
        }
    }
}

/// The metrics for a status document, or for none if FoundationDB does not answer.
pub fn page(status: Option<&Value>) -> Page {
    let status = status.unwrap_or(&Value::Null);
    let mut f = Families::default();
    let available = number(status, "client.database_status.available").unwrap_or(0.0);
    let help = "Whether transactions can commit.";
    f.add("database_available", help, String::new(), available);
    f.cluster(status);
    f.backups(at(status, "cluster.layers.backup.tags"));
    for (_, p) in parts(at(status, "cluster.processes")) {
        f.process(p);
    }
    let mut page = Page::default();
    for m in f.0 {
        let name = format!("foundationdb_{}", m.name);
        page.add(&name, "gauge", m.help, &m.samples);
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_the_status_has() {
        // Of a small cluster, shortened.
        let status = serde_json::from_str(include_str!("../tests/status.json")).unwrap();
        let got = page(Some(&status)).0;
        for line in [
            "database_available 1\n",
            "info{redundancy=\"single\",storage_engine=\"ssd-redwood-1\"} 1\n",
            "coordinators_reachable 1\n",
            "data_state{state=\"healthy\"} 1\n",
            "failures_tolerated{keeping=\"data\"} 0\n",
            "transactions_per_second{result=\"conflicted\"} ",
            "probe_seconds{step=\"commit\"} 0.00171232\n",
            "limited_by{reason=\"workload\"} 1\n",
            "backup_lag_seconds{tag=\"default\"} 12.5\n",
            "process_disk_busy_ratio{process=\"127.0.0.1:4500\",class=\"log\"} ",
            "log_queue_bytes{process=\"127.0.0.1:4500\",id=\"99ec2eb62f69e052\"} 205\n",
            "role{process=\"127.0.0.1:4500\",id=\"\",role=\"coordinator\"} 1\n",
            "storage_read_seconds{process=\"127.0.0.1:4503\",id=\"684d1a484b111aa2\",quantile=\"0.99\"} 0.00032501899999999996\n",
            "start_seconds{process=\"127.0.0.1:4508\",id=\"f6158248e6a9c7f9\",quantile=\"0.5\"} ",
            "messages 0\n",
            "commit_seconds{process=\"",
        ] {
            assert!(
                got.contains(&format!("\nfoundationdb_{line}")),
                "{line}: {got}"
            );
        }
        let types = "# TYPE foundationdb_transactions_per_second ";
        assert_eq!(got.matches(types).count(), 1);
        let none = page(None).0;
        assert!(
            none.ends_with("\nfoundationdb_database_available 0\n") && none.lines().count() == 3
        );
    }
}
