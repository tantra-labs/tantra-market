//! DhanHQ Live Market Feed adapter (`tantra-market/docs/gaps/0003-broker-websocket-feed-stubs.md`).
//!
//! A real [`MarketDataFeed`] over Dhan's v2 WebSocket tickfeed
//! (`wss://api-feed.dhan.co?version=2&token=...&clientId=...&authType=2`), implemented from
//! the official DhanHQ v2 documentation:
//!
//! - Requests are JSON; every response is a little-endian binary packet ([`protocol`]).
//! - Subscribe/unsubscribe are chunked at 100 instruments per JSON message and keyed by
//!   [`Mode`]: `Ltp` → ticker (15), `Quote` → quote (17), `Full` → full (21).
//! - Decoded packets are normalized to canonical [`Tick`]s: ticker/quote → `Tick::Ltp`,
//!   full → `Tick::Depth` (5 levels).
//! - Reconnects refresh credentials dynamically via [`TokenProvider`], replay active
//!   subscriptions from [`ReconnectionManager`], and invoke REST [`MarketDataFeed::fetch_snapshot`]
//!   reconciliation (rate-limited via [`QuoteRateLimiter`], single `Retry-After` retry on 429).
//!
//! # Zero-floats & timestamps note
//!
//! - Binary wire prices arrive as `f32` and are validated finite & non-negative via
//!   `tantra_market_core::wire::decode_f64_wire_price` (returning `MdError::Decode` on `NaN`,
//!   infinity, or negative prices).
//! - REST snapshot JSON bodies are parsed via `RawJsonValue` directly from number lexemes
//!   into exact `Decimal` without ever routing through `f64`, extracting broker timestamps
//!   (or HTTP `Date`, else `DateTime::UNIX_EPOCH`; never `Utc::now()`).

pub mod protocol;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::stream::BoxStream;
use protocol::{
    DhanInstrument, ExchangeSegment, FeedPacket, ResponseHeader, request, subscribe_json,
};
use rust_decimal::Decimal;
use tantra_core::{DepthLevel, Exchange, InstrumentId, Quantity, Tick};
use tantra_market_core::wire::{RawJsonValue, decode_f64_wire_price, parse_broker_timestamp};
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

/// Maximum instruments sent in a single Dhan REST market-quote request.
const REST_SNAPSHOT_CHUNK: usize = 1_000;

/// The official DhanHQ v2 market-feed WebSocket endpoint.
pub const DEFAULT_WS_URL: &str = "wss://api-feed.dhan.co";
/// The DhanHQ v2 market-quote REST base (used by [`DhanFeed::fetch_snapshot`]).
pub const MARKET_QUOTE_URL: &str = "https://api.dhan.co/v2/marketfeed/ltp";

/// Dynamic DhanHQ v2 [`WsHandshake`] building URL query auth on every (re)connect.
struct DhanHandshake {
    client_id: String,
    ws_base_url: String,
    token_provider: Arc<dyn TokenProvider>,
}

#[async_trait]
impl WsHandshake for DhanHandshake {
    async fn prepare(&self) -> WsResult<WsConnectTarget> {
        let token = self
            .token_provider
            .access_token()
            .await
            .map_err(|e| WsError::Connection(e.to_string()))?;
        let url = format!(
            "{}?version=2&token={}&clientId={}&authType=2",
            self.ws_base_url,
            token.expose_secret(),
            self.client_id
        );
        Ok(WsConnectTarget::new(url))
    }
}

/// Dhan feed adapter implementing the canonical [`MarketDataFeed`] trait.
pub struct DhanFeed {
    client_id: String,
    ws_base_url: String,
    rest_quote_url: String,
    http: reqwest::Client,
    snapshot_timeout_ms: Arc<AtomicU64>,
    token_provider: Arc<dyn TokenProvider>,
    static_token: Option<Arc<StaticTokenProvider>>,
    clock: Arc<dyn FeedClock>,
    rate_limiter: Arc<QuoteRateLimiter>,
    ws_client: Arc<WsClient>,
    mapper: Arc<RwLock<SymbolMapper>>,
    reconnection: Arc<ReconnectionManager>,
    subscribers: Arc<FanoutSubscribers>,
    decode_cancel: Arc<tokio::sync::Mutex<FeedCancellation>>,
    decode_task: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl fmt::Debug for DhanFeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let health = self.ws_client.health_snapshot();
        f.debug_struct("DhanFeed")
            .field("client_id", &self.client_id)
            .field(
                "ws_base_url",
                &tantra_market_core::redact_url(&self.ws_base_url),
            )
            .field(
                "rest_quote_url",
                &tantra_market_core::redact_url(&self.rest_quote_url),
            )
            .field("connected", &health.connected)
            .field("reconnect_count", &health.reconnect_count)
            .finish()
    }
}

impl Drop for DhanFeed {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.decode_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl DhanFeed {
    /// Creates a feed for a Dhan `client_id`/`access_token` pair.
    pub fn new(client_id: impl Into<String>, access_token: impl Into<String>) -> Self {
        Self::with_url(client_id, access_token, DEFAULT_WS_URL)
    }

    /// Creates a feed for an explicit WebSocket URL (defaults to [`DEFAULT_WS_URL`]).
    pub fn with_url(
        client_id: impl Into<String>,
        access_token: impl Into<String>,
        ws_url: impl Into<String>,
    ) -> Self {
        Self::with_ws_config(client_id, access_token, ws_url, WsConfig::default())
    }

    /// Creates a feed with a mutable static token and custom [`WsConfig`].
    pub fn with_ws_config(
        client_id: impl Into<String>,
        access_token: impl Into<String>,
        ws_url: impl Into<String>,
        ws_config: WsConfig,
    ) -> Self {
        let static_provider = Arc::new(StaticTokenProvider::new(access_token));
        Self::build(
            client_id.into(),
            ws_url.into(),
            MARKET_QUOTE_URL.to_string(),
            static_provider.clone(),
            Some(static_provider),
            ws_config,
        )
    }

    /// Creates a feed with explicit WebSocket and REST endpoints, a custom dynamic
    /// [`TokenProvider`], and custom [`WsConfig`].
    pub fn with_config(
        client_id: impl Into<String>,
        ws_url: impl Into<String>,
        rest_quote_url: impl Into<String>,
        token_provider: Arc<dyn TokenProvider>,
        ws_config: WsConfig,
    ) -> Self {
        Self::build(
            client_id.into(),
            ws_url.into(),
            rest_quote_url.into(),
            token_provider,
            None,
            ws_config,
        )
    }

    fn build(
        client_id: String,
        ws_base_url: String,
        rest_quote_url: String,
        token_provider: Arc<dyn TokenProvider>,
        static_token: Option<Arc<StaticTokenProvider>>,
        ws_config: WsConfig,
    ) -> Self {
        let http = reqwest::Client::new();
        let snapshot_timeout_ms =
            Arc::new(AtomicU64::new(DEFAULT_SNAPSHOT_TIMEOUT.as_millis() as u64));
        let clock: Arc<dyn FeedClock> = Arc::new(SystemFeedClock);
        let rate_limiter = Arc::new(QuoteRateLimiter::for_dhan());
        let handshake = Arc::new(DhanHandshake {
            client_id: client_id.clone(),
            ws_base_url: ws_base_url.clone(),
            token_provider: token_provider.clone(),
        });
        let ws_client =
            Arc::new(WsClient::from_handshake(handshake, ws_config).with_clock(clock.clone()));
        let mapper = Arc::new(RwLock::new(SymbolMapper::new()));
        let reconnection = Arc::new(ReconnectionManager::new());
        let subscribers = Arc::new(FanoutSubscribers::default());

        let feed = Self {
            client_id,
            ws_base_url,
            rest_quote_url,
            http,
            snapshot_timeout_ms,
            token_provider,
            static_token,
            clock,
            rate_limiter,
            ws_client,
            mapper,
            reconnection,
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
        let hook_subscribers = self.subscribers.clone();
        let hook_client_id = self.client_id.clone();
        let hook_rest_url = self.rest_quote_url.clone();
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
                let subscribers = hook_subscribers.clone();
                let client_id = hook_client_id.clone();
                let rest_url = hook_rest_url.clone();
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
                    send_dhan_subscriptions(&ws, &mapper, &subs)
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
                        let result = match fetch_dhan_snapshot(
                            &http,
                            timeout,
                            &client_id,
                            &rest_url,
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
                                fetch_dhan_snapshot(
                                    &http,
                                    timeout,
                                    &client_id,
                                    &rest_url,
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
                                warn!("Dhan reconnect snapshot gap-fill failed: {e}");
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

    /// Override the REST snapshot endpoint URL.
    pub fn with_rest_url(mut self, rest_url: impl Into<String>) -> Self {
        self.rest_quote_url = rest_url.into();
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

    /// Connects to the Dhan tickfeed, awaits the initial handshake, and spawns the bounded
    /// decode-and-fanout task.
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
            .map_err(|e| MdError::Auth(format!("Dhan feed connect failed: {e}")))?;
        self.ws_client
            .wait_initial_connection()
            .await
            .map_err(|e| MdError::Transport(format!("Dhan feed connect failed: {e}")))?;

        let subscribers = self.subscribers.clone();
        let mapper = self.mapper.clone();
        let reconnection = self.reconnection.clone();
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
                    match protocol::decode_packet(&message.payload) {
                        Ok(packet) => {
                            if let FeedPacket::Disconnect { code } = packet {
                                warn!("Dhan feed disconnected by server: code {code}");
                                reconnection
                                    .set_status(ConnectionStatus::Disconnected {
                                        reason: format!("server disconnect code {code}"),
                                    })
                                    .await;
                                continue;
                            }
                            match try_packet_to_tick(&packet, &mapper, message.received_at).await {
                                Ok(Some(tick)) => {
                                    ws_client.record_tick(clock.now());
                                    subscribers.publish(tick).await;
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    subscribers.record_drop(1);
                                    warn!("dropping invalid Dhan tick payload: {e}");
                                }
                            }
                        }
                        Err(e) => {
                            subscribers.record_drop(1);
                            debug!("dropping undecodable Dhan packet: {e}");
                        }
                    }
                }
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

    /// Disconnect from the Dhan tickfeed and stop background reconnect/decode tasks.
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

    /// The Dhan exchange segment for a canonical exchange.
    fn exchange_segment(exchange: Exchange) -> Result<ExchangeSegment, MdError> {
        Ok(match exchange {
            Exchange::Nse => ExchangeSegment::NseEq,
            Exchange::Nfo => ExchangeSegment::NseFno,
            Exchange::Bse => ExchangeSegment::BseEq,
            Exchange::Mcx => ExchangeSegment::McxComm,
            Exchange::Cds => ExchangeSegment::NseCurrency,
        })
    }

    /// The Dhan security id for an instrument: the broker token when attached, else the
    /// registered symbol-mapper key's token, else an error.
    async fn security_id(
        mapper: &RwLock<SymbolMapper>,
        instrument: &InstrumentId,
    ) -> Result<String, MdError> {
        if let Some(token) = instrument.token() {
            return Ok(token.to_string());
        }
        if let Some(key) = mapper.read().await.to_broker_key(instrument) {
            if let Some((_, token)) = key.split_once('|') {
                return Ok(token.to_string());
            }
            return Ok(key.to_string());
        }
        Err(MdError::SubscriptionFailed(format!(
            "no Dhan security id for {instrument}; attach a broker token or register it in the symbol mapper"
        )))
    }

    /// The subscribe request code for a subscription mode.
    fn request_code(mode: Mode) -> i32 {
        match mode {
            Mode::Ltp => request::SUBSCRIBE_TICKER,
            Mode::Quote => request::SUBSCRIBE_QUOTE,
            Mode::Full => request::SUBSCRIBE_FULL,
        }
    }

    /// The unsubscribe request code for a subscription mode.
    fn unsubscribe_request_code(mode: Mode) -> i32 {
        match mode {
            Mode::Ltp => request::UNSUBSCRIBE_TICKER,
            Mode::Quote => request::UNSUBSCRIBE_QUOTE,
            Mode::Full => request::UNSUBSCRIBE_FULL,
        }
    }
}

async fn send_dhan_subscriptions(
    ws_client: &WsClient,
    mapper: &RwLock<SymbolMapper>,
    subs: &[Subscription],
) -> Result<(), MdError> {
    let _ = partition_subscriptions(subs, &FeedShardConfig::for_dhan())?;
    let mut by_mode: Vec<(Mode, Vec<DhanInstrument>)> = Vec::new();
    for sub in subs {
        let segment = DhanFeed::exchange_segment(sub.instrument.exchange())?;
        let security_id = DhanFeed::security_id(mapper, &sub.instrument).await?;
        {
            let mut m = mapper.write().await;
            m.register(
                format!("{}|{security_id}", segment.code()),
                sub.instrument.clone(),
            );
        }
        if let Some((_, list)) = by_mode.iter_mut().find(|(m, _)| *m == sub.mode) {
            list.push(DhanInstrument {
                exchange_segment: segment.name(),
                security_id,
            });
        } else {
            by_mode.push((
                sub.mode,
                vec![DhanInstrument {
                    exchange_segment: segment.name(),
                    security_id,
                }],
            ));
        }
    }

    for (mode, instruments) in by_mode {
        let request_code = DhanFeed::request_code(mode);
        for chunk in instruments.chunks(protocol::MAX_INSTRUMENTS_PER_MESSAGE) {
            let json = subscribe_json(request_code, chunk)
                .map_err(|e| MdError::SubscriptionFailed(e.to_string()))?;
            ws_client
                .send_text(json)
                .await
                .map_err(|e| MdError::Transport(e.to_string()))?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn fetch_dhan_snapshot(
    http: &reqwest::Client,
    timeout: Duration,
    client_id: &str,
    rest_quote_url: &str,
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
        let mut body: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for instrument in chunk {
            let segment = DhanFeed::exchange_segment(instrument.exchange())?;
            let security_id = DhanFeed::security_id(mapper, instrument).await?;
            body.entry(segment.name().to_string())
                .or_default()
                .push(security_id);
        }
        if body.is_empty() {
            continue;
        }
        rate_limiter.acquire().await;
        let access_token = token_provider.access_token().await?;
        let response = http
            .post(rest_quote_url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("access-token", access_token.expose_secret())
            .timeout(timeout)
            .header("client-id", client_id)
            .json(&body)
            .send()
            .await
            .map_err(|e| snapshot_transport_error(e, "Dhan market-quote snapshot"))?;
        let status = response.status();
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok());
            return Err(snapshot_status_error(
                status,
                retry_after,
                "Dhan market-quote snapshot",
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
            .map_err(|e| snapshot_transport_error(e, "Dhan market-quote snapshot decode"))?;
        let payload = RawJsonValue::parse(&bytes)?;
        let Some(data) = payload.get("data").and_then(RawJsonValue::as_object) else {
            return Err(MdError::Decode(
                "Dhan market-quote response has no data object".into(),
            ));
        };
        let received_at = clock.now();
        let mapper_guard = mapper.read().await;
        for (segment_name, instruments_map) in data {
            let Some(segment) = ExchangeSegment::from_name(segment_name) else {
                continue;
            };
            let segment_code = segment.code();
            let Some(instruments_map) = instruments_map.as_object() else {
                continue;
            };
            for (security_id, quote) in instruments_map {
                let key = format!("{segment_code}|{security_id}");
                let instrument = mapper_guard.to_canonical(&key).or_else(|| {
                    chunk
                        .iter()
                        .find(|inst| {
                            DhanFeed::exchange_segment(inst.exchange()).ok() == Some(segment)
                                && inst.token() == Some(security_id.as_str())
                        })
                        .cloned()
                });
                let Some(instrument) = instrument else {
                    continue;
                };
                let price = quote
                    .get("last_price")
                    .ok_or_else(|| {
                        MdError::Decode(format!("Dhan snapshot quote for {key} missing last_price"))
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
    }
    Ok(all_ticks)
}

/// Converts a decoded packet into a canonical tick with strict finite non-negative
/// price validation (`MdError::Decode` on `NaN`, infinity, or negative prices).
pub async fn try_packet_to_tick(
    packet: &FeedPacket,
    mapper: &RwLock<SymbolMapper>,
    received_at: DateTime<Utc>,
) -> Result<Option<Tick>, MdError> {
    let header = match packet {
        FeedPacket::Ticker(header, _)
        | FeedPacket::Quote(header, _)
        | FeedPacket::Full(header, _) => header,
        _ => return Ok(None),
    };
    let Some(instrument) = resolve_instrument(mapper, header).await else {
        return Ok(None);
    };
    let exchange = instrument.exchange();
    match packet {
        FeedPacket::Ticker(_, data) => Ok(Some(Tick::Ltp {
            instrument,
            price: decode_f64_wire_price(data.last_price, exchange)?,
            volume: Quantity::ZERO,
            exchange_ts: to_epoch(data.last_trade_time),
            receive_ts: received_at,
        })),
        FeedPacket::Quote(_, data) => Ok(Some(Tick::Ltp {
            instrument,
            price: decode_f64_wire_price(data.last_price, exchange)?,
            volume: to_quantity(data.volume),
            exchange_ts: to_epoch(data.last_trade_time),
            receive_ts: received_at,
        })),
        FeedPacket::Full(_, data) => {
            let mut bids = Vec::with_capacity(data.depth.len());
            let mut asks = Vec::with_capacity(data.depth.len());
            for level in &data.depth {
                bids.push(DepthLevel {
                    price: decode_f64_wire_price(level.bid_price, exchange)?,
                    quantity: to_quantity(level.bid_qty),
                    orders_count: Some(level.bid_orders.unsigned_abs() as u32),
                });
                asks.push(DepthLevel {
                    price: decode_f64_wire_price(level.ask_price, exchange)?,
                    quantity: to_quantity(level.ask_qty),
                    orders_count: Some(level.ask_orders.unsigned_abs() as u32),
                });
            }
            Ok(Some(Tick::Depth {
                instrument,
                bids,
                asks,
                last_price: Some(decode_f64_wire_price(data.quote.last_price, exchange)?),
                exchange_ts: to_epoch(data.quote.last_trade_time),
                receive_ts: received_at,
            }))
        }
        _ => Ok(None),
    }
}

/// Converts a decoded packet into a canonical tick, resolving the wire instrument via the
/// symbol mapper. Non-tick or undecodable packets yield `None`; prefer [`try_packet_to_tick`]
/// when callers need [`MdError::Decode`] propagation.
pub async fn packet_to_tick(
    packet: &FeedPacket,
    mapper: &RwLock<SymbolMapper>,
    received_at: DateTime<Utc>,
) -> Option<Tick> {
    try_packet_to_tick(packet, mapper, received_at)
        .await
        .ok()
        .flatten()
}

async fn resolve_instrument(
    mapper: &RwLock<SymbolMapper>,
    header: &ResponseHeader,
) -> Option<InstrumentId> {
    let key = format!("{}|{}", header.exchange_segment, header.security_id);
    mapper.read().await.to_canonical(&key)
}

/// Converts an integral quantity into an exact `Decimal` `Quantity`.
fn to_quantity(value: i64) -> Quantity {
    Quantity::try_new(Decimal::from(value).max(Decimal::ZERO)).unwrap_or(Quantity::ZERO)
}

/// Converts a unix-epoch seconds value into a UTC instant (`UNIX_EPOCH` when absent).
fn to_epoch(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap_or(DateTime::UNIX_EPOCH)
}

#[async_trait]
impl MarketDataFeed for DhanFeed {
    fn name(&self) -> &str {
        "dhan"
    }

    async fn subscribe(
        &self,
        subs: Vec<Subscription>,
    ) -> Result<BoxStream<'static, Tick>, MdError> {
        if !self.ws_client.is_connected().await {
            return Err(MdError::Transport(
                "Dhan feed is not connected; call DhanFeed::connect() first".into(),
            ));
        }
        // Register the subscriber stream before dispatching subscribe frames so
        // fast initial ticks arriving from the broker are never dropped on arrival.
        let stream = self.subscribers.subscribe().await;
        send_dhan_subscriptions(&self.ws_client, &self.mapper, &subs).await?;
        for sub in subs {
            self.reconnection.add_subscription(sub).await;
        }
        Ok(stream)
    }

    async fn unsubscribe(&self, instruments: &[InstrumentId]) -> Result<(), MdError> {
        for instrument in instruments {
            let resubscribe = self.reconnection.get_resubscribe_list().await;
            let active = resubscribe
                .iter()
                .find(|s| &s.instrument == instrument)
                .cloned();
            let Some(subscription) = active else {
                continue;
            };
            let segment = Self::exchange_segment(subscription.instrument.exchange())?;
            let security_id = Self::security_id(&self.mapper, &subscription.instrument).await?;
            let json = subscribe_json(
                Self::unsubscribe_request_code(subscription.mode),
                &[DhanInstrument {
                    exchange_segment: segment.name(),
                    security_id,
                }],
            )
            .map_err(|e| MdError::SubscriptionFailed(e.to_string()))?;
            self.ws_client
                .send_text(json)
                .await
                .map_err(|e| MdError::Transport(e.to_string()))?;
            self.reconnection.remove_subscription(instrument).await;
        }
        Ok(())
    }

    async fn fetch_snapshot(&self, instruments: &[InstrumentId]) -> Result<Vec<Tick>, MdError> {
        fetch_dhan_snapshot(
            &self.http,
            Duration::from_millis(self.snapshot_timeout_ms.load(Ordering::Relaxed)),
            &self.client_id,
            &self.rest_quote_url,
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
