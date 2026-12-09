//! Tests for `DynIndicator`, `IndicatorSpec`, `build_indicator`, and `try_new`
//! `ParamError` validation (Plan 0006 R3).

use rust_decimal::Decimal;
use tantra_core::{Bar, Exchange, InstrumentId, Price, Quantity, Timeframe};
use tantra_market_compute::indicators::{
    Adx, Atr, BollingerBands, Ema, EmaSeed, IndicatorInput, IndicatorOutput, IndicatorSpec, Macd,
    ParamError, Rma, Rsi, Sma, Stochastic, Supertrend, Wma, build_indicator,
};

fn make_bar(i: usize, px: i64) -> Bar {
    let inst = InstrumentId::try_new(Exchange::Nse, "TEST").unwrap();
    let close = Price::try_new(Decimal::from(px)).unwrap();
    let high = Price::try_new(Decimal::from(px + 2)).unwrap();
    let low = Price::try_new(Decimal::from((px - 2).max(1))).unwrap();
    Bar {
        instrument: inst,
        interval: Timeframe::M1,
        open: close,
        high,
        low,
        close,
        volume: Quantity::from_u64(100),
        timestamp: chrono::DateTime::from_timestamp(1_700_000_000 + (i as i64) * 60, 0).unwrap(),
    }
}

#[test]
fn build_indicator_rejects_invalid_params_with_typed_error() {
    let bad_specs = [
        IndicatorSpec::Sma { period: 0 },
        IndicatorSpec::Ema {
            period: 0,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Rma { period: 0 },
        IndicatorSpec::Wma { period: 0 },
        IndicatorSpec::Rsi { period: 0 },
        IndicatorSpec::Atr { period: 0 },
        IndicatorSpec::Adx { period: 0 },
        IndicatorSpec::Bollinger {
            period: 0,
            k: Decimal::TWO,
        },
        IndicatorSpec::Macd {
            fast: 0,
            slow: 26,
            signal: 9,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Macd {
            fast: 12,
            slow: 0,
            signal: 9,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Macd {
            fast: 12,
            slow: 26,
            signal: 0,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Stochastic {
            period: 0,
            d_period: 3,
        },
        IndicatorSpec::Stochastic {
            period: 5,
            d_period: 0,
        },
        IndicatorSpec::Supertrend {
            period: 0,
            multiplier: Decimal::from(3),
        },
    ];
    for spec in &bad_specs {
        assert!(
            matches!(build_indicator(spec), Err(ParamError(_))),
            "{spec:?}"
        );
    }

    assert!(Sma::try_new(0).is_err());
    assert!(Ema::try_with_seed(0, EmaSeed::First).is_err());
    assert!(Rma::try_new(0).is_err());
    assert!(Wma::try_new(0).is_err());
    assert!(Rsi::try_new(0).is_err());
    assert!(Atr::try_new(0).is_err());
    assert!(Adx::try_new(0).is_err());
    assert!(BollingerBands::try_new(0, Decimal::TWO).is_err());
    assert!(Macd::try_with_seed(12, 26, 0, EmaSeed::Sma).is_err());
    assert!(Stochastic::try_new(0, 3).is_err());
    assert!(Supertrend::try_new(0, Decimal::TWO).is_err());
}

#[test]
fn dyn_indicator_pipeline_runs_all_variants_and_rejects_scalar_for_bar_indicators() {
    let specs = [
        IndicatorSpec::Sma { period: 3 },
        IndicatorSpec::Ema {
            period: 3,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Rma { period: 3 },
        IndicatorSpec::Wma { period: 3 },
        IndicatorSpec::Rsi { period: 3 },
        IndicatorSpec::Atr { period: 3 },
        IndicatorSpec::Adx { period: 3 },
        IndicatorSpec::Bollinger {
            period: 3,
            k: Decimal::TWO,
        },
        IndicatorSpec::Macd {
            fast: 3,
            slow: 6,
            signal: 2,
            seed: EmaSeed::Sma,
        },
        IndicatorSpec::Stochastic {
            period: 3,
            d_period: 2,
        },
        IndicatorSpec::Supertrend {
            period: 3,
            multiplier: Decimal::TWO,
        },
    ];

    let mut pipeline: Vec<_> = specs
        .iter()
        .map(|s| build_indicator(s).expect("valid spec"))
        .collect();

    for i in 0..12 {
        let bar = make_bar(i, 100 + (i as i64) * 3);
        for ind in &mut pipeline {
            let _ = ind.update_dyn(IndicatorInput::Bar(&bar)).unwrap();
        }
    }

    for ind in &mut pipeline {
        assert!(ind.is_ready_dyn(), "{} should be primed", ind.name());
        let v = ind.value_dyn().expect("primed");
        assert!(v.as_scalar().is_some(), "{} primary scalar", ind.name());
        ind.reset_dyn();
        assert!(!ind.is_ready_dyn(), "{} should clear on reset", ind.name());
    }

    // Bar-only indicators must reject Scalar input with typed ParamError.
    for bar_only in [
        IndicatorSpec::Atr { period: 3 },
        IndicatorSpec::Adx { period: 3 },
        IndicatorSpec::Stochastic {
            period: 3,
            d_period: 2,
        },
        IndicatorSpec::Supertrend {
            period: 3,
            multiplier: Decimal::TWO,
        },
    ] {
        let mut ind = build_indicator(&bar_only).unwrap();
        let err = ind
            .update_dyn(IndicatorInput::Scalar(Decimal::from(100)))
            .unwrap_err();
        assert!(matches!(err, ParamError(_)));
    }

    let mut sma = build_indicator(&IndicatorSpec::Sma { period: 2 }).unwrap();
    assert_eq!(
        sma.update_dyn(IndicatorInput::Scalar(Decimal::from(10)))
            .unwrap(),
        None
    );
    assert_eq!(
        sma.update_dyn(IndicatorInput::Scalar(Decimal::from(20)))
            .unwrap(),
        Some(IndicatorOutput::Scalar(Decimal::from(15)))
    );
}
