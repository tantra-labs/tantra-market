//! Market-breadth indicators over plain `Decimal` counts and volumes (no bars).

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;
use crate::indicators::sma::Sma;

/// Cumulative `advances - declines`; the first value is the first bar's net advances.
#[derive(Clone, Debug, Default)]
pub struct AdvanceDeclineLine {
    total: Decimal,
    seen: bool,
}

impl AdvanceDeclineLine {
    /// Creates an empty line.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one `(advances, declines)` pair.
    pub fn update_pair(&mut self, advances: Decimal, declines: Decimal) -> Decimal {
        self.total += advances - declines;
        self.seen = true;
        self.total
    }
}

impl Indicator for AdvanceDeclineLine {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (a, d): (Decimal, Decimal)) -> Option<Decimal> {
        Some(self.update_pair(a, d))
    }

    fn value(&self) -> Option<Decimal> {
        self.seen.then_some(self.total)
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// McClellan oscillator: `EMA(fast) - EMA(slow)` of net advances, both seeded with the first
/// value, so bar 1 is `0` and a value exists from then on.
#[derive(Clone, Debug)]
pub struct McClellanOscillator {
    fast: Ema,
    slow: Ema,
    last: Option<Decimal>,
}

impl McClellanOscillator {
    /// Creates an oscillator.
    ///
    /// # Panics
    ///
    /// Panics unless `1 <= fast < slow`.
    pub fn new(fast: usize, slow: usize) -> Self {
        assert!(fast >= 1 && fast < slow, "McClellan needs 1 <= fast < slow");
        Self {
            fast: Ema::with_seed(fast, EmaSeed::First),
            slow: Ema::with_seed(slow, EmaSeed::First),
            last: None,
        }
    }

    /// Feeds one `(advances, declines)` pair.
    pub fn update_pair(&mut self, advances: Decimal, declines: Decimal) -> Decimal {
        let net = advances - declines;
        let v = match (self.fast.update(net), self.slow.update(net)) {
            (Some(f), Some(s)) => f - s,
            _ => Decimal::ZERO,
        };
        self.last = Some(v);
        v
    }
}

impl Indicator for McClellanOscillator {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (a, d): (Decimal, Decimal)) -> Option<Decimal> {
        Some(self.update_pair(a, d))
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.fast.reset();
        self.slow.reset();
        self.last = None;
    }
}

/// Arms index: `(advances / declines) / (adv_volume / dec_volume)`; the neutral `1` if declines,
/// adv_volume or dec_volume is `<= 0`.
#[derive(Clone, Debug, Default)]
pub struct Trin {
    last: Option<Decimal>,
}

impl Trin {
    /// Creates a TRIN.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one breadth observation.
    pub fn update_breadth(
        &mut self,
        advances: Decimal,
        declines: Decimal,
        adv_volume: Decimal,
        dec_volume: Decimal,
    ) -> Decimal {
        let v = if declines <= Decimal::ZERO
            || adv_volume <= Decimal::ZERO
            || dec_volume <= Decimal::ZERO
        {
            Decimal::ONE
        } else {
            (advances / declines) / (adv_volume / dec_volume)
        };
        self.last = Some(v);
        v
    }
}

impl Indicator for Trin {
    type Input<'a> = (Decimal, Decimal, Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (a, d, av, dv): (Decimal, Decimal, Decimal, Decimal)) -> Option<Decimal> {
        Some(self.update_breadth(a, d, av, dv))
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.last = None;
    }
}

/// Advancing volume / declining volume; the neutral `1` when declining volume is `<= 0`.
#[derive(Clone, Debug, Default)]
pub struct UpDownVolumeRatio {
    last: Option<Decimal>,
}

impl UpDownVolumeRatio {
    /// Creates a ratio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one `(adv_volume, dec_volume)` pair.
    pub fn update_pair(&mut self, adv_volume: Decimal, dec_volume: Decimal) -> Decimal {
        let v = if dec_volume > Decimal::ZERO {
            adv_volume / dec_volume
        } else {
            Decimal::ONE
        };
        self.last = Some(v);
        v
    }
}

impl Indicator for UpDownVolumeRatio {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (a, d): (Decimal, Decimal)) -> Option<Decimal> {
        Some(self.update_pair(a, d))
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.last = None;
    }
}

/// `SMA(smoothing)` of the per-bar `put_volume / call_volume`; a bar with `call_volume <= 0`
/// counts as the neutral `1`.
#[derive(Clone, Debug)]
pub struct PutCallRatio {
    sma: Sma,
    last: Option<Decimal>,
}

impl PutCallRatio {
    /// Creates a put/call ratio.
    ///
    /// # Panics
    ///
    /// Panics if `smoothing` is zero.
    pub fn new(smoothing: usize) -> Self {
        Self {
            sma: Sma::new(smoothing),
            last: None,
        }
    }

    /// Feeds one `(put_volume, call_volume)` pair.
    pub fn update_pair(&mut self, put_volume: Decimal, call_volume: Decimal) -> Option<Decimal> {
        let r = if call_volume > Decimal::ZERO {
            put_volume / call_volume
        } else {
            Decimal::ONE
        };
        let v = self.sma.update(r)?;
        self.last = Some(v);
        self.last
    }
}

impl Indicator for PutCallRatio {
    type Input<'a> = (Decimal, Decimal);
    type Output = Decimal;

    fn update(&mut self, (p, c): (Decimal, Decimal)) -> Option<Decimal> {
        self.update_pair(p, c)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.sma.reset();
        self.last = None;
    }
}
