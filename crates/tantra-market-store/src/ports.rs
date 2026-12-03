//! Local async market-data ports.
//!
//! These used to come from the deleted `honba-kokoro-ports` crate.
//! `tantra_core::ports` now owns a *synchronous* port-trait vocabulary,
//! deliberately kept dependency-light so the Kernel stays zero-I/O and
//! WASM-portable. This crate's actual readers (Parquet, in-memory, bhavcopy)
//! do real I/O and are naturally `async`, so they cannot literally implement
//! `tantra_core`'s sync traits. These are the local, async equivalents this
//! crate implements instead, built on the local `crate::wire` types.
//!
//! `tantra_core::PortError`/`PortResult` would almost fit, but this crate's
//! real usage needs an `Internal` and a `Terminal` variant that don't exist
//! there (the Kernel's version doesn't model a terminal/non-retryable
//! connector failure), so the error type is local too.

use chrono::NaiveDate;
use tantra_core::{InstrumentId, OptionType, Price, Quantity};

use crate::wire::{Bar, BarSpecification, Instrument, QuoteTick, TradeTick, UnixNanos};

/// Errors a port can return.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PortError {
    /// The request cannot be served by this port implementation.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// An internal failure (I/O, decoding, ...).
    #[error("internal: {0}")]
    Internal(String),
    /// A permanent failure; the caller should stop, not retry.
    #[error("terminal: {0}")]
    Terminal(String),
}

impl PortError {
    /// Whether a caller should retry after this error.
    ///
    /// Only [`PortError::Terminal`] is not retryable; the connector or
    /// session that produced it is permanently done.
    pub fn is_retryable(&self) -> bool {
        !matches!(self, Self::Terminal(_))
    }
}

/// Result type for port operations.
pub type PortResult<T> = Result<T, PortError>;

/// Connection state of a [`MarketDataConnector`].
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectorState {
    /// Not connected.
    Disconnected {
        /// Why the connector is disconnected.
        reason: String,
    },
    /// Attempting to reconnect.
    Reconnecting {
        /// Which attempt this is (1-based).
        attempt: u32,
        /// Backoff before the next attempt, in milliseconds.
        backoff_ms: u64,
    },
    /// Connected and delivering data.
    Connected,
}

/// A request for historical bars over `[from, to)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarRequest {
    instrument: InstrumentId,
    spec: BarSpecification,
    from: Option<UnixNanos>,
    to: Option<UnixNanos>,
}

impl BarRequest {
    /// Creates a request, rejecting a `from` at or after `to`.
    pub fn new(
        instrument: InstrumentId,
        spec: BarSpecification,
        from: Option<UnixNanos>,
        to: Option<UnixNanos>,
    ) -> PortResult<Self> {
        if let (Some(from), Some(to)) = (from, to)
            && from >= to
        {
            return Err(PortError::Unsupported(
                "bar request `from` must be before `to`".into(),
            ));
        }
        Ok(Self {
            instrument,
            spec,
            from,
            to,
        })
    }

    /// The requested instrument.
    pub fn instrument(&self) -> &InstrumentId {
        &self.instrument
    }

    /// The requested bar specification.
    pub fn spec(&self) -> BarSpecification {
        self.spec
    }

    /// Start of the range, inclusive, or unbounded.
    pub fn from(&self) -> Option<UnixNanos> {
        self.from
    }

    /// End of the range, exclusive, or unbounded.
    pub fn to(&self) -> Option<UnixNanos> {
        self.to
    }
}

/// A request for historical ticks over `[from, to)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TickRequest {
    instrument: InstrumentId,
    from: Option<UnixNanos>,
    to: Option<UnixNanos>,
}

impl TickRequest {
    /// Creates a request, rejecting a `from` at or after `to`.
    pub fn new(
        instrument: InstrumentId,
        from: Option<UnixNanos>,
        to: Option<UnixNanos>,
    ) -> PortResult<Self> {
        if let (Some(from), Some(to)) = (from, to)
            && from >= to
        {
            return Err(PortError::Unsupported(
                "tick request `from` must be before `to`".into(),
            ));
        }
        Ok(Self {
            instrument,
            from,
            to,
        })
    }

    /// The requested instrument.
    pub fn instrument(&self) -> &InstrumentId {
        &self.instrument
    }

    /// Start of the range, inclusive, or unbounded.
    pub fn from(&self) -> Option<UnixNanos> {
        self.from
    }

    /// End of the range, exclusive, or unbounded.
    pub fn to(&self) -> Option<UnixNanos> {
        self.to
    }
}

/// A requested set of instruments to subscribe to (empty means "all").
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubscriptionParams {
    symbols: Vec<InstrumentId>,
}

impl SubscriptionParams {
    /// Creates a subscription request for `symbols` (empty means "all").
    pub fn new(symbols: Vec<InstrumentId>) -> Self {
        Self { symbols }
    }

    /// The requested instruments.
    pub fn symbols(&self) -> &[InstrumentId] {
        &self.symbols
    }
}

/// The instruments a [`MarketDataConnector::subscribe`] call actually subscribed to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subscription {
    symbols: Vec<InstrumentId>,
}

impl Subscription {
    /// Creates a subscription confirmation for `symbols`.
    pub fn new(symbols: Vec<InstrumentId>) -> Self {
        Self { symbols }
    }

    /// The subscribed instruments.
    pub fn symbols(&self) -> &[InstrumentId] {
        &self.symbols
    }
}

/// One market data event a [`MarketDataConnector`] can deliver.
#[derive(Debug, Clone, PartialEq)]
pub enum MarketEvent {
    /// A bar closed.
    Bar(Bar),
    /// A quote updated.
    QuoteTick(QuoteTick),
    /// A trade printed.
    TradeTick(TradeTick),
    /// No data arrived for `instrument` since `since`; an in-band gap notice,
    /// not a failure.
    GapMarker {
        /// The instrument with no recent data.
        instrument: InstrumentId,
        /// When data was last seen for it.
        since: UnixNanos,
    },
}

/// An order-book depth snapshot: when it was taken plus best-first bid and ask levels.
///
/// Prices and sizes are exact domain decimals (`Price`/`Quantity` — the zero-floats
/// policy); a source that holds no book answers [`PortError::Unsupported`] instead of
/// an empty snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct DepthSnapshot {
    /// When the snapshot was taken.
    pub as_of: UnixNanos,
    /// Bid levels, best (highest price) first, as (price, size) pairs.
    pub bids: Vec<(Price, Quantity)>,
    /// Ask levels, best (lowest price) first, as (price, size) pairs.
    pub asks: Vec<(Price, Quantity)>,
}

impl Default for DepthSnapshot {
    fn default() -> Self {
        Self {
            as_of: UnixNanos::from_u64(0),
            bids: Vec::new(),
            asks: Vec::new(),
        }
    }
}

/// An instrument's reference data as of a given effective date range.
#[derive(Debug, Clone, PartialEq)]
pub struct DatedInstrument {
    /// The instrument record.
    pub instrument: Instrument,
    /// Exchange single-order freeze quantity in force for this record.
    pub freeze_qty: Quantity,
    /// Date this record took effect.
    pub effective_from: NaiveDate,
    /// Date this record stopped being in force, or `None` if still current.
    pub effective_to: Option<NaiveDate>,
}

/// Serves historical bars for an instrument and specification.
#[async_trait::async_trait]
pub trait BarReader: Send + Sync {
    /// Reads the bars matching `request`.
    async fn read_bars(&self, request: &BarRequest) -> PortResult<Vec<Bar>>;
}

/// Serves historical quote and trade ticks.
#[async_trait::async_trait]
pub trait TickReader: Send + Sync {
    /// Reads the quotes matching `request`.
    async fn read_quotes(&self, request: &TickRequest) -> PortResult<Vec<QuoteTick>>;
    /// Reads the trades matching `request`.
    async fn read_trades(&self, request: &TickRequest) -> PortResult<Vec<TradeTick>>;
}

/// Serves the latest quote for an instrument, optionally as of a past time.
#[async_trait::async_trait]
pub trait QuoteReader: Send + Sync {
    /// Reads the latest quote for `id` at or before `as_of`, or the live
    /// latest quote when `as_of` is `None`.
    async fn read_quote(
        &self,
        id: &InstrumentId,
        as_of: Option<UnixNanos>,
    ) -> PortResult<Option<QuoteTick>>;
}

/// A live trade snapshot for one instrument: the latest print and the current session-day volume.
#[derive(Debug, Clone, PartialEq)]
pub struct TradeSnapshot {
    /// The instrument the snapshot belongs to.
    pub instrument: InstrumentId,
    /// The latest trade print.
    pub last: TradeTick,
    /// Sum of trade sizes printed so far on the current trading session day (f64 sizes, as stored).
    pub day_volume: f64,
}

/// Serves the latest live trade print and session-day volume for an instrument.
#[async_trait::async_trait]
pub trait TradeReader: Send + Sync {
    /// Reads the live trade snapshot for `id`.
    async fn read_trade_snapshot(&self, id: &InstrumentId) -> PortResult<Option<TradeSnapshot>>;
}

/// Serves an order-book depth snapshot for an instrument.
#[async_trait::async_trait]
pub trait DepthReader: Send + Sync {
    /// Reads up to `levels` of depth for `id`.
    async fn read_depth(&self, id: &InstrumentId, levels: usize) -> PortResult<DepthSnapshot>;
}

/// Serves instrument reference data, optionally as of a backtest date.
#[async_trait::async_trait]
pub trait InstrumentMaster: Send + Sync {
    /// Looks up the current record for `id`.
    async fn get_instrument(&self, id: &InstrumentId) -> PortResult<Option<Instrument>>;
    /// Lists every instrument this master knows about.
    async fn list_instruments(&self) -> PortResult<Vec<Instrument>>;
    /// Lists the option contracts of `underlying` — the chain enumeration
    /// (`tantra-market/docs/gaps/0001-options-chain-reader.md`), ordered by
    /// expiry, then strike, then option type. `as_of = Some(date)` serves the
    /// in-force chain as of that date; `None` serves the latest merged state
    /// (the live listing). The default errors, since most masters only know
    /// the current state; dated masters override it.
    async fn list_chain(
        &self,
        _underlying: &InstrumentId,
        _as_of: Option<NaiveDate>,
    ) -> PortResult<Vec<Instrument>> {
        Err(PortError::Unsupported(
            "this instrument master cannot enumerate options chains".into(),
        ))
    }
    /// A dated snapshot source may override these to serve historical
    /// catalog states; the default errors, since most masters only know
    /// the current state.
    async fn snapshot(&self, _as_of: NaiveDate) -> PortResult<Vec<DatedInstrument>> {
        Err(PortError::Unsupported(
            "this instrument master holds no dated history".into(),
        ))
    }
    /// Resolves `id` as of a backtest date; the default errors, since most
    /// masters only know the current state.
    async fn resolve_as_of(
        &self,
        _id: &InstrumentId,
        _as_of: NaiveDate,
    ) -> PortResult<Option<Instrument>> {
        Err(PortError::Unsupported(
            "this instrument master holds no dated history".into(),
        ))
    }
}

/// One listed option contract in a chain snapshot (`tantra-market/docs/gaps/0001`).
///
/// This is the **exact-decimal** boundary DTO for chain consumers (the chat
/// `options_chain` tool, the runtime `FeedMarketReader`): prices and quantities
/// are canonical `tantra_core::Price`/`Quantity`, never `f64`, per the
/// zero-floats policy. It is deliberately distinct from the crate's legacy
/// `f64` wire types, which the Parquet columnar engine still uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainContract {
    /// The option contract itself (e.g. "NFO:NIFTY26NOV24000CE").
    pub instrument: InstrumentId,
    /// Call or put.
    pub option_type: OptionType,
    /// Strike price.
    pub strike: Price,
    /// Contract expiry (a calendar date; the exchange expiry day).
    pub expiry: NaiveDate,
    /// Trading lot size.
    pub lot_size: Quantity,
    /// Last traded price, when quoted.
    pub last_price: Option<Price>,
    /// Best bid price, when quoted.
    pub bid: Option<Price>,
    /// Best ask price, when quoted.
    pub ask: Option<Price>,
    /// Open interest, when an OI source is wired (see
    /// `tantra-market/docs/gaps/0002-open-interest-history-and-buildup-tracking.md`).
    pub open_interest: Option<Quantity>,
}

/// Serves the listed option chain for an underlying, joining each contract
/// with its latest quote (and open interest, when an OI store is wired) —
/// closes `tantra-market/docs/gaps/0001-options-chain-reader.md`.
#[async_trait::async_trait]
pub trait ChainReader: Send + Sync {
    /// Enumerates the option contracts of `underlying` — optionally restricted
    /// to one `expiry` date — capped at `limit` (implementor-chosen default
    /// when `None`), joined with quote and OI fields. Ordered by expiry, then
    /// strike, then option type.
    async fn options_chain(
        &self,
        underlying: &InstrumentId,
        expiry: Option<NaiveDate>,
        limit: Option<usize>,
    ) -> PortResult<Vec<ChainContract>>;
}

/// A live or replayed source of [`MarketEvent`]s for a subscribed instrument set.
#[async_trait::async_trait]
pub trait MarketDataConnector: Send + Sync {
    /// Subscribes to `params`, returning the instruments actually subscribed to.
    async fn subscribe(&mut self, params: SubscriptionParams) -> PortResult<Subscription>;
    /// Pulls the next event, or `None` when the source is exhausted (not an error).
    async fn next_event(&mut self) -> PortResult<Option<MarketEvent>>;
    /// The connector's current connection state.
    fn state(&self) -> ConnectorState;
}
