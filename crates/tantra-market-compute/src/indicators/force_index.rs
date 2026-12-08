//! Elder Force Index.

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// Force Index, computed in `Decimal`: `EMA(period)` (SMA-seeded) of `(close - prev_close) * volume`.
///
/// The first value appears after `period + 1` bars (the first bar only primes `prev_close`).
#[derive(Clone, Debug)]
pub struct ForceIndex {
    period: usize,
    ema: Ema,
    prev_close: Option<Decimal>,
    last: Option<Decimal>,
}

impl ForceIndex {
    /// Creates a Force Index smoothed over `period` bars.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "ForceIndex period must be positive");
        Self {
            period,
            ema: Ema::with_seed(period, EmaSeed::Sma),
            prev_close: None,
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Feeds one bar as raw `Decimal` `close`/`volume`.
    pub fn update_cv(&mut self, close: Decimal, volume: Decimal) -> Option<Decimal> {
        let prev = self.prev_close.replace(close)?;
        let v = self.ema.update((close - prev) * volume)?;
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for ForceIndex {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_cv(bar.close.value(), bar.volume.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.ema.reset();
        self.prev_close = None;
        self.last = None;
    }
}
