//! Unit tests for `crate::fisher_transform`.

#[path = "indicators_common.rs"]
mod common;
use common::assert_dec_close;
use rust_decimal::Decimal;
use rust_decimal::MathematicalOps;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{FisherTransform, Indicator};

#[test]
#[should_panic(expected = "Fisher period must be positive")]
fn zero_period_panics() {
    let _ = FisherTransform::new(0);
}

#[test]
fn first_value_appears_after_period_inputs() {
    let mut f = FisherTransform::new(3);
    assert_eq!(f.period(), 3);
    assert_eq!(f.update(dec!(1)), None);
    assert_eq!(f.update(dec!(2)), None);
    let v = f.update(dec!(3)).unwrap();
    // hl2 = price; v = 0.66 * ((3-1)/2 - 0.5) = 0.33; fisher = 0.5 * ln(1.33/0.67) ≈ 0.3433...
    let expected = dec!(0.5) * (dec!(1.33) / dec!(0.67)).ln();
    assert_dec_close(v, expected);
}

#[test]
fn rising_prices_push_fisher_positive() {
    let mut f = FisherTransform::new(3);
    f.update(dec!(1));
    f.update(dec!(2));
    let v3 = f.update(dec!(3)).unwrap();
    let v4 = f.update(dec!(4)).unwrap();
    assert!(v4 > v3);
    assert!(v4 > Decimal::ZERO);
}

#[test]
fn constant_price_converges_to_a_negative_fixed_point() {
    let mut f = FisherTransform::new(3);
    let mut last = None;
    for _ in 0..100 {
        last = f.update(dec!(10));
    }
    // Zero range uses the 0.001 floor: v = 0.66 * (0 - 0.5) + 0.67 * v_prev -> -1, clamped to -0.999.
    let v = last.unwrap();
    assert!(v < dec!(-3), "{v}");
}

#[test]
fn reset_requires_a_fresh_window() {
    let mut f = FisherTransform::new(3);
    f.update(dec!(1));
    f.update(dec!(2));
    f.update(dec!(3));
    f.reset();
    assert_eq!(f.value(), None);
    assert_eq!(f.update(dec!(1)), None);
    assert_eq!(f.update(dec!(2)), None);
    assert!(f.update(dec!(3)).is_some());
}

#[test]
fn trigger_is_the_previous_fisher_value() {
    let mut f = FisherTransform::new(2);
    f.update_hl(dec!(10), dec!(8));
    let a = f.update_hl(dec!(12), dec!(10)).unwrap();
    let b = f.update_hl(dec!(13), dec!(11)).unwrap();
    assert_eq!(a.trigger, dec!(0));
    assert_eq!(b.trigger, a.fisher);
}

#[test]
fn try_new_rejects_zero() {
    assert!(FisherTransform::try_new(0).is_err());
}
