//! Annualised historical volatility.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Annualised historical volatility in percent, in `Decimal`:
/// `100 * stdev(ln(close / prev), length) * sqrt(periods_per_year)` with the population stdev of
/// the log returns. A non-positive price yields a `0` log return. The first value appears after
/// `length + 1` closes. Golden parity tolerance `1e-12` (`ln`).
#[derive(Clone, Debug)]
pub struct HistoricalVolatility {
    length: usize,
    annual: Decimal,
    prev: Option<Decimal>,
    returns: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl HistoricalVolatility {
    /// Creates a historical-volatility indicator (`periods_per_year` is 252 for NSE/BSE daily).
    ///
    /// # Panics
    ///
    /// Panics if `length` is zero or `periods_per_year` is not positive.
    pub fn new(length: usize, periods_per_year: Decimal) -> Self {
        assert!(length > 0, "HistoricalVolatility length must be positive");
        assert!(
            periods_per_year > Decimal::ZERO,
            "periods_per_year must be positive"
        );
        Self {
            length,
            annual: periods_per_year.sqrt().unwrap_or(Decimal::ZERO),
            prev: None,
            returns: VecDeque::with_capacity(length),
            last: None,
        }
    }
}

impl Indicator for HistoricalVolatility {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let prev = self.prev.replace(close)?;
        let r = if close > Decimal::ZERO && prev > Decimal::ZERO {
            (close / prev).checked_ln().unwrap_or(Decimal::ZERO)
        } else {
            Decimal::ZERO
        };
        self.returns.push_back(r);
        if self.returns.len() > self.length {
            self.returns.pop_front();
        }
        if self.returns.len() < self.length {
            return None;
        }
        let n = Decimal::from(self.length);
        let mean = self.returns.iter().copied().sum::<Decimal>() / n;
        let var = self
            .returns
            .iter()
            .map(|v| (*v - mean) * (*v - mean))
            .sum::<Decimal>()
            / n;
        let sd = var.sqrt().unwrap_or(Decimal::ZERO);
        self.last = Some(Decimal::ONE_HUNDRED * sd * self.annual);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.prev = None;
        self.returns.clear();
        self.last = None;
    }
}
