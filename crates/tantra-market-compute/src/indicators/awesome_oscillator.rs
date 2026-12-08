//! Awesome Oscillator (AO).

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::indicator::Indicator;
use crate::indicators::sma::Sma;

/// Awesome Oscillator, computed in `Decimal`: `SMA(fast) - SMA(slow)` of the median price
/// `(high + low) / 2`. The first value appears after `max(fast, slow)` bars.
#[derive(Clone, Debug)]
pub struct AwesomeOscillator {
    fast: Sma,
    slow: Sma,
    last: Option<Decimal>,
}

impl AwesomeOscillator {
    /// Creates an AO with the given SMA periods (conventionally 5 and 34).
    ///
    /// # Panics
    ///
    /// Panics if either period is zero.
    pub fn new(fast: usize, slow: usize) -> Self {
        assert!(fast > 0 && slow > 0, "AO periods must be positive");
        Self {
            fast: Sma::new(fast),
            slow: Sma::new(slow),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<Decimal> {
        let m = (high + low) / Decimal::TWO;
        let f = self.fast.update(m);
        let s = self.slow.update(m);
        let v = f? - s?;
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for AwesomeOscillator {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_hl(bar.high.value(), bar.low.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.fast.reset();
        self.slow.reset();
        self.last = None;
    }
}
