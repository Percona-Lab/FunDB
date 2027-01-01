use std::sync::Arc;

use crate::{
    error::{Error, Result},
    layers::{self, Merged},
    over::{self, OverMerge},
    past::{Past, PastMerge},
    set_after,
    transaction::{Inner, Manner, Read},
    value::{Batch, Collected, KeyValue},
};

/// How much comes at once. FoundationDB decides, and a row that begins within that is complete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum Mode {
    /// At first about 4 kB, and more with each batch, up to 120 kB.
    #[default]
    Iterator = -1,
    /// As much as FoundationDB sends at once, which is about 120 kB.
    WantAll = -2,
    /// The whole limit, up to 1 MB.
    Exact = 0,
}

/// How to read a range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RangeOptions {
    /// The most rows, 0 for all.
    pub limit: usize,
    pub mode: Mode,
    /// From the last key to the first one.
    pub reverse: bool,
}

/// The most bytes of a batch in `Mode::Exact`, for which FoundationDB has no limit itself.
const EXACT_BYTES: i32 = 1 << 20;

impl RangeOptions {
    pub fn all() -> RangeOptions {
        RangeOptions {
            mode: Mode::WantAll,
            ..Default::default()
        }
    }

    pub fn first(limit: usize) -> RangeOptions {
        RangeOptions {
            limit,
            mode: Mode::WantAll,
            ..Default::default()
        }
    }

    pub fn reversed(self) -> RangeOptions {
        RangeOptions {
            reverse: true,
            ..self
        }
    }

    pub(crate) fn target(&self) -> i32 {
        if self.mode == Mode::Exact {
            EXACT_BYTES
        } else {
            0
        }
    }

    /// About how many bytes the answer to a request can have.
    pub(crate) fn expected(&self, iteration: i32) -> i64 {
        let most = match self.mode {
            // The C library goes to one and a half times as much with each request.
            Mode::Iterator => (4096 * 3_i64.pow(iteration.clamp(1, 9) as u32 - 1)
                / 2_i64.pow(iteration.clamp(1, 9) as u32 - 1))
            .min(120_000),
            Mode::WantAll => 120_000,
            Mode::Exact => EXACT_BYTES.into(),
        };
        if self.limit > 0 {
            most.min((self.limit as i64).saturating_mul(1024))
        } else {
            most
        }
    }
}

/// A batch of which some rows may have been used.
#[derive(Default)]
pub(crate) struct Tray {
    pub(crate) batch: Batch,
    pub(crate) at: usize,
}

impl Tray {
    pub(crate) fn has(&self) -> bool {
        self.at < self.batch.len()
    }

    pub(crate) fn head(&self) -> Option<KeyValue<'_>> {
        self.batch.get(self.at)
    }

    pub(crate) fn put(&mut self, batch: Batch) {
        *self = Tray { batch, at: 0 };
    }

    /// Returns what is left.
    pub(crate) fn take(&mut self) -> Batch {
        let t = std::mem::take(self);
        t.batch.skip(t.at)
    }
}

/// Reads one range of one transaction, batch by batch, for what merges several.
pub(crate) struct Source {
    pub(crate) prefix: usize,
    pub(crate) begin: Vec<u8>,
    pub(crate) end: Vec<u8>,
    how: Manner,
    iteration: i32,
    next: Option<Read<Batch>>,
    pub(crate) tray: Tray,
    more: bool,
}

impl Source {
    /// Starts to read. `prefix` is how long the part of the keys is that the sources do not share.
    pub(crate) fn new(
        t: &Arc<Inner>,
        prefix: usize,
        begin: Vec<u8>,
        end: Vec<u8>,
        o: &RangeOptions,
        how: Manner,
    ) -> Source {
        let mut s = Source {
            prefix,
            begin,
            end,
            how,
            iteration: 0,
            next: None,
            tray: Tray::default(),
            more: false,
        };
        s.ask(t, o);
        s
    }

    fn ask(&mut self, t: &Arc<Inner>, o: &RangeOptions) {
        self.iteration += 1;
        self.next = Some(t.request(&self.begin, &self.end, o, self.how, self.iteration));
    }

    /// Tells whether `fill` may have to wait.
    pub(crate) fn waits(&self) -> bool {
        !self.tray.has() && (self.next.is_some() || self.more)
    }

    /// Gets a row into the tray, or returns false at the end. `ahead` has the next batch asked for as
    /// soon as one is there. If it is dropped, it can be called again.
    pub(crate) async fn fill(
        &mut self,
        t: &Arc<Inner>,
        o: &RangeOptions,
        ahead: bool,
    ) -> Result<bool> {
        while !self.tray.has() {
            let next = match &mut self.next {
                Some(n) => n,
                None if !self.more => return Ok(false),
                None => {
                    self.tray = Tray::default(); // its memory first
                    self.ask(t, o);
                    continue;
                }
            };
            let b = next.await?;
            self.next = None;
            self.more = b.more() && !b.is_empty();
            if self.more
                && let Some(last) = b.get(b.len() - 1)
            {
                if o.reverse {
                    self.end.clear();
                    self.end.extend_from_slice(last.key);
                } else {
                    set_after(&mut self.begin, last.key);
                }
            }
            self.tray.put(b);
            if self.more && ahead && t.roomy() {
                self.ask(t, o);
            }
        }
        Ok(true)
    }
}

/// Reads a range of the keys as they are, or of a past.
pub(crate) struct Plain {
    t: Arc<Inner>,
    past: Option<Arc<Past>>,
    begin: Vec<u8>, // of what is left
    end: Vec<u8>,
    o: RangeOptions,
    how: Manner,
    iteration: i32,
    next: Option<Read<Batch>>,
    tray: Tray,
    more: bool,
    done: bool,
    failed: Option<Error>,
    old: Option<Box<PastMerge>>,
}

impl Plain {
    pub(crate) fn new(
        t: &Arc<Inner>,
        past: Option<&Arc<Past>>,
        begin: Vec<u8>,
        end: Vec<u8>,
        o: RangeOptions,
        how: Manner,
    ) -> Plain {
        let mut p = Plain {
            t: t.clone(),
            past: past.cloned(),
            begin,
            end,
            o,
            how,
            iteration: 0,
            next: None,
            tray: Tray::default(),
            more: false,
            done: false,
            failed: None,
            old: None,
        };
        match past {
            Some(past) if past.turned() => p.turn(past.clone()),
            _ => p.ask(),
        }
        p
    }

    fn turn(&mut self, past: Arc<Past>) {
        let (begin, end) = (
            std::mem::take(&mut self.begin),
            std::mem::take(&mut self.end),
        );
        self.tray = Tray::default();
        self.old = Some(Box::new(PastMerge::new(
            &self.t, past, begin, end, self.o, self.how,
        )));
    }

    /// Reads what is left of the range again, with a limit that counts from there.
    pub(crate) fn again(&mut self, begin: &[u8], end: &[u8], limit: usize) {
        self.o.limit = limit; // it became less with each batch
        *self = Plain::new(
            &self.t,
            self.past.as_ref(),
            begin.to_vec(),
            end.to_vec(),
            self.o,
            self.how,
        );
    }

    fn ask(&mut self) {
        self.iteration += 1;
        self.next = Some(
            self.t
                .request(&self.begin, &self.end, &self.o, self.how, self.iteration),
        );
    }

    fn tray(&mut self) -> &mut Tray {
        match &mut self.old {
            Some(m) => &mut m.tray,
            None => &mut self.tray,
        }
    }

    pub(crate) fn head(&self) -> Option<KeyValue<'_>> {
        self.old.as_ref().map_or(&self.tray, |m| &m.tray).head()
    }

    /// Returns which stage of a past the rows in the tray are from, or has found that there are no more.
    /// 0 is the transaction itself.
    pub(crate) fn step(&self) -> i32 {
        self.old.as_ref().map_or(0, |m| m.step)
    }

    /// Tells whether `fill` may have to wait.
    pub(crate) fn waits(&self) -> bool {
        match &self.old {
            Some(m) => !m.tray.has(),
            None => !self.tray.has() && !self.done,
        }
    }

    /// Gets a row into the tray, or returns false at the end. If it is dropped, it can be called again.
    pub(crate) async fn fill(&mut self) -> Result<bool> {
        loop {
            if let Some(m) = &mut self.old {
                return m.fill().await;
            }
            if self.tray.has() {
                return Ok(true);
            }
            if self.done {
                return self.failed.clone().map_or(Ok(false), Err);
            }
            let next = match &mut self.next {
                Some(n) => n,
                None => {
                    self.tray = Tray::default(); // its memory first
                    self.ask();
                    continue;
                }
            };
            let r = next.await;
            self.next = None;
            match r {
                Ok(b) => {
                    self.more = b.more();
                    self.done = b.is_empty();
                    self.tray.put(b);
                }
                Err(e) => match &self.past {
                    Some(p) if e.gone() || e.passed() && self.t.detached() => self.turn(p.clone()),
                    _ => {
                        self.done = true;
                        self.failed = Some(e);
                    }
                },
            }
        }
    }

    /// Goes to the next row of the tray, and asks for more once all of a batch was used.
    pub(crate) fn advance(&mut self) {
        let t = self.tray();
        t.at += 1;
        if self.old.is_none() && !self.tray.has() {
            self.fetch();
        }
    }

    fn fetch(&mut self) {
        let n = self.tray.batch.len();
        let Some(last) = self.tray.batch.get(n.wrapping_sub(1)) else {
            return;
        };
        if !self.more || n == self.o.limit {
            self.done = true;
            return;
        }
        self.o.limit = self.o.limit.saturating_sub(n);
        if self.o.reverse {
            self.end.clear();
            self.end.extend_from_slice(last.key);
        } else {
            set_after(&mut self.begin, last.key);
        }
        if self.t.roomy() {
            self.ask();
        }
    }

    async fn next_batch(&mut self) -> Result<Option<Batch>> {
        if !self.fill().await? {
            return Ok(None);
        }
        if self.old.is_none() {
            self.fetch();
        }
        Ok(Some(self.tray().take()))
    }
}

/// The rows of a range. The first ones are on their way.
///
/// If one of its futures is dropped, nothing is lost, and the next call goes on.
#[must_use = "the read is cancelled when this is dropped"]
pub struct Rows(Kind);

#[allow(clippy::large_enum_variant)] // the first one is the usual one
enum Kind {
    Plain(Plain),
    Layers(Box<Merged>),
    Over(Box<OverMerge>),
    /// A range in layers that are not known yet.
    Unsettled(Box<Unsettled>),
}

struct Unsettled {
    t: Arc<Inner>,
    begin: Vec<u8>,
    end: Vec<u8>,
    o: RangeOptions,
    how: Manner,
}

/// Starts to read a range.
pub(crate) fn rows(t: &Arc<Inner>, begin: &[u8], end: &[u8], o: RangeOptions, how: Manner) -> Rows {
    let v = t.view();
    if let Some(u) = &v.under
        && let Some((_, sums)) = u.suffix(begin)
    {
        match u.known() {
            None => {
                let (t, begin, end) = (t.clone(), begin.to_vec(), end.to_vec());
                return Rows(Kind::Unsettled(Box::new(Unsettled {
                    t,
                    begin,
                    end,
                    o,
                    how,
                })));
            }
            Some(below) => {
                if let Some(m) = layers::merge(t, u, below, begin, end, sums, o, how) {
                    return Rows(Kind::Layers(Box::new(m)));
                }
            }
        }
    }
    if let Some(m) = over::merge(t, &v, begin, end, o, how) {
        return Rows(Kind::Over(Box::new(m)));
    }
    Rows(Kind::Plain(Plain::new(
        t,
        v.past.as_ref(),
        begin.to_vec(),
        end.to_vec(),
        o,
        how,
    )))
}

impl Rows {
    async fn settle(&mut self) -> Result<()> {
        if let Kind::Unsettled(w) = &self.0 {
            if let Some(u) = w.t.view().under {
                u.below().await?;
            }
            *self = rows(&w.t, &w.begin, &w.end, w.o, w.how);
        }
        Ok(())
    }

    /// Returns the next rows, as many as came together, and has more sent meanwhile. `None` is the end.
    pub async fn next_batch(&mut self) -> Result<Option<Batch>> {
        self.settle().await?;
        match &mut self.0 {
            Kind::Plain(p) => p.next_batch().await,
            Kind::Layers(m) => Ok(m.fill().await?.then(|| m.tray.take())),
            Kind::Over(m) => Ok(m.fill().await?.then(|| m.tray.take())),
            Kind::Unsettled(_) => Err(Error::ENDED), // not after settle
        }
    }

    /// Returns the next row, `None` at the end. More rows are asked for with the last one of a batch. So
    /// it is for reads that may end early, and `next_batch` is faster for others.
    pub async fn next(&mut self) -> Result<Option<KeyValue<'_>>> {
        self.settle().await?;
        let tray = match &mut self.0 {
            Kind::Plain(p) => {
                if !p.tray.has() && !p.fill().await? {
                    return Ok(None);
                }
                p.advance();
                p.tray()
            }
            Kind::Layers(m) => {
                if !m.fill().await? {
                    return Ok(None);
                }
                m.tray.at += 1;
                &mut m.tray
            }
            Kind::Over(m) => {
                if !m.fill().await? {
                    return Ok(None);
                }
                m.tray.at += 1;
                &mut m.tray
            }
            Kind::Unsettled(_) => return Err(Error::ENDED), // not after settle
        };
        Ok(tray.batch.get(tray.at - 1))
    }

    /// Waits for all rows. The [`Meter`](crate::Meter) limits how many there can be.
    pub async fn collect(mut self) -> Result<Collected> {
        self.settle().await?;
        if let Kind::Plain(p) = &mut self.0 {
            p.o.mode = if p.o.limit == 0 {
                Mode::WantAll
            } else {
                Mode::Exact
            };
        }
        let mut all = Vec::new();
        while let Some(b) = self.next_batch().await? {
            all.push(b);
        }
        Ok(Collected(all))
    }
}
