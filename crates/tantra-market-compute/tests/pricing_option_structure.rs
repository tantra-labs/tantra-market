//! Tests for the multi-leg option structure evaluator (plan 0007 Phase B).

use proptest::prelude::*;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_core::{
    Exchange, FeeEstimateRequest, FeeProduct, InstrumentId, InstrumentKind, OptionType, OrderSide,
    Price, Quantity,
};
use tantra_market_compute::finance::pricing::{
    FlatVol, LegInstrument, OptionStructureReport, PayoffGrid, StructureError, StructureLeg,
    StructureMarket, StructureRiskProfile, VolLookup, evaluate_option_structure,
};
use tantra_market_compute::finance::{
    IndiaFeeSchedule, RoundTripLeg, ZeroFeeSchedule, estimate_structure_round_trip,
};

fn px(v: Decimal) -> Price {
    Price::try_new(v).unwrap()
}

fn leg(name: &str, kind: LegInstrument, side: OrderSide, entry: Decimal, qty: u64) -> StructureLeg {
    StructureLeg {
        instrument: InstrumentId::try_new(Exchange::Nfo, name).unwrap(),
        kind,
        side,
        quantity: Quantity::from_u64(qty),
        entry_price: px(entry),
        product: FeeProduct::Carryforward,
    }
}

fn call(k: i64, side: OrderSide, entry: Decimal, qty: u64) -> StructureLeg {
    leg(
        &format!("NIFTY26DEC{k}CE"),
        LegInstrument::Call {
            strike: px(Decimal::from(k)),
        },
        side,
        entry,
        qty,
    )
}

fn put(k: i64, side: OrderSide, entry: Decimal, qty: u64) -> StructureLeg {
    leg(
        &format!("NIFTY26DEC{k}PE"),
        LegInstrument::Put {
            strike: px(Decimal::from(k)),
        },
        side,
        entry,
        qty,
    )
}

fn market() -> StructureMarket {
    StructureMarket {
        spot: px(dec!(24000)),
        time_to_expiry: Decimal::new(4, 2),
        risk_free_rate: dec!(0.065),
        dividend_yield: Decimal::ZERO,
    }
}

fn grid(horizon: Option<u32>) -> PayoffGrid {
    PayoffGrid {
        lower: px(dec!(23000)),
        upper: px(dec!(25000)),
        steps: 40,
        horizon_days: horizon,
    }
}

fn eval(legs: &[StructureLeg]) -> OptionStructureReport {
    evaluate_option_structure(
        legs,
        &market(),
        &FlatVol(dec!(0.15)),
        &ZeroFeeSchedule,
        &grid(None),
    )
    .unwrap()
}

fn money(r: Option<tantra_core::Money>) -> Option<Decimal> {
    r.map(|m| m.amount())
}

fn bull_spread() -> Vec<StructureLeg> {
    vec![
        call(24000, OrderSide::Buy, dec!(120), 75),
        call(24200, OrderSide::Sell, dec!(50), 75),
    ]
}

#[test]
fn bull_call_spread_zero_fees() {
    let r = eval(&bull_spread());
    let be: Vec<Decimal> = r.breakevens.iter().map(|p| p.value()).collect();
    assert_eq!(be, vec![dec!(24070)]);
    assert_eq!(money(r.max_profit), Some(dec!(9750)));
    assert_eq!(money(r.max_loss), Some(dec!(5250)));
    assert_eq!(r.risk_profile, StructureRiskProfile::DefinedRisk);
    assert_eq!(money(r.required_capital_estimate), Some(dec!(5250)));
    assert_eq!(r.net_premium.amount(), dec!(5250));
    let xs: Vec<Decimal> = r
        .expiry_payoff
        .points()
        .iter()
        .map(|p| p.underlying_price.value())
        .collect();
    assert!(xs.windows(2).all(|w| w[0] < w[1]));
    assert!(xs.contains(&dec!(24000)) && xs.contains(&dec!(24200)));
}

#[test]
fn bull_call_spread_with_fees() {
    let legs = bull_spread();
    let sched = IndiaFeeSchedule::discount_broker_2026();
    let rt: Vec<RoundTripLeg> = legs
        .iter()
        .map(|l| RoundTripLeg {
            entry: FeeEstimateRequest {
                instrument: l.instrument.clone(),
                instrument_kind: InstrumentKind::Option,
                side: l.side,
                price: l.entry_price,
                quantity: l.quantity,
                product: l.product,
            },
            exit_price: l.entry_price,
        })
        .collect();
    let f = estimate_structure_round_trip(&sched, &rt, None)
        .unwrap()
        .total
        .amount();
    let r = evaluate_option_structure(&legs, &market(), &FlatVol(dec!(0.15)), &sched, &grid(None))
        .unwrap();
    assert_eq!(
        r.breakevens[0].value(),
        (dec!(24070) + f / dec!(75)).round_dp(4)
    );
    assert_eq!(money(r.max_loss), Some((dec!(5250) + f).round_dp(2)));
    assert_eq!(money(r.max_profit), Some((dec!(9750) - f).round_dp(2)));
}

#[test]
fn long_call() {
    let r = eval(&[call(24000, OrderSide::Buy, dec!(120), 75)]);
    assert_eq!(r.max_profit, None);
    assert_eq!(money(r.max_loss), Some(dec!(9000)));
    assert_eq!(r.breakevens[0].value(), dec!(24120));
    assert_eq!(r.risk_profile, StructureRiskProfile::LongPremium);
    assert_eq!(money(r.required_capital_estimate), Some(dec!(9000)));
    assert!(r.net_greeks.delta > Decimal::ZERO && r.net_greeks.delta < dec!(75));
    assert!(r.net_greeks.theta_per_day.amount() < Decimal::ZERO);
    assert_eq!(r.breakeven_move_pct, Some(dec!(0.5)));
}

#[test]
fn naked_short_put() {
    let r = eval(&[put(23800, OrderSide::Sell, dec!(60), 75)]);
    assert_eq!(r.risk_profile, StructureRiskProfile::UndefinedRisk);
    assert_eq!(r.required_capital_estimate, None);
    assert_eq!(money(r.max_profit), Some(dec!(4500)));
    assert_eq!(money(r.max_loss), Some((dec!(23800) - dec!(60)) * dec!(75)));
}

#[test]
fn short_straddle() {
    let r = eval(&[
        call(24000, OrderSide::Sell, dec!(150), 75),
        put(24000, OrderSide::Sell, dec!(140), 75),
    ]);
    assert_eq!(r.max_loss, None);
    assert_eq!(r.risk_profile, StructureRiskProfile::UndefinedRisk);
    let be: Vec<Decimal> = r.breakevens.iter().map(|p| p.value()).collect();
    assert_eq!(be, vec![dec!(23710), dec!(24290)]);
}

#[test]
fn iron_condor() {
    let r = eval(&[
        put(23600, OrderSide::Buy, dec!(20), 75),
        put(23800, OrderSide::Sell, dec!(45), 75),
        call(24200, OrderSide::Sell, dec!(50), 75),
        call(24400, OrderSide::Buy, dec!(22), 75),
    ]);
    assert_eq!(r.risk_profile, StructureRiskProfile::DefinedRisk);
    assert_eq!(r.net_premium.amount(), dec!(-3975));
    assert_eq!(money(r.max_profit), Some(dec!(3975)));
    assert_eq!(money(r.max_loss), Some(dec!(11025)));
    let be: Vec<Decimal> = r.breakevens.iter().map(|p| p.value()).collect();
    assert_eq!(be, vec![dec!(23747), dec!(24253)]);
    assert_eq!(money(r.required_capital_estimate), Some(dec!(11025)));
}

#[test]
fn expected_move() {
    let r = eval(&bull_spread());
    assert_eq!(r.iv_expected_move_1sigma_pct, dec!(3.0));
}

#[test]
fn theoretical_curve() {
    let legs = bull_spread();
    let m = market();
    let v = FlatVol(dec!(0.15));
    let r = evaluate_option_structure(&legs, &m, &v, &ZeroFeeSchedule, &grid(Some(7))).unwrap();
    let t = r.theoretical_payoff.unwrap();
    assert!(!t.is_empty() && t.iter().all(|p| p.underlying_price.value() > Decimal::ZERO));
    let r = evaluate_option_structure(&legs, &m, &v, &ZeroFeeSchedule, &grid(Some(30))).unwrap();
    assert!(r.theoretical_payoff.is_none());
}

struct NoVol;
impl VolLookup for NoVol {
    fn volatility(&self, _: Price, _: OptionType) -> Option<Decimal> {
        None
    }
}

#[test]
fn input_errors() {
    let v = FlatVol(dec!(0.15));
    let run = |legs: &[StructureLeg], g: &PayoffGrid| {
        evaluate_option_structure(legs, &market(), &v, &ZeroFeeSchedule, g)
    };
    let is_invalid = |r: Result<OptionStructureReport, StructureError>| {
        matches!(r, Err(StructureError::InvalidInput(_)))
    };
    assert!(is_invalid(run(&[], &grid(None))));
    let mut zero = call(24000, OrderSide::Buy, dec!(1), 75);
    zero.quantity = Quantity::try_new(Decimal::ZERO).unwrap_or(Quantity::from_u64(0));
    assert!(is_invalid(run(&[zero], &grid(None))));
    let mut g = grid(None);
    g.lower = px(dec!(25000));
    assert!(is_invalid(run(&bull_spread(), &g)));
    let mut g = grid(None);
    g.steps = 0;
    assert!(is_invalid(run(&bull_spread(), &g)));
    assert!(is_invalid(evaluate_option_structure(
        &bull_spread(),
        &market(),
        &NoVol,
        &ZeroFeeSchedule,
        &grid(None)
    )));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn vertical_spread_invariants(
        k1 in (470i64..=490).prop_map(|v| v * 50),
        width in (1i64..=8).prop_map(|v| v * 50),
        short in 1i64..300,
        extra in 1i64..300,
    ) {
        let long = short + extra;
        let (k1d, k2d) = (Decimal::from(k1), Decimal::from(k1 + width));
        let legs = vec![
            call(k1, OrderSide::Buy, Decimal::from(long), 75),
            call(k1 + width, OrderSide::Sell, Decimal::from(short), 75),
        ];
        let r = eval(&legs);
        let gross = |s: Decimal| {
            Decimal::from(75)
                * ((s - k1d).max(Decimal::ZERO) - Decimal::from(long)
                    - ((s - k2d).max(Decimal::ZERO) - Decimal::from(short)))
        };
        for b in &r.breakevens {
            prop_assert!(gross(b.value()).abs() <= dec!(0.75));
        }
        let ml = r.max_loss.unwrap().amount();
        for p in r.expiry_payoff.points() {
            prop_assert!(ml >= -p.pnl.amount());
        }
    }
}
