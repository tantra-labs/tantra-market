//! Kaufman Adaptive Moving Average (KAMA).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// KAMA, computed in `Decimal`.
///
/// `er = |c - c[n]| / Σ|Δc|` over `period` steps (0 when there is no movement),
/// `sc = (er * (fast_a - slow_a) + slow_a)^2`, `kama += sc * (c - kama)`, with
/// `fast_a = 2 / (fast + 1)` and `slow_a = 2 / (slow + 1)`. The recursion is seeded with the
/// close just before the first computed bar, so the first value appears after `period + 1`
/// inputs.
#[derive(Clone, Debug)]
pub struct Kama {
    period: usize,
    fast_a: Decimal,
    slow_a: Decimal,
    window: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl Kama {
    /// Creates a KAMA with efficiency window `period` and smoothing bounds `fast < slow`.
    ///
    /// # Panics
    ///
    /// Panics if `period` or `fast` is zero, or if `fast >= slow`.
    pub fn new(period: usize, fast: usize, slow: usize) -> Self {
        assert!(period > 0, "KAMA period must be positive");
        assert!(
            fast > 0 && fast < slow,
            "KAMA fast must be positive and less than slow"
        );
        Self {
            period,
            fast_a: Decimal::TWO / Decimal::from(fast + 1),
            slow_a: Decimal::TWO / Decimal::from(slow + 1),
            window: VecDeque::with_capacity(period + 1),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }
}

impl Indicator for Kama {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.window.push_back(x);
        if self.window.len() > self.period + 1 {
            self.window.pop_front();
        }
        if self.window.len() < self.period + 1 {
            return None;
        }
        let path: Decimal = self
            .window
            .iter()
            .zip(self.window.iter().skip(1))
            .map(|(a, b)| (*b - *a).abs())
            .sum();
        let er = if path > Decimal::ZERO {
            (x - self.window[0]).abs() / path
        } else {
            Decimal::ZERO
        };
        let s = er * (self.fast_a - self.slow_a) + self.slow_a;
        let sc = s * s;
        let prev = self.last.unwrap_or(self.window[self.window.len() - 2]);
        let v = prev + sc * (x - prev);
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
