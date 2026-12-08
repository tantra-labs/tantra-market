//! Triple Exponential Moving Average (TEMA).

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// TEMA, computed in `Decimal`: `3 * EMA1 - 3 * EMA2 + EMA3` (EMA of EMA of EMA).
///
/// All EMAs are SMA-seeded with `alpha = 2 / (period + 1)`; the first value appears after
/// `3 * period - 2` inputs.
#[derive(Clone, Debug)]
pub struct Tema {
    period: usize,
    e1: Ema,
    e2: Ema,
    e3: Ema,
    last: Option<Decimal>,
}

impl Tema {
    /// Creates a TEMA over `period` samples.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "TEMA period must be positive");
        let ema = || Ema::with_seed(period, EmaSeed::Sma);
        Self {
            period,
            e1: ema(),
            e2: ema(),
            e3: ema(),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Tema {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        let e1 = self.e1.update(x)?;
        let e2 = self.e2.update(e1)?;
        let e3 = self.e3.update(e2)?;
        let v = Decimal::from(3) * e1 - Decimal::from(3) * e2 + e3;
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.e1.reset();
        self.e2.reset();
        self.e3.reset();
        self.last = None;
    }
}
