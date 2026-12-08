//! Double Exponential Moving Average (DEMA).

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// DEMA, computed in `Decimal`: `2 * EMA1 - EMA2` where `EMA2 = EMA(EMA1)`.
///
/// Both EMAs are SMA-seeded with `alpha = 2 / (period + 1)`; the first value appears after
/// `2 * period - 1` inputs.
#[derive(Clone, Debug)]
pub struct Dema {
    period: usize,
    e1: Ema,
    e2: Ema,
    last: Option<Decimal>,
}

impl Dema {
    /// Creates a DEMA over `period` samples.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "DEMA period must be positive");
        Self {
            period,
            e1: Ema::with_seed(period, EmaSeed::Sma),
            e2: Ema::with_seed(period, EmaSeed::Sma),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Dema {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        let e1 = self.e1.update(x)?;
        let e2 = self.e2.update(e1)?;
        let v = Decimal::TWO * e1 - e2;
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.e1.reset();
        self.e2.reset();
        self.last = None;
    }
}
