//! Parabolic SAR (Welles Wilder).

use rust_decimal::Decimal;

use crate::indicators::indicator::Indicator;

/// Parabolic SAR, computed in `Decimal`.
///
/// Starts in an uptrend on the second bar with `SAR = first low`,
/// `EP = highest high so far` and an acceleration factor (`AF`) of 0.02. Each
/// bar advances `SAR += AF * (EP − SAR)` (clamped inside the prior low for
/// uptrends / prior high for downtrends); a new extreme bumps `EP` and adds
/// 0.02 to `AF` up to 0.20. The trend flips when price crosses SAR.
#[derive(Clone, Debug)]
pub struct ParabolicSar {
    af_start: Decimal,
    af_step: Decimal,
    af_max: Decimal,
    sar: Option<Decimal>,
    af: Decimal,
    ep: Decimal,
    is_up: bool,
    prev_high: Option<Decimal>,
    prev_low: Option<Decimal>,
    last: Option<Decimal>,
}

impl Default for ParabolicSar {
    fn default() -> Self {
        Self::new(Decimal::new(2, 2), Decimal::new(20, 2))
    }
}

impl ParabolicSar {
    /// Creates a Parabolic SAR with the given acceleration step and cap.
    ///
    /// # Panics
    ///
    /// Panics if `af_step` is non-positive or `af_max < af_step`.
    pub fn new(af_step: Decimal, af_max: Decimal) -> Self {
        Self::with_start(af_step, af_step, af_max)
    }

    /// Creates a Parabolic SAR whose acceleration factor starts (and resets on a flip) at
    /// `af_start`, grows by `af_step` per new extreme and is capped at `af_max`.
    ///
    /// # Panics
    ///
    /// Panics if `af_start` or `af_step` is non-positive or `af_max < af_start`.
    pub fn with_start(af_start: Decimal, af_step: Decimal, af_max: Decimal) -> Self {
        assert!(
            af_start > Decimal::ZERO && af_step > Decimal::ZERO,
            "SAR acceleration step must be positive"
        );
        assert!(af_max >= af_start, "SAR acceleration cap must be >= step");
        Self {
            af_start,
            af_step,
            af_max,
            sar: None,
            af: af_start,
            ep: Decimal::ZERO,
            is_up: true,
            prev_high: None,
            prev_low: None,
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low` and returns the SAR from the second
    /// bar onwards.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<Decimal> {
        match (self.prev_high, self.prev_low) {
            // First bar: nothing to hang a SAR on yet.
            (None, None) => {
                self.prev_high = Some(high);
                self.prev_low = Some(low);
                return None;
            }
            (Some(prev_high), Some(prev_low)) => {
                if self.sar.is_none() {
                    // Second bar: seed an uptrend on the first bar's low.
                    self.sar = Some(prev_low);
                    self.af = self.af_start;
                    self.ep = high.max(prev_high);
                    self.is_up = true;
                } else {
                    let prev_sar = self.sar.unwrap();
                    // Next SAR (unclamped) — the trend-flip test is against
                    // this value, exactly as in the classic algorithm.
                    let next_sar = prev_sar + self.af * (self.ep - prev_sar);

                    if self.is_up && low < next_sar {
                        // Flip to a downtrend.
                        self.is_up = false;
                        self.sar = Some(self.ep);
                        self.af = self.af_start;
                        self.ep = low;
                    } else if !self.is_up && high > next_sar {
                        // Flip to an uptrend.
                        self.is_up = true;
                        self.sar = Some(self.ep);
                        self.af = self.af_start;
                        self.ep = high;
                    } else {
                        // Stay in trend; clamp the SAR inside the prior/current
                        // extreme so it cannot penetrate price.
                        let clamped = if self.is_up {
                            next_sar.min(prev_low.min(low))
                        } else {
                            next_sar.max(prev_high.max(high))
                        };
                        self.sar = Some(clamped);
                        if self.is_up {
                            if high > self.ep {
                                self.ep = high;
                                self.af = (self.af + self.af_step).min(self.af_max);
                            }
                        } else if low < self.ep {
                            self.ep = low;
                            self.af = (self.af + self.af_step).min(self.af_max);
                        }
                    }
                }
            }
            _ => unreachable!("prev_high/prev_low are set together"),
        }
        self.prev_high = Some(high);
        self.prev_low = Some(low);
        let v = self.sar.unwrap();
        self.last = Some(v);
        Some(v)
    }
}

impl Indicator for ParabolicSar {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<Decimal> {
        self.update_hl(bar.high.value(), bar.low.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.sar = None;
        self.af = self.af_start;
        self.ep = Decimal::ZERO;
        self.is_up = true;
        self.prev_high = None;
        self.prev_low = None;
        self.last = None;
    }
}
