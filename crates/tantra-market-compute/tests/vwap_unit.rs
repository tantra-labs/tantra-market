//! Unit tests for `crate::vwap`.

#[path = "indicators_common.rs"]
mod common;
use common::hlcv;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Indicator, Vwap};

#[test]
fn computes_exact_volume_weighted_average_price() {
    let mut vwap = Vwap::new();
    // Bar 1: TP = (12 + 8 + 10)/3 = 10, vol = 100 -> VWAP = 10
    assert_eq!(vwap.update(&hlcv(12.0, 8.0, 10.0, 100.0)), Some(dec!(10)));
    // Bar 2: TP = (22 + 18 + 20)/3 = 20, vol = 300 -> VWAP = (1000 + 6000)/400 = 17.5
    assert_eq!(
        vwap.update(&hlcv(22.0, 18.0, 20.0, 300.0)),
        Some(dec!(17.5))
    );
    assert_eq!(vwap.value(), Some(dec!(17.5)));
}

#[test]
fn zero_volume_falls_back_to_typical_price() {
    let mut vwap = Vwap::new();
    assert_eq!(vwap.update(&hlcv(12.0, 8.0, 10.0, 0.0)), Some(dec!(10)));
}

#[test]
fn reset_clears_cumulative_sums() {
    let mut vwap = Vwap::new();
    vwap.update(&hlcv(12.0, 8.0, 10.0, 100.0));
    vwap.reset();
    assert_eq!(vwap.value(), None);
    assert_eq!(vwap.update(&hlcv(22.0, 18.0, 20.0, 50.0)), Some(dec!(20)));
}

#[test]
fn resets_on_ist_day_change_and_has_bands() {
    let mut v = Vwap::new();
    // 2024-01-01 18:00 UTC is 23:30 IST; +1h crosses IST midnight.
    let t = 1_704_132_000;
    let a = v.update_hlcv_ts(dec!(12), dec!(8), dec!(10), dec!(100), t);
    assert_eq!((a.vwap, a.upper, a.lower), (dec!(10), dec!(10), dec!(10)));
    let b = v.update_hlcv_ts(dec!(22), dec!(18), dec!(20), dec!(100), t + 600);
    assert_eq!(b.vwap, dec!(15));
    assert_eq!(b.upper, dec!(20));
    assert_eq!(b.lower, dec!(10));
    let c = v.update_hlcv_ts(dec!(32), dec!(28), dec!(30), dec!(5), t + 3600);
    assert_eq!(c.vwap, dec!(30));
}

#[test]
fn negative_band_mult_is_an_error() {
    assert!(Vwap::with_band_mult(Decimal::NEGATIVE_ONE).is_err());
    assert!(Vwap::with_band_mult(Decimal::ZERO).is_ok());
}
