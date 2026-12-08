//! Unit tests for `tantra_market_compute::finance::rules`.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_core::{Price, Quantity};
use tantra_market_compute::finance::{
    InstrumentRules, MarketError, NullSymbolGrammar, PriceBand, PriceViolation, QuantityViolation,
    SymbolGrammar,
};

#[test]
fn new_rules_default_min_quantity_to_one_lot() {
    let r = InstrumentRules::new(
        Quantity::try_new(dec!(25.0)).unwrap(),
        Price::try_new(dec!(0.05)).unwrap(),
    );
    assert_eq!(r.min_order_quantity, Quantity::try_new(dec!(25.0)).unwrap());
    assert_eq!(r.max_order_quantity, None);
    assert_eq!(
        r.with_max_quantity(Quantity::try_new(dec!(1800.0)).unwrap())
            .max_order_quantity,
        Some(Quantity::try_new(dec!(1800.0)).unwrap())
    );
}

#[test]
fn quantity_must_be_a_lot_multiple_within_bounds() {
    let q25 = Quantity::from_u64(25);
    let q100 = Quantity::from_u64(100);
    let q10 = Quantity::from_u64(10);
    let q125 = Quantity::from_u64(125);
    let q30 = Quantity::from_u64(30);

    let r = InstrumentRules::new(q25, Price::try_new(Decimal::from(1)).unwrap())
        .with_max_quantity(q100);
    assert_eq!(r.validate_quantity(q25), Ok(()));
    assert_eq!(r.validate_quantity(q100), Ok(()));
    assert_eq!(
        r.validate_quantity(q10),
        Err(QuantityViolation::BelowMin {
            quantity: q10,
            min: q25
        })
    );
    assert_eq!(
        r.validate_quantity(q125),
        Err(QuantityViolation::OverFreeze {
            quantity: q125,
            max: q100
        })
    );
    assert_eq!(
        r.validate_quantity(q30),
        Err(QuantityViolation::NotLotMultiple {
            quantity: q30,
            lot: q25
        })
    );
}

#[test]
fn quantity_violation_displays_todays_prose_and_converts_to_market_error() {
    let below = QuantityViolation::BelowMin {
        quantity: Quantity::from_u64(10),
        min: Quantity::from_u64(25),
    };
    assert_eq!(below.to_string(), "quantity 10 below minimum 25");
    let over = QuantityViolation::OverFreeze {
        quantity: Quantity::from_u64(125),
        max: Quantity::from_u64(100),
    };
    assert_eq!(
        over.to_string(),
        "quantity 125 exceeds maximum freeze limit 100"
    );
    let lot = QuantityViolation::NotLotMultiple {
        quantity: Quantity::from_u64(30),
        lot: Quantity::from_u64(25),
    };
    assert_eq!(
        lot.to_string(),
        "quantity 30 is not an exact multiple of lot size 25"
    );
    assert_eq!(
        MarketError::from(lot),
        MarketError::RuleViolation(lot.to_string())
    );
}

#[test]
fn price_must_be_positive_and_on_tick() {
    let r = InstrumentRules::new(Quantity::from_u64(1), Price::try_new(dec!(0.05)).unwrap());
    assert_eq!(
        r.validate_price(Price::try_new(dec!(100.05)).unwrap()),
        Ok(())
    );
    assert_eq!(
        r.validate_price(Price::try_new(dec!(0)).unwrap()),
        Err(PriceViolation::NonPositive {
            price: Price::try_new(dec!(0)).unwrap()
        })
    );
    // The hardened kernel refuses negative `Price` at construction.
    assert!(Price::try_new(dec!(-1.0)).is_err());
    assert_eq!(
        r.validate_price(Price::try_new(dec!(100.03)).unwrap()),
        Err(PriceViolation::OffTick {
            price: Price::try_new(dec!(100.03)).unwrap(),
            tick: Price::try_new(dec!(0.05)).unwrap(),
        })
    );
}

#[test]
fn nan_and_infinite_prices_are_refused() {
    assert!(Price::from_rupees("NaN").is_err());
    assert!(Price::from_rupees("inf").is_err());
    assert!(Price::from_rupees("-1.0").is_err());
}

#[test]
fn price_violation_displays_todays_prose_and_converts_to_market_error() {
    let np = PriceViolation::NonPositive {
        price: Price::try_new(dec!(0)).unwrap(),
    };
    assert_eq!(np.to_string(), "price 0 must be positive");
    let off = PriceViolation::OffTick {
        price: Price::try_new(dec!(100.03)).unwrap(),
        tick: Price::try_new(dec!(0.05)).unwrap(),
    };
    assert_eq!(
        off.to_string(),
        "price 100.03 does not conform to tick size 0.05"
    );
    assert_eq!(
        MarketError::from(off),
        MarketError::RuleViolation(off.to_string())
    );
}

#[test]
fn validate_price_tolerance_matches_is_on_tick() {
    let rules = InstrumentRules::new(Quantity::from_u64(1), Price::try_new(dec!(0.05)).unwrap());
    for base in [dec!(100.0), dec!(100.05), dec!(2500.5), dec!(0.05)] {
        assert!(rules.validate_price(Price::try_new(base).unwrap()).is_ok());
        let off = base + dec!(0.01);
        assert!(rules.validate_price(Price::try_new(off).unwrap()).is_err());
    }
}

#[test]
fn price_band_is_inclusive() {
    let b = PriceBand::try_new(
        Price::try_new(dec!(90.0)).unwrap(),
        Price::try_new(dec!(110.0)).unwrap(),
        Price::try_new(dec!(100.0)).unwrap(),
    )
    .unwrap();
    assert!(
        b.contains(Price::try_new(dec!(90.0)).unwrap())
            && b.contains(Price::try_new(dec!(110.0)).unwrap())
    );
    assert!(
        !b.contains(Price::try_new(dec!(89.99)).unwrap())
            && !b.contains(Price::try_new(dec!(110.01)).unwrap())
    );
}

#[test]
fn default_symbol_grammar_trims_uppercases_and_rejects_blank() {
    let g = NullSymbolGrammar;
    assert_eq!(g.normalize("  reliance "), "RELIANCE");
    assert_eq!(g.validate("TCS"), Ok(()));
    assert!(matches!(
        g.validate("   "),
        Err(MarketError::InvalidSymbol { .. })
    ));
}

#[test]
fn price_band_rejects_inverted_bounds() {
    let p = |v| Price::try_new(v).unwrap();
    assert!(PriceBand::try_new(p(dec!(110.0)), p(dec!(90.0)), p(dec!(100.0))).is_err());
}
