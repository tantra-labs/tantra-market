//! McGinley Dynamic.

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// McGinley Dynamic, computed in `Decimal`: `md += (c - md) / (k * n * (c / md)^4)`, seeded
/// with the first input.
///
/// Conventions: if `md <= 0` the ratio is taken as 1; if the divisor is not positive, or the
/// step overflows `Decimal`, `md` is left unchanged.
#[derive(Clone, Debug)]
pub struct McGinleyDynamic {
    period: usize,
    k: Decimal,
    value: Option<Decimal>,
}

impl McGinleyDynamic {
    /// Creates a McGinley Dynamic with smoothing `period` and constant `k` (conventionally 0.6).
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero or `k <= 0`.
    pub fn new(period: usize, k: Decimal) -> Self {
        assert!(period > 0, "McGinley period must be positive");
        assert!(k > Decimal::ZERO, "McGinley k must be positive");
        Self {
            period,
            k,
            value: None,
        }
    }

    /// Returns the configured period.
    pub fn period(&self) -> usize {
        self.period
    }

    fn step(&self, md: Decimal, x: Decimal) -> Option<Decimal> {
        let ratio = if md > Decimal::ZERO {
            x.checked_div(md)?
        } else {
            Decimal::ONE
        };
        let r2 = ratio.checked_mul(ratio)?;
        let r4 = r2.checked_mul(r2)?;
        let den = self
            .k
            .checked_mul(Decimal::from(self.period))?
            .checked_mul(r4)?;
        if den > Decimal::ZERO {
            md.checked_add((x - md).checked_div(den)?)
        } else {
            Some(md)
        }
    }
}

impl Indicator for McGinleyDynamic {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, x: Decimal) -> Option<Decimal> {
        let next = match self.value {
            None => x,
            Some(md) => self.step(md, x).unwrap_or(md),
        };
        self.value = Some(next);
        Some(next)
    }

    fn value(&self) -> Option<Decimal> {
        self.value
    }

    fn reset(&mut self) {
        self.value = None;
    }
}
