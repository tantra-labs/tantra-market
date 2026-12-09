//! Minute-level intraday option-chain timeseries and continuous futures OI readers
//! (`tantra-market/docs/gaps/0020`).
//!
//! Provides exact-`Decimal` ports and Lakehouse v3 / Hive adapters for:
//! - [`IntradayChainTimeseriesReader`] over `derivatives/intraday_chain` (v3 CAS/views)
//!   or `{root}/option_chain/<expiry>/YYYY-MM-DD-HHMM.parquet` (preserving expired expiries),
//! - [`FuturesContinuousOiReader`] over `derivatives/futures_continuous_oi` (v3 CAS/views)
//!   or `{root}/futures_continuous_oi/*.parquet`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Mutex};

use arrow::array::{
    Array, ArrayRef, Date32Array, Decimal128Array, StringArray, TimestampMicrosecondArray,
    TimestampMillisecondArray, TimestampNanosecondArray, TimestampSecondArray,
};
use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use arrow::record_batch::RecordBatch;
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use parquet::arrow::ArrowWriter;
use rust_decimal::Decimal;
use tantra_core::OptionType;
use thiserror::Error;

use crate::lakehouse::{PRICE_PRECISION, PRICE_SCALE};
use crate::manifest::{ManifestError, ManifestResolver, arrow_utf8_array};
use crate::ports::{PortError, PortResult};
use crate::storage::{
    ByteLruCache, DEFAULT_CACHE_BYTES, LakehouseFs, LocalFs, StorageError,
    parquet_builder_from_bytes,
};

/// Days from 0001-01-01 to 1970-01-01 for Arrow `Date32` conversion.
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;

/// Default strike row inside a minute-level option-chain snapshot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntradayChainStrikeRow {
    /// UTC snapshot timestamp (`09:15`–`15:30` IST mapped to UTC).
    pub as_of: DateTime<Utc>,
    /// Underlying symbol (e.g. `"NIFTY"`, `"RELIANCE"`).
    pub underlying: String,
    /// Option expiry date (retains expired historical expiries for replay).
    pub expiry: NaiveDate,
    /// Strike price as exact `Decimal`.
    pub strike: Decimal,
    /// Option side (`Call` / `CE` or `Put` / `PE`).
    pub option_type: OptionType,
    /// Open interest in contracts.
    pub open_interest: Decimal,
    /// Session open-interest change in contracts.
    pub oi_change: Decimal,
    /// Optional implied volatility.
    pub implied_volatility: Option<Decimal>,
    /// Optional option delta.
    pub delta: Option<Decimal>,
    /// Optional option gamma.
    pub gamma: Option<Decimal>,
    /// Optional last-traded price (populated on live streams or enriched snapshots).
    pub ltp: Option<Decimal>,
}

/// One complete intraday option-chain snapshot for an `(underlying, expiry, as_of)` instant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntradayChainSnapshot {
    /// UTC timestamp when this chain snapshot was recorded.
    pub as_of: DateTime<Utc>,
    /// Underlying symbol (e.g. `"NIFTY"`).
    pub underlying: String,
    /// Option contract expiry date.
    pub expiry: NaiveDate,
    /// Optional underlying spot price at `as_of`.
    pub spot: Option<Decimal>,
    /// Strike rows belonging to this snapshot.
    pub strikes: Vec<IntradayChainStrikeRow>,
}

/// Intraday OI & Put-Call Ratio trajectory point derived from [`IntradayChainSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntradayChainOiSummaryPoint {
    /// UTC timestamp of this point.
    pub as_of: DateTime<Utc>,
    /// Underlying symbol.
    pub underlying: String,
    /// Expiry date.
    pub expiry: NaiveDate,
    /// Total call open interest across strikes.
    pub ce_oi: Decimal,
    /// Total put open interest across strikes.
    pub pe_oi: Decimal,
    /// Put-Call Ratio (`pe_oi / ce_oi`, or `0` when `ce_oi == 0`).
    pub pcr: Decimal,
    /// Net open-interest spread (`pe_oi - ce_oi`).
    pub pe_ce_oi_diff: Decimal,
}

/// ATM straddle premium decay trajectory point derived from [`IntradayChainSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntradayStraddlePoint {
    /// UTC timestamp of this point.
    pub as_of: DateTime<Utc>,
    /// Underlying symbol.
    pub underlying: String,
    /// Expiry date.
    pub expiry: NaiveDate,
    /// ATM strike chosen closest to spot (or central strike when spot is absent).
    pub atm_strike: Decimal,
    /// ATM Call last-traded price when available.
    pub ce_ltp: Option<Decimal>,
    /// ATM Put last-traded price when available.
    pub pe_ltp: Option<Decimal>,
    /// Combined ATM straddle premium (`ce_ltp + pe_ltp`) when both legs carry `ltp`.
    pub straddle_premium: Option<Decimal>,
    /// ATM Call implied volatility when available.
    pub ce_iv: Option<Decimal>,
    /// ATM Put implied volatility when available.
    pub pe_iv: Option<Decimal>,
}

/// Continuous near-month futures daily OI & carry record (`derivatives/futures_continuous_oi`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FuturesContinuousOiRow {
    /// Underlying symbol (e.g. `"NIFTY"`).
    pub underlying: String,
    /// Exchange code (e.g. `"NFO"`).
    pub exchange: String,
    /// Trading date (`YYYY-MM-DD`).
    pub trade_date: NaiveDate,
    /// Active near-month expiry date.
    pub near_expiry: NaiveDate,
    /// Next-month expiry date when present.
    pub next_expiry: Option<NaiveDate>,
    /// Underlying spot closing price.
    pub spot_close: Decimal,
    /// Near-month futures closing price.
    pub fut_close: Decimal,
    /// Daily futures price change percentage.
    pub price_chg_pct: Decimal,
    /// Total continuous open interest in contracts.
    pub oi_contracts: Decimal,
    /// Daily change in open interest in contracts.
    pub chg_in_oi: Decimal,
    /// Daily change in open interest percentage.
    pub oi_chg_pct: Decimal,
    /// Futures basis percentage `(fut - spot) / spot * 100`.
    pub basis_pct: Decimal,
    /// Annualized cost-of-carry percentage.
    pub annualized_carry_pct: Decimal,
    /// Optional four-quadrant buildup classification label.
    pub buildup: Option<String>,
}

/// Summarizes intraday CE/PE OI, PCR, and `PE - CE` diff across ordered [`IntradayChainSnapshot`]s.
pub fn summarize_intraday_oi(
    snapshots: &[IntradayChainSnapshot],
) -> Vec<IntradayChainOiSummaryPoint> {
    let mut out = Vec::with_capacity(snapshots.len());
    for snap in snapshots {
        let mut ce_oi = Decimal::ZERO;
        let mut pe_oi = Decimal::ZERO;
        for row in &snap.strikes {
            match row.option_type {
                OptionType::Call => ce_oi += row.open_interest,
                OptionType::Put => pe_oi += row.open_interest,
            }
        }
        let pcr = if ce_oi > Decimal::ZERO {
            (pe_oi / ce_oi).round_dp(4)
        } else {
            Decimal::ZERO
        };
        let pe_ce_oi_diff = (pe_oi - ce_oi).round_dp(4);
        out.push(IntradayChainOiSummaryPoint {
            as_of: snap.as_of,
            underlying: snap.underlying.clone(),
            expiry: snap.expiry,
            ce_oi: ce_oi.round_dp(4),
            pe_oi: pe_oi.round_dp(4),
            pcr,
            pe_ce_oi_diff,
        });
    }
    out
}

/// Extracts ATM straddle premium & IV decay across ordered [`IntradayChainSnapshot`]s.
pub fn extract_intraday_straddle(
    snapshots: &[IntradayChainSnapshot],
    spot_hint: Option<Decimal>,
) -> Vec<IntradayStraddlePoint> {
    let mut out = Vec::with_capacity(snapshots.len());
    for snap in snapshots {
        if snap.strikes.is_empty() {
            continue;
        }
        let unique_strikes: BTreeSet<Decimal> = snap.strikes.iter().map(|s| s.strike).collect();
        let ref_spot = snap.spot.or(spot_hint);
        let atm_strike = match ref_spot {
            Some(spot) => unique_strikes
                .iter()
                .copied()
                .min_by_key(|k| (*k - spot).abs())
                .unwrap_or(Decimal::ZERO),
            None => {
                let strikes_vec: Vec<Decimal> = unique_strikes.into_iter().collect();
                strikes_vec[strikes_vec.len() / 2]
            }
        };
        let ce = snap
            .strikes
            .iter()
            .find(|r| r.strike == atm_strike && r.option_type == OptionType::Call);
        let pe = snap
            .strikes
            .iter()
            .find(|r| r.strike == atm_strike && r.option_type == OptionType::Put);
        let ce_ltp = ce.and_then(|r| r.ltp);
        let pe_ltp = pe.and_then(|r| r.ltp);
        let straddle_premium = match (ce_ltp, pe_ltp) {
            (Some(c), Some(p)) => Some((c + p).round_dp(4)),
            _ => None,
        };
        out.push(IntradayStraddlePoint {
            as_of: snap.as_of,
            underlying: snap.underlying.clone(),
            expiry: snap.expiry,
            atm_strike,
            ce_ltp,
            pe_ltp,
            straddle_premium,
            ce_iv: ce.and_then(|r| r.implied_volatility),
            pe_iv: pe.and_then(|r| r.implied_volatility),
        });
    }
    out
}

/// Errors emitted while reading or writing intraday chain / futures continuous OI datasets.
#[derive(Debug, Error)]
pub enum DerivativesStoreError {
    /// Filesystem I/O failure.
    #[error("derivatives store I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Abstract storage backend error.
    #[error("derivatives storage error: {0}")]
    Storage(#[from] StorageError),
    /// Parquet decode/encode error.
    #[error("derivatives parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// Arrow record-batch decode/encode error.
    #[error("derivatives arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// Lakehouse manifest error.
    #[error("derivatives manifest error: {0}")]
    Manifest(#[from] ManifestError),
    /// Required column is missing.
    #[error("missing column: {0}")]
    MissingColumn(&'static str),
    /// Column had an unexpected Arrow data type.
    #[error("column {name} has unexpected Arrow type {got:?}")]
    WrongType {
        /// Column name.
        name: &'static str,
        /// Actual Arrow data type.
        got: DataType,
    },
    /// Invalid cell value in a derivatives Parquet table.
    #[error("invalid value {value:?} in column {column}")]
    BadValue {
        /// Column name.
        column: &'static str,
        /// Offending raw value.
        value: String,
    },
}

impl From<DerivativesStoreError> for PortError {
    fn from(error: DerivativesStoreError) -> Self {
        PortError::Internal(error.to_string())
    }
}

/// Port for reading minute-level intraday option-chain OI and straddle timeseries
/// (`derivatives/intraday_chain`, legacy `{root}/option_chain/`, or live streams).
#[async_trait]
pub trait IntradayChainTimeseriesReader: Send + Sync {
    /// Returns chronological snapshots for `(underlying, expiry)` with `from <= as_of <= to`.
    async fn read_intraday_chain_timeseries(
        &self,
        underlying: &str,
        expiry: NaiveDate,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> PortResult<Vec<IntradayChainSnapshot>>;

    /// Lists every available expiry date (including expired historical expiries) for `underlying`.
    async fn list_intraday_chain_expiries(&self, underlying: &str) -> PortResult<Vec<NaiveDate>>;
}

/// Port for reading continuous near-month rolling futures OI & carry series
/// (`derivatives/futures_continuous_oi`).
#[async_trait]
pub trait FuturesContinuousOiReader: Send + Sync {
    /// Returns ascending `trade_date` continuous futures OI rows for `underlying`
    /// within `[from, to]`, optionally capped to the most recent `limit` sessions.
    async fn read_futures_continuous_oi(
        &self,
        underlying: &str,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        limit: Option<usize>,
    ) -> PortResult<Vec<FuturesContinuousOiRow>>;
}

/// Arrow schema for minute-level `derivatives/intraday_chain` Parquet files.
pub fn intraday_chain_schema() -> Schema {
    let dec = DataType::Decimal128(PRICE_PRECISION, PRICE_SCALE);
    Schema::new(vec![
        Field::new(
            "as_of",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            false,
        ),
        Field::new("underlying", DataType::Utf8, false),
        Field::new("expiry", DataType::Date32, false),
        Field::new("strike", dec.clone(), false),
        Field::new("option_type", DataType::Utf8, false),
        Field::new("open_interest", dec.clone(), false),
        Field::new("oi_change", dec.clone(), false),
        Field::new("implied_volatility", dec.clone(), true),
        Field::new("delta", dec.clone(), true),
        Field::new("gamma", dec.clone(), true),
        Field::new("ltp", dec, true),
    ])
}

/// Arrow schema for continuous near-month `derivatives/futures_continuous_oi` Parquet files.
pub fn futures_continuous_oi_schema() -> Schema {
    let dec = DataType::Decimal128(PRICE_PRECISION, PRICE_SCALE);
    Schema::new(vec![
        Field::new("underlying", DataType::Utf8, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("trade_date", DataType::Date32, false),
        Field::new("near_expiry", DataType::Utf8, false),
        Field::new("next_expiry", DataType::Utf8, true),
        Field::new("spot_close", dec.clone(), false),
        Field::new("fut_close", dec.clone(), false),
        Field::new("price_chg_pct", dec.clone(), false),
        Field::new("oi_contracts", dec.clone(), false),
        Field::new("chg_in_oi", dec.clone(), false),
        Field::new("oi_chg_pct", dec.clone(), false),
        Field::new("basis_pct", dec.clone(), false),
        Field::new("annualized_carry_pct", dec, false),
        Field::new("buildup", DataType::Utf8, true),
    ])
}

/// Builds a [`RecordBatch`] conforming to [`intraday_chain_schema`] for persistence or CAS export.
pub fn intraday_chain_batch(
    rows: &[IntradayChainStrikeRow],
) -> Result<RecordBatch, DerivativesStoreError> {
    let ts: Vec<i64> = rows.iter().map(|r| r.as_of.timestamp_micros()).collect();
    let underlyings: Vec<&str> = rows.iter().map(|r| r.underlying.as_str()).collect();
    let expiries: Vec<i32> = rows
        .iter()
        .map(|r| date_to_days_since_epoch(r.expiry))
        .collect();
    let strikes = dec_col(rows.iter().map(|r| Some(r.strike)))?;
    let opt_types: Vec<&str> = rows
        .iter()
        .map(|r| match r.option_type {
            OptionType::Call => "CE",
            OptionType::Put => "PE",
        })
        .collect();
    let ois = dec_col(rows.iter().map(|r| Some(r.open_interest)))?;
    let oi_chgs = dec_col(rows.iter().map(|r| Some(r.oi_change)))?;
    let ivs = dec_col(rows.iter().map(|r| r.implied_volatility))?;
    let deltas = dec_col(rows.iter().map(|r| r.delta))?;
    let gammas = dec_col(rows.iter().map(|r| r.gamma))?;
    let ltps = dec_col(rows.iter().map(|r| r.ltp))?;

    let cols: Vec<ArrayRef> = vec![
        Arc::new(TimestampMicrosecondArray::from(ts).with_timezone("UTC")),
        Arc::new(StringArray::from(underlyings)),
        Arc::new(Date32Array::from(expiries)),
        strikes,
        Arc::new(StringArray::from(opt_types)),
        ois,
        oi_chgs,
        ivs,
        deltas,
        gammas,
        ltps,
    ];
    Ok(RecordBatch::try_new(
        Arc::new(intraday_chain_schema()),
        cols,
    )?)
}

/// Writes `rows` as a Parquet file at `path` using [`intraday_chain_schema`].
pub fn write_intraday_chain_file(
    path: &Path,
    rows: &[IntradayChainStrikeRow],
) -> Result<(), DerivativesStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let batch = intraday_chain_batch(rows)?;
    let mut writer = ArrowWriter::try_new(File::create(path)?, batch.schema(), None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

/// Builds a [`RecordBatch`] conforming to [`futures_continuous_oi_schema`].
pub fn futures_continuous_oi_batch(
    rows: &[FuturesContinuousOiRow],
) -> Result<RecordBatch, DerivativesStoreError> {
    let underlyings: Vec<&str> = rows.iter().map(|r| r.underlying.as_str()).collect();
    let exchanges: Vec<&str> = rows.iter().map(|r| r.exchange.as_str()).collect();
    let trade_dates: Vec<i32> = rows
        .iter()
        .map(|r| date_to_days_since_epoch(r.trade_date))
        .collect();
    let near_expiries: Vec<String> = rows.iter().map(|r| r.near_expiry.to_string()).collect();
    let next_expiries: Vec<Option<String>> = rows
        .iter()
        .map(|r| r.next_expiry.map(|d| d.to_string()))
        .collect();
    let buildups: Vec<Option<&str>> = rows.iter().map(|r| r.buildup.as_deref()).collect();

    let cols: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from(underlyings)),
        Arc::new(StringArray::from(exchanges)),
        Arc::new(Date32Array::from(trade_dates)),
        Arc::new(StringArray::from_iter_values(near_expiries)),
        Arc::new(StringArray::from_iter(next_expiries)),
        dec_col(rows.iter().map(|r| Some(r.spot_close)))?,
        dec_col(rows.iter().map(|r| Some(r.fut_close)))?,
        dec_col(rows.iter().map(|r| Some(r.price_chg_pct)))?,
        dec_col(rows.iter().map(|r| Some(r.oi_contracts)))?,
        dec_col(rows.iter().map(|r| Some(r.chg_in_oi)))?,
        dec_col(rows.iter().map(|r| Some(r.oi_chg_pct)))?,
        dec_col(rows.iter().map(|r| Some(r.basis_pct)))?,
        dec_col(rows.iter().map(|r| Some(r.annualized_carry_pct)))?,
        Arc::new(StringArray::from(buildups)),
    ];
    Ok(RecordBatch::try_new(
        Arc::new(futures_continuous_oi_schema()),
        cols,
    )?)
}

/// Writes `rows` as a Parquet file at `path` using [`futures_continuous_oi_schema`].
pub fn write_futures_continuous_oi_file(
    path: &Path,
    rows: &[FuturesContinuousOiRow],
) -> Result<(), DerivativesStoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let batch = futures_continuous_oi_batch(rows)?;
    let mut writer = ArrowWriter::try_new(File::create(path)?, batch.schema(), None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

/// Lazy, byte-LRU-cached Lakehouse v3 & bridge-fallback reader for
/// `derivatives/intraday_chain` and `derivatives/futures_continuous_oi`.
#[derive(Debug)]
pub struct LakehouseDerivativesReader {
    fs: Arc<dyn LakehouseFs>,
    reference: Option<String>,
    legacy_fallback: bool,
    chain_cache: Mutex<ByteLruCache<String, Vec<IntradayChainStrikeRow>>>,
    futures_cache: Mutex<ByteLruCache<String, Vec<FuturesContinuousOiRow>>>,
}

impl LakehouseDerivativesReader {
    /// Creates a lazy reader rooted at `root` with default options (`legacy_fallback = true`).
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self::from_fs(Arc::new(LocalFs::new(root.as_ref())), DEFAULT_CACHE_BYTES)
    }

    /// Creates a lazy reader backed by any [`LakehouseFs`] implementation with explicit cache cap.
    pub fn from_fs(fs: Arc<dyn LakehouseFs>, max_cache_bytes: usize) -> Self {
        Self {
            fs,
            reference: None,
            legacy_fallback: true,
            chain_cache: Mutex::new(ByteLruCache::new(max_cache_bytes)),
            futures_cache: Mutex::new(ByteLruCache::new(max_cache_bytes)),
        }
    }

    /// Pins v3 reads to `refs/tags/<tag>` or a 64-hex commit SHA.
    #[must_use]
    pub fn with_ref(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }

    /// Enables or disables reading uncompacted `{root}/option_chain/` / `{root}/futures_continuous_oi/`.
    #[must_use]
    pub fn with_legacy_fallback(mut self, enabled: bool) -> Self {
        self.legacy_fallback = enabled;
        self
    }

    async fn has_any_v3_layout(&self) -> Result<bool, StorageError> {
        Ok(!self.fs.list("refs").await?.is_empty()
            || !self.fs.list("commits").await?.is_empty()
            || !self.fs.list("trees").await?.is_empty()
            || !self.fs.list("views").await?.is_empty())
    }

    async fn resolve_intraday_chain_keys(
        &self,
        expiry_filter: Option<NaiveDate>,
    ) -> Result<(bool, Vec<String>), DerivativesStoreError> {
        let mut keys = Vec::new();
        let has_v3 = self.has_any_v3_layout().await?;
        let bucket_filter = expiry_filter.map(|e| format!("expiry={e}"));
        if has_v3 {
            let (_, pairs) = ManifestResolver::resolve_partition_entries_fs(
                self.fs.as_ref(),
                "derivatives",
                "intraday_chain",
                None,
                None,
                None,
                bucket_filter.as_deref(),
                self.reference.as_deref(),
            )
            .await?;
            for (_, rel) in pairs {
                keys.push(rel);
            }
        }
        if keys.is_empty() {
            let prefix = match expiry_filter {
                Some(e) => format!("derivatives/intraday_chain/expiry={e}"),
                None => "derivatives/intraday_chain".to_string(),
            };
            for k in self.fs.list(&prefix).await? {
                if k.ends_with(".parquet") {
                    keys.push(k);
                }
            }
        }
        let mut found_store = has_v3 || !keys.is_empty();
        if keys.is_empty() && self.legacy_fallback && self.reference.is_none() {
            let legacy_all = self.fs.list("option_chain").await?;
            if !legacy_all.is_empty() {
                found_store = true;
            }
            let prefix = match expiry_filter {
                Some(e) => format!("option_chain/{e}/"),
                None => "option_chain/".to_string(),
            };
            for k in legacy_all {
                if k.starts_with(&prefix) && is_snapshot_parquet(&k) {
                    keys.push(k);
                }
            }
        }
        keys.sort();
        keys.dedup();
        Ok((found_store, keys))
    }

    async fn resolve_futures_oi_keys(
        &self,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    ) -> Result<(bool, Vec<String>), DerivativesStoreError> {
        let mut keys = Vec::new();
        let has_v3 = self.has_any_v3_layout().await?;
        if has_v3 {
            let (_, pairs) = ManifestResolver::resolve_partition_entries_fs(
                self.fs.as_ref(),
                "derivatives",
                "futures_continuous_oi",
                None,
                None,
                None,
                None,
                self.reference.as_deref(),
            )
            .await?;
            for (entry, rel) in pairs {
                let lo = entry.min_ts.date_naive();
                let hi = entry.max_ts.date_naive();
                if from.is_some_and(|f| hi < f) || to.is_some_and(|t| lo > t) {
                    continue;
                }
                keys.push(rel);
            }
        }
        if keys.is_empty() {
            for k in self.fs.list("derivatives/futures_continuous_oi").await? {
                if k.ends_with(".parquet") {
                    keys.push(k);
                }
            }
        }
        let mut found_store = has_v3 || !keys.is_empty();
        if keys.is_empty() && self.legacy_fallback && self.reference.is_none() {
            let legacy = self.fs.list("futures_continuous_oi").await?;
            if !legacy.is_empty() {
                found_store = true;
            }
            for k in legacy {
                if k.ends_with(".parquet") {
                    keys.push(k);
                }
            }
        }
        keys.sort();
        keys.dedup();
        Ok((found_store, keys))
    }

    async fn load_chain_key(&self, rel_path: &str) -> PortResult<Arc<Vec<IntradayChainStrikeRow>>> {
        {
            let mut guard = self.chain_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = guard.get(&rel_path.to_string()) {
                return Ok(hit);
            }
        }
        let raw = self
            .fs
            .get_bytes(rel_path)
            .await
            .map_err(DerivativesStoreError::from)?;
        let byte_len = raw.len();
        let decoded = tokio::task::spawn_blocking(move || decode_intraday_chain_bytes(raw))
            .await
            .map_err(|e| PortError::Internal(format!("intraday chain decode failed: {e}")))??;
        let arc = Arc::new(decoded);
        let mut guard = self.chain_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(rel_path.to_string(), Arc::clone(&arc), byte_len);
        Ok(arc)
    }

    async fn load_futures_key(
        &self,
        rel_path: &str,
    ) -> PortResult<Arc<Vec<FuturesContinuousOiRow>>> {
        {
            let mut guard = self.futures_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hit) = guard.get(&rel_path.to_string()) {
                return Ok(hit);
            }
        }
        let raw = self
            .fs
            .get_bytes(rel_path)
            .await
            .map_err(DerivativesStoreError::from)?;
        let byte_len = raw.len();
        let decoded = tokio::task::spawn_blocking(move || decode_futures_continuous_oi_bytes(raw))
            .await
            .map_err(|e| PortError::Internal(format!("futures OI decode failed: {e}")))??;
        let arc = Arc::new(decoded);
        let mut guard = self.futures_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(rel_path.to_string(), Arc::clone(&arc), byte_len);
        Ok(arc)
    }
}

fn is_snapshot_parquet(rel_path: &str) -> bool {
    if !rel_path.ends_with(".parquet") {
        return false;
    }
    let name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name != "chain_as_of.parquet" && name != "gex_series.parquet"
}

#[async_trait]
impl IntradayChainTimeseriesReader for LakehouseDerivativesReader {
    async fn read_intraday_chain_timeseries(
        &self,
        underlying: &str,
        expiry: NaiveDate,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> PortResult<Vec<IntradayChainSnapshot>> {
        let (found_store, keys) = self
            .resolve_intraday_chain_keys(Some(expiry))
            .await
            .map_err(PortError::from)?;
        if !found_store && keys.is_empty() {
            return Err(PortError::Unsupported(
                "no derivatives/intraday_chain dataset found".into(),
            ));
        }

        let mut grouped: BTreeMap<DateTime<Utc>, Vec<IntradayChainStrikeRow>> = BTreeMap::new();
        for key in keys {
            let rows = self.load_chain_key(&key).await?;
            for row in rows.iter() {
                if !row.underlying.eq_ignore_ascii_case(underlying) || row.expiry != expiry {
                    continue;
                }
                if from.is_some_and(|f| row.as_of < f) || to.is_some_and(|t| row.as_of > t) {
                    continue;
                }
                grouped.entry(row.as_of).or_default().push(row.clone());
            }
        }

        Ok(grouped
            .into_iter()
            .map(|(as_of, mut strikes)| {
                strikes.sort_by(|a, b| {
                    let ot = |o: OptionType| match o {
                        OptionType::Call => 0u8,
                        OptionType::Put => 1u8,
                    };
                    a.strike
                        .cmp(&b.strike)
                        .then_with(|| ot(a.option_type).cmp(&ot(b.option_type)))
                });
                IntradayChainSnapshot {
                    as_of,
                    underlying: underlying.to_ascii_uppercase(),
                    expiry,
                    spot: None,
                    strikes,
                }
            })
            .collect())
    }

    async fn list_intraday_chain_expiries(&self, underlying: &str) -> PortResult<Vec<NaiveDate>> {
        let (found_store, keys) = self
            .resolve_intraday_chain_keys(None)
            .await
            .map_err(PortError::from)?;
        if !found_store && keys.is_empty() {
            return Err(PortError::Unsupported(
                "no derivatives/intraday_chain dataset found".into(),
            ));
        }
        let mut expiries = BTreeSet::new();
        for key in keys {
            let rows = self.load_chain_key(&key).await?;
            for row in rows.iter() {
                if row.underlying.eq_ignore_ascii_case(underlying) {
                    expiries.insert(row.expiry);
                }
            }
        }
        Ok(expiries.into_iter().collect())
    }
}

#[async_trait]
impl FuturesContinuousOiReader for LakehouseDerivativesReader {
    async fn read_futures_continuous_oi(
        &self,
        underlying: &str,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        limit: Option<usize>,
    ) -> PortResult<Vec<FuturesContinuousOiRow>> {
        let (found_store, keys) = self
            .resolve_futures_oi_keys(from, to)
            .await
            .map_err(PortError::from)?;
        if !found_store && keys.is_empty() {
            return Err(PortError::Unsupported(
                "no derivatives/futures_continuous_oi dataset found".into(),
            ));
        }

        let mut deduped: BTreeMap<NaiveDate, FuturesContinuousOiRow> = BTreeMap::new();
        for key in keys {
            let rows = self.load_futures_key(&key).await?;
            for row in rows.iter() {
                if !row.underlying.eq_ignore_ascii_case(underlying) {
                    continue;
                }
                if from.is_some_and(|f| row.trade_date < f)
                    || to.is_some_and(|t| row.trade_date > t)
                {
                    continue;
                }
                deduped.insert(row.trade_date, row.clone());
            }
        }
        let mut out: Vec<FuturesContinuousOiRow> = deduped.into_values().collect();
        if let Some(lim) = limit
            && out.len() > lim
        {
            let drop_count = out.len() - lim;
            out.drain(..drop_count);
        }
        Ok(out)
    }
}

fn dec_col<I>(values: I) -> Result<ArrayRef, DerivativesStoreError>
where
    I: Iterator<Item = Option<Decimal>>,
{
    let scale_factor = Decimal::from(10_i128.pow(PRICE_SCALE as u32));
    let raw: Vec<Option<i128>> = values
        .map(|opt| opt.map(|d| (d * scale_factor).round_dp(0).mantissa()))
        .collect();
    let arr = Decimal128Array::from(raw).with_precision_and_scale(PRICE_PRECISION, PRICE_SCALE)?;
    Ok(Arc::new(arr))
}

fn date_to_days_since_epoch(date: NaiveDate) -> i32 {
    use chrono::Datelike;
    (i64::from(date.num_days_from_ce()) - UNIX_EPOCH_DAYS_FROM_CE) as i32
}

fn decode_intraday_chain_bytes(
    raw: Vec<u8>,
) -> Result<Vec<IntradayChainStrikeRow>, DerivativesStoreError> {
    let builder = parquet_builder_from_bytes(raw)?;
    let reader = builder.build()?;
    let mut out = Vec::new();
    for batch_res in reader {
        let batch = batch_res?;
        let schema = batch.schema();
        let req_idx = |name: &'static str| {
            schema
                .index_of(name)
                .map_err(|_| DerivativesStoreError::MissingColumn(name))
        };
        let as_ofs = read_ts_col(batch.column(req_idx("as_of")?).as_ref(), "as_of")?;
        let underlyings =
            arrow_utf8_array(batch.column(req_idx("underlying")?).as_ref()).map_err(|_| {
                DerivativesStoreError::WrongType {
                    name: "underlying",
                    got: batch
                        .column(schema.index_of("underlying").unwrap())
                        .data_type()
                        .clone(),
                }
            })?;
        let expiries = read_date_col(batch.column(req_idx("expiry")?).as_ref(), "expiry")?;
        let strikes = read_dec_col(batch.column(req_idx("strike")?).as_ref(), "strike")?;
        let option_types = arrow_utf8_array(batch.column(req_idx("option_type")?).as_ref())
            .map_err(|_| DerivativesStoreError::WrongType {
                name: "option_type",
                got: batch
                    .column(schema.index_of("option_type").unwrap())
                    .data_type()
                    .clone(),
            })?;
        let open_interests = read_dec_col(
            batch.column(req_idx("open_interest")?).as_ref(),
            "open_interest",
        )?;
        let oi_changes = read_dec_col(batch.column(req_idx("oi_change")?).as_ref(), "oi_change")?;

        let opt_dec =
            |name: &'static str| -> Result<Option<Vec<Option<Decimal>>>, DerivativesStoreError> {
                match schema.index_of(name) {
                    Ok(idx) => Ok(Some(read_dec_col(batch.column(idx).as_ref(), name)?)),
                    Err(_) => Ok(None),
                }
            };
        let ivs = opt_dec("implied_volatility")?;
        let deltas = opt_dec("delta")?;
        let gammas = opt_dec("gamma")?;
        let ltps = opt_dec("ltp")?;

        for row in 0..batch.num_rows() {
            if underlyings.is_null(row) || option_types.is_null(row) {
                continue;
            }
            let Some(expiry) = expiries[row] else {
                continue;
            };
            let Some(strike) = strikes[row] else {
                continue;
            };
            let Some(open_interest) = open_interests[row] else {
                continue;
            };
            let oi_change = oi_changes[row].unwrap_or(Decimal::ZERO);
            let ot_str = option_types.value(row);
            let option_type = parse_option_type(ot_str)?;
            out.push(IntradayChainStrikeRow {
                as_of: as_ofs[row],
                underlying: underlyings.value(row).to_string(),
                expiry,
                strike,
                option_type,
                open_interest,
                oi_change,
                implied_volatility: ivs.as_ref().and_then(|v| v[row]),
                delta: deltas.as_ref().and_then(|v| v[row]),
                gamma: gammas.as_ref().and_then(|v| v[row]),
                ltp: ltps.as_ref().and_then(|v| v[row]),
            });
        }
    }
    Ok(out)
}

fn decode_futures_continuous_oi_bytes(
    raw: Vec<u8>,
) -> Result<Vec<FuturesContinuousOiRow>, DerivativesStoreError> {
    let builder = parquet_builder_from_bytes(raw)?;
    let reader = builder.build()?;
    let mut out = Vec::new();
    for batch_res in reader {
        let batch = batch_res?;
        let schema = batch.schema();
        let req_idx = |name: &'static str| {
            schema
                .index_of(name)
                .map_err(|_| DerivativesStoreError::MissingColumn(name))
        };
        let req_utf8 = |name: &'static str| -> Result<StringArray, DerivativesStoreError> {
            let idx = req_idx(name)?;
            arrow_utf8_array(batch.column(idx).as_ref()).map_err(|_| {
                DerivativesStoreError::WrongType {
                    name,
                    got: batch.column(idx).data_type().clone(),
                }
            })
        };
        let underlyings = req_utf8("underlying")?;
        let exchanges = req_utf8("exchange")?;
        let trade_dates =
            read_date_col(batch.column(req_idx("trade_date")?).as_ref(), "trade_date")?;
        let near_expiries = read_date_col(
            batch.column(req_idx("near_expiry")?).as_ref(),
            "near_expiry",
        )?;
        let next_expiries = match schema.index_of("next_expiry") {
            Ok(idx) => Some(read_date_col(batch.column(idx).as_ref(), "next_expiry")?),
            Err(_) => None,
        };
        let spot_closes =
            read_dec_col(batch.column(req_idx("spot_close")?).as_ref(), "spot_close")?;
        let fut_closes = read_dec_col(batch.column(req_idx("fut_close")?).as_ref(), "fut_close")?;
        let price_chg_pcts = read_dec_col(
            batch.column(req_idx("price_chg_pct")?).as_ref(),
            "price_chg_pct",
        )?;
        let oi_contracts = read_dec_col(
            batch.column(req_idx("oi_contracts")?).as_ref(),
            "oi_contracts",
        )?;
        let chg_in_ois = read_dec_col(batch.column(req_idx("chg_in_oi")?).as_ref(), "chg_in_oi")?;
        let oi_chg_pcts =
            read_dec_col(batch.column(req_idx("oi_chg_pct")?).as_ref(), "oi_chg_pct")?;
        let basis_pcts = read_dec_col(batch.column(req_idx("basis_pct")?).as_ref(), "basis_pct")?;
        let carries = read_dec_col(
            batch.column(req_idx("annualized_carry_pct")?).as_ref(),
            "annualized_carry_pct",
        )?;
        let buildups = match schema.index_of("buildup") {
            Ok(idx) => Some(arrow_utf8_array(batch.column(idx).as_ref()).map_err(|_| {
                DerivativesStoreError::WrongType {
                    name: "buildup",
                    got: batch.column(idx).data_type().clone(),
                }
            })?),
            Err(_) => None,
        };

        for row in 0..batch.num_rows() {
            if underlyings.is_null(row) || exchanges.is_null(row) {
                continue;
            }
            let Some(trade_date) = trade_dates[row] else {
                continue;
            };
            let Some(near_expiry) = near_expiries[row] else {
                continue;
            };
            let req_dec = |v: Option<Decimal>, col: &'static str| {
                v.ok_or_else(|| DerivativesStoreError::BadValue {
                    column: col,
                    value: "null".into(),
                })
            };
            out.push(FuturesContinuousOiRow {
                underlying: underlyings.value(row).to_string(),
                exchange: exchanges.value(row).to_string(),
                trade_date,
                near_expiry,
                next_expiry: next_expiries.as_ref().and_then(|v| v[row]),
                spot_close: req_dec(spot_closes[row], "spot_close")?,
                fut_close: req_dec(fut_closes[row], "fut_close")?,
                price_chg_pct: req_dec(price_chg_pcts[row], "price_chg_pct")?,
                oi_contracts: req_dec(oi_contracts[row], "oi_contracts")?,
                chg_in_oi: req_dec(chg_in_ois[row], "chg_in_oi")?,
                oi_chg_pct: req_dec(oi_chg_pcts[row], "oi_chg_pct")?,
                basis_pct: req_dec(basis_pcts[row], "basis_pct")?,
                annualized_carry_pct: req_dec(carries[row], "annualized_carry_pct")?,
                buildup: buildups
                    .as_ref()
                    .filter(|b| !b.is_null(row) && !b.value(row).is_empty())
                    .map(|b| b.value(row).to_string()),
            });
        }
    }
    Ok(out)
}

fn parse_option_type(raw: &str) -> Result<OptionType, DerivativesStoreError> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "CE" | "CALL" => Ok(OptionType::Call),
        "PE" | "PUT" => Ok(OptionType::Put),
        _ => Err(DerivativesStoreError::BadValue {
            column: "option_type",
            value: raw.to_string(),
        }),
    }
}

fn read_dec_col(
    array: &dyn Array,
    name: &'static str,
) -> Result<Vec<Option<Decimal>>, DerivativesStoreError> {
    let wrong = || DerivativesStoreError::WrongType {
        name,
        got: array.data_type().clone(),
    };
    let mut out = Vec::with_capacity(array.len());
    match array.data_type() {
        DataType::Decimal128(_, scale) => {
            let arr = array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .ok_or_else(wrong)?;
            let scale_u32 = (*scale).max(0) as u32;
            for i in 0..arr.len() {
                if arr.is_null(i) {
                    out.push(None);
                } else {
                    out.push(Some(Decimal::from_i128_with_scale(arr.value(i), scale_u32)));
                }
            }
        }
        _ => return Err(wrong()),
    }
    Ok(out)
}

fn read_ts_col(
    array: &dyn Array,
    name: &'static str,
) -> Result<Vec<DateTime<Utc>>, DerivativesStoreError> {
    let wrong = || DerivativesStoreError::WrongType {
        name,
        got: array.data_type().clone(),
    };
    let mut out = Vec::with_capacity(array.len());
    match array.data_type() {
        DataType::Timestamp(TimeUnit::Nanosecond, _) => {
            let arr = array
                .as_any()
                .downcast_ref::<TimestampNanosecondArray>()
                .ok_or_else(wrong)?;
            for i in 0..arr.len() {
                out.push(DateTime::<Utc>::from_timestamp_nanos(arr.value(i)));
            }
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => {
            let arr = array
                .as_any()
                .downcast_ref::<TimestampMicrosecondArray>()
                .ok_or_else(wrong)?;
            for i in 0..arr.len() {
                out.push(DateTime::<Utc>::from_timestamp_micros(arr.value(i)).ok_or_else(wrong)?);
            }
        }
        DataType::Timestamp(TimeUnit::Millisecond, _) => {
            let arr = array
                .as_any()
                .downcast_ref::<TimestampMillisecondArray>()
                .ok_or_else(wrong)?;
            for i in 0..arr.len() {
                out.push(DateTime::<Utc>::from_timestamp_millis(arr.value(i)).ok_or_else(wrong)?);
            }
        }
        DataType::Timestamp(TimeUnit::Second, _) => {
            let arr = array
                .as_any()
                .downcast_ref::<TimestampSecondArray>()
                .ok_or_else(wrong)?;
            for i in 0..arr.len() {
                out.push(
                    Utc.timestamp_opt(arr.value(i), 0)
                        .single()
                        .ok_or_else(wrong)?,
                );
            }
        }
        _ => return Err(wrong()),
    }
    Ok(out)
}

fn read_date_col(
    array: &dyn Array,
    name: &'static str,
) -> Result<Vec<Option<NaiveDate>>, DerivativesStoreError> {
    let wrong = || DerivativesStoreError::WrongType {
        name,
        got: array.data_type().clone(),
    };
    let mut out = Vec::with_capacity(array.len());
    match array.data_type() {
        DataType::Date32 => {
            let arr = array
                .as_any()
                .downcast_ref::<Date32Array>()
                .ok_or_else(wrong)?;
            for i in 0..arr.len() {
                if arr.is_null(i) {
                    out.push(None);
                } else {
                    let days_ce = i64::from(arr.value(i)) + UNIX_EPOCH_DAYS_FROM_CE;
                    out.push(
                        i32::try_from(days_ce)
                            .ok()
                            .and_then(NaiveDate::from_num_days_from_ce_opt),
                    );
                }
            }
        }
        DataType::Utf8 | DataType::LargeUtf8 => {
            let arr = arrow_utf8_array(array).map_err(|_| wrong())?;
            for i in 0..arr.len() {
                if arr.is_null(i) || arr.value(i).is_empty() {
                    out.push(None);
                } else {
                    let parsed =
                        NaiveDate::parse_from_str(arr.value(i), "%Y-%m-%d").map_err(|_| {
                            DerivativesStoreError::BadValue {
                                column: name,
                                value: arr.value(i).to_string(),
                            }
                        })?;
                    out.push(Some(parsed));
                }
            }
        }
        DataType::Null => out.resize(array.len(), None),
        _ => return Err(wrong()),
    }
    Ok(out)
}
