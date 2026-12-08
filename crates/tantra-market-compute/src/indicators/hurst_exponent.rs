//! Rescaled-range Hurst exponent.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Single-window R/S Hurst estimate over the last `length` closes, in `Decimal`.
///
/// Uses the `n = length - 1` price increments: `R` = max - min of the cumulative mean-adjusted
/// sums (anchored at 0), `S` = population stdev of the increments, `H = ln(R/S) / ln(n)` clamped
/// to `[0, 1]`; returns `0.5` (random walk) when `S` or `R` is zero. A simple estimator, biased
/// for short windows. Golden parity tolerance `1e-12` (`ln`).
#[derive(Clone, Debug)]
pub struct HurstExponent {
    length: usize,
    window: VecDeque<Decimal>,
    ln_n: Decimal,
    last: Option<Decimal>,
}

impl HurstExponent {
    /// Creates a Hurst estimator.
    ///
    /// # Panics
    ///
    /// Panics if `length < 8`.
    pub fn new(length: usize) -> Self {
        assert!(length >= 8, "HurstExponent length must be >= 8");
        Self {
            length,
            window: VecDeque::with_capacity(length),
            ln_n: Decimal::from(length - 1).ln(),
            last: None,
        }
    }
}

impl Indicator for HurstExponent {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        self.window.push_back(close);
        if self.window.len() > self.length {
            self.window.pop_front();
        }
        if self.window.len() < self.length {
            return None;
        }
        let d: Vec<Decimal> = self
            .window
            .iter()
            .zip(self.window.iter().skip(1))
            .map(|(a, b)| *b - *a)
            .collect();
        let n = Decimal::from(d.len());
        let mean = d.iter().copied().sum::<Decimal>() / n;
        let var = d.iter().map(|v| (*v - mean) * (*v - mean)).sum::<Decimal>() / n;
        let s = var.sqrt().unwrap_or(Decimal::ZERO);
        let (mut cum, mut lo, mut hi) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
        for v in &d {
            cum += *v - mean;
            lo = lo.min(cum);
            hi = hi.max(cum);
        }
        let r = hi - lo;
        let h = if s <= Decimal::ZERO || r <= Decimal::ZERO {
            Decimal::new(5, 1)
        } else {
            let est = (r / s).ln() / self.ln_n;
            est.max(Decimal::ZERO).min(Decimal::ONE)
        };
        self.last = Some(h);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.window.clear();
        self.last = None;
    }
}
