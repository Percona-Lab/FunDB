use std::sync::{Arc, Mutex, OnceLock};

use smallvec::SmallVec;

use crate::{
    Transaction,
    error::Result,
    ffi, join, lock, moved,
    range::{RangeOptions, Source, Tray},
    set_after,
    transaction::{Inner, Manner, Reply, now},
    value::{Builder, Value, from_old_value, present_value},
};

/// Layers let a transaction see the keys of another prefix as they were at some point below its own
/// ones. What it writes goes to its own prefix. A key is looked for in this order:
///
/// - `own` and the key,
/// - `gone` and the key, whose presence tells that it was removed,
/// - the history of each epoch from `epoch` to the newest one, and the key: it has the value from before
///   the first change during that epoch, see [`old_value`](crate::old_value),
/// - `base` and the key.
///
/// That is about keys that the rules cover. Others are only the own ones.
pub struct Layers {
    pub own: Vec<u8>,
    pub gone: Vec<u8>,
    pub base: Vec<u8>,
    pub epoch: i64,
    /// A key from whose value the rules learn the newest epoch.
    pub record: Vec<u8>,
    rules: Box<dyn LayerRules>,
    last: Mutex<Option<(Option<Vec<u8>>, Below)>>,
}

pub trait LayerRules: Send + Sync {
    /// Gets a key without its prefix, or where a range of them begins, and returns `None` if the layers
    /// do not cover it. `Some(true)` tells that the value is the sum of the numbers in all layers.
    fn covers(&self, suffix: &[u8]) -> Option<bool>;
    /// Returns the prefix of the history of an epoch.
    fn history(&self, epoch: i64) -> Vec<u8>;
    /// Returns the newest epoch, or `None` if the own keys are complete and nothing below them counts any
    /// more, see [`Transaction::adopt`]. It fails if the history is not there any more.
    fn newest(&self, record: Option<&[u8]>) -> Result<Option<i64>>;
}

/// The prefixes to read below the own ones, if there are any.
type Below = Result<Option<Arc<[Vec<u8>]>>>;

impl Layers {
    pub fn new(
        own: Vec<u8>,
        gone: Vec<u8>,
        base: Vec<u8>,
        epoch: i64,
        record: Vec<u8>,
        rules: impl LayerRules + 'static,
    ) -> Layers {
        Layers {
            own,
            gone,
            base,
            epoch,
            record,
            rules: Box::new(rules),
            last: Mutex::new(None),
        }
    }

    fn below(&self, record: Option<&[u8]>) -> Below {
        let mut last = lock(&self.last);
        if let Some((r, b)) = &*last
            && r.as_deref() == record
        {
            return b.clone();
        }
        let b = self.rules.newest(record).map(|newest| {
            let histories = (self.epoch..=newest?).map(|n| self.rules.history(n));
            Some(histories.chain([self.base.clone()]).collect())
        });
        *last = Some((record.map(<[u8]>::to_vec), b.clone()));
        b
    }
}

/// What a transaction knows about its layers.
pub(crate) struct Under {
    pub(crate) layers: Arc<Layers>,
    /// The record as of the version that the transaction reads, until it is there.
    record: tokio::sync::Mutex<Reply<Option<Value>>>,
    known: OnceLock<Below>,
}

impl Under {
    pub(crate) fn new(layers: Arc<Layers>, record: Reply<Option<Value>>) -> Under {
        Under {
            layers,
            record: tokio::sync::Mutex::new(record),
            known: OnceLock::new(),
        }
    }

    /// Returns the key without the prefix if layers cover it, and whether the value is a sum.
    pub(crate) fn suffix<'a>(&self, key: &'a [u8]) -> Option<(&'a [u8], bool)> {
        let suffix = key.strip_prefix(&self.layers.own[..])?;
        Some((suffix, self.layers.rules.covers(suffix)?))
    }

    fn learn(&self, r: Result<Option<Value>>) -> Below {
        self.known
            .get_or_init(|| self.layers.below(r?.as_deref()))
            .clone()
    }

    /// Returns what is below if that is known by now.
    pub(crate) fn known(&self) -> Option<Below> {
        if let Some(b) = self.known.get() {
            return Some(b.clone());
        }
        let mut r = self.record.try_lock().ok()?;
        // Another one may have been faster.
        if let Some(b) = self.known.get() {
            return Some(b.clone());
        }
        now(&mut *r).map(|r| self.learn(r))
    }

    pub(crate) async fn below(&self) -> Below {
        if let Some(b) = self.known.get() {
            return b.clone();
        }
        let mut r = self.record.lock().await;
        if let Some(b) = self.known.get() {
            return b.clone();
        }
        let r = (&mut *r).await;
        self.learn(r)
    }

    /// Returns the range of the base for one that layers cover.
    pub(crate) fn base_range(&self, begin: &[u8], end: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        let (from, _) = self.suffix(begin)?;
        let l = &self.layers;
        Some((join(&l.base, from), moved(end, &l.own, &l.base)))
    }

    /// Keeps the mark of a removed key right when the key is written or removed.
    pub(crate) fn note(&self, t: &Inner, key: &[u8], clears: bool) {
        let Some((suffix, sums)) = self.suffix(key) else {
            return;
        };
        let gone = join(&self.layers.gone, suffix);
        if clears || sums {
            t.set(&gone, &[]);
        } else {
            t.clear(&gone);
        }
    }
}

/// Reads a key that layers cover.
pub(crate) fn get(
    t: &Arc<Inner>,
    u: &Arc<Under>,
    suffix: &[u8],
    sums: bool,
    how: Manner,
) -> Reply<Option<Value>> {
    match u.known() {
        Some(below) => read(t, u, below, suffix, sums, how),
        None => {
            let (t, u, suffix) = (t.clone(), u.clone(), suffix.to_vec());
            Reply::boxed(async move {
                let below = u.below().await;
                read(&t, &u, below, &suffix, sums, how).await
            })
        }
    }
}

fn read(
    t: &Arc<Inner>,
    u: &Under,
    below: Below,
    suffix: &[u8],
    sums: bool,
    how: Manner,
) -> Reply<Option<Value>> {
    let ask = |prefix: &[u8], how| t.read(&join(prefix, suffix), how);
    let below = match below {
        Err(e) => return Reply::ready(Err(e)),
        Ok(None) => return ask(&u.layers.own, how).into(),
        Ok(Some(b)) => b,
    };
    let own = ask(&u.layers.own, how);
    let how = how.max(Manner::Loose);
    let gone = ask(&u.layers.gone, how);
    let below: SmallVec<[_; 4]> = below.iter().map(|p| ask(p, how)).collect();
    Reply::boxed(async move {
        let own = own.await?;
        if own.is_some() && !sums {
            return Ok(own);
        }
        let gone = gone.await?;
        if gone.is_some() && !sums {
            return Ok(None);
        }
        let mut values: SmallVec<[Option<Value>; 4]> = SmallVec::new();
        for r in below {
            values.push(r.await?);
        }
        if sums {
            let all: SmallVec<[Option<&[u8]>; 6]> = [own.as_deref(), gone.as_deref()]
                .into_iter()
                .chain(values.iter().map(Option::as_deref))
                .collect();
            return Ok(sum(&all).map(|n| n.to_vec().into()));
        }
        let base = values.pop().flatten();
        Ok(match values.into_iter().flatten().next() {
            Some(v) => present_value(v),
            None => base,
        })
    })
}

/// Adds the numbers of all layers, without those below if the key was removed.
fn sum(values: &[Option<&[u8]>]) -> Option<[u8; 8]> {
    let gone = values[1].is_some();
    let used = values
        .iter()
        .enumerate()
        .filter(|(i, _)| *i == 0 || *i > 1 && !gone);
    let numbers = used.filter_map(|(_, v)| Some(u64::from_le_bytes((*v)?.try_into().ok()?)));
    numbers.reduce(u64::wrapping_add).map(u64::to_le_bytes)
}

/// Gives f the value of a key from those in the layers, if there is one: the own one, the mark that it
/// was removed, those in the history, and the one in the base.
fn resolve<R>(values: &[Option<&[u8]>], sums: bool, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
    if sums {
        return sum(values).map(|n| f(&n));
    }
    if values[0].is_some() || values[1].is_some() {
        return values[0].map(f);
    }
    let (base, history) = values[2..].split_last()?;
    match history.iter().flatten().next() {
        Some(v) => from_old_value(v).map(f),
        None => base.map(f),
    }
}

/// About how many bytes the batches have that come from several sources.
pub(crate) const MERGED_BYTES: usize = 64 << 10;

/// Reads a range from all layers.
pub(crate) struct Merged {
    t: Arc<Inner>,
    under: Arc<Under>,
    sums: bool,
    o: RangeOptions,
    sources: Vec<Source>,
    has: Vec<bool>, // whether the source has the key
    key: Vec<u8>,   // without a prefix
    stale: bool,    // the key was used
    left: usize,    // how many rows to return
    out: Builder,
    pub(crate) tray: Tray,
    failed: Option<crate::Error>,
}

/// Starts to read a range that layers cover, or returns `None` if only the own keys count.
#[allow(clippy::too_many_arguments)]
pub(crate) fn merge(
    t: &Arc<Inner>,
    u: &Arc<Under>,
    below: Below,
    begin: &[u8],
    end: &[u8],
    sums: bool,
    o: RangeOptions,
    how: Manner,
) -> Option<Merged> {
    let (below, failed) = match below {
        Ok(None) => return None,
        Ok(Some(b)) => (Some(b), None),
        Err(e) => (None, Some(e)),
    };
    let n = u.layers.own.len();
    let from = begin.get(n..).unwrap_or_default();
    let source = |prefix: &[u8], how| {
        Source::new(
            t,
            prefix.len(),
            join(prefix, from),
            moved(end, &u.layers.own, prefix),
            &o,
            how,
        )
    };
    let mut sources = Vec::new();
    if let Some(b) = below {
        sources.push(source(&u.layers.own, how));
        sources.push(source(&u.layers.gone, how.max(Manner::Loose)));
        sources.extend(b.iter().map(|p| source(p, how.max(Manner::Loose))));
    }
    Some(Merged {
        t: t.clone(),
        under: u.clone(),
        sums,
        o,
        has: vec![false; sources.len()],
        sources,
        key: Vec::new(),
        stale: false,
        left: if o.limit == 0 { usize::MAX } else { o.limit },
        out: Builder::default(),
        tray: Tray::default(),
        failed,
    })
}

impl Merged {
    /// Finds the next key and which sources have it, or returns false at the end. If it is dropped, it
    /// can be called again.
    async fn step(&mut self) -> Result<bool> {
        if std::mem::take(&mut self.stale) {
            for (s, has) in self.sources.iter_mut().zip(&self.has) {
                s.tray.at += usize::from(*has);
            }
        }
        for s in &mut self.sources {
            s.fill(&self.t, &self.o, self.o.limit == 0).await?;
        }
        let heads = || {
            self.sources
                .iter()
                .map(|s| s.tray.head().map(|r| &r.key[s.prefix..]))
        };
        let Some(key) = (if self.o.reverse {
            heads().flatten().max()
        } else {
            heads().flatten().min()
        }) else {
            return Ok(false);
        };
        for (has, head) in self.has.iter_mut().zip(heads()) {
            *has = head == Some(key);
        }
        self.key.clear();
        self.key.extend_from_slice(key);
        self.stale = true;
        Ok(true)
    }

    /// Returns what each layer has of the key.
    fn values(&self) -> SmallVec<[Option<&[u8]>; 8]> {
        let values = self.sources.iter().zip(&self.has);
        values
            .map(|(s, has)| {
                if *has {
                    s.tray.head().map(|r| r.value)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Tells whether the next step may have to wait.
    fn waits(&self) -> bool {
        let used =
            |(s, has): (&Source, &bool)| self.stale && *has && s.tray.at + 1 >= s.tray.batch.len();
        self.sources
            .iter()
            .zip(&self.has)
            .any(|x| used(x) || x.0.waits())
    }

    /// Gets rows into the tray, or returns false at the end. If it is dropped, it can be called again.
    pub(crate) async fn fill(&mut self) -> Result<bool> {
        if self.tray.has() {
            return Ok(true);
        }
        self.tray = Tray::default();
        while self.failed.is_none() && self.left > 0 {
            if !self.out.is_empty() && (self.out.size() >= MERGED_BYTES || self.waits()) {
                break;
            }
            match self.step().await {
                Ok(true) => {}
                Ok(false) => {
                    self.left = 0;
                    break;
                }
                Err(e) => {
                    self.failed = Some(e);
                    break;
                }
            }
            let mut out = std::mem::take(&mut self.out);
            let added = resolve(&self.values(), self.sums, |v| {
                out.push(&self.under.layers.own, &self.key, v)
            });
            self.out = out;
            self.left -= usize::from(added.is_some());
        }
        if self.out.is_empty() {
            return self.failed.clone().map_or(Ok(false), Err);
        }
        let b = self
            .out
            .finish(|n| self.t.charge(n))
            .inspect_err(|e| self.failed = Some(e.clone()))?;
        self.tray.put(b);
        Ok(true)
    }
}

impl Transaction {
    /// Copies keys of a range from the layers below to the own ones, until `size` bytes or many keys were
    /// read. It returns where to go on, `None` if that was all, and how many bytes it has copied.
    ///
    /// Nobody notices but whoever changes the same keys: then the commit fails. Others do not fail
    /// because of what is written here, as they see the same as before.
    pub async fn adopt(
        &self,
        begin: &[u8],
        end: &[u8],
        size: usize,
    ) -> Result<(Option<Vec<u8>>, usize)> {
        const MOST: usize = 20_000;
        let t = &self.0;
        let Some(u) = t.view().under else {
            return Ok((None, 0));
        };
        let Some((_, sums)) = u.suffix(begin) else {
            return Ok((None, 0));
        };
        // Only the keys that get copied may cause a conflict, see below.
        let below = u.below().await;
        let Some(mut m) = merge(
            t,
            &u,
            below,
            begin,
            end,
            sums,
            RangeOptions::all(),
            Manner::Loose,
        ) else {
            return Ok((None, 0));
        };
        if let Some(e) = m.failed {
            return Err(e);
        }
        let (mut writes, mut next, mut read, mut copied) = (Vec::new(), None, 0, 0);
        for _ in 0..MOST {
            if read >= size {
                break;
            }
            if !m.step().await? {
                next = None;
                break;
            }
            let to = next.get_or_insert_with(Vec::new);
            set_after(to, &join(&u.layers.own, &m.key));
            let mut values = m.values();
            read += values
                .iter()
                .map(|v| m.key.len() + v.map_or(0, <[u8]>::len))
                .sum::<usize>();
            if values[1].is_some() || !sums && values[0].is_some() {
                continue;
            }
            values[0] = None;
            if let Some(v) = resolve(&values, sums, <[u8]>::to_vec) {
                copied += u.layers.own.len() + m.key.len() + v.len();
                writes.push((m.key.clone(), v));
            }
        }
        for (key, value) in writes {
            let (own, gone) = (join(&u.layers.own, &key), join(&u.layers.gone, &key));
            if sums {
                // Adding to the own number conflicts with nothing.
                self.add_read_conflict_key(&gone)?;
                t.set(&gone, &[]);
                t.quietly(&own, Some(&value), Some(ffi::MUTATION_ADD));
            } else {
                self.add_read_conflict_key(&own)?;
                t.quietly(&own, Some(&value), None);
            }
        }
        Ok((next, copied))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved() {
        let get = |v: &[Option<&[u8]>], sums| resolve(v, sums, <[u8]>::to_vec);
        assert_eq!(
            get(&[Some(b"a"), None, Some(b"b"), Some(b"c")], false),
            Some(b"a".to_vec())
        );
        assert_eq!(get(&[None, Some(b""), Some(b"b"), Some(b"c")], false), None);
        assert_eq!(
            get(&[None, None, Some(b"\0b"), Some(b"c")], false),
            Some(b"b".to_vec())
        );
        assert_eq!(get(&[None, None, Some(b""), Some(b"c")], false), None);
        assert_eq!(
            get(&[None, None, None, Some(b"c")], false),
            Some(b"c".to_vec())
        );
        assert_eq!(get(&[None, None, None], false), None);
        let n = |n: u64| n.to_le_bytes().to_vec();
        assert_eq!(
            get(&[Some(&n(u64::MAX)), None, None, Some(&n(3))], true),
            Some(n(2))
        );
        assert_eq!(
            get(&[Some(&n(1)), Some(b""), Some(&n(5)), Some(&n(3))], true),
            Some(n(1))
        );
        assert_eq!(get(&[None, None, None, Some(b"short")], true), None);
    }
}
