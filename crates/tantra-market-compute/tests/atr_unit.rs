//! Unit tests for `crate::atr`.

#[path = "indicators_common.rs"]
mod common;
use common::hlc;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Atr, Indicator};

#[test]
#[should_panic(expected = "ATR period must be positive")]
fn zero_period_panics() {
    let _ = Atr::new(0);
}

#[test]
fn seeds_with_mean_true_range_then_uses_wilder_smoothing() {
    let mut a = Atr::new(2);
    assert_eq!(a.period(), 2);
    // First bar: high - low = 2.
    assert_eq!(a.update(&hlc(10.0, 8.0, 9.0)), None);
    // TR = max(3, |12 - 9|, |9 - 9|) = 3; seed = (2 + 3) / 2.
    assert_eq!(a.update(&hlc(12.0, 9.0, 11.0)), Some(dec!(2.5)));
    // TR = max(1, |11 - 11|, |10 - 11|) = 1; (2.5 * 1 + 1) / 2.
    assert_eq!(a.update(&hlc(11.0, 10.0, 10.5)), Some(dec!(1.75)));
}

#[test]
fn reset_clears_the_previous_close() {
    let mut a = Atr::new(1);
    a.update(&hlc(10.0, 9.0, 9.5));
    a.reset();
    assert_eq!(a.value(), None);
    // Without a previous close the gap to 9.5 is ignored: TR = 1.
    assert_eq!(a.update(&hlc(20.0, 19.0, 19.5)), Some(Decimal::ONE));
}

#[test]
fn update_hlc_matches_update_with_a_bar() {
    let bars = [
        (10.0, 8.0, 9.0),
        (12.0, 9.0, 11.0),
        (11.0, 10.0, 10.5),
        (13.0, 10.0, 12.0),
    ];
    let mut by_bar = Atr::new(2);
    let mut by_hlc = Atr::new(2);
    for (h, l, c) in bars {
        let (dh, dl, dc) = (
            Decimal::try_from(h).unwrap(),
            Decimal::try_from(l).unwrap(),
            Decimal::try_from(c).unwrap(),
        );
        assert_eq!(by_hlc.update_hlc(dh, dl, dc), by_bar.update(&hlc(h, l, c)));
    }
    assert_eq!(by_hlc.value(), by_bar.value());
}

#[test]
fn f64_shim_matches_and_rejects_non_finite_without_mutation() {
    let mut a = Atr::new(1);
    assert_eq!(a.update_hlc_f64(f64::NAN, 1.0, 1.0), None);
    assert_eq!(a.value(), None);
    assert_eq!(a.update_hlc_f64(10.0, 9.0, 9.5), Some(1.0));
}
