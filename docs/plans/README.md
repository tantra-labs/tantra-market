# Plans Index — `tantra-market`

Per workspace rule `.agents/rules/gap-tracking.md`:
- Gaps are individual features (`docs/gaps/XXXX-*.md`).
- Plans are collections of gaps (`docs/plans/XXXX-*.md`).
- When implemented, plan documents are cleaned up from `docs/plans/` and recorded in this index.

## Active Plans

| # | Title | Target Scope | Status |
|---|---|---|---|
| [0002](0002-chart-pattern-analyzer.md) | Chart Pattern Analyzer — geometric patterns + multi-bar candlesticks with exact-Decimal trade geometry (`Phase D` empirical lakehouse edge statistics remains) | `tantra-market-compute` | Phases A–C Implemented (`62519a5`); Phase D Open — root plan `0008` §3 |
| [0005](0005-concept-indicator-library.md) | Concept & Indicator Library (`tantra-market-library` — optional Rust hot-indicator port only; `DynIndicator`/`IndicatorSpec` landed `62519a5`) | `tantra-market-library` | Deferred (2026-11-20) — Python `tantra_library` implemented in `tantra-strategies` plan `0005` |
| [0006](0006-design-review-2026-11.md) | tantra-market design review (2026-11): remaining cross-repo & deployment items (`0013` object_store, `0014` SSOT, `0015` L0 port, R4 `studies` L3 split, R5 `feedd`) | `tantra-market-*` | Substantially Implemented (`a35f767`, `62519a5`, `45df1d8`, `21083ba`); trimmed to remaining items |

## Implemented Plans

| # | Title | Target Scope | Implemented In |
|---|---|---|---|
| 0003 | Regime-Aware Period Slicer & Statistical Markov Engine (`PeriodSchedule` + `tantra-market-compute::finance::studies`) | `tantra-market-compute` | Implemented (`b4ba5be`, consolidated into `tantra-market-compute` in `d264471`): Phases 1–3 complete (`schedule`, `returns`, `spreads`, `streaks_markov`, `distributions`, `intraday_orb`, `correlation`, `options_events`), pure `Decimal`, `wasm32-unknown-unknown` green, verified in `studies_unit.rs`. |
| 0007 | Canonical `FeeSchedulePort` Adapter, Multi-Leg Options Payoff & Spread Capital Services (root plan 0024 Phase 1) | `tantra-market-compute` | `b35712d` (Phase A, `IndiaFeeSchedule` / `estimate_structure_round_trip`), `eca937b` (Phase B, `evaluate_option_structure`); follow-up gap 0018 (closed `b582ae5`), gap 0019 partially implemented (`62519a5`). |
| 0001 | Technical Indicator Breadth, Market Data Scope, and Derivatives Pricing | `tantra-market-compute` | Phases 1–3 implemented (`ddb5c3f`, `1983512`, `602a710`); Phase 4 decided — **decline global/68-country expansion by default; Tantra market data remains India-only (5 brokers)**. Plan document removed from active plans (cleanup commit). |
| 0004 | Composable Strategy, Optimization-Loop & Expiry-Hedge Primitives (`Track T21.1`) | `tantra-market-compute::finance::studies::pipeline` | Implemented (2026-11-20) — Phase 1 of [`0015`](../../../docs/plans/0015-elephant-edge-outer-buffer-strategy-and-agent-workbench.md): `SessionClock` + `SplitArtifactGuard`, `ZoneExtractor` (`ElephantZonesExtractor`, `Orb15Extractor`), `IndicatorPrimitive` (`StandardIndicatorEvaluator`), `EntrySignalPrimitive` (`ZoneTouchEntryFilter`, `RejectionWickFilter`, `OrbBreakoutEntryFilter`), `StopExitPolicy` (`OuterBufferStopPolicy`), `HedgeOverlayPolicy` (`HedgeSynthesizer`), `StrategyLoopKernel`, and IS/OOS + WFE + DSR `ParameterSweepRunner` in pure `Decimal` (`wasm32-unknown-unknown` green, golden-vector parity verified in `tests/pipeline_unit.rs`). Plan document removed per `.agents/rules/gap-tracking.md`. |
