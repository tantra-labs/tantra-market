//! Stochastic KDJ.

use std::collections::VecDeque;

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;
use crate::indicators::rma::Rma;
use crate::indicators::sma::Sma;
use crate::indicators::wma::Wma;

/// Smoothing used for the K and D lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KdjMa {
    /// Simple moving average.
    Sma,
    /// SMA-seeded exponential moving average.
    Ema,
    /// Wilder smoothing.
    Rma,
    /// Linearly weighted moving average.
    Wma,
}

#[derive(Clone, Debug)]
enum Smoother {
    Sma(Sma),
    Ema(Ema),
    Rma(Rma),
    Wma(Wma),
}

impl Smoother {
    fn new(kind: KdjMa, period: usize) -> Self {
        match kind {
            KdjMa::Sma => Self::Sma(Sma::new(period)),
            KdjMa::Ema => Self::Ema(Ema::with_seed(period, EmaSeed::Sma)),
            KdjMa::Rma => Self::Rma(Rma::new(period)),
            KdjMa::Wma => Self::Wma(Wma::new(period)),
        }
    }

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        match self {
            Self::Sma(m) => m.update(x),
            Self::Ema(m) => m.update(x),
            Self::Rma(m) => m.update(x),
            Self::Wma(m) => m.update(x),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Sma(m) => m.reset(),
            Self::Ema(m) => m.reset(),
            Self::Rma(m) => m.reset(),
            Self::Wma(m) => m.reset(),
        }
    }
}

/// K, D and J lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdjValue {
    /// `MA(RSV, slowk)`.
    pub k: Decimal,
    /// `MA(K, slowd)`.
    pub d: Decimal,
    /// `3K - 2D`.
    pub j: Decimal,
}

/// Stochastic KDJ, in `Decimal`: `RSV` over `fastk` bars (0 on a flat window), `K = MA(RSV)`,
/// `D = MA(K)`, `J = 3K - 2D`.
#[derive(Clone, Debug)]
pub struct Kdj {
    fastk: usize,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    k: Smoother,
    d: Smoother,
    last: Option<KdjValue>,
}

impl Kdj {
    /// Creates a KDJ.
    ///
    /// # Panics
    ///
    /// Panics if any length is zero.
    pub fn new(fastk: usize, slowk: usize, slowd: usize, k_ma: KdjMa, d_ma: KdjMa) -> Self {
        assert!(fastk > 0, "Kdj fastk must be positive");
        Self {
            fastk,
            highs: VecDeque::with_capacity(fastk),
            lows: VecDeque::with_capacity(fastk),
            k: Smoother::new(k_ma, slowk),
            d: Smoother::new(d_ma, slowd),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` values.
    pub fn update_hlc(&mut self, high: Decimal, low: Decimal, close: Decimal) -> Option<KdjValue> {
        self.highs.push_back(high);
        self.lows.push_back(low);
        if self.highs.len() > self.fastk {
            self.highs.pop_front();
            self.lows.pop_front();
        }
        if self.highs.len() < self.fastk {
            return None;
        }
        let hh = self.highs.iter().copied().max()?;
        let ll = self.lows.iter().copied().min()?;
        let rsv = if hh != ll {
            (close - ll) / (hh - ll) * Decimal::ONE_HUNDRED
        } else {
            Decimal::ZERO
        };
        let k = self.k.update(rsv)?;
        let d = self.d.update(k)?;
        self.last = Some(KdjValue {
            k,
            d,
            j: Decimal::from(3) * k - Decimal::TWO * d,
        });
        self.last
    }
}

impl Indicator for Kdj {
    type Input<'a> = &'a Bar;
    type Output = KdjValue;

    fn update(&mut self, bar: &Bar) -> Option<KdjValue> {
        self.update_hlc(bar.high.value(), bar.low.value(), bar.close.value())
    }

    fn value(&self) -> Option<KdjValue> {
        self.last
    }

    fn reset(&mut self) {
        self.highs.clear();
        self.lows.clear();
        self.k.reset();
        self.d.reset();
        self.last = None;
    }
}
