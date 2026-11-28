# Plan 0007: Canonical Fee-Schedule Adapter, Multi-Leg Options Payoff & Spread Margin Services

**Status**: Proposed (Planning-Only — No Code Landed)
**Date**: 2026-11-28
**Target Scope**: `tantra-market-finance`, `tantra-market-pricing`
**Master Plan**: [`docs/plans/0024-autonomous-portfolio-aware-verifiable-research-platform.md`](../../../docs/plans/0024-autonomous-portfolio-aware-verifiable-research-platform.md)

## 0. Executive Summary & Objective

Promote `tantra-market-finance` and `tantra-market-pricing` into the **single workspace implementation** of Indian & global statutory transaction charges (`FeeSchedulePort`) and multi-leg exact-`Decimal` option payoff, break-even, theta-bleed, and hedged-spread margin calculation—retiring 3 downstream fee-calculation copies (`tantra-agent-chat-tools/src/calc.rs`, `tantra-ui-core`, `tantra-ui-web/src/lib/indian-charges.ts`) and powering Use Case 2 (`₹10,000` options trade evaluation).

## 1. Context & Gaps Covered

- [`docs/gaps/0017-single-source-fee-and-options-breakeven-calculator.md`](../gaps/0017-single-source-fee-and-options-breakeven-calculator.md)

## 2. Component Specifications & Phases

### Phase A — `FeeSchedulePort` Implementation (`tantra-market-finance`)
1. Implement L0 `tantra_core::ports::FeeSchedulePort` on `IndiaCostSchedule` (covering NSE/BSE equity delivery, intraday, futures, and Finance Act 2026 options `0.15%` sell STT + broker flat/percentage profiles) and `ZeroFeeSchedule` / `VenueCostRegistry` (`wasm32-unknown-unknown` clean).
2. Add round-trip multi-leg fee estimator (`estimate_round_trip_fees`) returning exact `FeeBreakdown` + `fee_drag_bps(capital)`.

### Phase B — Multi-Leg Option Payoff, Break-Even & Hedged Margin (`tantra-market-pricing` + `tantra-market-finance`)
1. Add pure `Decimal` `evaluate_option_structure(legs: &[OptionLegSpec], spot: Price, iv_surface: &dyn VolLookup, fee_port: &dyn FeeSchedulePort) -> OptionStructureReport`:
   - Exact expiry payoff curve + `T+k` Black-76/BS theoretical curve (`PayoffCurveSpec` in L0), exact piecewise-linear break-even strikes, net Greeks (`delta`, `gamma`, `theta_per_day`, `vega`), max profit, max loss (detecting unbounded short tails), and hedged vertical/iron-condor margin benefit in `MarginModel`.
