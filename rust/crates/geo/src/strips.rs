//! Finds ranges of x that have a value in them.

/// Ranges sorted into strips of the same width.
#[derive(Default)]
pub(crate) struct Strips {
    lo: f64,
    /// Of a strip, 0 if there is only one.
    width: f64,
    starts: Vec<u32>,
    index: Vec<u32>,
    ranges: u32,
}

const FEW: usize = 16;
const MOST: usize = 1 << 16;

impl Strips {
    /// `range` gives the least and the largest x of a range, which all are between `lo` and `hi`.
    pub fn new(n: usize, lo: f64, hi: f64, range: impl Fn(usize) -> (f64, f64)) -> Strips {
        let mut s = Strips {
            lo,
            ranges: n as u32,
            ..Strips::default()
        };
        if n <= FEW || hi <= lo {
            return s;
        }
        let strips = n.min(MOST);
        s.width = (hi - lo) / strips as f64;
        s.starts = vec![0; strips + 1];
        let all = |s: &Strips, i: usize| {
            let (from, to) = range(i);
            s.strip(from)..=s.strip(to)
        };
        for i in 0..n {
            for k in all(&s, i) {
                s.starts[k + 1] += 1;
            }
        }
        for k in 0..strips {
            s.starts[k + 1] += s.starts[k];
        }
        s.index = vec![0; s.starts[strips] as usize];
        let mut next = s.starts.clone();
        for i in 0..n {
            for k in all(&s, i) {
                s.index[next[k] as usize] = i as u32;
                next[k] += 1;
            }
        }
        s
    }

    pub fn is_empty(&self) -> bool {
        self.ranges == 0
    }

    fn strip(&self, x: f64) -> usize {
        // A negative number becomes 0.
        (((x - self.lo) / self.width) as usize).min(self.starts.len() - 2)
    }

    /// The ranges that may have `x` in them, in their order.
    pub fn at(&self, x: f64) -> impl Iterator<Item = usize> {
        let (all, some) = if self.width > 0.0 {
            let k = self.strip(x);
            let (from, to) = (self.starts[k] as usize, self.starts[k + 1] as usize);
            (0, &self.index[from..to])
        } else {
            (self.ranges, &[][..])
        };
        (0..all as usize).chain(some.iter().map(|i| *i as usize))
    }
}
