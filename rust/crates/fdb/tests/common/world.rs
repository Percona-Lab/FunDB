//! Keys with a history and changes that are stored aside, as the store has them, beside a model of them.

use std::{
    collections::BTreeMap,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};

use fundb_fdb::{
    Database, Error, Has, History, Over, Past, Result, Transaction, old_value, past_key,
    past_key_at, past_part,
};
use tokio::sync::Mutex;

use crate::common::{Model, Random, clean, compare, database, join, space};

pub struct World {
    d: Database,
    p: Vec<u8>,
    now: Mutex<Now>,
}

struct Now {
    model: Model,
    /// The changes that are aside, and the version of their commit.
    aside: BTreeMap<Vec<u8>, i64>,
}

struct Old(Vec<u8>);

fn part(p: &[u8], n: i64) -> Vec<u8> {
    [p, b"h/", &n.to_be_bytes()].concat()
}

impl History for Old {
    fn base(&self) -> &[u8] {
        &self.0
    }

    fn covers(&self, suffix: &[u8]) -> Result<bool> {
        Ok(suffix.starts_with(b"d/") || suffix.starts_with(b"o/"))
    }

    fn part(&self, n: i64) -> Vec<u8> {
        part(&self.0, n)
    }

    fn check<'a>(
        &'a self,
        t: &'a Transaction,
        _: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Has>> + Send + 'a>> {
        Box::pin(async move {
            t.snapshot().get(&self.0).await?;
            let has: Has = Box::new(|suffix| {
                assert!(suffix.starts_with(b"d/") || suffix.starts_with(b"o/"));
                Ok(())
            });
            Ok(has)
        })
    }
}

impl World {
    pub fn new(name: &str) -> World {
        let now = Now {
            model: Model::new(),
            aside: BTreeMap::new(),
        };
        World {
            d: database(),
            p: space(name),
            now: Mutex::new(now),
        }
    }

    fn aside(&self) -> Arc<[Arc<Over>]> {
        // One that covers nothing, and the one
        let other = Over::new(join(&self.p, b"x/"), join(&self.p, b"y/"), |_| true);
        Arc::new([
            Arc::new(other),
            Arc::new(Over::new(
                join(&self.p, b"d/"),
                join(&self.p, b"o/"),
                |_| true,
            )),
        ])
    }

    /// Changes some keys in one of the ways that the store knows.
    async fn change(&self, r: &mut Random) -> Result<()> {
        let mut now = self.now.lock().await;
        let t = self.d.begin()?;
        let (data, aside) = (join(&self.p, b"d/"), join(&self.p, b"o/"));
        let history = part(&self.p, past_part(t.read_version().await?));
        let keep = async |kind: &[u8], k: &[u8]| -> Result<Option<Vec<u8>>> {
            let old = t
                .get(&[&self.p, kind, k].concat())
                .await?
                .map(|v| v.to_vec());
            t.set_past(
                &past_key(&history, &join(kind, k)),
                &old_value(old.as_deref()),
            );
            Ok(old)
        };
        if r.one_in(3) {
            // moves changes to their keys
            let keys: Vec<_> = now
                .aside
                .iter()
                .filter(|_| r.one_in(2))
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            for (k, version) in &keys {
                let (from, to) = (join(&aside, k), join(&data, k));
                let new = t.get(&from).await?.expect("nothing aside");
                let old = t.get(&to).await?;
                let mut stamp = [0; 10];
                stamp[..8].copy_from_slice(&version.to_be_bytes());
                let at = past_key_at(&part(&self.p, past_part(*version)), &join(b"d/", k), &stamp);
                t.set(&at, &old_value(old.as_deref()));
                match fundb_fdb::from_old_value(&new) {
                    Some(v) => t.set_quietly(&to, v),
                    None => t.clear_quietly(&to),
                }
                t.clear_quietly(&from);
            }
            t.commit().await?;
            for (k, _) in keys {
                now.aside.remove(&k);
            }
            return Ok(());
        }
        let sets_aside = r.one_in(2);
        let changes: Model = (0..r.below(12)).map(|_| (r.key(), r.value())).collect();
        let changes: Vec<_> = changes
            .into_iter()
            .map(|(k, v)| (k, (!r.one_in(3)).then_some(v)))
            .collect();
        for (k, v) in &changes {
            if sets_aside {
                keep(b"o/", k).await?;
                t.set(&join(&aside, k), &old_value(v.as_deref()));
                continue;
            }
            keep(b"d/", k).await?;
            if now.aside.contains_key(k) {
                keep(b"o/", k).await?;
                t.clear(&join(&aside, k));
            }
            match v {
                Some(v) => t.set(&join(&data, k), v),
                None => t.clear(&join(&data, k)),
            }
        }
        t.commit().await?;
        let version = t.committed_version()?;
        for (k, v) in changes {
            if sets_aside {
                now.aside.insert(k.clone(), version);
            } else {
                now.aside.remove(&k);
            }
            match v {
                Some(v) => now.model.insert(k, v),
                None => now.model.remove(&k),
            };
        }
        Ok(())
    }

    /// One transaction that reads until the end.
    async fn reader(&self, n: u64, lasts: bool, length: Duration) -> Result<()> {
        let mut r = Random::new(1000 + n);
        let end = Instant::now() + length;
        let what = format!("transaction {n}");
        let (t, mut model);
        {
            let now = self.now.lock().await;
            t = self.d.begin()?;
            if lasts {
                t.keep_version(Some(Arc::new(Past::new(Old(self.p.clone()), &self.d))));
            }
            t.set_over(self.aside());
            t.read_version().await?;
            model = now.model.clone();
        }
        let data = join(&self.p, b"d/");
        while Instant::now() < end {
            if r.one_in(4) {
                let (k, v) = (r.key(), r.value());
                let at = join(&data, &k);
                if r.one_in(3) {
                    t.clear(&at);
                    model.remove(&k);
                } else if r.one_in(2) {
                    t.set(&at, &v);
                    model.insert(k, v);
                } else {
                    t.put(&at[..].into(), Some(&v[..].into()));
                    model.insert(k, v);
                }
            }
            if lasts && r.one_in(300) && !t.is_detached() {
                t.detach().await?;
                assert!(t.is_detached() && t.commit().await.is_err());
                t.add_read_conflict_key(&data)?;
            }
            if r.one_in(5) {
                t.settle().await?;
            }
            compare(&mut r, &t, &data, &model, &what).await?;
            if r.one_in(8) {
                tokio::time::sleep(Duration::from_millis(r.below(20) as u64)).await;
            }
        }
        assert_eq!(t.is_kept(), lasts);
        t.cancel();
        crate::common::cancelled(t.get(&data).await);
        Ok(())
    }

    /// Changes that are aside go to their keys while a transaction is reading them, and the stages from
    /// which it reads end.
    #[allow(dead_code)]
    pub async fn moved_meanwhile(self, reverse: bool) {
        let (data, aside) = (join(&self.p, b"d/"), join(&self.p, b"o/"));
        let key = |i: usize| format!("{i:03}").into_bytes();
        let new = |i: usize| vec![b'n'; 1000 + i];
        let t = self.d.begin().unwrap();
        for i in 0..100 {
            t.set(&join(&data, &key(i)), b"old");
            t.set(&join(&aside, &key(i)), &new(i));
        }
        t.commit().await.unwrap();
        let t = self.d.begin().unwrap();
        t.keep_version(Some(Arc::new(Past::new(Old(self.p.clone()), &self.d))));
        t.set_over(self.aside());
        // All old values come at once, and the new ones do not.
        let o = fundb_fdb::RangeOptions {
            reverse,
            ..Default::default()
        };
        let mut rows = t.get_range(&data, &crate::common::end(&data), o);
        let first = rows.next().await.unwrap().unwrap().value.len();
        let m = self.d.begin().unwrap();
        for i in 0..100 {
            m.set_quietly(&join(&data, &key(i)), &new(i));
            m.clear_quietly(&join(&aside, &key(i)));
        }
        m.commit().await.unwrap();
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            t.get(&join(&data, &key(1))).await.unwrap();
        }
        let mut got = vec![first];
        while let Some(r) = rows.next().await.unwrap() {
            got.push(r.value.len());
        }
        let mut want: Vec<_> = (0..100).map(|i| 1000 + i).collect();
        if reverse {
            want.reverse();
        }
        assert_eq!(got, want);
        clean(&self.d, &self.p).await;
    }

    /// A limit that comes in several batches, of which changes that are aside remove most rows.
    #[allow(dead_code)]
    pub async fn limit_among_removed(self) {
        let (data, aside) = (join(&self.p, b"d/"), join(&self.p, b"o/"));
        let t = self.d.begin().unwrap();
        for i in 0..100 {
            let key = format!("{i:03}").into_bytes();
            t.set(&join(&data, &key), &[b'v'; 1000]);
            if i % 5 != 0 {
                t.set(&join(&aside, &key), &old_value(None));
            }
        }
        t.commit().await.unwrap();
        let (begin, end) = (join(&data, b""), crate::common::end(&data));
        for (reverse, limit) in [(false, 9), (true, 9), (false, 20), (true, 20), (false, 30)] {
            let t = self.d.begin().unwrap();
            t.set_over(self.aside());
            let o = fundb_fdb::RangeOptions {
                limit,
                reverse,
                ..Default::default()
            };
            let mut rows = t.get_range(&begin, &end, o);
            let mut got = vec![];
            while let Some(r) = rows.next().await.unwrap() {
                got.push(String::from_utf8(r.key[data.len()..].to_vec()).unwrap());
            }
            let mut want: Vec<_> = (0..100).step_by(5).map(|i| format!("{i:03}")).collect();
            if reverse {
                want.reverse();
            }
            want.truncate(limit);
            assert_eq!(got, want, "limit {limit}, reverse {reverse}");
        }
        clean(&self.d, &self.p).await;
    }

    /// Changes and reads at the same time.
    pub async fn run(
        self,
        readers: u64,
        length: impl Fn(u64) -> (bool, Duration),
        total: Duration,
    ) {
        let w = Arc::new(self);
        for n in 0..30 {
            w.change(&mut Random::new(5000 + n)).await.unwrap();
        }
        let changes = {
            let w = w.clone();
            tokio::spawn(async move {
                let (mut r, begun) = (Random::new(0), Instant::now());
                while begun.elapsed() < total {
                    match w.change(&mut r).await {
                        Ok(()) => {}
                        Err(e) if e.is_retryable() && !e.is_maybe_committed() => {}
                        Err(e) => panic!("{e}"),
                    }
                    tokio::time::sleep(Duration::from_millis(3)).await;
                }
            })
        };
        let mut all = Vec::new();
        for n in 0..readers {
            let (w, (lasts, length)) = (w.clone(), length(n));
            all.push(tokio::spawn(async move {
                let end = Instant::now() + total;
                let mut round = 0;
                while Instant::now() + length <= end || round == 0 {
                    match w.reader(n + 100 * round, lasts, length).await {
                        Ok(()) => {}
                        Err(e) if !lasts && e.code() == Some(Error::TOO_OLD) => {}
                        Err(e) => panic!("transaction {n}: {e}"),
                    }
                    round += 1;
                }
            }));
        }
        for t in all {
            t.await.unwrap();
        }
        changes.await.unwrap();
        clean(&w.d, &w.p).await;
        assert_eq!(w.d.meter().results(), 0, "results are still counted");
    }
}
