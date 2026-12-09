//! Tests for exact-Decimal wire decoding, tick-size rounding, raw-lexeme JSON parsing,
//! and broker timestamp extraction (`gap 0011`).

use chrono::{DateTime, TimeZone, Utc};
use proptest::prelude::*;
use rust_decimal::Decimal;
use tantra_core::Exchange;
use tantra_market_core::MdError;
use tantra_market_core::wire::{
    RawJsonValue, decode_f32_price, decode_f64_wire_price, exchange_tick_size,
    parse_broker_timestamp, round_to_tick,
};

#[test]
fn decode_f32_golden_2450_1_nse_is_exact_2450_10() {
    let p = decode_f32_price(2450.1_f32, Exchange::Nse).expect("valid f32");
    assert_eq!(p.value(), Decimal::new(24501, 1));
    assert_eq!(
        decode_f64_wire_price(f64::from(2450.1_f32), Exchange::Nse)
            .expect("wire f64 roundtrip")
            .value(),
        Decimal::new(24501, 1)
    );
    let cds = decode_f32_price(83.4275_f32, Exchange::Cds).expect("valid cds f32");
    assert_eq!(cds.value(), Decimal::new(834275, 4));
}

#[test]
fn decode_rejects_nan_infinity_and_negative_with_md_error_decode() {
    assert!(matches!(
        decode_f32_price(f32::NAN, Exchange::Nse),
        Err(MdError::Decode(_))
    ));
    assert!(matches!(
        decode_f32_price(f32::INFINITY, Exchange::Nse),
        Err(MdError::Decode(_))
    ));
    assert!(matches!(
        decode_f32_price(-1.0_f32, Exchange::Nse),
        Err(MdError::Decode(_))
    ));
    assert!(matches!(
        decode_f64_wire_price(f64::NAN, Exchange::Nse),
        Err(MdError::Decode(_))
    ));
    assert!(matches!(
        decode_f64_wire_price(f64::NEG_INFINITY, Exchange::Nse),
        Err(MdError::Decode(_))
    ));
    assert!(matches!(
        round_to_tick(Decimal::new(-5, 2), Decimal::new(5, 2)),
        Err(MdError::Decode(_))
    ));
}

#[test]
fn raw_json_preserves_exact_decimal_lexemes_without_f64() {
    let payload = br#"{"data":{"NSE:INFY":{"instrument_token":408065,"last_price":2450.10,"last_trade_time":"2026-10-20 09:15:30"}}}"#;
    let parsed = RawJsonValue::parse(payload).expect("valid json");
    let quote = parsed
        .get("data")
        .and_then(|d| d.get("NSE:INFY"))
        .expect("quote present");
    let lp = quote.get("last_price").unwrap().as_price().unwrap();
    assert_eq!(lp.value(), Decimal::new(245010, 2));
    assert_eq!(lp.value().scale(), 2);

    let ts = parse_broker_timestamp(quote, None);
    // 2026-10-20 09:15:30 IST = 2026-10-20 03:45:30 UTC
    assert_eq!(ts, Utc.with_ymd_and_hms(2026, 10, 20, 3, 45, 30).unwrap());

    // Negative or null price yields MdError::Decode.
    let bad_neg = RawJsonValue::parse(br#"{"last_price":-12.5}"#).unwrap();
    assert!(matches!(
        bad_neg.get("last_price").unwrap().as_price(),
        Err(MdError::Decode(_))
    ));
    let bad_null = RawJsonValue::parse(br#"{"last_price":null}"#).unwrap();
    assert!(matches!(
        bad_null.get("last_price").unwrap().as_price(),
        Err(MdError::Decode(_))
    ));
}

#[test]
fn broker_timestamp_falls_back_to_http_date_then_unix_epoch() {
    let empty_quote = RawJsonValue::parse(br#"{"last_price":100.0}"#).unwrap();
    let ts_hdr = parse_broker_timestamp(&empty_quote, Some("Tue, 20 Oct 2026 04:00:00 GMT"));
    assert_eq!(ts_hdr, Utc.with_ymd_and_hms(2026, 10, 20, 4, 0, 0).unwrap());

    let ts_none = parse_broker_timestamp(&empty_quote, None);
    assert_eq!(ts_none, DateTime::UNIX_EPOCH);
}

proptest! {
    #[test]
    fn round_to_tick_is_exact_multiple_of_nse_tick(
        paise_thousandths in 0i64..10_000_000,
    ) {
        let raw = Decimal::new(paise_thousandths, 3);
        let tick = exchange_tick_size(Exchange::Nse);
        let rounded = round_to_tick(raw, tick).expect("non-negative decimal rounds");
        prop_assert_eq!(rounded.value() % tick, Decimal::ZERO);
    }
}
