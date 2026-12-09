//! Exponential Moving Average.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::indicators::indicator::{Indicator, ParamError};
use crate::indicators::sma::Sma;

/// An exponential moving average, computed in `Decimal`.
///
/// By default ([`EmaSeed::First`]) the first input becomes the value
/// immediately and the recursion `alpha * x + (1 - alpha) * prev`, with
/// `alpha = 2 / (period + 1)`, starts from the second input; this matches the
/// Python `tantra_library` EMA.
///
/// With [`EmaSeed::Sma`] (see [`Ema::with_seed`]) the EMA is instead seeded
/// with the SMA of the first `period` inputs (no output before that), the
/// formulation used by most charting platforms.
///
/// ```
/// use rust_decimal::Decimal;
/// use tantra_market_compute::indicators::{Ema, Indicator};
///
/// let mut ema = Ema::new(3);
/// assert_eq!(ema.update(Decimal::from(1)), Some(Decimal::from(1)));   // first-value seed
/// assert_eq!(ema.update(Decimal::from(2)), Some(Decimal::new(15, 1))); // 0.5*2 + 0.5*1
/// assert_eq!(ema.update(Decimal::from(3)), Some(Decimal::new(225, 2))); // 0.5*3 + 0.5*1.5
/// ```
#[derive(Clone, Debug)]
pub struct Ema {
    period: usize,
    alpha: Decimal,
    seed: Sma,
    seed_mode: EmaSeed,
    prev: Option<Decimal>,
}

/// How an [`Ema`] initialises its first value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EmaSeed {
    /// Seed with the SMA of the first `period` inputs (no output before that).
    Sma,
    /// Use the first input as the value immediately (emits from the first row).
    #[default]
    First,
}

impl Ema {
    /// Fallible constructor returning [`ParamError`] if `period == 0`.
    pub fn try_new(period: usize) -> Result<Self, ParamError> {
        Self::try_with_seed(period, EmaSeed::First)
    }

    /// Fallible constructor with explicit seed mode.
    pub fn try_with_seed(period: usize, seed: EmaSeed) -> Result<Self, ParamError> {
        if period == 0 {
            return Err(ParamError("EMA period must be positive"));
        }
        Ok(Self {
            period,
            alpha: Decimal::TWO / (Decimal::from(period) + Decimal::ONE),
            seed: Sma::try_new(period)?,
            seed_mode: seed,
            prev: None,
        })
    }

    /// Creates an EMA over `period` samples, first-value seeded.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        Self::try_new(period).expect("EMA period must be positive")
    }

    /// Creates an EMA over `period` samples with an explicit seed mode.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn with_seed(period: usize, seed: EmaSeed) -> Self {
        Self::try_with_seed(period, seed).expect("EMA period must be positive")
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// `f64` presentation shim over [`Indicator::update`].
    ///
    /// For chart presentation surfaces only; financial math must use the `Decimal` input.
    /// Non-finite inputs return `None` without mutating state.
    pub fn update_f64(&mut self, price: f64) -> Option<f64> {
        let p = Decimal::try_from(price).ok()?;
        self.update(p).and_then(|v| v.to_f64())
    }
}

impl Indicator for Ema {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, input: Decimal) -> Option<Decimal> {
        if let Some(prev) = self.prev {
            let next = self.alpha * input + (Decimal::ONE - self.alpha) * prev;
            self.prev = Some(next);
            Some(next)
        } else if self.seed_mode == EmaSeed::First {
            self.prev = Some(input);
            Some(input)
        } else if let Some(seed) = self.seed.update(input) {
            self.prev = Some(seed);
            Some(seed)
        } else {
            None
        }
    }

    fn value(&self) -> Option<Decimal> {
        self.prev
    }

    fn reset(&mut self) {
        self.seed.reset();
        self.prev = None;
    }
}
