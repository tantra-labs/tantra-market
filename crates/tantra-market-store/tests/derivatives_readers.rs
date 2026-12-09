//! Integration tests for Gap 0020: `IntradayChainTimeseriesReader`,
//! `FuturesContinuousOiReader`, exact-`Decimal` trajectories, expired expiry replay,
//! and bounded live ring buffer on `LiveQuoteStore`.

use std::sync::Arc;

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use tantra_core::OptionType;
use tantra_market_store::ports::PortError;
use tantra_market_store::{
    Dataset, DatasetReader, FuturesContinuousOiReader, FuturesContinuousOiRow,
    IntradayChainSnapshot, IntradayChainStrikeRow, IntradayChainTimeseriesReader,
    LakehouseDerivativesReader, LiveQuoteStore, ManifestEntry, commit_entries_cas,
    extract_intraday_straddle, futures_continuous_oi_batch, intraday_chain_batch,
    summarize_intraday_oi, write_cas_batch, write_futures_continuous_oi_file,
    write_intraday_chain_file,
};
use tempfile::tempdir;

#[tokio::test]
async fn intraday_chain_reader_handles_v3_and_expired_expiries_without_floats() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let expired = NaiveDate::from_ymd_opt(2025, 1, 30).unwrap();
    let current = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();

    let t1 = Utc.with_ymd_and_hms(2025, 1, 30, 4, 0, 0).unwrap();
    let t2 = Utc.with_ymd_and_hms(2025, 1, 30, 4, 1, 0).unwrap();

    let rows_expired = vec![
        IntradayChainStrikeRow {
            as_of: t1,
            underlying: "NIFTY".into(),
            expiry: expired,
            strike: dec!(23000),
            option_type: OptionType::Call,
            open_interest: dec!(100000),
            oi_change: dec!(5000),
            implied_volatility: Some(dec!(14.25)),
            delta: Some(dec!(0.5100)),
            gamma: Some(dec!(0.0012)),
            ltp: Some(dec!(115.50)),
        },
        IntradayChainStrikeRow {
            as_of: t1,
            underlying: "NIFTY".into(),
            expiry: expired,
            strike: dec!(23000),
            option_type: OptionType::Put,
            open_interest: dec!(150000),
            oi_change: dec!(10000),
            implied_volatility: Some(dec!(15.10)),
            delta: Some(dec!(-0.4900)),
            gamma: Some(dec!(0.0012)),
            ltp: Some(dec!(108.25)),
        },
        IntradayChainStrikeRow {
            as_of: t2,
            underlying: "NIFTY".into(),
            expiry: expired,
            strike: dec!(23000),
            option_type: OptionType::Call,
            open_interest: dec!(120000),
            oi_change: dec!(25000),
            implied_volatility: Some(dec!(13.80)),
            delta: None,
            gamma: None,
            ltp: Some(dec!(110.00)),
        },
        IntradayChainStrikeRow {
            as_of: t2,
            underlying: "NIFTY".into(),
            expiry: expired,
            strike: dec!(23000),
            option_type: OptionType::Put,
            open_interest: dec!(180000),
            oi_change: dec!(40000),
            implied_volatility: Some(dec!(14.50)),
            delta: None,
            gamma: None,
            ltp: Some(dec!(102.50)),
        },
    ];
    let batch1 = intraday_chain_batch(&rows_expired).unwrap();
    let sha1 = write_cas_batch(root, &batch1, parquet::basic::Compression::SNAPPY).unwrap();

    let t3 = Utc.with_ymd_and_hms(2026, 10, 29, 4, 0, 0).unwrap();
    let rows_current = vec![IntradayChainStrikeRow {
        as_of: t3,
        underlying: "NIFTY".into(),
        expiry: current,
        strike: dec!(25000),
        option_type: OptionType::Call,
        open_interest: dec!(50000),
        oi_change: dec!(1000),
        implied_volatility: Some(dec!(12.0)),
        delta: None,
        gamma: None,
        ltp: Some(dec!(95.00)),
    }];
    let batch2 = intraday_chain_batch(&rows_current).unwrap();
    let sha2 = write_cas_batch(root, &batch2, parquet::basic::Compression::SNAPPY).unwrap();

    commit_entries_cas(
        root,
        "intraday chain exp1+exp2",
        current,
        vec![
            ManifestEntry {
                domain: "derivatives".into(),
                dataset: "intraday_chain".into(),
                exchange: Some("NFO".into()),
                asset_class: Some("OPT".into()),
                timeframe: None,
                time_bucket: format!("expiry={expired}"),
                object_sha: sha1,
                min_ts: t1,
                max_ts: t2,
                row_count: rows_expired.len(),
                sort_key: "(underlying, expiry, as_of, strike, option_type)".into(),
            },
            ManifestEntry {
                domain: "derivatives".into(),
                dataset: "intraday_chain".into(),
                exchange: Some("NFO".into()),
                asset_class: Some("OPT".into()),
                timeframe: None,
                time_bucket: format!("expiry={current}"),
                object_sha: sha2,
                min_ts: t3,
                max_ts: t3,
                row_count: rows_current.len(),
                sort_key: "(underlying, expiry, as_of, strike, option_type)".into(),
            },
        ],
        None,
        None,
    )
    .unwrap();

    let reader = LakehouseDerivativesReader::new(root);
    let expiries = reader.list_intraday_chain_expiries("NIFTY").await.unwrap();
    assert_eq!(expiries, vec![expired, current]);

    let snaps = reader
        .read_intraday_chain_timeseries("NIFTY", expired, None, None)
        .await
        .unwrap();
    assert_eq!(snaps.len(), 2);

    let summary = summarize_intraday_oi(&snaps);
    assert_eq!(summary[0].ce_oi, dec!(100000));
    assert_eq!(summary[0].pe_oi, dec!(150000));
    assert_eq!(summary[0].pe_ce_oi_diff, dec!(50000));
    assert_eq!(summary[0].pcr, dec!(1.5));

    let straddle = extract_intraday_straddle(&snaps, Some(dec!(23010)));
    assert_eq!(straddle.len(), 2);
    assert_eq!(straddle[0].atm_strike, dec!(23000));
    assert_eq!(straddle[0].straddle_premium, Some(dec!(223.75)));
    assert_eq!(straddle[1].straddle_premium, Some(dec!(212.50)));
}

#[tokio::test]
async fn intraday_chain_legacy_option_chain_dir_skips_chain_as_of_and_gex() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let exp = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
    let dir = root.join(format!("option_chain/{exp}"));
    let ts = Utc.with_ymd_and_hms(2026, 11, 20, 4, 0, 0).unwrap();

    write_intraday_chain_file(
        &dir.join("2026-11-20-0400.parquet"),
        &[IntradayChainStrikeRow {
            as_of: ts,
            underlying: "BANKNIFTY".into(),
            expiry: exp,
            strike: dec!(52000),
            option_type: OptionType::Put,
            open_interest: dec!(75000),
            oi_change: dec!(2500),
            implied_volatility: None,
            delta: None,
            gamma: None,
            ltp: None,
        }],
    )
    .unwrap();

    // Decoy projection files in the same folder must be ignored (not decoded as snapshots).
    std::fs::write(dir.join("chain_as_of.parquet"), b"not-parquet-decoy").unwrap();
    std::fs::write(dir.join("gex_series.parquet"), b"not-parquet-decoy").unwrap();

    let reader = LakehouseDerivativesReader::new(root);
    let snaps = reader
        .read_intraday_chain_timeseries("BANKNIFTY", exp, None, None)
        .await
        .unwrap();
    assert_eq!(snaps.len(), 1);
    assert_eq!(snaps[0].strikes[0].open_interest, dec!(75000));
}

#[tokio::test]
async fn futures_continuous_oi_reader_returns_latest_50_sessions_and_handles_missing_store() {
    let empty_tmp = tempdir().unwrap();
    let empty_reader = LakehouseDerivativesReader::new(empty_tmp.path());
    let err = empty_reader
        .read_futures_continuous_oi("NIFTY", None, None, Some(50))
        .await
        .unwrap_err();
    assert!(matches!(err, PortError::Unsupported(_)));

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let base = NaiveDate::from_ymd_opt(2026, 9, 1).unwrap();
    let mut rows = Vec::new();
    for i in 0..55i64 {
        let d = base + chrono::Duration::days(i);
        rows.push(FuturesContinuousOiRow {
            underlying: "NIFTY".into(),
            exchange: "NFO".into(),
            trade_date: d,
            near_expiry: NaiveDate::from_ymd_opt(2026, 10, 29).unwrap(),
            next_expiry: Some(NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()),
            spot_close: Decimal::from(24000 + i * 10),
            fut_close: Decimal::from(24100 + i * 10),
            price_chg_pct: dec!(0.4200),
            oi_contracts: Decimal::from(1_000_000 + i * 5000),
            chg_in_oi: dec!(5000),
            oi_chg_pct: dec!(0.5000),
            basis_pct: dec!(0.4167),
            annualized_carry_pct: dec!(7.5000),
            buildup: Some("Long Buildup".into()),
        });
    }

    // Write both legacy and v3 CAS forms across two roots and compare.
    write_futures_continuous_oi_file(&root.join("futures_continuous_oi/2026.parquet"), &rows)
        .unwrap();
    let reader = LakehouseDerivativesReader::new(root);
    let last_50 = reader
        .read_futures_continuous_oi("NIFTY", None, None, Some(50))
        .await
        .unwrap();
    assert_eq!(last_50.len(), 50);
    assert_eq!(last_50[0].trade_date, base + chrono::Duration::days(5));
    assert_eq!(last_50[49].trade_date, base + chrono::Duration::days(54));

    let v3_tmp = tempdir().unwrap();
    let batch = futures_continuous_oi_batch(&rows).unwrap();
    let sha = write_cas_batch(v3_tmp.path(), &batch, parquet::basic::Compression::SNAPPY).unwrap();
    let lo_ts = rows
        .first()
        .unwrap()
        .trade_date
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc();
    let hi_ts = rows
        .last()
        .unwrap()
        .trade_date
        .and_hms_opt(23, 59, 59)
        .unwrap()
        .and_utc();
    commit_entries_cas(
        v3_tmp.path(),
        "futures continuous oi",
        rows.last().unwrap().trade_date,
        vec![ManifestEntry {
            domain: "derivatives".into(),
            dataset: "futures_continuous_oi".into(),
            exchange: Some("NFO".into()),
            asset_class: Some("FO".into()),
            timeframe: Some("1d".into()),
            time_bucket: "year=2026".into(),
            object_sha: sha,
            min_ts: lo_ts,
            max_ts: hi_ts,
            row_count: rows.len(),
            sort_key: "(underlying, trade_date)".into(),
        }],
        None,
        None,
    )
    .unwrap();
    let v3_reader = LakehouseDerivativesReader::new(v3_tmp.path()).with_legacy_fallback(false);
    let v3_50 = v3_reader
        .read_futures_continuous_oi("NIFTY", None, None, Some(50))
        .await
        .unwrap();
    assert_eq!(v3_50, last_50);
}

#[tokio::test]
async fn live_quote_store_bounds_intraday_chain_ring_buffer_and_dedups_timestamps() {
    let ds = Arc::new(DatasetReader::new(Dataset::new(), Vec::new()));
    let store = LiveQuoteStore::new(ds).with_chain_ring_capacity(3);
    let exp = NaiveDate::from_ymd_opt(2026, 10, 29).unwrap();

    for m in 1..=5u32 {
        let ts = Utc.with_ymd_and_hms(2026, 10, 15, 4, m, 0).unwrap();
        store.put_intraday_chain_snapshot(IntradayChainSnapshot {
            as_of: ts,
            underlying: "nifty".into(),
            expiry: exp,
            spot: Some(Decimal::from(24000 + m)),
            strikes: vec![IntradayChainStrikeRow {
                as_of: ts,
                underlying: "NIFTY".into(),
                expiry: exp,
                strike: dec!(24000),
                option_type: OptionType::Call,
                open_interest: Decimal::from(1000 * m),
                oi_change: dec!(100),
                implied_volatility: None,
                delta: None,
                gamma: None,
                ltp: Some(Decimal::from(150 - m)),
            }],
        });
    }

    // Re-writing m=4 updates in place instead of evicting m=3.
    let t4 = Utc.with_ymd_and_hms(2026, 10, 15, 4, 4, 0).unwrap();
    store.put_intraday_chain_snapshot(IntradayChainSnapshot {
        as_of: t4,
        underlying: "NIFTY".into(),
        expiry: exp,
        spot: Some(dec!(24044)),
        strikes: vec![],
    });

    assert_eq!(
        store.list_intraday_chain_expiries("NIFTY").await.unwrap(),
        vec![exp]
    );
    let snaps = store
        .read_intraday_chain_timeseries("NIFTY", exp, None, None)
        .await
        .unwrap();
    assert_eq!(snaps.len(), 3);
    assert_eq!(snaps[0].spot, Some(dec!(24003)));
    assert_eq!(snaps[1].spot, Some(dec!(24044)));
    assert_eq!(snaps[2].spot, Some(dec!(24005)));
}
