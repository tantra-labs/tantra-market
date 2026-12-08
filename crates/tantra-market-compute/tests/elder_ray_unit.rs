//! Unit tests for `crate::elder_ray`.

#[path = "indicators_common.rs"]
mod common;
use common::{assert_dec_close, hlc};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{ElderRay, Indicator};

#[test]
#[should_panic(expected = "Elder Ray period must be positive")]
fn zero_period_panics() {
    let _ = ElderRay::new(0);
}

#[test]
fn first_value_uses_the_first_close_as_the_ema() {
    let mut e = ElderRay::new(2);
    assert_eq!(e.period(), 2);
    // First-value seed: EMA = first close = 11.
    let v = e.update(&hlc(12.0, 10.0, 11.0)).unwrap();
    assert_dec_close(v.bull_power, dec!(1));
    assert_dec_close(v.bear_power, dec!(-1));
    // alpha = 2/3; EMA = 2/3*12 + 1/3*11 = 35/3.
    let v = e.update(&hlc(13.0, 11.0, 12.0)).unwrap();
    assert_dec_close(v.bull_power, dec!(13) - dec!(35) / dec!(3));
    assert_dec_close(v.bear_power, dec!(11) - dec!(35) / dec!(3));
}

#[test]
fn rising_trend_shows_positive_bull_power() {
    let mut e = ElderRay::new(3);
    let mut last = None;
    for i in 1..=10 {
        let d = Decimal::from(i);
        last = e.update_hlc(d + Decimal::ONE, d, d + dec!(0.5));
    }
    assert!(last.unwrap().bull_power > Decimal::ZERO);
}

#[test]
fn reset_restarts_the_ema_from_the_next_close() {
    let mut e = ElderRay::new(2);
    e.update(&hlc(12.0, 10.0, 11.0));
    e.update(&hlc(13.0, 11.0, 12.0));
    e.reset();
    assert_eq!(e.value(), None);
    let v = e.update(&hlc(12.0, 10.0, 11.0)).unwrap();
    assert_dec_close(v.bull_power, dec!(1));
    assert_dec_close(v.bear_power, dec!(-1));
}
