//! Indicators derived from Bollinger bands and moving averages: bandwidth, %B and envelope.

use rust_decimal::Decimal;

use crate::indicators::bollinger::BollingerBands;
use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;
use crate::indicators::sma::Sma;

/// Bollinger bandwidth in percent: `100 * (upper - lower) / middle` (population stdev); `0` when
/// the middle band is zero.
#[derive(Clone, Debug)]
pub struct BollingerBandwidth {
    bb: BollingerBands,
    last: Option<Decimal>,
}

impl BollingerBandwidth {
    /// Creates a bandwidth indicator.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero or `mult` is negative.
    pub fn new(period: usize, mult: Decimal) -> Self {
        Self {
            bb: BollingerBands::new(period, mult),
            last: None,
        }
    }
}

impl Indicator for BollingerBandwidth {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let b = self.bb.update(close)?;
        let v = if b.middle.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * (b.upper - b.lower) / b.middle
        };
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.bb.reset();
        self.last = None;
    }
}

/// Bollinger %B: `(close - lower) / (upper - lower)`; `0.5` when the bands have zero width.
#[derive(Clone, Debug)]
pub struct BollingerPercentB {
    bb: BollingerBands,
    last: Option<Decimal>,
}

impl BollingerPercentB {
    /// Creates a %B indicator.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero or `mult` is negative.
    pub fn new(period: usize, mult: Decimal) -> Self {
        Self {
            bb: BollingerBands::new(period, mult),
            last: None,
        }
    }
}

impl Indicator for BollingerPercentB {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let b = self.bb.update(close)?;
        let width = b.upper - b.lower;
        let v = if width.is_zero() {
            Decimal::new(5, 1)
        } else {
            (close - b.lower) / width
        };
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.bb.reset();
        self.last = None;
    }
}

/// The three lines produced by [`Envelope`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnvelopeValue {
    /// `ma * (1 + percent / 100)`.
    pub upper: Decimal,
    /// The moving average.
    pub middle: Decimal,
    /// `ma * (1 - percent / 100)`.
    pub lower: Decimal,
}

#[derive(Clone, Debug)]
enum Ma {
    Sma(Sma),
    Ema(Ema),
}

/// Moving-average envelope: `MA(close, length) * (1 +/- percent / 100)` with an SMA or an
/// SMA-seeded EMA.
#[derive(Clone, Debug)]
pub struct Envelope {
    ma: Ma,
    k: Decimal,
    last: Option<EnvelopeValue>,
}

impl Envelope {
    /// SMA envelope.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero or `percent` is negative.
    pub fn new_sma(length: usize, percent: Decimal) -> Self {
        Self::with_ma(Ma::Sma(Sma::new(length)), percent)
    }

    /// EMA (SMA-seeded) envelope.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero or `percent` is negative.
    pub fn new_ema(length: usize, percent: Decimal) -> Self {
        Self::with_ma(Ma::Ema(Ema::with_seed(length, EmaSeed::Sma)), percent)
    }

    fn with_ma(ma: Ma, percent: Decimal) -> Self {
        assert!(percent >= Decimal::ZERO, "Envelope percent must be >= 0");
        Self {
            ma,
            k: percent / Decimal::ONE_HUNDRED,
            last: None,
        }
    }
}

impl Indicator for Envelope {
    type Input<'a> = Decimal;
    type Output = EnvelopeValue;

    fn update(&mut self, close: Decimal) -> Option<EnvelopeValue> {
        let m = match &mut self.ma {
            Ma::Sma(s) => s.update(close),
            Ma::Ema(e) => e.update(close),
        }?;
        let v = EnvelopeValue {
            upper: m * (Decimal::ONE + self.k),
            middle: m,
            lower: m * (Decimal::ONE - self.k),
        };
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<EnvelopeValue> {
        self.last
    }

    fn reset(&mut self) {
        match &mut self.ma {
            Ma::Sma(s) => s.reset(),
            Ma::Ema(e) => e.reset(),
        }
        self.last = None;
    }
}
