//! Least-Squares Moving Average (LSMA, linear regression endpoint).

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// LSMA, computed in `Decimal`: the endpoint of the least-squares line over `period` bars,
/// shifted back by `offset` bars (`intercept + slope * (period - 1 - offset)`, as TradingView
/// `ta.linreg`). The first value appears after `period` inputs.
#[derive(Clone, Debug)]
pub struct Lsma {
    period: usize,
    offset: usize,
    window: VecDeque<Decimal>,
    sx: Decimal,
    denom: Decimal,
    k: Decimal,
    last: Option<Decimal>,
}

impl Lsma {
    /// Creates an LSMA over `period` samples evaluated `offset` bars before the newest one.
    ///
    /// # Panics
    ///
    /// Panics if `period < 2`.
    pub fn new(period: usize, offset: usize) -> Self {
        assert!(period >= 2, "LSMA period must be at least 2");
        let n = Decimal::from(period);
        let sx = Decimal::from(period * (period - 1)) / Decimal::TWO;
        let sxx = Decimal::from((period - 1) * period * (2 * period - 1)) / Decimal::from(6);
        Self {
            period,
            offset,
            window: VecDeque::with_capacity(period),
            sx,
            denom: n * sxx - sx * sx,
            k: Decimal::from(period as i64 - 1 - offset as i64),
            last: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    /// Returns the configured offset.
    pub fn offset(&self) -> usize {
        self.offset
    }
}

impl Indicator for Lsma {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        self.window.push_back(x);
        if self.window.len() > self.period {
            self.window.pop_front();
        }
        if self.window.len() < self.period {
            return None;
        }
        let n = Decimal::from(self.period);
        let mut sy = Decimal::ZERO;
        let mut sxy = Decimal::ZERO;
        for (i, y) in self.window.iter().enumerate() {
            sy += *y;
            sxy += Decimal::from(i) * *y;
        }
        let slope = (n * sxy - self.sx * sy) / self.denom;
        let intercept = (sy - slope * self.sx) / n;
        let v = intercept + slope * self.k;
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.window.clear();
        self.last = None;
    }
}
