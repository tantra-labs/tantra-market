# 0017 — Statutory fee schedules duplicated 4× and no multi-leg exact-Decimal option payoff/break-even service

**Status**: open
**Area**: `crates/tantra-market-finance`, `crates/tantra-market-pricing`
**Plan**: [`0007`](../plans/0007-canonical-fee-margin-and-options-payoff-services.md) (root [`0024`](../../../docs/plans/0024-autonomous-portfolio-aware-verifiable-research-platform.md), root gap [`0032`](../../../docs/gaps/0032-missing-cashflow-sip-simulation-and-options-capital-suitability.md))

## What's duplicated or missing

1. **Statutory fee duplication**: `tantra-market-finance::india::costs` implements the researched Finance Act 2026 segment tables, **but does not implement a shared L0 `FeeSchedulePort`**, causing `tantra-agent-chat-tools/src/calc.rs` (with stale hardcoded rates), `tantra-ui-core`, and `tantra-ui-web/src/lib/indian-charges.ts` to maintain separate copies.
2. **Single-leg-only pricing & unhedged margin**: `tantra-market-pricing` prices individual contracts (`BlackScholesModel`), while `MarginModel` in `tantra-market-finance` lacks spread margin offsets and multi-leg net-fee-adjusted break-even / `PayoffCurveSpec` generation needed to answer *"I have ₹10,000 — is that a good Options trade I can take?"* (e.g., comparing a naked long call vs a defined-risk bull call spread net of ₹80 + STT round-trip friction).

## Why

`india::costs` was wired directly into `tantra-ledger-journal` and `tantra-runtime-strategy` without an L0 port, and `tantra-market-pricing` predated multi-leg retail capital-feasibility dossiers.

## How to close it

1. Implement L0 `FeeSchedulePort` on `VenueCostRegistry` in `tantra-market-finance` (`wasm32` targetable so `tantra-ui` / `tantra-ui-web` WASM can call the exact same Rust logic).
2. Add `OptionStructureEvaluator` in `tantra-market-finance` / `tantra-market-pricing` computing multi-leg expiry + `T+n` payoff grids (`PayoffCurveSpec`), exact after-fee break-evens, `1σ` IV move cones, net theta/day, max-loss bounds, and hedged spread margin offsets in `MarginModel`.
3. Verify against golden contract-note and multi-leg payoff fixtures in `tests/option_structure_tests.rs`.
