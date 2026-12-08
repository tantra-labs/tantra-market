//! Mass Index (Donald Dorsey).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::ema::Ema;
use crate::indicators::indicator::{Indicator, ParamError};

/// Mass Index, computed in `Decimal`.
///
/// `Σᵢ ratio[i]` over the last `period` ratios, where
/// `ratio = EMA(9, range) / EMA(9, EMA(9, range))` and `range = high − low`.
/// Both EMAs are first-value seeded, so a ratio exists from the first bar and
/// the first value appears on bar `period` (a zero denominator yields a ratio
/// of `0`). A value above `27` is the classic
/// "reversal bulge" signal.
#[derive(Clone, Debug)]
pub struct MassIndex {
    period: usize,
    ema_range: Ema,
    ema_ema_range: Ema,
    ratios: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl MassIndex {
    /// Creates a Mass Index over `period` ratios.
    ///
    /// # Errors
    ///
    /// [`ParamError`] if `period` is zero.
    pub fn try_new(period: usize) -> Result<Self, ParamError> {
        if period == 0 {
            return Err(ParamError("Mass Index period must be positive"));
        }
        Ok(Self::new(period))
    }

    /// Creates a Mass Index over `period` ratios.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero (use [`MassIndex::try_new`] to handle it).
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "Mass Index period must be positive");
        Self {
            period,
            ema_range: Ema::new(9),
            ema_ema_range: Ema::new(9),
            ratios: VecDeque::with_capacity(period),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Feeds one bar given as raw `Decimal` `high`/`low` and returns the Mass Index once
    /// warmed up. Identical to [`Indicator::update`] on a bar with those
    /// fields; the close is unused.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<Decimal> {
        let range = (high - low).max(Decimal::ZERO);
        let e1 = self.ema_range.update(range)?;
        let e2 = self.ema_ema_range.update(e1)?;
        let ratio = if e2.is_zero() { Decimal::ZERO } else { e1 / e2 };

        self.ratios.push_back(ratio);
        if self.ratios.len() > self.period {
            self.ratios.pop_front();
        }
        if self.ratios.len() < self.period {
            return None;
        }
        let v: Decimal = self.ratios.iter().copied().sum();
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for MassIndex {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<Decimal> {
        self.update_hl(bar.high.value(), bar.low.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.ema_range.reset();
        self.ema_ema_range.reset();
        self.ratios.clear();
        self.last = None;
    }
}
