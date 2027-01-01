//! Metrics about what accounts and tenants use.

use crate::metrics::{Instance, Page, label};
use fundb_mysql::tenants::Known;
use fundb_store::catalog::TenantLimits;
use fundb_store::usage::Use;

/// The most accounts of an instance, and the most tenants, that metrics tell about.
const MOST: usize = 1000;

/// A name, a text and a number.
type Used = (&'static str, &'static str, fn(&Use) -> f64);

/// What metrics tell about somebody's use.
const USED: [Used; 8] = [
    ("request_units_total", "Request units used.", |u| {
        u.units() as f64 / 1e3
    }),
    ("statements_total", "Statements from clients.", |u| {
        u.statements as f64
    }),
    (
        "read_requests_total",
        "Requests to FoundationDB for reading.",
        |u| u.requests as f64,
    ),
    ("rows_read_total", "Rows read.", |u| u.rows as f64),
    ("read_bytes_total", "Bytes read.", |u| u.read as f64),
    (
        "write_transactions_total",
        "Transactions that wrote something.",
        |u| u.commits as f64,
    ),
    (
        "written_bytes_total",
        "Bytes written, with keys and indexes.",
        |u| u.written as f64,
    ),
    (
        "throttled_seconds_total",
        "Time that statements waited because the request units were used up.",
        |u| u.waited as f64 / 1e6,
    ),
];

/// Tells what these have used.
fn used(p: &mut Page, kind: &str, list: &[(String, Use)]) {
    for (name, help, of) in USED {
        let all: Vec<_> = list.iter().map(|(l, u)| (l.clone(), of(u))).collect();
        p.add(&format!("fundb_{kind}_{name}"), "counter", help, &all);
    }
}

/// Tells about accounts that have logged in here, and only what they did on this server.
pub fn accounts(p: &mut Page, all: &[Instance]) {
    let mut list = vec![];
    for (of, server) in all {
        for (name, m) in server.meters.all().into_iter().take(MOST) {
            let labels = [
                &of[..],
                &label("user", &name.user),
                &label("host", &name.host),
            ];
            list.push((labels.join(","), m.used(), m.limits(), m.clients()));
        }
    }
    let all: Vec<_> = list.iter().map(|a| (a.0.clone(), a.1)).collect();
    used(p, "account", &all);
    let clients: Vec<_> = list.iter().map(|a| (a.0.clone(), a.3 as f64)).collect();
    let help = "Clients of the account that are connected to this server.";
    p.add("fundb_account_connections", "gauge", help, &clients);
    let mut limit = |name, help, of: fn(&TenantLimits) -> i64| {
        let all = list.iter().filter(|a| of(&a.2) > 0);
        let all: Vec<_> = all.map(|a| (a.0.clone(), of(&a.2) as f64)).collect();
        p.add(name, "gauge", help, &all);
    };
    let help = "The limit of connections to all servers.";
    limit("fundb_account_max_connections", help, |l| l.connections);
    let help = "Request units earned per second, on all servers.";
    limit("fundb_account_max_request_units", help, |l| l.units);
}

/// A metric that not all tenants have.
type Gauge = (&'static str, &'static str, fn(&Known) -> Option<i64>);

const GAUGES: [Gauge; 9] = [
    ("active", "Whether the tenant is served.", |k| {
        Some(k.tenant.is_active() as i64)
    }),
    ("storage_bytes", "Bytes stored, one copy of them.", |k| {
        Some(k.size)
    }),
    ("connections", "Clients that are connected.", |k| {
        Some(k.report.clients)
    }),
    ("servers", "Servers with such clients.", |k| {
        Some(k.report.servers)
    }),
    ("saved_request_units", "Request units saved up.", |k| {
        (k.tenant.limits.units > 0).then_some(k.report.saved)
    }),
    (
        "max_saved_request_units",
        "How many can be saved up.",
        |k| limit(k.tenant.limits.most_saved()),
    ),
    (
        "max_request_units",
        "Request units earned per second.",
        |k| limit(k.tenant.limits.units),
    ),
    ("max_storage_bytes", "The limit of storage.", |k| {
        limit(k.tenant.limits.storage)
    }),
    ("max_connections", "The limit of connections.", |k| {
        limit(k.tenant.limits.connections)
    }),
];

fn limit(n: i64) -> Option<i64> {
    (n > 0).then_some(n)
}

/// Tells about all tenants, and what they did on all servers.
pub fn tenants(p: &mut Page, all: &[Known]) {
    let all = all.iter().filter(|k| !k.tenant.is_dropped()).take(MOST);
    let all: Vec<_> = all.map(|k| (label("tenant", &k.tenant.name), k)).collect();
    let uses: Vec<_> = all
        .iter()
        .map(|(l, k)| (l.clone(), k.report.used))
        .collect();
    used(p, "tenant", &uses);
    for (name, help, of) in GAUGES {
        let all = all
            .iter()
            .filter_map(|(l, k)| Some((l.clone(), of(k)? as f64)));
        let all: Vec<_> = all.collect();
        p.add(&format!("fundb_tenant_{name}"), "gauge", help, &all);
    }
}
