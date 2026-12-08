//! Price Volume Trend (PVT).

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::indicator::Indicator;

/// Price Volume Trend, computed in `Decimal`: cumulative `(close - prev_close) / prev_close * volume`.
///
/// The first bar contributes 0, as does any bar whose `prev_close` is zero.
#[derive(Clone, Debug, Default)]
pub struct PriceVolumeTrend {
    value: Decimal,
    prev_close: Option<Decimal>,
}

impl PriceVolumeTrend {
    /// Creates a PVT accumulator at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one bar as raw `Decimal` `close`/`volume`; always returns the running total.
    pub fn update_cv(&mut self, close: Decimal, volume: Decimal) -> Decimal {
        if let Some(prev) = self.prev_close.filter(|p| !p.is_zero()) {
            self.value += (close - prev) / prev * volume;
        }
        self.prev_close = Some(close);
        self.value
    }
}

impl Indicator for PriceVolumeTrend {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        Some(self.update_cv(bar.close.value(), bar.volume.value()))
    }

    fn value(&self) -> Option<Decimal> {
        Some(self.value)
    }

    fn reset(&mut self) {
        self.value = Decimal::ZERO;
        self.prev_close = None;
    }
}
