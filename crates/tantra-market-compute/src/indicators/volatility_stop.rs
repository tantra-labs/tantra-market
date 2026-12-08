//! ATR trailing volatility stop.

use rust_decimal::Decimal;

use crate::indicators::atr::Atr;
use crate::indicators::indicator::Indicator;

/// Output of [`VolatilityStop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolatilityStopValue {
    /// Current stop price.
    pub value: Decimal,
    /// `true` in an uptrend (stop below price), `false` in a downtrend.
    pub up: bool,
}

/// ATR trailing volatility stop (TradingView "Volatility Stop"), in `Decimal`.
///
/// The stop trails the extreme close since the last flip by `mult * ATR` (Wilder [`Atr`], first
/// true range `high - low`); it only ratchets in the trend direction and flips when the close
/// crosses it. Starts as an uptrend at the first ATR bar. Feed with
/// [`VolatilityStop::update_hlc`].
#[derive(Clone, Debug)]
pub struct VolatilityStop {
    mult: Decimal,
    atr: Atr,
    started: bool,
    up: bool,
    max_close: Decimal,
    min_close: Decimal,
    stop: Decimal,
    last: Option<VolatilityStopValue>,
}

impl VolatilityStop {
    /// Creates a volatility stop.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero or `mult` is not positive.
    pub fn new(length: usize, mult: Decimal) -> Self {
        assert!(mult > Decimal::ZERO, "VolatilityStop mult must be positive");
        Self {
            mult,
            atr: Atr::new(length),
            started: false,
            up: true,
            max_close: Decimal::ZERO,
            min_close: Decimal::ZERO,
            stop: Decimal::ZERO,
            last: None,
        }
    }

    /// Feeds one bar as raw `high`, `low`, `close`.
    pub fn update_hlc(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
    ) -> Option<VolatilityStopValue> {
        let atr = self.atr.update_hlc(high, low, close)?;
        let m = self.mult * atr;
        if !self.started {
            self.started = true;
            self.max_close = close;
            self.min_close = close;
            self.stop = close - m;
        }
        self.max_close = self.max_close.max(close);
        self.min_close = self.min_close.min(close);
        if self.up {
            self.stop = self.stop.max(self.max_close - m);
        } else {
            self.stop = self.stop.min(self.min_close + m);
        }
        let up = close - self.stop >= Decimal::ZERO;
        if up != self.up {
            self.max_close = close;
            self.min_close = close;
            self.stop = if up { close - m } else { close + m };
            self.up = up;
        }
        self.last = Some(VolatilityStopValue {
            value: self.stop,
            up: self.up,
        });
        self.last
    }
}

impl Indicator for VolatilityStop {
    type Input<'a> = (Decimal, Decimal, Decimal);
    type Output = VolatilityStopValue;

    fn update(&mut self, (h, l, c): (Decimal, Decimal, Decimal)) -> Option<VolatilityStopValue> {
        self.update_hlc(h, l, c)
    }

    fn value(&self) -> Option<VolatilityStopValue> {
        self.last
    }

    fn reset(&mut self) {
        self.atr = Atr::new(self.atr.period());
        self.started = false;
        self.up = true;
        self.last = None;
    }
}
