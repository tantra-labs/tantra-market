//! Contract tests: fixtures shaped exactly like the `tantra-data` Python producer output
//! (decimals `Decimal128(18, 4)` nullable) read through the Rust projection readers.

#![allow(clippy::too_many_arguments, clippy::type_complexity)]

use std::path::Path;
use std::sync::Arc;

use arrow::array::{
    ArrayRef, Date32Array, Decimal128Array, Int64Array, StringArray, TimestampNanosecondArray,
};
use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use arrow::record_batch::RecordBatch;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use parquet::basic::Compression;
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, InstrumentKind, MarketCapBucket, OptionType, Timeframe};
use tantra_market_store::ports::InstrumentMaster;
use tantra_market_store::{
    CatalogInstrumentMaster, ClassificationsProjectionError, ClassificationsProjectionReader,
    Lakehouse, ManifestEntry, OpenInterestStore, ParquetOpenInterestStore, ProjectedAssetClass,
    commit_entries, write_cas_batch,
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

/// Decimal128(18, 4) from unscaled integers.
fn dec(vals: &[Option<i128>]) -> ArrayRef {
    Arc::new(
        Decimal128Array::from(vals.to_vec())
            .with_precision_and_scale(18, 4)
            .expect("precision"),
    )
}

fn dec_field(name: &str) -> Field {
    Field::new(name, DataType::Decimal128(18, 4), true)
}

fn entry(
    sha: String,
    domain: &str,
    dataset: &str,
    exchange: Option<&str>,
    asset_class: Option<&str>,
    timeframe: Option<&str>,
    bucket: &str,
    rows: usize,
    sort_key: &str,
    day: NaiveDate,
) -> ManifestEntry {
    ManifestEntry {
        domain: domain.into(),
        dataset: dataset.into(),
        exchange: exchange.map(Into::into),
        asset_class: asset_class.map(Into::into),
        timeframe: timeframe.map(Into::into),
        time_bucket: bucket.into(),
        object_sha: sha,
        min_ts: utc(day),
        max_ts: utc(day),
        row_count: rows,
        sort_key: sort_key.into(),
    }
}

fn write(root: &Path, batch: &RecordBatch) -> String {
    write_cas_batch(root, batch, Compression::ZSTD(Default::default())).expect("cas write")
}

fn instruments_batch(
    rows: &[(
        &str,
        &str,
        &str,
        Option<&str>,
        Option<i128>,
        Option<&str>,
        Option<&str>,
        &str,
    )],
    lot: i128,
    freeze: i128,
    eff: NaiveDate,
) -> RecordBatch {
    let n = rows.len();
    let schema = Schema::new(vec![
        Field::new("symbol", DataType::Utf8, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("kind", DataType::Utf8, false),
        Field::new("currency", DataType::Utf8, false),
        dec_field("lot_size"),
        dec_field("tick_size"),
        dec_field("freeze_qty"),
        Field::new("expiry", DataType::Utf8, true),
        dec_field("strike"),
        Field::new("option_type", DataType::Utf8, true),
        Field::new("underlying", DataType::Utf8, true),
        Field::new("display_name", DataType::Utf8, true),
        Field::new("effective_from", DataType::Date32, false),
    ]);
    // tuple: symbol, exchange, kind, expiry, strike, option_type, underlying, display
    let cols: Vec<ArrayRef> = vec![
        utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>()),
        utf8(&vec!["INR"; n]),
        dec(&vec![Some(lot); n]),
        dec(&vec![Some(500); n]),
        dec(&vec![Some(freeze); n]),
        utf8_opt(&rows.iter().map(|r| r.3).collect::<Vec<_>>()),
        dec(&rows.iter().map(|r| r.4).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.5).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.6).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| Some(r.7)).collect::<Vec<_>>()),
        Arc::new(Date32Array::from(vec![date32(eff); n])),
    ];
    RecordBatch::try_new(Arc::new(schema), cols).expect("instruments batch")
}

fn bars_batch(rows: &[(&str, &str, NaiveDate, i128, Option<i128>)]) -> RecordBatch {
    let n = rows.len();
    let ts_type = DataType::Timestamp(TimeUnit::Nanosecond, Some("UTC".into()));
    let schema = Schema::new(vec![
        Field::new("instrument_uid", DataType::Utf8, false),
        Field::new("symbol", DataType::Utf8, false),
        Field::new("series", DataType::Utf8, true),
        Field::new("trade_date", DataType::Date32, false),
        Field::new("ts", ts_type, false),
        dec_field("open"),
        dec_field("high"),
        dec_field("low"),
        dec_field("close"),
        dec_field("prev_close"),
        dec_field("volume"),
        dec_field("turnover"),
        Field::new("trades", DataType::Int64, true),
        Field::new("source", DataType::Utf8, false),
    ]);
    let uids: Vec<String> = rows.iter().map(|r| r.0.to_string()).collect();
    let ts: Vec<i64> = rows
        .iter()
        .map(|r| utc(r.2).timestamp_nanos_opt().expect("ns"))
        .collect();
    let close: Vec<Option<i128>> = rows.iter().map(|r| Some(r.3)).collect();
    let cols: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from(uids)),
        utf8(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
        utf8_opt(&vec![None; n]),
        Arc::new(Date32Array::from(
            rows.iter().map(|r| date32(r.2)).collect::<Vec<_>>(),
        )),
        Arc::new(TimestampNanosecondArray::from(ts).with_timezone("UTC")),
        dec(&close),
        dec(&close),
        dec(&close),
        dec(&close),
        dec(&close),
        dec(&rows.iter().map(|r| r.4).collect::<Vec<_>>()),
        dec(&vec![None; n]),
        Arc::new(Int64Array::from(vec![None::<i64>; n])),
        utf8(&vec!["fixture"; n]),
    ];
    RecordBatch::try_new(Arc::new(schema), cols).expect("bars batch")
}

fn oi_batch() -> RecordBatch {
    let schema = Schema::new(vec![
        Field::new("symbol", DataType::Utf8, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("as_of", DataType::Utf8, false),
        dec_field("open_interest"),
    ]);
    let cols: Vec<ArrayRef> = vec![
        utf8(&["NIFTY26DEC24000CE", "NIFTY26DEC24000PE"]),
        utf8(&["NFO", "NFO"]),
        utf8(&["2026-11-27", "2026-11-27"]),
        dec(&[Some(1_234_500_000), Some(987_650_000)]),
    ];
    RecordBatch::try_new(Arc::new(schema), cols).expect("oi batch")
}

fn classifications_batch(rows: &[(&str, &str, &str, Option<&str>, Option<&str>)]) -> RecordBatch {
    // tuple: symbol, asset_class, source, sector, bucket
    let n = rows.len();
    let schema = Schema::new(vec![
        Field::new("as_of", DataType::Date32, false),
        Field::new("exchange", DataType::Utf8, false),
        Field::new("symbol", DataType::Utf8, false),
        Field::new("series", DataType::Utf8, true),
        Field::new("isin", DataType::Utf8, true),
        Field::new("asset_class", DataType::Utf8, false),
        Field::new("sector", DataType::Utf8, true),
        Field::new("industry", DataType::Utf8, true),
        Field::new("market_cap_bucket", DataType::Utf8, true),
        Field::new("source", DataType::Utf8, false),
    ]);
    let cols: Vec<ArrayRef> = vec![
        Arc::new(Date32Array::from(vec![date32(d(2026, 11, 27)); n])),
        utf8(&vec!["NSE"; n]),
        utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
        utf8_opt(&vec![None; n]),
        utf8_opt(&vec![None; n]),
        utf8(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
        utf8_opt(&rows.iter().map(|r| r.3).collect::<Vec<_>>()),
        utf8_opt(&vec![None; n]),
        utf8_opt(&rows.iter().map(|r| r.4).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>()),
    ];
    RecordBatch::try_new(Arc::new(schema), cols).expect("classifications batch")
}

fn nse(sym: &str) -> InstrumentId {
    InstrumentId::try_new(Exchange::Nse, sym).expect("id")
}

fn nfo(sym: &str) -> InstrumentId {
    InstrumentId::try_new(Exchange::Nfo, sym).expect("id")
}

fn build_fixture(root: &Path) {
    let day = d(2026, 11, 27);
    let eff = day;

    let fo = instruments_batch(
        &[
            (
                "NIFTY26DECFUT",
                "NFO",
                "future",
                Some("2026-12-29"),
                None,
                None,
                Some("NIFTY"),
                "NIFTY DEC FUT",
            ),
            (
                "NIFTY26DEC24000CE",
                "NFO",
                "option",
                Some("2026-12-29"),
                Some(240_000_000),
                Some("CE"),
                Some("NIFTY"),
                "NIFTY 24000 CE",
            ),
            (
                "NIFTY26DEC24000PE",
                "NFO",
                "option",
                Some("2026-12-29"),
                Some(240_000_000),
                Some("PE"),
                Some("NIFTY"),
                "NIFTY 24000 PE",
            ),
            (
                "NIFTY26D0324000CE",
                "NFO",
                "option",
                Some("2026-12-03"),
                Some(240_000_000),
                Some("CE"),
                Some("NIFTY"),
                "NIFTY 03DEC 24000 CE",
            ),
        ],
        750_000,
        750_000,
        eff,
    );
    let idx = instruments_batch(
        &[(
            "NIFTY50-INDEX",
            "NSE",
            "index",
            None,
            None,
            None,
            None,
            "Nifty 50",
        )],
        10_000,
        0,
        eff,
    );
    let bars_nse = bars_batch(&[
        (
            "NSE:NIFTY50-INDEX",
            "NIFTY50-INDEX",
            d(2026, 11, 26),
            245_001_250,
            Some(10_000),
        ),
        (
            "NSE:NIFTY50-INDEX",
            "NIFTY50-INDEX",
            d(2026, 11, 27),
            246_503_750,
            Some(20_000),
        ),
        (
            "NSE:INDIAVIX-INDEX",
            "INDIAVIX-INDEX",
            d(2026, 11, 27),
            135_525,
            None,
        ),
    ]);
    let bars_nfo = bars_batch(&[(
        "NFO:NIFTY26DEC24000CE",
        "NIFTY26DEC24000CE",
        d(2026, 11, 27),
        1_250_500,
        Some(750_000),
    )]);
    let oi = oi_batch();
    let cls = classifications_batch(&[
        (
            "RELIANCE-EQ",
            "equity",
            "nse",
            Some("Oil Gas & Consumable Fuels"),
            Some("large"),
        ),
        ("NIFTYBEES-EQ", "etf", "nse", None, None),
        ("NIFTY50-INDEX", "index", "nse", None, None),
    ]);

    let entries = vec![
        entry(
            write(root, &fo),
            "reference",
            "instruments",
            Some("NFO"),
            Some("FO"),
            None,
            "date=2026-11-27",
            4,
            "(symbol)",
            day,
        ),
        entry(
            write(root, &idx),
            "reference",
            "instruments",
            Some("NSE"),
            Some("INDEX"),
            None,
            "date=2026-11-27",
            1,
            "(symbol)",
            day,
        ),
        entry(
            write(root, &bars_nse),
            "market",
            "bars",
            Some("NSE"),
            Some("INDEX"),
            Some("1d"),
            "year=2026",
            3,
            "(instrument_uid, ts)",
            day,
        ),
        entry(
            write(root, &bars_nfo),
            "market",
            "bars",
            Some("NFO"),
            Some("FO"),
            Some("1d"),
            "year=2026",
            1,
            "(instrument_uid, ts)",
            day,
        ),
        entry(
            write(root, &oi),
            "derivatives",
            "open_interest",
            Some("NFO"),
            None,
            None,
            "date=2026-11-27",
            2,
            "(symbol)",
            day,
        ),
        entry(
            write(root, &cls),
            "reference",
            "classifications",
            None,
            None,
            None,
            "date=2026-11-27",
            3,
            "(exchange, symbol)",
            day,
        ),
    ];
    commit_entries(root, "fixture", day, entries, None, None).expect("commit");
}

fn write_hive_classifications(root: &Path, batch: &RecordBatch) {
    let dir = root.join("reference/classifications/date=2026-11-27");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let file = std::fs::File::create(dir.join("part-0000.parquet")).expect("create");
    let mut w = parquet::arrow::ArrowWriter::try_new(file, batch.schema(), None).expect("writer");
    w.write(batch).expect("write");
    w.close().expect("close");
}

#[tokio::test]
async fn instrument_master_chain_and_resolution() {
    let tmp = tempfile::tempdir().expect("tmp");
    build_fixture(tmp.path());
    let master = CatalogInstrumentMaster::open(tmp.path()).expect("open");

    let chain = master
        .list_chain(&nse("NIFTY"), Some(d(2026, 11, 27)))
        .await
        .expect("chain");
    assert_eq!(chain.len(), 3, "futures excluded");
    assert_eq!(chain[0].expiry(), Some(d(2026, 12, 3)), "weekly first");
    assert!(chain.iter().all(|i| i.kind() == InstrumentKind::Option));
    assert!(
        chain
            .iter()
            .any(|i| i.option_type() == Some(OptionType::Put))
    );

    let weekly = nfo("NIFTY26D0324000CE");
    let expired = master
        .resolve_as_of(&weekly, d(2026, 12, 4))
        .await
        .expect("resolve");
    assert!(expired.is_none());

    let index = master
        .get_instrument(&nse("NIFTY50-INDEX"))
        .await
        .expect("get")
        .expect("index present");
    assert_eq!(index.kind(), InstrumentKind::Index);
}

#[test]
fn lakehouse_bars_exact_decimals() {
    let tmp = tempfile::tempdir().expect("tmp");
    build_fixture(tmp.path());
    let lake = Lakehouse::new(tmp.path());
    let from = utc(d(2026, 11, 1));
    let to = utc(d(2026, 12, 1));

    let bars = lake
        .read_bars_range(&nse("NIFTY50-INDEX"), Timeframe::D1, from, to)
        .expect("bars");
    assert_eq!(bars.len(), 2);
    assert_eq!(
        bars[0].close.to_string().parse::<Decimal>().expect("dec"),
        Decimal::new(24_500_125, 3)
    );
    assert_eq!(
        bars[1].close.to_string().parse::<Decimal>().expect("dec"),
        Decimal::new(24_650_375, 3)
    );

    let vix = lake
        .read_bars_range(&nse("INDIAVIX-INDEX"), Timeframe::D1, from, to)
        .expect("vix");
    assert_eq!(vix.len(), 1);
    // Null volume in the Python projection decodes to exactly zero.
    assert_eq!(vix[0].volume.value(), Decimal::ZERO);

    let opt = lake
        .read_bars_range(&nfo("NIFTY26DEC24000CE"), Timeframe::D1, from, to)
        .expect("opt");
    assert_eq!(opt.len(), 1);
}

#[tokio::test]
async fn open_interest_latest_exact() {
    let tmp = tempfile::tempdir().expect("tmp");
    build_fixture(tmp.path());
    let store = ParquetOpenInterestStore::open(tmp.path()).expect("open");
    let snap = store
        .latest(&nfo("NIFTY26DEC24000CE"), None)
        .await
        .expect("latest")
        .expect("present");
    assert_eq!(
        snap.open_interest
            .to_string()
            .parse::<Decimal>()
            .expect("dec"),
        Decimal::new(123_450, 0)
    );
}

#[test]
fn classifications_lookup_and_as_of() {
    let tmp = tempfile::tempdir().expect("tmp");
    build_fixture(tmp.path());
    let reader = ClassificationsProjectionReader::open(tmp.path()).expect("open");
    assert_eq!(reader.rows().len(), 3);

    let date = d(2026, 11, 27);
    let rel = reader.lookup(&nse("RELIANCE-EQ"), date).expect("reliance");
    assert_eq!(rel.asset_class, ProjectedAssetClass::Equity);
    assert_eq!(rel.market_cap_bucket, Some(MarketCapBucket::Large));
    assert_eq!(
        rel.sector.as_ref().map(ToString::to_string).as_deref(),
        Some("Oil Gas & Consumable Fuels")
    );
    let etf = reader.lookup(&nse("NIFTYBEES-EQ"), date).expect("etf");
    assert_eq!(etf.asset_class, ProjectedAssetClass::Etf);
    assert_eq!(reader.as_of(date).len(), 3);
    assert!(reader.as_of(d(2026, 11, 26)).is_empty());
}

#[test]
fn classifications_unknown_asset_class_fails_closed() {
    let tmp = tempfile::tempdir().expect("tmp");
    write_hive_classifications(
        tmp.path(),
        &classifications_batch(&[("RELIANCE-EQ", "warrant", "nse", None, None)]),
    );
    let err = ClassificationsProjectionReader::open(tmp.path()).expect_err("must fail");
    assert!(matches!(
        err,
        ClassificationsProjectionError::InvalidValue {
            column: "asset_class",
            ..
        }
    ));
}

#[test]
fn classifications_bad_bucket_fails_closed() {
    let tmp = tempfile::tempdir().expect("tmp");
    write_hive_classifications(
        tmp.path(),
        &classifications_batch(&[("RELIANCE-EQ", "equity", "nse", None, Some("mega"))]),
    );
    let err = ClassificationsProjectionReader::open(tmp.path()).expect_err("must fail");
    assert!(matches!(
        err,
        ClassificationsProjectionError::InvalidValue {
            column: "market_cap_bucket",
            ..
        }
    ));
}

#[test]
fn classifications_missing_dir_is_empty() {
    let tmp = tempfile::tempdir().expect("tmp");
    let reader = ClassificationsProjectionReader::open(tmp.path()).expect("open");
    assert!(reader.rows().is_empty());
}

/// Opt-in end-to-end check against a lakehouse written by the Python exporter.
#[test]
fn python_lakehouse_e2e() {
    let Ok(root) = std::env::var("TANTRA_E2E_LAKEHOUSE") else {
        eprintln!("skipping python_lakehouse_e2e: TANTRA_E2E_LAKEHOUSE not set");
        return;
    };
    let root = Path::new(&root);
    let as_of = d(2026, 11, 27);
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");

    let master = CatalogInstrumentMaster::open(root).expect("instrument master");
    let nifty = InstrumentId::try_new(Exchange::Nse, "NIFTY").expect("id");
    let chain = rt
        .block_on(master.list_chain(&nifty, Some(as_of)))
        .expect("chain");
    assert!(!chain.is_empty(), "NIFTY option chain empty");
    let index = InstrumentId::try_new(Exchange::Nse, "NIFTY50-INDEX").expect("id");
    let resolved = rt
        .block_on(master.get_instrument(&index))
        .expect("lookup")
        .expect("NIFTY50-INDEX in instrument master");
    assert_eq!(resolved.kind(), InstrumentKind::Index);

    let bars = Lakehouse::new(root)
        .read_bars_range(
            &index,
            Timeframe::D1,
            utc(d(2026, 11, 1)),
            utc(d(2026, 12, 1)),
        )
        .expect("index bars");
    assert!(!bars.is_empty(), "NIFTY50-INDEX bars empty");

    let cls = ClassificationsProjectionReader::open(root).expect("classifications");
    assert!(!cls.rows().is_empty(), "classifications empty");

    let oi = ParquetOpenInterestStore::open(root).expect("oi store");
    let contract = chain[0].id().clone();
    let snap = rt
        .block_on(oi.latest(&contract, Some(as_of)))
        .expect("oi read");
    assert!(snap.is_some(), "no OI for {}", contract.symbol());
}
