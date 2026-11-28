//! Classifications projection reader (`tantra-data` plan 0012 / gap 0035).
//!
//! Reads the `reference/classifications` dataset (Lakehouse v3 manifest entries, Hive mirror
//! `reference/classifications/date=YYYY-MM-DD/part-0000.parquet`, or legacy
//! `catalog/classifications`). Consumers: `tantra-risk` gap 0017 `PortfolioConcentrationGate`
//! and `tantra-ledger` gap 0023 `Constraint::GroupBounds`.
//!
//! Unknown enum-like values fail closed with
//! [`ClassificationsProjectionError::InvalidValue`].

use std::fs::File;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use arrow::array::{Array, Date32Array, StringArray};
use arrow::record_batch::RecordBatch;
use chrono::NaiveDate;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use tantra_core::{Exchange, Industry, InstrumentId, MarketCapBucket, Sector};
use thiserror::Error;

use crate::manifest::{ManifestError, arrow_utf8_array, resolve_projection_files};

/// Days from the CE epoch (0001-01-01 = day 1) to the Unix epoch.
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;

/// Asset class of a classified instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProjectedAssetClass {
    /// Cash equity.
    Equity,
    /// Exchange traded fund.
    Etf,
    /// Index.
    Index,
    /// Future.
    Future,
    /// Option.
    Option,
}

impl ProjectedAssetClass {
    /// Parses a snake_case asset class string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "equity" => Some(Self::Equity),
            "etf" => Some(Self::Etf),
            "index" => Some(Self::Index),
            "future" => Some(Self::Future),
            "option" => Some(Self::Option),
            _ => None,
        }
    }

    /// Returns the snake_case wire string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equity => "equity",
            Self::Etf => "etf",
            Self::Index => "index",
            Self::Future => "future",
            Self::Option => "option",
        }
    }
}

/// One row of the classifications projection.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassificationProjection {
    /// Date the classification is effective from.
    pub as_of: NaiveDate,
    /// Canonical instrument.
    pub instrument: InstrumentId,
    /// Exchange series (e.g. `EQ`), if known.
    pub series: Option<String>,
    /// ISIN, if known.
    pub isin: Option<String>,
    /// Asset class.
    pub asset_class: ProjectedAssetClass,
    /// Sector, if classified.
    pub sector: Option<Sector>,
    /// Industry, if classified.
    pub industry: Option<Industry>,
    /// Market-cap bucket, if classified.
    pub market_cap_bucket: Option<MarketCapBucket>,
    /// Data source label.
    pub source: String,
}

/// Errors that can occur while reading classifications.
#[derive(Debug, Error)]
pub enum ClassificationsProjectionError {
    /// An I/O error occurred.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// A parquet reader error occurred.
    #[error("parquet error: {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// An Arrow error occurred.
    #[error("arrow error: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// A Lakehouse v3 manifest error occurred.
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
    /// A required column is missing or of an unexpected type.
    #[error("missing column: {0}")]
    MissingColumn(&'static str),
    /// A column held an unknown value (or null in a not-null column).
    #[error("invalid value in column {column}: {value:?}")]
    InvalidValue {
        /// Column name.
        column: &'static str,
        /// Offending raw value (empty for null).
        value: String,
    },
    /// A date32 value was out of range.
    #[error("invalid date32 value {0}")]
    BadDate(i32),
}

/// In-memory reader over the `reference/classifications` dataset.
#[derive(Debug, Clone, Default)]
pub struct ClassificationsProjectionReader {
    rows: Vec<ClassificationProjection>,
}

impl ClassificationsProjectionReader {
    /// Opens with no pinned reference and legacy fallback enabled.
    pub fn open(root: &Path) -> Result<Self, ClassificationsProjectionError> {
        Self::open_with(root, None, true)
    }

    /// Opens with an optional pinned manifest reference and legacy fallback switch.
    ///
    /// A missing dataset yields an empty reader.
    pub fn open_with(
        root: &Path,
        reference: Option<&str>,
        legacy_fallback: bool,
    ) -> Result<Self, ClassificationsProjectionError> {
        let files: Vec<PathBuf> = resolve_projection_files(
            root,
            "reference",
            "classifications",
            "classifications",
            reference,
            legacy_fallback,
        )?;
        let mut rows = Vec::new();
        for file in files {
            let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(file)?)?;
            for batch in builder.build()? {
                rows.extend(decode_batch(&batch?)?);
            }
        }
        Ok(Self { rows })
    }

    /// All decoded rows in file order.
    #[must_use]
    pub fn rows(&self) -> &[ClassificationProjection] {
        &self.rows
    }

    /// Latest row per instrument with `as_of <= date`, sorted by instrument.
    #[must_use]
    pub fn as_of(&self, date: NaiveDate) -> Vec<&ClassificationProjection> {
        let mut latest: std::collections::BTreeMap<&InstrumentId, &ClassificationProjection> =
            std::collections::BTreeMap::new();
        for row in self.rows.iter().filter(|r| r.as_of <= date) {
            match latest.get(&row.instrument) {
                Some(existing) if existing.as_of > row.as_of => {}
                _ => {
                    latest.insert(&row.instrument, row);
                }
            }
        }
        latest.into_values().collect()
    }

    /// Latest classification for `id` effective on or before `date`.
    #[must_use]
    pub fn lookup(&self, id: &InstrumentId, date: NaiveDate) -> Option<&ClassificationProjection> {
        self.rows
            .iter()
            .filter(|r| &r.instrument == id && r.as_of <= date)
            .max_by_key(|r| r.as_of)
    }
}

fn invalid(column: &'static str, value: &str) -> ClassificationsProjectionError {
    ClassificationsProjectionError::InvalidValue {
        column,
        value: value.to_string(),
    }
}

fn string_col(
    batch: &RecordBatch,
    name: &'static str,
) -> Result<StringArray, ClassificationsProjectionError> {
    let idx = batch
        .schema()
        .index_of(name)
        .map_err(|_| ClassificationsProjectionError::MissingColumn(name))?;
    arrow_utf8_array(batch.column(idx))
        .map_err(|_| ClassificationsProjectionError::MissingColumn(name))
}

fn required(
    col: &StringArray,
    row: usize,
    name: &'static str,
) -> Result<String, ClassificationsProjectionError> {
    if col.is_null(row) {
        return Err(invalid(name, ""));
    }
    Ok(col.value(row).to_string())
}

fn optional(col: &StringArray, row: usize) -> Option<String> {
    if col.is_null(row) {
        None
    } else {
        Some(col.value(row).to_string())
    }
}

fn decode_batch(
    batch: &RecordBatch,
) -> Result<Vec<ClassificationProjection>, ClassificationsProjectionError> {
    let i_as_of = batch
        .schema()
        .index_of("as_of")
        .map_err(|_| ClassificationsProjectionError::MissingColumn("as_of"))?;
    let as_ofs = batch
        .column(i_as_of)
        .as_any()
        .downcast_ref::<Date32Array>()
        .ok_or(ClassificationsProjectionError::MissingColumn("as_of"))?;
    let exchanges = string_col(batch, "exchange")?;
    let symbols = string_col(batch, "symbol")?;
    let series = string_col(batch, "series")?;
    let isins = string_col(batch, "isin")?;
    let classes = string_col(batch, "asset_class")?;
    let sectors = string_col(batch, "sector")?;
    let industries = string_col(batch, "industry")?;
    let buckets = string_col(batch, "market_cap_bucket")?;
    let sources = string_col(batch, "source")?;

    let mut out = Vec::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        if as_ofs.is_null(row) {
            return Err(invalid("as_of", ""));
        }
        let days = as_ofs.value(row);
        let as_of = i32::try_from(i64::from(days) + UNIX_EPOCH_DAYS_FROM_CE)
            .ok()
            .and_then(NaiveDate::from_num_days_from_ce_opt)
            .ok_or(ClassificationsProjectionError::BadDate(days))?;

        let exchange_raw = required(&exchanges, row, "exchange")?;
        let exchange =
            Exchange::from_str(&exchange_raw).map_err(|_| invalid("exchange", &exchange_raw))?;
        let symbol = required(&symbols, row, "symbol")?;
        let instrument =
            InstrumentId::try_new(exchange, &symbol).map_err(|_| invalid("symbol", &symbol))?;
        let class_raw = required(&classes, row, "asset_class")?;
        let asset_class = ProjectedAssetClass::parse(&class_raw)
            .ok_or_else(|| invalid("asset_class", &class_raw))?;
        let sector = optional(&sectors, row)
            .map(|s| Sector::try_new(&s).map_err(|_| invalid("sector", &s)))
            .transpose()?;
        let industry = optional(&industries, row)
            .map(|s| Industry::try_new(&s).map_err(|_| invalid("industry", &s)))
            .transpose()?;
        let market_cap_bucket = optional(&buckets, row)
            .map(|s| MarketCapBucket::from_str(&s).map_err(|_| invalid("market_cap_bucket", &s)))
            .transpose()?;

        out.push(ClassificationProjection {
            as_of,
            instrument,
            series: optional(&series, row),
            isin: optional(&isins, row),
            asset_class,
            sector,
            industry,
            market_cap_bucket,
            source: required(&sources, row, "source")?,
        });
    }
    Ok(out)
}
