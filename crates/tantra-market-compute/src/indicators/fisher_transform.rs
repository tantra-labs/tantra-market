//! Fisher Transform (Ehlers), TradingView semantics.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::{Indicator, ParamError};

/// A Fisher Transform reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FisherValue {
    /// The Fisher line.
    pub fisher: Decimal,
    /// The trigger line: the previous bar's Fisher value.
    pub trigger: Decimal,
}

/// Fisher Transform (John Ehlers), computed in `Decimal`.
///
/// `hl2 = (high + low) / 2` is pushed into a `length` window; once full,
/// `v = 0.66 * ((hl2 - lo) / max(hi - lo, 0.001) - 0.5) + 0.67 * v_prev`, clamped to
/// `+/-0.999` beyond `+/-0.99`, and `fisher = 0.5 * ln((1 + v) / (1 - v)) + 0.5 * fisher_prev`.
/// The trigger is the previous Fisher value. `ln` is the `rust_decimal` series (golden parity
/// within 1e-12 absolute).
#[derive(Clone, Debug)]
pub struct FisherTransform {
    period: usize,
    window: VecDeque<Decimal>,
    prev_v: Decimal,
    prev_fish: Decimal,
    last: Option<FisherValue>,
}

impl FisherTransform {
    /// Creates a Fisher Transform over `length` bars.
    ///
    /// # Errors
    ///
    /// [`ParamError`] if `length` is zero.
    pub fn try_new(length: usize) -> Result<Self, ParamError> {
        if length == 0 {
            return Err(ParamError("Fisher period must be positive"));
        }
        Ok(Self {
            period: length,
            window: VecDeque::with_capacity(length + 1),
            prev_v: Decimal::ZERO,
            prev_fish: Decimal::ZERO,
            last: None,
        })
    }

    /// Creates a Fisher Transform over `period` samples.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero (use [`FisherTransform::try_new`] to handle it).
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "Fisher period must be positive");
        Self {
            period,
            window: VecDeque::with_capacity(period + 1),
            prev_v: Decimal::ZERO,
            prev_fish: Decimal::ZERO,
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Feeds one bar's high/low and returns the Fisher and trigger lines once the window is full.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<FisherValue> {
        let hl2 = (high + low) / Decimal::TWO;
        self.window.push_back(hl2);
        if self.window.len() > self.period {
            self.window.pop_front();
        }
        if self.window.len() < self.period {
            return None;
        }
        let hi = self.window.iter().copied().max()?;
        let lo = self.window.iter().copied().min()?;
        let range = (hi - lo).max(Decimal::new(1, 3));
        let mut v = Decimal::new(66, 2) * ((hl2 - lo) / range - Decimal::new(5, 1))
            + Decimal::new(67, 2) * self.prev_v;
        if v > Decimal::new(99, 2) {
            v = Decimal::new(999, 3);
        } else if v < Decimal::new(-99, 2) {
            v = Decimal::new(-999, 3);
        }
        let ln = ((Decimal::ONE + v) / (Decimal::ONE - v)).checked_ln()?;
        let fisher = Decimal::new(5, 1) * ln + Decimal::new(5, 1) * self.prev_fish;
        let value = FisherValue {
            fisher,
            trigger: self.prev_fish,
        };
        self.prev_v = v;
        self.prev_fish = fisher;
        self.last = Some(value);
        Some(value)
    }

    /// The latest full reading.
    pub fn last_value(&self) -> Option<FisherValue> {
        self.last
    }
}

impl Indicator for FisherTransform {
    type Input<'a> = Decimal;
    type Output = Decimal;

    /// Feeds a single price as both high and low (`hl2 = price`); returns the Fisher line.
    fn update(&mut self, price: Decimal) -> Option<Decimal> {
        self.update_hl(price, price).map(|v| v.fisher)
    }

    fn value(&self) -> Option<Decimal> {
        self.last.map(|v| v.fisher)
    }

    fn reset(&mut self) {
        self.window.clear();
        self.prev_v = Decimal::ZERO;
        self.prev_fish = Decimal::ZERO;
        self.last = None;
    }
}
