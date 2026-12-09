//! Integration tests for Gap 0013: `LakehouseFs`, `ByteLruCache`, lazy partition
//! pruning, byte-bounded LRU eviction, and `spawn_blocking` async opens.

use std::sync::Arc;

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId};
use tantra_market_store::ports::{PortError, TickReader, TickRequest};
use tantra_market_store::wire::{QuoteTick, UnixNanos};
use tantra_market_store::{
    ByteLruCache, CatalogError, CatalogInstrumentMaster, LakehouseFs, LocalFs, MemoryLakehouseFs,
    OpenInterestSnapshot, OpenInterestStore, ParquetOpenInterestStore, ParquetTickStore,
    StorageError, write_oi_file, write_tick_file,
};
use tempfile::tempdir;

#[test]
fn byte_lru_cache_enforces_budget_and_evicts_oldest() {
    let mut cache: ByteLruCache<String, Vec<u8>> = ByteLruCache::new(100);
    cache.insert("k1".into(), Arc::new(vec![1; 40]), 40);
    cache.insert("k2".into(), Arc::new(vec![2; 40]), 40);
    assert_eq!(cache.current_bytes(), 80);
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.evictions(), 0);

    // Touch k1 so k2 becomes the least-recently-used key.
    assert!(cache.get(&"k1".into()).is_some());

    // Inserting 40 more bytes must evict k2 (not k1).
    cache.insert("k3".into(), Arc::new(vec![3; 40]), 40);
    assert!(cache.current_bytes() <= cache.max_bytes());
    assert_eq!(cache.current_bytes(), 80);
    assert_eq!(cache.evictions(), 1);
    assert!(cache.get(&"k2".into()).is_none());
    assert!(cache.get(&"k1".into()).is_some());
    assert!(cache.get(&"k3".into()).is_some());

    // Oversized entry (> max_bytes) never breaches max_bytes.
    cache.insert("huge".into(), Arc::new(vec![9; 200]), 200);
    assert!(cache.current_bytes() <= cache.max_bytes());
    assert!(cache.is_empty());
}

#[tokio::test]
async fn local_fs_and_memory_fs_share_semantics_and_reject_traversal() {
    let tmp = tempdir().unwrap();
    let local: Arc<dyn LakehouseFs> = Arc::new(LocalFs::new(tmp.path()));
    let mem: Arc<dyn LakehouseFs> = Arc::new(MemoryLakehouseFs::new());

    for fs in [&local, &mem] {
        fs.put_atomic("a/b/hello.bin", b"0123456789").await.unwrap();
        assert!(fs.exists("a/b/hello.bin").await.unwrap());
        assert_eq!(fs.get_bytes("a/b/hello.bin").await.unwrap(), b"0123456789");
        assert_eq!(fs.get_range("a/b/hello.bin", 3, 4).await.unwrap(), b"3456");
        assert_eq!(fs.list("a").await.unwrap(), vec!["a/b/hello.bin"]);

        fs.put_if_absent("a/b/once.bin", b"first").await.unwrap();
        let dup = fs
            .put_if_absent("a/b/once.bin", b"second")
            .await
            .unwrap_err();
        assert!(matches!(dup, StorageError::AlreadyExists(_)));
        assert_eq!(fs.get_bytes("a/b/once.bin").await.unwrap(), b"first");

        assert!(matches!(
            fs.get_bytes("../escape").await.unwrap_err(),
            StorageError::InvalidPath(_)
        ));
        assert!(matches!(
            fs.put_atomic("/abs/escape", b"x").await.unwrap_err(),
            StorageError::InvalidPath(_)
        ));
    }
}

#[tokio::test]
async fn parquet_tick_store_lazy_prunes_partitions_and_bounds_lru_bytes() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let inst_rel = InstrumentId::try_new(Exchange::Nse, "RELIANCE").unwrap();
    let inst_tcs = InstrumentId::try_new(Exchange::Nse, "TCS").unwrap();

    // Create 5 Hive daily partitions across two symbols (10 parquet files total).
    let mut file_sizes = Vec::new();
    for day in 1..=5u32 {
        let d = NaiveDate::from_ymd_opt(2026, 10, day).unwrap();
        let ts = Utc
            .with_ymd_and_hms(2026, 10, day, 5, 0, 0)
            .unwrap()
            .timestamp_nanos_opt()
            .unwrap() as u64;
        let p_rel = root.join(format!("ticks/exchange=NSE/date={d}/RELIANCE.parquet"));
        let q_rel = QuoteTick::new(
            inst_rel.clone(),
            1000.0 + f64::from(day),
            1001.0 + f64::from(day),
            10.0,
            10.0,
            UnixNanos::from_u64(ts),
            UnixNanos::from_u64(ts),
        );
        write_tick_file(&p_rel, &[q_rel], &[]).unwrap();
        file_sizes.push(std::fs::metadata(&p_rel).unwrap().len() as usize);

        let p_tcs = root.join(format!("ticks/exchange=NSE/date={d}/TCS.parquet"));
        let q_tcs = QuoteTick::new(
            inst_tcs.clone(),
            3000.0 + f64::from(day),
            3001.0 + f64::from(day),
            5.0,
            5.0,
            UnixNanos::from_u64(ts),
            UnixNanos::from_u64(ts),
        );
        write_tick_file(&p_tcs, &[q_tcs], &[]).unwrap();
    }

    // Small cache cap: fits ~2 parquet files, forcing eviction across 5 days.
    let single_size = *file_sizes.iter().max().unwrap();
    let cache_cap = single_size * 2;
    let store = ParquetTickStore::open_lazy_with_cache(root, cache_cap).unwrap();
    assert_eq!(store.indexed_partitions(), 10);
    assert_eq!(store.partitions_decoded(), 0);

    // Query RELIANCE on day 3 only: must prune out TCS and days outside [day2..day4] (actually only day 2..4 window).
    // Even more specifically: with half-open [day3 04:00, day3 06:00), conservative [D-1..D+1] touches at most 3 days of RELIANCE, never TCS (5 files untouched!).
    let from = Utc
        .with_ymd_and_hms(2026, 10, 3, 4, 0, 0)
        .unwrap()
        .timestamp_nanos_opt()
        .unwrap() as u64;
    let to = Utc
        .with_ymd_and_hms(2026, 10, 3, 6, 0, 0)
        .unwrap()
        .timestamp_nanos_opt()
        .unwrap() as u64;
    let req = TickRequest::new(
        inst_rel.clone(),
        Some(UnixNanos::from_u64(from)),
        Some(UnixNanos::from_u64(to)),
    )
    .unwrap();
    let quotes = store.read_quotes(&req).await.unwrap();
    assert_eq!(quotes.len(), 1);
    assert_eq!(quotes[0].bid_price(), 1003.0);
    assert!(store.partitions_decoded() <= 3);

    // Now scan wide range to force LRU evictions.
    let wide = TickRequest::new(inst_rel.clone(), None, None).unwrap();
    let all_rel = store.read_quotes(&wide).await.unwrap();
    assert_eq!(all_rel.len(), 5);
    let (cur_bytes, max_bytes, evictions) = store.cache_stats().unwrap();
    assert_eq!(max_bytes, cache_cap);
    assert!(cur_bytes <= max_bytes);
    assert!(evictions > 0);

    // MemoryLakehouseFs parity with LocalFs.
    let mem_fs = Arc::new(MemoryLakehouseFs::new());
    let local_fs = LocalFs::new(root);
    for key in local_fs.list_sync("ticks").unwrap() {
        mem_fs
            .put_atomic_sync(&key, &local_fs.get_bytes_sync(&key).unwrap())
            .unwrap();
    }
    let mem_store = ParquetTickStore::open_fs(mem_fs, cache_cap).await.unwrap();
    let mem_quotes = mem_store.read_quotes(&wide).await.unwrap();
    assert_eq!(mem_quotes, all_rel);

    // Empty memory store returns Unsupported, not fake empty vec.
    let empty_store = ParquetTickStore::open_fs(Arc::new(MemoryLakehouseFs::new()), 1024)
        .await
        .unwrap();
    let err = empty_store.read_quotes(&wide).await.unwrap_err();
    assert!(matches!(err, PortError::Unsupported(_)));
}

#[tokio::test]
async fn open_interest_and_catalog_lazy_readers_prune_dates_and_run_async() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let fut = InstrumentId::try_new(Exchange::Nfo, "NIFTY26OCTFUT").unwrap();

    // Write 5 daily OI files.
    for day in 1..=5u32 {
        let d = NaiveDate::from_ymd_opt(2026, 10, day).unwrap();
        write_oi_file(
            root,
            d,
            &[OpenInterestSnapshot {
                instrument: fut.clone(),
                as_of: d,
                open_interest: tantra_core::Quantity::try_new(Decimal::from(1000 * u64::from(day)))
                    .unwrap(),
            }],
        )
        .unwrap();
    }

    let oi_lazy = ParquetOpenInterestStore::open_lazy(root, None, true, 1024 * 1024).unwrap();
    assert_eq!(oi_lazy.indexed_partitions(), 5);
    assert_eq!(oi_lazy.partitions_decoded(), 0);

    // latest(None) starts at newest date and stops after decoding just 1 file!
    let latest = oi_lazy.latest(&fut, None).await.unwrap().unwrap();
    assert_eq!(latest.as_of, NaiveDate::from_ymd_opt(2026, 10, 5).unwrap());
    assert_eq!(oi_lazy.partitions_decoded(), 1);

    // history for a single middle day decodes only 1 additional file (2 total).
    let d3 = NaiveDate::from_ymd_opt(2026, 10, 3).unwrap();
    let hist = oi_lazy.history(&fut, d3, Some(d3)).await.unwrap();
    assert_eq!(hist.len(), 1);
    assert_eq!(oi_lazy.partitions_decoded(), 2);

    // async eager open works off runtime thread too.
    let oi_async = ParquetOpenInterestStore::open_async(root, None, true)
        .await
        .unwrap();
    assert_eq!(oi_async.latest(&fut, None).await.unwrap().unwrap(), latest);

    // CatalogInstrumentMaster lazy open via MemoryLakehouseFs & LocalFs.
    let mem = Arc::new(MemoryLakehouseFs::new());
    let local = LocalFs::new(root);
    for key in local.list_sync("open_interest").unwrap() {
        mem.put_atomic_sync(&key, &local.get_bytes_sync(&key).unwrap())
            .unwrap();
    }
    let mem_oi = ParquetOpenInterestStore::open_fs(mem, None, true, 4096)
        .await
        .unwrap();
    assert_eq!(mem_oi.latest(&fut, None).await.unwrap().unwrap(), latest);

    // Catalog error propagates cleanly when legacy instruments dir is absent.
    let err = CatalogInstrumentMaster::open_lazy(root, None, true, false, 4096).unwrap_err();
    assert!(matches!(err, CatalogError::Io(_)));
}
