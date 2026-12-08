//! Shared batch-3 vectors (donchian, williams_r, stochastic).
//!
//! Inputs are synthetic OHLC triples; outputs are the streaming results pinned
//! to a Fraction-exact reference (derived independently in Python). Both the
//! streaming indicators and a pure O(n) reference read from this one file.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity};
use tantra_market_compute::indicators::{
    Donchian, DonchianValue, Indicator, Stochastic, WilliamsR,
};

const FIXTURE: &str = include_str!("vectors_batch3.json");

fn any_instrument() -> InstrumentId {
    InstrumentId::try_new(Exchange::Nse, "X").unwrap()
}

fn bar(h: f64, l: f64, c: f64) -> Bar {
    Bar {
        instrument: any_instrument(),
        interval: tantra_core::Timeframe::M1,
        open: Price::try_new(Decimal::from_f64_retain(c).unwrap_or_default()).unwrap(),
        high: Price::try_new(Decimal::from_f64_retain(h).unwrap_or_default()).unwrap(),
        low: Price::try_new(Decimal::from_f64_retain(l).unwrap_or_default()).unwrap(),
        close: Price::try_new(Decimal::from_f64_retain(c).unwrap_or_default()).unwrap(),
        volume: Quantity::from_u64(1),
        timestamp: chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("valid ts"),
    }
}

fn close(a: Decimal, b: f64) -> bool {
    (a.to_f64().unwrap() - b).abs() < 1e-6
}

fn bars_from_inputs(inputs: &[Value]) -> Vec<Bar> {
    inputs
        .iter()
        .map(|row| {
            bar(
                row["high"].as_f64().unwrap(),
                row["low"].as_f64().unwrap(),
                row["close"].as_f64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn batch3_vectors_donchian() {
    let fx: Value = serde_json::from_str(FIXTURE).unwrap();
    let bars = bars_from_inputs(fx["bars"].as_array().unwrap());
    let period = fx["donchian"]["period"].as_u64().unwrap() as usize;
    let expected = fx["donchian"]["expected"].as_array().unwrap();

    let mut d = Donchian::new(period);
    for (i, b) in bars.iter().enumerate() {
        let got = d.update(b);
        match &expected[i] {
            Value::Null => assert_eq!(got, None, "donchian at {i}"),
            Value::Object(obj) => {
                let gv = got.unwrap();
                assert!(
                    close(gv.upper, obj["upper"].as_f64().unwrap()),
                    "upper at {i}"
                );
                assert!(
                    close(gv.lower, obj["lower"].as_f64().unwrap()),
                    "lower at {i}"
                );
                assert!(
                    close(gv.middle, obj["middle"].as_f64().unwrap()),
                    "middle at {i}"
                );
            }
            _ => unreachable!(),
        }
        if let Some(DonchianValue {
            upper,
            lower,
            middle,
        }) = got
        {
            assert_eq!(
                d.value().unwrap(),
                DonchianValue {
                    upper,
                    lower,
                    middle
                }
            );
        }
    }
}

#[test]
fn batch3_vectors_williams_r() {
    let fx: Value = serde_json::from_str(FIXTURE).unwrap();
    let bars = bars_from_inputs(fx["bars"].as_array().unwrap());
    let period = fx["williams_r"]["period"].as_u64().unwrap() as usize;
    let expected = fx["williams_r"]["expected"].as_array().unwrap();

    let mut w = WilliamsR::new(period);
    for (i, b) in bars.iter().enumerate() {
        let got = w.update(b);
        match &expected[i] {
            Value::Null => assert_eq!(got, None, "williams at {i}"),
            Value::Number(n) => {
                let e = n.as_f64().unwrap();
                let g = got.unwrap();
                assert!(close(g, e), "williams at {i}: {g} != {e}");
                assert!(close(w.value().unwrap(), e));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn batch3_vectors_stochastic() {
    let fx: Value = serde_json::from_str(FIXTURE).unwrap();
    let bars = bars_from_inputs(fx["bars"].as_array().unwrap());
    let period = fx["stochastic"]["period"].as_u64().unwrap() as usize;
    let d_period = fx["stochastic"]["d_period"].as_u64().unwrap() as usize;
    let expected = fx["stochastic"]["expected"].as_array().unwrap();

    let mut s = Stochastic::new(period, d_period);
    for (i, b) in bars.iter().enumerate() {
        let got = s.update(b);
        match &expected[i] {
            Value::Null => assert_eq!(got, None, "stochastic at {i}"),
            Value::Object(obj) => {
                let gv = got.unwrap();
                assert!(close(gv.k, obj["k"].as_f64().unwrap()), "k at {i}");
                match (gv.d, &obj["d"]) {
                    (None, Value::Null) => {}
                    (Some(gd), Value::Number(n)) => {
                        assert!(close(gd, n.as_f64().unwrap()), "d at {i}")
                    }
                    _ => panic!("d mismatch at {i}"),
                }
                assert_eq!(s.value().unwrap(), gv);
            }
            _ => unreachable!(),
        }
    }
}
