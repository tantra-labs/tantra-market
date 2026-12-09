# 0015 — Unify duplicate `InstrumentMaster` traits/structs onto canonical L0 port

**Status**: open (**partially implemented 2026-12-09**, `62519a5`)
**Filed**: 2026-11-23 — workspace design review (root plan 0021) · **Kind**: design-flaw · **Severity**: medium
**Plan**: [0006](../plans/0006-design-review-2026-11.md)

## Implemented (`62519a5`)

- Fixed `tantra_market_compute::finance::normalizer::InstrumentMaster`:
  - `symbol_index` now keys by `(Exchange, Symbol)` so `NSE:RELIANCE` and `BSE:RELIANCE` (or `NFO`) never overwrite each other.
  - Empty tokens/ISINs are normalized to `None` (`clean_opt`), never stamped as `""` or indexed under `""`.
  - Added `require_token` returning `Err(InstrumentMasterError::MissingToken)` and deterministic `exchange_rank` sorting; verified in `tests/normalizer_unit.rs`.

## What remains (cross-crate / Plan `0026` Phase 1.2)

- Collapse the three `InstrumentMaster` definitions (`tantra_core::ports::InstrumentMaster`, `tantra-market-store::ports::InstrumentMaster`, and `tantra_market_compute::finance::normalizer::InstrumentMaster`) onto one canonical L0 port in `tantra-core`, leaving `normalizer` strictly as pure broker CSV/JSON parsers and `CatalogInstrumentMaster` as the store adapter (root gap `0019`, plan `0019` P4.3).
