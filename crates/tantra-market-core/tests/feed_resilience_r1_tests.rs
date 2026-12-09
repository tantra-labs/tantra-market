//! Tests for Plan `0006` R1/R5 primitives: [`FeedShardConfig`], [`partition_subscriptions`],
//! [`FailoverFeed`], [`ReplayFeed`], [`FeedEvent`], [`FeedCancellation`], and [`FixedFeedClock`].

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::DateTime;
use futures::StreamExt;
use futures::stream::BoxStream;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, Quantity, Tick};
use tantra_market_core::{
    FailoverFeed, FeedCancellation, FeedClock, FeedEvent, FeedHealth, FeedShardConfig,
    FixedFeedClock, MarketDataFeed, MdError, Mode, ReplayFeed, Subscription,
    partition_subscriptions,
};

fn make_tick(sym: &str, ltp: u64, secs: i64) -> Tick {
    let ts = DateTime::from_timestamp(1_700_000_000 + secs, 0).unwrap();
    Tick::Ltp {
        instrument: InstrumentId::try_new(Exchange::Nse, sym).unwrap(),
        price: Price::try_new(Decimal::from(ltp)).unwrap(),
        volume: Quantity::ZERO,
        exchange_ts: ts,
        receive_ts: ts,
    }
}

#[derive(Debug)]
struct FailingFeed {
    name: &'static str,
    connected: AtomicBool,
}

#[async_trait]
impl MarketDataFeed for FailingFeed {
    fn name(&self) -> &str {
        self.name
    }

    async fn subscribe(
        &self,
        _subs: Vec<Subscription>,
    ) -> Result<BoxStream<'static, Tick>, MdError> {
        Err(MdError::Transport("primary down".into()))
    }

    async fn unsubscribe(&self, _instruments: &[InstrumentId]) -> Result<(), MdError> {
        Ok(())
    }

    async fn fetch_snapshot(&self, _instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError> {
        Err(MdError::Transport("primary snapshot failed".into()))
    }

    fn feed_health(&self) -> FeedHealth {
        FeedHealth {
            name: self.name.to_string(),
            connected: self.connected.load(Ordering::Relaxed),
            last_heartbeat: None,
            rtt_ms: None,
            last_tick_age: None,
            dropped_count: 0,
            reconnect_count: 0,
        }
    }
}

#[test]
fn shard_partitioning_deduplicates_and_enforces_socket_caps() {
    let cfg = FeedShardConfig {
        max_per_socket: 2,
        max_sockets: 2,
    };
    let subs: Vec<Subscription> = ["A", "B", "A", "C", "D"]
        .into_iter()
        .map(|s| Subscription::new(InstrumentId::try_new(Exchange::Nse, s).unwrap(), Mode::Ltp))
        .collect();
    let shards = partition_subscriptions(&subs, &cfg).expect("4 unique fit in 2x2");
    assert_eq!(shards.len(), 2);
    assert_eq!(shards[0].len(), 2);
    assert_eq!(shards[1].len(), 2);

    let too_many: Vec<Subscription> = ["A", "B", "C", "D", "E"]
        .into_iter()
        .map(|s| Subscription::new(InstrumentId::try_new(Exchange::Nse, s).unwrap(), Mode::Ltp))
        .collect();
    assert!(matches!(
        partition_subscriptions(&too_many, &cfg),
        Err(MdError::SubscriptionFailed(_))
    ));
}

#[tokio::test]
async fn failover_feed_switches_to_secondary_when_primary_errors() {
    let primary = Arc::new(FailingFeed {
        name: "primary",
        connected: AtomicBool::new(false),
    });
    let secondary = Arc::new(ReplayFeed::new(
        "secondary",
        vec![make_tick("INFY", 1520, 10), make_tick("TCS", 3900, 11)],
    ));
    let arbiter = FailoverFeed::new(primary, secondary);
    assert_eq!(arbiter.active_index(), 1); // auto-detected unhealthy primary

    let mut stream = arbiter
        .subscribe(vec![Subscription::new(
            InstrumentId::try_new(Exchange::Nse, "INFY").unwrap(),
            Mode::Ltp,
        )])
        .await
        .expect("failover succeeds");
    let t = stream.next().await.unwrap();
    assert_eq!(t.instrument().symbol(), "INFY");
    assert_eq!(arbiter.name(), "secondary");

    let snap = arbiter
        .fetch_snapshot(&[InstrumentId::try_new(Exchange::Nse, "TCS").unwrap()])
        .await
        .unwrap();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].last_price().unwrap().value(), Decimal::from(3900));
}

#[tokio::test]
async fn replay_feed_event_stream_emits_monotonic_sequence_numbers() {
    let feed = ReplayFeed::new(
        "replay",
        vec![make_tick("INFY", 1500, 1), make_tick("INFY", 1505, 2)],
    );
    let mut filter = HashSet::new();
    filter.insert(InstrumentId::try_new(Exchange::Nse, "INFY").unwrap());
    let events: Vec<FeedEvent> = feed.event_stream(Some(&filter)).collect().await;
    assert_eq!(events.len(), 2);
    match (&events[0], &events[1]) {
        (FeedEvent::Tick { seq: s1, .. }, FeedEvent::Tick { seq: s2, .. }) => {
            assert!(s2 > s1);
        }
        other => panic!("unexpected events: {other:?}"),
    }
}

#[tokio::test]
async fn feed_cancellation_and_fixed_clock_behave_deterministically() {
    let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let clock = FixedFeedClock::new(t0);
    assert_eq!(clock.now(), t0);
    clock.advance(Duration::from_secs(5));
    assert_eq!(clock.now(), t0 + chrono::Duration::seconds(5));

    let cancel = FeedCancellation::new();
    let clone = cancel.clone();
    assert!(!cancel.is_cancelled());
    let h = tokio::spawn(async move {
        clone.cancelled().await;
        true
    });
    cancel.cancel();
    assert!(cancel.is_cancelled());
    assert!(h.await.unwrap());
}
