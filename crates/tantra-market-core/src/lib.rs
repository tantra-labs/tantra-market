//! Canonical market data feed interfaces, broker symbol mapping, backpressure coalescing,
//! exact-Decimal wire decoders, rate limiting, and WebSocket reconnection state management
//! for Indian equities.

pub mod http;
pub mod resilience;
pub mod wire;
pub mod ws_client;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::stream::BoxStream;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{Mutex, RwLock, mpsc};

pub use http::{DEFAULT_SNAPSHOT_TIMEOUT, snapshot_status_error, snapshot_transport_error};
pub use resilience::{
    DEFAULT_SUBSCRIBER_CHANNEL_CAPACITY, DEFAULT_SUBSCRIBER_MAX_INSTRUMENTS, FailoverFeed,
    FanoutSubscribers, FeedEvent, FeedSequence, FeedShardConfig, QuoteRateLimiter, ReplayFeed,
    SequenceCounter, partition_subscriptions,
};
use tantra_core::SecretString;
pub use tantra_core::{Bar, DepthLevel, Exchange, InstrumentId, Price, PriceBand, Quantity, Tick};
pub use tantra_market_compute::coalesce::{
    BackpressurePolicy, CoalescingStats, CoalescingTickCore,
};
pub use ws_client::{
    FeedCancellation, FeedClock, FixedFeedClock, OnConnectedHook, StaticHandshake, SystemFeedClock,
    WsClient, WsConfig, WsConnectTarget, WsConnectionState, WsError, WsHandshake, WsHealthSnapshot,
    WsMessage, WsOutMessage, WsResult, compute_backoff_duration, redact_url, sanitize_error_text,
};

/// Dynamic access-token provider invoked on each (re)connection handshake and REST snapshot call.
#[async_trait]
pub trait TokenProvider: Send + Sync {
    /// Return the active access token for broker authentication.
    async fn access_token(&self) -> Result<SecretString, MdError>;
}

/// In-memory [`TokenProvider`] supporting live token rotation via [`Self::set_token`].
pub struct StaticTokenProvider {
    token: RwLock<SecretString>,
}

impl StaticTokenProvider {
    /// Construct a provider initialized with the given token.
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: RwLock::new(SecretString::new(token)),
        }
    }

    /// Replace the active access token for subsequent handshakes and REST snapshots.
    pub async fn set_token(&self, token: impl Into<String>) {
        let mut guard = self.token.write().await;
        *guard = SecretString::new(token);
    }
}

impl fmt::Debug for StaticTokenProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticTokenProvider")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

#[async_trait]
impl TokenProvider for StaticTokenProvider {
    async fn access_token(&self) -> Result<SecretString, MdError> {
        Ok(self.token.read().await.clone())
    }
}

/// Subscription depth/mode for market data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// Last Traded Price only (lightweight)
    Ltp,
    /// Best bid/ask quote with scrip price band
    Quote,
    /// Full market depth (typically top 5 levels in NSE/BSE)
    Full,
}

/// A market data subscription request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Subscription {
    /// Instrument to stream
    pub instrument: InstrumentId,
    /// Mode requested
    pub mode: Mode,
}

impl Subscription {
    /// Create a new subscription in specified mode.
    pub fn new(instrument: InstrumentId, mode: Mode) -> Self {
        Self { instrument, mode }
    }
}

/// Errors occurring in market data ingestion.
#[derive(Debug, Error)]
pub enum MdError {
    /// Broker authentication or session failure.
    #[error("market data auth failure: {0}")]
    Auth(String),

    /// Network or WebSocket transport error.
    #[error("market data transport error: {0}")]
    Transport(String),

    /// Broker wire or REST payload contained invalid/non-finite/unparsable data.
    #[error("market data decode error: {0}")]
    Decode(String),

    /// Subscription rejected by broker.
    #[error("subscription error: {0}")]
    SubscriptionFailed(String),

    /// Buffer full and non-coalesceable tick was dropped.
    #[error("backpressure drop: buffer capacity exceeded")]
    BackpressureDrop,

    /// Stream timeout.
    #[error("market data stream timeout")]
    Timeout,

    /// Broker REST API rate limit hit (HTTP 429).
    #[error("market data rate limited")]
    RateLimited {
        /// Server-suggested wait before retrying, when provided.
        retry_after: Option<Duration>,
    },
}

/// Feed health status with heartbeat, staleness, and latency metrics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedHealth {
    /// Provider name.
    pub name: String,
    /// Whether the feed is currently connected.
    pub connected: bool,
    /// Last heartbeat timestamp (if available).
    pub last_heartbeat: Option<DateTime<Utc>>,
    /// Round-trip latency in milliseconds (if measured).
    pub rtt_ms: Option<u64>,
    /// Elapsed wall-clock duration since the last incoming frame/tick was observed.
    pub last_tick_age: Option<Duration>,
    /// Number of dropped/out-of-order/undecodable packets/messages.
    pub dropped_count: u64,
    /// Number of reconnection attempts.
    pub reconnect_count: u64,
}

/// Core trait implemented by market data adapters (Zerodha WebSocket, Upstox Feed, Fyers Feed).
#[async_trait]
pub trait MarketDataFeed: Send + Sync {
    /// Feed provider name (e.g., "zerodha", "upstox", "fyers").
    fn name(&self) -> &str;

    /// Subscribe to a set of instruments and return a normalized stream of canonical [`Tick`]s.
    async fn subscribe(&self, subs: Vec<Subscription>)
    -> Result<BoxStream<'static, Tick>, MdError>;

    /// Unsubscribe from streaming market data.
    async fn unsubscribe(&self, instruments: &[InstrumentId]) -> Result<(), MdError>;

    /// Fetch a snapshot of current quotes for the given instruments via REST.
    /// Used for reconciliation after reconnection to bridge any missed ticks.
    async fn fetch_snapshot(&self, instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError>;

    /// Get current feed health status.
    fn feed_health(&self) -> FeedHealth;
}

/// Bidirectional symbol mapper translating between broker-specific tokens/tickers
/// and canonical [`InstrumentId`]s.
#[derive(Debug, Default, Clone)]
pub struct SymbolMapper {
    broker_to_canonical: HashMap<String, InstrumentId>,
    canonical_to_broker: HashMap<InstrumentId, String>,
}

impl SymbolMapper {
    /// Create an empty symbol mapper.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a mapping between a broker identifier and canonical instrument.
    pub fn register(&mut self, broker_key: impl Into<String>, canonical: InstrumentId) {
        let key = broker_key.into();
        self.canonical_to_broker
            .insert(canonical.clone(), key.clone());
        self.broker_to_canonical.insert(key, canonical);
    }

    /// Resolve a broker key or token into a canonical InstrumentId.
    ///
    /// If not registered in the dictionary, applies standard heuristic parsing for Indian brokers:
    /// - `NSE:INFY` -> Exchange::Nse, "INFY"
    /// - `NSE_EQ|INE009A01021` (Upstox) -> Exchange::Nse, "INE009A01021"
    /// - `INFY$NSE` -> Exchange::Nse, "INFY"
    /// - `NSE:INFY-EQ` (Fyers) -> Exchange::Nse, "INFY"
    pub fn to_canonical(&self, broker_key: &str) -> Option<InstrumentId> {
        if let Some(inst) = self.broker_to_canonical.get(broker_key) {
            return Some(inst.clone());
        }

        Self::parse_heuristic(broker_key)
    }

    /// Resolve a canonical InstrumentId to its registered broker key.
    pub fn to_broker_key(&self, inst: &InstrumentId) -> Option<&str> {
        self.canonical_to_broker.get(inst).map(|s| s.as_str())
    }

    fn parse_heuristic(s: &str) -> Option<InstrumentId> {
        if let Some((sym, exch)) = s.split_once('$') {
            let exchange = exch.parse().ok()?;
            return InstrumentId::try_new(exchange, sym).ok();
        }

        if let Some((exch, sym_part)) = s.split_once(':') {
            let exchange = exch.parse().ok()?;
            let sym = sym_part.trim_end_matches("-EQ");
            return InstrumentId::try_new(exchange, sym).ok();
        }

        if let Some((exch_part, token_or_sym)) = s.split_once('|') {
            let exch = exch_part.split('_').next()?;
            let exchange = exch.parse().ok()?;
            return InstrumentId::try_new(exchange, token_or_sym)
                .ok()
                .map(|id| id.with_token(token_or_sym.to_string()));
        }

        None
    }
}

/// Monotonic tick pipeline with bounded channel + per-instrument overflow coalescing.
///
/// Wraps [`CoalescingTickCore`] (per-instrument `exchange_ts` monotonicity, bounded
/// LRU instrument tracking, FIFO drain order retaining unsent ticks on `Full`).
#[derive(Debug, Clone)]
pub struct CoalescingTickBuffer {
    tx: mpsc::Sender<Tick>,
    capacity: usize,
    core: Arc<Mutex<CoalescingTickCore>>,
}

impl CoalescingTickBuffer {
    /// Create a bounded channel with `capacity` and default LVC overflow policy
    /// (`10_000` max instruments, [`BackpressurePolicy::CoalesceLatest`]).
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<Tick>) {
        Self::with_policy(
            capacity,
            DEFAULT_SUBSCRIBER_MAX_INSTRUMENTS,
            BackpressurePolicy::CoalesceLatest,
        )
    }

    /// Create a bounded channel with explicit `capacity`, `max_instruments`, and [`BackpressurePolicy`].
    pub fn with_policy(
        capacity: usize,
        max_instruments: usize,
        policy: BackpressurePolicy,
    ) -> (Self, mpsc::Receiver<Tick>) {
        let cap = capacity.max(1);
        let (tx, rx) = mpsc::channel(cap);
        (
            Self {
                tx,
                capacity: cap,
                core: Arc::new(Mutex::new(CoalescingTickCore::new(
                    max_instruments.max(1),
                    policy,
                ))),
            },
            rx,
        )
    }

    /// Bounded channel queue capacity.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Send a tick through the bounded pipeline, enforcing exchange-time monotonicity
    /// and coalescing on backpressure.
    pub async fn send(&self, tick: Tick) -> Result<(), MdError> {
        self.send_and_count_drops(tick).await.map(|_| ())
    }

    /// Like [`Self::send`], returning the number of drops (out-of-order or
    /// backpressure) triggered by this call.
    pub async fn send_and_count_drops(&self, tick: Tick) -> Result<u64, MdError> {
        self.send_inner(tick, false).await
    }

    /// Like [`Self::send_and_count_drops`], additionally counting slow-consumer LVC
    /// overwrites (`coalesced_overwrites`) so fan-out feeds surface lag drops in
    /// [`FeedHealth::dropped_count`].
    pub async fn send_and_count_superseded(&self, tick: Tick) -> Result<u64, MdError> {
        self.send_inner(tick, true).await
    }

    async fn send_inner(&self, tick: Tick, include_coalesced: bool) -> Result<u64, MdError> {
        let mut core = self.core.lock().await;
        let before_stats = core.stats();
        let before = if include_coalesced {
            before_stats.total_dropped() + before_stats.coalesced_overwrites
        } else {
            before_stats.total_dropped()
        };

        if !core.check_and_record_ts(&tick) {
            let after_stats = core.stats();
            let after = if include_coalesced {
                after_stats.total_dropped() + after_stats.coalesced_overwrites
            } else {
                after_stats.total_dropped()
            };
            return Ok(after.saturating_sub(before));
        }

        // Flush any already-buffered pending ticks first so newer ticks never overtake them.
        let tx = &self.tx;
        let mut closed = false;
        let _ = core.drain_with(|pending_tick| match tx.try_send(pending_tick.clone()) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                closed = true;
                Err(())
            }
        });
        if closed {
            core.record_backpressure_drop();
            return Err(MdError::Transport("channel closed".into()));
        }

        if core.has_pending(tick.instrument()) {
            core.enqueue_backpressure(tick);
        } else {
            match self.tx.try_send(tick) {
                Ok(()) => core.record_direct_send(),
                Err(mpsc::error::TrySendError::Full(rejected)) => {
                    core.enqueue_backpressure(rejected);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    core.record_backpressure_drop();
                    return Err(MdError::Transport("channel closed".into()));
                }
            }
        }

        let after_stats = core.stats();
        let after = if include_coalesced {
            after_stats.total_dropped() + after_stats.coalesced_overwrites
        } else {
            after_stats.total_dropped()
        };
        Ok(after.saturating_sub(before))
    }

    /// Drain pending coalesced ticks into the bounded channel, retaining any
    /// unsent ticks if downstream backpressure persists.
    pub async fn drain_coalesced(&self) -> Result<usize, MdError> {
        let mut core = self.core.lock().await;
        let tx = &self.tx;
        core.drain_with(|tick| match tx.try_send(tick.clone()) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MdError::Transport("channel closed".into()))
            }
        })
    }

    /// Snapshot of cumulative coalescing, drop, and drain statistics.
    pub async fn stats(&self) -> CoalescingStats {
        self.core.lock().await.stats()
    }

    /// Current number of pending instruments awaiting drain.
    pub async fn pending_len(&self) -> usize {
        self.core.lock().await.pending_len()
    }
}

/// Connection state tracking for WebSocket feeds with auto-resubscribe
/// and missed-tick snapshot reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionStatus {
    /// Connected and receiving live ticks.
    #[default]
    Connected,
    /// Disconnected from broker WebSocket.
    Disconnected { reason: String },
    /// Currently attempting reconnection.
    Reconnecting { attempt: u32 },
    /// Reconnected; reconciling missed ticks via REST snapshot.
    Reconciling,
}

/// Stateful manager maintaining active market data subscriptions across disconnects.
#[derive(Debug, Default)]
pub struct ReconnectionManager {
    status: Arc<RwLock<ConnectionStatus>>,
    active_subscriptions: Arc<Mutex<HashSet<Subscription>>>,
}

impl ReconnectionManager {
    /// Create a new reconnection manager.
    pub fn new() -> Self {
        Self {
            status: Arc::new(RwLock::new(ConnectionStatus::Connected)),
            active_subscriptions: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Record a successful subscription.
    pub async fn add_subscription(&self, sub: Subscription) {
        let mut lock = self.active_subscriptions.lock().await;
        lock.insert(sub);
    }

    /// Record unsubscription.
    pub async fn remove_subscription(&self, inst: &InstrumentId) {
        let mut lock = self.active_subscriptions.lock().await;
        lock.retain(|s| &s.instrument != inst);
    }

    /// Get all instruments that must be resubscribed upon reconnect.
    pub async fn get_resubscribe_list(&self) -> Vec<Subscription> {
        let lock = self.active_subscriptions.lock().await;
        lock.iter().cloned().collect()
    }

    /// Update connection status.
    pub async fn set_status(&self, status: ConnectionStatus) {
        let mut lock = self.status.write().await;
        *lock = status;
    }

    /// Query current connection status.
    pub async fn status(&self) -> ConnectionStatus {
        let lock = self.status.read().await;
        lock.clone()
    }
}

/// Scrip price band and microstructure enrichment for market data ticks.
#[derive(Debug, Clone, Default)]
pub struct MarketDataEnricher {
    /// Per-scrip price bands.
    price_bands: HashMap<InstrumentId, PriceBand>,
    /// Per-scrip previous close price.
    prev_close: HashMap<InstrumentId, Price>,
    /// Per-scrip VWAP state (cumulative price*volume and cumulative volume).
    vwap_state: HashMap<InstrumentId, (Price, Quantity)>,
}

impl MarketDataEnricher {
    /// Create a new enricher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the price band for a scrip.
    pub fn set_price_band(&mut self, instrument: InstrumentId, band: PriceBand) {
        self.price_bands.insert(instrument, band);
    }

    /// Set the previous close price for a scrip.
    pub fn set_prev_close(&mut self, instrument: InstrumentId, price: Price) {
        self.prev_close.insert(instrument, price);
    }

    /// Enrich a tick with price band and VWAP information.
    pub fn enrich(&mut self, tick: &mut Tick) {
        let inst = tick.instrument().clone();

        if let Tick::Quote { band, .. } = tick
            && band.is_none()
            && let Some(b) = self.price_bands.get(&inst)
        {
            *band = Some(*b);
        }

        let (price, volume) = match tick {
            Tick::Ltp { price, volume, .. } => (*price, *volume),
            Tick::Quote {
                bid, ask, bid_qty, ..
            } => {
                let mid = Price::try_new((bid.value() + ask.value()) / Decimal::from(2))
                    .unwrap_or(Price::ZERO);
                let vol = *bid_qty;
                (mid, vol)
            }
            Tick::Depth { last_price, .. } => {
                let p = match *last_price {
                    Some(p) => p,
                    None => Price::ZERO,
                };
                (p, Quantity::ZERO)
            }
        };

        if volume.value() > Decimal::ZERO {
            let state = self.vwap_state.entry(inst).or_default();
            state.0 =
                Price::try_new(state.0.value() + price.value() * volume.value()).unwrap_or(state.0);
            state.1 = Quantity::try_new(state.1.value() + volume.value()).unwrap_or(state.1);
        }
    }

    /// Get the current VWAP for a scrip, if any data has been seen.
    pub fn vwap(&self, instrument: &InstrumentId) -> Option<Price> {
        self.vwap_state.get(instrument).and_then(|(pv, v)| {
            if v.value() > Decimal::ZERO {
                Price::try_new(pv.value() / v.value()).ok()
            } else {
                None
            }
        })
    }
}
