use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_core::{
    Exchange, FeeBreakdown, FeeEstimateRequest, FeeProduct, FeeSchedulePort, InstrumentId,
    InstrumentKind, Money, OrderSide, PortError, Price, Quantity,
};
use tantra_market_finance::{
    BrokerageRule, IndiaFeeSchedule, RoundTripLeg, ZeroFeeSchedule, estimate_structure_round_trip,
};

fn req(
    ex: Exchange,
    kind: InstrumentKind,
    side: OrderSide,
    price: Decimal,
    qty: u64,
    product: FeeProduct,
) -> FeeEstimateRequest {
    FeeEstimateRequest {
        instrument: InstrumentId::try_new(ex, "TEST").unwrap(),
        instrument_kind: kind,
        side,
        price: Price::try_new(price).unwrap(),
        quantity: Quantity::from_u64(qty),
        product,
    }
}

fn opt(side: OrderSide, price: Decimal, qty: u64) -> FeeEstimateRequest {
    req(
        Exchange::Nfo,
        InstrumentKind::Option,
        side,
        price,
        qty,
        FeeProduct::Carryforward,
    )
}

fn check(b: &FeeBreakdown, parts: [Decimal; 6], total: Decimal) {
    assert_eq!(b.brokerage.amount(), parts[0], "brokerage");
    assert_eq!(b.stt.amount(), parts[1], "stt");
    assert_eq!(b.exchange_charges.amount(), parts[2], "exchange");
    assert_eq!(b.sebi_charges.amount(), parts[3], "sebi");
    assert_eq!(b.stamp_duty.amount(), parts[4], "stamp");
    assert_eq!(b.gst.amount(), parts[5], "gst");
    assert_eq!(b.total().unwrap().amount(), total, "total");
}

#[test]
fn option_buy_golden() {
    let s = IndiaFeeSchedule::default();
    let b = s
        .estimate_order_fees(&opt(OrderSide::Buy, dec!(100), 75))
        .unwrap();
    check(
        &b,
        [
            dec!(20),
            dec!(0),
            dec!(2.66),
            dec!(0.01),
            dec!(0.22),
            dec!(4.08),
        ],
        dec!(26.97),
    );
}

#[test]
fn option_sell_and_round_trip_golden() {
    let s = IndiaFeeSchedule::default();
    let b = s
        .estimate_order_fees(&opt(OrderSide::Sell, dec!(100), 75))
        .unwrap();
    check(
        &b,
        [
            dec!(20),
            dec!(11.25),
            dec!(2.66),
            dec!(0.01),
            dec!(0),
            dec!(4.08),
        ],
        dec!(38.00),
    );
    let rt = s
        .estimate_round_trip_fees(
            &opt(OrderSide::Buy, dec!(100), 75),
            Price::try_new(dec!(100)).unwrap(),
        )
        .unwrap();
    assert_eq!(rt.total().unwrap().amount(), dec!(64.97));
}

#[test]
fn equity_delivery_buy_golden() {
    let s = IndiaFeeSchedule::default();
    let r = req(
        Exchange::Nse,
        InstrumentKind::Equity,
        OrderSide::Buy,
        dec!(1000),
        10,
        FeeProduct::Delivery,
    );
    let b = s.estimate_order_fees(&r).unwrap();
    check(
        &b,
        [
            dec!(3),
            dec!(10),
            dec!(0.30),
            dec!(0.01),
            dec!(1.50),
            dec!(0.60),
        ],
        dec!(15.41),
    );
}

#[test]
fn intraday_sell_golden() {
    let s = IndiaFeeSchedule::default();
    let r = req(
        Exchange::Nse,
        InstrumentKind::Equity,
        OrderSide::Sell,
        dec!(500),
        100,
        FeeProduct::Intraday,
    );
    let b = s.estimate_order_fees(&r).unwrap();
    check(
        &b,
        [
            dec!(15),
            dec!(12.50),
            dec!(1.48),
            dec!(0.05),
            dec!(0),
            dec!(2.98),
        ],
        dec!(32.01),
    );
}

#[test]
fn futures_sell_golden() {
    let s = IndiaFeeSchedule::default();
    let r = req(
        Exchange::Nfo,
        InstrumentKind::Future,
        OrderSide::Sell,
        dec!(2000),
        50,
        FeeProduct::Carryforward,
    );
    let b = s.estimate_order_fees(&r).unwrap();
    check(
        &b,
        [
            dec!(20),
            dec!(50),
            dec!(1.83),
            dec!(0.10),
            dec!(0),
            dec!(3.95),
        ],
        dec!(75.88),
    );
}

#[test]
fn error_cases() {
    let s = IndiaFeeSchedule::default();
    let mcx = req(
        Exchange::Mcx,
        InstrumentKind::Option,
        OrderSide::Buy,
        dec!(10),
        1,
        FeeProduct::Carryforward,
    );
    assert!(matches!(
        s.estimate_order_fees(&mcx),
        Err(PortError::Unavailable {
            capability: "india_fee_schedule_mcx_cds",
            ..
        })
    ));
    let idx = req(
        Exchange::Nse,
        InstrumentKind::Index,
        OrderSide::Buy,
        dec!(10),
        1,
        FeeProduct::Delivery,
    );
    assert!(matches!(
        s.estimate_order_fees(&idx),
        Err(PortError::Unsupported(_))
    ));
    let cf = req(
        Exchange::Nse,
        InstrumentKind::Equity,
        OrderSide::Buy,
        dec!(10),
        1,
        FeeProduct::Carryforward,
    );
    assert!(matches!(
        s.estimate_order_fees(&cf),
        Err(PortError::CalculationFailed(_))
    ));
    let nse_opt = req(
        Exchange::Nse,
        InstrumentKind::Option,
        OrderSide::Buy,
        dec!(10),
        1,
        FeeProduct::Carryforward,
    );
    assert!(matches!(
        s.estimate_order_fees(&nse_opt),
        Err(PortError::CalculationFailed(_))
    ));
}

#[test]
fn zero_quantity_is_all_zero() {
    let s = IndiaFeeSchedule::default();
    let b = s
        .estimate_order_fees(&opt(OrderSide::Buy, dec!(100), 0))
        .unwrap();
    assert_eq!(b, FeeBreakdown::zero(tantra_core::Currency::Inr));
}

#[test]
fn structure_round_trip() {
    let s = IndiaFeeSchedule::default();
    let long = opt(OrderSide::Buy, dec!(100), 75);
    let short = opt(OrderSide::Sell, dec!(40), 75);
    let p = |d| Price::try_new(d).unwrap();
    let legs = vec![
        RoundTripLeg {
            entry: long.clone(),
            exit_price: p(dec!(150)),
        },
        RoundTripLeg {
            entry: short.clone(),
            exit_price: p(dec!(70)),
        },
    ];
    let cap = Money::inr(dec!(10000));
    let est = estimate_structure_round_trip(&s, &legs, Some(cap)).unwrap();
    let mut expected = Decimal::ZERO;
    for (r, exit) in [(&long, dec!(150)), (&short, dec!(70))] {
        let mut x = r.clone();
        x.side = r.side.opposite();
        x.price = p(exit);
        expected += s.estimate_order_fees(r).unwrap().total().unwrap().amount();
        expected += s.estimate_order_fees(&x).unwrap().total().unwrap().amount();
    }
    assert_eq!(est.total.amount(), expected);
    assert_eq!(
        est.fee_drag_bps_of_capital,
        Some(expected / dec!(10000) * dec!(10000))
    );
    assert_eq!(est.schedule_id, "india-discount-2026-04");

    let worthless = vec![RoundTripLeg {
        entry: long.clone(),
        exit_price: p(dec!(0)),
    }];
    let w = estimate_structure_round_trip(&s, &worthless, None).unwrap();
    assert_eq!(
        w.total,
        s.estimate_order_fees(&long).unwrap().total().unwrap()
    );
    assert!(w.fee_drag_bps_of_capital.is_none());

    assert!(matches!(
        estimate_structure_round_trip(&s, &[], None),
        Err(PortError::CalculationFailed(_))
    ));
    let z = estimate_structure_round_trip(&ZeroFeeSchedule, &legs, None).unwrap();
    assert_eq!(z.total.amount(), Decimal::ZERO);
}

#[test]
fn serde_and_id() {
    for rule in [
        BrokerageRule::Zero,
        BrokerageRule::Flat { amount: dec!(20) },
        BrokerageRule::PercentCapped {
            rate: dec!(0.0003),
            cap: dec!(20),
        },
    ] {
        let j = serde_json::to_string(&rule).unwrap();
        assert_eq!(serde_json::from_str::<BrokerageRule>(&j).unwrap(), rule);
    }
    assert_eq!(
        IndiaFeeSchedule::default().schedule_id(),
        "india-discount-2026-04"
    );
}
