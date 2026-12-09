# 0014 — Lakehouse v3 cross-language JSON schema SSOT and object-store conditional-put `RefStore`

**Status**: open (**partially implemented 2026-12-09**, `21083ba`)
**Filed**: 2026-11-23 — workspace design review (root plan 0021) · **Kind**: design-flaw · **Severity**: medium
**Plan**: [0006](../plans/0006-design-review-2026-11.md)

## Implemented (`21083ba`)

- Added `RefStore` port and `LocalRefStore::compare_and_swap` (exclusive `O_EXCL` `.refs.lock` + RAII `Drop` guard + strict CAS check) (`src/manifest.rs`).
- Added `commit_entries_cas` (strict CAS even when `expected_parent = None`), updated `Lakehouse::compact_v3_at` with an 8-attempt CAS rebase loop on `RefConflict`, and replaced TOCTOU `next_part_path`/`.parquet.tmp` with unique uuid temp files + `hard_link`/`O_EXCL` slot reservation (`write_unique_part`) (`src/lakehouse.rs`).
- Aligned `entry_sort_cmp` with Python `tantra-data` `_entry_sort_key`; verified via `tests/manifest_cas_and_concurrency.rs`.

## What remains (cross-repo Wave 4 / `tantra-data` SSOT)

1. Publish canonical `schemas/lakehouse_v3/*.json` (Arrow field lists + canonical-JSON golden vectors) in `tantra-data` and consume them from `tantra-market-store` so schemas cannot drift (`rust` `lakehouse.rs` / `derivatives.rs` vs `tantra-data`).
2. Add an `object_store`-backed conditional-put `RefStore` adapter (paired with gap [0013](0013-store-memory-bounds-and-object-store.md)).
3. Add a cross-language CI round-trip test (Rust writes, Python reads, and reverse).

## Related

- Root gap `0018` (manifest/ref contract); `tantra-data` closed gap `0028` (`O_EXCL` ref CAS & lock on Python side).
