//! The command line, which is that of the server in Go.

use std::collections::HashMap;
use std::time::Duration;

/// Names, whether they take a value, and what they are for. Nothing for those that this version
/// does not know yet: they are an error unless they ask for nothing.
const OPTIONS: [(&str, bool, &str); 34] = [
    (
        "listen",
        true,
        "address for MySQL clients; empty for none but -socket (default 127.0.0.1:3306)",
    ),
    (
        "socket",
        true,
        "path of a Unix socket for clients on this machine; tenants with a port have theirs next to \
         it, with the port at the end of the name",
    ),
    (
        "socket-mode",
        true,
        "permissions of the socket, in octal (default 0777)",
    ),
    ("cluster-file", true, "FoundationDB cluster file"),
    (
        "keyspace",
        true,
        "name that separates this instance's data in the cluster (default fundb)",
    ),
    ("user", true, "the administrator (default root)"),
    (
        "auth-plugin",
        true,
        "how new accounts log in: caching_sha2_password or mysql_native_password (default: as in \
         MySQL or MariaDB, whatever the compatibility mode says)",
    ),
    (
        "tls-cert",
        true,
        "PEM certificate for TLS; none for no TLS (default: one that the server makes itself at each \
         start and that clients cannot verify)",
    ),
    ("tls-key", true, "PEM key of the certificate"),
    (
        "fdb-client-threads",
        true,
        "FoundationDB client network threads; more than 1 needs -fdb-client-library",
    ),
    (
        "fdb-client-library",
        true,
        "path of libfdb_c, loaded once per client thread",
    ),
    (
        "memory",
        true,
        "bytes of memory for statements; one fails before the server needs more (default: 60% of \
         the machine's memory, or 80% of what is available at the start if that is less)",
    ),
    (
        "session-memory",
        true,
        "bytes of memory for the statement of one session (default: half of -memory)",
    ),
    ("version", false, "print the version of FunDB and end"),
    ("events", false, ""),
    ("load-directory", true, ""),
    (
        "require-secure-transport",
        false,
        "refuse clients that use neither TLS nor the socket; the same as SET GLOBAL \
         require_secure_transport = ON",
    ),
    ("debug-listen", true, ""),
    (
        "metrics-listen",
        true,
        "address for http://.../metrics and /metrics/foundationdb in the format of Prometheus; it \
         has no password (default off)",
    ),
    ("mcp-listen", true, ""),
    ("mcp-allow-writes", false, ""),
    (
        "reset-password",
        false,
        "give -user the password in FUNDB_PASSWORD and all it takes to log in",
    ),
    (
        "compatibility",
        true,
        "change the mode of the instance: mysql9.7, mysql8.0, mariadb; the same as SET GLOBAL \
         fundb_compatibility",
    ),
    ("spool-directory", true, ""),
    ("duckdb-library", true, ""),
    ("tenant-storage-hosts", true, ""),
    ("secret-file", true, ""),
    (
        "peer-listen",
        true,
        "address for other servers of the keyspace, with which this one then shares row locks \
         (default off)",
    ),
    (
        "peer-address",
        true,
        "address at which they reach this server, if it is not that of -peer-listen",
    ),
    (
        "tenants",
        true,
        "tenants of the keyspace to serve too: all, or names separated by commas (default none)",
    ),
    (
        "slow-log",
        true,
        "log statements that take longer than this, such as 500ms; the same as SET GLOBAL \
         slow_query_log = ON and long_query_time (default off)",
    ),
    ("transaction-memory", true, ""),
    ("help", false, "show this text"),
    ("h", false, ""),
];

/// Options that are taken although they have no effect yet, as nothing would be wrong.
const WITHOUT_EFFECT: [&str; 4] = [
    "events",
    "load-directory",
    "spool-directory",
    "duckdb-library",
];

#[derive(Debug, Default, PartialEq)]
pub struct Options(HashMap<&'static str, String>);

pub fn usage() -> String {
    let mut text = "Usage: fundb [flags]\n\nThe account -user has the password in the environment \
        variable FUNDB_PASSWORD.\n\n"
        .to_string();
    for (name, _, what) in OPTIONS.iter().filter(|o| !o.2.is_empty()) {
        text += &format!("  -{name}\n    \t{what}\n");
    }
    text
}

impl Options {
    /// Reads options as Go's library does: `-name value`, `-name=value`, with one or two dashes.
    pub fn read(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
        let mut out = HashMap::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let bare = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'));
            let bare = bare.ok_or_else(|| format!("{arg} is no flag"))?;
            let (name, value) = match bare.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (bare, None),
            };
            let known = OPTIONS.iter().find(|o| o.0 == name);
            let (name, takes, what) = *known.ok_or_else(|| format!("unknown flag -{name}"))?;
            let value = match value {
                Some(v) => v,
                None if takes => args
                    .next()
                    .ok_or_else(|| format!("-{name} needs a value"))?,
                None => "true".into(),
            };
            let nothing = value.is_empty() || value == "false" || value == "0";
            if what.is_empty() && name != "h" && !nothing && !WITHOUT_EFFECT.contains(&name) {
                let text = format!("this version of FunDB doesn't yet support -{name}");
                // The tests start servers with all that most of them do not need.
                if std::env::var_os("FUNDB_TEST_LISTEN").is_none() {
                    return Err(text);
                }
                eprintln!("{text}");
            }
            out.insert(name, value);
        }
        Ok(Options(out))
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn is_on(&self, name: &str) -> bool {
        matches!(self.get(name), Some("true" | "1"))
    }

    pub fn number(&self, name: &str) -> Result<Option<i64>, String> {
        let Some(v) = self.get(name) else {
            return Ok(None);
        };
        v.parse()
            .map(Some)
            .map_err(|_| format!("-{name}: {v} is no number"))
    }

    /// A time such as 1m30s or 500ms.
    pub fn time(&self, name: &str) -> Result<Option<Duration>, String> {
        let read = |v: &str| {
            let (mut sum, mut rest) = (0.0, v);
            while !rest.is_empty() && rest != "0" {
                let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
                let n: f64 = rest[..end].parse().ok()?;
                rest = &rest[end..];
                let units = [("ms", 1e-3), ("us", 1e-6), ("ns", 1e-9)];
                let more = [("h", 3600.0), ("m", 60.0), ("s", 1.0)];
                let all = units.into_iter().chain(more);
                let (unit, seconds) = all.into_iter().find(|u| rest.starts_with(u.0))?;
                rest = &rest[unit.len()..];
                sum += n * seconds;
            }
            Duration::try_from_secs_f64(sum).ok()
        };
        let Some(v) = self.get(name) else {
            return Ok(None);
        };
        let none = || format!("-{name}: {v} is no time such as 500ms");
        read(v).map(Some).ok_or_else(none)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Result<Options, String> {
        Options::read(s.split_whitespace().map(String::from))
    }

    #[test]
    fn reads() {
        let o = read("-listen :1 --keyspace=a=b -version -events=false").unwrap();
        assert_eq!(o.get("listen"), Some(":1"));
        assert_eq!(o.get("keyspace"), Some("a=b"));
        assert!(o.is_on("version") && !o.is_on("events"));
        let o = read("-slow-log 1m1.5s").unwrap();
        assert_eq!(o.time("slow-log"), Ok(Some(Duration::from_millis(61500))));
        assert!(read("-slow-log 5x").unwrap().time("slow-log").is_err());
        for bad in ["x", "-nothing", "-listen", "-mcp-listen :1"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
