//! Causality, invalidation pruning, and near-miss negative tests (Plan 0002).

use chrono::DateTime;
use proptest::prelude::*;
use rust_decimal::Decimal;
use tantra_core::chart_pattern::{PatternKind, PatternStage};
use tantra_core::signal::Timeframe;
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity};
use tantra_market_compute::indicators::signals::{PatternAnalyzer, PatternParams};

fn mk_bar(idx: usize, o: f64, h: f64, l: f64, c: f64) -> Bar {
    let inst = InstrumentId::try_new(Exchange::Nse, "CAUSAL").unwrap();
    let d = |v: f64| Price::try_new(Decimal::from_str_exact(&format!("{v:.2}")).unwrap()).unwrap();
    Bar {
        instrument: inst,
        interval: Timeframe::M15,
        open: d(o),
        high: d(h),
        low: d(l),
        close: d(c),
        volume: Quantity::from_u64(500),
        timestamp: DateTime::from_timestamp(1_700_000_000 + (idx as i64) * 900, 0).unwrap(),
    }
}

#[test]
fn invalidated_forming_setup_is_pruned_and_not_emitted_as_active() {
    // Bullish Ascending Triangle arms at idx 7 (support = 105, resistance = 110),
    // then bar 8 dumps through invalidation support <= 105 -> must be pruned!
    let p = PatternParams {
        pivot_span: 1,
        atr_period: 4,
        min_swing_atr: Decimal::new(5, 1),
        tolerance_pct: Decimal::new(3, 2),
        ..Default::default()
    };

    let ohlc = [
        (100.0, 101.0, 99.0, 100.0),
        (105.0, 110.0, 104.0, 109.0), // H1=110
        (108.0, 108.0, 102.0, 103.0),
        (103.0, 104.0, 100.0, 101.0), // L1=100
        (104.0, 108.0, 104.0, 107.0),
        (108.0, 110.0, 107.0, 108.0), // H2=110
        (107.0, 108.0, 105.0, 106.0), // L2=105
        (106.0, 109.0, 106.0, 108.5), // armed at idx 7
        (107.0, 107.5, 103.0, 104.0), // hits low 103 <= 105 invalidation!
    ];
    let bars: Vec<Bar> = ohlc
        .iter()
        .enumerate()
        .map(|(i, &(o, h, l, c))| mk_bar(i, o, h, l, c))
        .collect();

    let pats = PatternAnalyzer::analyze(&bars, Timeframe::M15, &p);
    assert!(
        !pats
            .iter()
            .any(|pat| pat.kind == PatternKind::TriangleAscending),
        "invalidated ascending triangle must be pruned, got {pats:?}"
    );
}

#[test]
fn double_top_near_miss_outside_tolerance_is_rejected() {
    // Peak 1 = 110, Peak 2 = 120 (>9% gap, well above 2% tolerance) -> must not emit DoubleTop.
    let p = PatternParams {
        pivot_span: 1,
        atr_period: 4,
        min_swing_atr: Decimal::new(5, 1),
        tolerance_pct: Decimal::new(2, 2),
        ..Default::default()
    };

    let ohlc = [
        (100.0, 102.0, 99.0, 100.0),
        (108.0, 110.0, 107.0, 109.0),
        (105.0, 106.0, 100.0, 101.0),
        (115.0, 120.0, 114.0, 118.0),
        (112.0, 114.0, 109.0, 110.0),
        (108.0, 109.0, 95.0, 96.0),
    ];
    let bars: Vec<Bar> = ohlc
        .iter()
        .enumerate()
        .map(|(i, &(o, h, l, c))| mk_bar(i, o, h, l, c))
        .collect();

    let pats = PatternAnalyzer::analyze(&bars, Timeframe::M15, &p);
    assert!(
        !pats.iter().any(|pat| pat.kind == PatternKind::DoubleTop),
        "near-miss double top outside tolerance should not fire: {pats:?}"
    );
}

proptest! {
    #[test]
    fn proptest_truncation_no_repaint_causality(
        steps in prop::collection::vec((-5i64..6, 1i64..5), 18..50),
        cut_offset in 8usize..16,
    ) {
        let mut price = 200i64;
        let mut bars = Vec::with_capacity(steps.len());
        for (i, (delta, range)) in steps.iter().enumerate() {
            let open = price.max(20);
            let close = (open + delta).max(20);
            let high = open.max(close) + range;
            let low = (open.min(close) - range).max(10);
            price = close;
            bars.push(mk_bar(i, open as f64, high as f64, low as f64, close as f64));
        }

        let cut = cut_offset.min(bars.len() - 1);
        let cutoff_ts = bars[cut].timestamp;
        let params = PatternParams {
            pivot_span: 2,
            atr_period: 5,
            min_swing_atr: Decimal::new(5, 1),
            ..PatternParams::default()
        };

        let prefix_confirmed: Vec<_> = PatternAnalyzer::analyze(&bars[..=cut], Timeframe::M15, &params)
            .into_iter()
            .filter(|p| p.stage == PatternStage::BreakoutConfirmed)
            .collect();
        let full_confirmed_up_to_cut: Vec<_> = PatternAnalyzer::analyze(&bars, Timeframe::M15, &params)
            .into_iter()
            .filter(|p| p.stage == PatternStage::BreakoutConfirmed
                && p.confirmed_at.is_some_and(|t| t <= cutoff_ts))
            .collect();

        prop_assert_eq!(prefix_confirmed, full_confirmed_up_to_cut);
    }
}
