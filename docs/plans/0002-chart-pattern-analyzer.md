# 0002 — Chart Pattern Analyzer (Phase D Empirical Edge Statistics)

**Status**: Phases A–C Implemented (`62519a5`); Phase D Open
Roadmap: root [plan 0008](../../../docs/plans/0008-trade-signal-generator.md) §3 · Wire type: [`tantra-core` plan 0005](../../../tantra-core/docs/plans/README.md#implemented-plans) §2a (`ChartPattern`).

## Implemented Phases A–C (`62519a5`)

- **Phase A**: `PatternAnalyzer::analyze(&[Bar], Timeframe, &PatternParams) -> Vec<ChartPattern>` (`crates/tantra-market-compute/src/indicators/signals/patterns.rs`) with causal `SwingPivot` confirmation (`confirmed_idx = bar_idx + pivot_span`), exact `Decimal` trade geometry, and invalidation pruning.
- **Phase B**: Geometric detectors (bull/bear flags & pennants, ascending/descending/symmetric triangles, rectangle/Darvas box, double top/bottom, head & shoulders / inverse H&S, rising/falling wedges, cup-and-handle, VCP) with advisory `0..=100` quality scoring.
- **Phase C**: `MultiBarCandlestick` detector + additive frozen catalog reason codes (`catalog.rs`, `detectors/price_action.rs`).
- **Verification**: `chart_patterns_unit.rs`, `chart_patterns_causal.rs` (no-repaint proptest, invalidation pruning, near-miss rejections), `chart_patterns_golden.rs`, `wasm32-unknown-unknown` green.

## Remaining Scope — Phase D: Per-Pattern Edge Statistics

- Run offline point-in-time empirical study over historical Lakehouse data measuring per `PatternKind × Timeframe`: hit rate to measured target, invalidation failure rate, average/median `R`, and bars to target.
- Publish versioned statistics table consumed by `TradePlanner` presets before permitting `quality` or edge stats to scale `risk_pct` or gate entries.
