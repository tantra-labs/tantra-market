//! Momentum (price difference over `period` bars).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// Momentum (TradingView): `x - x[period]`, an absolute price difference (not a percent; see
/// [`crate::indicators::Roc`] for that). The first value appears after `period + 1` inputs.
#[derive(Clone, Debug)]
pub struct Momentum {
    period: usize,
    window: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Momentum {
    /// Creates a momentum indicator over `period` bars.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "Momentum period must be positive");
        Self {
            period,
            window: VecDeque::with_capacity(period + 1),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Momentum {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.window.push_back(x);
        if self.window.len() > self.period + 1 {
            self.window.pop_front();
        }
        if self.window.len() < self.period + 1 {
            return None;
        }
        let v = x - self.window[0];
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.window.clear();
        self.last = None;
    }
}
