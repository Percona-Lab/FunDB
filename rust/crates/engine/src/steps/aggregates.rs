//! Aggregates that all dialects have.

use super::group::{Aggregate, Totals, is_before};
use crate::chunk::Chunk;
use crate::context::Context;
use crate::error::Result;
use crate::program::Operand;
use fundb_store::decimal::{self, Num};
use fundb_store::{Arena, Kind, OwnedValue, Value};
use num_bigint::BigInt;

/// How many rows there are, or how many values that are not NULL.
pub struct Count;

struct Counts(Vec<i64>);

impl Aggregate for Count {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(Counts(vec![]))
    }
}

impl Totals for Counts {
    fn add(
        &mut self,
        _: &mut Context<'_>,
        _: &[Operand],
        _: &Chunk,
        _: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.0.resize(count, 0);
        for &g in groups {
            self.0[g as usize] += 1;
        }
        Ok(())
    }

    fn remove(
        &mut self,
        _: &mut Context<'_>,
        _: &[Operand],
        _: &Chunk,
        _: &[u32],
        groups: &[u32],
    ) -> Result<bool> {
        for &g in groups {
            self.0[g as usize] -= 1;
        }
        Ok(true)
    }

    fn value<'a>(&self, _: &mut Context<'_>, group: u32, _: &'a Arena) -> Result<Value<'a>> {
        Ok(Value::int(self.0[group as usize]))
    }

    fn keep(&mut self, group: u32) {
        self.0.swap(0, group as usize);
        self.0.truncate(1);
    }

    fn size(&self) -> usize {
        self.0.capacity() * 8
    }
}

/// The sum, NULL without values. Integers and decimals have an exact one, which is a decimal
/// with this scale. Without a scale all values are floating point numbers, and so is the sum.
pub struct Sum {
    pub scale: Option<u8>,
}

impl Aggregate for Sum {
    fn start(&self) -> Box<dyn Totals> {
        match self.scale {
            Some(scale) => Box::new(Exact {
                scale,
                sums: vec![],
                large: vec![],
            }),
            None => Box::new(Floats(vec![])),
        }
    }
}

#[derive(Default)]
struct Floats(Vec<(f64, bool)>);

impl Totals for Floats {
    fn add(
        &mut self,
        cx: &mut Context<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.0.resize(count, (0.0, false));
        for (&i, &g) in rows.iter().zip(groups) {
            let sum = &mut self.0[g as usize];
            sum.0 += of[0].value(&cx.params, chunk.row(i)).as_float();
            sum.1 = true;
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Context<'_>, group: u32, _: &'a Arena) -> Result<Value<'a>> {
        Ok(match self.0[group as usize] {
            (sum, true) => Value::float(sum),
            _ => Value::NULL,
        })
    }

    fn keep(&mut self, group: u32) {
        self.0.swap(0, group as usize);
        self.0.truncate(1);
    }

    fn size(&self) -> usize {
        self.0.capacity() * 16
    }
}

struct Exact {
    scale: u8,
    /// The sums, and of how many values.
    sums: Vec<(i128, u64)>,
    /// What does not fit there, by the number of the group.
    large: Vec<(u32, BigInt)>,
}

impl Exact {
    #[cold]
    fn add_large(&mut self, group: u32, n: BigInt) {
        match self.large.iter_mut().find(|(g, _)| *g == group) {
            Some((_, sum)) => *sum += n,
            None => self.large.push((group, n)),
        }
    }
}

impl Exact {
    fn change(
        &mut self,
        cx: &Context<'_>,
        of: &[Operand],
        (chunk, rows): (&Chunk, &[u32]),
        groups: &[u32],
        adds: bool,
    ) {
        for (&i, &g) in rows.iter().zip(groups) {
            let v = of[0].value(&cx.params, chunk.row(i));
            let n = match v.kind {
                Kind::Int if self.scale == 0 => v.as_int() as i128,
                Kind::Uint if self.scale == 0 => v.n as i128,
                Kind::Decimal if v.scale == self.scale && v.s.is_empty() => v.as_int() as i128,
                _ => {
                    let arena = Arena::new(0);
                    let v = decimal::from_number(&v, &arena).unwrap_or(Value::int(0));
                    match decimal::unscaled(&decimal::rescale(&v, self.scale, &arena)) {
                        Num::Small(n) => n,
                        Num::Big(n) => {
                            self.add_large(g, if adds { *n } else { -*n });
                            0
                        }
                    }
                }
            };
            let sum = &mut self.sums[g as usize];
            let (count, next) = match adds {
                true => (sum.1 + 1, sum.0.checked_add(n)),
                false => (sum.1 - 1, sum.0.checked_sub(n)),
            };
            sum.1 = count;
            match next {
                Some(s) => sum.0 = s,
                None => {
                    let old = std::mem::replace(&mut sum.0, if adds { n } else { -n });
                    self.add_large(g, old.into());
                }
            }
        }
    }
}

impl Totals for Exact {
    fn add(
        &mut self,
        cx: &mut Context<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.sums.resize(count, (0, 0));
        self.change(cx, of, (chunk, rows), groups, true);
        Ok(())
    }

    fn remove(
        &mut self,
        cx: &mut Context<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
    ) -> Result<bool> {
        self.change(cx, of, (chunk, rows), groups, false);
        Ok(true)
    }

    fn value<'a>(&self, _: &mut Context<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>> {
        let (sum, count) = self.sums[group as usize];
        if count == 0 {
            return Ok(Value::NULL);
        }
        let large = self.large.iter().find(|(g, _)| *g == group);
        let sum = match large {
            Some((_, n)) => Num::Big(Box::new(n + sum)),
            None => Num::Small(sum),
        };
        Ok(decimal::decimal(&sum, self.scale, arena))
    }

    fn keep(&mut self, group: u32) {
        self.sums.swap(0, group as usize);
        self.sums.truncate(1);
        self.large.retain(|(g, _)| *g == group);
        for l in &mut self.large {
            l.0 = 0;
        }
    }

    fn size(&self) -> usize {
        self.sums.capacity() * size_of::<(i128, u64)>() + self.large.len() * 64
    }
}

/// The smallest or the largest value, NULL without values.
pub struct Extreme {
    pub largest: bool,
}

struct Extremes {
    largest: bool,
    values: Vec<OwnedValue>,
    texts: usize,
}

impl Aggregate for Extreme {
    fn start(&self) -> Box<dyn Totals> {
        Box::new(Extremes {
            largest: self.largest,
            values: vec![],
            texts: 0,
        })
    }

    fn extreme(&self) -> Option<bool> {
        Some(self.largest)
    }
}

impl Totals for Extremes {
    fn add(
        &mut self,
        cx: &mut Context<'_>,
        of: &[Operand],
        chunk: &Chunk,
        rows: &[u32],
        groups: &[u32],
        count: usize,
    ) -> Result<()> {
        self.values.resize(count, OwnedValue::default());
        for (&i, &g) in rows.iter().zip(groups) {
            let v = of[0].value(&cx.params, chunk.row(i));
            let best = &mut self.values[g as usize];
            let old = best.get();
            let better = old.is_null()
                || if self.largest {
                    is_before(&old, &v)
                } else {
                    is_before(&v, &old)
                };
            if better {
                self.texts = self.texts + v.s.len() - old.s.len();
                *best = v.to_owned();
            }
        }
        Ok(())
    }

    fn value<'a>(&self, _: &mut Context<'_>, group: u32, arena: &'a Arena) -> Result<Value<'a>> {
        Ok(self.values[group as usize].get().copied_to(arena)?)
    }

    fn keep(&mut self, group: u32) {
        self.values.swap(0, group as usize);
        self.values.truncate(1);
        self.texts = self.values.iter().map(|v| v.s.len()).sum();
    }

    fn size(&self) -> usize {
        self.values.capacity() * size_of::<OwnedValue>() + self.texts
    }
}
