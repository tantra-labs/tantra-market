//! Rolling statistics: standard deviation, z-score, and return covariance/beta against a benchmark.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Fixed-size sliding window of `Decimal` values.
#[derive(Clone, Debug)]
struct Window {
    size: usize,
    buf: VecDeque<Decimal>,
}

impl Window {
    fn new(size: usize) -> Self {
        Self {
            size,
            buf: VecDeque::with_capacity(size.min(4096)),
        }
    }

    /// Pushes a value; returns `true` once the window is full.
    fn push(&mut self, x: Decimal) -> bool {
        self.buf.push_back(x);
        if self.buf.len() > self.size {
            self.buf.pop_front();
        }
        self.buf.len() == self.size
    }

    fn mean(&self) -> Decimal {
        self.buf.iter().copied().sum::<Decimal>() / Decimal::from(self.size)
    }

    /// `(mean, population standard deviation)` of the full window.
    fn mean_std(&self) -> (Decimal, Decimal) {
        let mean = self.mean();
        let var = self
            .buf
            .iter()
            .map(|&x| (x - mean) * (x - mean))
            .sum::<Decimal>()
            / Decimal::from(self.size);
        (mean, var.sqrt().unwrap_or(Decimal::ZERO))
    }

    fn clear(&mut self) {
        self.buf.clear();
    }
}

/// Population (divide by `n`) standard deviation over `length` values, in `Decimal`.
#[derive(Clone, Debug)]
pub struct StandardDeviation {
    win: Window,
    last: Option<Decimal>,
}

impl StandardDeviation {
    /// Creates a rolling standard deviation.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero.
    pub fn new(length: usize) -> Self {
        assert!(length > 0, "StandardDeviation length must be positive");
        Self {
            win: Window::new(length),
            last: None,
        }
    }
}

impl Indicator for StandardDeviation {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        if !self.win.push(x) {
            return None;
        }
        self.last = Some(self.win.mean_std().1);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.win.clear();
        self.last = None;
    }
}

/// Rolling z-score `(x - mean) / population stdev` over `length` values; `0` when the stdev is 0.
#[derive(Clone, Debug)]
pub struct ZScore {
    win: Window,
    last: Option<Decimal>,
}

impl ZScore {
    /// Creates a rolling z-score.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 2, "ZScore length must be >= 2");
        Self {
            win: Window::new(length),
            last: None,
        }
    }
}

impl Indicator for ZScore {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        if !self.win.push(x) {
            return None;
        }
        let (mean, sd) = self.win.mean_std();
        let z = if sd > Decimal::ZERO {
            (x - mean) / sd
        } else {
            Decimal::ZERO
        };
        self.last = Some(z);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.win.clear();
        self.last = None;
    }
}

/// Simple return `cur / prev - 1`, `0` when `prev <= 0`.
fn simple_return(cur: Decimal, prev: Decimal) -> Decimal {
    if prev > Decimal::ZERO {
        cur / prev - Decimal::ONE
    } else {
        Decimal::ZERO
    }
}

/// Paired windows of asset and benchmark simple returns.
#[derive(Clone, Debug)]
struct ReturnPairs {
    x: Window,
    y: Window,
    prev: Option<(Decimal, Decimal)>,
}

impl ReturnPairs {
    fn new(length: usize) -> Self {
        Self {
            x: Window::new(length),
            y: Window::new(length),
            prev: None,
        }
    }

    /// Feeds one price pair; `Some((Σ(x-mx)(y-my), Σ(y-my)²))` once `length` returns exist.
    fn push(&mut self, close: Decimal, bench: Decimal) -> Option<(Decimal, Decimal)> {
        let prev = self.prev.replace((close, bench))?;
        let fx = self.x.push(simple_return(close, prev.0));
        let fy = self.y.push(simple_return(bench, prev.1));
        if !(fx && fy) {
            return None;
        }
        let (mx, my) = (self.x.mean(), self.y.mean());
        let sxy = self
            .x
            .buf
            .iter()
            .zip(&self.y.buf)
            .map(|(&a, &b)| (a - mx) * (b - my))
            .sum::<Decimal>();
        let syy = self.y.buf.iter().map(|&b| (b - my) * (b - my)).sum();
        Some((sxy, syy))
    }

    fn reset(&mut self) {
        self.x.clear();
        self.y.clear();
        self.prev = None;
    }
}

/// Sample covariance (divisor `length - 1`) of asset and benchmark simple returns over `length`
/// returns. Needs `length + 1` price pairs; feed with [`Covariance::update_pair`].
#[derive(Clone, Debug)]
pub struct Covariance {
    length: usize,
    pairs: ReturnPairs,
    last: Option<Decimal>,
}

impl Covariance {
    /// Creates a rolling return covariance.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 2, "Covariance length must be >= 2");
        Self {
            length,
            pairs: ReturnPairs::new(length),
            last: None,
        }
    }

    /// Feeds one `(asset close, benchmark close)` pair.
    pub fn update_pair(&mut self, close: Decimal, benchmark: Decimal) -> Option<Decimal> {
        let (sxy, _) = self.pairs.push(close, benchmark)?;
        self.last = Some(sxy / Decimal::from(self.length - 1));
        self.last
    }
}

impl Indicator for Covariance {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (close, benchmark): (Decimal, Decimal)) -> Option<Decimal> {
        self.update_pair(close, benchmark)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.pairs.reset();
        self.last = None;
    }
}

/// Rolling beta: slope of asset simple returns on benchmark simple returns over `length` returns
/// (`cov / var(benchmark)`); `0` if the benchmark return variance is zero. Feed with
/// [`Beta::update_pair`].
#[derive(Clone, Debug)]
pub struct Beta {
    pairs: ReturnPairs,
    last: Option<Decimal>,
}

impl Beta {
    /// Creates a rolling beta.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 2, "Beta length must be >= 2");
        Self {
            pairs: ReturnPairs::new(length),
            last: None,
        }
    }

    /// Feeds one `(asset close, benchmark close)` pair.
    pub fn update_pair(&mut self, close: Decimal, benchmark: Decimal) -> Option<Decimal> {
        let (sxy, syy) = self.pairs.push(close, benchmark)?;
        let b = if syy > Decimal::ZERO {
            sxy / syy
        } else {
            Decimal::ZERO
        };
        self.last = Some(b);
        self.last
    }
}

impl Indicator for Beta {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (close, benchmark): (Decimal, Decimal)) -> Option<Decimal> {
        self.update_pair(close, benchmark)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.pairs.reset();
        self.last = None;
    }
}
