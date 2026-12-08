//! Coppock Curve.

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;
use crate::indicators::roc::Roc;
use crate::indicators::wma::Wma;

/// Coppock Curve, in `Decimal`: `WMA(ROC(long_roc) + ROC(short_roc), wma_length)`, ROC in percent.
#[derive(Clone, Debug)]
pub struct CoppockCurve {
    long: Roc,
    short: Roc,
    wma: Wma,
    last: Option<Decimal>,
}

impl CoppockCurve {
    /// Creates a Coppock Curve.
    ///
    /// # Panics
    ///
    /// Panics if any length is zero.
    pub fn new(wma_length: usize, long_roc: usize, short_roc: usize) -> Self {
        Self {
            long: Roc::new(long_roc),
            short: Roc::new(short_roc),
            wma: Wma::new(wma_length),
            last: None,
        }
    }
}

impl Indicator for CoppockCurve {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let (a, b) = (self.long.update(close), self.short.update(close));
        let v = self.wma.update(a? + b?)?;
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.long.reset();
        self.short.reset();
        self.wma.reset();
        self.last = None;
    }
}
