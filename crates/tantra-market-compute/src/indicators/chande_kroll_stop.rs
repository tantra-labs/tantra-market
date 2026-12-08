//! Chande Kroll stop.

use std::collections::VecDeque;

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::atr::Atr;
use crate::indicators::indicator::Indicator;

/// Chande Kroll stop pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChandeKrollValue {
    /// `highest(highest(high, p) - x * ATR(p), q)`.
    pub long_stop: Decimal,
    /// `lowest(lowest(low, p) + x * ATR(p), q)`.
    pub short_stop: Decimal,
}

fn push_cap(w: &mut VecDeque<Decimal>, x: Decimal, cap: usize) {
    w.push_back(x);
    if w.len() > cap {
        w.pop_front();
    }
}

/// Chande Kroll stop, in `Decimal`, with a Wilder ATR whose first true range is `high - low`.
#[derive(Clone, Debug)]
pub struct ChandeKrollStop {
    p: usize,
    q: usize,
    x: Decimal,
    atr: Atr,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    high_stops: VecDeque<Decimal>,
    low_stops: VecDeque<Decimal>,
    last: Option<ChandeKrollValue>,
}

impl ChandeKrollStop {
    /// Creates a Chande Kroll stop.
    ///
    /// # Panics
    ///
    /// Panics if `p` or `q` is zero.
    pub fn new(p: usize, x: Decimal, q: usize) -> Self {
        assert!(q > 0, "ChandeKrollStop q must be positive");
        Self {
            p,
            q,
            x,
            atr: Atr::new(p),
            highs: VecDeque::with_capacity(p),
            lows: VecDeque::with_capacity(p),
            high_stops: VecDeque::with_capacity(q),
            low_stops: VecDeque::with_capacity(q),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` values.
    pub fn update_hlc(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
    ) -> Option<ChandeKrollValue> {
        push_cap(&mut self.highs, high, self.p);
        push_cap(&mut self.lows, low, self.p);
        let atr = self.atr.update_hlc(high, low, close)?;
        let hh = self.highs.iter().copied().max()?;
        let ll = self.lows.iter().copied().min()?;
        push_cap(&mut self.high_stops, hh - self.x * atr, self.q);
        push_cap(&mut self.low_stops, ll + self.x * atr, self.q);
        if self.high_stops.len() < self.q {
            return None;
        }
        self.last = Some(ChandeKrollValue {
            long_stop: self.high_stops.iter().copied().max()?,
            short_stop: self.low_stops.iter().copied().min()?,
        });
        self.last
    }
}

impl Indicator for ChandeKrollStop {
    type Input<'a> = &'a Bar;
    type Output = ChandeKrollValue;

    fn update(&mut self, bar: &Bar) -> Option<ChandeKrollValue> {
        self.update_hlc(bar.high.value(), bar.low.value(), bar.close.value())
    }

    fn value(&self) -> Option<ChandeKrollValue> {
        self.last
    }

    fn reset(&mut self) {
        self.atr.reset();
        self.highs.clear();
        self.lows.clear();
        self.high_stops.clear();
        self.low_stops.clear();
        self.last = None;
    }
}
