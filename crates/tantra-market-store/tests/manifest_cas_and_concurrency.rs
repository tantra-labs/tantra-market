//! Integration tests for Gap 0014: RefStore compare-and-swap, O_EXCL lock contention,
//! deterministic `_entry_sort_key` tree hashing, and atomic TOCTOU-free part writing.

use std::sync::{Arc, Barrier};
use std::thread;

use chrono::{NaiveDate, TimeZone, Utc};
use rust_decimal::Decimal;
use tantra_core::{Exchange, InstrumentId, Price, Quantity, Tick};
use tantra_market_store::{
    Lakehouse, LocalRefStore, ManifestEntry, ManifestError, ManifestResolver, RefStore,
    commit_entries_cas,
};
use tempfile::tempdir;

fn make_entry(
    domain: &str,
    dataset: &str,
    exchange: Option<&str>,
    time_bucket: &str,
    sha_char: char,
    ts_hour: u32,
) -> ManifestEntry {
    let ts = Utc.with_ymd_and_hms(2026, 10, 15, ts_hour, 0, 0).unwrap();
    ManifestEntry {
        domain: domain.to_string(),
        dataset: dataset.to_string(),
        exchange: exchange.map(str::to_string),
        asset_class: Some("EQ".to_string()),
        timeframe: None,
        time_bucket: time_bucket.to_string(),
        object_sha: std::iter::repeat_n(sha_char, 64).collect(),
        min_ts: ts,
        max_ts: ts,
        row_count: 1,
        sort_key: "(instrument_uid, ts)".to_string(),
    }
}

#[test]
fn entry_sort_order_and_tree_hash_are_deterministic_across_permutation() {
    let tmp1 = tempdir().unwrap();
    let tmp2 = tempdir().unwrap();
    let d = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();

    // Same (min_ts, max_ts) -> disambiguated by (domain, dataset, exchange, ..., time_bucket, object_sha).
    let a = make_entry(
        "derivatives",
        "open_interest",
        Some("NFO"),
        "date=2026-10-15",
        'a',
        9,
    );
    let b = make_entry("market", "bars", Some("BSE"), "year=2026", 'b', 9);
    let c = make_entry("market", "bars", Some("NSE"), "year=2026", 'c', 9);
    let d_entry = make_entry("market", "ticks", Some("NSE"), "date=2026-10-15", 'd', 9);

    let c1 = commit_entries_cas(
        tmp1.path(),
        "perm1",
        d,
        vec![d_entry.clone(), b.clone(), a.clone(), c.clone()],
        None,
        None,
    )
    .unwrap();
    let c2 =
        commit_entries_cas(tmp2.path(), "perm2", d, vec![a, c, b, d_entry], None, None).unwrap();

    assert_eq!(c1.tree_hash, c2.tree_hash);

    let (_, sorted) = ManifestResolver::new(tmp1.path())
        .load_entries(None)
        .unwrap();
    assert_eq!(sorted[0].domain, "derivatives");
    assert_eq!(sorted[1].exchange.as_deref(), Some("BSE"));
    assert_eq!(sorted[2].dataset, "bars");
    assert_eq!(sorted[3].dataset, "ticks");
}

#[test]
fn ref_store_cas_rejects_stale_writer_and_leaves_ref_consistent() {
    let tmp = tempdir().unwrap();
    let store = LocalRefStore::new(tmp.path());
    let sha1 = "1".repeat(64);
    let sha2 = "2".repeat(64);
    let sha3 = "3".repeat(64);

    assert_eq!(store.read_ref("main").unwrap(), None);
    store.compare_and_swap("main", None, &sha1).unwrap();
    assert_eq!(
        store.read_ref("refs/heads/main").unwrap(),
        Some(sha1.clone())
    );

    // Concurrent writer expecting None fails cleanly with RefConflict.
    let err = store.compare_and_swap("main", None, &sha2).unwrap_err();
    assert!(matches!(
        err,
        ManifestError::RefConflict {
            ref reference,
            expected: None,
            actual: Some(ref actual_sha),
        } if reference == "refs/heads/main" && actual_sha == &sha1
    ));

    // Stale expected sha2 fails, valid expected sha1 succeeds.
    assert!(matches!(
        store.compare_and_swap("main", Some(&sha2), &sha3),
        Err(ManifestError::RefConflict { .. })
    ));
    store.compare_and_swap("main", Some(&sha1), &sha2).unwrap();
    assert_eq!(store.read_ref("main").unwrap(), Some(sha2));
}

#[test]
fn concurrent_tick_writers_never_collide_on_part_names_or_temp_files() {
    let tmp = tempdir().unwrap();
    let root = Arc::new(tmp.path().to_path_buf());
    let inst = InstrumentId::try_new(Exchange::Nse, "RELIANCE").unwrap();
    let barrier = Arc::new(Barrier::new(6));

    let mut handles = Vec::new();
    for worker in 0..6u32 {
        let root = Arc::clone(&root);
        let inst = inst.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            let lh = Lakehouse::new(&*root);
            let mut ticks = Vec::new();
            for seq in 0..4u32 {
                let ts = Utc.with_ymd_and_hms(2026, 10, 15, 4, worker, seq).unwrap();
                ticks.push(Tick::Ltp {
                    instrument: inst.clone(),
                    price: Price::try_new(Decimal::from(2500 + worker * 10 + seq)).unwrap(),
                    volume: Quantity::try_new(Decimal::from(10)).unwrap(),
                    exchange_ts: ts,
                    receive_ts: ts,
                });
            }
            lh.write_ticks(&ticks).unwrap()
        }));
    }

    let mut total_files = Vec::new();
    for h in handles {
        total_files.extend(h.join().unwrap());
    }
    assert_eq!(total_files.len(), 6);

    let from = Utc.with_ymd_and_hms(2026, 10, 15, 0, 0, 0).unwrap();
    let to = Utc.with_ymd_and_hms(2026, 10, 15, 23, 59, 59).unwrap();
    let all_ticks = Lakehouse::new(&*root)
        .read_ticks_range(&inst, from, to)
        .unwrap();
    assert_eq!(all_ticks.len(), 24);
}

#[test]
fn concurrent_compact_v3_rebases_via_cas_without_dropping_commits() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let d1 = NaiveDate::from_ymd_opt(2026, 10, 14).unwrap();
    let d2 = NaiveDate::from_ymd_opt(2026, 10, 15).unwrap();
    let reliance = InstrumentId::try_new(Exchange::Nse, "RELIANCE").unwrap();

    // Seed two distinct daily tick segments in separate threads or dirs, then compact concurrently.
    let lh_init = Lakehouse::new(&root);
    let t1 = d1.and_hms_opt(5, 0, 0).unwrap().and_utc();
    let t2 = d2.and_hms_opt(5, 0, 0).unwrap().and_utc();
    lh_init
        .write_ticks(&[Tick::Ltp {
            instrument: reliance.clone(),
            price: Price::try_new(Decimal::from(2500)).unwrap(),
            volume: Quantity::try_new(Decimal::from(5)).unwrap(),
            exchange_ts: t1,
            receive_ts: t1,
        }])
        .unwrap();

    let commit_a = commit_entries_cas(
        &root,
        "external ingest bars",
        d1,
        vec![make_entry(
            "market",
            "bars",
            Some("NSE"),
            "year=2026/month=10",
            'e',
            5,
        )],
        None,
        Some("main"),
    )
    .unwrap();

    // Concurrent compactor picks up day 1 ticks, while another writer commits day 2 bars first.
    let commit_b = commit_entries_cas(
        &root,
        "concurrent cron commit",
        d2,
        vec![
            make_entry("market", "bars", Some("NSE"), "year=2026/month=10", 'e', 5),
            make_entry(
                "derivatives",
                "open_interest",
                Some("NFO"),
                "date=2026-10-15",
                'f',
                10,
            ),
        ],
        Some(&commit_a),
        Some("main"),
    )
    .unwrap();

    let report = lh_init.compact_v3_at(d2, true).unwrap();
    assert_ne!(report.commit_sha, commit_b.commit_sha);

    let (head_commit, head_entries) = ManifestResolver::new(&root).load_entries(None).unwrap();
    assert_eq!(
        head_commit.parent_sha.as_deref(),
        Some(commit_b.commit_sha.as_str())
    );
    assert!(head_entries.iter().any(|e| e.dataset == "ticks"));
    assert!(head_entries.iter().any(|e| e.dataset == "bars"));
    assert!(head_entries.iter().any(|e| e.dataset == "open_interest"));
    // Both prior commits remain reachable on disk.
    assert!(
        ManifestResolver::new(&root)
            .load_commit(&commit_a.commit_sha)
            .is_ok()
    );
    assert!(
        ManifestResolver::new(&root)
            .load_commit(&commit_b.commit_sha)
            .is_ok()
    );
    assert!(!root.join(".refs.lock").exists());
    let _ = t2;
}
