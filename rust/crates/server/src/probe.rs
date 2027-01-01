//! Lets tests look into a server and have it fail at certain points. A server only has it if the
//! environment variable `FUNDB_TEST_LISTEN` is set. test/README.md describes it.

use crate::http::{Answer, text};
use fundb_store::peers::Peers;
use fundb_store::{Database, Failure};
use hyper::{Method, StatusCode};
use std::fmt::Write;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

pub struct Probe {
    pub db: Database,
    pub peers: Option<Arc<Peers>>,
}

/// What the environment variables `FUNDB_TEST_...` say besides that. Without them it does nothing.
/// It returns whether the server may do something in the background.
pub fn prepare() -> bool {
    let is_on = |name| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if is_on("FUNDB_TEST_LONG") {
        fundb_fdb::EARLY_PAST.store(true, Relaxed);
    }
    if is_on("FUNDB_TEST_SMALL") {
        fundb_fdb::PAST_BITS.store(21, Relaxed);
        fundb_store::long::KEPT_PAST.store(5_000_000, Relaxed);
    }
    !is_on("FUNDB_TEST_IDLE")
}

/// The values of a query by their names.
struct Query(Vec<(String, String)>);

impl Query {
    fn read(text: &str) -> Query {
        let plain = |s: &str| {
            let (mut out, mut rest) = (vec![], s.as_bytes());
            while let [first, more @ ..] = rest {
                rest = more;
                let code = more.get(..2).and_then(|c| std::str::from_utf8(c).ok());
                let code = code.and_then(|c| u8::from_str_radix(c, 16).ok());
                out.push(match (first, code) {
                    (b'%', Some(c)) => {
                        rest = &more[2..];
                        c
                    }
                    (b'+', _) => b' ',
                    _ => *first,
                });
            }
            String::from_utf8_lossy(&out).into_owned()
        };
        let pairs = text.split('&').filter_map(|p| p.split_once('='));
        Query(pairs.map(|(k, v)| (plain(k), plain(v))).collect())
    }

    fn get(&self, name: &str) -> &str {
        let found = self.0.iter().find(|(k, _)| k == name);
        found.map_or("", |(_, v)| v)
    }
}

impl Probe {
    pub async fn answer(&self, method: &Method, path: &str, query: &str) -> Answer {
        let kind = "text/plain; charset=utf-8";
        match self
            .find(&format!("{method} {path}"), &Query::read(query))
            .await
        {
            Ok(t) => text(StatusCode::OK, kind, t + "\n"),
            Err(e) => text(StatusCode::BAD_REQUEST, kind, e + "\n"),
        }
    }

    async fn find(&self, what: &str, q: &Query) -> Result<String, String> {
        if !q.get("tenant").is_empty() {
            return Err("there are no tenants".into());
        }
        let wrong = |e: Failure| format!("{e:?}");
        match what {
            "GET /" => Ok("FunDB".into()),
            "GET /check" => self.check(q.get("schema"), q.get("table")).await,
            "GET /keys" => match q.get("of") {
                "past" => self.db.past_entries().await.map_err(wrong),
                "orphans" => self.db.orphans().await.map_err(wrong),
                "large" => self.db.large_keys().await.map_err(wrong),
                of => Err(format!("there are no keys of {of:?}")),
            }
            .map(|n| n.to_string()),
            "GET /peers" => Ok(self.peers.as_ref().map_or(0, |p| p.count()).to_string()),
            "GET /fault" => Ok(self.db.has_failed_large().to_string()),
            "POST /fault" => match q.get("at").strip_prefix("large.") {
                Some(at) => {
                    let after = q.get("after").parse().unwrap_or(0);
                    self.db.fail_large(Some(at), after);
                    Ok(String::new())
                }
                None => Err(format!("nothing can fail at {:?}", q.get("at"))),
            },
            "POST /leave" => {
                if let Some(p) = &self.peers {
                    p.vanish();
                }
                Ok(String::new())
            }
            _ => Err(format!("there is no {what}")),
        }
    }

    /// Has a line for each thing that is wrong in one table or all of a schema, after one with
    /// the number of rows and of tables whose rows are not counted.
    async fn check(&self, schema: &str, table: &str) -> Result<String, String> {
        let c = self.db.catalog().await.map_err(|e| format!("{e:?}"))?;
        let names: Vec<String> = match table {
            "" => {
                let tables = c.schemas.get(schema).map(|s| s.tables.keys());
                tables
                    .into_iter()
                    .flatten()
                    .map(|n| n.to_string())
                    .collect()
            }
            t => vec![t.into()],
        };
        let (mut rows, mut uncounted, mut lines) = (0, 0, String::new());
        for name in names {
            let found = match self.db.check_table((schema, &name)).await {
                Err(Failure::NoTable) if table.is_empty() => continue, // dropped since
                Err(e) => return Err(format!("table {name}: {e:?}")),
                Ok(found) => found,
            };
            rows += found.rows;
            uncounted += !found.counted as u64;
            for w in found.wrong {
                let _ = write!(lines, "\ntable {name}: {w}");
            }
        }
        Ok(format!("{rows} {uncounted}{lines}"))
    }
}
