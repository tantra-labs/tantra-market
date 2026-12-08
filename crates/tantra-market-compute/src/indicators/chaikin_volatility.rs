//! Chaikin volatility.

use std::collections::VecDeque;

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// Chaikin volatility, in `Decimal`: percent rate of change over `roc_length` of the SMA-seeded
/// `EMA(high - low, length)`; `0` when the EMA `roc_length` bars ago is zero.
///
/// The first value appears after `length + roc_length` bars.
#[derive(Clone, Debug)]
pub struct ChaikinVolatility {
    roc_length: usize,
    ema: Ema,
    hist: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl ChaikinVolatility {
    /// Creates a Chaikin volatility indicator.
    ///
    /// # Panics
    ///
    /// Panics if `length` or `roc_length` is zero.
    pub fn new(length: usize, roc_length: usize) -> Self {
        assert!(
            roc_length > 0,
            "ChaikinVolatility roc_length must be positive"
        );
        Self {
            roc_length,
            ema: Ema::with_seed(length, EmaSeed::Sma),
            hist: VecDeque::with_capacity(roc_length + 1),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<Decimal> {
        let e = self.ema.update(high - low)?;
        self.hist.push_back(e);
        if self.hist.len() > self.roc_length + 1 {
            self.hist.pop_front();
        }
        if self.hist.len() <= self.roc_length {
            return None;
        }
        let old = *self.hist.front()?;
        let v = if old.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * (e - old) / old
        };
        self.last = Some(v);
        self.last
    }
}

impl Indicator for ChaikinVolatility {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_hl(bar.high.value(), bar.low.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.ema.reset();
        self.hist.clear();
        self.last = None;
    }
}
