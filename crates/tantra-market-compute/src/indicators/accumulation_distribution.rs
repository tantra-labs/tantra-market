//! Accumulation/Distribution Line (A/D).

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::indicator::Indicator;

/// Accumulation/Distribution line, computed in `Decimal`: cumulative
/// `((C - L) - (H - C)) / (H - L) * V`, contributing 0 when `high == low`.
///
/// Uses the standard close-location value (unlike [`crate::indicators::Mfi::multiplier`]).
#[derive(Clone, Debug, Default)]
pub struct AccumulationDistribution {
    value: Decimal,
}

impl AccumulationDistribution {
    /// Creates an A/D accumulator at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one bar as raw `Decimal` values; always returns the running total.
    pub fn update_hlcv(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
    ) -> Decimal {
        let range = high - low;
        if !range.is_zero() {
            self.value += ((close - low) - (high - close)) / range * volume;
        }
        self.value
    }
}

impl Indicator for AccumulationDistribution {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        Some(self.update_hlcv(
            bar.high.value(),
            bar.low.value(),
            bar.close.value(),
            bar.volume.value(),
        ))
    }

    fn value(&self) -> Option<Decimal> {
        Some(self.value)
    }

    fn reset(&mut self) {
        self.value = Decimal::ZERO;
    }
}
