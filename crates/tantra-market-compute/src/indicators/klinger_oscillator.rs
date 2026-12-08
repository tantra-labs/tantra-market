//! Klinger volume oscillator.

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// Output of [`KlingerOscillator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KlingerValue {
    /// `EMA(signed volume, fast) - EMA(signed volume, slow)`.
    pub klinger: Decimal,
    /// `EMA(klinger, signal)`.
    pub signal: Decimal,
}

/// Klinger oscillator (TradingView form), in `Decimal`: signed volume is `+V` when
/// `hlc3 >= previous hlc3` else `-V`; `klinger = EMA(sv, fast) - EMA(sv, slow)` and
/// `signal = EMA(klinger, signal)`, all SMA-seeded EMAs. The first bar has no previous `hlc3`, so
/// signed volume starts on bar 2. Feed with [`KlingerOscillator::update_hlcv`].
#[derive(Clone, Debug)]
pub struct KlingerOscillator {
    fast: Ema,
    slow: Ema,
    signal: Ema,
    prev_tp: Option<Decimal>,
    last: Option<KlingerValue>,
}

impl KlingerOscillator {
    /// Creates a Klinger oscillator.
    ///
    /// # Panics
    ///
    /// Panics if any period is zero.
    pub fn new(fast: usize, slow: usize, signal: usize) -> Self {
        Self {
            fast: Ema::with_seed(fast, EmaSeed::Sma),
            slow: Ema::with_seed(slow, EmaSeed::Sma),
            signal: Ema::with_seed(signal, EmaSeed::Sma),
            prev_tp: None,
            last: None,
        }
    }

    /// Feeds one bar as raw `high`, `low`, `close`, `volume`.
    pub fn update_hlcv(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
    ) -> Option<KlingerValue> {
        let tp = (high + low + close) / Decimal::from(3);
        let prev = self.prev_tp.replace(tp)?;
        let sv = if tp >= prev { volume } else { -volume };
        let (f, s) = (self.fast.update(sv), self.slow.update(sv));
        let k = f? - s?;
        let signal = self.signal.update(k)?;
        self.last = Some(KlingerValue { klinger: k, signal });
        self.last
    }
}

impl Indicator for KlingerOscillator {
    type Input<'a> = (Decimal, Decimal, Decimal, Decimal);
    type Output = KlingerValue;

    fn update(
        &mut self,
        (h, l, c, v): (Decimal, Decimal, Decimal, Decimal),
    ) -> Option<KlingerValue> {
        self.update_hlcv(h, l, c, v)
    }

    fn value(&self) -> Option<KlingerValue> {
        self.last
    }

    fn reset(&mut self) {
        self.fast.reset();
        self.slow.reset();
        self.signal.reset();
        self.prev_tp = None;
        self.last = None;
    }
}
