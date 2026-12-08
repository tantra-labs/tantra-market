//! Unit tests for `crate::mfi`.

#[path = "indicators_common.rs"]
mod common;
use common::{assert_dec_close, hlcv};
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Indicator, Mfi};

#[test]
#[should_panic(expected = "MFI period must be positive")]
fn zero_period_panics() {
    let _ = Mfi::new(0);
}

// Semantics changed from the former Chaikin-style close-location flow to the standard
// typical-price MFI (root gap 0016 batch 5); these three tests were rewritten accordingly.
#[test]
fn needs_period_plus_one_bars_and_all_positive_flow_is_one_hundred() {
    let mut m = Mfi::new(2);
    assert_eq!(m.update(&hlcv(10.0, 8.0, 9.0, 10.0)), None);
    assert_eq!(m.update(&hlcv(11.0, 9.0, 10.0, 10.0)), None);
    assert_dec_close(m.update(&hlcv(12.0, 10.0, 11.0, 10.0)).unwrap(), dec!(100));
}

#[test]
fn all_negative_flow_is_zero_and_mixed_flow_is_between() {
    let mut m = Mfi::new(2);
    m.update(&hlcv(12.0, 10.0, 11.0, 10.0));
    m.update(&hlcv(11.0, 9.0, 10.0, 10.0));
    assert_dec_close(m.update(&hlcv(10.0, 8.0, 9.0, 10.0)).unwrap(), dec!(0));
    // tp 9 -> 10: positive flow 100, negative flow 90 from the prior down bar -> 100 * 100 / 190.
    let v = m.update(&hlcv(11.0, 9.0, 10.0, 10.0)).unwrap();
    assert_dec_close(v, dec!(10000) / dec!(190));
}

#[test]
fn zero_flow_is_neutral() {
    let mut m = Mfi::new(2);
    let mut last = None;
    for _ in 0..10 {
        last = m.update(&hlcv(10.0, 8.0, 9.0, 5.0));
    }
    assert_dec_close(last.unwrap(), dec!(50));
}

#[test]
fn multiplier_is_zero_for_a_zero_range_bar() {
    assert_eq!(Mfi::multiplier(dec!(10), dec!(10), dec!(10)), dec!(0));
}

#[test]
fn reset_requires_a_fresh_window() {
    let mut m = Mfi::new(2);
    m.update(&hlcv(10.0, 8.0, 9.0, 5.0));
    m.update(&hlcv(11.0, 9.0, 11.0, 5.0));
    m.update(&hlcv(12.0, 10.0, 12.0, 5.0));
    m.reset();
    assert_eq!(m.value(), None);
    assert_eq!(m.update(&hlcv(10.0, 8.0, 9.0, 5.0)), None);
}
