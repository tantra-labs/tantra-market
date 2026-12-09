//! Pure-`Decimal`, WASM-portable 50-session Futures OI Cycle Scanner (gap 0020).

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Single-session four-quadrant buildup classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildupQuadrant {
    /// Price up + OI up (`price_chg_pct > 0 && oi_chg_pct > 0`).
    LongBuildup,
    /// Price down + OI up (`price_chg_pct < 0 && oi_chg_pct > 0`).
    ShortBuildup,
    /// Price up + OI down (`price_chg_pct > 0 && oi_chg_pct < 0`).
    ShortCovering,
    /// Price down + OI down (`price_chg_pct < 0 && oi_chg_pct < 0`).
    LongUnwinding,
    /// Zero price or zero OI change.
    Neutral,
}

/// Multi-session regime identified by [`FuturesCycleScanner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuturesCycleRegime {
    /// `|LB_days - SB_days| <= 5`: two-sided accumulation/hedging favouring range-bound premium selling.
    RangeBoundOptionSell,
    /// Sustained bullish accumulation (`LB_days > SB_days + 5` or `LB + SC > SB + LU`).
    SustainedAccumulation,
    /// Sustained bearish distribution (`SB_days > LB_days + 5` or `SB + LU > LB + SC`).
    SustainedDistribution,
}

/// Continuous near-month futures daily datapoint consumed by [`FuturesCycleScanner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuturesSessionInput {
    /// Trading date.
    pub date: NaiveDate,
    /// Underlying spot close price.
    pub spot_close: Decimal,
    /// Near-month futures close price.
    pub fut_close: Decimal,
    /// Session change in underlying/futures price (%) in decimal form (e.g. `1.25` for +1.25% or `0.0125`).
    pub price_chg_pct: Decimal,
    /// End-of-day open interest (contracts).
    pub oi_contracts: Decimal,
    /// Session change in OI (%).
    pub oi_chg_pct: Decimal,
    /// Futures basis percentage `(fut - spot) / spot * 100`.
    pub basis_pct: Decimal,
    /// Annualized cost-of-carry percentage.
    pub annualized_carry_pct: Decimal,
}

/// Multi-session futures buildup & cycle summary emitted by [`FuturesCycleScanner::scan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuturesCycleReport {
    /// Number of sessions evaluated (capped to window, up to 50 by default).
    pub sessions_evaluated: usize,
    /// Count of Long Buildup sessions (`LB_days`).
    pub lb_days: usize,
    /// Count of Short Buildup sessions (`SB_days`).
    pub sb_days: usize,
    /// Count of Short Covering sessions (`SC_days`).
    pub sc_days: usize,
    /// Count of Long Unwinding sessions (`LU_days`).
    pub lu_days: usize,
    /// Classified multi-session cycle regime.
    pub regime: FuturesCycleRegime,
    /// Exact `Decimal` average basis percentage over the window.
    pub avg_basis_pct: Decimal,
    /// Exact `Decimal` average annualized carry percentage over the window.
    pub avg_carry_pct: Decimal,
    /// Net OI percentage change from the first to last session in the window (`0` if < 2 sessions).
    pub net_oi_chg_pct: Decimal,
    /// Per-session classifications aligned chronologically to evaluated sessions.
    pub quadrants: Vec<(NaiveDate, BuildupQuadrant)>,
}

/// Pure-`Decimal` scanner classifying multi-session futures buildup & cycle regimes.
#[derive(Debug, Clone, Copy)]
pub struct FuturesCycleScanner {
    lookback_sessions: usize,
    balance_tolerance_days: usize,
}

impl Default for FuturesCycleScanner {
    fn default() -> Self {
        Self {
            lookback_sessions: 50,
            balance_tolerance_days: 5,
        }
    }
}

impl FuturesCycleScanner {
    /// Creates a scanner with the canonical 50-session lookback and `|LB - SB| <= 5` range band.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a scanner with custom lookback window and balance threshold.
    #[must_use]
    pub fn with_window(lookback_sessions: usize, balance_tolerance_days: usize) -> Self {
        Self {
            lookback_sessions: lookback_sessions.max(1),
            balance_tolerance_days,
        }
    }

    /// Classifies a single session into one of the four buildup quadrants.
    #[must_use]
    pub fn classify_session(price_chg_pct: Decimal, oi_chg_pct: Decimal) -> BuildupQuadrant {
        if price_chg_pct > Decimal::ZERO && oi_chg_pct > Decimal::ZERO {
            BuildupQuadrant::LongBuildup
        } else if price_chg_pct < Decimal::ZERO && oi_chg_pct > Decimal::ZERO {
            BuildupQuadrant::ShortBuildup
        } else if price_chg_pct > Decimal::ZERO && oi_chg_pct < Decimal::ZERO {
            BuildupQuadrant::ShortCovering
        } else if price_chg_pct < Decimal::ZERO && oi_chg_pct < Decimal::ZERO {
            BuildupQuadrant::LongUnwinding
        } else {
            BuildupQuadrant::Neutral
        }
    }

    /// Scans the chronological slice (taking up to the trailing `lookback_sessions`).
    #[must_use]
    pub fn scan(&self, sessions: &[FuturesSessionInput]) -> FuturesCycleReport {
        if sessions.is_empty() {
            return FuturesCycleReport {
                sessions_evaluated: 0,
                lb_days: 0,
                sb_days: 0,
                sc_days: 0,
                lu_days: 0,
                regime: FuturesCycleRegime::RangeBoundOptionSell,
                avg_basis_pct: Decimal::ZERO,
                avg_carry_pct: Decimal::ZERO,
                net_oi_chg_pct: Decimal::ZERO,
                quadrants: Vec::new(),
            };
        }

        let start = sessions.len().saturating_sub(self.lookback_sessions);
        let slice = &sessions[start..];
        let mut lb_days = 0usize;
        let mut sb_days = 0usize;
        let mut sc_days = 0usize;
        let mut lu_days = 0usize;
        let mut basis_sum = Decimal::ZERO;
        let mut carry_sum = Decimal::ZERO;
        let mut quadrants = Vec::with_capacity(slice.len());

        for s in slice {
            let q = Self::classify_session(s.price_chg_pct, s.oi_chg_pct);
            match q {
                BuildupQuadrant::LongBuildup => lb_days += 1,
                BuildupQuadrant::ShortBuildup => sb_days += 1,
                BuildupQuadrant::ShortCovering => sc_days += 1,
                BuildupQuadrant::LongUnwinding => lu_days += 1,
                BuildupQuadrant::Neutral => {}
            }
            basis_sum += s.basis_pct;
            carry_sum += s.annualized_carry_pct;
            quadrants.push((s.date, q));
        }

        let n = Decimal::from(slice.len());
        let avg_basis_pct = basis_sum / n;
        let avg_carry_pct = carry_sum / n;

        let net_oi_chg_pct = match (slice.first(), slice.last()) {
            (Some(first), Some(last)) if slice.len() >= 2 && first.oi_contracts > Decimal::ZERO => {
                ((last.oi_contracts - first.oi_contracts) / first.oi_contracts) * Decimal::from(100)
            }
            _ => Decimal::ZERO,
        };

        let diff = lb_days.abs_diff(sb_days);
        let regime = if diff <= self.balance_tolerance_days {
            FuturesCycleRegime::RangeBoundOptionSell
        } else if lb_days > sb_days && (lb_days + sc_days) >= (sb_days + lu_days) {
            FuturesCycleRegime::SustainedAccumulation
        } else if sb_days > lb_days {
            FuturesCycleRegime::SustainedDistribution
        } else {
            FuturesCycleRegime::SustainedAccumulation
        };

        FuturesCycleReport {
            sessions_evaluated: slice.len(),
            lb_days,
            sb_days,
            sc_days,
            lu_days,
            regime,
            avg_basis_pct,
            avg_carry_pct,
            net_oi_chg_pct,
            quadrants,
        }
    }
}
