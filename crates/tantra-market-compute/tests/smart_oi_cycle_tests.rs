//! Unit and property-based tests for `SmartOiZoneDetector` & `FuturesCycleScanner` (gap 0020).

use chrono::NaiveDate;
use proptest::prelude::*;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{
    BuildupQuadrant, FuturesCycleRegime, FuturesCycleScanner, FuturesSessionInput, SmartOiConfig,
    SmartOiSide, SmartOiZoneDetector, StrikeOi, UnwindBreakoutDirection,
};

#[test]
fn smart_oi_clusters_three_strikes_and_flags_unwind_breakout() {
    let strikes = vec![
        StrikeOi {
            strike: dec!(23800),
            oi_ce: dec!(10000),
            oi_pe: dec!(50000),
            oi_change_ce: Decimal::ZERO,
            oi_change_pe: dec!(5000),
        },
        StrikeOi {
            strike: dec!(23900),
            oi_ce: dec!(12000),
            oi_pe: dec!(120000),
            oi_change_ce: Decimal::ZERO,
            oi_change_pe: dec!(10000),
        },
        StrikeOi {
            strike: dec!(24000),
            oi_ce: dec!(15000),
            oi_pe: dec!(80000),
            oi_change_ce: Decimal::ZERO,
            oi_change_pe: dec!(8000),
        },
        StrikeOi {
            strike: dec!(24200),
            oi_ce: dec!(100000),
            oi_pe: dec!(10000),
            oi_change_ce: dec!(-15000),
            oi_change_pe: Decimal::ZERO,
        },
        StrikeOi {
            strike: dec!(24300),
            oi_ce: dec!(150000),
            oi_pe: dec!(8000),
            oi_change_ce: dec!(-20000),
            oi_change_pe: Decimal::ZERO,
        },
        StrikeOi {
            strike: dec!(24400),
            oi_ce: dec!(90000),
            oi_pe: dec!(5000),
            oi_change_ce: dec!(-10000),
            oi_change_pe: Decimal::ZERO,
        },
    ];

    let detector = SmartOiZoneDetector::with_config(SmartOiConfig::default());
    // Spot is probing lower boundary 24200 of the strongest CE call wall while CEs unwind (>5%).
    let report = detector.analyze(dec!(24210), &strikes);

    assert_eq!(report.strongest_support, Some(dec!(23900)));
    assert_eq!(report.strongest_resistance, Some(dec!(24300)));

    let res = &report.resistance_zones[0];
    assert_eq!(res.side, SmartOiSide::Resistance);
    assert_eq!(res.low_strike, dec!(24200));
    assert_eq!(res.anchor_strike, dec!(24300));
    assert_eq!(res.high_strike, dec!(24400));
    assert_eq!(res.cluster_oi, dec!(340000));
    assert_eq!(res.net_oi_change, dec!(-45000));

    let sup = &report.support_zones[0];
    assert_eq!(sup.side, SmartOiSide::Support);
    assert_eq!(sup.low_strike, dec!(23800));
    assert_eq!(sup.anchor_strike, dec!(23900));
    assert_eq!(sup.high_strike, dec!(24000));
    assert_eq!(sup.cluster_oi, dec!(250000));

    assert!(
        report
            .breakouts
            .iter()
            .any(|b| b.direction == UnwindBreakoutDirection::BullishUnwind
                && b.trigger_strike == dec!(24200)),
        "expected bullish call-unwind breakout: {:?}",
        report.breakouts
    );
}

#[test]
fn futures_cycle_classifies_regimes_and_caps_50_sessions() {
    let base = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let scanner = FuturesCycleScanner::new();

    // Empty returns default RangeBound.
    let empty = scanner.scan(&[]);
    assert_eq!(empty.sessions_evaluated, 0);
    assert_eq!(empty.regime, FuturesCycleRegime::RangeBoundOptionSell);

    // Balanced (30 LB, 28 SB trailing 50 -> diff <= 5 -> RangeBoundOptionSell).
    let mut mixed = Vec::new();
    for i in 0..70i64 {
        let up = i % 2 == 0;
        mixed.push(FuturesSessionInput {
            date: base + chrono::Duration::days(i),
            spot_close: dec!(24000),
            fut_close: dec!(24050),
            price_chg_pct: if up { dec!(0.5) } else { dec!(-0.5) },
            oi_contracts: dec!(100000) + Decimal::from(i * 100),
            oi_chg_pct: dec!(1.0),
            basis_pct: dec!(0.20),
            annualized_carry_pct: dec!(6.0),
        });
    }
    let mixed_rep = scanner.scan(&mixed);
    assert_eq!(mixed_rep.sessions_evaluated, 50);
    assert_eq!(mixed_rep.lb_days, 25);
    assert_eq!(mixed_rep.sb_days, 25);
    assert_eq!(mixed_rep.regime, FuturesCycleRegime::RangeBoundOptionSell);

    // Sustained accumulation (10 LB vs 1 SB).
    let mut accum = Vec::new();
    for i in 0..11i64 {
        accum.push(FuturesSessionInput {
            date: base + chrono::Duration::days(i),
            spot_close: dec!(24000),
            fut_close: dec!(24050),
            price_chg_pct: if i == 0 { dec!(-0.3) } else { dec!(0.8) },
            oi_contracts: dec!(100000) + Decimal::from(i * 500),
            oi_chg_pct: dec!(2.0),
            basis_pct: dec!(0.25),
            annualized_carry_pct: dec!(7.0),
        });
    }
    let accum_rep = scanner.scan(&accum);
    assert_eq!(accum_rep.regime, FuturesCycleRegime::SustainedAccumulation);
    assert_eq!(
        FuturesCycleScanner::classify_session(dec!(1.0), dec!(-0.5)),
        BuildupQuadrant::ShortCovering
    );
    assert_eq!(
        FuturesCycleScanner::classify_session(dec!(-1.0), dec!(-0.5)),
        BuildupQuadrant::LongUnwinding
    );
}

proptest! {
    #[test]
    fn proptest_smart_oi_dominance_and_bounds(
        rows in prop::collection::vec((10000i64..30000, 0u64..100000, 0u64..100000), 1..20),
        spot in 15000i64..25000,
    ) {
        let strikes: Vec<StrikeOi> = rows
            .iter()
            .map(|(k, ce, pe)| StrikeOi {
                strike: Decimal::from(*k),
                oi_ce: Decimal::from(*ce),
                oi_pe: Decimal::from(*pe),
                oi_change_ce: Decimal::ZERO,
                oi_change_pe: Decimal::ZERO,
            })
            .collect();
        let report = SmartOiZoneDetector::new().analyze(Decimal::from(spot), &strikes);
        for z in report.resistance_zones.iter().chain(report.support_zones.iter()) {
            prop_assert!(z.dominance_ratio >= Decimal::ZERO && z.dominance_ratio <= Decimal::ONE);
            prop_assert!(z.low_strike <= z.anchor_strike && z.anchor_strike <= z.high_strike);
        }
    }

    #[test]
    fn proptest_futures_cycle_day_counts_sum_to_evaluated(
        changes in prop::collection::vec((-500i64..500, -500i64..500), 1..80)
    ) {
        let base = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let sessions: Vec<FuturesSessionInput> = changes
            .iter()
            .enumerate()
            .map(|(i, (p, o))| FuturesSessionInput {
                date: base + chrono::Duration::days(i as i64),
                spot_close: dec!(100),
                fut_close: dec!(101),
                price_chg_pct: Decimal::new(*p, 2),
                oi_contracts: dec!(1000),
                oi_chg_pct: Decimal::new(*o, 2),
                basis_pct: dec!(1),
                annualized_carry_pct: dec!(5),
            })
            .collect();
        let rep = FuturesCycleScanner::new().scan(&sessions);
        prop_assert!(rep.sessions_evaluated <= 50);
        prop_assert!(
            rep.lb_days + rep.sb_days + rep.sc_days + rep.lu_days <= rep.sessions_evaluated
        );
        prop_assert_eq!(rep.quadrants.len(), rep.sessions_evaluated);
    }
}
