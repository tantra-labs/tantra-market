//! Connors RSI.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;
use crate::indicators::rsi::Rsi;

/// Connors RSI, in `Decimal`: the mean of `RSI(close, rsi_length)`, `RSI(streak, streak_length)`
/// and the percent rank of the 1-bar ROC over `rank_length`.
///
/// The streak counts consecutive up (`+n`) or down (`-n`) closes and is `0` on an unchanged close.
/// Percent rank is `100 * (count of the previous rank_length ROC values <= current) / rank_length`.
#[derive(Clone, Debug)]
pub struct ConnorsRsi {
    rsi: Rsi,
    streak_rsi: Rsi,
    rank_length: usize,
    prev: Option<Decimal>,
    streak: i64,
    rocs: VecDeque<Decimal>,
    last: Option<Decimal>,
}

impl ConnorsRsi {
    /// Creates a Connors RSI.
    ///
    /// # Panics
    ///
    /// Panics if any length is zero.
    pub fn new(rsi_length: usize, streak_length: usize, rank_length: usize) -> Self {
        assert!(rank_length > 0, "ConnorsRsi rank_length must be positive");
        Self {
            rsi: Rsi::new(rsi_length),
            streak_rsi: Rsi::new(streak_length),
            rank_length,
            prev: None,
            streak: 0,
            rocs: VecDeque::with_capacity(rank_length),
            last: None,
        }
    }
}

impl Indicator for ConnorsRsi {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, close: Decimal) -> Option<Decimal> {
        let r = self.rsi.update(close);
        let prev = self.prev.replace(close)?;
        self.streak = if close > prev {
            if self.streak > 0 { self.streak + 1 } else { 1 }
        } else if close < prev {
            if self.streak < 0 { self.streak - 1 } else { -1 }
        } else {
            0
        };
        let sr = self.streak_rsi.update(Decimal::from(self.streak));
        let roc = if prev.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * (close - prev) / prev
        };
        let rank = (self.rocs.len() == self.rank_length).then(|| {
            let le = self.rocs.iter().filter(|v| **v <= roc).count();
            Decimal::ONE_HUNDRED * Decimal::from(le) / Decimal::from(self.rank_length)
        });
        self.rocs.push_back(roc);
        if self.rocs.len() > self.rank_length {
            self.rocs.pop_front();
        }
        let v = (r? + sr? + rank?) / Decimal::from(3);
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.rsi.reset();
        self.streak_rsi.reset();
        self.prev = None;
        self.streak = 0;
        self.rocs.clear();
        self.last = None;
    }
}
