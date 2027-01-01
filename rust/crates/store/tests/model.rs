//! Random statements compared with a model in memory. Several sessions work on the same table at
//! the same time. Each has keys of its own, so it knows what it has to find there, but they
//! compete for the values of a unique index.

mod common {
    pub mod sql;
}

use common::sql::*;
use fundb_store::{Database, Failure, Level, LockMode};
use std::collections::BTreeMap;

/// The columns besides the key: v, u, n.
type Rest = (String, Option<i64>, i64);
type Model = BTreeMap<i64, Rest>;

const SPACE: i64 = 1000;

struct Player {
    s: Session,
    r: Random,
    /// The first of its keys.
    base: i64,
    now: Model,
    /// As of the last commit, and of the savepoints.
    before: Model,
    savepoints: Vec<Model>,
    counts: [usize; 4],
    /// Column u has a unique index.
    unique: bool,
}

impl Player {
    fn key(&mut self) -> i64 {
        self.base + self.r.below(30) as i64
    }

    /// Texts that stay in the row, that are long, and that are stored apart.
    fn text(&mut self) -> String {
        let n = [0, 3, 3, 3, 30, 150, 3000, 9000, 40_000][self.r.below(9)];
        let c = (b'a' + self.r.below(26) as u8) as char;
        // It does not compress well, as far as that matters.
        (0..n)
            .map(|i| {
                if i % 7 == 0 {
                    c
                } else {
                    (b'a' + self.r.below(26) as u8) as char
                }
            })
            .collect()
    }

    /// Nothing, a value of its own, or one that others want too.
    fn unique(&mut self, own: bool) -> Option<i64> {
        match self.r.below(4) {
            0 => None,
            1 if !own => Some(-1 - self.r.below(20) as i64),
            _ => Some(self.base + self.r.below(40) as i64),
        }
    }

    fn taken(&self, k: i64, u: Option<i64>) -> bool {
        self.unique && u.is_some() && self.now.iter().any(|(&other, r)| other != k && r.1 == u)
    }

    async fn write(&mut self, sql: &str, after: Option<Model>) -> Result<(), Failure> {
        // Without a model for it, it has to fail.
        match (self.s.run(sql).await, after) {
            (Ok(_), Some(m)) => self.now = m,
            (Ok(_), None) => panic!("no duplicate: {}", short(sql)),
            (Err(e @ Failure::Duplicate(_)), after) => {
                // Another session can have the value.
                assert!(
                    after.is_none() || sql.contains(" -"),
                    "{e:?} {}",
                    short(sql)
                );
                self.counts[2] += 1;
            }
            (Err(e), _) => return Err(e),
        }
        Ok(())
    }

    async fn step(&mut self) -> Result<(), Failure> {
        let show = |u: Option<i64>| u.map_or("NULL".to_string(), |u| u.to_string());
        match self.r.below(15) {
            0..=2 => {
                let mut m = Some(self.now.clone());
                let mut rows = vec![];
                for _ in 0..1 + self.r.below(3) {
                    let (k, v, u, n) = (
                        self.key(),
                        self.text(),
                        self.unique(false),
                        self.r.below(9) as i64,
                    );
                    rows.push(format!("({k}, '{v}', {}, {n})", show(u)));
                    m = m.filter(|m| {
                        !m.contains_key(&k)
                            && !(self.unique && u.is_some() && m.values().any(|r| r.1 == u))
                    });
                    if let Some(m) = &mut m {
                        m.insert(k, (v, u, n));
                    }
                }
                self.write(&format!("INSERT INTO m VALUES {}", rows.join(",")), m)
                    .await?;
            }
            3 => {
                let (k, v, u) = (self.key(), self.text(), self.unique(true));
                let mut m = self.now.clone();
                if !m.contains_key(&k) && !self.taken(k, u) {
                    m.insert(k, (v.clone(), u, 1));
                }
                let q = format!("INSERT IGNORE INTO m VALUES ({k}, '{v}', {}, 1)", show(u));
                self.write(&q, Some(m)).await?;
            }
            4 => {
                let mut m = self.now.clone();
                let mut rows = vec![];
                for _ in 0..1 + self.r.below(2) {
                    let (k, v, u) = (self.key(), self.text(), self.unique(true));
                    m.retain(|&other, r| other != k && (!self.unique || u.is_none() || r.1 != u));
                    m.insert(k, (v.clone(), u, 2));
                    rows.push(format!("({k}, '{v}', {}, 2)", show(u)));
                }
                self.write(
                    &format!("REPLACE INTO m VALUES {}", rows.join(",")),
                    Some(m),
                )
                .await?;
            }
            5 => {
                let k = self.key();
                let mut m = self.now.clone();
                let r = m.entry(k).or_insert(("new".into(), None, -1));
                r.2 += 1;
                let q = format!(
                    "INSERT INTO m VALUES ({k}, 'new', NULL, 0) ON DUPLICATE KEY UPDATE n=n+1"
                );
                self.write(&q, Some(m)).await?;
            }
            6 => {
                // Another key, of a row that may not be there.
                let (from, to) = (self.key(), self.key());
                let mut m = Some(self.now.clone());
                if let Some(row) = self.now.get(&from)
                    && from != to
                {
                    m = m.filter(|m| !m.contains_key(&to));
                    if let Some(m) = &mut m {
                        m.remove(&from);
                        m.insert(to, row.clone());
                    }
                }
                self.write(&format!("UPDATE m SET k={to} WHERE k={from}"), m)
                    .await?;
            }
            7 => {
                let (k, u) = (self.key(), self.unique(false));
                let mut m = Some(self.now.clone());
                if self.now.contains_key(&k) {
                    m = m.filter(|_| !self.taken(k, u));
                    if let Some(r) = m.as_mut().and_then(|m| m.get_mut(&k)) {
                        r.1 = u;
                    }
                }
                self.write(
                    &format!(
                        "UPDATE m SET n=n, u={} WHERE k={k}",
                        show(u).replace('-', " -")
                    ),
                    m,
                )
                .await?;
            }
            8 => {
                let (a, b, v) = (self.key(), self.key(), self.text());
                let (a, b) = (a.min(b), a.max(b).min(a.min(b) + 4));
                let mut m = self.now.clone();
                for r in m.range_mut(a..=b) {
                    (r.1.0, r.1.2) = (v.clone(), r.1.2 * 2);
                }
                let q = format!("UPDATE m SET v='{v}', n=n*2 WHERE k BETWEEN {a} AND {b}");
                self.write(&q, Some(m)).await?;
            }
            9 => {
                let (k, n) = (self.key(), self.r.below(9) as i64);
                let mut m = self.now.clone();
                m.retain(|&x, r| !(x >= k && x < self.base + 30 && r.2 == n));
                let q = format!(
                    "DELETE FROM m WHERE n={n} AND k>={k} AND k<{}",
                    self.base + 30
                );
                self.write(&q, Some(m)).await?;
            }
            10..=12 if self.s.open => {
                if self.savepoints.is_empty() || self.r.below(2) == 0 {
                    self.s
                        .ok(&format!("SAVEPOINT s{}", self.savepoints.len()))
                        .await;
                    self.savepoints.push(self.now.clone());
                } else {
                    let n = self.r.below(self.savepoints.len());
                    self.s.run(&format!("ROLLBACK TO s{n}")).await?;
                    self.now = self.savepoints[n].clone();
                    self.savepoints.truncate(n + 1);
                    self.counts[3] += 1;
                }
            }
            _ => self.read().await?,
        }
        Ok(())
    }

    /// Reads its rows in one of several ways.
    async fn read(&mut self) -> Result<(), Failure> {
        let (a, b) = (self.key(), self.key());
        let (low, high) = (a.min(b), a.max(b));
        let how = ["", "", " FOR UPDATE", " FOR SHARE"][self.r.below(4)];
        let (by, down) = (self.r.below(3), self.r.below(2) == 1);
        let mut want: Vec<(i64, &Rest)> =
            self.now.range(low..=high).map(|(k, r)| (*k, r)).collect();
        let (mut q, n) = match by {
            0 => (
                format!("SELECT k, v, u, n FROM m WHERE k BETWEEN {low} AND {high}"),
                4,
            ),
            1 => (
                format!("SELECT k, n FROM m WHERE n>=3 AND k BETWEEN {low} AND {high}"),
                2,
            ),
            _ => (
                format!("SELECT k, u FROM m WHERE u>={low} AND u<={high} AND k>0"),
                0,
            ),
        };
        q += if down {
            " ORDER BY k DESC"
        } else {
            " ORDER BY k"
        };
        if by == 2 {
            want = self.now.iter().map(|(k, r)| (*k, r)).collect();
            want.retain(|(_, r)| r.1.is_some_and(|u| u >= low && u <= high));
        } else if by == 1 {
            want.retain(|(_, r)| r.2 >= 3);
        }
        if down {
            want.reverse();
        }
        let limit = [0, 0, 1, 3][self.r.below(4)];
        if limit > 0 {
            q += &format!(" LIMIT {limit}");
            want.truncate(limit);
        }
        q += how;
        let Answer::Rows(got) = self.s.run(&q).await? else {
            panic!()
        };
        let u = |r: &Rest| r.1.map_or("NULL".into(), |u| u.to_string());
        let want = want.iter().map(|(k, r)| match n {
            4 => format!("{k} {} {} {}", r.0, u(r), r.2),
            2 => format!("{k} {}", r.2),
            _ => format!("{k} {}", u(r)),
        });
        let want = want.collect::<Vec<_>>().join("; ");
        let got = show_rows(&got);
        assert!(
            got == want,
            "{q}\n got {}\nwant {}",
            short(&got),
            short(&want)
        );
        self.counts[0] += 1;
        Ok(())
    }

    async fn play(mut self, steps: usize) -> [usize; 4] {
        for _ in 0..steps {
            if !self.s.open && self.r.below(4) > 0 {
                self.s.begin().await.unwrap();
                self.savepoints.clear();
            }
            let mut done = self.step().await;
            if self.s.open && done.is_ok() {
                match self.r.below(12) {
                    0 | 1 => done = self.s.commit().await,
                    2 => {
                        self.s.rollback();
                        self.now = self.before.clone();
                    }
                    _ => continue,
                }
            }
            if let Err(e) = done {
                // Values of the unique index can lead to deadlocks.
                let e = error_text(&e);
                assert!(e == "1213" || e == "1020", "{e}");
                self.s.rollback();
                self.now = self.before.clone();
                self.counts[1] += 1;
            }
            if !self.s.open {
                self.before = self.now.clone();
            }
        }
        self.s.rollback();
        self.now = self.before.clone();
        self.s.level = Level::RepeatableRead;
        for _ in 0..5 {
            self.read().await.unwrap();
        }
        self.counts
    }
}

fn short(s: &str) -> String {
    s.split(' ')
        .map(|w| if w.len() > 60 { &w[..60] } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn run(
    db: &Database,
    sql: &str,
    level: Level,
    mode: LockMode,
    pinned: bool,
    seed: u64,
) -> [usize; 4] {
    Session::new(db).ok(sql).await;
    let mut tasks = vec![];
    for i in 0..4 {
        let mut s = Session::new(db).with_mode(mode);
        (s.level, s.settings.pinned) = (level, pinned);
        let p = Player {
            s,
            r: Random::new(seed * 10 + i),
            base: (i as i64 + 1) * SPACE,
            now: Model::new(),
            before: Model::new(),
            savepoints: vec![],
            counts: [0; 4],
            unique: sql.contains("UNIQUE"),
        };
        tasks.push(tokio::spawn(p.play(300)));
    }
    let mut all = [0; 4];
    for t in tasks {
        let counts = t.await.unwrap();
        all.iter_mut().zip(counts).for_each(|(a, c)| *a += c);
    }
    check(db, "m").await;
    assert!(db.locks().is_empty());
    assert_eq!(db.noted(), 0);
    all
}

const WHOLE: &str = "CREATE TABLE m (k INT PRIMARY KEY, v TEXT, u INT, n INT NOT NULL, UNIQUE (u), KEY (n), KEY (v(20)))";
const PARTS: &str = "CREATE TABLE m (k INT PRIMARY KEY, v TEXT, u INT, n INT NOT NULL, KEY (u), KEY (n, k)) PARTITION BY HASH(k) PARTITIONS 3";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn like_the_model() {
    use Level::*;
    let mut seed = 0;
    for level in [ReadCommitted, RepeatableRead, Serializable] {
        for mode in [LockMode::Local, LockMode::Optimistic] {
            for pinned in [false, true] {
                if pinned && level != RepeatableRead {
                    continue;
                }
                seed += 1;
                let counts = run(&database("model"), WHOLE, level, mode, pinned, seed).await;
                println!(
                    "{level:?} {mode:?} {pinned}: {counts:?} reads, conflicts, duplicates, undone"
                );
            }
        }
    }
}

/// The unique index has to have the key then, so there are no duplicates of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partitions_like_the_model() {
    for (i, level) in [Level::ReadCommitted, Level::RepeatableRead]
        .into_iter()
        .enumerate()
    {
        let (db, seed) = (database("parts"), 50 + i as u64);
        let counts = run(&db, PARTS, level, LockMode::Local, false, seed).await;
        println!("{level:?}: {counts:?} reads, conflicts, duplicates, undone");
    }
}
