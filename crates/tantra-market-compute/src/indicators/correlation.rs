//! Rolling Pearson correlation of price with a benchmark.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Pearson correlation of close vs benchmark prices over `length` bars (TradingView
/// `ta.correlation`), in `Decimal` with exact two-pass sums. `0` when either window has zero
/// variance; clamped to `[-1, 1]`. Feed with [`Correlation::update_pair`].
#[derive(Clone, Debug)]
pub struct Correlation {
    length: usize,
    x: VecDeque<Decimal>,
    y: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Correlation {
    /// Creates a rolling correlation.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 2, "Correlation length must be >= 2");
        Self {
            length,
            x: VecDeque::with_capacity(length),
            y: VecDeque::with_capacity(length),
            last: None,
        }
    }

    /// Feeds one `(close, benchmark close)` pair.
    pub fn update_pair(&mut self, close: Decimal, benchmark: Decimal) -> Option<Decimal> {
        for (q, v) in [(&mut self.x, close), (&mut self.y, benchmark)] {
            q.push_back(v);
            if q.len() > self.length {
                q.pop_front();
            }
        }
        if self.x.len() < self.length {
            return None;
        }
        let n = Decimal::from(self.length);
        let mx = self.x.iter().copied().sum::<Decimal>() / n;
        let my = self.y.iter().copied().sum::<Decimal>() / n;
        let (mut cov, mut vx, mut vy) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
        for (a, b) in self.x.iter().zip(&self.y) {
            let (da, db) = (*a - mx, *b - my);
            cov += da * db;
            vx += da * da;
            vy += db * db;
        }
        let r = if vx <= Decimal::ZERO || vy <= Decimal::ZERO {
            Decimal::ZERO
        } else {
            let denom = (vx * vy).sqrt().unwrap_or(Decimal::ZERO);
            if denom <= Decimal::ZERO {
                Decimal::ZERO
            } else {
                (cov / denom).max(-Decimal::ONE).min(Decimal::ONE)
            }
        };
        self.last = Some(r);
        self.last
    }
}

impl Indicator for Correlation {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (close, benchmark): (Decimal, Decimal)) -> Option<Decimal> {
        self.update_pair(close, benchmark)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.x.clear();
        self.y.clear();
        self.last = None;
    }
}
