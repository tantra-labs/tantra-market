# 0005 — Concept & Indicator Library (`tantra-market-library`)

**Status**: Deferred (2026-11-20) — optional Rust hot-indicator port only. Parent: root plan 0016.

> **Superseded/Deferred**: The canonical Concept & Indicator Library is implemented in Python in `tantra-strategies` plan `0005` (`tantra_library` + `tantra-library-mcp`), and object-safe `DynIndicator` / `IndicatorSpec` / `Result<_, ParamError>` constructors landed in `tantra-market-compute` (`62519a5`). This plan remains solely as an **optional** deferred Rust port of hot indicators (`ind.predictive-ranges`, `ind.vidya`, `ind.vidya-trend`, `ind.reversal-bars`) and embedded manifest DAG evaluation if profiling shows Python evaluation is a bottleneck.

## Remaining Optional Work (If Profiled Needed)

1. `crates/tantra-market-library/` (`Registry::builtin()` over embedded YAML+Markdown manifests, topological DAG validation, `LibraryError`, `IndicatorFrame`).
2. `Decimal` CMO (`ind.cmo`) + `ind.vidya` / `ind.alligator` / `ind.volume-delta-pct` / `ind.predictive-ranges` / `ind.vidya-trend` / `ind.reversal-bars` and detector counterparts, staying `wasm32-unknown-unknown` clean.
3. Optional parity against Python `tantra_library` golden vectors + runtime/FFI wiring.
