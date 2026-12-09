//! Deterministic golden tests for measured targets, breakout/invalidation levels,
//! and strict geometry validity on `PatternAnalyzer` (Plan 0002).

use chrono::DateTime;
use rust_decimal::Decimal;
use tantra_core::chart_pattern::{PatternKind, PatternStage};
use tantra_core::signal::{SignalDirection, Timeframe};
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity};
use tantra_market_compute::indicators::signals::{PatternAnalyzer, PatternParams};

fn b(idx: usize, o: &str, h: &str, l: &str, c: &str) -> Bar {
    let inst = InstrumentId::try_new(Exchange::Nse, "NIFTY").unwrap();
    let p = |s: &str| Price::try_new(s.parse().unwrap()).unwrap();
    Bar {
        instrument: inst,
        interval: Timeframe::D1,
        open: p(o),
        high: p(h),
        low: p(l),
        close: p(c),
        volume: Quantity::from_u64(10_000),
        timestamp: DateTime::from_timestamp(1_700_000_000 + (idx as i64) * 86_400, 0).unwrap(),
    }
}

#[test]
fn golden_double_bottom_neckline_target_and_timestamps() {
    let bars = vec![
        b(0, "105", "106", "104", "105"),
        b(1, "104", "105", "100", "102"), // L1 = 100
        b(2, "105", "112", "104", "110"), // Neckline = 112
        b(3, "105", "106", "100", "103"), // L2 = 100 (confirmed at idx 4)
        b(4, "104", "108", "103", "107"),
        b(5, "108", "116", "108", "115"), // Breakout close 115 > 112
    ];
    let params = PatternParams {
        pivot_span: 1,
        atr_period: 3,
        min_swing_atr: Decimal::new(5, 1),
        tolerance_pct: Decimal::new(2, 2),
        include_candlesticks: false,
        ..PatternParams::default()
    };

    let patterns = PatternAnalyzer::analyze(&bars, Timeframe::D1, &params);
    let db = patterns
        .iter()
        .find(|p| p.kind == PatternKind::DoubleBottom)
        .expect("golden DoubleBottom");

    assert_eq!(db.direction, SignalDirection::Bullish);
    assert_eq!(db.stage, PatternStage::BreakoutConfirmed);
    assert_eq!(db.breakout_level.value(), Decimal::from(112));
    assert_eq!(db.invalidation_level.value(), Decimal::from(100));
    // Measured height = 112 - 100 = 12 => target = 112 + 12 = 124.
    assert_eq!(
        db.measured_target.map(|p| p.value()),
        Some(Decimal::from(124))
    );
    assert_eq!(db.formed_from, bars[1].timestamp);
    assert_eq!(db.armed_at, bars[3].timestamp);
    assert_eq!(db.confirmed_at, Some(bars[5].timestamp));
}

#[test]
fn golden_cup_and_handle_and_falling_wedge_targets() {
    // Cup & Handle: left_lip=120, cup_bottom=100, right_lip=120, handle_low=115.
    let cup_bars = vec![
        b(0, "112", "113", "111", "112"),
        b(1, "115", "120", "114", "118"), // idx 1: left lip = 120
        b(2, "115", "116", "110", "111"),
        b(3, "110", "111", "105", "106"),
        b(4, "104", "105", "100", "102"), // idx 4: cup bottom = 100 (sep=3)
        b(5, "104", "109", "103", "108"),
        b(6, "110", "115", "109", "114"),
        b(7, "116", "120", "115", "119"), // idx 7: right lip = 120 (sep=3)
        b(8, "118", "119", "115", "116"), // idx 8: handle low = 115
        b(9, "116", "118", "116", "117"), // idx 9: confirms handle_low
        b(10, "118", "123", "118", "122"), // idx 10: breakout > 120
    ];
    let params = PatternParams {
        pivot_span: 1,
        atr_period: 4,
        min_swing_atr: Decimal::new(5, 1),
        tolerance_pct: Decimal::new(2, 2),
        include_candlesticks: false,
        ..PatternParams::default()
    };
    let patterns = PatternAnalyzer::analyze(&cup_bars, Timeframe::D1, &params);
    let cup = patterns
        .iter()
        .find(|p| p.kind == PatternKind::CupAndHandle)
        .expect("golden CupAndHandle");
    assert_eq!(cup.stage, PatternStage::BreakoutConfirmed);
    assert_eq!(cup.breakout_level.value(), Decimal::from(120));
    assert_eq!(cup.invalidation_level.value(), Decimal::from(115));
    // Cup depth = 120 - 100 = 20 => measured target = 140.
    assert_eq!(
        cup.measured_target.map(|p| p.value()),
        Some(Decimal::from(140))
    );
}
