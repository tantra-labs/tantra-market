//! Volume-Weighted Moving Average (VWMA).

use std::collections::VecDeque;

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::indicator::Indicator;

/// VWMA, computed in `Decimal`: `Σ(close * volume) / Σ volume` over the last `period` bars.
///
/// If the window's total volume is zero the latest close is returned. The first value appears
/// after `period` bars.
#[derive(Clone, Debug)]
pub struct Vwma {
    period: usize,
    cv: VecDeque<Decimal>,
    vol: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Vwma {
    /// Creates a VWMA over `period` bars.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "VWMA period must be positive");
        Self {
            period,
            cv: VecDeque::with_capacity(period),
            vol: VecDeque::with_capacity(period),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Feeds one bar as raw `Decimal` `close`/`volume`.
    pub fn update_cv(&mut self, close: Decimal, volume: Decimal) -> Option<Decimal> {
        self.cv.push_back(close * volume);
        self.vol.push_back(volume);
        if self.cv.len() > self.period {
            self.cv.pop_front();
            self.vol.pop_front();
        }
        if self.cv.len() < self.period {
            return None;
        }
        let vol: Decimal = self.vol.iter().copied().sum();
        let v = if vol.is_zero() {
            close
        } else {
            self.cv.iter().copied().sum::<Decimal>() / vol
        };
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for Vwma {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_cv(bar.close.value(), bar.volume.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.cv.clear();
        self.vol.clear();
        self.last = None;
    }
}
