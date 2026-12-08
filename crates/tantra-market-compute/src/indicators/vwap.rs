//! Session Volume Weighted Average Price (VWAP) with volume-weighted standard-deviation bands.
//!
//! # Formula
//!
//! ```text
//! tp = (High + Low + Close) / 3
//! V += vol; PV += tp * vol; PV2 += tp * tp * vol          (reset when the IST day changes)
//! vwap = PV / V;  sd = sqrt(max(0, PV2 / V - vwap^2));  bands = vwap +/- band_mult * sd
//! V == 0  ->  vwap = upper = lower = tp
//! ```

use rust_decimal::{Decimal, MathematicalOps};
use tantra_core::Bar;

use crate::indicators::indicator::{Indicator, ParamError};

const IST_OFFSET_SECS: i64 = 19_800;
const SECS_PER_DAY: i64 = 86_400;

/// IST calendar day number (days since 1970-01-01) of a unix-seconds timestamp.
pub fn ist_session_day(ts_secs: i64) -> i64 {
    (ts_secs + IST_OFFSET_SECS).div_euclid(SECS_PER_DAY)
}

/// A VWAP reading with bands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VwapValue {
    /// Session VWAP.
    pub vwap: Decimal,
    /// `vwap + band_mult * sd`.
    pub upper: Decimal,
    /// `vwap - band_mult * sd`.
    pub lower: Decimal,
}

/// Session VWAP, computed in `Decimal`, reset on every IST trading-day change.
///
/// Zero-clock: the timestamp is always a caller-supplied parameter.
#[derive(Clone, Debug)]
pub struct Vwap {
    band_mult: Decimal,
    day: Option<i64>,
    v: Decimal,
    pv: Decimal,
    pv2: Decimal,
    last: Option<VwapValue>,
}

impl Vwap {
    /// Creates a VWAP with `band_mult = 1`.
    pub fn new() -> Self {
        Self::build(Decimal::ONE)
    }

    /// Creates a VWAP with a band multiplier.
    ///
    /// # Errors
    ///
    /// [`ParamError`] if `band_mult` is negative.
    pub fn with_band_mult(band_mult: Decimal) -> Result<Self, ParamError> {
        if band_mult < Decimal::ZERO {
            return Err(ParamError("VWAP band_mult must be >= 0"));
        }
        Ok(Self::build(band_mult))
    }

    fn build(band_mult: Decimal) -> Self {
        Self {
            band_mult,
            day: None,
            v: Decimal::ZERO,
            pv: Decimal::ZERO,
            pv2: Decimal::ZERO,
            last: None,
        }
    }

    /// Returns the configured period (always 1: VWAP is cumulative within a session).
    pub fn period(&self) -> usize {
        1
    }

    /// Returns the current VWAP value.
    pub fn value(&self) -> Option<Decimal> {
        self.last.map(|v| v.vwap)
    }

    /// Feeds one bar and returns the VWAP with bands (always a value).
    pub fn update_hlcv_ts(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
        ts_secs: i64,
    ) -> VwapValue {
        let day = ist_session_day(ts_secs);
        if self.day != Some(day) {
            self.day = Some(day);
            self.v = Decimal::ZERO;
            self.pv = Decimal::ZERO;
            self.pv2 = Decimal::ZERO;
        }
        let tp = (high + low + close) / Decimal::from(3);
        self.v += volume;
        self.pv += tp * volume;
        self.pv2 += tp * tp * volume;
        let out = if self.v.is_zero() {
            VwapValue {
                vwap: tp,
                upper: tp,
                lower: tp,
            }
        } else {
            let vw = self.pv / self.v;
            let var = (self.pv2 / self.v - vw * vw).max(Decimal::ZERO);
            let sd = var.sqrt().unwrap_or(Decimal::ZERO);
            VwapValue {
                vwap: vw,
                upper: vw + self.band_mult * sd,
                lower: vw - self.band_mult * sd,
            }
        };
        self.last = Some(out);
        out
    }

    /// The latest reading with bands.
    pub fn last_value(&self) -> Option<VwapValue> {
        self.last
    }
}

impl Default for Vwap {
    fn default() -> Self {
        Self::new()
    }
}

impl Indicator for Vwap {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    /// Session VWAP of a bar, with the session taken from `bar.timestamp`.
    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        Some(
            self.update_hlcv_ts(
                bar.high.value(),
                bar.low.value(),
                bar.close.value(),
                bar.volume.value(),
                bar.timestamp.timestamp(),
            )
            .vwap,
        )
    }

    fn value(&self) -> Option<Decimal> {
        self.value()
    }

    fn reset(&mut self) {
        self.day = None;
        self.v = Decimal::ZERO;
        self.pv = Decimal::ZERO;
        self.pv2 = Decimal::ZERO;
        self.last = None;
    }
}
