//! Unit tests for `crate::keltner_channels`.

#[path = "indicators_common.rs"]
mod common;
use common::{assert_dec_close, hlc};
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Indicator, KeltnerChannels};

#[test]
#[should_panic(expected = "Keltner period must be positive")]
fn zero_period_panics() {
    let _ = KeltnerChannels::new(0, dec!(2));
}

#[test]
#[should_panic(expected = "Keltner mult must be non-negative")]
fn negative_mult_panics() {
    let _ = KeltnerChannels::new(20, dec!(-1));
}

#[test]
fn constant_bars_give_symmetric_bands_around_the_ema() {
    // period 2 -> EMA alpha 2/3, seed = 9; ATR(2) of two 2-unit ranges = 2.
    let mut k = KeltnerChannels::new(2, dec!(2));
    assert_eq!(k.mult(), dec!(2));
    assert_eq!(k.update(&hlc(10.0, 8.0, 9.0)), None);
    let v = k.update(&hlc(10.0, 8.0, 9.0)).unwrap();
    assert_dec_close(v.middle, dec!(9));
    assert_dec_close(v.upper, dec!(13)); // 9 + 2 * 2
    assert_dec_close(v.lower, dec!(5)); // 9 - 2 * 2
}

#[test]
fn update_hlc_matches_update_with_a_bar() {
    let mut by_bar = KeltnerChannels::new(2, dec!(2));
    let mut by_hlc = KeltnerChannels::new(2, dec!(2));
    for (h, l, c) in [
        (dec!(10), dec!(8), dec!(9)),
        (dec!(11), dec!(9), dec!(10)),
        (dec!(12), dec!(10), dec!(11)),
    ] {
        assert_eq!(
            by_hlc.update_hlc(h, l, c),
            by_bar.update(&common::hlc_dec(h, l, c))
        );
    }
}

#[test]
fn reset_clears_both_the_ema_and_the_atr() {
    let mut k = KeltnerChannels::new(2, dec!(2));
    k.update(&hlc(10.0, 8.0, 9.0));
    k.update(&hlc(10.0, 8.0, 9.0));
    k.reset();
    assert_eq!(k.value(), None);
    assert_eq!(k.update(&hlc(10.0, 8.0, 9.0)), None);
}

#[test]
fn with_periods_rejects_bad_params() {
    assert!(KeltnerChannels::with_periods(0, 5, dec!(2)).is_err());
    assert!(KeltnerChannels::with_periods(5, 0, dec!(2)).is_err());
    assert!(KeltnerChannels::with_periods(5, 5, dec!(-1)).is_err());
    assert!(KeltnerChannels::with_periods(5, 3, dec!(0)).is_ok());
}

#[test]
fn with_periods_equal_periods_matches_new() {
    let mut a = KeltnerChannels::new(3, dec!(2));
    let mut b = KeltnerChannels::with_periods(3, 3, dec!(2)).unwrap();
    for i in 0..8 {
        let x = 10.0 + f64::from(i);
        let bar = hlc(x + 2.0, x - 1.0, x);
        assert_eq!(a.update(&bar), b.update(&bar));
    }
}

#[test]
fn with_periods_uses_independent_atr_period() {
    // ATR(1) warms up on bar 1 while the EMA yields from bar 1: first value on bar 1.
    let mut k = KeltnerChannels::with_periods(5, 1, dec!(2)).unwrap();
    assert!(k.update(&hlc(10.0, 8.0, 9.0)).is_some());
}
