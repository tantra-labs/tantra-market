# 0006 — tantra-market design review (2026-11): Remaining Cross-Repo & Deployment Items

**Status**: Substantially Implemented (`a35f767`, `62519a5`, `45df1d8`, `21083ba`); remaining items trimmed below
**Scope**: `tantra-market` · **Umbrella**: root `docs/plans/0021-workspace-design-review-2026-11.md`

## Completed

- **Gap `0010`** (2026-11-25): `WsClient` dead-connection deadline, backoff, dynamic auth refresh, subscription replay hooks, redacted logging.
- **Gap `0016`** (`a35f767`): pooled HTTP snapshot client timeouts, `SecretString`, distinct status-to-`MdError` mapping.
- **Gap `0011`** (`45df1d8`): `tantra-market-core::wire` `round_to_tick` & non-finite `MdError::Decode`, `arbitrary_precision` REST JSON Decimal decode, broker snapshot timestamps, injected `FeedClock`.
- **Gap `0012` + `0023`** (`62519a5`, `45df1d8`): wasm-clean tokio-free `CoalescingTickCore`, per-subscriber `CoalescingTickBuffer` with `BackpressurePolicy::CoalesceLatest`, `FeedHealth.dropped_count`, lossless `drain_coalesced`.
- **R1** (`45df1d8`): `FeedEvent::{Tick, Gap, Health}` (`FeedSequence`), `FailoverFeed`, `ReplayFeed`, `FeedShardConfig` + `partition_subscriptions`.
- **R2** (`62519a5`): `Black76Model`, relative-tolerance IV solver, shared `tantra_core::analytics::special::norm_cdf`, golden parity vectors.
- **R3** (`62519a5`): `DynIndicator`, `IndicatorSpec`, `Result<_, ParamError>` `try_new` constructors, orphan 1-line stub submodules removed.

## Remaining Items

| Item | Remaining Scope | Target |
|---|---|---|
| Gap [0013](../gaps/0013-store-memory-bounds-and-object-store.md) | `LakehouseFs`, `LocalFs`, `MemoryLakehouseFs`, `ByteLruCache`, lazy readers, and `spawn_blocking` landed (`21083ba`); **`object_store` (S3/GCS) adapter & intra-file row-group predicate pushdown** remain | Wave 3 / Deploy |
| Gap [0014](../gaps/0014-lakehouse-writer-ref-cas.md) | `RefStore`/`LocalRefStore` `O_EXCL` CAS lock, unique `hard_link`/`O_EXCL` parts, `_entry_sort_key` sort alignment, and `compact_v3_at` CAS rebase loop landed (`21083ba`); **cross-repo `tantra-data/schemas/lakehouse_v3/*.json` SSOT, cross-language CI fixture test, and object-store conditional-put** remain | Wave 4 (`tantra-data`) |
| Gap [0015](../gaps/0015-instrument-master-keying.md) | `(Exchange, Symbol)` keying & clean `Option` tokens/ISINs landed (`62519a5`); **collapsing duplicate `InstrumentMaster` traits/structs onto one L0 port in `tantra-core`** remains | Plan `0026` Ph 1.2 |
| **R4** *(crate split)* | `tantra-market-{indicators,finance}` merged into wasm-clean `tantra-market-compute` (`d264471`); **moving ~6k LOC `studies/` out to an L3 crate** remains alongside runtime/agent consumer wiring | Plan `0019` P4.1 |
| **R5** *(lifecycle daemon)* | `FeedCancellation`, `FeedClock`, `last_tick_age` landed (`45df1d8`); **optional singleton `tantra-market-feedd` binary, configurable Dhan base URL overrides, metrics trait & `docs/design/` leader/egress note** remain | Wave 3 / Root plan `0022` |
