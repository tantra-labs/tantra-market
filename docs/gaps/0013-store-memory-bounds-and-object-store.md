# 0013 — Tick/OI/instrument stores need remote `object_store` adapter and row-group pushdown

**Status**: open (**partially implemented 2026-12-09**, `21083ba`)
**Filed**: 2026-11-23 — workspace design review (root plan 0021) · **Kind**: deployment · **Severity**: medium
**Plan**: [0006](../plans/0006-design-review-2026-11.md)

## Implemented (`21083ba`)

- Removed `tantra-agent-analytics` dependency (`tests/no_agent_dependency_tests.rs`).
- Added `LakehouseFs` port (`list`, `get_bytes`, `get_range`, `put_atomic`, `put_if_absent`, `exists`) with `LocalFs` (path-traversal-safe) and `MemoryLakehouseFs` (`src/storage.rs`).
- Added `ByteLruCache<K, V>` enforcing `current_bytes() <= max_bytes()` with LRU eviction counters.
- Added Hive/date/symbol-pruned lazy readers (`open_lazy*`, `open_async`, `open_fs`) with `spawn_blocking` parquet decode across `ParquetTickStore`, `ParquetOpenInterestStore`, `CatalogInstrumentMaster`, and `LakehouseDerivativesReader` (`tests/storage_and_lazy_readers.rs`, `tests/derivatives_readers.rs`).

## What remains

1. Add a concrete `object_store` crate (S3/GCS) adapter implementing `LakehouseFs` (`object_store` is not yet in `Cargo.lock`).
2. Add intra-file Parquet row-group / statistics predicate pushdown for multi-MB single partitions alongside Hive partition pruning.

**Verification**: `object_store` parity test against `LocalFs` / `MemoryLakehouseFs`; row-group skip count test; `cargo clippy --workspace --all-targets --profile prod -- -D warnings`, `make prod`.
