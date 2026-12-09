//! Zerodha Kite Connect 3 WebSocket feed adapter (`tantra-market/docs/gaps/0003-broker-websocket-feed-stubs.md`).
//!
//! A real [`MarketDataFeed`] over Kite's binary ticker (`wss://ws.kite.trade?api_key=...&access_token=...`),
//! implemented from the official Kite Connect 3 WebSocket docs:
//!
//! - Requests are JSON (`{a: "subscribe"|"unsubscribe"|"mode", v: [...]}`); quotes arrive
//!   as little-endian binary messages framing one or more packets ([`protocol`]).
//! - The three stream modes map 1:1 to [`Mode`]: `Ltp` → 8-byte packets, `Quote` → 44-byte
//!   instrument (28-byte index) packets, `Full` → 184-byte instrument (32-byte index)
//!   packets with ten market-depth entries.
//! - Decoded packets are normalized to canonical [`Tick`]s: `ltp`/`quote` → `Tick::Ltp`,
//!   `full` → `Tick::Depth`. OI is carried by full packets but is not a canonical tick;
//!   wiring it into the OI snapshot store (`tantra-market/docs/gaps/0002`) is a documented
//!   follow-on.
//! - Reconnects refresh credentials dynamically via [`TokenProvider`], replay active
//!   subscriptions and stream modes from [`ReconnectionManager`], and invoke REST
//!   [`MarketDataFeed::fetch_snapshot`] reconciliation to fill missed ticks (rate-limited
//!   via [`QuoteRateLimiter`], single `Retry-After` retry on 429).
//!
//! # Zero-floats & timestamps note
//!
//! - Kite transmits binary wire prices as integer paise (`Decimal` divide by 100 for
//!   equity/derivatives, by 10⁷ for currency); negative prices surface as `MdError::Decode`.
//! - REST snapshot JSON bodies are parsed via `RawJsonValue` directly from number lexemes
//!   into exact `Decimal` without ever routing through `f64`, extracting broker timestamps
//!   (or HTTP `Date`, else `DateTime::UNIX_EPOCH`; never `Utc::now()`).

pub mod protocol;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::stream::BoxStream;
use protocol::{FeedPacket, Packet};
use rust_decimal::Decimal;
use tantra_core::{DepthLevel, Exchange, InstrumentId, Price, Quantity, Tick};
use tantra_market_core::wire::{RawJsonValue, parse_broker_timestamp};
use tantra_market_core::{
    BackpressurePolicy, ConnectionStatus, DEFAULT_SNAPSHOT_TIMEOUT, FanoutSubscribers,
    FeedCancellation, FeedClock, FeedHealth, FeedShardConfig, MarketDataFeed, MdError, Mode,
    QuoteRateLimiter, ReconnectionManager, StaticTokenProvider, Subscription, SymbolMapper,
    SystemFeedClock, TokenProvider, WsClient, WsConfig, WsConnectTarget, WsError, WsHandshake,
    WsResult, partition_subscriptions, snapshot_status_error, snapshot_transport_error,
};
use tokio::sync::{RwLock, mpsc};
use tracing::{debug, warn};

/// Bounded internal frame queue capacity between [`WsClient`] and decode task.
const DECODE_QUEUE_CAPACITY: usize = 16_384;

/// Maximum instruments sent in a single Kite REST `/quote/ltp` request.
const REST_SNAPSHOT_CHUNK: usize = 500;

/// The official Kite Connect 3 ticker WebSocket endpoint.
pub const DEFAULT_WS_URL: &str = "wss://ws.kite.trade";
/// The Kite REST quote base (used by [`KiteFeed::fetch_snapshot`]).
pub const REST_BASE: &str = "https://api.kite.trade";

/// Dynamic Kite Connect 3 [`WsHandshake`] building query auth on every (re)connect.
struct KiteHandshake {
    api_key: String,
    ws_base_url: String,
    token_provider: Arc<dyn TokenProvider>,
}

#[async_trait]
impl WsHandshake for KiteHandshake {
    async fn prepare(&self) -> WsResult<WsConnectTarget> {
        let access_token = self
            .token_provider
            .access_token()
            .await
            .map_err(|e| WsError::Connection(e.to_string()))?;
        let url = format!(
            "{}?api_key={}&access_token={}",
            self.ws_base_url,
            self.api_key,
            access_token.expose_secret()
        );
        Ok(WsConnectTarget::new(url))
    }
}

/// Kite feed adapter implementing the canonical [`MarketDataFeed`] trait.
pub struct KiteFeed {
    api_key: String,
    ws_base_url: String,
    rest_base_url: String,
    http: reqwest::Client,
    snapshot_timeout_ms: Arc<AtomicU64>,
    token_provider: Arc<dyn TokenProvider>,
    static_token: Option<Arc<StaticTokenProvider>>,
    clock: Arc<dyn FeedClock>,
    rate_limiter: Arc<QuoteRateLimiter>,
    ws_client: Arc<WsClient>,
    mapper: Arc<RwLock<SymbolMapper>>,
    reconnection: Arc<ReconnectionManager>,
    /// Wire token → stream mode, so the decode task can dispatch by packet length.
    modes: Arc<RwLock<HashMap<u32, Mode>>>,
    subscribers: Arc<FanoutSubscribers>,
    decode_cancel: Arc<tokio::sync::Mutex<FeedCancellation>>,
    decode_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl fmt::Debug for KiteFeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let health = self.ws_client.health_snapshot();
        f.debug_struct("KiteFeed")
            .field("api_key", &"[REDACTED]")
            .field(
                "ws_base_url",
                &tantra_market_core::redact_url(&self.ws_base_url),
            )
            .field(
                "rest_base_url",
                &tantra_market_core::redact_url(&self.rest_base_url),
            )
            .field("connected", &health.connected)
            .field("reconnect_count", &health.reconnect_count)
            .finish()
    }
}

impl Drop for KiteFeed {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.decode_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl KiteFeed {
    /// Creates a feed for a Kite `api_key`/`access_token` pair.
    pub fn new(api_key: impl Into<String>, access_token: impl Into<String>) -> Self {
        Self::with_url(api_key, access_token, DEFAULT_WS_URL)
    }

    /// Creates a feed for an explicit WebSocket URL (defaults to [`DEFAULT_WS_URL`]).
    pub fn with_url(
        api_key: impl Into<String>,
        access_token: impl Into<String>,
        ws_url: impl Into<String>,
    ) -> Self {
        Self::with_ws_config(api_key, access_token, ws_url, WsConfig::default())
    }

    /// Creates a feed with a mutable static token and custom [`WsConfig`].
    pub fn with_ws_config(
        api_key: impl Into<String>,
        access_token: impl Into<String>,
        ws_url: impl Into<String>,
        ws_config: WsConfig,
    ) -> Self {
        let static_provider = Arc::new(StaticTokenProvider::new(access_token));
        Self::build(
            api_key.into(),
            ws_url.into(),
            REST_BASE.to_string(),
            static_provider.clone(),
            Some(static_provider),
            ws_config,
        )
    }

    /// Creates a feed with explicit WebSocket and REST base URLs, a dynamic
    /// [`TokenProvider`], and custom [`WsConfig`].
    pub fn with_config(
        api_key: impl Into<String>,
        ws_url: impl Into<String>,
        rest_base_url: impl Into<String>,
        token_provider: Arc<dyn TokenProvider>,
        ws_config: WsConfig,
    ) -> Self {
        Self::build(
            api_key.into(),
            ws_url.into(),
            rest_base_url.into(),
            token_provider,
            None,
            ws_config,
        )
    }

    fn build(
        api_key: String,
        ws_base_url: String,
        rest_base_url: String,
        token_provider: Arc<dyn TokenProvider>,
        static_token: Option<Arc<StaticTokenProvider>>,
        ws_config: WsConfig,
    ) -> Self {
        let http = reqwest::Client::new();
        let snapshot_timeout_ms =
            Arc::new(AtomicU64::new(DEFAULT_SNAPSHOT_TIMEOUT.as_millis() as u64));
        let clock: Arc<dyn FeedClock> = Arc::new(SystemFeedClock);
        let rate_limiter = Arc::new(QuoteRateLimiter::for_zerodha());
        let handshake = Arc::new(KiteHandshake {
            api_key: api_key.clone(),
            ws_base_url: ws_base_url.clone(),
            token_provider: token_provider.clone(),
        });
        let ws_client =
            Arc::new(WsClient::from_handshake(handshake, ws_config).with_clock(clock.clone()));
        let mapper = Arc::new(RwLock::new(SymbolMapper::new()));
        let reconnection = Arc::new(ReconnectionManager::new());
        let modes = Arc::new(RwLock::new(HashMap::new()));
        let subscribers = Arc::new(FanoutSubscribers::default());

        let feed = Self {
            api_key,
            ws_base_url,
            rest_base_url,
            http,
            snapshot_timeout_ms,
            token_provider,
            static_token,
            clock,
            rate_limiter,
            ws_client,
            mapper,
            reconnection,
            modes,
            subscribers,
            decode_cancel: Arc::new(tokio::sync::Mutex::new(FeedCancellation::new())),
            decode_task: Arc::new(std::sync::Mutex::new(None)),
        };
        feed.refresh_on_connected_hook();
        feed
    }

    fn refresh_on_connected_hook(&self) {
        let weak_ws = Arc::downgrade(&self.ws_client);
        let hook_reconnection = self.reconnection.clone();
        let hook_mapper = self.mapper.clone();
        let hook_modes = self.modes.clone();
        let hook_subscribers = self.subscribers.clone();
        let hook_api_key = self.api_key.clone();
        let hook_rest_base = self.rest_base_url.clone();
        let hook_token_provider = self.token_provider.clone();
        let hook_http = self.http.clone();
        let hook_timeout = self.snapshot_timeout_ms.clone();
        let hook_clock = self.clock.clone();
        let hook_limiter = self.rate_limiter.clone();

        self.ws_client
            .set_on_connected(Arc::new(move |is_reconnect| {
                let weak_ws = weak_ws.clone();
                let reconnection = hook_reconnection.clone();
                let mapper = hook_mapper.clone();
                let modes = hook_modes.clone();
                let subscribers = hook_subscribers.clone();
                let api_key = hook_api_key.clone();
                let rest_base = hook_rest_base.clone();
                let token_provider = hook_token_provider.clone();
                let http = hook_http.clone();
                let timeout_ms = hook_timeout.clone();
                let clock = hook_clock.clone();
                let rate_limiter = hook_limiter.clone();

                Box::pin(async move {
                    let Some(ws) = weak_ws.upgrade() else {
                        return Ok(());
                    };
                    let subs = reconnection.get_resubscribe_list().await;
                    if subs.is_empty() {
                        reconnection.set_status(ConnectionStatus::Connected).await;
                        return Ok(());
                    }
                    if is_reconnect {
                        reconnection.set_status(ConnectionStatus::Reconciling).await;
                    }
                    send_kite_subscriptions(&ws, &mapper, &modes, &subs)
                        .await
                        .map_err(|e| WsError::Transport(e.to_string()))?;

                    if is_reconnect {
                        let mut seen = HashSet::new();
                        let instruments: Vec<InstrumentId> = subs
                            .iter()
                            .filter(|s| seen.insert(s.instrument.clone()))
                            .map(|s| s.instrument.clone())
                            .collect();
                        let timeout = Duration::from_millis(timeout_ms.load(Ordering::Relaxed));
                        let result = match fetch_kite_snapshot(
                            &http,
                            timeout,
                            &api_key,
                            &rest_base,
                            token_provider.as_ref(),
                            &mapper,
                            &instruments,
                            clock.as_ref(),
                            &rate_limiter,
                        )
                        .await
                        {
                            Err(MdError::RateLimited { retry_after }) => {
                                let wait = retry_after.unwrap_or_else(|| rate_limiter.interval());
                                tokio::time::sleep(wait).await;
                                fetch_kite_snapshot(
                                    &http,
                                    timeout,
                                    &api_key,
                                    &rest_base,
                                    token_provider.as_ref(),
                                    &mapper,
                                    &instruments,
                                    clock.as_ref(),
                                    &rate_limiter,
                                )
                                .await
                            }
                            other => other,
                        };

                        match result {
                            Ok(snapshot_ticks) => {
                                if !snapshot_ticks.is_empty() {
                                    ws.record_tick(clock.now());
                                }
                                for tick in snapshot_ticks {
                                    subscribers.publish(tick).await;
                                }
                            }
                            Err(e) => {
                                warn!("Kite reconnect snapshot gap-fill failed: {e}");
                            }
                        }
                    }

                    reconnection.set_status(ConnectionStatus::Connected).await;
                    Ok(())
                })
            }));
    }

    /// Override the per-request timeout for REST snapshot calls (default
    /// [`DEFAULT_SNAPSHOT_TIMEOUT`]); also applies to the reconnect gap-fill hook.
    pub fn with_snapshot_timeout(self, timeout: Duration) -> Self {
        self.snapshot_timeout_ms
            .store(timeout.as_millis() as u64, Ordering::Relaxed);
        self
    }

    /// Override the REST snapshot base URL.
    pub fn with_rest_url(mut self, rest_base_url: impl Into<String>) -> Self {
        self.rest_base_url = rest_base_url.into();
        self.refresh_on_connected_hook();
        self
    }

    /// Inject a custom [`FeedClock`] for deterministic receive timestamps and tick-age metrics.
    pub fn with_clock(mut self, clock: Arc<dyn FeedClock>) -> Self {
        self.ws_client.set_clock(clock.clone());
        self.clock = clock;
        self.refresh_on_connected_hook();
        self
    }

    /// Inject a custom [`QuoteRateLimiter`] for REST snapshot requests.
    pub fn with_rate_limiter(mut self, rate_limiter: Arc<QuoteRateLimiter>) -> Self {
        self.rate_limiter = rate_limiter;
        self.refresh_on_connected_hook();
        self
    }

    /// Configure per-subscriber queue capacity, max tracked instruments, and overflow policy.
    pub fn with_backpressure(
        mut self,
        channel_capacity: usize,
        max_instruments: usize,
        policy: BackpressurePolicy,
    ) -> Self {
        self.subscribers = Arc::new(FanoutSubscribers::new(
            channel_capacity,
            max_instruments,
            policy,
        ));
        self.refresh_on_connected_hook();
        self
    }

    /// Rotate the static access token used on the next reconnect handshake and snapshot call.
    pub async fn update_access_token(&self, new_token: impl Into<String>) {
        if let Some(static_provider) = &self.static_token {
            static_provider.set_token(new_token).await;
        }
    }

    /// Connects to the Kite ticker, awaits initial handshake, and spawns the bounded
    /// decode-and-fanout task.
    ///
    /// Call this before [`MarketDataFeed::subscribe`]. The underlying [`WsClient`] owns
    /// reconnection (exponential backoff with jitter, dead-connection timeout, dynamic token
    /// refresh) and triggers automatic subscription replay plus snapshot gap-fill via
    /// [`ReconnectionManager`].
    pub async fn connect(&self) -> Result<(), MdError> {
        {
            self.decode_cancel.lock().await.cancel();
        }
        if let Ok(mut guard) = self.decode_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }

        let cancel = {
            let fresh = FeedCancellation::new();
            *self.decode_cancel.lock().await = fresh.clone();
            fresh
        };

        let (msg_tx, mut msg_rx) = mpsc::channel(DECODE_QUEUE_CAPACITY);
        self.ws_client
            .connect_bounded(msg_tx)
            .await
            .map_err(|e| MdError::Auth(format!("Kite feed connect failed: {e}")))?;
        self.ws_client
            .wait_initial_connection()
            .await
            .map_err(|e| MdError::Transport(format!("Kite feed connect failed: {e}")))?;

        let subscribers = self.subscribers.clone();
        let mapper = self.mapper.clone();
        let modes = self.modes.clone();
        let ws_client = self.ws_client.clone();
        let clock = self.clock.clone();

        let handle = tokio::spawn(async move {
            loop {
                let maybe_msg = tokio::select! {
                    _ = cancel.cancelled() => break,
                    m = msg_rx.recv() => m,
                };
                let Some(message) = maybe_msg else {
                    break;
                };
                if message.is_binary {
                    match protocol::decode_message(&message.payload) {
                        Ok(packets) => {
                            for packet in packets {
                                match try_packet_to_tick(
                                    &packet,
                                    &modes,
                                    &mapper,
                                    message.received_at,
                                )
                                .await
                                {
                                    Ok(Some(tick)) => {
                                        ws_client.record_tick(clock.now());
                                        subscribers.publish(tick).await;
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        subscribers.record_drop(1);
                                        warn!("dropping invalid Kite tick payload: {e}");
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            subscribers.record_drop(1);
                            debug!("dropping undecodable Kite message: {e}");
                        }
                    }
                }
                // Text messages are order postbacks/errors/alerts; they are not ticks and
                // are intentionally ignored by the feed.
            }
        });
        if let Ok(mut guard) = self.decode_task.lock() {
            *guard = Some(handle);
        }

        self.reconnection
            .set_status(ConnectionStatus::Connected)
            .await;
        Ok(())
    }

    /// Disconnect from the Kite ticker and stop background reconnect/decode tasks.
    pub async fn disconnect(&self) {
        {
            self.decode_cancel.lock().await.cancel();
        }
        let handle = self
            .decode_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(Duration::from_millis(200), handle).await;
        }
        self.ws_client.disconnect().await;
        self.reconnection
            .set_status(ConnectionStatus::Disconnected {
                reason: "disconnected by caller".into(),
            })
            .await;
    }

    /// The Kite instrument token for a canonical instrument: the attached broker token,
    /// else a registered symbol-mapper key.
    async fn kite_token(
        mapper: &RwLock<SymbolMapper>,
        instrument: &InstrumentId,
    ) -> Result<u32, MdError> {
        if let Some(token) = instrument.token()
            && let Ok(token) = token.parse::<u32>()
        {
            return Ok(token);
        }
        if let Some(key) = mapper.read().await.to_broker_key(instrument)
            && let Ok(token) = key.parse::<u32>()
        {
            return Ok(token);
        }
        Err(MdError::SubscriptionFailed(format!(
            "no Kite instrument token for {instrument}; attach a broker token"
        )))
    }
}

async fn send_kite_subscriptions(
    ws_client: &WsClient,
    mapper: &RwLock<SymbolMapper>,
    modes: &RwLock<HashMap<u32, Mode>>,
    subs: &[Subscription],
) -> Result<(), MdError> {
    let _ = partition_subscriptions(subs, &FeedShardConfig::for_zerodha())?;
    let mut tokens_by_mode: HashMap<Mode, Vec<u32>> = HashMap::new();
    let mut all_tokens = Vec::new();
    for sub in subs {
        let token = KiteFeed::kite_token(mapper, &sub.instrument).await?;
        {
            let mut m = mapper.write().await;
            m.register(token.to_string(), sub.instrument.clone());
        }
        {
            let mut mode_map = modes.write().await;
            mode_map.insert(token, sub.mode);
        }
        tokens_by_mode.entry(sub.mode).or_default().push(token);
        all_tokens.push(token);
    }
    all_tokens.sort_unstable();
    all_tokens.dedup();

    for chunk in all_tokens.chunks(protocol::MAX_PACKETS_PER_MESSAGE) {
        ws_client
            .send_text(protocol::subscribe_json(protocol::action::SUBSCRIBE, chunk))
            .await
            .map_err(|e| MdError::Transport(e.to_string()))?;
    }
    for (mode, mut tokens) in tokens_by_mode {
        tokens.sort_unstable();
        tokens.dedup();
        let mode_name = match mode {
            Mode::Ltp => "ltp",
            Mode::Quote => "quote",
            Mode::Full => "full",
        };
        for chunk in tokens.chunks(protocol::MAX_PACKETS_PER_MESSAGE) {
            ws_client
                .send_text(protocol::mode_json(mode_name, chunk))
                .await
                .map_err(|e| MdError::Transport(e.to_string()))?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn fetch_kite_snapshot(
    http: &reqwest::Client,
    timeout: Duration,
    api_key: &str,
    rest_base_url: &str,
    token_provider: &dyn TokenProvider,
    mapper: &RwLock<SymbolMapper>,
    instruments: &[InstrumentId],
    clock: &dyn FeedClock,
    rate_limiter: &QuoteRateLimiter,
) -> Result<Vec<Tick>, MdError> {
    if instruments.is_empty() {
        return Ok(Vec::new());
    }
    let mut all_ticks = Vec::new();
    for chunk in instruments.chunks(REST_SNAPSHOT_CHUNK) {
        let query: Vec<(String, String)> = chunk
            .iter()
            .map(|instrument| {
                (
                    "i".to_string(),
                    format!("{}:{}", instrument.exchange().as_str(), instrument.symbol()),
                )
            })
            .collect();
        rate_limiter.acquire().await;
        let access_token = token_provider.access_token().await?;
        let response = http
            .get(format!("{rest_base_url}/quote/ltp"))
            .query(&query)
            .timeout(timeout)
            .header("X-Kite-Version", "3")
            .header(
                "Authorization",
                format!("token {api_key}:{}", access_token.expose_secret()),
            )
            .send()
            .await
            .map_err(|e| snapshot_transport_error(e, "Kite LTP snapshot"))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok());
            return Err(snapshot_status_error(
                status,
                retry_after,
                "Kite LTP snapshot",
            ));
        }
        let http_date = response
            .headers()
            .get(reqwest::header::DATE)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        let bytes = response
            .bytes()
            .await
            .map_err(|e| snapshot_transport_error(e, "Kite LTP snapshot decode"))?;
        let payload = RawJsonValue::parse(&bytes)?;
        let Some(data) = payload.get("data").and_then(RawJsonValue::as_object) else {
            return Err(MdError::Decode(
                "Kite LTP snapshot response has no data object".into(),
            ));
        };
        let received_at = clock.now();
        let mapper_guard = mapper.read().await;
        for (quote_key, quote) in data {
            let Some(token) = quote.get("instrument_token").and_then(|v| v.as_u64().ok()) else {
                continue;
            };
            let instrument = mapper_guard
                .to_canonical(&token.to_string())
                .or_else(|| {
                    chunk
                        .iter()
                        .find(|inst| {
                            inst.token().and_then(|t| t.parse::<u64>().ok()) == Some(token)
                        })
                        .cloned()
                })
                .or_else(|| mapper_guard.to_canonical(quote_key));
            let Some(instrument) = instrument else {
                continue;
            };
            let price = quote
                .get("last_price")
                .ok_or_else(|| {
                    MdError::Decode(format!(
                        "Kite snapshot quote for {token} missing last_price"
                    ))
                })?
                .as_price()?;
            let exchange_ts = parse_broker_timestamp(quote, http_date.as_deref());
            all_ticks.push(Tick::Ltp {
                instrument,
                price,
                volume: Quantity::ZERO,
                exchange_ts,
                receive_ts: received_at,
            });
        }
    }
    Ok(all_ticks)
}

/// Converts a decoded packet into a canonical tick with strict non-negative price
/// validation (`MdError::Decode` on negative paise or malformed packet lengths).
pub async fn try_packet_to_tick(
    packet: &Packet,
    modes: &RwLock<HashMap<u32, Mode>>,
    mapper: &RwLock<SymbolMapper>,
    received_at: DateTime<Utc>,
) -> Result<Option<Tick>, MdError> {
    let Some(mode) = modes.read().await.get(&packet.token).copied() else {
        return Ok(None);
    };
    let decoded =
        protocol::decode_packet(mode, packet).map_err(|e| MdError::Decode(e.to_string()))?;
    let instrument = {
        let mapper = mapper.read().await;
        mapper.to_canonical(&packet.token.to_string())
    };
    let Some(instrument) = instrument else {
        return Ok(None);
    };
    let exchange = instrument.exchange();
    match decoded {
        FeedPacket::Ltp { last_price, .. } => Ok(Some(Tick::Ltp {
            instrument,
            price: try_to_price(last_price, exchange)?,
            volume: Quantity::ZERO,
            exchange_ts: to_epoch(None),
            receive_ts: received_at,
        })),
        FeedPacket::Instrument(quote) if mode == Mode::Quote => Ok(Some(Tick::Ltp {
            instrument,
            price: try_to_price(quote.last_price, exchange)?,
            volume: to_quantity(quote.volume),
            exchange_ts: to_epoch(quote.last_traded_timestamp),
            receive_ts: received_at,
        })),
        FeedPacket::Instrument(quote) => {
            let (bids, asks) = match quote.depth {
                Some(depth) => {
                    let mut bids = Vec::with_capacity(5);
                    for entry in &depth[..5] {
                        bids.push(DepthLevel {
                            price: try_to_price(entry.price, exchange)?,
                            quantity: to_quantity(entry.quantity),
                            orders_count: Some(entry.orders.unsigned_abs() as u32),
                        });
                    }
                    let mut asks = Vec::with_capacity(5);
                    for entry in &depth[5..] {
                        asks.push(DepthLevel {
                            price: try_to_price(entry.price, exchange)?,
                            quantity: to_quantity(entry.quantity),
                            orders_count: Some(entry.orders.unsigned_abs() as u32),
                        });
                    }
                    (bids, asks)
                }
                None => (Vec::new(), Vec::new()),
            };
            Ok(Some(Tick::Depth {
                instrument,
                bids,
                asks,
                last_price: Some(try_to_price(quote.last_price, exchange)?),
                exchange_ts: to_epoch(quote.exchange_timestamp),
                receive_ts: received_at,
            }))
        }
        FeedPacket::Index(quote) => Ok(Some(Tick::Ltp {
            instrument,
            price: try_to_price(quote.last_price, exchange)?,
            volume: Quantity::ZERO,
            exchange_ts: to_epoch(quote.exchange_timestamp),
            receive_ts: received_at,
        })),
    }
}

/// Converts a decoded packet into a canonical tick, resolving the wire token via the
/// symbol mapper. Packets whose token has no registered mode or mapping are dropped;
/// prefer [`try_packet_to_tick`] when callers need [`MdError::Decode`] propagation.
pub async fn packet_to_tick(
    packet: &Packet,
    modes: &RwLock<HashMap<u32, Mode>>,
    mapper: &RwLock<SymbolMapper>,
    received_at: DateTime<Utc>,
) -> Option<Tick> {
    try_packet_to_tick(packet, modes, mapper, received_at)
        .await
        .ok()
        .flatten()
}

/// Converts a paise price into an exact `Decimal` `Price` (currency divides by 10⁷),
/// rejecting negative prices with [`MdError::Decode`].
fn try_to_price(paise: i32, exchange: Exchange) -> Result<Price, MdError> {
    if paise < 0 {
        return Err(MdError::Decode(format!(
            "negative Kite wire price: {paise} paise"
        )));
    }
    let divisor = if exchange == Exchange::Cds {
        Decimal::from(10_000_000)
    } else {
        Decimal::from(100)
    };
    Price::try_new(Decimal::from(paise) / divisor)
        .map_err(|e| MdError::Decode(format!("invalid Kite wire price {paise}: {e}")))
}

/// Converts an integral quantity into an exact `Decimal` `Quantity`.
fn to_quantity(value: i32) -> Quantity {
    Quantity::try_new(Decimal::from(value).max(Decimal::ZERO)).unwrap_or(Quantity::ZERO)
}

/// Converts a unix-epoch seconds value into a UTC instant (epoch when absent).
fn to_epoch(secs: Option<i32>) -> DateTime<Utc> {
    secs.and_then(|s| DateTime::from_timestamp(i64::from(s), 0))
        .unwrap_or(DateTime::UNIX_EPOCH)
}

#[async_trait]
impl MarketDataFeed for KiteFeed {
    fn name(&self) -> &str {
        "zerodha"
    }

    async fn subscribe(
        &self,
        subs: Vec<Subscription>,
    ) -> Result<BoxStream<'static, Tick>, MdError> {
        if !self.ws_client.is_connected().await {
            return Err(MdError::Transport(
                "Kite feed is not connected; call KiteFeed::connect() first".into(),
            ));
        }
        // Register the subscriber stream before dispatching subscribe/mode frames so
        // fast initial ticks arriving from the broker are never dropped on arrival.
        let stream = self.subscribers.subscribe().await;
        send_kite_subscriptions(&self.ws_client, &self.mapper, &self.modes, &subs).await?;
        for sub in subs {
            self.reconnection.add_subscription(sub).await;
        }
        Ok(stream)
    }

    async fn unsubscribe(&self, instruments: &[InstrumentId]) -> Result<(), MdError> {
        let mut tokens = Vec::new();
        for instrument in instruments {
            let resubscribe = self.reconnection.get_resubscribe_list().await;
            if !resubscribe.iter().any(|s| &s.instrument == instrument) {
                continue;
            }
            let token = Self::kite_token(&self.mapper, instrument).await?;
            tokens.push(token);
            {
                let mut modes = self.modes.write().await;
                modes.remove(&token);
            }
            self.reconnection.remove_subscription(instrument).await;
        }
        if tokens.is_empty() {
            return Ok(());
        }
        for chunk in tokens.chunks(protocol::MAX_PACKETS_PER_MESSAGE) {
            self.ws_client
                .send_text(protocol::subscribe_json(
                    protocol::action::UNSUBSCRIBE,
                    chunk,
                ))
                .await
                .map_err(|e| MdError::Transport(e.to_string()))?;
        }
        Ok(())
    }

    async fn fetch_snapshot(&self, instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError> {
        fetch_kite_snapshot(
            &self.http,
            Duration::from_millis(self.snapshot_timeout_ms.load(Ordering::Relaxed)),
            &self.api_key,
            &self.rest_base_url,
            self.token_provider.as_ref(),
            &self.mapper,
            instruments,
            self.clock.as_ref(),
            &self.rate_limiter,
        )
        .await
    }

    fn feed_health(&self) -> FeedHealth {
        let health = self.ws_client.health_snapshot();
        FeedHealth {
            name: self.name().to_string(),
            connected: health.connected,
            last_heartbeat: health.last_heartbeat,
            rtt_ms: health.rtt_ms,
            last_tick_age: health.last_tick_age,
            dropped_count: health
                .dropped_count
                .saturating_add(self.subscribers.dropped_count()),
            reconnect_count: health.reconnect_count,
        }
    }
}
