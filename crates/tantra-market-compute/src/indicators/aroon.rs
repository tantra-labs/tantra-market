//! Aroon Up/Down.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// The two Aroon lines, in `[0, 100]`, computed in `Decimal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AroonValue {
    /// How recently the `period`-bar window hit its highest high.
    pub up: Decimal,
    /// How recently the `period`-bar window hit its lowest low.
    pub down: Decimal,
}

/// Aroon Up/Down, computed in `Decimal`.
///
/// `Aroon Up = 100 * (period − bars_since_highest_high) / period`, and
/// symmetrically for Down, over the last `period + 1` bars. A value near 100
/// means the extreme happened recently; near 0 means it happened long ago.
#[derive(Clone, Debug)]
pub struct Aroon {
    period: usize,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    last: Option<AroonValue>,
}

impl Aroon {
    /// Creates an Aroon over `period` bars.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero.
    pub fn new(period: usize) -> Self {
        assert!(period > 0, "Aroon period must be positive");
        Self {
            period,
            highs: VecDeque::with_capacity(period + 1),
            lows: VecDeque::with_capacity(period + 1),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<AroonValue> {
        self.highs.push_back(high);
        self.lows.push_back(low);
        if self.highs.len() > self.period + 1 {
            self.highs.pop_front();
            self.lows.pop_front();
        }
        if self.highs.len() < self.period + 1 {
            return None;
        }

        let n = self.highs.len();
        let max_high = self.highs.iter().copied().max().expect("non-empty window");
        let min_low = self.lows.iter().copied().min().expect("non-empty window");

        // Bars since the extreme, counting from the most recent bar (index n-1)
        // backwards; the most recent occurrence wins ties.
        let mut since_high = self.period;
        let mut since_low = self.period;
        for i in (0..n).rev() {
            if since_high == self.period && self.highs[i] == max_high {
                since_high = n - 1 - i;
            }
            if since_low == self.period && self.lows[i] == min_low {
                since_low = n - 1 - i;
            }
            if since_high != self.period && since_low != self.period {
                break;
            }
        }

        let p = Decimal::from(self.period);
        let hundred = Decimal::from(100);
        let v = AroonValue {
            up: hundred * (p - Decimal::from(since_high)) / p,
            down: hundred * (p - Decimal::from(since_low)) / p,
        };
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for Aroon {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = AroonValue;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<AroonValue> {
        self.update_hl(bar.high.value(), bar.low.value())
    }

    fn value(&self) -> Option<AroonValue> {
        self.last
    }

    fn reset(&mut self) {
        self.highs.clear();
        self.lows.clear();
        self.last = None;
    }
}
