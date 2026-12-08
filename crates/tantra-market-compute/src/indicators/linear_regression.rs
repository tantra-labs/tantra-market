//! Linear regression channel.

use std::collections::VecDeque;

use rust_decimal::{Decimal, MathematicalOps};

use crate::indicators::indicator::Indicator;

/// Output of [`LinearRegression`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinearRegressionValue {
    /// End of the least-squares line.
    pub value: Decimal,
    /// Slope per bar.
    pub slope: Decimal,
    /// `value + upper_deviation * residual std`.
    pub upper: Decimal,
    /// `value - lower_deviation * residual std`.
    pub lower: Decimal,
}

/// Linear regression channel over `length` closes, in `Decimal`: the end of the least-squares
/// line, its slope per bar and `value +/- deviation * sqrt(sse / n)` bands, with the residual sum
/// of squares computed exactly from the fitted line (two-pass). The first value appears after
/// `length` inputs.
#[derive(Clone, Debug)]
pub struct LinearRegression {
    length: usize,
    upper_dev: Decimal,
    lower_dev: Decimal,
    window: VecDeque<Decimal>,
    sx: Decimal,
    denom: Decimal,
    last: Option<LinearRegressionValue>,
}

impl LinearRegression {
    /// Creates a linear regression channel.
    ///
    /// # Panics
    ///
    /// Panics if `length < 2` or a deviation is negative.
    pub fn new(length: usize, upper_deviation: Decimal, lower_deviation: Decimal) -> Self {
        assert!(length >= 2, "LinearRegression length must be >= 2");
        assert!(
            upper_deviation >= Decimal::ZERO && lower_deviation >= Decimal::ZERO,
            "LinearRegression deviations must be >= 0"
        );
        let n = Decimal::from(length);
        let sx = Decimal::from(length * (length - 1)) / Decimal::TWO;
        let sxx = Decimal::from((length - 1) * length * (2 * length - 1)) / Decimal::from(6);
        Self {
            length,
            upper_dev: upper_deviation,
            lower_dev: lower_deviation,
            window: VecDeque::with_capacity(length),
            sx,
            denom: n * sxx - sx * sx,
            last: None,
        }
    }
}

impl Indicator for LinearRegression {
    type Input<'a> = Decimal;
    type Output = LinearRegressionValue;

    fn update(&mut self, x: Decimal) -> Option<LinearRegressionValue> {
        self.window.push_back(x);
        if self.window.len() > self.length {
            self.window.pop_front();
        }
        if self.window.len() < self.length {
            return None;
        }
        let n = Decimal::from(self.length);
        let mut sy = Decimal::ZERO;
        let mut sxy = Decimal::ZERO;
        for (i, y) in self.window.iter().enumerate() {
            sy += *y;
            sxy += Decimal::from(i) * *y;
        }
        let slope = (n * sxy - self.sx * sy) / self.denom;
        let intercept = (sy - slope * self.sx) / n;
        let sse: Decimal = self
            .window
            .iter()
            .enumerate()
            .map(|(i, y)| {
                let e = *y - (intercept + slope * Decimal::from(i));
                e * e
            })
            .sum();
        let std = (sse / n).sqrt().unwrap_or(Decimal::ZERO);
        let end = intercept + slope * Decimal::from(self.length - 1);
        let v = LinearRegressionValue {
            value: end,
            slope,
            upper: end + self.upper_dev * std,
            lower: end - self.lower_dev * std,
        };
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<LinearRegressionValue> {
        self.last
    }

    fn reset(&mut self) {
        self.window.clear();
        self.last = None;
    }
}
