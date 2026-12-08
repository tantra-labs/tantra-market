//! Choppiness index.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Choppiness index, in `Decimal`: `100 * log10(sum(TR, n) / (highest high - lowest low)) / log10(n)`.
/// The first bar's true range is `high - low`. Near 100 is choppy, near 0 trending; a zero-range
/// window yields `0`. The first value appears after `length` bars. Golden parity tolerance
/// `1e-12` (`log10`).
#[derive(Clone, Debug)]
pub struct ChoppinessIndex {
    length: usize,
    log_n: Decimal,
    prev_close: Option<Decimal>,
    tr: VecDeque<Decimal>,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl ChoppinessIndex {
    /// Creates a choppiness index.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 2, "ChoppinessIndex length must be >= 2");
        Self {
            length,
            log_n: Decimal::from(length).log10(),
            prev_close: None,
            tr: VecDeque::with_capacity(length),
            highs: VecDeque::with_capacity(length),
            lows: VecDeque::with_capacity(length),
            last: None,
        }
    }

    /// Feeds one bar as raw `high`, `low`, `close`.
    pub fn update_hlc(&mut self, high: Decimal, low: Decimal, close: Decimal) -> Option<Decimal> {
        let tr = match self.prev_close.replace(close) {
            None => high - low,
            Some(p) => (high - low).max((high - p).abs()).max((low - p).abs()),
        };
        for (q, v) in [
            (&mut self.tr, tr),
            (&mut self.highs, high),
            (&mut self.lows, low),
        ] {
            q.push_back(v);
            if q.len() > self.length {
                q.pop_front();
            }
        }
        if self.tr.len() < self.length {
            return None;
        }
        let hh = self.highs.iter().copied().max().unwrap_or(high);
        let ll = self.lows.iter().copied().min().unwrap_or(low);
        let rng = hh - ll;
        let total: Decimal = self.tr.iter().copied().sum();
        let v = if rng <= Decimal::ZERO || total <= Decimal::ZERO {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * (total / rng).log10() / self.log_n
        };
        self.last = Some(v);
        self.last
    }
}

impl Indicator for ChoppinessIndex {
    type Input<'a> = (Decimal, Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (high, low, close): (Decimal, Decimal, Decimal)) -> Option<Decimal> {
        self.update_hlc(high, low, close)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.prev_close = None;
        self.tr.clear();
        self.highs.clear();
        self.lows.clear();
        self.last = None;
    }
}
