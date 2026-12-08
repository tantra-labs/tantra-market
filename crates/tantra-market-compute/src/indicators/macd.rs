//! Moving Average Convergence Divergence.

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// The three series produced by [`Macd`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MacdValue {
    /// The MACD line: `fast_ema - slow_ema`.
    pub macd: Decimal,
    /// The signal line: EMA of the MACD line.
    pub signal: Decimal,
    /// `macd - signal`.
    pub histogram: Decimal,
}

/// MACD: fast EMA minus slow EMA, with an EMA of that difference as the
/// signal line, computed in `Decimal`.
///
/// With the default first-value seeding ([`EmaSeed::First`]) every EMA emits from
/// the first input, so MACD emits from the first input too; use
/// [`Macd::with_seed`] with [`EmaSeed::Sma`] for the classic warm-up of
/// `slow + signal - 1` inputs.
///
/// ```
/// use rust_decimal::Decimal;
/// use tantra_market_compute::indicators::{Indicator, Macd};
///
/// let mut macd = Macd::new(2, 4, 2);
/// for x in 1..=20 {
///     macd.update(Decimal::from(x));
/// }
/// let v = macd.value().unwrap();
/// assert!(v.macd > Decimal::ZERO);
/// assert!((v.histogram - (v.macd - v.signal)).abs() < Decimal::new(1, 12));
/// ```
#[derive(Clone, Debug)]
pub struct Macd {
    fast: Ema,
    slow: Ema,
    signal: Ema,
    last: Option<MacdValue>,
}

impl Macd {
    /// Creates a MACD with the given fast, slow, and signal periods.
    ///
    /// # Panics
    ///
    /// Panics if `fast >= slow` or if any period is zero.
    pub fn new(fast: usize, slow: usize, signal: usize) -> Self {
        Self::with_seed(fast, slow, signal, EmaSeed::First)
    }

    /// Creates a MACD whose three EMAs use the given seed mode.
    ///
    /// # Panics
    ///
    /// Panics if `fast >= slow` or if any period is zero.
    pub fn with_seed(fast: usize, slow: usize, signal: usize, seed: EmaSeed) -> Self {
        assert!(
            fast > 0 && slow > 0 && signal > 0,
            "MACD periods must be positive"
        );
        assert!(
            fast < slow,
            "MACD fast period must be less than slow period"
        );
        Self {
            fast: Ema::with_seed(fast, seed),
            slow: Ema::with_seed(slow, seed),
            signal: Ema::with_seed(signal, seed),
            last: None,
        }
    }

    /// Returns the fast EMA period.
    pub fn fast_period(&self) -> usize {
        self.fast.period()
    }

    /// Returns the slow EMA period.
    pub fn slow_period(&self) -> usize {
        self.slow.period()
    }

    /// Returns the signal EMA period.
    pub fn signal_period(&self) -> usize {
        self.signal.period()
    }
}

impl Indicator for Macd {
    type Input<'a> = Decimal;
    type Output = MacdValue;

    fn update(&mut self, input: Decimal) -> Option<MacdValue> {
        // Both EMAs must see every input, regardless of whether the other
        // has primed yet. Combining them with `?` inside one expression
        // would short-circuit and starve the slow EMA during fast's warmup.
        let fast = self.fast.update(input);
        let slow = self.slow.update(input);
        let macd = fast? - slow?;

        let signal = self.signal.update(macd)?;
        let v = MacdValue {
            macd,
            signal,
            histogram: macd - signal,
        };
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<MacdValue> {
        self.last
    }

    fn reset(&mut self) {
        self.fast.reset();
        self.slow.reset();
        self.signal.reset();
        self.last = None;
    }
}
