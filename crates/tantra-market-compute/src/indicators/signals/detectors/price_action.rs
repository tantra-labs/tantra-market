//! Price-action detectors: candlestick patterns, break of structure and pivots.

use crate::indicators::signals::detector::{Detector, Firing};
use crate::indicators::signals::series::Series;

/// Candlestick patterns: `bullish_engulfing`, `bearish_engulfing`, `hammer`, `shooting_star`.
pub struct Candlestick;

impl Detector for Candlestick {
    fn name(&self) -> &'static str {
        "candlestick"
    }

    fn detect(&self, series: &Series) -> Vec<Firing> {
        let mut out = Vec::new();
        for i in 1..series.len() {
            let (po, pc) = (series.open[i - 1], series.close[i - 1]);
            let (o, h, l, c) = (
                series.open[i],
                series.high[i],
                series.low[i],
                series.close[i],
            );
            let body = (c - o).abs();
            let upper = h - o.max(c);
            let lower = o.min(c) - l;

            // Engulfing: the two bodies are opposite colours and today's body contains
            // yesterday's.
            let prev_down = pc < po;
            let prev_up = pc > po;
            let now_up = c > o;
            let now_down = c < o;
            if prev_down && now_up && c >= po && o <= pc {
                out.push(Firing {
                    code: "bullish_engulfing",
                    bar: i,
                    detail: format!("Bullish engulfing on bar {i}"),
                    evidence: vec![("body", body)],
                });
            } else if prev_up && now_down && c <= po && o >= pc {
                out.push(Firing {
                    code: "bearish_engulfing",
                    bar: i,
                    detail: format!("Bearish engulfing on bar {i}"),
                    evidence: vec![("body", body)],
                });
            }

            // Hammer / shooting star: a long single shadow and a small opposite shadow.
            if body > 0.0 {
                if lower >= 2.0 * body && upper <= body {
                    out.push(Firing {
                        code: "hammer",
                        bar: i,
                        detail: format!("Hammer on bar {i}"),
                        evidence: vec![("lower_shadow", lower), ("body", body)],
                    });
                } else if upper >= 2.0 * body && lower <= body {
                    out.push(Firing {
                        code: "shooting_star",
                        bar: i,
                        detail: format!("Shooting star on bar {i}"),
                        evidence: vec![("upper_shadow", upper), ("body", body)],
                    });
                }
            }
        }
        out
    }
}

/// Multi-bar candlestick patterns (Plan 0002 Phase C): `morning_star`, `evening_star`,
/// `bullish_harami`, `bearish_harami`, `piercing_line`, `dark_cloud_cover`,
/// `three_white_soldiers`, `three_black_crows`, `inside_bar`, `outside_bar`.
pub struct MultiBarCandlestick;

impl Detector for MultiBarCandlestick {
    fn name(&self) -> &'static str {
        "multibar_candlestick"
    }

    fn detect(&self, series: &Series) -> Vec<Firing> {
        let mut out = Vec::new();
        for i in 1..series.len() {
            let (po, ph, pl, pc) = (
                series.open[i - 1],
                series.high[i - 1],
                series.low[i - 1],
                series.close[i - 1],
            );
            let (o, h, l, c) = (
                series.open[i],
                series.high[i],
                series.low[i],
                series.close[i],
            );
            let prev_body = (pc - po).abs();
            let cur_body = (c - o).abs();

            // Bullish / Bearish Harami
            if pc < po && c > o && o >= pc && c <= po && cur_body < prev_body {
                out.push(Firing {
                    code: "bullish_harami",
                    bar: i,
                    detail: format!("Bullish harami on bar {i}"),
                    evidence: vec![("body", cur_body)],
                });
            } else if pc > po && c < o && o <= pc && c >= po && cur_body < prev_body {
                out.push(Firing {
                    code: "bearish_harami",
                    bar: i,
                    detail: format!("Bearish harami on bar {i}"),
                    evidence: vec![("body", cur_body)],
                });
            }

            // Piercing line / Dark cloud cover
            let prev_mid = 0.5 * (po + pc);
            if pc < po && c > o && o < pc && c > prev_mid && c < po {
                out.push(Firing {
                    code: "piercing_line",
                    bar: i,
                    detail: format!("Piercing line on bar {i}"),
                    evidence: vec![("close", c)],
                });
            } else if pc > po && c < o && o > pc && c < prev_mid && c > po {
                out.push(Firing {
                    code: "dark_cloud_cover",
                    bar: i,
                    detail: format!("Dark cloud cover on bar {i}"),
                    evidence: vec![("close", c)],
                });
            }

            // Inside / Outside bar
            if h < ph && l > pl {
                out.push(Firing {
                    code: "inside_bar",
                    bar: i,
                    detail: format!("Inside bar on bar {i}"),
                    evidence: vec![("range", h - l)],
                });
            } else if h > ph && l < pl {
                out.push(Firing {
                    code: "outside_bar",
                    bar: i,
                    detail: format!("Outside bar on bar {i}"),
                    evidence: vec![("range", h - l)],
                });
            }

            if i >= 2 {
                let (o0, c0) = (series.open[i - 2], series.close[i - 2]);
                let b0 = (c0 - o0).abs();
                let b1 = prev_body;
                let b2 = cur_body;
                let mid0 = 0.5 * (o0 + c0);

                // Morning / Evening Star
                if c0 < o0 && b1 < 0.5 * b0 && c > o && b2 > b1 && c > mid0 {
                    out.push(Firing {
                        code: "morning_star",
                        bar: i,
                        detail: format!("Morning star on bar {i}"),
                        evidence: vec![("close", c)],
                    });
                } else if c0 > o0 && b1 < 0.5 * b0 && c < o && b2 > b1 && c < mid0 {
                    out.push(Firing {
                        code: "evening_star",
                        bar: i,
                        detail: format!("Evening star on bar {i}"),
                        evidence: vec![("close", c)],
                    });
                }

                // Three White Soldiers / Three Black Crows
                if c0 > o0
                    && pc > po
                    && c > o
                    && pc > c0
                    && c > pc
                    && po >= o0
                    && po <= c0
                    && o >= po
                    && o <= pc
                {
                    out.push(Firing {
                        code: "three_white_soldiers",
                        bar: i,
                        detail: format!("Three white soldiers on bar {i}"),
                        evidence: vec![("close", c)],
                    });
                } else if c0 < o0
                    && pc < po
                    && c < o
                    && pc < c0
                    && c < pc
                    && po <= o0
                    && po >= c0
                    && o <= po
                    && o >= pc
                {
                    out.push(Firing {
                        code: "three_black_crows",
                        bar: i,
                        detail: format!("Three black crows on bar {i}"),
                        evidence: vec![("close", c)],
                    });
                }
            }
        }
        out
    }
}

/// Break of structure: the close clears the highest high (or lowest low) of the prior
/// `window` bars. Fires `break_of_structure_up` / `break_of_structure_down`.
pub struct BreakOfStructure {
    pub window: usize,
}

impl Detector for BreakOfStructure {
    fn name(&self) -> &'static str {
        "break_of_structure"
    }

    fn detect(&self, series: &Series) -> Vec<Firing> {
        let mut out = Vec::new();
        if self.window == 0 {
            return out;
        }
        for i in self.window..series.len() {
            let start = i - self.window;
            let prior_high = series.high[start..i]
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            let prior_low = series.low[start..i]
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            let close = series.close[i];
            if close > prior_high {
                out.push(Firing {
                    code: "break_of_structure_up",
                    bar: i,
                    detail: format!(
                        "Close {close:.2} broke the {}-bar high {prior_high:.2}",
                        self.window
                    ),
                    evidence: vec![("prior_high", prior_high), ("close", close)],
                });
            } else if close < prior_low {
                out.push(Firing {
                    code: "break_of_structure_down",
                    bar: i,
                    detail: format!(
                        "Close {close:.2} broke the {}-bar low {prior_low:.2}",
                        self.window
                    ),
                    evidence: vec![("prior_low", prior_low), ("close", close)],
                });
            }
        }
        out
    }
}

/// Fractal pivots: bar `i` is a pivot high (low) when its high (low) is the extreme of
/// `[i-span, i+span]`. Confirmed at bar `i+span`, where the firing is anchored. Fires
/// `pivot_low` (support) / `pivot_high` (resistance).
pub struct FractalPivot {
    pub span: usize,
}

impl Detector for FractalPivot {
    fn name(&self) -> &'static str {
        "pivot"
    }

    fn detect(&self, series: &Series) -> Vec<Firing> {
        let mut out = Vec::new();
        let k = self.span;
        if k == 0 || series.len() <= 2 * k {
            return out;
        }
        for i in k..series.len() - k {
            let hi = series.high[i];
            let lo = series.low[i];
            let mut is_high = true;
            let mut is_low = true;
            for j in (i - k)..=(i + k) {
                if j == i {
                    continue;
                }
                if series.high[j] >= hi {
                    is_high = false;
                }
                if series.low[j] <= lo {
                    is_low = false;
                }
            }
            let bar = i + k; // the bar at which the pivot becomes knowable
            if is_high {
                out.push(Firing {
                    code: "pivot_high",
                    bar,
                    detail: format!("Pivot high {hi:.2} at bar {i}"),
                    evidence: vec![("pivot_high", hi)],
                });
            } else if is_low {
                out.push(Firing {
                    code: "pivot_low",
                    bar,
                    detail: format!("Pivot low {lo:.2} at bar {i}"),
                    evidence: vec![("pivot_low", lo)],
                });
            }
        }
        out
    }
}
