//! Keltner Channels.

use rust_decimal::Decimal;

use crate::indicators::atr::Atr;
use crate::indicators::ema::Ema;
use crate::indicators::indicator::{Indicator, ParamError};

/// The three Keltner lines, computed in `Decimal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeltnerValue {
    /// The EMA of the close.
    pub middle: Decimal,
    /// `middle + mult * ATR`.
    pub upper: Decimal,
    /// `middle − mult * ATR`.
    pub lower: Decimal,
}

/// Keltner Channels: an EMA of the close ± `mult` times the ATR of the same
/// period, computed in `Decimal`.
#[derive(Clone, Debug)]
pub struct KeltnerChannels {
    mult: Decimal,
    ema: Ema,
    atr: Atr,
    last: Option<KeltnerValue>,
}

impl KeltnerChannels {
    /// Creates Keltner Channels with the given EMA/ATR period and ATR
    /// multiplier.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero or `mult` is negative.
    pub fn new(period: usize, mult: Decimal) -> Self {
        assert!(period > 0, "Keltner period must be positive");
        assert!(mult >= Decimal::ZERO, "Keltner mult must be non-negative");
        Self {
            mult,
            ema: Ema::new(period),
            atr: Atr::new(period),
            last: None,
        }
    }

    /// Fallible constructor with independent EMA and ATR periods.
    ///
    /// `with_periods(p, p, mult)` is equivalent to [`KeltnerChannels::new`].
    ///
    /// # Errors
    ///
    /// Returns [`ParamError`] if either period is zero or `mult` is negative.
    pub fn with_periods(
        ema_period: usize,
        atr_period: usize,
        mult: Decimal,
    ) -> Result<Self, ParamError> {
        if ema_period == 0 || atr_period == 0 {
            return Err(ParamError("Keltner periods must be positive"));
        }
        if mult < Decimal::ZERO {
            return Err(ParamError("Keltner mult must be non-negative"));
        }
        Ok(Self {
            mult,
            ema: Ema::new(ema_period),
            atr: Atr::new(atr_period),
            last: None,
        })
    }

    /// Returns the configured ATR multiplier.
    pub fn mult(&self) -> Decimal {
        self.mult
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`/`close`.
    pub fn update_hlc(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
    ) -> Option<KeltnerValue> {
        // Both the EMA and the ATR must see every bar, even before either has
        // primed.
        let middle = self.ema.update(close);
        let atr = self.atr.update_hlc(high, low, close);
        let (m, a) = (middle?, atr?);
        let band = self.mult * a;
        let v = KeltnerValue {
            middle: m,
            upper: m + band,
            lower: m - band,
        };
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for KeltnerChannels {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = KeltnerValue;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<KeltnerValue> {
        self.update_hlc(bar.high.value(), bar.low.value(), bar.close.value())
    }

    fn value(&self) -> Option<KeltnerValue> {
        self.last
    }

    fn reset(&mut self) {
        self.ema.reset();
        self.atr.reset();
        self.last = None;
    }
}
