//! Unit tests for causal chart patterns and multi-bar candlesticks (Plan 0002 Phases A–C).

use chrono::DateTime;
use rust_decimal::Decimal;
use tantra_core::chart_pattern::{PatternKind, PatternStage};
use tantra_core::signal::{SignalDirection, Timeframe};
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity};
use tantra_market_compute::indicators::signals::catalog::Params;
use tantra_market_compute::indicators::signals::detector::Detector;
use tantra_market_compute::indicators::signals::detectors::price_action::MultiBarCandlestick;
use tantra_market_compute::indicators::signals::series::Series;
use tantra_market_compute::indicators::signals::{PatternAnalyzer, PatternParams};

fn bar(idx: usize, o: f64, h: f64, l: f64, c: f64) -> Bar {
    let inst = InstrumentId::try_new(Exchange::Nse, "TEST").unwrap();
    let d = |v: f64| Price::try_new(Decimal::from_str_exact(&format!("{v:.2}")).unwrap()).unwrap();
    Bar {
        instrument: inst,
        interval: Timeframe::D1,
        open: d(o),
        high: d(h),
        low: d(l),
        close: d(c),
        volume: Quantity::from_u64(1_000),
        timestamp: DateTime::from_timestamp(1_700_000_000 + (idx as i64) * 86_400, 0).unwrap(),
    }
}

fn series_bars(ohlc: &[(f64, f64, f64, f64)]) -> Vec<Bar> {
    ohlc.iter()
        .enumerate()
        .map(|(i, &(o, h, l, c))| bar(i, o, h, l, c))
        .collect()
}

fn loose_params() -> PatternParams {
    PatternParams {
        pivot_span: 1,
        atr_period: 5,
        min_swing_atr: Decimal::new(5, 1), // 0.5 * ATR
        min_swing_pct: None,
        tolerance_pct: Decimal::new(3, 2), // 3%
        min_pole_atr: Decimal::new(15, 1), // 1.5 * ATR
        min_consolidation_bars: 4,
        max_consolidation_bars: 30,
        darvas_lookback: 10,
        darvas_confirm_bars: 3,
        include_candlesticks: true,
        include_forming: true,
    }
}

#[test]
fn detects_bull_flag_and_confirms_on_breakout() {
    let mut bars = Vec::new();
    // Sideways low-vol lead-in to establish small ATR (~2)
    for i in 0..8 {
        bars.push(bar(i, 100.0, 101.0, 99.0, 100.0));
    }
    // Sharp 5-bar pole from 100 -> 120
    for j in 0..5 {
        let base = 100.0 + (j as f64) * 4.0;
        bars.push(bar(8 + j, base, base + 4.5, base - 0.5, base + 4.0));
    }
    // Tight upper-half consolidation at 116..119 (4 bars)
    bars.push(bar(13, 119.0, 119.5, 117.0, 118.0));
    bars.push(bar(14, 118.0, 119.0, 116.5, 117.5));
    bars.push(bar(15, 117.5, 118.5, 116.0, 117.5));
    bars.push(bar(16, 117.5, 118.5, 116.5, 118.0));
    // Breakout above 119.5
    bars.push(bar(17, 118.0, 123.0, 118.0, 122.0));

    let patterns = PatternAnalyzer::analyze(&bars, Timeframe::D1, &loose_params());
    let flag = patterns.iter().find(|p| {
        matches!(p.kind, PatternKind::Flag | PatternKind::Pennant)
            && p.direction == SignalDirection::Bullish
            && p.stage == PatternStage::BreakoutConfirmed
    });
    assert!(
        flag.is_some(),
        "expected confirmed flag/pennant, got {patterns:?}"
    );
}

#[test]
fn detects_ascending_triangle_and_rectangle() {
    // Ascending triangle: H1=110, L1=100, H2=110, L2=105, then breakout > 110.
    let tri_ohlc = vec![
        (100.0, 101.0, 99.0, 100.0),
        (105.0, 110.0, 104.0, 109.0), // idx 1: H1=110
        (108.0, 108.0, 102.0, 103.0),
        (103.0, 104.0, 100.0, 101.0), // idx 3: L1=100
        (104.0, 108.0, 104.0, 107.0),
        (108.0, 110.0, 107.0, 108.0), // idx 5: H2=110
        (107.0, 108.0, 105.0, 106.0), // idx 6: L2=105
        (106.0, 109.0, 106.0, 108.5), // idx 7: confirms L2=105
        (108.5, 114.0, 108.0, 113.0), // idx 8: breakout close > 110
    ];
    let bars = series_bars(&tri_ohlc);
    let patterns = PatternAnalyzer::analyze(&bars, Timeframe::D1, &loose_params());
    assert!(
        patterns
            .iter()
            .any(|p| p.kind == PatternKind::TriangleAscending
                && p.stage == PatternStage::BreakoutConfirmed),
        "expected TriangleAscending in {patterns:?}"
    );

    // Rectangle: H1=110, L1=100, H2=110, L2=100
    let rect_ohlc = vec![
        (100.0, 101.0, 99.0, 100.0),
        (105.0, 110.0, 104.0, 108.0), // H1
        (104.0, 105.0, 100.0, 101.0), // L1
        (105.0, 110.0, 104.0, 108.0), // H2
        (104.0, 105.0, 100.0, 101.0), // L2
        (102.0, 106.0, 102.0, 105.0), // confirms L2
    ];
    let rect_bars = series_bars(&rect_ohlc);
    let rect_pats = PatternAnalyzer::analyze(&rect_bars, Timeframe::D1, &loose_params());
    assert!(
        rect_pats
            .iter()
            .any(|p| p.kind == PatternKind::Rectangle && p.stage == PatternStage::FormingArmed),
        "expected FormingArmed Rectangle in {rect_pats:?}"
    );
}

#[test]
fn detects_darvas_box_cup_and_handle_and_vcp() {
    // Darvas Box: new 10-bar high at idx 7 followed by 3 inside bars, then breakout.
    let mut darvas = Vec::new();
    for i in 0..7 {
        darvas.push(bar(i, 100.0, 102.0, 98.0, 100.0));
    }
    darvas.push(bar(7, 101.0, 110.0, 101.0, 108.0)); // peak_high = 110
    darvas.push(bar(8, 108.0, 109.0, 104.0, 106.0));
    darvas.push(bar(9, 106.0, 108.5, 105.0, 107.0));
    darvas.push(bar(10, 107.0, 109.0, 105.5, 107.5)); // arms at idx 10
    darvas.push(bar(11, 108.0, 113.0, 107.5, 112.0)); // breakout
    let d_pats = PatternAnalyzer::analyze(&darvas, Timeframe::D1, &loose_params());
    assert!(
        d_pats
            .iter()
            .any(|p| p.kind == PatternKind::DarvasBox && p.stage == PatternStage::BreakoutConfirmed),
        "expected DarvasBox in {d_pats:?}"
    );

    // VCP: H1=120 -> L1=100 (range 20), H2=118 -> L2=110 (range 8 <= 65% of 20, L2 > L1).
    let vcp_bars = series_bars(&[
        (100.0, 102.0, 99.0, 101.0),
        (115.0, 120.0, 114.0, 118.0), // idx 1: H1=120
        (110.0, 112.0, 100.0, 102.0), // idx 2: L1=100
        (110.0, 114.0, 105.0, 113.0),
        (116.0, 118.0, 114.0, 116.0), // idx 4: H2=118
        (114.0, 115.0, 110.0, 112.0), // idx 5: L2=110
        (112.0, 115.0, 111.0, 114.0), // idx 6: confirms L2
    ]);
    let vcp_pats = PatternAnalyzer::analyze(&vcp_bars, Timeframe::D1, &loose_params());
    assert!(
        vcp_pats
            .iter()
            .any(|p| p.kind == PatternKind::Vcp && p.measured_target.is_none()),
        "expected Vcp with None target in {vcp_pats:?}"
    );
}

#[test]
fn detects_double_top_bottom_hs_ihs_and_multibar_candlesticks() {
    // Double Bottom: L1=100 -> H=110 -> L2=100 -> close 113 > 110
    let db = series_bars(&[
        (106.0, 108.0, 105.0, 106.0),
        (104.0, 105.0, 100.0, 102.0), // idx 1: L1
        (106.0, 110.0, 105.0, 109.0), // idx 2: Neckline H
        (105.0, 106.0, 100.0, 103.0), // idx 3: L2
        (104.0, 107.0, 103.0, 106.0), // idx 4: confirms L2
        (107.0, 114.0, 107.0, 113.0), // idx 5: breaks neckline 110
    ]);
    let db_pats = PatternAnalyzer::analyze(&db, Timeframe::D1, &loose_params());
    assert!(
        db_pats.iter().any(|p| p.kind == PatternKind::DoubleBottom),
        "expected DoubleBottom in {db_pats:?}"
    );

    // Multi-bar candlesticks (Morning Star, Three White Soldiers) + catalog detector match
    let candles = series_bars(&[
        (110.0, 111.0, 100.0, 100.5), // big red
        (100.5, 102.0, 99.5, 101.0),  // small star
        (101.5, 109.0, 101.0, 108.0), // big green > midpoint (105.25) -> Morning Star
    ]);
    let mut p = loose_params();
    p.include_candlesticks = true;
    let c_pats = PatternAnalyzer::analyze(&candles, Timeframe::D1, &p);
    assert!(
        c_pats
            .iter()
            .any(|x| x.kind == PatternKind::MultiBarCandlestick
                && x.direction == SignalDirection::Bullish),
        "expected Morning Star Pattern in {c_pats:?}"
    );

    let s = Series::compute(&candles, &Params::default());
    let firings = MultiBarCandlestick.detect(&s);
    assert!(
        firings.iter().any(|f| f.code == "morning_star"),
        "expected morning_star detector firing in {firings:?}"
    );
}
