//! True Strength Index.

use rust_decimal::Decimal;

use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;

/// TSI line and its signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TsiValue {
    /// `100 * EMA_short(EMA_long(dx)) / EMA_short(EMA_long(|dx|))`.
    pub tsi: Decimal,
    /// `EMA(tsi, signal_length)`.
    pub signal: Decimal,
}

/// True Strength Index, in `Decimal`, with SMA-seeded EMAs (`dx` = close change); a zero
/// denominator gives `0`.
#[derive(Clone, Debug)]
pub struct Tsi {
    prev: Option<Decimal>,
    num_long: Ema,
    num_short: Ema,
    den_long: Ema,
    den_short: Ema,
    signal: Ema,
    last: Option<TsiValue>,
}

impl Tsi {
    /// Creates a TSI.
    ///
    /// # Panics
    ///
    /// Panics if any length is zero.
    pub fn new(long_length: usize, short_length: usize, signal_length: usize) -> Self {
        let ema = |n| Ema::with_seed(n, EmaSeed::Sma);
        Self {
            prev: None,
            num_long: ema(long_length),
            num_short: ema(short_length),
            den_long: ema(long_length),
            den_short: ema(short_length),
            signal: ema(signal_length),
            last: None,
        }
    }
}

impl Indicator for Tsi {
    type Input<'a> = Decimal;
    type Output = TsiValue;

    fn update(&mut self, close: Decimal) -> Option<TsiValue> {
        let prev = self.prev.replace(close)?;
        let dx = close - prev;
        let n = self.num_long.update(dx);
        let d = self.den_long.update(dx.abs());
        let n2 = self.num_short.update(n?);
        let d2 = self.den_short.update(d?);
        let (n2, d2) = (n2?, d2?);
        let tsi = if d2.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * n2 / d2
        };
        let signal = self.signal.update(tsi)?;
        self.last = Some(TsiValue { tsi, signal });
        self.last
    }

    fn value(&self) -> Option<TsiValue> {
        self.last
    }

    fn reset(&mut self) {
        self.prev = None;
        for e in [
            &mut self.num_long,
            &mut self.num_short,
            &mut self.den_long,
            &mut self.den_short,
            &mut self.signal,
        ] {
            e.reset();
        }
        self.last = None;
    }
}
