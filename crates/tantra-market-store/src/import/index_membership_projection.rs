//! Point-in-time index membership projection reader (`tantra-data` plan 0007).
//!
//! Reads the `reference/index_membership` dataset (Lakehouse v3 manifest entries, Hive mirror
//! `reference/index_membership/date=YYYY-MM-DD/part-0000.parquet`, or legacy
//! `catalog/index_membership`). Consumers: `tantra-runtime` `GET /api/v2/universes` and
//! point-in-time universe backtesting.
//!
//! Intervals are half-open `[from_date, to_date)`. Unknown exchange/instrument values and
//! malformed intervals (`to_date <= from_date`, negative weight) fail closed.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use arrow::array::{Array, Date32Array, Decimal128Array, StringArray};
use arrow::record_batch::RecordBatch;
use chrono::NaiveDate;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Sector};
use thiserror::Error;

use crate::manifest::{ManifestError, arrow_utf8_array, resolve_projection_files};

/// Days from the CE epoch (0001-01-01 = day 1) to the Unix epoch.
const UNIX_EPOCH_DAYS_FROM_CE: i64 = 719_163;

/// Normalizes an index identifier to canonical lowercase ASCII snake-case.
#[must_use]
pub fn canonical_index_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_underscore = true;
    for ch in raw.trim().chars() {
        if ch.is_ascii_whitespace() || ch == '-' || ch == '_' {
            if !last_underscore {
                out.push('_');
                last_underscore = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

/// One constituent membership interval `[from_date, to_date)` in an index universe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexMembershipProjection {
    /// Canonical lowercase index identifier (e.g. `nifty50`, `nifty200_alpha30`).
    pub index_id: String,
    /// Optional human-readable index display name (e.g. `Nifty 50`).
    pub display_name: Option<String>,
    /// Canonical constituent instrument.
    pub instrument: InstrumentId,
    /// Exchange series (e.g. `EQ`), if known.
    pub series: Option<String>,
    /// ISIN, if known.
    pub isin: Option<String>,
    /// Sector/industry label, if classified.
    pub sector: Option<Sector>,
    /// Inclusive membership start date.
    pub from_date: NaiveDate,
    /// Exclusive membership end date (`None` for active membership).
    pub to_date: Option<NaiveDate>,
    /// Optional constituent index weight percentage (`Decimal128(18, 4)`).
    pub weight: Option<Decimal>,
    /// Data source label.
    pub source: String,
}

impl IndexMembershipProjection {
    /// Returns `true` when `date` falls inside half-open `[from_date, to_date)`.
    #[must_use]
    pub fn is_active_on(&self, date: NaiveDate) -> bool {
        date >= self.from_date && self.to_date.is_none_or(|end| date < end)
    }
}

/// Aggregate summary of an index universe for a requested point-in-time snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexUniverseSummary {
    /// Canonical index identifier.
    pub index_id: String,
    /// Human-readable index display name, if present.
    pub display_name: Option<String>,
    /// Primary listing exchange of constituents.
    pub exchange: Exchange,
    /// Number of active constituents in the snapshot.
    pub member_count: usize,
    /// Earliest `from_date` among active constituents.
    pub earliest_from_date: NaiveDate,
    /// Latest `from_date` among active constituents.
    pub latest_from_date: NaiveDate,
    /// Whether any constituent carries an explicit index weight.
    pub has_weights: bool,
    /// Data source label.
    pub source: String,
}

/// Errors that can occur while reading `reference/index_membership`.
#[derive(Debug, Error)]
pub enum IndexMembershipProjectionError {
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
    /// A column held an invalid value (or null in a non-null column).
    #[error("invalid value in column {column}: {value:?}")]
    InvalidValue {
        /// Column name.
        column: &'static str,
        /// Offending raw value (empty for null).
        value: String,
    },
    /// A `Date32` value was out of range.
    #[error("invalid date32 value {0}")]
    BadDate(i32),
    /// A decimal column held an unrepresentable or negative value.
    #[error("invalid decimal value in column {column}")]
    BadDecimal {
        /// Column name.
        column: &'static str,
    },
}

/// In-memory reader over the `reference/index_membership` dataset.
#[derive(Debug, Clone, Default)]
pub struct IndexMembershipProjectionReader {
    rows: Vec<IndexMembershipProjection>,
}

impl IndexMembershipProjectionReader {
    /// Opens with no pinned reference and legacy fallback enabled.
    pub fn open(root: &Path) -> Result<Self, IndexMembershipProjectionError> {
        Self::open_with(root, None, true)
    }

    /// Opens with an optional pinned manifest reference and legacy fallback switch.
    ///
    /// A missing dataset yields an empty reader.
    pub fn open_with(
        root: &Path,
        reference: Option<&str>,
        legacy_fallback: bool,
    ) -> Result<Self, IndexMembershipProjectionError> {
        let files: Vec<PathBuf> = resolve_projection_files(
            root,
            "reference",
            "index_membership",
            "index_membership",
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

    /// Constructs a reader from pre-decoded rows (useful for unit tests).
    #[must_use]
    pub fn from_rows(rows: Vec<IndexMembershipProjection>) -> Self {
        Self { rows }
    }

    /// All decoded rows in file order.
    #[must_use]
    pub fn rows(&self) -> &[IndexMembershipProjection] {
        &self.rows
    }

    /// Summarizes all index universes active at `as_of` (or open-ended intervals if `None`).
    #[must_use]
    pub fn universes(&self, as_of: Option<NaiveDate>) -> Vec<IndexUniverseSummary> {
        let mut grouped: BTreeMap<String, BTreeMap<&InstrumentId, &IndexMembershipProjection>> =
            BTreeMap::new();
        for row in &self.rows {
            let active = match as_of {
                Some(day) => row.is_active_on(day),
                None => row.to_date.is_none(),
            };
            if !active {
                continue;
            }
            let by_inst = grouped
                .entry(canonical_index_id(&row.index_id))
                .or_default();
            match by_inst.get(&row.instrument) {
                Some(existing) if existing.from_date > row.from_date => {}
                _ => {
                    by_inst.insert(&row.instrument, row);
                }
            }
        }

        let mut summaries = Vec::with_capacity(grouped.len());
        for (index_id, members) in grouped {
            let mut iter = members.into_values();
            let Some(first) = iter.next() else {
                continue;
            };
            let mut display_name = first.display_name.clone();
            let exchange = first.instrument.exchange();
            let mut earliest_from_date = first.from_date;
            let mut latest_from_date = first.from_date;
            let mut has_weights = first.weight.is_some();
            let source = first.source.clone();
            let mut member_count = 1usize;

            for row in iter {
                member_count += 1;
                if display_name.is_none() {
                    display_name = row.display_name.clone();
                }
                if row.from_date < earliest_from_date {
                    earliest_from_date = row.from_date;
                }
                if row.from_date > latest_from_date {
                    latest_from_date = row.from_date;
                }
                if row.weight.is_some() {
                    has_weights = true;
                }
            }

            summaries.push(IndexUniverseSummary {
                index_id,
                display_name,
                exchange,
                member_count,
                earliest_from_date,
                latest_from_date,
                has_weights,
                source,
            });
        }
        summaries
    }

    /// Returns active constituent rows for `index_id` sorted by instrument.
    ///
    /// Matches `index_id` case-insensitively and across `-`/`_`/whitespace separators.
    #[must_use]
    pub fn members(
        &self,
        index_id: &str,
        as_of: Option<NaiveDate>,
    ) -> Vec<&IndexMembershipProjection> {
        let target = canonical_index_id(index_id);
        if target.is_empty() {
            return Vec::new();
        }
        let mut by_inst: BTreeMap<&InstrumentId, &IndexMembershipProjection> = BTreeMap::new();
        for row in &self.rows {
            if canonical_index_id(&row.index_id) != target {
                continue;
            }
            let active = match as_of {
                Some(day) => row.is_active_on(day),
                None => row.to_date.is_none(),
            };
            if !active {
                continue;
            }
            match by_inst.get(&row.instrument) {
                Some(existing) if existing.from_date > row.from_date => {}
                _ => {
                    by_inst.insert(&row.instrument, row);
                }
            }
        }
        let mut out: Vec<&IndexMembershipProjection> = by_inst.into_values().collect();
        out.sort_by(|a, b| a.instrument.symbol().cmp(b.instrument.symbol()));
        out
    }
}

fn invalid(column: &'static str, value: &str) -> IndexMembershipProjectionError {
    IndexMembershipProjectionError::InvalidValue {
        column,
        value: value.to_string(),
    }
}

fn string_col(
    batch: &RecordBatch,
    name: &'static str,
) -> Result<StringArray, IndexMembershipProjectionError> {
    let idx = batch
        .schema()
        .index_of(name)
        .map_err(|_| IndexMembershipProjectionError::MissingColumn(name))?;
    arrow_utf8_array(batch.column(idx))
        .map_err(|_| IndexMembershipProjectionError::MissingColumn(name))
}

fn date32_col<'a>(
    batch: &'a RecordBatch,
    name: &'static str,
) -> Result<&'a Date32Array, IndexMembershipProjectionError> {
    let idx = batch
        .schema()
        .index_of(name)
        .map_err(|_| IndexMembershipProjectionError::MissingColumn(name))?;
    batch
        .column(idx)
        .as_any()
        .downcast_ref::<Date32Array>()
        .ok_or(IndexMembershipProjectionError::MissingColumn(name))
}

fn decimal128_col<'a>(
    batch: &'a RecordBatch,
    name: &'static str,
) -> Result<&'a Decimal128Array, IndexMembershipProjectionError> {
    let idx = batch
        .schema()
        .index_of(name)
        .map_err(|_| IndexMembershipProjectionError::MissingColumn(name))?;
    batch
        .column(idx)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .ok_or(IndexMembershipProjectionError::MissingColumn(name))
}

fn required(
    col: &StringArray,
    row: usize,
    name: &'static str,
) -> Result<String, IndexMembershipProjectionError> {
    if col.is_null(row) {
        return Err(invalid(name, ""));
    }
    let val = col.value(row).trim();
    if val.is_empty() {
        return Err(invalid(name, ""));
    }
    Ok(val.to_string())
}

fn optional(col: &StringArray, row: usize) -> Option<String> {
    if col.is_null(row) {
        None
    } else {
        let trimmed = col.value(row).trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

fn decode_date32(days: i32) -> Result<NaiveDate, IndexMembershipProjectionError> {
    i32::try_from(i64::from(days) + UNIX_EPOCH_DAYS_FROM_CE)
        .ok()
        .and_then(NaiveDate::from_num_days_from_ce_opt)
        .ok_or(IndexMembershipProjectionError::BadDate(days))
}

fn decode_batch(
    batch: &RecordBatch,
) -> Result<Vec<IndexMembershipProjection>, IndexMembershipProjectionError> {
    let index_ids = string_col(batch, "index_id")?;
    let display_names = string_col(batch, "display_name")?;
    let exchanges = string_col(batch, "exchange")?;
    let symbols = string_col(batch, "symbol")?;
    let series = string_col(batch, "series")?;
    let isins = string_col(batch, "isin")?;
    let sectors = string_col(batch, "sector")?;
    let from_dates = date32_col(batch, "from_date")?;
    let to_dates = date32_col(batch, "to_date")?;
    let weights = decimal128_col(batch, "weight")?;
    let sources = string_col(batch, "source")?;

    let weight_scale = u32::try_from(weights.scale())
        .map_err(|_| IndexMembershipProjectionError::BadDecimal { column: "weight" })?;

    let mut out = Vec::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        let raw_index_id = required(&index_ids, row, "index_id")?;
        let index_id = canonical_index_id(&raw_index_id);
        if index_id.is_empty() {
            return Err(invalid("index_id", &raw_index_id));
        }
        let exchange_raw = required(&exchanges, row, "exchange")?;
        let exchange =
            Exchange::from_str(&exchange_raw).map_err(|_| invalid("exchange", &exchange_raw))?;
        let symbol = required(&symbols, row, "symbol")?;
        let instrument =
            InstrumentId::try_new(exchange, &symbol).map_err(|_| invalid("symbol", &symbol))?;

        if from_dates.is_null(row) {
            return Err(invalid("from_date", ""));
        }
        let from_date = decode_date32(from_dates.value(row))?;
        let to_date = if to_dates.is_null(row) {
            None
        } else {
            let end = decode_date32(to_dates.value(row))?;
            if end <= from_date {
                return Err(invalid("to_date", &end.to_string()));
            }
            Some(end)
        };

        let weight = if weights.is_null(row) {
            None
        } else {
            let dec = Decimal::try_from_i128_with_scale(weights.value(row), weight_scale)
                .map_err(|_| IndexMembershipProjectionError::BadDecimal { column: "weight" })?;
            if dec.is_sign_negative() {
                return Err(IndexMembershipProjectionError::BadDecimal { column: "weight" });
            }
            Some(dec)
        };

        let sector = optional(&sectors, row)
            .map(|s| Sector::try_new(&s).map_err(|_| invalid("sector", &s)))
            .transpose()?;

        out.push(IndexMembershipProjection {
            index_id,
            display_name: optional(&display_names, row),
            instrument,
            series: optional(&series, row),
            isin: optional(&isins, row),
            sector,
            from_date,
            to_date,
            weight,
            source: required(&sources, row, "source")?,
        });
    }
    Ok(out)
}
