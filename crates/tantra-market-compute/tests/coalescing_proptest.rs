//! Property-based & unit tests for [`CoalescingTickCore`] (gaps 0012 & 0023).

use chrono::{DateTime, Utc};
use proptest::prelude::*;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, Quantity, Tick};
use tantra_market_compute::coalesce::{BackpressurePolicy, CoalescingTickCore, tick_exchange_ts};

fn make_tick(sym: &str, ltp: u64, ts_secs: i64) -> Tick {
    let inst = InstrumentId::try_new(Exchange::Nse, sym).unwrap();
    let ts = DateTime::from_timestamp(1_700_000_000 + ts_secs, 0).expect("valid ts");
    Tick::Ltp {
        instrument: inst,
        price: Price::try_new(Decimal::from(ltp)).unwrap(),
        volume: Quantity::ZERO,
        exchange_ts: ts,
        receive_ts: ts,
    }
}

fn make_untimestamped_tick(sym: &str, ltp: u64) -> Tick {
    let inst = InstrumentId::try_new(Exchange::Nse, sym).unwrap();
    Tick::Ltp {
        instrument: inst,
        price: Price::try_new(Decimal::from(ltp)).unwrap(),
        volume: Quantity::ZERO,
        exchange_ts: DateTime::UNIX_EPOCH,
        receive_ts: DateTime::from_timestamp(1_700_000_999, 0).unwrap(),
    }
}

#[test]
fn out_of_order_ticks_are_dropped_and_monotonic_survive() {
    let mut core = CoalescingTickCore::new(16, BackpressurePolicy::CoalesceLatest);
    assert!(core.push(make_tick("INFY", 1500, 10)));
    assert!(core.push(make_tick("INFY", 1505, 10))); // equal timestamp accepted
    assert!(!core.push(make_tick("INFY", 1490, 9))); // strictly older rejected
    assert!(core.push(make_tick("INFY", 1510, 12)));

    let drained = core.drain_all();
    assert_eq!(drained.len(), 1);
    assert_eq!(
        drained[0].last_price().expect("ltp price").value(),
        Decimal::from(1510)
    );
    assert_eq!(core.stats().dropped_out_of_order, 1);
    assert_eq!(core.stats().total_drained, 1);
}

#[test]
fn untimestamped_unix_epoch_ticks_survive_without_erasing_watermark() {
    let mut core = CoalescingTickCore::new(16, BackpressurePolicy::CoalesceLatest);
    assert!(core.push(make_tick("RELIANCE", 2940, 100)));
    // Un-timestamped REST snapshot or LTP frame arrives with UNIX_EPOCH sentinel:
    assert!(core.push(make_untimestamped_tick("RELIANCE", 2950)));
    // Watermark 100 must remain intact: a genuine stale tick at t=50 is still dropped!
    assert!(!core.push(make_tick("RELIANCE", 2930, 50)));
    // Newer positive tick at t=110 succeeds:
    assert!(core.push(make_tick("RELIANCE", 2965, 110)));

    let drained = core.drain_all();
    assert_eq!(drained.len(), 1);
    assert_eq!(
        drained[0].last_price().expect("ltp price").value(),
        Decimal::from(2965)
    );
    assert_eq!(core.stats().dropped_out_of_order, 1);
}

#[test]
fn drain_with_retains_unsent_ticks_on_backpressure() {
    let mut core = CoalescingTickCore::new(16, BackpressurePolicy::CoalesceLatest);
    assert!(core.push(make_tick("A", 100, 1)));
    assert!(core.push(make_tick("B", 200, 1)));
    assert!(core.push(make_tick("C", 300, 1)));

    let mut sent = Vec::new();
    let count = core
        .drain_with::<(), _>(|tick| {
            if sent.is_empty() {
                sent.push(tick.clone());
                Ok(true)
            } else {
                Ok(false)
            }
        })
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(core.pending_len(), 2);

    let rest = core.drain_all();
    assert_eq!(rest.len(), 2);
    assert_eq!(rest[0].instrument().symbol(), "B");
    assert_eq!(rest[1].instrument().symbol(), "C");
    assert_eq!(core.stats().total_drained, 3);
}

#[test]
fn drop_newest_and_drop_oldest_policies_bound_capacity() {
    // DropNewest rejects new instruments once capacity is reached and drops duplicate overwrites.
    let mut newest = CoalescingTickCore::new(2, BackpressurePolicy::DropNewest);
    assert!(newest.push(make_tick("S1", 10, 1)));
    assert!(!newest.push(make_tick("S1", 11, 2))); // pending already exists under DropNewest
    assert!(newest.push(make_tick("S2", 20, 1)));
    assert!(!newest.push(make_tick("S3", 30, 1))); // capacity saturated
    assert_eq!(newest.stats().dropped_backpressure, 2);
    assert_eq!(newest.pending_len(), 2);

    // DropOldest evicts oldest pending instrument (and oldest timestamp watermark) on overflow.
    let mut oldest = CoalescingTickCore::new(2, BackpressurePolicy::DropOldest);
    assert!(oldest.push(make_tick("S1", 10, 1)));
    assert!(oldest.push(make_tick("S2", 20, 1)));
    assert!(oldest.push(make_tick("S3", 30, 1)));
    assert_eq!(oldest.stats().dropped_backpressure, 1);
    // S1 was evicted from both `last_timestamps` LRU and `pending` LVC.
    assert_eq!(oldest.stats().evicted_capacity, 2);
    let drained = oldest.drain_all();
    assert_eq!(drained.len(), 2);
    let syms: Vec<&str> = drained.iter().map(|t| t.instrument().symbol()).collect();
    assert_eq!(syms, vec!["S2", "S3"]);
}

proptest! {
    #[test]
    fn proptest_coalesce_latest_retains_last_monotonic_tick_and_bounds_maps(
        events in prop::collection::vec((0usize..8, 1u64..10_000, -50i64..200), 1..120),
        max_inst in 1usize..6,
    ) {
        let mut core = CoalescingTickCore::new(max_inst, BackpressurePolicy::CoalesceLatest);
        // Reference LRU models for both bounded `last_timestamps` and bounded `pending`:
        let mut ts_lru: Vec<(String, i64)> = Vec::new();
        let mut pending_lru: Vec<(String, DateTime<Utc>, Decimal)> = Vec::new();

        for (sym_idx, px, ts_sec) in &events {
            let sym = format!("SYM{sym_idx}");
            let tick = make_tick(&sym, *px, *ts_sec);
            let accepted = core.push(tick.clone());

            let prev = ts_lru.iter().find(|(s, _)| s == &sym).map(|(_, ts)| *ts);
            if let Some(p) = prev && *ts_sec < p {
                prop_assert!(!accepted);
            } else {
                prop_assert!(accepted);
                // Update ts_lru with exact LRU eviction semantics matching CoalescingTickCore:
                if let Some(pos) = ts_lru.iter().position(|(s, _)| s == &sym) {
                    ts_lru.remove(pos);
                } else if ts_lru.len() >= max_inst {
                    ts_lru.remove(0);
                }
                ts_lru.push((sym.clone(), *ts_sec));

                // Update pending_lru matching CoalesceLatest FIFO-insert / in-place overwrite:
                let exp_ts = tick_exchange_ts(&tick);
                let exp_px = Decimal::from(*px);
                if let Some(slot) = pending_lru.iter_mut().find(|(s, _, _)| s == &sym) {
                    slot.1 = exp_ts;
                    slot.2 = exp_px;
                } else {
                    if pending_lru.len() >= max_inst {
                        pending_lru.remove(0);
                    }
                    pending_lru.push((sym, exp_ts, exp_px));
                }
            }
            prop_assert!(core.pending_len() <= max_inst);
            prop_assert!(core.tracked_instruments_len() <= max_inst);
        }

        let drained = core.drain_all();
        prop_assert!(drained.len() <= max_inst);
        prop_assert_eq!(core.pending_len(), 0);
        prop_assert_eq!(drained.len(), pending_lru.len());
        for t in drained {
            let sym = t.instrument().symbol().to_string();
            let (_, exp_ts, exp_px) = pending_lru
                .iter()
                .find(|(s, _, _)| s == &sym)
                .expect("drained symbol in expected bounded pending set");
            prop_assert_eq!(tick_exchange_ts(&t), *exp_ts);
            prop_assert_eq!(t.last_price().expect("ltp price").value(), *exp_px);
        }
    }
}
