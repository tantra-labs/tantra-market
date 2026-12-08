//! `bar_to_canonical` stamps the canonical interval from the legacy bar specification.

use tantra_core::{Exchange, InstrumentId, Timeframe};
use tantra_market_store::canonical::{bar_to_canonical, bars_to_canonical};
use tantra_market_store::wire::{
    Bar, BarAggregation, BarSpecification, BarType, PriceType, UnixNanos,
};

fn legacy(step: u32, aggregation: BarAggregation) -> Bar {
    let id = InstrumentId::try_new(Exchange::Nse, "INFY").expect("instrument");
    let spec = BarSpecification::new(step, aggregation, PriceType::Last);
    Bar::new(
        BarType::new(id, spec),
        100.5,
        101.0,
        99.5,
        100.0,
        10.0,
        UnixNanos::from(0),
        UnixNanos::from(0),
    )
}

#[test]
fn interval_is_stamped_from_spec() {
    let b = bar_to_canonical(&legacy(5, BarAggregation::Minute)).expect("maps");
    assert_eq!(b.interval, Timeframe::M5);
    let b = bar_to_canonical(&legacy(1, BarAggregation::Day)).expect("maps");
    assert_eq!(b.interval, Timeframe::D1);
}

#[test]
fn unmappable_spec_is_skipped() {
    assert!(bar_to_canonical(&legacy(7, BarAggregation::Minute)).is_none());
    assert!(bar_to_canonical(&legacy(1, BarAggregation::Second)).is_none());
    let all = bars_to_canonical(&[
        legacy(7, BarAggregation::Minute),
        legacy(15, BarAggregation::Minute),
    ]);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].interval, Timeframe::M15);
}

#[test]
fn ohlc_invariant_violation_is_skipped() {
    let id = InstrumentId::try_new(Exchange::Nse, "INFY").expect("instrument");
    let spec = BarSpecification::new(5, BarAggregation::Minute, PriceType::Last);
    // high (99.0) below open/close.
    let bad = Bar::new(
        BarType::new(id, spec),
        100.5,
        99.0,
        98.0,
        100.0,
        10.0,
        UnixNanos::from(0),
        UnixNanos::from(0),
    );
    assert!(bar_to_canonical(&bad).is_none());
}
