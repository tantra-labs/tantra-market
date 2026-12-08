//! Know Sure Thing (KST) — Martin Pring, TradingView semantics.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::{Indicator, ParamError};

/// A running simple moving average over the last `period` values.
#[derive(Clone, Debug)]
struct SmaWindow {
    period: usize,
    buf: VecDeque<Decimal>,
}

impl SmaWindow {
    fn new(period: usize) -> Self {
        Self {
            period,
            buf: VecDeque::with_capacity(period + 1),
        }
    }

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.buf.push_back(x);
        if self.buf.len() > self.period {
            self.buf.pop_front();
        }
        (self.buf.len() == self.period)
            .then(|| self.buf.iter().copied().sum::<Decimal>() / Decimal::from(self.period))
    }

    fn reset(&mut self) {
        self.buf.clear();
    }
}

/// One ROC -> SMA pipeline (a smoothed rate of change).
#[derive(Clone, Debug)]
struct RocSmaPipeline {
    roc_period: usize,
    prices: VecDeque<Decimal>,
    sma: SmaWindow,
}

impl RocSmaPipeline {
    fn new(roc_period: usize, sma_period: usize) -> Self {
        Self {
            roc_period,
            prices: VecDeque::with_capacity(roc_period + 1),
            sma: SmaWindow::new(sma_period),
        }
    }

    /// Percent ROC against the close `roc_period` bars ago (a zero base yields no ROC), then SMA.
    fn update(&mut self, price: Decimal) -> Option<Decimal> {
        self.prices.push_back(price);
        if self.prices.len() > self.roc_period + 1 {
            self.prices.pop_front();
        }
        if self.prices.len() != self.roc_period + 1 {
            return None;
        }
        let oldest = self.prices.front().copied()?;
        if oldest.is_zero() {
            return None;
        }
        let roc = (price - oldest) / oldest * Decimal::ONE_HUNDRED;
        self.sma.update(roc)
    }

    fn reset(&mut self) {
        self.prices.clear();
        self.sma.reset();
    }
}

/// A KST reading: the weighted sum of smoothed rates of change and its SMA signal line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KstValue {
    /// `1*S1 + 2*S2 + 3*S3 + 4*S4`.
    pub kst: Decimal,
    /// SMA of `kst` over the signal period.
    pub signal: Decimal,
}

/// Know Sure Thing (KST), computed in `Decimal` with TradingView / wheel semantics.
///
/// Four legs `Sma(Roc(roc_i), sma_i)` combine as `kst = 1*s1 + 2*s2 + 3*s3 + 4*s4`; the signal
/// line is `Sma(kst, signal)`. A reading exists once the signal line exists
/// (defaults 10/15/20/30, 10/10/10/15, 9: the 53rd close).
#[derive(Clone, Debug)]
pub struct Kst {
    legs: [RocSmaPipeline; 4],
    signal: SmaWindow,
    last: Option<KstValue>,
}

impl Default for Kst {
    fn default() -> Self {
        Self::new()
    }
}

impl Kst {
    /// Creates a KST with the standard 10/15/20/30 ROC, 10/10/10/15 SMA and 9 signal periods.
    pub fn new() -> Self {
        Self {
            legs: [
                RocSmaPipeline::new(10, 10),
                RocSmaPipeline::new(15, 10),
                RocSmaPipeline::new(20, 10),
                RocSmaPipeline::new(30, 15),
            ],
            signal: SmaWindow::new(9),
            last: None,
        }
    }

    /// Creates a KST with explicit periods.
    ///
    /// # Errors
    ///
    /// [`ParamError`] if any period is zero.
    pub fn with_periods(
        roc: [usize; 4],
        sma: [usize; 4],
        signal: usize,
    ) -> Result<Self, ParamError> {
        if roc.iter().chain(sma.iter()).any(|p| *p == 0) || signal == 0 {
            return Err(ParamError("KST periods must be >= 1"));
        }
        Ok(Self {
            legs: [
                RocSmaPipeline::new(roc[0], sma[0]),
                RocSmaPipeline::new(roc[1], sma[1]),
                RocSmaPipeline::new(roc[2], sma[2]),
                RocSmaPipeline::new(roc[3], sma[3]),
            ],
            signal: SmaWindow::new(signal),
            last: None,
        })
    }

    /// Feeds one close and returns the KST and signal once both exist.
    pub fn update_kst(&mut self, close: Decimal) -> Option<KstValue> {
        // Every leg must see every close regardless of readiness.
        let parts = self.legs.each_mut().map(|leg| leg.update(close));
        let [Some(r1), Some(r2), Some(r3), Some(r4)] = parts else {
            return None;
        };
        let kst = r1 + Decimal::TWO * r2 + Decimal::from(3) * r3 + Decimal::from(4) * r4;
        let signal = self.signal.update(kst)?;
        let v = KstValue { kst, signal };
        self.last = Some(v);
        Some(v)
    }

    /// The latest full reading.
    pub fn last_value(&self) -> Option<KstValue> {
        self.last
    }
}

impl Indicator for Kst {
    type Input<'a> = Decimal;
    type Output = Decimal;

    /// Returns the KST line (not the signal) once the signal line exists.
    fn update(&mut self, price: Decimal) -> Option<Decimal> {
        self.update_kst(price).map(|v| v.kst)
    }

    fn value(&self) -> Option<Decimal> {
        self.last.map(|v| v.kst)
    }

    fn reset(&mut self) {
        for leg in &mut self.legs {
            leg.reset();
        }
        self.signal.reset();
        self.last = None;
    }
}
