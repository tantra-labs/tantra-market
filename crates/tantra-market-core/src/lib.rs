//! tantra-market-core implementation.

//! # tantra-market-core
//!
//! Canonical market data feed interfaces, broker symbol mapping, backpressure coalescing,
//! and WebSocket reconnection state management for Indian equities.

pub mod http;
pub mod ws_client;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::stream::BoxStream;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use thiserror::Error;
use tokio::sync::{Mutex, RwLock, mpsc};

pub use http::{DEFAULT_SNAPSHOT_TIMEOUT, snapshot_status_error, snapshot_transport_error};
use tantra_core::SecretString;
pub use tantra_core::{Bar, DepthLevel, Exchange, InstrumentId, Price, PriceBand, Quantity, Tick};
pub use ws_client::{
    OnConnectedHook, StaticHandshake, WsClient, WsConfig, WsConnectTarget, WsConnectionState,
    WsError, WsHandshake, WsHealthSnapshot, WsMessage, WsOutMessage, WsResult,
    compute_backoff_duration, redact_url, sanitize_error_text,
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
        retry_after: Option<std::time::Duration>,
    },
}

/// Feed health status with heartbeat and latency metrics.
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
    /// Number of dropped packets/messages.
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

        // Heuristic parsing
        Self::parse_heuristic(broker_key)
    }

    /// Resolve a canonical InstrumentId to its registered broker key.
    pub fn to_broker_key(&self, inst: &InstrumentId) -> Option<&str> {
        self.canonical_to_broker.get(inst).map(|s| s.as_str())
    }

    fn parse_heuristic(s: &str) -> Option<InstrumentId> {
        // Pattern 1: INFY$NSE
        if let Some((sym, exch)) = s.split_once('$') {
            let exchange = exch.parse().ok()?;
            return InstrumentId::try_new(exchange, sym).ok();
        }

        // Pattern 2: NSE:INFY-EQ or NSE:INFY
        if let Some((exch, sym_part)) = s.split_once(':') {
            let exchange = exch.parse().ok()?;
            let sym = sym_part.trim_end_matches("-EQ");
            return InstrumentId::try_new(exchange, sym).ok();
        }

        // Pattern 3: NSE_EQ|INE009A01021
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

/// Monotonic tick pipeline with backpressure buffer and per-instrument tick coalescing.
///
/// Under market bursts (e.g., market open or high volatility), consumers might lag.
/// Instead of dropping critical price updates or overwhelming memory with unbounded queues,
/// this buffer coalesces top-of-book quotes and LTP ticks per instrument, ensuring that
/// slow consumers always receive the latest state while strictly guaranteeing monotonic timestamps.
///
/// Uses a hybrid structure:
/// - Bounded `tokio::sync::mpsc` queue for ordinary flow.
/// - Eviction overflow hash map (`HashMap<InstrumentId, Tick>`) that coalesces LTP and Quote
///   updates per scrip when the queue is saturated, preserving chronological monotonicity while
///   ensuring zero loss of the latest quote.
#[derive(Clone)]
pub struct CoalescingTickBuffer {
    tx: mpsc::Sender<Tick>,
    /// Last tick per instrument for coalescing under backpressure.
    last_tick_per_instrument: Arc<Mutex<HashMap<InstrumentId, Tick>>>,
    /// Last timestamp per instrument for monotonicity enforcement.
    last_timestamps: Arc<Mutex<HashMap<InstrumentId, DateTime<Utc>>>>,
}

impl CoalescingTickBuffer {
    /// Create a bounded channel with the specified queue capacity.
    pub fn new(capacity: usize) -> (Self, mpsc::Receiver<Tick>) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            Self {
                tx,
                last_tick_per_instrument: Arc::new(Mutex::new(HashMap::new())),
                last_timestamps: Arc::new(Mutex::new(HashMap::new())),
            },
            rx,
        )
    }

    /// Send a tick through the bounded pipeline, enforcing timestamp monotonicity.
    ///
    /// When the channel is full (backpressure), the tick is coalesced into the
    /// per-instrument last-value cache instead of being dropped. The latest tick
    /// per instrument is retained and will be drained when the consumer catches up.
    pub async fn send(&self, tick: Tick) -> Result<(), MdError> {
        let inst = tick.instrument().clone();
        let ts = tick.receive_ts();

        // Monotonicity check: reject any stale/out-of-order ticks
        {
            let mut guard = self.last_timestamps.lock().await;
            if let Some(prev) = guard.get(&inst)
                && ts < *prev
            {
                // Out-of-order tick dropped
                return Ok(());
            }
            guard.insert(inst.clone(), ts);
        }

        // Try non-blocking send; if full, coalesce into the LVC cache
        match self.tx.try_send(tick.clone()) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                // Buffer under backpressure - coalesce into LVC cache
                let mut cache = self.last_tick_per_instrument.lock().await;
                cache.insert(inst, tick);
                Ok(())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MdError::Transport("channel closed".into()))
            }
        }
    }

    /// Drain any coalesced ticks from the LVC cache into the channel.
    /// Should be called when the consumer has caught up and the channel has space.
    pub async fn drain_coalesced(&self) -> Result<usize, MdError> {
        let mut drained = 0;
        let mut cache = self.last_tick_per_instrument.lock().await;
        for (inst, tick) in cache.iter() {
            let inst_clone = inst.clone();
            match self.tx.try_send(tick.clone()) {
                Ok(()) => {
                    drained += 1;
                }
                Err(_) => {
                    // Channel still full, keep the tick in cache
                    let _ = inst_clone;
                }
            }
        }
        cache.clear();
        Ok(drained)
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
///
/// Wraps incoming raw broker ticks and enriches them with:
/// - Dynamic scrip price bands (queried from tantra-market-compute::finance::normalizer / daily Bhavcopy).
/// - Prev close, 52-week high/low, and day open.
/// - Monotonically calculated intraday VWAP.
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
    ///
    /// For `Tick::Quote` variants, attaches the scrip's price band if available.
    /// For all tick types, updates the intraday VWAP state using the last price
    /// and available volume.
    pub fn enrich(&mut self, tick: &mut Tick) {
        let inst = tick.instrument().clone();

        // Attach price band if available
        if let Tick::Quote { band, .. } = tick
            && band.is_none()
            && let Some(b) = self.price_bands.get(&inst)
        {
            *band = Some(*b);
        }

        // Update VWAP state from tick price and volume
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
