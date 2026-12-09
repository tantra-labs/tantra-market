use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_core::{
    Exchange, FeeBreakdown, FeeEstimateRequest, FeeProduct, FeeSchedulePort, InstrumentId,
    InstrumentKind, Money, OrderSide, PortError, Price, Quantity,
};
use tantra_market_compute::finance::{
    BrokerageRule, CommodityClass, IndiaFeeSchedule, RoundTripLeg, ZeroFeeSchedule,
    estimate_structure_round_trip,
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

// MCX / CDS contract notes (gap 0018). Rates: CTT 0.01% sell (non-agri futures, gap 0019) and
// 0.05% sell on option premium; no STT/CTT on CDS; stamp 0.002% / 0.003% buy (MCX futures /
// options), 0.0001% buy (CDS); SEBI ₹10/crore (₹1/crore for agri); MCX 0.0021% / 0.0418%
// (0.00175% agri futures), CDS 0.00035% turnover. GST is 18% of brokerage + exchange + SEBI.

#[test]
fn mcx_agri_futures_sell_and_buy_golden() {
    // Cotton / Mentha oil agri future, 1 lot notional ₹6,00,000.
    // CTT: ₹0 (exempt on notified agri), MCX agri: 0.00175% = ₹10.50, SEBI: ₹1/crore = ₹0.06.
    // Brokerage: ₹20, GST: 18% * (20 + 10.50 + 0.06) = 5.5008 -> 5.50.
    let s = IndiaFeeSchedule::default();
    let sell = req(
        Exchange::Mcx,
        InstrumentKind::Future,
        OrderSide::Sell,
        dec!(6000),
        100,
        FeeProduct::Carryforward,
    );
    let b_sell = s
        .estimate_order_fees_with_class(&sell, CommodityClass::Agri)
        .unwrap();
    check(
        &b_sell,
        [
            dec!(20),
            dec!(0),
            dec!(10.50),
            dec!(0.06),
            dec!(0),
            dec!(5.50),
        ],
        dec!(36.06),
    );

    let buy = req(
        Exchange::Mcx,
        InstrumentKind::Future,
        OrderSide::Buy,
        dec!(6000),
        100,
        FeeProduct::Carryforward,
    );
    let b_buy = s
        .estimate_order_fees_with_class(&buy, CommodityClass::Agri)
        .unwrap();
    check(
        &b_buy,
        [
            dec!(20),
            dec!(0),
            dec!(10.50),
            dec!(0.06),
            dec!(12),
            dec!(5.50),
        ],
        dec!(48.06),
    );
}

#[test]
fn mcx_futures_sell_golden() {
    // Crude oil, 1 lot of 100 bbl at ₹6,000: notional ₹6,00,000.
    let s = IndiaFeeSchedule::default();
    let r = req(
        Exchange::Mcx,
        InstrumentKind::Future,
        OrderSide::Sell,
        dec!(6000),
        100,
        FeeProduct::Carryforward,
    );
    let b = s.estimate_order_fees(&r).unwrap();
    // brokerage min(0.03% = 180, 20); CTT 60; MCX 12.60; SEBI 0.60; no stamp on a sell;
    // GST 18% of 33.20 = 5.976.
    check(
        &b,
        [
            dec!(20),
            dec!(60),
            dec!(12.60),
            dec!(0.60),
            dec!(0),
            dec!(5.98),
        ],
        dec!(99.18),
    );
}

#[test]
fn mcx_futures_buy_has_no_ctt_and_pays_stamp() {
    let s = IndiaFeeSchedule::default();
    let r = req(
        Exchange::Mcx,
        InstrumentKind::Future,
        OrderSide::Buy,
        dec!(6000),
        100,
        FeeProduct::Carryforward,
    );
    let b = s.estimate_order_fees(&r).unwrap();
    // Stamp 0.002% of 6,00,000 = 12; GST 18% of 33.20 = 5.976.
    check(
        &b,
        [
            dec!(20),
            dec!(0),
            dec!(12.60),
            dec!(0.60),
            dec!(12),
            dec!(5.98),
        ],
        dec!(51.18),
    );
}

#[test]
fn mcx_options_buy_and_sell_golden() {
    // 100 units at a ₹160 premium: premium turnover ₹16,000.
    let s = IndiaFeeSchedule::default();
    let buy = req(
        Exchange::Mcx,
        InstrumentKind::Option,
        OrderSide::Buy,
        dec!(160),
        100,
        FeeProduct::Carryforward,
    );
    // flat 20; MCX 0.0418% = 6.688; SEBI 0.016; stamp 0.003% = 0.48; GST 18% of 26.71 = 4.8078.
    check(
        &s.estimate_order_fees(&buy).unwrap(),
        [
            dec!(20),
            dec!(0),
            dec!(6.69),
            dec!(0.02),
            dec!(0.48),
            dec!(4.81),
        ],
        dec!(32.00),
    );
    let sell = req(
        Exchange::Mcx,
        InstrumentKind::Option,
        OrderSide::Sell,
        dec!(160),
        100,
        FeeProduct::Carryforward,
    );
    // CTT 0.05% of premium = 8; no stamp on a sell.
    check(
        &s.estimate_order_fees(&sell).unwrap(),
        [
            dec!(20),
            dec!(8),
            dec!(6.69),
            dec!(0.02),
            dec!(0),
            dec!(4.81),
        ],
        dec!(39.52),
    );
}

#[test]
fn cds_futures_buy_golden_and_no_stt_on_sell() {
    // USDINR, 1 lot of 1,000 USD at ₹83.50: notional ₹83,500.
    let s = IndiaFeeSchedule::default();
    let buy = req(
        Exchange::Cds,
        InstrumentKind::Future,
        OrderSide::Buy,
        dec!(83.50),
        1000,
        FeeProduct::Carryforward,
    );
    // brokerage min(25.05, 20); NSE CDS 0.00035% = 0.29225; SEBI 0.0835; stamp 0.0001% = 0.0835;
    // GST 18% of 20.37 = 3.6666.
    check(
        &s.estimate_order_fees(&buy).unwrap(),
        [
            dec!(20),
            dec!(0),
            dec!(0.29),
            dec!(0.08),
            dec!(0.08),
            dec!(3.67),
        ],
        dec!(24.12),
    );
    let sell = req(
        Exchange::Cds,
        InstrumentKind::Future,
        OrderSide::Sell,
        dec!(83.50),
        1000,
        FeeProduct::Carryforward,
    );
    let b = s.estimate_order_fees(&sell).unwrap();
    assert_eq!(b.stt.amount(), dec!(0), "no STT on currency derivatives");
    assert_eq!(b.stamp_duty.amount(), dec!(0), "stamp is buy side only");
}

#[test]
fn error_cases() {
    let s = IndiaFeeSchedule::default();
    // Cash equity does not trade on the derivative segments.
    for ex in [Exchange::Mcx, Exchange::Cds, Exchange::Nfo] {
        let eq = req(
            ex,
            InstrumentKind::Equity,
            OrderSide::Buy,
            dec!(10),
            1,
            FeeProduct::Delivery,
        );
        assert!(
            matches!(
                s.estimate_order_fees(&eq),
                Err(PortError::CalculationFailed(_))
            ),
            "{ex:?}"
        );
    }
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
