//! Tests for async [`CoalescingTickBuffer`] backpressure retention, drop metrics,
//! bounded capacity, and monotonicity (`gaps 0012 & 0023`).

use chrono::DateTime;
use proptest::prelude::*;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, Quantity, Tick};
use tantra_market_core::{BackpressurePolicy, CoalescingTickBuffer};

fn tick(sym: &str, ltp: u64, ex_secs: i64, rx_secs: i64) -> Tick {
    Tick::Ltp {
        instrument: InstrumentId::try_new(Exchange::Nse, sym).unwrap(),
        price: Price::try_new(Decimal::from(ltp)).unwrap(),
        volume: Quantity::ZERO,
        exchange_ts: DateTime::from_timestamp(1_700_000_000 + ex_secs, 0).unwrap(),
        receive_ts: DateTime::from_timestamp(1_700_000_000 + rx_secs, 0).unwrap(),
    }
}

#[tokio::test]
async fn drain_coalesced_retains_unsent_ticks_on_partial_backpressure() {
    let (buf, mut rx) = CoalescingTickBuffer::new(2);
    // Fill channel (2) + overflow pending (2: C, D)
    buf.send(tick("A", 10, 1, 1)).await.unwrap();
    buf.send(tick("B", 20, 1, 1)).await.unwrap();
    buf.send(tick("C", 30, 1, 1)).await.unwrap();
    buf.send(tick("D", 40, 1, 1)).await.unwrap();
    assert_eq!(buf.pending_len().await, 2);

    // Free only 1 slot in channel; drain_coalesced must move C and retain D.
    let first = rx.recv().await.unwrap();
    assert_eq!(first.instrument().symbol(), "A");

    let moved = buf.drain_coalesced().await.unwrap();
    assert_eq!(moved, 1);
    assert_eq!(buf.pending_len().await, 1);

    let second = rx.recv().await.unwrap();
    let third = rx.recv().await.unwrap();
    assert_eq!(second.instrument().symbol(), "B");
    assert_eq!(third.instrument().symbol(), "C");

    let moved2 = buf.drain_coalesced().await.unwrap();
    assert_eq!(moved2, 1);
    assert_eq!(buf.pending_len().await, 0);
    let fourth = rx.recv().await.unwrap();
    assert_eq!(fourth.instrument().symbol(), "D");
}

#[tokio::test]
async fn monotonicity_uses_exchange_ts_not_receive_ts_and_counts_drops() {
    let (buf, mut rx) =
        CoalescingTickBuffer::with_policy(4, 16, BackpressurePolicy::CoalesceLatest);
    // Even if receive_ts advances, older exchange_ts must be rejected!
    assert_eq!(
        buf.send_and_count_drops(tick("INFY", 1500, 100, 1))
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        buf.send_and_count_drops(tick("INFY", 1400, 90, 50))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        buf.send_and_count_drops(tick("INFY", 1510, 105, 60))
            .await
            .unwrap(),
        0
    );

    let stats = buf.stats().await;
    assert_eq!(stats.dropped_out_of_order, 1);

    let t1 = rx.recv().await.unwrap();
    let t2 = rx.recv().await.unwrap();
    assert_eq!(t1.last_price().unwrap().value(), Decimal::from(1500));
    assert_eq!(t2.last_price().unwrap().value(), Decimal::from(1510));
}

proptest! {
    #[test]
    fn coalescing_buffer_never_loses_latest_single_instrument_update(
        count in 2usize..40,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let (buf, mut rx) = CoalescingTickBuffer::new(1);
            for i in 1..=count {
                buf.send(tick("RELIANCE", (i * 10) as u64, i as i64, i as i64)).await.unwrap();
            }
            let mut received = Vec::new();
            while let Ok(t) = rx.try_recv() {
                received.push(t);
                let _ = buf.drain_coalesced().await;
            }
            prop_assert!(!received.is_empty());
            let last = received.last().unwrap();
            prop_assert_eq!(
                last.last_price().unwrap().value(),
                Decimal::from((count * 10) as u64)
            );
            prop_assert_eq!(buf.pending_len().await, 0);
            Ok(())
        })?;
    }
}
