//! Linearly Weighted Moving Average (WMA).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::{Indicator, ParamError};

/// Linearly weighted moving average, computed in `Decimal`.
///
/// Weights are `1..=period`, oldest to newest, so the newest input weighs most. The first
/// value appears after `period` inputs.
#[derive(Clone, Debug)]
pub struct Wma {
    period: usize,
    window: VecDeque<Decimal>,
    den: Decimal,
    last: Option<Decimal>,
}

impl Wma {
    /// Fallible constructor returning [`ParamError`] if `period == 0`.
    pub fn try_new(period: usize) -> Result<Self, ParamError> {
        if period == 0 {
            return Err(ParamError("WMA period must be positive"));
        }
        Ok(Self {
            period,
            window: VecDeque::with_capacity(period),
            den: Decimal::from(period * (period + 1) / 2),
            last: None,
        })
    }

    /// Creates a WMA over `period` samples.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        Self::try_new(period).expect("WMA period must be positive")
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Wma {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.window.push_back(x);
        if self.window.len() > self.period {
            self.window.pop_front();
        }
        if self.window.len() < self.period {
            return None;
        }
        let num: Decimal = self
            .window
            .iter()
            .enumerate()
            .map(|(i, v)| Decimal::from(i + 1) * *v)
            .sum();
        let v = num / self.den;
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.window.clear();
        self.last = None;
    }
}
