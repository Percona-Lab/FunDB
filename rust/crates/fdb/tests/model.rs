//! Random operations beside a model.

mod common;

use std::sync::Arc;

use common::{Model, Random, clean, compare, database, end, join, space};
use fundb_fdb::{Error, LayerRules, Layers, Result, Transaction, old_value};

fn write(r: &mut Random, t: &Transaction, p: &[u8], m: &mut Model) {
    let (k, v) = (r.key(), r.value());
    let at = join(p, &k);
    match r.below(8) {
        0 => {
            let to = r.key();
            if k <= to {
                t.clear_range(&at, &join(p, &to));
                m.retain(|x, _| *x < k || *x >= to);
            }
        }
        1 | 2 => {
            t.clear(&at);
            m.remove(&k);
        }
        3 => {
            t.put(&at[..].into(), Some(&v[..].into()));
            m.insert(k, v);
        }
        _ => {
            t.set(&at, &v);
            m.insert(k, v);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain() {
    let mut tasks = Vec::new();
    for n in 0..8 {
        tasks.push(tokio::spawn(async move {
            let (d, p, mut r) = (database(), space("plain"), Random::new(n));
            let mut model = Model::new();
            let t = d.begin().unwrap();
            for round in 0..60 {
                let t = if round % 3 == 0 {
                    d.begin().unwrap()
                } else {
                    t.clone()
                };
                let mut m = model.clone();
                for _ in 0..r.below(20) {
                    if r.one_in(2) {
                        write(&mut r, &t, &p, &mut m);
                    } else {
                        compare(&mut r, &t, &p, &m, "plain").await.unwrap();
                    }
                }
                match r.below(4) {
                    // what was written is gone
                    0 => {}
                    1 => {
                        // somebody else is faster
                        t.add_read_conflict_key(&join(&p, b"zz")).unwrap();
                        t.read_version().await.unwrap();
                        t.set(&join(&p, b"zy"), b"");
                        let o = d.begin().unwrap();
                        o.clear(&join(&p, b"zz"));
                        o.commit().await.unwrap();
                        let e = t.commit().await.unwrap_err();
                        assert!(e.is(Error::NOT_COMMITTED));
                    }
                    _ => {
                        t.commit().await.unwrap();
                        model = m;
                    }
                }
                if round % 3 > 0 {
                    t.on_error(&Error::Code(Error::NOT_COMMITTED))
                        .await
                        .unwrap(); // starts over
                }
            }
            clean(&d, &p).await;
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
}

/// A parent with a history, and a branch of it.
struct Rules(Vec<u8>);

fn history(p: &[u8], epoch: i64) -> Vec<u8> {
    [p, b"h/", &epoch.to_be_bytes()].concat()
}

impl LayerRules for Rules {
    fn covers(&self, suffix: &[u8]) -> Option<bool> {
        match suffix.first() {
            Some(b'n') => Some(false),
            Some(b's') => Some(true),
            _ => None,
        }
    }

    fn history(&self, epoch: i64) -> Vec<u8> {
        history(&self.0, epoch)
    }

    fn newest(&self, record: Option<&[u8]>) -> Result<Option<i64>> {
        match record {
            None => Err(Error::other(std::io::Error::other("there is no branch"))),
            Some(b"alone") => Ok(None),
            Some(r) => Ok(Some(i64::from_be_bytes(r.try_into().unwrap()))),
        }
    }
}

fn number(v: Option<&Vec<u8>>) -> u64 {
    v.map_or(0, |v| u64::from_le_bytes(v[..].try_into().unwrap()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn layers() {
    let tasks: Vec<_> = (0..10).map(|n| tokio::spawn(branch(n))).collect();
    for t in tasks {
        t.await.unwrap();
    }
}

async fn branch(n: u64) {
    let (d, p, mut r) = (database(), space("layers"), Random::new(100 + n));
    let at = |s: &str| join(&p, s.as_bytes());
    let (base, record) = (at("b/"), at("r"));
    let (base_n, base_s) = (at("b/n"), at("b/s"));
    // The parent
    let (mut normal, mut sums) = (Model::new(), Model::new());
    let t = d.begin().unwrap();
    for _ in 0..200 {
        write(&mut r, &t, &base_n, &mut normal);
        let (k, n) = (r.key(), r.below(1000).to_le_bytes().to_vec());
        t.set(&join(&base_s, &k), &n);
        sums.insert(k, n);
    }
    let mut epoch = 5;
    t.set(&record, &i64::to_be_bytes(epoch));
    t.commit().await.unwrap();
    let mut parent = normal.clone();
    let counted: Vec<_> = sums.keys().cloned().collect();

    let none = Layers::new(
        at("c/"),
        at("g/"),
        base.clone(),
        5,
        at("none"),
        Rules(p.clone()),
    );
    let t = d.begin().unwrap();
    t.set_layers(Some(&Arc::new(none)));
    assert_eq!(
        t.get(&at("c/n")).await.unwrap_err().to_string(),
        "there is no branch"
    );
    let all = t
        .get_range(&at("c/n"), &at("c/o"), Default::default())
        .collect()
        .await;
    assert_eq!(all.unwrap_err().to_string(), "there is no branch");

    let l = Arc::new(Layers::new(
        at("c/"),
        at("g/"),
        base.clone(),
        5,
        record.clone(),
        Rules(p.clone()),
    ));
    let mut own = Model::new();
    let (own_n, own_s, own_u) = (at("c/n"), at("c/s"), at("c/u"));
    let mut adopting = true;
    for round in 0..120 {
        // The parent changes, and keeps what the branch needs.
        if round % 2 == 0 {
            let t = d.begin().unwrap();
            if r.one_in(5) && adopting {
                epoch += 1;
                t.set(&record, &i64::to_be_bytes(epoch));
            }
            for _ in 0..r.below(10) {
                let k = r.key();
                let old = join(&history(&p, epoch), &join(b"n", &k));
                if adopting && t.get(&old).await.unwrap().is_none() {
                    t.set(&old, &old_value(parent.get(&k).map(|v| &v[..])));
                }
                let to = join(&base_n, &k);
                if r.one_in(3) {
                    t.clear(&to);
                    parent.remove(&k);
                } else {
                    let v = r.value();
                    t.set(&to, &v);
                    parent.insert(k, v);
                }
                let (k, n) = (&counted[r.below(counted.len())], r.below(100) as u64);
                t.add(&join(&base_s, k), &n.to_le_bytes());
                if adopting {
                    t.add(
                        &join(&history(&p, epoch), &join(b"s", k)),
                        &n.wrapping_neg().to_le_bytes(),
                    );
                }
            }
            t.commit().await.unwrap();
        }
        // So does the branch.
        let t = d.begin().unwrap();
        t.set_layers(Some(&l));
        if r.one_in(2) {
            t.settle().await.unwrap();
        }
        let (mut m, mut s, mut u) = (normal.clone(), sums.clone(), own.clone());
        for _ in 0..r.below(20) {
            match r.below(8) {
                0 => {
                    let (k, v) = (r.key(), r.value());
                    t.set(&join(&own_n, &k), &v);
                    m.insert(k, v);
                }
                1 => {
                    let k = r.key();
                    t.clear(&join(&own_n, &k));
                    m.remove(&k);
                }
                2 => {
                    let (k, n) = (r.key(), r.below(100) as u64);
                    let to = join(&own_s, &k);
                    match r.below(4) {
                        0 => {
                            t.clear(&to);
                            s.remove(&k);
                        }
                        1 => {
                            t.set(&to, &n.to_le_bytes());
                            s.insert(k, n.to_le_bytes().to_vec());
                        }
                        _ => {
                            t.add(&to, &n.to_le_bytes());
                            let sum = number(s.get(&k)).wrapping_add(n);
                            s.insert(k, sum.to_le_bytes().to_vec());
                        }
                    }
                }
                3 => write(&mut r, &t, &own_u, &mut u),
                4 => compare(&mut r, &t, &own_s, &s, "sums").await.unwrap(),
                5 => compare(&mut r, &t, &own_u, &u, "own keys").await.unwrap(),
                _ => compare(&mut r, &t, &own_n, &m, "branch").await.unwrap(),
            }
        }
        t.snapshot()
            .estimated_size(&own_n, &at("c/o"))
            .await
            .unwrap();
        let points = t
            .snapshot()
            .split_points(&own_n, &at("c/o"), 1000)
            .await
            .unwrap();
        assert!(
            points.is_sorted() && points[0] == own_n && *points.last().unwrap() == at("c/o"),
            "{points:?}"
        );
        if r.one_in(3) {
            continue; // what was written is gone
        }
        t.commit().await.unwrap();
        (normal, sums, own) = (m, s, u);
        if round < 60 || !adopting {
            continue;
        }
        let done = r.one_in(10);
        for class in [&own_n, &own_s] {
            let mut next = Some(class.clone());
            while let Some(from) = next {
                let t = d.begin().unwrap();
                t.set_layers(Some(&l));
                let mut to = class.clone();
                *to.last_mut().unwrap() += 1;
                let (n, _) = t.adopt(&from, &to, r.below(3000) + 1).await.unwrap();
                t.commit().await.unwrap();
                next = if done { n } else { None };
            }
        }
        if done {
            // Nothing below counts any more.
            let t = d.begin().unwrap();
            t.set(&record, b"alone");
            t.commit().await.unwrap();
            adopting = false;
        }
    }
    let t = d.begin().unwrap();
    assert!(
        !t.get_range(&p, &end(&p), Default::default())
            .collect()
            .await
            .unwrap()
            .is_empty()
    );
    clean(&d, &p).await;
}
