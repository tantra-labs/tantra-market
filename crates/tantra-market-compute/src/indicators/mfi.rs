//! Money Flow Index (MFI).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// Standard (TradingView) Money Flow Index, computed in `Decimal`.
///
/// Typical price `tp = (H + L + C) / 3`, raw flow `tp * volume`, classified as
/// positive/negative by `tp` against the previous bar's `tp` (unchanged `tp`
/// counts as neither). `MFI = 100 − 100 / (1 + Σpositive / Σnegative)` over the
/// last `period` flows, so the first value appears after `period + 1` bars. No
/// flow at all yields 50, only positive flow 100, only negative flow 0.
#[derive(Clone, Debug)]
pub struct Mfi {
    period: usize,
    prev_tp: Option<Decimal>,
    pos: VecDeque<Decimal>,
    neg: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Mfi {
    /// Creates an MFI over `period` bars.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "MFI period must be positive");
        Self {
            period,
            prev_tp: None,
            pos: VecDeque::with_capacity(period),
            neg: VecDeque::with_capacity(period),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// The Chaikin-style close-location multiplier `((C − L) − (H − C)) / (H − L)`,
    /// zero when the bar has no range. Used by `ChaikinMoneyFlow`, not by MFI itself.
    pub fn multiplier(high: Decimal, low: Decimal, close: Decimal) -> Decimal {
        let range = high - low;
        if range <= Decimal::ZERO {
            Decimal::ZERO
        } else {
            ((close - low) - (high - close)) / range
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`/`close`/`volume`.
    pub fn update_hlcv(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
    ) -> Option<Decimal> {
        let tp = (high + low + close) / Decimal::from(3);
        let prev = self.prev_tp.replace(tp)?;
        let raw = tp * volume;
        self.pos
            .push_back(if tp > prev { raw } else { Decimal::ZERO });
        self.neg
            .push_back(if tp < prev { raw } else { Decimal::ZERO });
        if self.pos.len() > self.period {
            self.pos.pop_front();
            self.neg.pop_front();
        }
        if self.pos.len() < self.period {
            return None;
        }
        let positive: Decimal = self.pos.iter().copied().sum();
        let negative: Decimal = self.neg.iter().copied().sum();
        let hundred = Decimal::from(100);
        let v = if negative.is_zero() {
            if positive.is_zero() {
                Decimal::from(50)
            } else {
                hundred
            }
        } else {
            hundred - hundred / (Decimal::ONE + positive / negative)
        };
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for Mfi {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<Decimal> {
        self.update_hlcv(
            bar.high.value(),
            bar.low.value(),
            bar.close.value(),
            bar.volume.value(),
        )
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.prev_tp = None;
        self.pos.clear();
        self.neg.clear();
        self.last = None;
    }
}
