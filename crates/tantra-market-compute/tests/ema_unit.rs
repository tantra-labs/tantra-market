//! Unit tests for `crate::ema`.

#[path = "indicators_common.rs"]
mod common;
use common::feed;
use rust_decimal_macros::dec;
use tantra_market_compute::indicators::{Ema, EmaSeed, Indicator};

#[test]
#[should_panic(expected = "EMA period must be positive")]
fn zero_period_panics() {
    let _ = Ema::new(0);
}

#[test]
fn sma_seed_mode_seeds_with_the_sma_then_applies_alpha() {
    // Period 3 -> alpha = 2 / (3 + 1) = 0.5; seed = mean(1, 2, 3) = 2.
    let mut e = Ema::with_seed(3, EmaSeed::Sma);
    assert_eq!(e.period(), 3);
    assert_eq!(
        feed(&mut e, &[dec!(1), dec!(2), dec!(3), dec!(4), dec!(0)]),
        [None, None, Some(dec!(2)), Some(dec!(3)), Some(dec!(1.5))]
    );
    assert_eq!(e.value(), Some(dec!(1.5)));
}

#[test]
fn sma_seed_reset_requires_a_fresh_seed() {
    let mut e = Ema::with_seed(2, EmaSeed::Sma);
    feed(&mut e, &[dec!(1), dec!(3), dec!(5)]);
    e.reset();
    assert_eq!(e.value(), None);
    assert_eq!(feed(&mut e, &[dec!(10), dec!(20)]), [None, Some(dec!(15))]);
}

#[test]
fn first_seed_emits_first_input_then_recurses() {
    // Period 3 -> alpha = 0.5.
    let mut e = Ema::with_seed(3, EmaSeed::First);
    assert_eq!(
        feed(&mut e, &[dec!(1), dec!(2), dec!(3)]),
        [Some(dec!(1)), Some(dec!(1.5)), Some(dec!(2.25))]
    );
    assert_eq!(e.value(), Some(dec!(2.25)));
}

#[test]
fn first_seed_reset_restarts_from_next_input() {
    let mut e = Ema::with_seed(3, EmaSeed::First);
    feed(&mut e, &[dec!(1), dec!(2)]);
    e.reset();
    assert_eq!(e.value(), None);
    assert_eq!(feed(&mut e, &[dec!(10)]), [Some(dec!(10))]);
}

#[test]
fn default_new_is_first_value_seeded() {
    assert_eq!(EmaSeed::default(), EmaSeed::First);
    let mut e = Ema::new(3);
    assert_eq!(e.period(), 3);
    assert_eq!(
        feed(&mut e, &[dec!(1), dec!(2), dec!(3)]),
        [Some(dec!(1)), Some(dec!(1.5)), Some(dec!(2.25))]
    );
}
