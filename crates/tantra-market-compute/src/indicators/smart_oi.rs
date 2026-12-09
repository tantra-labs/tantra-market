//! Pure-`Decimal`, WASM-portable Smart OI 3-strike zone clustering and
//! unwind-breakout detector (gap 0020).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::indicators::oi_levels::StrikeOi;

/// Side of a clustered 3-strike Smart OI zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmartOiSide {
    /// Call-writer resistance cluster (`CE` OI).
    Resistance,
    /// Put-writer support cluster (`PE` OI).
    Support,
}

/// Direction of an unwind-triggered breakout from a clustered OI wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnwindBreakoutDirection {
    /// Call writers covering/unwinding as spot approaches/pierces resistance.
    BullishUnwind,
    /// Put writers unwinding as spot tests/breaks below support.
    BearishUnwind,
}

/// A 3-strike contiguous OI concentration zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartOiZone {
    /// Support (`PE`) or Resistance (`CE`).
    pub side: SmartOiSide,
    /// Lowest strike in the 3-strike cluster.
    pub low_strike: Decimal,
    /// Anchor (central) strike with peak contribution or middle strike.
    pub anchor_strike: Decimal,
    /// Highest strike in the 3-strike cluster.
    pub high_strike: Decimal,
    /// Sum of dominant-leg OI across the 3 contiguous strikes.
    pub cluster_oi: Decimal,
    /// Net delta-OI across the 3 contiguous strikes (`oi_change` sum).
    pub net_oi_change: Decimal,
    /// Cluster share of total chain OI on that side in `[0, 1]`.
    pub dominance_ratio: Decimal,
}

/// An active unwind breakout/breakdown signal derived from a [`SmartOiZone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartOiBreakout {
    /// Bullish call-unwind breakout or bearish put-unwind breakdown.
    pub direction: UnwindBreakoutDirection,
    /// Strike boundary being breached (`low_strike` for resistance, `high_strike` for support).
    pub trigger_strike: Decimal,
    /// Fraction of cluster OI currently unwinding (`-net_oi_change / cluster_oi`, > 0).
    pub unwind_fraction: Decimal,
    /// Associated zone.
    pub zone: SmartOiZone,
}

/// Summary report emitted by [`SmartOiZoneDetector::analyze`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SmartOiReport {
    /// Support zones sorted by `cluster_oi` descending.
    pub support_zones: Vec<SmartOiZone>,
    /// Resistance zones sorted by `cluster_oi` descending.
    pub resistance_zones: Vec<SmartOiZone>,
    /// Detected unwind breakouts/breakdowns.
    pub breakouts: Vec<SmartOiBreakout>,
    /// Center strike of strongest support cluster, if any.
    pub strongest_support: Option<Decimal>,
    /// Center strike of strongest resistance cluster, if any.
    pub strongest_resistance: Option<Decimal>,
}

/// Parameters controlling [`SmartOiZoneDetector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartOiConfig {
    /// Number of contiguous strikes per cluster (default `3`).
    pub cluster_width: usize,
    /// Minimum unwind fraction `-net_oi_change / cluster_oi` to flag a breakout (default `0.05`).
    pub min_unwind_fraction: Decimal,
    /// Maximum zones kept per side (default `3`).
    pub max_zones_per_side: usize,
}

impl Default for SmartOiConfig {
    fn default() -> Self {
        Self {
            cluster_width: 3,
            min_unwind_fraction: Decimal::new(5, 2), // 5%
            max_zones_per_side: 3,
        }
    }
}

/// Pure-`Decimal` detector for 3-strike Smart OI clusters and unwind breakouts.
#[derive(Debug, Clone, Copy, Default)]
pub struct SmartOiZoneDetector {
    config: SmartOiConfig,
}

impl SmartOiZoneDetector {
    /// Creates a detector with default 3-strike clustering parameters.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a detector with explicit configuration.
    #[must_use]
    pub fn with_config(config: SmartOiConfig) -> Self {
        Self {
            config: SmartOiConfig {
                cluster_width: config.cluster_width.max(1),
                max_zones_per_side: config.max_zones_per_side.max(1),
                ..config
            },
        }
    }

    /// Analyzes an option chain snapshot in exact `Decimal`.
    #[must_use]
    pub fn analyze(&self, spot: Decimal, strikes: &[StrikeOi]) -> SmartOiReport {
        if strikes.is_empty() {
            return SmartOiReport::default();
        }
        let mut sorted: Vec<StrikeOi> = strikes.to_vec();
        sorted.sort_by_key(|s| s.strike);
        // Merge duplicate strike rows deterministically if any exist.
        let mut merged: Vec<StrikeOi> = Vec::with_capacity(sorted.len());
        for s in sorted {
            if let Some(last) = merged.last_mut()
                && last.strike == s.strike
            {
                last.oi_ce += s.oi_ce;
                last.oi_pe += s.oi_pe;
                last.oi_change_ce += s.oi_change_ce;
                last.oi_change_pe += s.oi_change_pe;
            } else {
                merged.push(s);
            }
        }

        let total_ce: Decimal = merged.iter().map(|s| s.oi_ce.max(Decimal::ZERO)).sum();
        let total_pe: Decimal = merged.iter().map(|s| s.oi_pe.max(Decimal::ZERO)).sum();
        let w = self.config.cluster_width.min(merged.len());

        let mut resistance_zones = Vec::new();
        let mut support_zones = Vec::new();

        for win in merged.windows(w) {
            let low_strike = win.first().map(|s| s.strike).unwrap_or(Decimal::ZERO);
            let high_strike = win.last().map(|s| s.strike).unwrap_or(Decimal::ZERO);
            let mid = &win[w / 2];

            // Resistance clusters live at or above spot (call walls capping upside).
            if high_strike >= spot {
                let cluster_ce: Decimal = win.iter().map(|s| s.oi_ce.max(Decimal::ZERO)).sum();
                if cluster_ce > Decimal::ZERO {
                    let net_chg: Decimal = win.iter().map(|s| s.oi_change_ce).sum();
                    let anchor_strike = win
                        .iter()
                        .max_by_key(|s| s.oi_ce)
                        .map(|s| s.strike)
                        .unwrap_or(mid.strike);
                    let dominance = if total_ce > Decimal::ZERO {
                        (cluster_ce / total_ce).min(Decimal::ONE)
                    } else {
                        Decimal::ZERO
                    };
                    resistance_zones.push(SmartOiZone {
                        side: SmartOiSide::Resistance,
                        low_strike,
                        anchor_strike,
                        high_strike,
                        cluster_oi: cluster_ce,
                        net_oi_change: net_chg,
                        dominance_ratio: dominance,
                    });
                }
            }

            // Support clusters live at or below spot (put walls defending downside).
            if low_strike <= spot {
                let cluster_pe: Decimal = win.iter().map(|s| s.oi_pe.max(Decimal::ZERO)).sum();
                if cluster_pe > Decimal::ZERO {
                    let net_chg: Decimal = win.iter().map(|s| s.oi_change_pe).sum();
                    let anchor_strike = win
                        .iter()
                        .max_by_key(|s| s.oi_pe)
                        .map(|s| s.strike)
                        .unwrap_or(mid.strike);
                    let dominance = if total_pe > Decimal::ZERO {
                        (cluster_pe / total_pe).min(Decimal::ONE)
                    } else {
                        Decimal::ZERO
                    };
                    support_zones.push(SmartOiZone {
                        side: SmartOiSide::Support,
                        low_strike,
                        anchor_strike,
                        high_strike,
                        cluster_oi: cluster_pe,
                        net_oi_change: net_chg,
                        dominance_ratio: dominance,
                    });
                }
            }
        }

        // Rank descending by cluster_oi, tie-breaking deterministically by closeness to spot.
        resistance_zones.sort_by(|a, b| {
            b.cluster_oi.cmp(&a.cluster_oi).then_with(|| {
                (a.anchor_strike - spot)
                    .abs()
                    .cmp(&(b.anchor_strike - spot).abs())
            })
        });
        support_zones.sort_by(|a, b| {
            b.cluster_oi.cmp(&a.cluster_oi).then_with(|| {
                (a.anchor_strike - spot)
                    .abs()
                    .cmp(&(b.anchor_strike - spot).abs())
            })
        });

        resistance_zones.truncate(self.config.max_zones_per_side);
        support_zones.truncate(self.config.max_zones_per_side);

        let mut breakouts = Vec::new();
        for z in &resistance_zones {
            if z.cluster_oi > Decimal::ZERO
                && z.net_oi_change < Decimal::ZERO
                && spot >= z.low_strike
            {
                let unwind = (-z.net_oi_change) / z.cluster_oi;
                if unwind >= self.config.min_unwind_fraction {
                    breakouts.push(SmartOiBreakout {
                        direction: UnwindBreakoutDirection::BullishUnwind,
                        trigger_strike: z.low_strike,
                        unwind_fraction: unwind.min(Decimal::ONE),
                        zone: *z,
                    });
                }
            }
        }
        for z in &support_zones {
            if z.cluster_oi > Decimal::ZERO
                && z.net_oi_change < Decimal::ZERO
                && spot <= z.high_strike
            {
                let unwind = (-z.net_oi_change) / z.cluster_oi;
                if unwind >= self.config.min_unwind_fraction {
                    breakouts.push(SmartOiBreakout {
                        direction: UnwindBreakoutDirection::BearishUnwind,
                        trigger_strike: z.high_strike,
                        unwind_fraction: unwind.min(Decimal::ONE),
                        zone: *z,
                    });
                }
            }
        }

        let strongest_support = support_zones.first().map(|z| z.anchor_strike);
        let strongest_resistance = resistance_zones.first().map(|z| z.anchor_strike);

        SmartOiReport {
            support_zones,
            resistance_zones,
            breakouts,
            strongest_support,
            strongest_resistance,
        }
    }
}
