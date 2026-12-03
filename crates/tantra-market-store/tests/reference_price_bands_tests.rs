//! Price-band projection reader (provider side of `tantra-runtime` gap 0039).

use std::sync::Arc;

use arrow::array::{
    ArrayRef, Date32Array, Decimal128Array, StringArray, TimestampMicrosecondArray,
};
use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use arrow::record_batch::RecordBatch;
use chrono::NaiveDate;
use parquet::arrow::arrow_writer::ArrowWriter;
use rust_decimal::Decimal;
use tantra_market_store::PriceBandProjectionReader;
use tempfile::tempdir;

const D1: i32 = 20_458; // 2026-01-05
const D2: i32 = 20_459; // 2026-01-06
const AS_OF_MICROS: i64 = 1_767_600_000_000_000;

fn dec(values: Vec<i128>) -> ArrayRef {
    Arc::new(
        Decimal128Array::from(values)
            .with_precision_and_scale(18, 4)
            .unwrap(),
    )
}

fn write(dir: &std::path::Path) {
    let d = DataType::Decimal128(18, 4);
    let schema = Arc::new(Schema::new(vec![
        Field::new("symbol", DataType::Utf8, false),
        Field::new("series", DataType::Utf8, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("trade_date", DataType::Date32, false),
        Field::new("reference_price", d.clone(), false),
        Field::new("band_pct", d.clone(), false),
        Field::new("lower", d.clone(), false),
        Field::new("upper", d, false),
        Field::new("band_kind", DataType::Utf8, false),
        Field::new(
            "as_of",
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
            false,
        ),
    ]));
    // rows: RELIANCE EQ d1 ok; TCS BE d1 (other series); INFY EQ d2 (other date);
    // BAD EQ d1 lower > reference (invalid).
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(StringArray::from(vec!["RELIANCE", "TCS", "INFY", "BAD"])),
            Arc::new(StringArray::from(vec!["EQ", "BE", "EQ", "EQ"])),
            Arc::new(StringArray::from(vec!["NSE"; 4])),
            Arc::new(Date32Array::from(vec![D1, D1, D2, D1])),
            dec(vec![10000000, 30000000, 15000000, 1000000]),
            dec(vec![500, 200, 500, 500]),
            dec(vec![9500000, 29400000, 14250000, 1100000]),
            dec(vec![10500000, 30600000, 15750000, 1050000]),
            Arc::new(StringArray::from(vec!["fixed"; 4])),
            Arc::new(TimestampMicrosecondArray::from(vec![AS_OF_MICROS; 4]).with_timezone("UTC")),
        ],
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("price_bands")).unwrap();
    let file = std::fs::File::create(dir.join("price_bands").join("2026-01-05.parquet")).unwrap();
    let mut w = ArrowWriter::try_new(file, schema, None).unwrap();
    w.write(&batch).unwrap();
    w.close().unwrap();
}

#[test]
fn reads_eq_rows_for_date_exactly_and_counts_invalid() {
    let dir = tempdir().unwrap();
    write(dir.path());
    let date = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
    let read = PriceBandProjectionReader::new(dir.path())
        .read_bands(date)
        .unwrap();
    assert_eq!(read.skipped, 1);
    assert_eq!(read.bands.len(), 1);
    let (id, band) = &read.bands[0];
    assert_eq!(id.symbol(), "RELIANCE");
    assert_eq!(band.lower().value(), Decimal::new(950, 0));
    assert_eq!(band.upper().value(), Decimal::new(1050, 0));
    assert_eq!(band.reference_price().value(), Decimal::new(1000, 0));
    assert_eq!(band.band_pct(), Some(Decimal::new(5, 2)));
    assert_eq!(band.as_of().unwrap().timestamp_micros(), AS_OF_MICROS);
}

#[test]
fn other_date_only_yields_its_own_rows() {
    let dir = tempdir().unwrap();
    write(dir.path());
    let date = NaiveDate::from_ymd_opt(2026, 1, 6).unwrap();
    let read = PriceBandProjectionReader::new(dir.path())
        .read_bands(date)
        .unwrap();
    assert_eq!(read.bands.len(), 1);
    assert_eq!(read.bands[0].0.symbol(), "INFY");
    assert_eq!(read.skipped, 0);
}

#[test]
fn missing_data_is_empty() {
    let dir = tempdir().unwrap();
    let date = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
    let read = PriceBandProjectionReader::new(dir.path())
        .read_bands(date)
        .unwrap();
    assert!(read.bands.is_empty());
    assert_eq!(read.skipped, 0);
}
