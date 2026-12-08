//! Arnaud Legoux moving average (ALMA).

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// ALMA, in `Decimal`: a Gaussian-weighted average of the last `period` values with weights
/// `w_i = exp(-(i - m)^2 / (2 s^2))`, `m = floor(offset * (period - 1))`, `s = period / sigma`
/// (`i = 0` is the oldest bar), normalised to sum to 1. Results carry the `Decimal` `exp`
/// precision (golden parity tolerance `1e-12`). The first value appears after `period` inputs.
#[derive(Clone, Debug)]
pub struct Alma {
    period: usize,
    weights: Vec<Decimal>,
    window: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Alma {
    /// Creates an ALMA.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero, `offset` is outside `[0, 1]` or `sigma` is not positive.
    pub fn new(period: usize, offset: Decimal, sigma: Decimal) -> Self {
        assert!(period > 0, "ALMA period must be positive");
        assert!(
            offset >= Decimal::ZERO && offset <= Decimal::ONE,
            "ALMA offset must be in [0, 1]"
        );
        assert!(sigma > Decimal::ZERO, "ALMA sigma must be positive");
        let m = (offset * Decimal::from(period - 1)).floor();
        let s = Decimal::from(period) / sigma;
        let two_s2 = Decimal::TWO * s * s;
        let raw: Vec<Decimal> = (0..period)
            .map(|i| {
                let d = Decimal::from(i) - m;
                // An underflowing weight is negligible (< 1e-28 of the sum): treat as 0.
                (-(d * d) / two_s2).checked_exp().unwrap_or(Decimal::ZERO)
            })
            .collect();
        let total: Decimal = raw.iter().copied().sum();
        Self {
            period,
            weights: raw.into_iter().map(|w| w / total).collect(),
            window: VecDeque::with_capacity(period),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Alma {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.window.push_back(x);
        if self.window.len() > self.period {
            self.window.pop_front();
        }
        if self.window.len() < self.period {
            return None;
        }
        let v = self
            .weights
            .iter()
            .zip(&self.window)
            .map(|(w, x)| *w * *x)
            .sum();
        self.last = Some(v);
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
