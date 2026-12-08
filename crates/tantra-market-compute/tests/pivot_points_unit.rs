//! Unit tests for `crate::pivot_points`.

#[path = "indicators_common.rs"]
mod common;
use common::assert_dec_close;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Indicator, PivotPoints, PivotStyle};

#[test]
fn classic_levels_match_floor_trader_formulas() {
    let mut p = PivotPoints::new(PivotStyle::Classic);
    let v = p.update_hlc(dec!(120), dec!(90), dec!(100)).unwrap();
    let expected_pivot = (dec!(120) + dec!(90) + dec!(100)) / dec!(3);
    assert_dec_close(v.pivot, expected_pivot);
    assert_dec_close(v.r1, dec!(2) * v.pivot - dec!(90));
    assert_dec_close(v.s1, dec!(2) * v.pivot - dec!(120));
    assert_dec_close(v.r2, v.pivot + dec!(30));
    assert_dec_close(v.s2, v.pivot - dec!(30));
    assert_dec_close(v.r3.unwrap(), dec!(120) + dec!(2) * (v.pivot - dec!(90)));
    assert_dec_close(v.s3.unwrap(), dec!(90) - dec!(2) * (dec!(120) - v.pivot));
}

#[test]
fn fibonacci_levels_are_retracements_of_the_range() {
    let mut p = PivotPoints::new(PivotStyle::Fibonacci);
    let v = p.update_hlc(dec!(120), dec!(90), dec!(100)).unwrap();
    assert_dec_close(v.r1, v.pivot + dec!(0.382) * dec!(30));
    assert_dec_close(v.s1, v.pivot - dec!(0.382) * dec!(30));
    assert_dec_close(v.r2, v.pivot + dec!(0.618) * dec!(30));
    assert_dec_close(v.s2, v.pivot - dec!(0.618) * dec!(30));
    assert_dec_close(v.r3.unwrap(), v.pivot + dec!(30));
    assert_dec_close(v.s3.unwrap(), v.pivot - dec!(30));
}

#[test]
fn woodie_levels_weight_the_close_doubly() {
    let mut p = PivotPoints::new(PivotStyle::Woodie);
    let v = p.update_hlc(dec!(120), dec!(90), dec!(100)).unwrap();
    assert_dec_close(v.pivot, (dec!(120) + dec!(90) + dec!(200)) / dec!(4));
    assert_dec_close(v.r1, dec!(2) * v.pivot - dec!(90));
    assert_dec_close(v.s1, dec!(2) * v.pivot - dec!(120));
    // Wheel semantics (root gap 0016): Woodie carries R3/S3 like Classic.
    assert_dec_close(v.r3.unwrap(), dec!(120) + dec!(2) * (v.pivot - dec!(90)));
    assert_dec_close(v.s3.unwrap(), dec!(90) - dec!(2) * (dec!(120) - v.pivot));
}

#[test]
fn camarilla_levels_hang_off_the_close() {
    let mut p = PivotPoints::new(PivotStyle::Camarilla);
    let v = p.update_hlc(dec!(120), dec!(90), dec!(100)).unwrap();
    let k = dec!(1.1) * dec!(30);
    assert_dec_close(v.pivot, dec!(310) / dec!(3));
    assert_dec_close(v.r1, dec!(100) + k / dec!(12));
    assert_dec_close(v.s3.unwrap(), dec!(100) - k / dec!(4));
}

#[test]
fn session_levels_start_on_second_session_and_stay_fixed() {
    let mut p = PivotPoints::new(PivotStyle::Classic);
    // IST midnight is 18:30 UTC; 1704067200 = 2024-01-01 00:00 UTC (IST day 19723, 05:30).
    assert_eq!(
        p.update_hlc_ts(dec!(10), dec!(8), dec!(9), 1_704_067_200),
        None
    );
    assert_eq!(
        p.update_hlc_ts(dec!(12), dec!(7), dec!(11), 1_704_070_800),
        None
    );
    let next = 1_704_067_200 + 86_400;
    let a = p.update_hlc_ts(dec!(20), dec!(15), dec!(18), next).unwrap();
    assert_dec_close(a.pivot, (dec!(12) + dec!(7) + dec!(11)) / dec!(3));
    let b = p
        .update_hlc_ts(dec!(30), dec!(1), dec!(5), next + 60)
        .unwrap();
    assert_eq!(a, b);
}

#[test]
fn every_bar_yields_levels_from_the_first() {
    let mut p = PivotPoints::new(PivotStyle::Classic);
    assert!(p.update_hlc(dec!(10), dec!(8), dec!(9)).is_some());
}

#[test]
fn reset_clears_the_last_value() {
    let mut p = PivotPoints::new(PivotStyle::Classic);
    p.update_hlc(dec!(10), dec!(8), dec!(9));
    p.reset();
    assert_eq!(p.value(), None);
    assert!(p.update_hlc(dec!(10), dec!(8), dec!(9)).is_some());
}
