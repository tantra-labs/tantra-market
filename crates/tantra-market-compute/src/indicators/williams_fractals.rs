//! Williams fractals.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// Fractal flags for the bar two positions back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WilliamsFractalsValue {
    /// `high[t-2]` is strictly greater than the two highs on each side.
    pub up: bool,
    /// `low[t-2]` is strictly lower than the two lows on each side.
    pub down: bool,
}

/// 5-bar Williams fractals, confirmed two bars late: the flags refer to bar `t-2`. The first value
/// appears after 5 bars. Feed with [`WilliamsFractals::update_hl`].
#[derive(Clone, Debug, Default)]
pub struct WilliamsFractals {
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    last: Option<WilliamsFractalsValue>,
}

impl WilliamsFractals {
    /// Creates a Williams-fractals detector.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one bar as raw `high`, `low`.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<WilliamsFractalsValue> {
        for (q, v) in [(&mut self.highs, high), (&mut self.lows, low)] {
            q.push_back(v);
            if q.len() > 5 {
                q.pop_front();
            }
        }
        if self.highs.len() < 5 {
            return None;
        }
        let (h, l) = (&self.highs, &self.lows);
        let side = [0usize, 1, 3, 4];
        let v = WilliamsFractalsValue {
            up: side.iter().all(|&i| h[2] > h[i]),
            down: side.iter().all(|&i| l[2] < l[i]),
        };
        self.last = Some(v);
        self.last
    }
}

impl Indicator for WilliamsFractals {
    type Input<'a> = (Decimal, Decimal);
    type Output = WilliamsFractalsValue;

    fn update(&mut self, (high, low): (Decimal, Decimal)) -> Option<WilliamsFractalsValue> {
        self.update_hl(high, low)
    }

    fn value(&self) -> Option<WilliamsFractalsValue> {
        self.last
    }

    fn reset(&mut self) {
        self.highs.clear();
        self.lows.clear();
        self.last = None;
    }
}
