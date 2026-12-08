//! Rolling Fibonacci retracement levels.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// Retracement ratios, in output order: `0, 0.236, 0.382, 0.5, 0.618, 0.786, 1`.
pub const FIBONACCI_RATIOS: [Decimal; 7] = [
    Decimal::ZERO,
    Decimal::from_parts(236, 0, 0, false, 3),
    Decimal::from_parts(382, 0, 0, false, 3),
    Decimal::from_parts(5, 0, 0, false, 1),
    Decimal::from_parts(618, 0, 0, false, 3),
    Decimal::from_parts(786, 0, 0, false, 3),
    Decimal::ONE,
];

/// The seven levels `highest high - range * ratio` in [`FIBONACCI_RATIOS`] order
/// (`levels[0]` is the highest high, `levels[6]` the lowest low).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FibonacciValue {
    /// Level prices for the ratios `0, 0.236, 0.382, 0.5, 0.618, 0.786, 1`.
    pub levels: [Decimal; 7],
}

/// Fibonacci levels of the rolling `length`-bar range (window includes the current bar). Feed
/// with [`FibonacciRetracement::update_hl`].
#[derive(Clone, Debug)]
pub struct FibonacciRetracement {
    length: usize,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    last: Option<FibonacciValue>,
}

impl FibonacciRetracement {
    /// Creates a rolling Fibonacci retracement.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero.
    pub fn new(length: usize) -> Self {
        assert!(length > 0, "FibonacciRetracement length must be positive");
        Self {
            length,
            highs: VecDeque::with_capacity(length),
            lows: VecDeque::with_capacity(length),
            last: None,
        }
    }

    /// Feeds one bar as raw `high`, `low`.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<FibonacciValue> {
        for (q, v) in [(&mut self.highs, high), (&mut self.lows, low)] {
            q.push_back(v);
            if q.len() > self.length {
                q.pop_front();
            }
        }
        if self.highs.len() < self.length {
            return None;
        }
        let hi = self.highs.iter().copied().max().unwrap_or(high);
        let lo = self.lows.iter().copied().min().unwrap_or(low);
        let rng = hi - lo;
        let v = FibonacciValue {
            levels: FIBONACCI_RATIOS.map(|r| hi - rng * r),
        };
        self.last = Some(v);
        self.last
    }
}

impl Indicator for FibonacciRetracement {
    type Input<'a> = (Decimal, Decimal);
    type Output = FibonacciValue;

    fn update(&mut self, (high, low): (Decimal, Decimal)) -> Option<FibonacciValue> {
        self.update_hl(high, low)
    }

    fn value(&self) -> Option<FibonacciValue> {
        self.last
    }

    fn reset(&mut self) {
        self.highs.clear();
        self.lows.clear();
        self.last = None;
    }
}
