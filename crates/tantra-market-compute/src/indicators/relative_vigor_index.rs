//! Relative Vigor Index.

use std::collections::VecDeque;

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::indicator::Indicator;
use crate::indicators::sma::Sma;

/// RVGI line and its signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RvgiValue {
    /// `SMA(SWMA(close - open), n) / SMA(SWMA(high - low), n)`.
    pub rvgi: Decimal,
    /// `SWMA(rvgi)`.
    pub signal: Decimal,
}

/// `(a + 2b + 2c + d) / 6` over the last four values (oldest first).
fn swma(w: &VecDeque<Decimal>) -> Decimal {
    (w[0] + Decimal::TWO * w[1] + Decimal::TWO * w[2] + w[3]) / Decimal::from(6)
}

fn push4(w: &mut VecDeque<Decimal>, x: Decimal) {
    w.push_back(x);
    if w.len() > 4 {
        w.pop_front();
    }
}

/// Relative Vigor Index, in `Decimal`; a zero denominator gives `0`.
#[derive(Clone, Debug)]
pub struct RelativeVigorIndex {
    close_open: VecDeque<Decimal>,
    high_low: VecDeque<Decimal>,
    num: Sma,
    den: Sma,
    rvgi: VecDeque<Decimal>,
    last: Option<RvgiValue>,
}

impl RelativeVigorIndex {
    /// Creates an RVGI with SMA length `length`.
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero.
    pub fn new(length: usize) -> Self {
        Self {
            close_open: VecDeque::with_capacity(5),
            high_low: VecDeque::with_capacity(5),
            num: Sma::new(length),
            den: Sma::new(length),
            rvgi: VecDeque::with_capacity(5),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` values.
    pub fn update_ohlc(
        &mut self,
        open: Decimal,
        high: Decimal,
        low: Decimal,
        close: Decimal,
    ) -> Option<RvgiValue> {
        push4(&mut self.close_open, close - open);
        push4(&mut self.high_low, high - low);
        if self.close_open.len() < 4 {
            return None;
        }
        let n = self.num.update(swma(&self.close_open));
        let d = self.den.update(swma(&self.high_low));
        let (n, d) = (n?, d?);
        push4(
            &mut self.rvgi,
            if d.is_zero() { Decimal::ZERO } else { n / d },
        );
        if self.rvgi.len() < 4 {
            return None;
        }
        self.last = Some(RvgiValue {
            rvgi: self.rvgi[3],
            signal: swma(&self.rvgi),
        });
        self.last
    }
}

impl Indicator for RelativeVigorIndex {
    type Input<'a> = &'a Bar;
    type Output = RvgiValue;

    fn update(&mut self, bar: &Bar) -> Option<RvgiValue> {
        self.update_ohlc(
            bar.open.value(),
            bar.high.value(),
            bar.low.value(),
            bar.close.value(),
        )
    }

    fn value(&self) -> Option<RvgiValue> {
        self.last
    }

    fn reset(&mut self) {
        self.close_open.clear();
        self.high_low.clear();
        self.num.reset();
        self.den.reset();
        self.rvgi.clear();
        self.last = None;
    }
}
