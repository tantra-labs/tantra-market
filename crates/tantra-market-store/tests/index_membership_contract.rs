//! Contract tests for `reference/index_membership` (`tantra-data` plan 0007).
//!
//! Fixtures match `tantra-data`'s `INDEX_MEMBERSHIP_SCHEMA` (`Decimal128(18, 4)` weights,
//! `Date32` half-open `[from_date, to_date)` intervals).

#![allow(clippy::too_many_arguments, clippy::type_complexity)]

use std::path::Path;
use std::sync::Arc;

use arrow::array::{ArrayRef, Date32Array, Decimal128Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use parquet::arrow::arrow_writer::ArrowWriter;
use parquet::basic::Compression;
use rust_decimal::Decimal;
use tantra_core::Exchange;
use tantra_market_store::{
    IndexMembershipProjectionError, IndexMembershipProjectionReader, ManifestEntry,
    canonical_index_id, commit_entries, write_cas_batch,
};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("valid date")
}

fn date32(date: NaiveDate) -> i32 {
    (date - d(1970, 1, 1)).num_days() as i32
}

fn utc(date: NaiveDate) -> DateTime<Utc> {
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight"))
}

fn utf8(vals: &[&str]) -> ArrayRef {
    Arc::new(StringArray::from(vals.to_vec()))
}

fn utf8_opt(vals: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(vals.to_vec()))
}

fn dec(vals: &[Option<i128>]) -> ArrayRef {
    Arc::new(
        Decimal128Array::from(vals.to_vec())
            .with_precision_and_scale(18, 4)
            .expect("precision"),
    )
}

fn index_membership_batch(
    rows: &[(
        &str,
        Option<&str>,
        &str,
        &str,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        NaiveDate,
        Option<NaiveDate>,
        Option<i128>,
        &str,
    )],
) -> RecordBatch {
    let schema = Schema::new(vec![
        Field::new("index_id", DataType::Utf8, false),
        Field::new("display_name", DataType::Utf8, true),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("symbol", DataType::Utf8, false),
        Field::new("series", DataType::Utf8, true),
        Field::new("isin", DataType::Utf8, true),
        Field::new("sector", DataType::Utf8, true),
        Field::new("from_date", DataType::Date32, false),
        Field::new("to_date", DataType::Date32, true),
        Field::new("weight", DataType::Decimal128(18, 4), true),
        Field::new("source", DataType::Utf8, false),
    ]);
    let cols: Vec<ArrayRef> = vec![
        utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.3).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.4).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.5).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.6).collect::<Vec<_>>()),
        Arc::new(Date32Array::from(
            rows.iter().map(|r| date32(r.7)).collect::<Vec<_>>(),
        )),
        Arc::new(Date32Array::from(
            rows.iter().map(|r| r.8.map(date32)).collect::<Vec<_>>(),
        )),
        dec(&rows.iter().map(|r| r.9).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.10).collect::<Vec<_>>()),
    ];
    RecordBatch::try_new(Arc::new(schema), cols).expect("index_membership batch")
}

fn write_cas_fixture(root: &Path, batch: &RecordBatch, as_of: NaiveDate) {
    let sha =
        write_cas_batch(root, batch, Compression::ZSTD(Default::default())).expect("cas write");
    let entry = ManifestEntry {
        domain: "reference".into(),
        dataset: "index_membership".into(),
        exchange: None,
        asset_class: None,
        timeframe: None,
        time_bucket: format!("date={as_of}"),
        object_sha: sha,
        min_ts: utc(as_of),
        max_ts: utc(as_of),
        row_count: batch.num_rows(),
        sort_key: "(index_id, exchange, symbol, from_date)".into(),
    };
    commit_entries(
        root,
        "index_membership fixture",
        as_of,
        vec![entry],
        None,
        None,
    )
    .expect("commit");
}

fn write_hive_fixture(root: &Path, batch: &RecordBatch, as_of: NaiveDate) {
    let dir = root
        .join("reference")
        .join("index_membership")
        .join(format!("date={as_of}"));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let file = std::fs::File::create(dir.join("part-0000.parquet")).expect("create");
    let mut writer = ArrowWriter::try_new(file, batch.schema(), None).expect("writer");
    writer.write(batch).expect("write");
    writer.close().expect("close");
}

#[test]
fn canonical_index_id_normalizes_separators_and_case() {
    assert_eq!(canonical_index_id("NIFTY50"), "nifty50");
    assert_eq!(canonical_index_id("NIFTY200-ALPHA30"), "nifty200_alpha30");
    assert_eq!(canonical_index_id(" Nifty 50 "), "nifty_50");
    assert_eq!(canonical_index_id("nifty200_alpha30"), "nifty200_alpha30");
}

#[test]
fn index_membership_cas_and_point_in_time_half_open_intervals() {
    let tmp = tempfile::tempdir().expect("tmp");
    let batch = index_membership_batch(&[
        (
            "nifty50",
            Some("Nifty 50"),
            "NSE",
            "RELIANCE",
            Some("EQ"),
            Some("INE002A01018"),
            Some("Energy"),
            d(2020, 1, 1),
            None,
            Some(94_500), // 9.4500%
            "nse_csv",
        ),
        (
            "nifty50",
            Some("Nifty 50"),
            "NSE",
            "HDFC",
            Some("EQ"),
            Some("INE001A01036"),
            Some("Financial Services"),
            d(2020, 1, 1),
            Some(d(2023, 7, 13)), // exclusive end
            None,
            "nse_csv",
        ),
        (
            "nifty200_alpha30",
            Some("Nifty200 Alpha 30"),
            "NSE",
            "TRENT",
            Some("EQ"),
            None,
            Some("Consumer Services"),
            d(2024, 4, 1),
            None,
            Some(33_333),
            "nse_csv",
        ),
    ]);
    write_cas_fixture(tmp.path(), &batch, d(2026, 12, 4));

    let reader = IndexMembershipProjectionReader::open(tmp.path()).expect("open");
    assert_eq!(reader.rows().len(), 3);

    // Without as_of: only open-ended (to_date is None) members are active.
    let active_now = reader.universes(None);
    assert_eq!(active_now.len(), 2);
    assert_eq!(active_now[0].index_id, "nifty200_alpha30");
    assert_eq!(active_now[0].member_count, 1);
    assert!(active_now[0].has_weights);
    assert_eq!(active_now[1].index_id, "nifty50");
    assert_eq!(active_now[1].display_name.as_deref(), Some("Nifty 50"));
    assert_eq!(active_now[1].exchange, Exchange::Nse);
    assert_eq!(active_now[1].member_count, 1);

    // Before 2023-07-13: both RELIANCE and HDFC are in NIFTY50.
    let pre_merger = reader.members("NIFTY50", Some(d(2023, 7, 12)));
    assert_eq!(pre_merger.len(), 2);
    assert_eq!(pre_merger[0].instrument.symbol(), "HDFC");
    assert_eq!(pre_merger[1].instrument.symbol(), "RELIANCE");
    assert_eq!(pre_merger[1].weight, Some(Decimal::new(94_500, 4)));

    // On 2023-07-13 (exact to_date): HDFC is excluded because interval is [from_date, to_date).
    let on_merger = reader.members("nifty50", Some(d(2023, 7, 13)));
    assert_eq!(on_merger.len(), 1);
    assert_eq!(on_merger[0].instrument.symbol(), "RELIANCE");

    // Separator/case normalization on lookup.
    let alpha = reader.members("NIFTY200-ALPHA30", None);
    assert_eq!(alpha.len(), 1);
    assert_eq!(alpha[0].instrument.symbol(), "TRENT");
    assert_eq!(
        alpha[0].sector.as_ref().map(ToString::to_string).as_deref(),
        Some("Consumer Services")
    );
}

#[test]
fn index_membership_rejects_inverted_interval_and_negative_weight() {
    let tmp = tempfile::tempdir().expect("tmp");
    let bad_interval = index_membership_batch(&[(
        "nifty50",
        None,
        "NSE",
        "TCS",
        None,
        None,
        None,
        d(2025, 1, 10),
        Some(d(2025, 1, 10)), // to_date == from_date -> invalid
        None,
        "nse_csv",
    )]);
    write_hive_fixture(tmp.path(), &bad_interval, d(2026, 12, 4));
    let err = IndexMembershipProjectionReader::open(tmp.path()).expect_err("must fail");
    assert!(matches!(
        err,
        IndexMembershipProjectionError::InvalidValue {
            column: "to_date",
            ..
        }
    ));

    let tmp_weight = tempfile::tempdir().expect("tmp2");
    let bad_weight = index_membership_batch(&[(
        "nifty50",
        None,
        "NSE",
        "TCS",
        None,
        None,
        None,
        d(2025, 1, 10),
        None,
        Some(-100), // negative weight
        "nse_csv",
    )]);
    write_hive_fixture(tmp_weight.path(), &bad_weight, d(2026, 12, 4));
    let err = IndexMembershipProjectionReader::open(tmp_weight.path()).expect_err("must fail");
    assert!(matches!(
        err,
        IndexMembershipProjectionError::BadDecimal { column: "weight" }
    ));
}

#[test]
fn index_membership_missing_dataset_is_empty() {
    let tmp = tempfile::tempdir().expect("tmp");
    let reader = IndexMembershipProjectionReader::open(tmp.path()).expect("open");
    assert!(reader.rows().is_empty());
    assert!(reader.universes(None).is_empty());
    assert!(reader.members("nifty50", None).is_empty());
}
