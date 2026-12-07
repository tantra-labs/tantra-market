# 0022 — `SessionBarAggregator` stamps aggregated bars with their close time, core v18 defines `Bar.timestamp` as the open time

**Status**: open
**Filed**: 2026-12-07 · **Kind**: contract drift · **Severity**: medium

## What's stubbed or hardcoded

- `crates/tantra-market-finance/src/aggregator.rs` (`BarAccumulator::to_bar`): `timestamp: self.ts_close_boundary`. The `interval` field is now stamped (core v18 migration), but a bar with `interval = M15` and a close-time `timestamp` claims the window `[close, close + 15m)`, which is the next window.
- `tests/aggregator_unit.rs` pins the close-time behaviour ("Close timestamp of HTF bar must be the session close (15:30:00)").

## Why

`tantra_core::Bar` documents `timestamp` as the bar OPEN time covering `[timestamp, timestamp + interval)`. Consumers that use the interval (lakehouse partitioning, indicators, ledger) read aggregated bars one window late.

## How to close it

1. Track the window open boundary in `BarAccumulator` (the calendar's `window_info` already derives the window) and emit that as `timestamp`.
2. Update `aggregator_unit.rs` to assert the open time; check downstream consumers of aggregated bars (`tantra-runtime-backtest`, indicators) for any dependence on close-time stamps.

**Verification**: golden test of a session aggregation asserting `[timestamp, timestamp + interval)` contains every source bar; `cargo test -p tantra-market-finance --profile prod`.
