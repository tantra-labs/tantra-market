//! A Parquet-backed tick store: the persistent half of the quote/trade tick input an
//! `fill_model = l2` run matches against (ADR 0030, "no parquet tick store yet").
//!
//! [`ParquetTickStore`] supports both eager startup ([`ParquetTickStore::open`],
//! [`ParquetTickStore::open_async`]) and lazy partition-pruned, byte-LRU-cached reads over
//! [`LakehouseFs`] ([`ParquetTickStore::open_lazy`], [`ParquetTickStore::open_fs`]).
//! Lazy mode indexes `{root}/ticks/` (including Hive `exchange=/date=/symbol.parquet` layouts)
//! without decoding `.parquet` payloads until a query arrives, runs Parquet decode in
//! `tokio::task::spawn_blocking`, and bounds decoded partition RAM via [`ByteLruCache`].

use std::fs::File;
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arrow::array::{Array, ArrayRef, Float64Array, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, NaiveDate};
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, Quantity};
use thiserror::Error;

use crate::manifest::collect_parquet_files_recursive;
use crate::ports::{DepthReader, DepthSnapshot, PortError, PortResult, TickReader, TickRequest};
use crate::storage::{
    ByteLruCache, DEFAULT_CACHE_BYTES, LakehouseFs, LocalFs, StorageError,
    parquet_builder_from_bytes,
};
use crate::wire::{AggressorSide, QuoteTick, TradeId, TradeTick, UnixNanos};

/// The directory under a store root that holds the tick Parquet files.
pub const TICK_DIR: &str = "ticks";

/// The column layout of a tick file, so producers and consumers agree.
pub fn tick_schema() -> Schema {
    Schema::new(vec![
        Field::new("kind", DataType::Utf8, false),
        Field::new("symbol", DataType::Utf8, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("ts_event", DataType::Int64, false),
        Field::new("ts_init", DataType::Int64, true),
        Field::new("bid_price", DataType::Float64, true),
        Field::new("ask_price", DataType::Float64, true),
        Field::new("bid_size", DataType::Float64, true),
        Field::new("ask_size", DataType::Float64, true),
        Field::new("price", DataType::Float64, true),
        Field::new("size", DataType::Float64, true),
        Field::new("aggressor", DataType::Utf8, true),
        Field::new("trade_id", DataType::Utf8, true),
        Field::new("depth_json", DataType::Utf8, true),
    ])
}

/// Why a tick store could not be opened, written or read.
#[derive(Debug, Error)]
pub enum TickStoreError {
    /// The store directory or one of its files could not be read or written.
    #[error("cannot access tick store: {0}")]
    Io(#[from] std::io::Error),
    /// Abstract storage backend failure.
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// A `.parquet` file could not be decoded.
    #[error("parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// An Arrow array or batch could not be built.
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// A required column is missing.
    #[error("missing column: {0}")]
    MissingColumn(&'static str),
    /// A column had an unexpected data type.
    #[error("column {name} has type {got:?}, which is not usable here")]
    WrongType {
        /// Name of the column.
        name: &'static str,
        /// Actual data type found.
        got: DataType,
    },
    /// A row is not a valid tick.
    #[error("{file}: row {row}: {message}")]
    BadRow {
        /// Name of the file the row came from.
        file: String,
        /// Zero-based row index within that file.
        row: usize,
        /// Why the row is not a tick.
        message: String,
    },
}

impl From<TickStoreError> for PortError {
    fn from(error: TickStoreError) -> Self {
        PortError::Internal(error.to_string())
    }
}

/// One persisted order-book depth snapshot (a `kind = "depth"` tick row).
#[derive(Clone, Debug, PartialEq)]
pub struct DepthTick {
    /// Instrument the book belongs to.
    pub instrument: InstrumentId,
    /// When the snapshot was taken.
    pub ts_event: UnixNanos,
    /// The order-book snapshot.
    pub snapshot: DepthSnapshot,
}

#[derive(Clone, Debug)]
struct DecodedTickPartition {
    quotes: Vec<QuoteTick>,
    trades: Vec<TradeTick>,
    depth: Vec<DepthTick>,
}

#[derive(Clone, Debug)]
struct LazyTickPartition {
    rel_path: String,
    exchange: Option<Exchange>,
    hive_date: Option<NaiveDate>,
    symbol_hint: Option<String>,
}

#[derive(Debug)]
struct LazyTickIndex {
    fs: Arc<dyn LakehouseFs>,
    partitions: Vec<LazyTickPartition>,
    cache: Mutex<ByteLruCache<String, DecodedTickPartition>>,
    decoded_count: AtomicU64,
}

/// A view over a directory or object store of tick Parquet files (ADR 0030, gap 0013).
#[derive(Clone, Debug, Default)]
pub struct ParquetTickStore {
    quotes: Vec<QuoteTick>,
    trades: Vec<TradeTick>,
    depth: Vec<DepthTick>,
    lazy: Option<Arc<LazyTickIndex>>,
}

impl ParquetTickStore {
    /// Eagerly loads every `*.parquet` file under `{root}/ticks/`.
    ///
    /// For bounded-memory lazy loading over large datasets, prefer [`ParquetTickStore::open_lazy`]
    /// or [`ParquetTickStore::open_fs`].
    pub fn open(root: &Path) -> Result<Self, TickStoreError> {
        let dir = root.join(TICK_DIR);
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "parquet") {
                paths.push(path);
            }
        }
        paths.sort();
        let mut quotes = Vec::new();
        let mut trades = Vec::new();
        let mut depth = Vec::new();
        for path in &paths {
            read_file(path, &mut quotes, &mut trades, &mut depth)?;
        }
        quotes.sort_by_key(QuoteTick::ts_event);
        trades.sort_by_key(TradeTick::ts_event);
        depth.sort_by_key(|d| d.ts_event);
        Ok(Self {
            quotes,
            trades,
            depth,
            lazy: None,
        })
    }

    /// Opens an eager store off the async executor thread via `tokio::task::spawn_blocking`.
    pub async fn open_async(root: &Path) -> Result<Self, TickStoreError> {
        let root_buf = root.to_path_buf();
        tokio::task::spawn_blocking(move || Self::open(&root_buf))
            .await
            .map_err(|e| TickStoreError::Io(std::io::Error::other(e)))?
    }

    /// Indexes `{root}/ticks/` lazily without reading any `.parquet` payloads into RAM at open,
    /// using [`DEFAULT_CACHE_BYTES`] for the decoded partition LRU cache.
    pub fn open_lazy(root: &Path) -> Result<Self, TickStoreError> {
        Self::open_lazy_with_cache(root, DEFAULT_CACHE_BYTES)
    }

    /// Indexes `{root}/ticks/` (including Hive `exchange=/date=/symbol.parquet` layouts) lazily,
    /// bounding cached partition memory to `max_cache_bytes`.
    pub fn open_lazy_with_cache(
        root: &Path,
        max_cache_bytes: usize,
    ) -> Result<Self, TickStoreError> {
        let dir = root.join(TICK_DIR);
        if !dir.is_dir() {
            return Err(TickStoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("tick directory {} not found", dir.display()),
            )));
        }
        let mut abs_paths = Vec::new();
        collect_parquet_files_recursive(&dir, &mut abs_paths)?;
        abs_paths.sort();
        let mut keys = Vec::with_capacity(abs_paths.len());
        for abs in abs_paths {
            if let Ok(rel) = abs.strip_prefix(root) {
                let parts: Vec<String> = rel
                    .components()
                    .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
                    .collect();
                if !parts.is_empty() {
                    keys.push(parts.join("/"));
                }
            }
        }
        let partitions = keys
            .into_iter()
            .filter(|k| k.ends_with(".parquet"))
            .map(parse_tick_partition_key)
            .collect();
        Ok(Self {
            quotes: Vec::new(),
            trades: Vec::new(),
            depth: Vec::new(),
            lazy: Some(Arc::new(LazyTickIndex {
                fs: Arc::new(LocalFs::new(root)),
                partitions,
                cache: Mutex::new(ByteLruCache::new(max_cache_bytes)),
                decoded_count: AtomicU64::new(0),
            })),
        })
    }

    /// Indexes tick Parquet objects over any [`LakehouseFs`] implementation (`LocalFs`,
    /// [`crate::MemoryLakehouseFs`], or future object-store adapters) lazily with a byte-LRU cache.
    pub async fn open_fs(
        fs: Arc<dyn LakehouseFs>,
        max_cache_bytes: usize,
    ) -> Result<Self, TickStoreError> {
        let keys = fs.list(TICK_DIR).await?;
        let partitions: Vec<LazyTickPartition> = keys
            .into_iter()
            .filter(|k| k.ends_with(".parquet"))
            .map(parse_tick_partition_key)
            .collect();
        Ok(Self {
            quotes: Vec::new(),
            trades: Vec::new(),
            depth: Vec::new(),
            lazy: Some(Arc::new(LazyTickIndex {
                fs,
                partitions,
                cache: Mutex::new(ByteLruCache::new(max_cache_bytes)),
                decoded_count: AtomicU64::new(0),
            })),
        })
    }

    /// The quotes, trades and depth snapshots eagerly loaded, for tests and inspection.
    pub fn len(&self) -> (usize, usize, usize) {
        (self.quotes.len(), self.trades.len(), self.depth.len())
    }

    /// Number of partitions currently indexed (for lazy stores) or `0` when eager.
    pub fn indexed_partitions(&self) -> usize {
        self.lazy.as_ref().map_or(0, |l| l.partitions.len())
    }

    /// Number of Parquet partition decodes performed since opening (counts cache misses).
    pub fn partitions_decoded(&self) -> u64 {
        self.lazy
            .as_ref()
            .map_or(0, |l| l.decoded_count.load(Ordering::Relaxed))
    }

    /// Cache telemetry `(current_bytes, max_bytes, evictions)` when opened in lazy mode.
    pub fn cache_stats(&self) -> Option<(usize, usize, u64)> {
        self.lazy.as_ref().map(|l| {
            let guard = l.cache.lock().unwrap_or_else(|e| e.into_inner());
            (guard.current_bytes(), guard.max_bytes(), guard.evictions())
        })
    }

    /// Borrowed quotes and trades, for the canonical bridge in [`crate::canonical`].
    pub(crate) fn raw(&self) -> (&[QuoteTick], &[TradeTick]) {
        (&self.quotes, &self.trades)
    }

    /// Returns `true` when the store holds no ticks or indexed partitions.
    pub fn is_empty(&self) -> bool {
        if let Some(lazy) = &self.lazy {
            return lazy.partitions.is_empty();
        }
        self.quotes.is_empty() && self.trades.is_empty() && self.depth.is_empty()
    }

    fn check_held(&self) -> PortResult<()> {
        if self.is_empty() {
            return Err(PortError::Unsupported(
                "this store holds no tick data".into(),
            ));
        }
        Ok(())
    }

    async fn load_or_get_partition(
        lazy: &LazyTickIndex,
        rel_path: &str,
    ) -> PortResult<Arc<DecodedTickPartition>> {
        {
            let mut cache = lazy.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = cache.get(&rel_path.to_string()) {
                return Ok(hit);
            }
        }
        let raw = lazy
            .fs
            .get_bytes(rel_path)
            .await
            .map_err(TickStoreError::from)?;
        let byte_len = raw.len();
        let name = Path::new(rel_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let decoded = tokio::task::spawn_blocking(move || decode_tick_bytes(raw, &name))
            .await
            .map_err(|e| PortError::Internal(format!("tick decode task failed: {e}")))??;
        lazy.decoded_count.fetch_add(1, Ordering::Relaxed);
        let arc = Arc::new(decoded);
        let mut cache = lazy.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(rel_path.to_string(), Arc::clone(&arc), byte_len);
        Ok(arc)
    }
}

fn parse_tick_partition_key(rel_path: String) -> LazyTickPartition {
    let mut exchange = None;
    let mut hive_date = None;
    let mut is_hive = false;
    for seg in rel_path.split('/') {
        if let Some(ex_str) = seg.strip_prefix("exchange=") {
            exchange = Exchange::from_str(ex_str).ok();
            is_hive = true;
        } else if let Some(date_str) = seg.strip_prefix("date=") {
            hive_date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok();
            is_hive = true;
        }
    }
    let symbol_hint = if is_hive {
        Path::new(&rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|name| name.strip_suffix(".parquet"))
            .map(|stem| {
                stem.split_once(".part-")
                    .map_or(stem, |(sym, _)| sym)
                    .to_string()
            })
    } else {
        None
    };
    LazyTickPartition {
        rel_path,
        exchange,
        hive_date,
        symbol_hint,
    }
}

fn partition_matches_request(part: &LazyTickPartition, req: &TickRequest) -> bool {
    if let Some(ex) = part.exchange
        && ex != req.instrument().exchange()
    {
        return false;
    }
    if let Some(sym) = &part.symbol_hint
        && !sym.eq_ignore_ascii_case(req.instrument().symbol())
    {
        return false;
    }
    if let Some(d) = part.hive_date {
        // Hive `date=D` partitions are keyed by IST date (`UTC+05:30`); keep any date whose
        // conservative [D - 1d, D + 1d] window overlaps `[from, to)` so both IST and UTC writers work.
        let min_date = req
            .from()
            .map(|f| f.to_datetime().date_naive() - ChronoDuration::days(1));
        let max_date = req
            .to()
            .map(|t| t.to_datetime().date_naive() + ChronoDuration::days(1));
        if min_date.is_some_and(|lo| d < lo) || max_date.is_some_and(|hi| d > hi) {
            return false;
        }
    }
    true
}

fn in_range(t: UnixNanos, request: &TickRequest) -> bool {
    request.from().is_none_or(|f| t >= f) && request.to().is_none_or(|e| t < e)
}

#[async_trait]
impl TickReader for ParquetTickStore {
    async fn read_quotes(&self, request: &TickRequest) -> PortResult<Vec<QuoteTick>> {
        self.check_held()?;
        if let Some(lazy) = &self.lazy {
            let mut out = Vec::new();
            for part in &lazy.partitions {
                if !partition_matches_request(part, request) {
                    continue;
                }
                let decoded = Self::load_or_get_partition(lazy, &part.rel_path).await?;
                out.extend(
                    decoded
                        .quotes
                        .iter()
                        .filter(|q| {
                            q.instrument_id() == request.instrument()
                                && in_range(q.ts_event(), request)
                        })
                        .cloned(),
                );
            }
            out.sort_by_key(QuoteTick::ts_event);
            return Ok(out);
        }
        Ok(self
            .quotes
            .iter()
            .filter(|q| {
                q.instrument_id() == request.instrument() && in_range(q.ts_event(), request)
            })
            .cloned()
            .collect())
    }

    async fn read_trades(&self, request: &TickRequest) -> PortResult<Vec<TradeTick>> {
        self.check_held()?;
        if let Some(lazy) = &self.lazy {
            let mut out = Vec::new();
            for part in &lazy.partitions {
                if !partition_matches_request(part, request) {
                    continue;
                }
                let decoded = Self::load_or_get_partition(lazy, &part.rel_path).await?;
                out.extend(
                    decoded
                        .trades
                        .iter()
                        .filter(|t| {
                            t.instrument_id() == request.instrument()
                                && in_range(t.ts_event(), request)
                        })
                        .cloned(),
                );
            }
            out.sort_by_key(TradeTick::ts_event);
            return Ok(out);
        }
        Ok(self
            .trades
            .iter()
            .filter(|t| {
                t.instrument_id() == request.instrument() && in_range(t.ts_event(), request)
            })
            .cloned()
            .collect())
    }
}

/// The latest persisted order-book snapshot for an instrument, truncated to `levels`.
#[async_trait]
impl DepthReader for ParquetTickStore {
    async fn read_depth(&self, id: &InstrumentId, levels: usize) -> PortResult<DepthSnapshot> {
        if let Some(lazy) = &self.lazy {
            if lazy.partitions.is_empty() {
                return Err(PortError::Unsupported(
                    "this store holds no depth ticks".into(),
                ));
            }
            let mut matching_depth = Vec::new();
            for part in &lazy.partitions {
                if part.exchange.is_some_and(|e| e != id.exchange()) {
                    continue;
                }
                if part
                    .symbol_hint
                    .as_ref()
                    .is_some_and(|s| !s.eq_ignore_ascii_case(id.symbol()))
                {
                    continue;
                }
                let decoded = Self::load_or_get_partition(lazy, &part.rel_path).await?;
                matching_depth.extend(
                    decoded
                        .depth
                        .iter()
                        .filter(|tick| tick.instrument == *id)
                        .cloned(),
                );
            }
            matching_depth.sort_by_key(|d| d.ts_event);
            return match matching_depth.last() {
                Some(tick) => {
                    let mut snapshot = tick.snapshot.clone();
                    snapshot.bids.truncate(levels);
                    snapshot.asks.truncate(levels);
                    Ok(snapshot)
                }
                None => Err(PortError::Unsupported(format!(
                    "{id} has no order-book depth in this store"
                ))),
            };
        }
        if self.depth.is_empty() {
            return Err(PortError::Unsupported(
                "this store holds no depth ticks".into(),
            ));
        }
        let latest = self.depth.iter().rev().find(|tick| tick.instrument == *id);
        match latest {
            Some(tick) => {
                let mut snapshot = tick.snapshot.clone();
                snapshot.bids.truncate(levels);
                snapshot.asks.truncate(levels);
                Ok(snapshot)
            }
            None => Err(PortError::Unsupported(format!(
                "{id} has no order-book depth in this store"
            ))),
        }
    }
}

/// Writes `quotes` then `trades`, in the order given, as one tick file at `path`.
///
/// Creates the parent directory if needed and overwrites an existing file. The reader sorts by
/// `ts_event`, so the order here only decides ties.
pub fn write_tick_file(
    path: &Path,
    quotes: &[QuoteTick],
    trades: &[TradeTick],
) -> Result<(), TickStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut kinds = Vec::with_capacity(quotes.len() + trades.len());
    let mut symbols = Vec::with_capacity(quotes.len() + trades.len());
    let mut exchanges = Vec::with_capacity(quotes.len() + trades.len());
    let mut ts_events = Vec::with_capacity(quotes.len() + trades.len());
    let mut ts_inits = Vec::with_capacity(quotes.len() + trades.len());
    let mut bid_prices = Vec::with_capacity(quotes.len() + trades.len());
    let mut ask_prices = Vec::with_capacity(quotes.len() + trades.len());
    let mut bid_sizes = Vec::with_capacity(quotes.len() + trades.len());
    let mut ask_sizes = Vec::with_capacity(quotes.len() + trades.len());
    let mut prices = Vec::with_capacity(quotes.len() + trades.len());
    let mut sizes = Vec::with_capacity(quotes.len() + trades.len());
    let mut aggressors = Vec::with_capacity(quotes.len() + trades.len());
    let mut trade_ids = Vec::with_capacity(quotes.len() + trades.len());

    for q in quotes {
        kinds.push("quote");
        symbols.push(q.instrument_id().symbol().to_string());
        exchanges.push(exchange_str(q.instrument_id().exchange()));
        ts_events.push(q.ts_event().as_u64() as i64);
        ts_inits.push(Some(q.ts_init().as_u64() as i64));
        bid_prices.push(Some(q.bid_price()));
        ask_prices.push(Some(q.ask_price()));
        bid_sizes.push(Some(q.bid_size()));
        ask_sizes.push(Some(q.ask_size()));
        prices.push(None);
        sizes.push(None);
        aggressors.push(None);
        trade_ids.push(None);
    }
    for t in trades {
        kinds.push("trade");
        symbols.push(t.instrument_id().symbol().to_string());
        exchanges.push(exchange_str(t.instrument_id().exchange()));
        ts_events.push(t.ts_event().as_u64() as i64);
        ts_inits.push(Some(t.ts_init().as_u64() as i64));
        bid_prices.push(None);
        ask_prices.push(None);
        bid_sizes.push(None);
        ask_sizes.push(None);
        prices.push(Some(t.price()));
        sizes.push(Some(t.size()));
        aggressors.push(Some(aggressor_name(t.aggressor_side())));
        trade_ids.push(Some(t.trade_id().as_str()));
    }

    let ints = |values: Vec<i64>| -> ArrayRef { Arc::new(Int64Array::from(values)) };
    let opt_ints = |values: Vec<Option<i64>>| -> ArrayRef { Arc::new(Int64Array::from(values)) };
    let floats = |values: Vec<Option<f64>>| -> ArrayRef { Arc::new(Float64Array::from(values)) };
    let strings = |values: Vec<&str>| -> ArrayRef { Arc::new(StringArray::from(values)) };
    let owned_strings =
        |values: Vec<String>| -> ArrayRef { Arc::new(StringArray::from_iter_values(values)) };
    let opt_strings =
        |values: Vec<Option<&str>>| -> ArrayRef { Arc::new(StringArray::from(values)) };
    let opt_owned =
        |values: Vec<Option<String>>| -> ArrayRef { Arc::new(StringArray::from_iter(values)) };
    let null_depth_jsons = |n: usize| -> ArrayRef {
        Arc::new(StringArray::from_iter(std::iter::repeat_n(None::<&str>, n)))
    };

    let n = kinds.len();
    let columns: Vec<ArrayRef> = vec![
        strings(kinds),
        owned_strings(symbols),
        strings(exchanges),
        ints(ts_events),
        opt_ints(ts_inits),
        floats(bid_prices),
        floats(ask_prices),
        floats(bid_sizes),
        floats(ask_sizes),
        floats(prices),
        floats(sizes),
        opt_owned(aggressors),
        opt_strings(trade_ids),
        null_depth_jsons(n),
    ];
    let schema = Arc::new(tick_schema());
    let batch = RecordBatch::try_new(schema.clone(), columns)?;
    let mut writer = ArrowWriter::try_new(File::create(path)?, schema, None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

/// Serializes an order-book snapshot to the `depth_json` tick column.
fn depth_json(snapshot: &DepthSnapshot) -> String {
    let level = |levels: &[(Price, Quantity)]| -> Vec<serde_json::Value> {
        levels
            .iter()
            .map(|(price, qty)| {
                serde_json::json!([price.value().to_string(), qty.value().to_string()])
            })
            .collect()
    };
    serde_json::json!({
        "bids": level(&snapshot.bids),
        "asks": level(&snapshot.asks),
    })
    .to_string()
}

/// Parses a `depth_json` tick column value back into an exact-decimal snapshot.
fn parse_depth_json(raw: &str, file: &str, row: usize) -> Result<DepthSnapshot, TickStoreError> {
    let bad = |message: String| TickStoreError::BadRow {
        file: file.to_string(),
        row,
        message,
    };
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| bad(format!("invalid depth_json: {e}")))?;
    let level =
        |side: &serde_json::Value, name: &str| -> Result<Vec<(Price, Quantity)>, TickStoreError> {
            let arr = side
                .as_array()
                .ok_or_else(|| bad(format!("depth_json {name} is not an array")))?;
            let mut out = Vec::with_capacity(arr.len());
            for entry in arr {
                let pair = entry
                    .as_array()
                    .and_then(|p| (p.len() == 2).then_some(p))
                    .ok_or_else(|| {
                        bad(format!(
                            "depth_json {name} level is not a [price, qty] pair"
                        ))
                    })?;
                let price = Decimal::from_str(
                    pair[0]
                        .as_str()
                        .ok_or_else(|| bad("depth_json price is not a string".into()))?,
                )
                .map_err(|e| bad(format!("depth_json price parse: {e}")))?;
                let qty = Decimal::from_str(
                    pair[1]
                        .as_str()
                        .ok_or_else(|| bad("depth_json qty is not a string".into()))?,
                )
                .map_err(|e| bad(format!("depth_json qty parse: {e}")))?;
                let p = Price::try_new(price).map_err(|e| bad(format!("depth_json price: {e}")))?;
                let q = Quantity::try_new(qty).map_err(|e| bad(format!("depth_json qty: {e}")))?;
                out.push((p, q));
            }
            Ok(out)
        };
    let bids = level(
        value
            .get("bids")
            .ok_or_else(|| bad("depth_json has no bids".into()))?,
        "bids",
    )?;
    let asks = level(
        value
            .get("asks")
            .ok_or_else(|| bad("depth_json has no asks".into()))?,
        "asks",
    )?;
    Ok(DepthSnapshot {
        as_of: UnixNanos::from_u64(0),
        bids,
        asks,
    })
}

/// Writes `depth` order-book snapshots, in the order given, as one tick file at `path`.
pub fn write_depth_file(path: &Path, depth: &[DepthTick]) -> Result<(), TickStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut kinds = Vec::with_capacity(depth.len());
    let mut symbols = Vec::with_capacity(depth.len());
    let mut exchanges = Vec::with_capacity(depth.len());
    let mut ts_events = Vec::with_capacity(depth.len());
    let mut ts_inits = Vec::with_capacity(depth.len());
    let mut depth_jsons = Vec::with_capacity(depth.len());
    for tick in depth {
        kinds.push("depth");
        symbols.push(tick.instrument.symbol().to_string());
        exchanges.push(exchange_str(tick.instrument.exchange()));
        ts_events.push(tick.ts_event.as_u64() as i64);
        ts_inits.push(Some(tick.ts_event.as_u64() as i64));
        depth_jsons.push(Some(depth_json(&tick.snapshot)));
    }

    let ints = |values: Vec<i64>| -> ArrayRef { Arc::new(Int64Array::from(values)) };
    let opt_ints = |values: Vec<Option<i64>>| -> ArrayRef { Arc::new(Int64Array::from(values)) };
    let opt_owned =
        |values: Vec<Option<String>>| -> ArrayRef { Arc::new(StringArray::from_iter(values)) };
    let strings = |values: Vec<&str>| -> ArrayRef { Arc::new(StringArray::from(values)) };

    let empty_floats: Vec<Option<f64>> = vec![None; depth.len()];
    let floats = |values: Vec<Option<f64>>| -> ArrayRef { Arc::new(Float64Array::from(values)) };
    let null_strings = || -> ArrayRef {
        Arc::new(StringArray::from_iter(std::iter::repeat_n(
            None::<&str>,
            depth.len(),
        )))
    };

    let columns: Vec<ArrayRef> = vec![
        strings(kinds),
        Arc::new(StringArray::from_iter_values(symbols)),
        strings(exchanges),
        ints(ts_events),
        opt_ints(ts_inits),
        floats(empty_floats.clone()),
        floats(empty_floats.clone()),
        floats(empty_floats.clone()),
        floats(empty_floats.clone()),
        floats(empty_floats.clone()),
        floats(empty_floats.clone()),
        null_strings(),
        null_strings(),
        opt_owned(depth_jsons),
    ];
    let schema = Arc::new(tick_schema());
    let batch = RecordBatch::try_new(schema.clone(), columns)?;
    let mut writer = ArrowWriter::try_new(File::create(path)?, schema, None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

fn exchange_str(exchange: Exchange) -> &'static str {
    match exchange {
        Exchange::Nse => "NSE",
        Exchange::Bse => "BSE",
        Exchange::Nfo => "NFO",
        Exchange::Mcx => "MCX",
        Exchange::Cds => "CDS",
    }
}

fn aggressor_name(side: AggressorSide) -> String {
    serde_json::to_value(side)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "no_aggressor".to_string())
}

fn parse_aggressor(value: &str) -> Option<AggressorSide> {
    serde_json::from_value(serde_json::Value::String(value.to_string())).ok()
}

fn read_file(
    path: &Path,
    quotes: &mut Vec<QuoteTick>,
    trades: &mut Vec<TradeTick>,
    depth: &mut Vec<DepthTick>,
) -> Result<(), TickStoreError> {
    let file = File::open(path)?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let reader = builder.build()?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for batch in reader {
        append_batch(&batch?, &name, quotes, trades, depth)?;
    }
    Ok(())
}

fn decode_tick_bytes(raw: Vec<u8>, name: &str) -> Result<DecodedTickPartition, TickStoreError> {
    let builder = parquet_builder_from_bytes(raw)?;
    let reader = builder.build()?;
    let mut quotes = Vec::new();
    let mut trades = Vec::new();
    let mut depth = Vec::new();
    for batch in reader {
        append_batch(&batch?, name, &mut quotes, &mut trades, &mut depth)?;
    }
    quotes.sort_by_key(QuoteTick::ts_event);
    trades.sort_by_key(TradeTick::ts_event);
    depth.sort_by_key(|d| d.ts_event);
    Ok(DecodedTickPartition {
        quotes,
        trades,
        depth,
    })
}

fn append_batch(
    batch: &RecordBatch,
    file: &str,
    quotes: &mut Vec<QuoteTick>,
    trades: &mut Vec<TradeTick>,
    depth: &mut Vec<DepthTick>,
) -> Result<(), TickStoreError> {
    let schema = batch.schema();
    let column = |name: &'static str| -> Result<ArrayRef, TickStoreError> {
        let index = schema
            .index_of(name)
            .map_err(|_| TickStoreError::MissingColumn(name))?;
        Ok(batch.column(index).clone())
    };
    let utf8 = |name: &'static str| -> Result<StringArray, TickStoreError> {
        let array = column(name)?;
        match array.data_type() {
            DataType::Utf8 => Ok(array
                .as_any()
                .downcast_ref::<StringArray>()
                .expect("checked Utf8")
                .clone()),
            got => Err(TickStoreError::WrongType {
                name,
                got: got.clone(),
            }),
        }
    };
    let nanos = |name: &'static str| -> Result<Int64Array, TickStoreError> {
        let array = column(name)?;
        match array.data_type() {
            DataType::Int64 => Ok(array
                .as_any()
                .downcast_ref::<Int64Array>()
                .expect("checked Int64")
                .clone()),
            got => Err(TickStoreError::WrongType {
                name,
                got: got.clone(),
            }),
        }
    };
    let floats = |name: &'static str| -> Result<Float64Array, TickStoreError> {
        let array = column(name)?;
        match array.data_type() {
            DataType::Float64 => Ok(array
                .as_any()
                .downcast_ref::<Float64Array>()
                .expect("checked Float64")
                .clone()),
            got => Err(TickStoreError::WrongType {
                name,
                got: got.clone(),
            }),
        }
    };

    let kinds = utf8("kind")?;
    let symbols = utf8("symbol")?;
    let exchanges = utf8("exchange")?;
    let ts_events = nanos("ts_event")?;
    let ts_inits = nanos("ts_init")?;
    let bid_prices = floats("bid_price")?;
    let ask_prices = floats("ask_price")?;
    let bid_sizes = floats("bid_size")?;
    let ask_sizes = floats("ask_size")?;
    let prices = floats("price")?;
    let sizes = floats("size")?;
    let aggressors = utf8("aggressor")?;
    let trade_ids = utf8("trade_id")?;

    let depth_jsons = match batch.schema().index_of("depth_json") {
        Ok(_) => Some(utf8("depth_json")?),
        Err(_) => None,
    };

    let bad = |row: usize, message: String| TickStoreError::BadRow {
        file: file.to_string(),
        row,
        message,
    };
    let required_f64 =
        |array: &Float64Array, row: usize, name: &str| -> Result<f64, TickStoreError> {
            if array.is_null(row) {
                Err(bad(row, format!("{name} is null on a tick that needs it")))
            } else {
                Ok(array.value(row))
            }
        };

    for row in 0..batch.num_rows() {
        let exchange = Exchange::from_str(exchanges.value(row)).map_err(|_| {
            bad(
                row,
                format!("{} is not a known exchange", exchanges.value(row)),
            )
        })?;
        let instrument = InstrumentId::try_new(exchange, symbols.value(row))
            .map_err(|e| bad(row, e.to_string()))?;
        let wire_instrument = serde_json::to_value(&instrument).expect("an instrument serializes");
        let ts_event = UnixNanos::from_u64(ts_events.value(row) as u64);
        let ts_init = if ts_inits.is_null(row) {
            ts_event
        } else {
            UnixNanos::from_u64(ts_inits.value(row) as u64)
        };
        let wire_event = serde_json::to_value(ts_event).expect("a timestamp serializes");
        let wire_init = serde_json::to_value(ts_init).expect("a timestamp serializes");
        match kinds.value(row) {
            "quote" => {
                let value = serde_json::json!({
                    "instrument_id": wire_instrument,
                    "bid_price": required_f64(&bid_prices, row, "bid_price")?,
                    "ask_price": required_f64(&ask_prices, row, "ask_price")?,
                    "bid_size": required_f64(&bid_sizes, row, "bid_size")?,
                    "ask_size": required_f64(&ask_sizes, row, "ask_size")?,
                    "ts_event": wire_event,
                    "ts_init": wire_init,
                });
                let tick: QuoteTick = serde_json::from_value(value)
                    .map_err(|e| bad(row, format!("invalid quote: {e}")))?;
                quotes.push(tick);
            }
            "trade" => {
                let aggressor = if aggressors.is_null(row) {
                    return Err(bad(row, "aggressor is null on a trade".to_string()));
                } else {
                    parse_aggressor(aggressors.value(row)).ok_or_else(|| {
                        bad(
                            row,
                            format!("unknown aggressor {:?}", aggressors.value(row)),
                        )
                    })?
                };
                let trade_id = if trade_ids.is_null(row) {
                    return Err(bad(row, "trade_id is null on a trade".to_string()));
                } else {
                    TradeId::new(trade_ids.value(row))
                };
                let value = serde_json::json!({
                    "instrument_id": wire_instrument,
                    "price": required_f64(&prices, row, "price")?,
                    "size": required_f64(&sizes, row, "size")?,
                    "aggressor_side": serde_json::to_value(aggressor).expect("an aggressor serializes"),
                    "trade_id": trade_id.as_str(),
                    "ts_event": wire_event,
                    "ts_init": wire_init,
                });
                let tick: TradeTick = serde_json::from_value(value)
                    .map_err(|e| bad(row, format!("invalid trade: {e}")))?;
                trades.push(tick);
            }
            "depth" => {
                let depth_jsons = depth_jsons.as_ref().ok_or_else(|| {
                    bad(
                        row,
                        "depth_json column missing on a depth tick row".to_string(),
                    )
                })?;
                let raw = if depth_jsons.is_null(row) {
                    return Err(bad(row, "depth_json is null on a depth tick".to_string()));
                } else {
                    depth_jsons.value(row)
                };
                let mut snapshot = parse_depth_json(raw, file, row)?;
                snapshot.as_of = ts_event;
                depth.push(DepthTick {
                    instrument,
                    ts_event,
                    snapshot,
                });
            }
            other => return Err(bad(row, format!("unknown kind {other:?}"))),
        }
    }
    Ok(())
}
