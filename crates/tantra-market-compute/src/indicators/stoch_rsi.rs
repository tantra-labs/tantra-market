//! Stochastic RSI.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;
use crate::indicators::rsi::Rsi;
use crate::indicators::sma::Sma;

/// `%K` and `%D` of the Stochastic RSI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StochRsiValue {
    /// `SMA(raw, k_smooth)`.
    pub k: Decimal,
    /// `SMA(k, d_smooth)`.
    pub d: Decimal,
}

/// Stochastic of the Wilder RSI over `stoch_length`: `raw = 100 * (rsi - min) / (max - min)` (0 on a
/// flat window), `K = SMA(raw, k_smooth)`, `D = SMA(K, d_smooth)`, in `Decimal`.
#[derive(Clone, Debug)]
pub struct StochRsi {
    rsi: Rsi,
    stoch_length: usize,
    window: VecDeque<Decimal>,
    k: Sma,
    d: Sma,
    last: Option<StochRsiValue>,
}

impl StochRsi {
    /// Creates a Stochastic RSI.
    ///
    /// # Panics
    ///
    /// Panics if any length is zero.
    pub fn new(rsi_length: usize, stoch_length: usize, k_smooth: usize, d_smooth: usize) -> Self {
        assert!(stoch_length > 0, "StochRsi stoch_length must be positive");
        Self {
            rsi: Rsi::new(rsi_length),
            stoch_length,
            window: VecDeque::with_capacity(stoch_length),
            k: Sma::new(k_smooth),
            d: Sma::new(d_smooth),
            last: None,
        }
    }
}

impl Indicator for StochRsi {
    type Input<'a> = Decimal;
    type Output = StochRsiValue;

    fn update(&mut self, close: Decimal) -> Option<StochRsiValue> {
        let r = self.rsi.update(close)?;
        self.window.push_back(r);
        if self.window.len() > self.stoch_length {
            self.window.pop_front();
        }
        if self.window.len() < self.stoch_length {
            return None;
        }
        let hi = self.window.iter().copied().max()?;
        let lo = self.window.iter().copied().min()?;
        let raw = if hi != lo {
            Decimal::ONE_HUNDRED * (r - lo) / (hi - lo)
        } else {
            Decimal::ZERO
        };
        let k = self.k.update(raw)?;
        let d = self.d.update(k)?;
        self.last = Some(StochRsiValue { k, d });
        self.last
    }

    fn value(&self) -> Option<StochRsiValue> {
        self.last
    }

    fn reset(&mut self) {
        self.rsi.reset();
        self.window.clear();
        self.k.reset();
        self.d.reset();
        self.last = None;
    }
}
