//! Moving Average Convergence Divergence.

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::{Indicator, ParamError};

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
    /// Fallible constructor returning [`ParamError`] if any period is zero or `fast >= slow`.
    pub fn try_new(fast: usize, slow: usize, signal: usize) -> Result<Self, ParamError> {
        Self::try_with_seed(fast, slow, signal, EmaSeed::First)
    }

    /// Fallible constructor with explicit seed mode.
    pub fn try_with_seed(
        fast: usize,
        slow: usize,
        signal: usize,
        seed: EmaSeed,
    ) -> Result<Self, ParamError> {
        if fast == 0 || slow == 0 || signal == 0 {
            return Err(ParamError("MACD periods must be positive"));
        }
        if fast >= slow {
            return Err(ParamError("MACD fast period must be less than slow period"));
        }
        Ok(Self {
            fast: Ema::try_with_seed(fast, seed)?,
            slow: Ema::try_with_seed(slow, seed)?,
            signal: Ema::try_with_seed(signal, seed)?,
            last: None,
        })
    }

    /// Creates a MACD with the given fast, slow, and signal periods.
    ///
    /// # Panics
    ///
    /// Panics if `fast >= slow` or if any period is zero.
    pub fn new(fast: usize, slow: usize, signal: usize) -> Self {
        Self::try_new(fast, slow, signal).expect("invalid MACD parameters")
    }

    /// Creates a MACD whose three EMAs use the given seed mode.
    ///
    /// # Panics
    ///
    /// Panics if `fast >= slow` or if any period is zero.
    pub fn with_seed(fast: usize, slow: usize, signal: usize, seed: EmaSeed) -> Self {
        Self::try_with_seed(fast, slow, signal, seed).expect("invalid MACD parameters")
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
