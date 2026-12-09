//! Tests for session-aware multi-timeframe aggregation.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity, Timeframe};

use tantra_market_compute::finance::NseCalendar;
use tantra_market_compute::finance::aggregator::{
    AggregatorError, BarAggregation, BarSpecification, SessionBarAggregator,
};

fn bar_at(
    symbol: &str,
    dt: NaiveDateTime,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    vol: f64,
) -> Bar {
    let instrument = InstrumentId::try_new(Exchange::Nse, symbol).unwrap();
    Bar {
        instrument,
        open: Price::try_new(Decimal::from_f64(open).unwrap()).unwrap(),
        high: Price::try_new(Decimal::from_f64(high).unwrap()).unwrap(),
        low: Price::try_new(Decimal::from_f64(low).unwrap()).unwrap(),
        close: Price::try_new(Decimal::from_f64(close).unwrap()).unwrap(),
        volume: Quantity::try_new(Decimal::from_f64(vol).unwrap()).unwrap(),
        timestamp: dt.and_utc(),
        interval: Timeframe::M1,
    }
}

#[test]
fn htf_bar_only_when_complete() {
    let calendar = NseCalendar::from_holidays([]);
    let target_spec = BarSpecification::new(1, BarAggregation::Day);
    let mut aggregator = SessionBarAggregator::new(calendar, target_spec).expect("supported spec");

    let date = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap();

    // 09:15 bar: session open
    let dt_open = NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, 15, 0).unwrap());
    let bar1 = bar_at("TCS", dt_open, 100.0, 105.0, 99.0, 104.0, 1000.0);
    assert_eq!(aggregator.process(&bar1), None);

    // 12:00 bar: midday bar
    let dt_mid = NaiveDateTime::new(date, NaiveTime::from_hms_opt(12, 0, 0).unwrap());
    let bar2 = bar_at("TCS", dt_mid, 104.0, 110.0, 102.0, 108.0, 1500.0);
    assert_eq!(aggregator.process(&bar2), None);

    // 15:28 bar: near close, but not terminal yet
    let dt_pre = NaiveDateTime::new(date, NaiveTime::from_hms_opt(15, 28, 0).unwrap());
    let bar3 = bar_at("TCS", dt_pre, 108.0, 109.0, 107.0, 108.5, 800.0);
    assert_eq!(aggregator.process(&bar3), None);

    // 15:29 bar: duration is 1m, so end time is 15:30:00 (exact session close)
    let dt_close = NaiveDateTime::new(date, NaiveTime::from_hms_opt(15, 29, 0).unwrap());
    let bar_final = bar_at("TCS", dt_close, 108.5, 109.0, 106.0, 107.0, 1200.0);
    let htf_bar = aggregator.process(&bar_final);

    // MUST be emitted now and ONLY now!
    assert!(
        htf_bar.is_some(),
        "HTF bar should be emitted on session complete"
    );
    let htf = htf_bar.unwrap();
    assert_eq!(htf.open, Price::try_new(Decimal::from(100)).unwrap());
    assert_eq!(htf.high, Price::try_new(Decimal::from(110)).unwrap());
    assert_eq!(htf.low, Price::try_new(Decimal::from(99)).unwrap());
    assert_eq!(htf.close, Price::try_new(Decimal::from(107)).unwrap());
    assert_eq!(htf.volume, Quantity::try_new(Decimal::from(4500)).unwrap());

    // Open-time convention (gap 0022): timestamp must equal the session open (09:15:00)
    // so [timestamp, timestamp + interval) covers every constituent lower-timeframe bar.
    let expected_open_dt =
        NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, 15, 0).unwrap()).and_utc();
    assert_eq!(htf.timestamp, expected_open_dt);
}

#[test]
fn m15_and_h1_bars_use_bucket_open_timestamp_covering_all_source_bars() {
    let date = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap();

    // M15 bucket: 09:15..09:30 -> emitted timestamp must be 09:15:00.
    let mut m15_agg = SessionBarAggregator::new(
        NseCalendar::from_holidays([]),
        BarSpecification::new(15, BarAggregation::Minute),
    )
    .expect("m15");
    let mut emitted_m15 = Vec::new();
    let m15_source_times: Vec<_> = (15..30)
        .map(|m| NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, m, 0).unwrap()))
        .collect();
    for (idx, dt) in m15_source_times.iter().enumerate() {
        let px = 100.0 + idx as f64;
        if let Some(bar) =
            m15_agg.process(&bar_at("RELIANCE", *dt, px, px + 1.0, px - 1.0, px, 10.0))
        {
            emitted_m15.push(bar);
        }
    }
    assert_eq!(emitted_m15.len(), 1);
    let m15_bar = &emitted_m15[0];
    let expected_m15_open =
        NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, 15, 0).unwrap()).and_utc();
    assert_eq!(m15_bar.timestamp, expected_m15_open);
    let m15_end = m15_bar.timestamp + chrono::Duration::minutes(15);
    for src_dt in &m15_source_times {
        let src_utc = src_dt.and_utc();
        assert!(src_utc >= m15_bar.timestamp && src_utc < m15_end);
    }

    // H1 bucket: 09:15..10:15 -> emitted timestamp must be 09:15:00.
    let mut h1_agg = SessionBarAggregator::new(
        NseCalendar::from_holidays([]),
        BarSpecification::new(1, BarAggregation::Hour),
    )
    .expect("h1");
    let mut h1_source_times = Vec::new();
    for offset_min in 0..60 {
        let dt = NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, 15, 0).unwrap())
            + chrono::Duration::minutes(offset_min);
        h1_source_times.push(dt);
    }
    let mut emitted_h1 = Vec::new();
    for dt in &h1_source_times {
        if let Some(bar) = h1_agg.process(&bar_at("RELIANCE", *dt, 200.0, 205.0, 195.0, 202.0, 5.0))
        {
            emitted_h1.push(bar);
        }
    }
    assert_eq!(emitted_h1.len(), 1);
    let h1_bar = &emitted_h1[0];
    assert_eq!(h1_bar.timestamp, expected_m15_open);
    let h1_end = h1_bar.timestamp + chrono::Duration::hours(1);
    for src_dt in &h1_source_times {
        let src_utc = src_dt.and_utc();
        assert!(src_utc >= h1_bar.timestamp && src_utc < h1_end);
    }
}

#[test]
fn htf_bar_emitted_on_next_session_arrival() {
    let calendar = NseCalendar::from_holidays([]);
    let target_spec = BarSpecification::new(1, BarAggregation::Day);
    let mut aggregator = SessionBarAggregator::new(calendar, target_spec).expect("supported spec");

    let day1 = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap();
    let dt1 = NaiveDateTime::new(day1, NaiveTime::from_hms_opt(9, 15, 0).unwrap());
    let bar1 = bar_at("INFY", dt1, 200.0, 205.0, 198.0, 202.0, 500.0);
    assert_eq!(aggregator.process(&bar1), None);

    // Next day arrives (e.g. data stream didn't have exact last second)
    let day2 = NaiveDate::from_ymd_opt(2026, 5, 11).unwrap();
    let dt2 = NaiveDateTime::new(day2, NaiveTime::from_hms_opt(9, 15, 0).unwrap());
    let bar2 = bar_at("INFY", dt2, 203.0, 206.0, 201.0, 205.0, 600.0);

    let completed = aggregator.process(&bar2);
    assert!(completed.is_some());
    let htf = completed.unwrap();
    assert_eq!(htf.open, Price::try_new(Decimal::from(200)).unwrap());
    assert_eq!(htf.close, Price::try_new(Decimal::from(202)).unwrap());
}

#[test]
fn emitted_bar_stamps_target_interval() {
    let spec = BarSpecification::new(1, BarAggregation::Day);
    let mut aggregator =
        SessionBarAggregator::new(NseCalendar::from_holidays([]), spec).expect("supported spec");
    let date = NaiveDate::from_ymd_opt(2026, 5, 10).unwrap();
    let open = NaiveDateTime::new(date, NaiveTime::from_hms_opt(9, 15, 0).unwrap());
    assert_eq!(
        aggregator.process(&bar_at("TCS", open, 1.0, 2.0, 1.0, 2.0, 10.0)),
        None
    );
    let flushed = aggregator.flush();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].interval, Timeframe::D1);
}

#[test]
fn specification_maps_to_timeframe() {
    let tf = |step, agg| BarSpecification::new(step, agg).timeframe();
    assert_eq!(tf(15, BarAggregation::Minute), Some(Timeframe::M15));
    assert_eq!(tf(60, BarAggregation::Minute), Some(Timeframe::H1));
    assert_eq!(tf(4, BarAggregation::Hour), Some(Timeframe::H4));
    assert_eq!(tf(1, BarAggregation::Week), Some(Timeframe::W1));
    assert_eq!(tf(1, BarAggregation::Month), Some(Timeframe::Month1));
}

#[test]
fn unsupported_specification_is_rejected() {
    for spec in [
        BarSpecification::new(5, BarAggregation::Second),
        BarSpecification::new(7, BarAggregation::Minute),
    ] {
        let err = SessionBarAggregator::new(NseCalendar::from_holidays([]), spec)
            .expect_err("must reject");
        assert_eq!(
            err,
            AggregatorError::UnsupportedSpecification {
                aggregation: spec.aggregation(),
                step: spec.step()
            }
        );
    }
}
