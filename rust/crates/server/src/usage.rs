//! Metrics about what accounts use.

use crate::metrics::{Instance, Page, label};
use fundb_store::catalog::TenantLimits;
use fundb_store::usage::Use;

/// The most accounts of an instance that metrics tell about.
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
    for (name, help, of) in USED {
        let all: Vec<_> = list.iter().map(|a| (a.0.clone(), of(&a.1))).collect();
        p.add(&format!("fundb_account_{name}"), "counter", help, &all);
    }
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
