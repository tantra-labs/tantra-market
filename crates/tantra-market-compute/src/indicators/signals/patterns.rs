//! Causal chart pattern & multi-bar candlestick analyzer (plan 0002 Phases A–C).
//!
//! Operates directly over `&[Bar]` with exact [`Decimal`] prices and
//! [`chrono::DateTime<Utc>`] timestamps — no [`Series`] float conversion.
//!
//! # Causality Guarantee
//! - Every fractal swing pivot at bar `p` with `span` is only known at
//!   `confirmed_at_idx = p + span`. No detector ever inspects `bars[idx]` for
//!   `idx > current_bar` or uses an unconfirmed pivot.
//! - Invalidated setups (where price touches `invalidation_level` before
//!   confirming a breakout close) are pruned and never emitted as active
//!   [`PatternStage::FormingArmed`] patterns.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use tantra_core::chart_pattern::{ChartPattern, PatternKind, PatternPivot, PatternStage};
use tantra_core::signal::{SignalDirection, Timeframe};
use tantra_core::{Bar, Price};

/// Causal swing pivot confirmed strictly at `confirmed_idx = bar_idx + span`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwingPivot {
    /// Original bar index where the swing extreme printed.
    pub bar_idx: usize,
    /// Bar index (`bar_idx + span`) at which this pivot became causally knowable.
    pub confirmed_idx: usize,
    /// Timestamp of `bars[bar_idx]`.
    pub bar_ts: DateTime<Utc>,
    /// Exact verbatim bar high/low price.
    pub price: Price,
    /// `true` for swing high, `false` for swing low.
    pub is_high: bool,
}

impl SwingPivot {
    fn to_pattern_pivot(&self) -> PatternPivot {
        PatternPivot {
            bar_ts: self.bar_ts,
            price: self.price,
            kind: if self.is_high {
                "high".to_string()
            } else {
                "low".to_string()
            },
        }
    }
}

/// Parameters controlling causal pivot extraction and geometric/candlestick detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatternParams {
    /// Fractal pivot half-width (`bar p` confirmed at `p + pivot_span`).
    pub pivot_span: usize,
    /// ATR lookback period for minimum swing filtering and pole sizing.
    pub atr_period: usize,
    /// Minimum ZigZag swing magnitude in multiples of ATR.
    pub min_swing_atr: Decimal,
    /// Optional minimum ZigZag swing percentage (`0.02` = 2%).
    pub min_swing_pct: Option<Decimal>,
    /// Tolerance fraction for near-equal highs/lows/necklines (`0.02` = 2%).
    pub tolerance_pct: Decimal,
    /// Minimum flagpole impulse height in multiples of ATR.
    pub min_pole_atr: Decimal,
    /// Minimum bars inside a flag/pennant/channel consolidation.
    pub min_consolidation_bars: usize,
    /// Maximum bars inside a flag/rectangle consolidation.
    pub max_consolidation_bars: usize,
    /// Lookback bars for Darvas box new-high qualification.
    pub darvas_lookback: usize,
    /// Minimum bars after peak before a Darvas box is considered formed.
    pub darvas_confirm_bars: usize,
    /// Whether to emit multi-bar candlestick patterns (Phase C).
    pub include_candlesticks: bool,
    /// Whether to retain still-valid active [`PatternStage::FormingArmed`] patterns.
    pub include_forming: bool,
}

impl Default for PatternParams {
    fn default() -> Self {
        Self {
            pivot_span: 2,
            atr_period: 14,
            min_swing_atr: Decimal::ONE,
            min_swing_pct: None,
            tolerance_pct: Decimal::new(2, 2), // 2%
            min_pole_atr: Decimal::TWO,
            min_consolidation_bars: 4,
            max_consolidation_bars: 30,
            darvas_lookback: 20,
            darvas_confirm_bars: 3,
            include_candlesticks: true,
            include_forming: true,
        }
    }
}

/// Causal analyzer returning validated [`ChartPattern`] setups and confirmations.
#[derive(Debug, Clone, Copy, Default)]
pub struct PatternAnalyzer;

impl PatternAnalyzer {
    /// Scans `bars` causally and returns all [`PatternStage::BreakoutConfirmed`]
    /// patterns plus active, un-invalidated [`PatternStage::FormingArmed`] setups.
    #[must_use]
    pub fn analyze(
        bars: &[Bar],
        timeframe: Timeframe,
        params: &PatternParams,
    ) -> Vec<ChartPattern> {
        let mut tracker = CausalAnalyzerState::new(timeframe, *params);
        for idx in 0..bars.len() {
            tracker.step(bars, idx);
        }
        tracker.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PatternKey {
    kind: u8,
    direction: u8,
    formed_from: DateTime<Utc>,
    breakout_price: Decimal,
}

const fn kind_ord(k: PatternKind) -> u8 {
    match k {
        PatternKind::Flag => 0,
        PatternKind::Pennant => 1,
        PatternKind::TriangleAscending => 2,
        PatternKind::TriangleDescending => 3,
        PatternKind::TriangleSymmetric => 4,
        PatternKind::Rectangle => 5,
        PatternKind::DarvasBox => 6,
        PatternKind::DoubleTop => 7,
        PatternKind::DoubleBottom => 8,
        PatternKind::HeadAndShoulders => 9,
        PatternKind::InverseHeadAndShoulders => 10,
        PatternKind::Wedge => 11,
        PatternKind::CupAndHandle => 12,
        PatternKind::Vcp => 13,
        PatternKind::MultiBarCandlestick => 14,
    }
}

const fn dir_ord(d: SignalDirection) -> u8 {
    match d {
        SignalDirection::Bullish => 0,
        SignalDirection::Bearish => 1,
        SignalDirection::Neutral => 2,
    }
}

fn make_key(p: &ChartPattern) -> PatternKey {
    PatternKey {
        kind: kind_ord(p.kind),
        direction: dir_ord(p.direction),
        formed_from: p.formed_from,
        breakout_price: p.breakout_level.value(),
    }
}

struct CausalAnalyzerState {
    timeframe: Timeframe,
    params: PatternParams,
    confirmed_pivots: Vec<SwingPivot>,
    zigzag: Vec<SwingPivot>,
    prev_close: Option<Decimal>,
    tr_seed: Vec<Decimal>,
    atr: Option<Decimal>,
    active_forming: Vec<(PatternKey, ChartPattern, usize)>,
    confirmed: Vec<ChartPattern>,
    seen_forming_keys: BTreeSet<PatternKey>,
    seen_confirmed_keys: BTreeSet<(PatternKey, DateTime<Utc>)>,
}

impl CausalAnalyzerState {
    fn new(timeframe: Timeframe, params: PatternParams) -> Self {
        Self {
            timeframe,
            params,
            confirmed_pivots: Vec::new(),
            zigzag: Vec::new(),
            prev_close: None,
            tr_seed: Vec::with_capacity(params.atr_period.max(1)),
            atr: None,
            active_forming: Vec::new(),
            confirmed: Vec::new(),
            seen_forming_keys: BTreeSet::new(),
            seen_confirmed_keys: BTreeSet::new(),
        }
    }

    fn update_atr(&mut self, bar: &Bar) -> Decimal {
        let h = bar.high.value();
        let l = bar.low.value();
        let c = bar.close.value();
        let tr = match self.prev_close {
            None => h - l,
            Some(pc) => (h - l).max((h - pc).abs()).max((l - pc).abs()),
        };
        self.prev_close = Some(c);

        let period = self.params.atr_period.max(1);
        let n = Decimal::from(period);
        match self.atr {
            None => {
                self.tr_seed.push(tr);
                if self.tr_seed.len() >= period {
                    let avg = self.tr_seed.iter().copied().sum::<Decimal>() / n;
                    self.atr = Some(avg);
                    avg
                } else {
                    let k = Decimal::from(self.tr_seed.len());
                    self.tr_seed.iter().copied().sum::<Decimal>() / k
                }
            }
            Some(prev) => {
                let next = (prev * (n - Decimal::ONE) + tr) / n;
                self.atr = Some(next);
                next
            }
        }
    }

    fn record_causal_pivots(&mut self, bars: &[Bar], idx: usize, atr_val: Decimal) {
        let span = self.params.pivot_span;
        if span == 0 || idx < 2 * span {
            return;
        }
        let p = idx - span;
        // Confirmed strictly using bars in [p - span ..= p + span] where p + span == idx.
        let win = &bars[(p - span)..=idx];
        let p_high = bars[p].high;
        let p_low = bars[p].low;

        let is_high = win.iter().enumerate().all(|(k, b)| {
            if k < span {
                b.high <= p_high
            } else if k > span {
                b.high < p_high
            } else {
                true
            }
        });
        let is_low = win.iter().enumerate().all(|(k, b)| {
            if k < span {
                b.low >= p_low
            } else if k > span {
                b.low > p_low
            } else {
                true
            }
        });

        if is_high {
            let pv = SwingPivot {
                bar_idx: p,
                confirmed_idx: idx,
                bar_ts: bars[p].timestamp,
                price: p_high,
                is_high: true,
            };
            self.confirmed_pivots.push(pv.clone());
            self.push_zigzag(pv, atr_val);
        }
        if is_low {
            let pv = SwingPivot {
                bar_idx: p,
                confirmed_idx: idx,
                bar_ts: bars[p].timestamp,
                price: p_low,
                is_high: false,
            };
            self.confirmed_pivots.push(pv.clone());
            self.push_zigzag(pv, atr_val);
        }
    }

    fn push_zigzag(&mut self, pv: SwingPivot, atr_val: Decimal) {
        let min_move = {
            let atr_req = atr_val * self.params.min_swing_atr;
            let pct_req = self
                .params
                .min_swing_pct
                .map_or(Decimal::ZERO, |pct| pv.price.value() * pct);
            atr_req.max(pct_req)
        };
        let Some(last) = self.zigzag.last_mut() else {
            self.zigzag.push(pv);
            return;
        };
        if last.is_high == pv.is_high {
            if (pv.is_high && pv.price > last.price) || (!pv.is_high && pv.price < last.price) {
                *last = pv;
            }
        } else if (pv.price.value() - last.price.value()).abs() >= min_move {
            self.zigzag.push(pv);
        }
    }

    fn step(&mut self, bars: &[Bar], idx: usize) {
        let cur = &bars[idx];
        let cur_atr = self.update_atr(cur).max(Decimal::new(1, 2));

        // 1. Evaluate existing FormingArmed setups against bar `idx` first
        //    (breakout or pre-breakout invalidation).
        let mut still_active = Vec::with_capacity(self.active_forming.len());
        let mut newly_confirmed = Vec::new();
        for (key, pattern, armed_idx) in std::mem::take(&mut self.active_forming) {
            if idx <= armed_idx {
                still_active.push((key, pattern, armed_idx));
                continue;
            }
            let broke_out = match pattern.direction {
                SignalDirection::Bullish | SignalDirection::Neutral => {
                    cur.close > pattern.breakout_level
                }
                SignalDirection::Bearish => cur.close < pattern.breakout_level,
            };
            let invalidated = match pattern.direction {
                SignalDirection::Bullish | SignalDirection::Neutral => {
                    cur.low <= pattern.invalidation_level
                }
                SignalDirection::Bearish => cur.high >= pattern.invalidation_level,
            };

            if invalidated {
                // Invalidated before or on the bar; drop from active setups.
                continue;
            } else if broke_out {
                let confirmed = ChartPattern::new(
                    pattern.kind,
                    pattern.direction,
                    pattern.timeframe,
                    PatternStage::BreakoutConfirmed,
                    pattern.pivots,
                    pattern.breakout_level,
                    pattern.invalidation_level,
                    pattern.measured_target,
                    bump_quality(pattern.quality, 10),
                    pattern.formed_from,
                    pattern.armed_at,
                    Some(cur.timestamp),
                );
                if let Ok(c) = confirmed {
                    newly_confirmed.push(c);
                }
            } else {
                still_active.push((key, pattern, armed_idx));
            }
        }
        self.active_forming = still_active;
        for c in newly_confirmed {
            self.push_confirmed(c);
        }

        // 2. Advance causal pivots & ZigZag (only up to bar idx).
        self.record_causal_pivots(bars, idx, cur_atr);

        // 3. Detect newly armed geometric setups (uses only bars[0..=idx] and confirmed pivots <= idx).
        self.detect_flag_and_pennant(bars, idx, cur_atr);
        self.detect_triangles_and_wedges(bars, idx);
        self.detect_rectangle(bars, idx);
        self.detect_darvas_box(bars, idx);
        self.detect_double_top_bottom(bars, idx);
        self.detect_head_and_shoulders(bars, idx);
        self.detect_cup_and_handle(bars, idx);
        self.detect_vcp(bars, idx);

        // 4. Phase C multi-bar candlesticks (emitted at completion bar idx).
        if self.params.include_candlesticks {
            self.detect_multibar_candlesticks(bars, idx);
        }
    }

    fn finish(self) -> Vec<ChartPattern> {
        let mut out = self.confirmed;
        if self.params.include_forming {
            out.extend(self.active_forming.into_iter().map(|(_, p, _)| p));
        }
        out.sort_by(|a, b| {
            a.armed_at
                .cmp(&b.armed_at)
                .then_with(|| a.formed_from.cmp(&b.formed_from))
                .then_with(|| kind_ord(a.kind).cmp(&kind_ord(b.kind)))
                .then_with(|| dir_ord(a.direction).cmp(&dir_ord(b.direction)))
        });
        out.dedup_by(|a, b| make_key(a) == make_key(b) && a.stage == b.stage);
        out
    }

    fn push_forming(&mut self, pattern: ChartPattern, armed_idx: usize) {
        let key = make_key(&pattern);
        if self.seen_forming_keys.contains(&key) {
            return;
        }
        self.seen_forming_keys.insert(key.clone());
        self.active_forming.push((key, pattern, armed_idx));
    }

    fn push_confirmed(&mut self, pattern: ChartPattern) {
        let ts = pattern.confirmed_at.unwrap_or(pattern.armed_at);
        let key = (make_key(&pattern), ts);
        if self.seen_confirmed_keys.insert(key) {
            self.confirmed.push(pattern);
        }
    }

    fn detect_flag_and_pennant(&mut self, bars: &[Bar], idx: usize, atr: Decimal) {
        let min_cons = self.params.min_consolidation_bars.max(3);
        let pole_len = 5usize;
        if idx < pole_len + min_cons {
            return;
        }
        // Check a compact consolidation ending at idx: window bars[cons_start..=idx].
        let cons_start = idx + 1 - min_cons;
        let pole_start = cons_start.saturating_sub(pole_len);
        if cons_start <= pole_start {
            return;
        }

        let cons = &bars[cons_start..=idx];
        let pole = &bars[pole_start..cons_start];
        let Some(pole_low) = pole.iter().map(|b| b.low).min() else {
            return;
        };
        let Some(pole_high) = pole.iter().map(|b| b.high).max() else {
            return;
        };
        let Some(cons_low) = cons.iter().map(|b| b.low).min() else {
            return;
        };
        let Some(cons_high) = cons.iter().map(|b| b.high).max() else {
            return;
        };

        let pole_height = pole_high.value() - pole_low.value();
        let cons_height = cons_high.value() - cons_low.value();
        if pole_height < atr * self.params.min_pole_atr || cons_height <= Decimal::ZERO {
            return;
        }

        // Range shrinkage across consolidation halves discriminates pennant vs flag channel.
        let half = min_cons / 2;
        let first_range = cons[..half]
            .iter()
            .map(|b| b.high.value() - b.low.value())
            .max()
            .unwrap_or(Decimal::ZERO);
        let second_range = cons[half..]
            .iter()
            .map(|b| b.high.value() - b.low.value())
            .max()
            .unwrap_or(Decimal::ZERO);
        let is_pennant = second_range < first_range
            && cons_high.value() >= cons.last().map_or(Decimal::ZERO, |b| b.high.value());
        let kind = if is_pennant {
            PatternKind::Pennant
        } else {
            PatternKind::Flag
        };

        // Bullish flag / pennant: pole went low->high before consolidation; consolidation stays in upper 50% of pole.
        let pole_first_close = pole[0].close.value();
        let pole_last_close = pole.last().map_or(Decimal::ZERO, |b| b.close.value());
        let midpoint = pole_low.value() + pole_height / Decimal::TWO;

        if pole_last_close > pole_first_close
            && cons_low.value() >= midpoint
            && bars[idx].close <= cons_high
            && bars[idx].low >= cons_low
        {
            let breakout = cons_high;
            let invalidation = cons_low;
            if invalidation < breakout
                && let Some(target) = Price::try_new(breakout.value() + pole_height).ok()
                && let Ok(pat) = ChartPattern::new(
                    kind,
                    SignalDirection::Bullish,
                    self.timeframe,
                    PatternStage::FormingArmed,
                    vec![
                        pivot_at(&bars[pole_start], pole_low, "low"),
                        pivot_at(&bars[cons_start - 1], pole_high, "high"),
                        pivot_at(&bars[idx], cons_low, "low"),
                    ],
                    breakout,
                    invalidation,
                    Some(target),
                    75,
                    bars[pole_start].timestamp,
                    bars[idx].timestamp,
                    None,
                )
            {
                self.push_forming(pat, idx);
            }
        } else if pole_last_close < pole_first_close
            && cons_high.value() <= midpoint
            && bars[idx].close >= cons_low
            && bars[idx].high <= cons_high
        {
            let breakout = cons_low;
            let invalidation = cons_high;
            let raw_target = breakout.value() - pole_height;
            if invalidation > breakout
                && raw_target > Decimal::ZERO
                && let Ok(target) = Price::try_new(raw_target)
                && let Ok(pat) = ChartPattern::new(
                    kind,
                    SignalDirection::Bearish,
                    self.timeframe,
                    PatternStage::FormingArmed,
                    vec![
                        pivot_at(&bars[pole_start], pole_high, "high"),
                        pivot_at(&bars[cons_start - 1], pole_low, "low"),
                        pivot_at(&bars[idx], cons_high, "high"),
                    ],
                    breakout,
                    invalidation,
                    Some(target),
                    75,
                    bars[pole_start].timestamp,
                    bars[idx].timestamp,
                    None,
                )
            {
                self.push_forming(pat, idx);
            }
        }
    }

    fn detect_triangles_and_wedges(&mut self, bars: &[Bar], idx: usize) {
        let highs: Vec<&SwingPivot> = self.zigzag.iter().filter(|p| p.is_high).collect();
        let lows: Vec<&SwingPivot> = self.zigzag.iter().filter(|p| !p.is_high).collect();
        if highs.len() < 2 || lows.len() < 2 {
            return;
        }
        let h1 = highs[highs.len() - 2];
        let h2 = highs[highs.len() - 1];
        let l1 = lows[lows.len() - 2];
        let l2 = lows[lows.len() - 1];

        let formed_idx = h1.bar_idx.min(l1.bar_idx);
        let confirm_idx = h2.confirmed_idx.max(l2.confirmed_idx);
        if confirm_idx != idx {
            return;
        }

        let span_bars = idx.saturating_sub(formed_idx);
        if span_bars < self.params.min_consolidation_bars
            || span_bars > self.params.max_consolidation_bars * 2
        {
            return;
        }

        let tol = self.params.tolerance_pct;
        let h_flat = near_equal(h1.price.value(), h2.price.value(), tol);
        let l_flat = near_equal(l1.price.value(), l2.price.value(), tol);
        let highs_rising = h2.price > h1.price && !h_flat;
        let highs_falling = h2.price < h1.price && !h_flat;
        let lows_rising = l2.price > l1.price && !l_flat;
        let lows_falling = l2.price < l1.price && !l_flat;

        let pivots = vec![
            h1.to_pattern_pivot(),
            l1.to_pattern_pivot(),
            h2.to_pattern_pivot(),
            l2.to_pattern_pivot(),
        ];
        let tail = &bars[h2.bar_idx.max(l2.bar_idx) + 1..=idx];

        // Ascending Triangle: flat highs, rising lows.
        if h_flat && lows_rising {
            let resistance = h1.price.max(h2.price);
            let support = l2.price;
            let height = resistance.value() - l1.price.value();
            if support < resistance
                && height > Decimal::ZERO
                && !tail
                    .iter()
                    .any(|b| b.close > resistance || b.low <= support)
                && let Ok(target) = Price::try_new(resistance.value() + height)
                && let Ok(pat) = ChartPattern::new(
                    PatternKind::TriangleAscending,
                    SignalDirection::Bullish,
                    self.timeframe,
                    PatternStage::FormingArmed,
                    pivots,
                    resistance,
                    support,
                    Some(target),
                    80,
                    bars[formed_idx].timestamp,
                    bars[idx].timestamp,
                    None,
                )
            {
                self.push_forming(pat, idx);
            }
            return;
        }

        // Descending Triangle: flat lows, falling highs.
        if l_flat && highs_falling {
            let support = l1.price.min(l2.price);
            let resistance = h2.price;
            let height = h1.price.value() - support.value();
            let raw_target = support.value() - height;
            if resistance > support
                && height > Decimal::ZERO
                && raw_target > Decimal::ZERO
                && !tail
                    .iter()
                    .any(|b| b.close < support || b.high >= resistance)
                && let Ok(target) = Price::try_new(raw_target)
                && let Ok(pat) = ChartPattern::new(
                    PatternKind::TriangleDescending,
                    SignalDirection::Bearish,
                    self.timeframe,
                    PatternStage::FormingArmed,
                    pivots,
                    support,
                    resistance,
                    Some(target),
                    80,
                    bars[formed_idx].timestamp,
                    bars[idx].timestamp,
                    None,
                )
            {
                self.push_forming(pat, idx);
            }
            return;
        }

        // Symmetric Triangle: falling highs, rising lows.
        if highs_falling && lows_rising {
            let upper = h2.price;
            let lower = l2.price;
            let height = h1.price.value() - l1.price.value();
            if lower < upper
                && height > Decimal::ZERO
                && !tail.iter().any(|b| b.close > upper || b.close < lower)
                && let Ok(pat) = ChartPattern::new(
                    PatternKind::TriangleSymmetric,
                    SignalDirection::Neutral,
                    self.timeframe,
                    PatternStage::FormingArmed,
                    pivots,
                    upper,
                    lower,
                    Price::try_new(upper.value() + height).ok(),
                    72,
                    bars[formed_idx].timestamp,
                    bars[idx].timestamp,
                    None,
                )
            {
                self.push_forming(pat, idx);
            }
            return;
        }

        // Rising Wedge (bearish reversal): rising highs & steeper rising lows.
        if highs_rising && lows_rising {
            let h_slope = slope_decimal(h1, h2);
            let l_slope = slope_decimal(l1, l2);
            if l_slope > h_slope {
                let breakout = l2.price;
                let invalidation = h2.price;
                let base_height = (h1.price.value() - l1.price.value()).abs();
                let raw_target = breakout.value() - base_height;
                if invalidation > breakout
                    && raw_target > Decimal::ZERO
                    && !tail
                        .iter()
                        .any(|b| b.close < breakout || b.high >= invalidation)
                    && let Ok(target) = Price::try_new(raw_target)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::Wedge,
                        SignalDirection::Bearish,
                        self.timeframe,
                        PatternStage::FormingArmed,
                        pivots,
                        breakout,
                        invalidation,
                        Some(target),
                        74,
                        bars[formed_idx].timestamp,
                        bars[idx].timestamp,
                        None,
                    )
                {
                    self.push_forming(pat, idx);
                }
            }
        } else if highs_falling && lows_falling {
            // Falling Wedge (bullish reversal): falling lows & steeper falling highs.
            let h_slope = slope_decimal(h1, h2); // negative
            let l_slope = slope_decimal(l1, l2); // negative
            if h_slope < l_slope {
                let breakout = h2.price;
                let invalidation = l2.price;
                let base_height = (h1.price.value() - l1.price.value()).abs();
                if invalidation < breakout
                    && base_height > Decimal::ZERO
                    && !tail
                        .iter()
                        .any(|b| b.close > breakout || b.low <= invalidation)
                    && let Ok(target) = Price::try_new(breakout.value() + base_height)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::Wedge,
                        SignalDirection::Bullish,
                        self.timeframe,
                        PatternStage::FormingArmed,
                        pivots,
                        breakout,
                        invalidation,
                        Some(target),
                        74,
                        bars[formed_idx].timestamp,
                        bars[idx].timestamp,
                        None,
                    )
                {
                    self.push_forming(pat, idx);
                }
            }
        }
    }

    fn detect_rectangle(&mut self, bars: &[Bar], idx: usize) {
        let highs: Vec<&SwingPivot> = self.zigzag.iter().filter(|p| p.is_high).collect();
        let lows: Vec<&SwingPivot> = self.zigzag.iter().filter(|p| !p.is_high).collect();
        if highs.len() < 2 || lows.len() < 2 {
            return;
        }
        let h1 = highs[highs.len() - 2];
        let h2 = highs[highs.len() - 1];
        let l1 = lows[lows.len() - 2];
        let l2 = lows[lows.len() - 1];
        if h2.confirmed_idx.max(l2.confirmed_idx) != idx {
            return;
        }
        let tol = self.params.tolerance_pct;
        if !(near_equal(h1.price.value(), h2.price.value(), tol)
            && near_equal(l1.price.value(), l2.price.value(), tol))
        {
            return;
        }
        let box_top = h1.price.max(h2.price);
        let box_low = l1.price.min(l2.price);
        let height = box_top.value() - box_low.value();
        if height <= Decimal::ZERO {
            return;
        }
        let formed_idx = h1.bar_idx.min(l1.bar_idx);
        let tail = &bars[h2.bar_idx.max(l2.bar_idx) + 1..=idx];
        if tail.iter().any(|b| b.close > box_top || b.close < box_low) {
            return;
        }
        if let Ok(pat) = ChartPattern::new(
            PatternKind::Rectangle,
            SignalDirection::Neutral,
            self.timeframe,
            PatternStage::FormingArmed,
            vec![
                h1.to_pattern_pivot(),
                l1.to_pattern_pivot(),
                h2.to_pattern_pivot(),
                l2.to_pattern_pivot(),
            ],
            box_top,
            box_low,
            Price::try_new(box_top.value() + height).ok(),
            75,
            bars[formed_idx].timestamp,
            bars[idx].timestamp,
            None,
        ) {
            self.push_forming(pat, idx);
        }
    }

    fn detect_darvas_box(&mut self, bars: &[Bar], idx: usize) {
        let k = self.params.darvas_confirm_bars.max(3);
        let lookback = self.params.darvas_lookback.max(k + 2);
        if idx < lookback {
            return;
        }
        // Box top candidate at peak_idx = idx - k: it was a `lookback`-bar high and next `k` bars stayed below it.
        let peak_idx = idx - k;
        if peak_idx < lookback - k {
            return;
        }
        let prior_start = peak_idx + 1 - (lookback - k);
        let peak_high = bars[peak_idx].high;
        let is_new_high = bars[prior_start..peak_idx]
            .iter()
            .all(|b| b.high < peak_high);
        if !is_new_high {
            return;
        }
        let cons = &bars[(peak_idx + 1)..=idx];
        if cons.iter().any(|b| b.high >= peak_high) {
            return;
        }
        let Some(box_low) = cons.iter().map(|b| b.low).min() else {
            return;
        };
        if box_low >= peak_high {
            return;
        }
        let height = peak_high.value() - box_low.value();
        if let Ok(target) = Price::try_new(peak_high.value() + height)
            && let Ok(pat) = ChartPattern::new(
                PatternKind::DarvasBox,
                SignalDirection::Bullish,
                self.timeframe,
                PatternStage::FormingArmed,
                vec![
                    pivot_at(&bars[peak_idx], peak_high, "high"),
                    pivot_at(&bars[idx], box_low, "low"),
                ],
                peak_high,
                box_low,
                Some(target),
                78,
                bars[peak_idx].timestamp,
                bars[idx].timestamp,
                None,
            )
        {
            self.push_forming(pat, idx);
        }
    }

    fn detect_double_top_bottom(&mut self, bars: &[Bar], idx: usize) {
        if self.zigzag.len() < 3 {
            return;
        }
        let n = self.zigzag.len();
        let a = &self.zigzag[n - 3];
        let mid = &self.zigzag[n - 2];
        let b = &self.zigzag[n - 1];
        if b.confirmed_idx > idx {
            return;
        }
        let tol = self.params.tolerance_pct;
        let cur = &bars[idx];

        // Double Top (High - Low - High), broken below neckline (mid.price).
        if a.is_high
            && !mid.is_high
            && b.is_high
            && near_equal(a.price.value(), b.price.value(), tol)
            && cur.close < mid.price
            && cur.high < b.price
        {
            // Ensure no prior close after b.bar_idx already triggered this neckline break.
            let prev_broke = bars[(b.bar_idx + 1)..idx]
                .iter()
                .any(|bar| bar.close < mid.price);
            if !prev_broke {
                let height = a.price.max(b.price).value() - mid.price.value();
                let raw_target = mid.price.value() - height;
                if height > Decimal::ZERO
                    && raw_target > Decimal::ZERO
                    && let Ok(target) = Price::try_new(raw_target)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::DoubleTop,
                        SignalDirection::Bearish,
                        self.timeframe,
                        PatternStage::BreakoutConfirmed,
                        vec![
                            a.to_pattern_pivot(),
                            mid.to_pattern_pivot(),
                            b.to_pattern_pivot(),
                        ],
                        mid.price,
                        b.price,
                        Some(target),
                        82,
                        a.bar_ts,
                        b.bar_ts,
                        Some(cur.timestamp),
                    )
                {
                    self.push_confirmed(pat);
                }
            }
        }
        // Double Bottom (Low - High - Low), broken above neckline (mid.price).
        else if !a.is_high
            && mid.is_high
            && !b.is_high
            && near_equal(a.price.value(), b.price.value(), tol)
            && cur.close > mid.price
            && cur.low > b.price
        {
            let prev_broke = bars[(b.bar_idx + 1)..idx]
                .iter()
                .any(|bar| bar.close > mid.price);
            if !prev_broke {
                let height = mid.price.value() - a.price.min(b.price).value();
                if height > Decimal::ZERO
                    && let Ok(target) = Price::try_new(mid.price.value() + height)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::DoubleBottom,
                        SignalDirection::Bullish,
                        self.timeframe,
                        PatternStage::BreakoutConfirmed,
                        vec![
                            a.to_pattern_pivot(),
                            mid.to_pattern_pivot(),
                            b.to_pattern_pivot(),
                        ],
                        mid.price,
                        b.price,
                        Some(target),
                        82,
                        a.bar_ts,
                        b.bar_ts,
                        Some(cur.timestamp),
                    )
                {
                    self.push_confirmed(pat);
                }
            }
        }
    }

    fn detect_head_and_shoulders(&mut self, bars: &[Bar], idx: usize) {
        if self.zigzag.len() < 5 {
            return;
        }
        let n = self.zigzag.len();
        let ls = &self.zigzag[n - 5];
        let nl1 = &self.zigzag[n - 4];
        let head = &self.zigzag[n - 3];
        let nl2 = &self.zigzag[n - 2];
        let rs = &self.zigzag[n - 1];
        if rs.confirmed_idx > idx {
            return;
        }
        let cur = &bars[idx];
        let tol = self.params.tolerance_pct * Decimal::TWO;

        // Bearish Head & Shoulders (H - L - H - L - H).
        if ls.is_high
            && !nl1.is_high
            && head.is_high
            && !nl2.is_high
            && rs.is_high
            && head.price > ls.price
            && head.price > rs.price
            && near_equal(ls.price.value(), rs.price.value(), tol)
        {
            let neckline = nl1.price.min(nl2.price);
            let prev_broke = bars[(rs.bar_idx + 1)..idx]
                .iter()
                .any(|b| b.close < neckline);
            if !prev_broke && cur.close < neckline && cur.high < rs.price {
                let height = head.price.value() - neckline.value();
                let raw_target = neckline.value() - height;
                if height > Decimal::ZERO
                    && raw_target > Decimal::ZERO
                    && let Ok(target) = Price::try_new(raw_target)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::HeadAndShoulders,
                        SignalDirection::Bearish,
                        self.timeframe,
                        PatternStage::BreakoutConfirmed,
                        vec![
                            ls.to_pattern_pivot(),
                            nl1.to_pattern_pivot(),
                            head.to_pattern_pivot(),
                            nl2.to_pattern_pivot(),
                            rs.to_pattern_pivot(),
                        ],
                        neckline,
                        rs.price,
                        Some(target),
                        85,
                        ls.bar_ts,
                        rs.bar_ts,
                        Some(cur.timestamp),
                    )
                {
                    self.push_confirmed(pat);
                }
            }
        }
        // Inverse Head & Shoulders (L - H - L - H - L).
        else if !ls.is_high
            && nl1.is_high
            && !head.is_high
            && nl2.is_high
            && !rs.is_high
            && head.price < ls.price
            && head.price < rs.price
            && near_equal(ls.price.value(), rs.price.value(), tol)
        {
            let neckline = nl1.price.max(nl2.price);
            let prev_broke = bars[(rs.bar_idx + 1)..idx]
                .iter()
                .any(|b| b.close > neckline);
            if !prev_broke && cur.close > neckline && cur.low > rs.price {
                let height = neckline.value() - head.price.value();
                if height > Decimal::ZERO
                    && let Ok(target) = Price::try_new(neckline.value() + height)
                    && let Ok(pat) = ChartPattern::new(
                        PatternKind::InverseHeadAndShoulders,
                        SignalDirection::Bullish,
                        self.timeframe,
                        PatternStage::BreakoutConfirmed,
                        vec![
                            ls.to_pattern_pivot(),
                            nl1.to_pattern_pivot(),
                            head.to_pattern_pivot(),
                            nl2.to_pattern_pivot(),
                            rs.to_pattern_pivot(),
                        ],
                        neckline,
                        rs.price,
                        Some(target),
                        85,
                        ls.bar_ts,
                        rs.bar_ts,
                        Some(cur.timestamp),
                    )
                {
                    self.push_confirmed(pat);
                }
            }
        }
    }

    fn detect_cup_and_handle(&mut self, bars: &[Bar], idx: usize) {
        if self.zigzag.len() < 4 {
            return;
        }
        // Look for H_left - L_cup - H_right - L_handle (all confirmed <= idx).
        let n = self.zigzag.len();
        let left_lip = &self.zigzag[n - 4];
        let cup_bottom = &self.zigzag[n - 3];
        let right_lip = &self.zigzag[n - 2];
        let handle_low = &self.zigzag[n - 1];
        if handle_low.confirmed_idx != idx {
            return;
        }
        if !(left_lip.is_high && !cup_bottom.is_high && right_lip.is_high && !handle_low.is_high) {
            return;
        }
        if cup_bottom.bar_idx.saturating_sub(left_lip.bar_idx) < 3
            || right_lip.bar_idx.saturating_sub(cup_bottom.bar_idx) < 3
        {
            return;
        }
        let tol = self.params.tolerance_pct;
        if !near_equal(left_lip.price.value(), right_lip.price.value(), tol) {
            return;
        }
        let rim = left_lip.price.max(right_lip.price);
        let cup_depth = rim.value() - cup_bottom.price.value();
        let handle_depth = right_lip.price.value() - handle_low.price.value();
        // Handle pullback must be positive and shallow (<= 50% of cup depth).
        if cup_depth <= Decimal::ZERO
            || handle_depth <= Decimal::ZERO
            || handle_depth > cup_depth / Decimal::TWO
        {
            return;
        }
        let tail = &bars[handle_low.bar_idx + 1..=idx];
        if tail
            .iter()
            .any(|b| b.close > rim || b.low <= handle_low.price)
        {
            return;
        }
        if let Ok(target) = Price::try_new(rim.value() + cup_depth)
            && let Ok(pat) = ChartPattern::new(
                PatternKind::CupAndHandle,
                SignalDirection::Bullish,
                self.timeframe,
                PatternStage::FormingArmed,
                vec![
                    left_lip.to_pattern_pivot(),
                    cup_bottom.to_pattern_pivot(),
                    right_lip.to_pattern_pivot(),
                    handle_low.to_pattern_pivot(),
                ],
                rim,
                handle_low.price,
                Some(target),
                84,
                left_lip.bar_ts,
                bars[idx].timestamp,
                None,
            )
        {
            self.push_forming(pat, idx);
        }
    }

    fn detect_vcp(&mut self, bars: &[Bar], idx: usize) {
        if self.zigzag.len() < 4 {
            return;
        }
        // Contraction pairs (H1 -> L1) followed by tighter (H2 -> L2).
        let n = self.zigzag.len();
        let h1 = &self.zigzag[n - 4];
        let l1 = &self.zigzag[n - 3];
        let h2 = &self.zigzag[n - 2];
        let l2 = &self.zigzag[n - 1];
        if l2.confirmed_idx != idx {
            return;
        }
        if !(h1.is_high && !l1.is_high && h2.is_high && !l2.is_high) {
            return;
        }
        let r1 = h1.price.value() - l1.price.value();
        let r2 = h2.price.value() - l2.price.value();
        if r1 <= Decimal::ZERO || r2 <= Decimal::ZERO {
            return;
        }
        // Strict volatility contraction: R2 <= 65% of R1 and higher low (L2 > L1).
        let tighten_cap = r1 * Decimal::new(65, 2);
        if r2 > tighten_cap || l2.price <= l1.price {
            return;
        }
        let pivot_breakout = h2.price;
        let stop = l2.price;
        let tail = &bars[l2.bar_idx + 1..=idx];
        if tail
            .iter()
            .any(|b| b.close > pivot_breakout || b.low <= stop)
        {
            return;
        }
        if let Ok(pat) = ChartPattern::new(
            PatternKind::Vcp,
            SignalDirection::Bullish,
            self.timeframe,
            PatternStage::FormingArmed,
            vec![
                h1.to_pattern_pivot(),
                l1.to_pattern_pivot(),
                h2.to_pattern_pivot(),
                l2.to_pattern_pivot(),
            ],
            pivot_breakout,
            stop,
            None, // Plan 0002: VCP measured_target is None (trail-only / ATR fallback).
            82,
            h1.bar_ts,
            bars[idx].timestamp,
            None,
        ) {
            self.push_forming(pat, idx);
        }
    }

    fn detect_multibar_candlesticks(&mut self, bars: &[Bar], idx: usize) {
        if idx < 1 {
            return;
        }
        let cur = &bars[idx];
        let prev = &bars[idx - 1];

        let cur_open = cur.open.value();
        let cur_close = cur.close.value();
        let prev_open = prev.open.value();
        let prev_close = prev.close.value();

        // 2-bar patterns
        // Bullish Harami: strong bearish prev bar, small bullish body strictly inside prev body.
        if prev_close < prev_open
            && cur_close > cur_open
            && cur_open >= prev_close
            && cur_close <= prev_open
            && (cur_close - cur_open) < (prev_open - prev_close)
        {
            self.emit_candlestick(
                SignalDirection::Bullish,
                &[prev, cur],
                cur.high,
                prev.low.min(cur.low),
                70,
            );
        }

        // Bearish Harami: strong bullish prev bar, small bearish body strictly inside prev body.
        if prev_close > prev_open
            && cur_close < cur_open
            && cur_open <= prev_close
            && cur_close >= prev_open
            && (cur_open - cur_close) < (prev_close - prev_open)
        {
            self.emit_candlestick(
                SignalDirection::Bearish,
                &[prev, cur],
                cur.low,
                prev.high.max(cur.high),
                70,
            );
        }

        // Piercing Line: prev bearish, cur opens <= prev low (or below prev close) and closes > midpoint of prev body.
        if prev_close < prev_open && cur_close > cur_open {
            let prev_mid = (prev_open + prev_close) / Decimal::TWO;
            if cur_open < prev_close && cur_close > prev_mid && cur_close < prev_open {
                self.emit_candlestick(
                    SignalDirection::Bullish,
                    &[prev, cur],
                    cur.high,
                    cur.low.min(prev.low),
                    72,
                );
            }
        }

        // Dark Cloud Cover: prev bullish, cur opens > prev close and closes < midpoint of prev body.
        if prev_close > prev_open && cur_close < cur_open {
            let prev_mid = (prev_open + prev_close) / Decimal::TWO;
            if cur_open > prev_close && cur_close < prev_mid && cur_close > prev_open {
                self.emit_candlestick(
                    SignalDirection::Bearish,
                    &[prev, cur],
                    cur.low,
                    cur.high.max(prev.high),
                    72,
                );
            }
        }

        // Inside Bar: cur range strictly within prev range.
        if cur.high < prev.high && cur.low > prev.low {
            self.emit_candlestick(
                SignalDirection::Neutral,
                &[prev, cur],
                prev.high,
                prev.low,
                65,
            );
        }

        // Outside Bar: cur range strictly engulfs prev high and low.
        if cur.high > prev.high && cur.low < prev.low {
            if cur.close > cur.open {
                self.emit_candlestick(
                    SignalDirection::Bullish,
                    &[prev, cur],
                    cur.high,
                    cur.low,
                    68,
                );
            } else if cur.close < cur.open {
                self.emit_candlestick(
                    SignalDirection::Bearish,
                    &[prev, cur],
                    cur.low,
                    cur.high,
                    68,
                );
            }
        }

        // 3-bar patterns
        if idx < 2 {
            return;
        }
        let b0 = &bars[idx - 2];
        let b1 = prev;
        let b2 = cur;

        let b0_body = (b0.close.value() - b0.open.value()).abs();
        let b1_body = (b1.close.value() - b1.open.value()).abs();
        let b2_body = (b2.close.value() - b2.open.value()).abs();
        let half_b0 = b0_body / Decimal::TWO;

        // Morning Star: big red, small star, big green closing above b0 midpoint.
        if b0.close < b0.open
            && b1_body < half_b0
            && b2.close > b2.open
            && b2_body > b1_body
            && b2.close.value() > (b0.open.value() + b0.close.value()) / Decimal::TWO
        {
            let inv = b0.low.min(b1.low).min(b2.low);
            self.emit_candlestick(SignalDirection::Bullish, &[b0, b1, b2], b2.high, inv, 78);
        }

        // Evening Star: big green, small star, big red closing below b0 midpoint.
        if b0.close > b0.open
            && b1_body < half_b0
            && b2.close < b2.open
            && b2_body > b1_body
            && b2.close.value() < (b0.open.value() + b0.close.value()) / Decimal::TWO
        {
            let inv = b0.high.max(b1.high).max(b2.high);
            self.emit_candlestick(SignalDirection::Bearish, &[b0, b1, b2], b2.low, inv, 78);
        }

        // Three White Soldiers: 3 consecutive bullish closes with rising opens inside prior body & rising closes.
        if b0.close > b0.open
            && b1.close > b1.open
            && b2.close > b2.open
            && b1.close > b0.close
            && b2.close > b1.close
            && b1.open >= b0.open
            && b1.open <= b0.close
            && b2.open >= b1.open
            && b2.open <= b1.close
        {
            self.emit_candlestick(
                SignalDirection::Bullish,
                &[b0, b1, b2],
                b2.high,
                b0.low.min(b1.low),
                80,
            );
        }

        // Three Black Crows: 3 consecutive bearish closes with falling opens inside prior body & falling closes.
        if b0.close < b0.open
            && b1.close < b1.open
            && b2.close < b2.open
            && b1.close < b0.close
            && b2.close < b1.close
            && b1.open <= b0.open
            && b1.open >= b0.close
            && b2.open <= b1.open
            && b2.open >= b1.close
        {
            self.emit_candlestick(
                SignalDirection::Bearish,
                &[b0, b1, b2],
                b2.low,
                b0.high.max(b1.high),
                80,
            );
        }
    }

    fn emit_candlestick(
        &mut self,
        direction: SignalDirection,
        window: &[&Bar],
        breakout: Price,
        invalidation: Price,
        quality: u8,
    ) {
        let Some(first) = window.first() else {
            return;
        };
        let Some(last) = window.last() else {
            return;
        };
        let pivots: Vec<PatternPivot> = window
            .iter()
            .map(|b| PatternPivot {
                bar_ts: b.timestamp,
                price: b.close,
                kind: "close".to_string(),
            })
            .collect();
        let target = match direction {
            SignalDirection::Bullish => {
                if invalidation >= breakout {
                    return;
                }
                let h = breakout.value() - invalidation.value();
                Price::try_new(breakout.value() + h).ok()
            }
            SignalDirection::Bearish => {
                if invalidation <= breakout {
                    return;
                }
                let h = invalidation.value() - breakout.value();
                let raw = breakout.value() - h;
                if raw > Decimal::ZERO {
                    Price::try_new(raw).ok()
                } else {
                    None
                }
            }
            SignalDirection::Neutral => None,
        };
        if let Ok(pat) = ChartPattern::new(
            PatternKind::MultiBarCandlestick,
            direction,
            self.timeframe,
            PatternStage::BreakoutConfirmed,
            pivots,
            breakout,
            invalidation,
            target,
            quality,
            first.timestamp,
            last.timestamp,
            Some(last.timestamp),
        ) {
            self.push_confirmed(pat);
        }
    }
}

fn pivot_at(bar: &Bar, price: Price, kind: &str) -> PatternPivot {
    PatternPivot {
        bar_ts: bar.timestamp,
        price,
        kind: kind.to_string(),
    }
}

fn near_equal(a: Decimal, b: Decimal, tol_pct: Decimal) -> bool {
    let base = a.abs().max(b.abs());
    if base.is_zero() {
        return true;
    }
    (a - b).abs() <= base * tol_pct
}

fn slope_decimal(a: &SwingPivot, b: &SwingPivot) -> Decimal {
    let dx = b.bar_idx.saturating_sub(a.bar_idx);
    if dx == 0 {
        return Decimal::ZERO;
    }
    (b.price.value() - a.price.value()) / Decimal::from(dx)
}

const fn bump_quality(q: u8, delta: u8) -> u8 {
    let sum = q.saturating_add(delta);
    if sum > 100 { 100 } else { sum }
}
