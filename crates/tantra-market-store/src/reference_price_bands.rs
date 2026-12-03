//! Daily price-band projection reader (`tantra-data` `reference/price_bands`).
//!
//! `tantra-data` writes `{root}/price_bands/{trade_date}.parquet` and projects the same data
//! under Lakehouse v3 (`reference/price_bands`). Columns: `symbol`, `series`, `exchange`,
//! `trade_date` (Date32), `reference_price` / `band_pct` / `lower` / `upper`
//! (Decimal128(18,4); `band_pct` is a fraction, 0.05 = 5%), `band_kind`, `as_of`
//! (Timestamp(Microsecond, UTC)).
//!
//! Only series `EQ` rows are surfaced: `InstrumentId` carries no series, so other series
//! (BE, SM, ...) would collide on the same id and are skipped.

use std::fs::File;
use std::path::{Path, PathBuf};

use arrow::array::{Array, Date32Array, Decimal128Array, StringArray, TimestampMicrosecondArray};
use arrow::record_batch::RecordBatch;
use chrono::{DateTime, NaiveDate};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, PriceBand};
use thiserror::Error;

use crate::manifest::{
    ManifestError, arrow_utf8_array, collect_parquet_files_recursive, resolve_projection_files,
};

/// Days from the proleptic Gregorian CE epoch (0001-01-01) to the Unix epoch (1970-01-01).
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;

/// Errors that can occur while reading the price-band projection.
#[derive(Debug, Error)]
pub enum PriceBandProjectionError {
    /// A Lakehouse v3 manifest error occurred.
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
    /// An I/O error occurred.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A parquet reader error occurred.
    #[error("parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// An Arrow array conversion error occurred.
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// A column is missing or has an unexpected type.
    #[error("schema error: {0}")]
    Schema(String),
}

/// Result of reading one trade date's bands.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceBandRead {
    /// Valid `EQ` bands for the requested date.
    pub bands: Vec<(InstrumentId, PriceBand)>,
    /// Rows for the requested date and `EQ` series that failed validation and were skipped.
    pub skipped: usize,
}

/// Reader over the `price_bands` projection (Lakehouse v3, flat `{root}/price_bands`, or legacy).
#[derive(Clone)]
pub struct PriceBandProjectionReader {
    root: PathBuf,
    reference: Option<String>,
    legacy_fallback: bool,
}

impl PriceBandProjectionReader {
    /// Creates a reader rooted at the `tantra-data` lakehouse/catalog root.
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self {
            root: root.as_ref().to_path_buf(),
            reference: None,
            legacy_fallback: true,
        }
    }

    /// Pins reads to a specific Lakehouse v3 commit/tag/branch reference.
    #[must_use]
    pub fn with_ref(mut self, reference: impl Into<String>) -> Self {
        self.reference = Some(reference.into());
        self
    }

    /// Enables or disables legacy `{root}/catalog/*` fallback (default `true`).
    #[must_use]
    pub fn with_legacy_fallback(mut self, enabled: bool) -> Self {
        self.legacy_fallback = enabled;
        self
    }

    /// Reads the `EQ`-series bands published for `trade_date`.
    ///
    /// No data for the date yields an empty result (the caller decides whether to fail
    /// closed). Invalid rows (e.g. `lower > reference`) are skipped and counted.
    pub fn read_bands(
        &self,
        trade_date: NaiveDate,
    ) -> Result<PriceBandRead, PriceBandProjectionError> {
        let mut files = resolve_projection_files(
            &self.root,
            "reference",
            "price_bands",
            "price_bands",
            self.reference.as_deref(),
            self.legacy_fallback,
        )?;
        if files.is_empty() {
            let flat = self.root.join("price_bands");
            if flat.is_dir() {
                collect_parquet_files_recursive(&flat, &mut files)?;
                files.sort();
            }
        }
        let mut out = PriceBandRead {
            bands: Vec::new(),
            skipped: 0,
        };
        for file in files {
            let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(&file)?)?;
            for batch in builder.build()? {
                decode_batch(&batch?, trade_date, &mut out)?;
            }
        }
        Ok(out)
    }
}

fn schema_err(name: &str) -> PriceBandProjectionError {
    PriceBandProjectionError::Schema(format!("missing or mistyped column `{name}`"))
}

fn col<'a>(
    batch: &'a RecordBatch,
    name: &str,
) -> Result<&'a std::sync::Arc<dyn Array>, PriceBandProjectionError> {
    let index = batch
        .schema()
        .index_of(name)
        .map_err(|_| schema_err(name))?;
    Ok(batch.column(index))
}

fn utf8(batch: &RecordBatch, name: &str) -> Result<StringArray, PriceBandProjectionError> {
    arrow_utf8_array(col(batch, name)?.as_ref()).map_err(|_| schema_err(name))
}

fn decimal<'a>(
    batch: &'a RecordBatch,
    name: &str,
) -> Result<&'a Decimal128Array, PriceBandProjectionError> {
    col(batch, name)?
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .ok_or_else(|| schema_err(name))
}

fn exact(arr: &Decimal128Array, row: usize) -> Option<Decimal> {
    if arr.is_null(row) {
        return None;
    }
    let scale = u32::try_from(arr.scale().max(0)).ok()?;
    Decimal::try_from_i128_with_scale(arr.value(row), scale).ok()
}

fn decode_batch(
    batch: &RecordBatch,
    trade_date: NaiveDate,
    out: &mut PriceBandRead,
) -> Result<(), PriceBandProjectionError> {
    let symbols = utf8(batch, "symbol")?;
    let series = utf8(batch, "series")?;
    let exchanges = utf8(batch, "exchange")?;
    let dates = col(batch, "trade_date")?
        .as_any()
        .downcast_ref::<Date32Array>()
        .ok_or_else(|| schema_err("trade_date"))?;
    let refs = decimal(batch, "reference_price")?;
    let pcts = decimal(batch, "band_pct")?;
    let lowers = decimal(batch, "lower")?;
    let uppers = decimal(batch, "upper")?;
    let as_ofs = col(batch, "as_of")?
        .as_any()
        .downcast_ref::<TimestampMicrosecondArray>()
        .ok_or_else(|| schema_err("as_of"))?;

    for row in 0..batch.num_rows() {
        if dates.is_null(row) {
            continue;
        }
        let days = i64::from(dates.value(row)) + UNIX_EPOCH_DAYS_FROM_CE;
        let row_date = i32::try_from(days)
            .ok()
            .and_then(NaiveDate::from_num_days_from_ce_opt);
        if row_date != Some(trade_date) {
            continue;
        }
        if series.is_null(row) || series.value(row) != "EQ" {
            continue;
        }
        if exchanges.is_null(row) || exchanges.value(row) != "NSE" {
            continue;
        }
        match build_band(row, &symbols, refs, pcts, lowers, uppers, as_ofs) {
            Some(pair) => out.bands.push(pair),
            None => out.skipped += 1,
        }
    }
    Ok(())
}

fn build_band(
    row: usize,
    symbols: &StringArray,
    refs: &Decimal128Array,
    pcts: &Decimal128Array,
    lowers: &Decimal128Array,
    uppers: &Decimal128Array,
    as_ofs: &TimestampMicrosecondArray,
) -> Option<(InstrumentId, PriceBand)> {
    if symbols.is_null(row) {
        return None;
    }
    let id = InstrumentId::try_new(Exchange::Nse, symbols.value(row)).ok()?;
    let lower = Price::try_new(exact(lowers, row)?).ok()?;
    let upper = Price::try_new(exact(uppers, row)?).ok()?;
    let reference = Price::try_new(exact(refs, row)?).ok()?;
    let band = PriceBand::try_from_parts(lower, upper, reference, Some(exact(pcts, row)?)).ok()?;
    let band = if as_ofs.is_null(row) {
        band
    } else {
        band.with_as_of(DateTime::from_timestamp_micros(as_ofs.value(row))?)
    };
    Some((id, band))
}
