# 0023 — `CoalescingTickBuffer` is tokio-bound; cannot live in wasm-clean `tantra-market-compute`

**Status**: open (2026-12-08), optional
**Area**: `crates/tantra-market-core/src/lib.rs` (~251) · **Severity**: low
**Plan**: root plan 0026 Phase 1.3b · **Related**: [0012](0012-coalescer-tick-loss.md)

## What's stubbed or hardcoded

`CoalescingTickBuffer` uses a tokio `mpsc` channel and an async `Mutex`, so it stays in `tantra-market-core` and cannot move into the wasm-clean `tantra-market-compute` crate.

## How to close it

1. Redesign as a sync, tokio-free core (latest-value map + explicit `drain` returning ticks and a drop counter), with an async shell in `tantra-market-core`.
2. Do it together with 0012 (unsent ticks must not be cleared; bounded maps with eviction; `BackpressurePolicy`).
3. Move the sync core to `tantra-market-compute`; keep the public API stable for `MarketDataEnricher`.

## Verify

`cargo check --target wasm32-unknown-unknown --profile prod -p tantra-market-compute`; `tests/` coalescing property tests; `make prod`.

## Dependencies

Market 0012 (shared design); no provider change needed.
