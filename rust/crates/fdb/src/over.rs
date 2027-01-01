use std::{cmp::Ordering, sync::Arc};

use crate::{
    error::{Error, Result},
    join,
    layers::MERGED_BYTES,
    moved, past,
    range::{Plain, RangeOptions, Tray},
    set_after,
    transaction::{Inner, Manner, Reply, View},
    value::{Builder, Value, from_old_value, present_value},
};

/// Changes that count although the keys themselves still have their old values: the new value of a key,
/// or that it is gone, is at `prefix` and the key without `base`, in the format of
/// [`old_value`](crate::old_value). Who writes a key removes what is there.
///
/// Whoever moves such a change to its key leaves no history of that. So a key must not be read at an
/// earlier version than what is at `prefix`: between them, it could have been moved, and would be in
/// neither place. This matters as soon as a [`Past`](crate::Past) goes from stage to stage.
pub struct Over {
    pub base: Vec<u8>,
    pub prefix: Vec<u8>,
    covers: Covers,
}

impl std::fmt::Debug for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Over({})", self.prefix.escape_ascii())
    }
}

type Covers = Box<dyn Fn(&[u8]) -> bool + Send + Sync>;

impl Over {
    /// `covers` gets a key without `base`, or where a range of them begins.
    pub fn new(
        base: Vec<u8>,
        prefix: Vec<u8>,
        covers: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
    ) -> Over {
        Over {
            base,
            prefix,
            covers: Box::new(covers),
        }
    }

    /// Returns where it has a key, or `None` if it does not cover it.
    pub fn key(&self, key: &[u8]) -> Option<Vec<u8>> {
        let suffix = key.strip_prefix(&self.base[..])?;
        (self.covers)(suffix).then(|| join(&self.prefix, suffix))
    }
}

pub(crate) fn find<'a>(list: &'a [Arc<Over>], key: &[u8]) -> Option<(&'a Arc<Over>, Vec<u8>)> {
    list.iter().find_map(|o| Some((o, o.key(key)?)))
}

/// Reads a key whose change would be at `at`.
pub(crate) fn get(
    t: &Arc<Inner>,
    v: &View,
    key: &[u8],
    at: &[u8],
    how: Manner,
) -> Reply<Option<Value>> {
    if let Some(p) = &v.past {
        let (above, base) = (past::ask(p, t, at, how), past::ask(p, t, key, how));
        return Reply::boxed(async move {
            let (v, step) = above.wait(0).await?;
            match v {
                Some(v) => Ok(present_value(v)),
                None => Ok(base.wait(step).await?.0),
            }
        });
    }
    let (above, base) = (t.read(at, how), t.read(key, how));
    Reply::boxed(async move {
        match above.await? {
            Some(v) => Ok(present_value(v)),
            None => base.await,
        }
    })
}

/// Reads one of the two ranges of an `OverMerge`.
struct Part {
    rows: Plain,
    begin: Vec<u8>, // of what is left, if there is a limit
    end: Vec<u8>,
    o: RangeOptions,
    count: usize,
    counted: bool, // the row in the tray
    ended: bool,
}

impl Part {
    fn new(
        t: &Arc<Inner>,
        v: &View,
        begin: Vec<u8>,
        end: Vec<u8>,
        o: RangeOptions,
        how: Manner,
    ) -> Part {
        let (from, to) = if o.limit == 0 {
            (Vec::new(), Vec::new())
        } else {
            (begin.clone(), end.clone())
        };
        let rows = Plain::new(t, v.past.as_ref(), begin, end, o, how);
        Part {
            rows,
            begin: from,
            end: to,
            o,
            count: 0,
            counted: false,
            ended: false,
        }
    }

    /// Reads what is left from the beginning, at a later stage.
    fn again(&mut self, begin: &[u8], end: &[u8]) {
        self.rows.again(begin, end, self.o.limit);
        if self.o.limit > 0 {
            (self.begin, self.end) = (begin.to_vec(), end.to_vec());
        }
        (self.count, self.counted, self.ended) = (0, false, false);
    }

    fn waits(&self) -> bool {
        !self.ended && self.rows.waits()
    }

    /// Gets a row into the tray unless that was all. If it is dropped, it can be called again.
    async fn fill(&mut self) -> Result<()> {
        while !self.ended {
            if self.rows.fill().await? {
                if self.counted || self.o.limit == 0 {
                    return Ok(());
                }
                self.counted = true;
                self.count += 1;
                if let Some(r) = self.rows.head() {
                    if self.o.reverse {
                        self.end.clear();
                        self.end.extend_from_slice(r.key);
                    } else {
                        set_after(&mut self.begin, r.key);
                    }
                }
                return Ok(());
            }
            if self.o.limit == 0 || self.count < self.o.limit {
                self.ended = true;
            } else {
                // The other part has removed some of these, so more are needed.
                self.rows.again(&self.begin, &self.end, self.o.limit);
                self.count = 0;
            }
        }
        Ok(())
    }

    fn advance(&mut self) {
        self.rows.advance();
        self.counted = false;
    }
}

/// Reads a range that an `Over` covers.
pub(crate) struct OverMerge {
    t: Arc<Inner>,
    o: Arc<Over>,
    above: Part,
    base: Part,
    begin: Vec<u8>, // of what is left
    end: Vec<u8>,
    left: usize,
    reverse: bool,
    out: Builder,
    pub(crate) tray: Tray,
    failed: Option<Error>,
}

/// Starts to read a range that an `Over` covers, or returns `None` for others.
pub(crate) fn merge(
    t: &Arc<Inner>,
    v: &View,
    begin: &[u8],
    end: &[u8],
    options: RangeOptions,
    how: Manner,
) -> Option<OverMerge> {
    let (o, from) = find(&v.over, begin)?;
    if begin >= end {
        return None;
    }
    let to = moved(end, &o.base, &o.prefix);
    Some(OverMerge {
        t: t.clone(),
        o: o.clone(),
        above: Part::new(t, v, from, to, options, how),
        base: Part::new(t, v, begin.to_vec(), end.to_vec(), options, how),
        begin: begin.to_vec(),
        end: end.to_vec(),
        left: if options.limit == 0 {
            usize::MAX
        } else {
            options.limit
        },
        reverse: options.reverse,
        out: Builder::default(),
        tray: Tray::default(),
        failed: None,
    })
}

impl OverMerge {
    /// Adds the next row, or returns false at the end.
    async fn step(&mut self) -> Result<bool> {
        self.above.fill().await?;
        self.base.fill().await?;
        // Until the base is not older than what is above.
        while self.above.rows.step() > self.base.rows.step() {
            self.base.again(&self.begin, &self.end);
            self.base.fill().await?;
        }
        let a = if self.above.ended {
            None
        } else {
            self.above.rows.head()
        };
        let b = if self.base.ended {
            None
        } else {
            self.base.rows.head()
        };
        let (prefix, base) = (&self.o.prefix, &self.o.base);
        let suffix = |r: crate::KeyValue<'_>, n: usize| -> usize { n.min(r.key.len()) };
        let (order, rest) = match (a, b) {
            (None, None) => return Ok(false),
            (Some(a), None) => (Ordering::Less, &a.key[suffix(a, prefix.len())..]),
            (None, Some(b)) => (Ordering::Greater, &b.key[suffix(b, base.len())..]),
            (Some(a), Some(b)) => {
                let (x, y) = (
                    &a.key[suffix(a, prefix.len())..],
                    &b.key[suffix(b, base.len())..],
                );
                let order = if self.reverse { y.cmp(x) } else { x.cmp(y) };
                (order, if order == Ordering::Greater { y } else { x })
            }
        };
        let value = match (order, a, b) {
            (Ordering::Greater, _, Some(b)) => Some(b.value),
            (_, Some(a), _) => from_old_value(a.value),
            _ => None,
        };
        if let Some(v) = value {
            self.out.push(base, rest, v);
            self.left -= 1;
        }
        let to = if self.reverse {
            &mut self.end
        } else {
            &mut self.begin
        };
        to.clear();
        to.extend_from_slice(base);
        to.extend_from_slice(rest);
        if !self.reverse {
            to.push(0);
        }
        if order != Ordering::Less {
            self.base.advance();
        }
        if order != Ordering::Greater {
            self.above.advance();
        }
        Ok(true)
    }

    /// Gets rows into the tray, or returns false at the end. If it is dropped, it can be called again.
    pub(crate) async fn fill(&mut self) -> Result<bool> {
        if self.tray.has() {
            return Ok(true);
        }
        self.tray = Tray::default();
        while self.failed.is_none() && self.left > 0 {
            if !self.out.is_empty()
                && (self.out.size() >= MERGED_BYTES || self.above.waits() || self.base.waits())
            {
                break;
            }
            match self.step().await {
                Ok(true) => {}
                Ok(false) => self.left = 0,
                Err(e) => self.failed = Some(e),
            }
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
