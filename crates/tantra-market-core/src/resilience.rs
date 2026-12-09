//! Feed rate-limiting, fan-out coalescing, failover, replay, and socket-sharding
//! primitives (Plan `0006` R1/R5 & Gaps `0012`, `0021`, `0023`).

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::stream::BoxStream;
use tantra_core::{InstrumentId, Tick};
use tantra_market_compute::coalesce::BackpressurePolicy;
use tokio::sync::{Mutex, RwLock};
use tokio::time::Instant;

use crate::{CoalescingTickBuffer, FeedHealth, MarketDataFeed, MdError, Subscription};

/// Default per-subscriber bounded channel capacity before coalescing kicks in.
pub const DEFAULT_SUBSCRIBER_CHANNEL_CAPACITY: usize = 2_048;

/// Default maximum instruments tracked in each subscriber's bounded coalescer.
pub const DEFAULT_SUBSCRIBER_MAX_INSTRUMENTS: usize = 10_000;

/// Monotonic sequence number attached to canonical [`FeedEvent`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FeedSequence(pub u64);

/// Lock-free generator for monotonically increasing [`FeedSequence`] numbers.
#[derive(Debug, Default)]
pub struct SequenceCounter {
    next: AtomicU64,
}

impl SequenceCounter {
    /// Creates a counter starting at sequence `1`.
    pub fn new() -> Self {
        Self {
            next: AtomicU64::new(1),
        }
    }

    /// Allocates and returns the next sequence number.
    pub fn next_seq(&self) -> FeedSequence {
        FeedSequence(self.next.fetch_add(1, Ordering::Relaxed))
    }
}

/// Canonical event envelope surfaced by multiplexed or replay feeds (`Plan 0006` R1).
#[derive(Debug, Clone, PartialEq)]
pub enum FeedEvent {
    /// A normalized canonical tick.
    Tick {
        /// Monotonic per-feed event sequence number.
        seq: FeedSequence,
        /// The market-data tick.
        tick: Tick,
    },
    /// Explicit discontinuity / missed-window notice recorded on reconnect or stall.
    Gap {
        /// Monotonic per-feed event sequence number.
        seq: FeedSequence,
        /// Feed or adapter name that experienced the gap.
        source: String,
        /// Start of the suspected missed window.
        missed_from: DateTime<Utc>,
        /// End of the suspected missed window.
        missed_to: DateTime<Utc>,
        /// Human-readable cause (never contains credentials).
        reason: String,
    },
    /// Periodic or state-change health snapshot.
    Health {
        /// Monotonic per-feed event sequence number.
        seq: FeedSequence,
        /// Current feed health metrics.
        health: FeedHealth,
    },
}

/// Subscription sharding limits per broker WebSocket connection (`Plan 0006` R1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeedShardConfig {
    /// Maximum instruments permitted on a single broker WebSocket socket.
    pub max_per_socket: usize,
    /// Maximum concurrent sockets permitted under one API key / session.
    pub max_sockets: usize,
}

impl FeedShardConfig {
    /// Zerodha Kite Connect 3 limit: up to 3,000 tokens per socket × 3 sockets per API key.
    #[must_use]
    pub const fn for_zerodha() -> Self {
        Self {
            max_per_socket: 3_000,
            max_sockets: 3,
        }
    }

    /// DhanHQ v2 limit: up to 5,000 instruments per socket (chunked 100 per subscribe message).
    #[must_use]
    pub const fn for_dhan() -> Self {
        Self {
            max_per_socket: 5_000,
            max_sockets: 5,
        }
    }

    /// Maximum total unique instruments representable across all shards.
    #[must_use]
    pub const fn total_capacity(&self) -> usize {
        self.max_per_socket.saturating_mul(self.max_sockets)
    }
}

/// Deduplicates and partitions `subs` across sockets honoring `config` limits.
pub fn partition_subscriptions(
    subs: &[Subscription],
    config: &FeedShardConfig,
) -> Result<Vec<Vec<Subscription>>, MdError> {
    if config.max_per_socket == 0 || config.max_sockets == 0 {
        return Err(MdError::SubscriptionFailed(
            "shard config max_per_socket and max_sockets must be positive".into(),
        ));
    }

    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(subs.len());
    for sub in subs {
        if seen.insert(sub.instrument.clone()) {
            unique.push(sub.clone());
        }
    }

    if unique.is_empty() {
        return Ok(Vec::new());
    }

    let total_cap = config.total_capacity();
    if unique.len() > total_cap {
        return Err(MdError::SubscriptionFailed(format!(
            "requested {} unique instruments exceeds shard capacity {} ({} sockets × {} per socket)",
            unique.len(),
            total_cap,
            config.max_sockets,
            config.max_per_socket,
        )));
    }

    Ok(unique
        .chunks(config.max_per_socket)
        .map(|chunk| chunk.to_vec())
        .collect())
}

/// Async token-bucket rate limiter for broker REST snapshot endpoints (`gap 0021`).
///
/// Uses [`tokio::time::Instant`] and [`tokio::time::sleep_until`] so paused-time
/// tokio tests execute deterministically with zero real wall-clock waiting.
#[derive(Debug)]
pub struct QuoteRateLimiter {
    interval: Duration,
    burst: usize,
    state: Mutex<LimiterState>,
}

#[derive(Debug)]
struct LimiterState {
    tokens: usize,
    last_refill: Instant,
}

impl QuoteRateLimiter {
    /// Construct a rate limiter emitting at most `rps` permits per second with
    /// initial/max burst capacity `burst`.
    pub fn custom(rps: u32, burst: usize) -> Self {
        let rps = rps.max(1);
        let burst = burst.max(1);
        let interval = Duration::from_secs(1) / rps;
        Self {
            interval,
            burst,
            state: Mutex::new(LimiterState {
                tokens: burst,
                last_refill: Instant::now(),
            }),
        }
    }

    /// Zerodha Kite Connect REST quote rate limit (`1 req/s`, burst `1`).
    pub fn for_zerodha() -> Self {
        Self::custom(1, 1)
    }

    /// DhanHQ v2 REST market-quote rate limit (`1 req/s`, burst `1`).
    pub fn for_dhan() -> Self {
        Self::custom(1, 1)
    }

    /// Configured replenishment interval per permit.
    pub const fn interval(&self) -> Duration {
        self.interval
    }

    /// Acquires one REST request permit, awaiting cleanly when the bucket is empty.
    pub async fn acquire(&self) {
        loop {
            let sleep_until = {
                let mut st = self.state.lock().await;
                let now = Instant::now();
                let elapsed = now.saturating_duration_since(st.last_refill);
                if elapsed >= self.interval {
                    let nanos_per = self.interval.as_nanos().max(1);
                    let added_u128 = elapsed.as_nanos() / nanos_per;
                    let added = usize::try_from(added_u128).unwrap_or(usize::MAX);
                    if added > 0 {
                        st.tokens = (st.tokens.saturating_add(added)).min(self.burst);
                        let advance_ns = added_u128.saturating_mul(nanos_per);
                        let advance =
                            Duration::from_nanos(u64::try_from(advance_ns).unwrap_or(u64::MAX));
                        st.last_refill += advance;
                    }
                }
                if st.tokens > 0 {
                    st.tokens -= 1;
                    return;
                }
                st.last_refill + self.interval
            };
            tokio::time::sleep_until(sleep_until).await;
        }
    }
}

/// Per-subscriber bounded coalescing fan-out registry (`gap 0012`).
///
/// Each active subscriber owns an isolated [`CoalescingTickBuffer`] so a slow
/// consumer coalesces updates in its own LVC without stalling or dropping ticks
/// for sibling subscribers. Disconnected receivers are pruned automatically.
#[derive(Debug)]
pub struct FanoutSubscribers {
    next_id: AtomicU64,
    channel_capacity: usize,
    max_instruments: usize,
    policy: BackpressurePolicy,
    subscribers: Mutex<Vec<(u64, CoalescingTickBuffer)>>,
    dropped_count: AtomicU64,
}

impl Default for FanoutSubscribers {
    fn default() -> Self {
        Self::new(
            DEFAULT_SUBSCRIBER_CHANNEL_CAPACITY,
            DEFAULT_SUBSCRIBER_MAX_INSTRUMENTS,
            BackpressurePolicy::CoalesceLatest,
        )
    }
}

impl FanoutSubscribers {
    /// Create a bounded fan-out registry with explicit per-subscriber queue capacity,
    /// maximum tracked instruments, and overflow policy.
    pub fn new(
        channel_capacity: usize,
        max_instruments: usize,
        policy: BackpressurePolicy,
    ) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            channel_capacity: channel_capacity.max(1),
            max_instruments: max_instruments.max(1),
            policy,
            subscribers: Mutex::new(Vec::new()),
            dropped_count: AtomicU64::new(0),
        }
    }

    /// Registers a new subscriber and returns a live [`BoxStream`] backed by an
    /// isolated [`CoalescingTickBuffer`].
    pub async fn subscribe(&self) -> BoxStream<'static, Tick> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (buf, rx) = CoalescingTickBuffer::with_policy(
            self.channel_capacity,
            self.max_instruments,
            self.policy,
        );
        self.subscribers.lock().await.push((id, buf.clone()));
        Box::pin(futures::stream::unfold(
            (rx, buf),
            |(mut rx, buf)| async move {
                let tick = rx.recv().await?;
                let _ = buf.drain_coalesced().await;
                Some((tick, (rx, buf)))
            },
        ))
    }

    /// Number of currently registered subscribers.
    pub async fn subscriber_count(&self) -> usize {
        self.subscribers.lock().await.len()
    }

    /// Cumulative ticks dropped or superseded by coalescing across all subscribers
    /// (out-of-order, backpressure, and LVC overwrites).
    pub fn dropped_count(&self) -> u64 {
        self.dropped_count.load(Ordering::Relaxed)
    }

    /// Increments the drop counter (e.g. for undecodable broker frames).
    pub fn record_drop(&self, count: u64) {
        if count > 0 {
            self.dropped_count.fetch_add(count, Ordering::Relaxed);
        }
    }

    /// Fans out `tick` to every active subscriber, pruning closed streams and
    /// accumulating per-subscriber out-of-order / backpressure / coalescing counts.
    pub async fn publish(&self, tick: Tick) {
        let entries = {
            let guard = self.subscribers.lock().await;
            guard.clone()
        };
        if entries.is_empty() {
            return;
        }
        let mut closed_ids = Vec::new();
        for (id, buf) in entries {
            match buf.send_and_count_superseded(tick.clone()).await {
                Ok(delta) => {
                    if delta > 0 {
                        self.dropped_count.fetch_add(delta, Ordering::Relaxed);
                    }
                }
                Err(_) => {
                    closed_ids.push(id);
                }
            }
        }
        if !closed_ids.is_empty() {
            let mut guard = self.subscribers.lock().await;
            guard.retain(|(id, _)| !closed_ids.contains(id));
        }
    }
}

/// Primary/secondary [`MarketDataFeed`] arbiter failing over automatically when the
/// primary feed becomes disconnected or errors (`Plan 0006` R1).
pub struct FailoverFeed {
    primary: Arc<dyn MarketDataFeed>,
    secondary: Arc<dyn MarketDataFeed>,
    /// `0` = primary active, `1` = secondary active.
    active_idx: AtomicUsize,
}

impl std::fmt::Debug for FailoverFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FailoverFeed")
            .field("primary", &self.primary.name())
            .field("secondary", &self.secondary.name())
            .field("active_idx", &self.active_idx.load(Ordering::Acquire))
            .finish()
    }
}

impl FailoverFeed {
    /// Construct a failover arbiter over `primary` and `secondary`.
    pub fn new(primary: Arc<dyn MarketDataFeed>, secondary: Arc<dyn MarketDataFeed>) -> Self {
        Self {
            primary,
            secondary,
            active_idx: AtomicUsize::new(0),
        }
    }

    /// Returns `0` when primary is currently selected, `1` when secondary is selected.
    pub fn active_index(&self) -> usize {
        self.current_pair().0
    }

    /// Force selection of either primary (`0`) or secondary (`1`).
    pub fn select(&self, idx: usize) {
        self.active_idx.store(idx.min(1), Ordering::Release);
    }

    fn current_pair(&self) -> (usize, &Arc<dyn MarketDataFeed>, &Arc<dyn MarketDataFeed>) {
        if self.active_idx.load(Ordering::Acquire) == 0 {
            if self.primary.feed_health().connected || !self.secondary.feed_health().connected {
                (0, &self.primary, &self.secondary)
            } else {
                self.active_idx.store(1, Ordering::Release);
                (1, &self.secondary, &self.primary)
            }
        } else {
            (1, &self.secondary, &self.primary)
        }
    }
}

#[async_trait]
impl MarketDataFeed for FailoverFeed {
    fn name(&self) -> &str {
        self.current_pair().1.name()
    }

    async fn subscribe(
        &self,
        subs: Vec<Subscription>,
    ) -> Result<BoxStream<'static, Tick>, MdError> {
        let (first_idx, first, second) = self.current_pair();
        match first.subscribe(subs.clone()).await {
            Ok(stream) => Ok(stream),
            Err(first_err) => {
                let fallback_idx = 1 - first_idx;
                match second.subscribe(subs).await {
                    Ok(stream) => {
                        self.active_idx.store(fallback_idx, Ordering::Release);
                        Ok(stream)
                    }
                    Err(_) => Err(first_err),
                }
            }
        }
    }

    async fn unsubscribe(&self, instruments: &[InstrumentId]) -> Result<(), MdError> {
        let (_, current, _) = self.current_pair();
        current.unsubscribe(instruments).await
    }

    async fn fetch_snapshot(&self, instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError> {
        let (first_idx, first, second) = self.current_pair();
        match first.fetch_snapshot(instruments).await {
            Ok(ticks) => Ok(ticks),
            Err(first_err) => {
                let fallback_idx = 1 - first_idx;
                match second.fetch_snapshot(instruments).await {
                    Ok(ticks) => {
                        self.active_idx.store(fallback_idx, Ordering::Release);
                        Ok(ticks)
                    }
                    Err(_) => Err(first_err),
                }
            }
        }
    }

    fn feed_health(&self) -> FeedHealth {
        let (_, current, _) = self.current_pair();
        current.feed_health()
    }
}

/// Deterministic in-memory replay [`MarketDataFeed`] for backtests, integration tests,
/// and crash-recovery verification without live broker sockets (`Plan 0006` R1).
#[derive(Debug)]
pub struct ReplayFeed {
    name: String,
    ticks: Vec<Tick>,
    step_delay: Option<Duration>,
    subscribed: Arc<RwLock<HashSet<InstrumentId>>>,
    seq: SequenceCounter,
}

impl ReplayFeed {
    /// Create a replay feed yielding `ticks` in chronological order.
    pub fn new(name: impl Into<String>, ticks: Vec<Tick>) -> Self {
        Self {
            name: name.into(),
            ticks,
            step_delay: None,
            subscribed: Arc::new(RwLock::new(HashSet::new())),
            seq: SequenceCounter::new(),
        }
    }

    /// Optional virtual delay between yielded ticks (safe under paused tokio time).
    #[must_use]
    pub fn with_step_delay(mut self, delay: Duration) -> Self {
        self.step_delay = Some(delay);
        self
    }

    /// Returns a sequenced [`FeedEvent`] stream emitting [`FeedEvent::Tick`] items.
    pub fn event_stream(
        &self,
        filter: Option<&HashSet<InstrumentId>>,
    ) -> BoxStream<'static, FeedEvent> {
        let selected: Vec<Tick> = match filter {
            Some(set) => self
                .ticks
                .iter()
                .filter(|t| set.contains(t.instrument()))
                .cloned()
                .collect(),
            None => self.ticks.clone(),
        };
        let events: Vec<FeedEvent> = selected
            .into_iter()
            .map(|tick| FeedEvent::Tick {
                seq: self.seq.next_seq(),
                tick,
            })
            .collect();
        let delay = self.step_delay;
        let s: Pin<Box<dyn futures::Stream<Item = FeedEvent> + Send>> =
            Box::pin(futures::stream::iter(events).then(move |ev| async move {
                if let Some(d) = delay {
                    tokio::time::sleep(d).await;
                }
                ev
            }));
        s
    }
}

#[async_trait]
impl MarketDataFeed for ReplayFeed {
    fn name(&self) -> &str {
        &self.name
    }

    async fn subscribe(
        &self,
        subs: Vec<Subscription>,
    ) -> Result<BoxStream<'static, Tick>, MdError> {
        let mut filter = HashSet::new();
        {
            let mut guard = self.subscribed.write().await;
            for sub in subs {
                guard.insert(sub.instrument.clone());
                filter.insert(sub.instrument);
            }
        }
        let ticks: Vec<Tick> = self
            .ticks
            .iter()
            .filter(|t| filter.is_empty() || filter.contains(t.instrument()))
            .cloned()
            .collect();
        let delay = self.step_delay;
        Ok(Box::pin(futures::stream::iter(ticks).then(
            move |tick| async move {
                if let Some(d) = delay {
                    tokio::time::sleep(d).await;
                }
                tick
            },
        )))
    }

    async fn unsubscribe(&self, instruments: &[InstrumentId]) -> Result<(), MdError> {
        let mut guard = self.subscribed.write().await;
        for inst in instruments {
            guard.remove(inst);
        }
        Ok(())
    }

    async fn fetch_snapshot(&self, instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError> {
        let mut latest_by_inst: std::collections::HashMap<InstrumentId, Tick> =
            std::collections::HashMap::new();
        let filter: HashSet<&InstrumentId> = instruments.iter().collect();
        for tick in &self.ticks {
            if filter.is_empty() || filter.contains(tick.instrument()) {
                latest_by_inst.insert(tick.instrument().clone(), tick.clone());
            }
        }
        Ok(latest_by_inst.into_values().collect())
    }

    fn feed_health(&self) -> FeedHealth {
        FeedHealth {
            name: self.name.clone(),
            connected: true,
            last_heartbeat: None,
            rtt_ms: Some(0),
            last_tick_age: Some(Duration::ZERO),
            dropped_count: 0,
            reconnect_count: 0,
        }
    }
}
