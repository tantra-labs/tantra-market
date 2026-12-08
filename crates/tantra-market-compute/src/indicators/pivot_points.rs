//! Pivot Points (Classic, Fibonacci, Camarilla, Woodie).

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;
use crate::indicators::vwap::ist_session_day;

/// The pivot style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PivotStyle {
    /// Classic floor-trader pivots: `P = (H + L + C) / 3`.
    Classic,
    /// Fibonacci retracement pivots off the Classic pivot.
    Fibonacci,
    /// Camarilla pivots: `Rn/Sn = C +/- 1.1 * range / {12, 6, 4}`, `P = (H + L + C) / 3`.
    Camarilla,
    /// Woodie pivots: `P = (H + L + 2C) / 4`, other levels as Classic.
    Woodie,
}

/// The support/resistance levels derived from one bar, computed in `Decimal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PivotValue {
    /// The pivot level.
    pub pivot: Decimal,
    /// Resistance 1.
    pub r1: Decimal,
    /// Support 1.
    pub s1: Decimal,
    /// Resistance 2.
    pub r2: Decimal,
    /// Support 2.
    pub s2: Decimal,
    /// Resistance 3.
    pub r3: Option<Decimal>,
    /// Support 3.
    pub s3: Option<Decimal>,
}

/// Daily/period pivot levels computed from each bar's high, low and close in `Decimal`.
///
/// Every bar yields a value from the first (the levels use that bar's own
/// high/low/close, which is how intraday indicator feeds derive "today's"
/// levels from the running daily bar).
#[derive(Clone, Debug)]
pub struct PivotPoints {
    style: PivotStyle,
    last: Option<PivotValue>,
    day: Option<i64>,
    sess_h: Decimal,
    sess_l: Decimal,
    sess_c: Decimal,
    levels: Option<PivotValue>,
}

impl PivotPoints {
    /// Creates pivot-point levels for a style.
    pub fn new(style: PivotStyle) -> Self {
        Self {
            style,
            last: None,
            day: None,
            sess_h: Decimal::ZERO,
            sess_l: Decimal::ZERO,
            sess_c: Decimal::ZERO,
            levels: None,
        }
    }

    /// Returns the configured style.
    pub fn style(&self) -> PivotStyle {
        self.style
    }

    /// Levels for the style from one `high`/`low`/`close`.
    fn compute(&self, high: Decimal, low: Decimal, close: Decimal) -> PivotValue {
        let range = high - low;
        let two = Decimal::TWO;
        let three = Decimal::from(3);
        let four = Decimal::from(4);
        let fib_382 = Decimal::new(382, 3);
        let fib_618 = Decimal::new(618, 3);

        match self.style {
            PivotStyle::Classic | PivotStyle::Woodie => {
                let pivot = if self.style == PivotStyle::Woodie {
                    (high + low + two * close) / four
                } else {
                    (high + low + close) / three
                };
                PivotValue {
                    pivot,
                    r1: two * pivot - low,
                    s1: two * pivot - high,
                    r2: pivot + range,
                    s2: pivot - range,
                    r3: Some(high + two * (pivot - low)),
                    s3: Some(low - two * (high - pivot)),
                }
            }
            PivotStyle::Fibonacci => {
                let pivot = (high + low + close) / three;
                PivotValue {
                    pivot,
                    r1: pivot + fib_382 * range,
                    s1: pivot - fib_382 * range,
                    r2: pivot + fib_618 * range,
                    s2: pivot - fib_618 * range,
                    r3: Some(pivot + range),
                    s3: Some(pivot - range),
                }
            }
            PivotStyle::Camarilla => {
                let pivot = (high + low + close) / three;
                let k = Decimal::new(11, 1) * range;
                PivotValue {
                    pivot,
                    r1: close + k / Decimal::from(12),
                    s1: close - k / Decimal::from(12),
                    r2: close + k / Decimal::from(6),
                    s2: close - k / Decimal::from(6),
                    r3: Some(close + k / four),
                    s3: Some(close - k / four),
                }
            }
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`/`close`.
    pub fn update_hlc(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
    ) -> Option<PivotValue> {
        let v = self.compute(high, low, close);
        self.last = Some(v);
        Some(v)
    }

    /// Session path (wheel semantics): levels for the current IST session from the previous
    /// IST session's high/low/close. `None` until the first bar of the second session; the
    /// levels stay fixed for the whole session. `ts_secs` is unix seconds.
    pub fn update_hlc_ts(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        ts_secs: i64,
    ) -> Option<PivotValue> {
        let day = ist_session_day(ts_secs);
        match self.day {
            None => {
                self.day = Some(day);
                self.sess_h = high;
                self.sess_l = low;
            }
            Some(d) if d != day => {
                self.levels = Some(self.compute(self.sess_h, self.sess_l, self.sess_c));
                self.day = Some(day);
                self.sess_h = high;
                self.sess_l = low;
            }
            Some(_) => {
                self.sess_h = self.sess_h.max(high);
                self.sess_l = self.sess_l.min(low);
            }
        }
        self.sess_c = close;
        self.levels
    }
}

impl Indicator for PivotPoints {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = PivotValue;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<PivotValue> {
        self.update_hlc(bar.high.value(), bar.low.value(), bar.close.value())
    }

    fn value(&self) -> Option<PivotValue> {
        self.last
    }

    fn reset(&mut self) {
        self.last = None;
        self.day = None;
        self.levels = None;
    }
}
