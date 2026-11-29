# HANDOFF — `tantra-market`

**Status**: Plan 0007 implemented 2026-11-28 (gap 0017: `b35712d` fee port, `eca937b` option structure);
follow-up gap 0018 closed 2026-11-30 (`b582ae5`, MCX/CDS fees); gap 0019 (MCX agri rates) and
design-review plan 0006 (gaps 0011–0016) open.

## Phase / Slice Status

- **Plan 0007** (root plan 0024 Phase 1 L2):
  - `b35712d` — `tantra-market-finance`: `IndiaFeeSchedule` (exact-Decimal `FeeSchedulePort`, NSE/BSE cash +
    NFO, Finance Act 2026 STT, `BrokerageRule`), `ZeroFeeSchedule`, `estimate_structure_round_trip`.
  - `eca937b` — `tantra-market-pricing`: `evaluate_option_structure` (net-of-fee expiry payoff
    `PayoffCurveSpec`, break-evens, max P/L, net Greeks, T+k curve, IV 1σ move, risk profile, capital estimate).
- Earlier: plan 0001 (indicators, Black-Scholes pricing), T5/T7 projection readers, tantra-data plan 0012
  classifications reader (`5fb22ae`) — see git history.

## Decisions & Discoveries

- Fee rates mirror tantra-ledger `TaxCalculator` (newest Decimal copy). Default brokerage differs on options:
  flat ₹20/order here vs 0.03%-capped in the ledger. The legacy f64 `CostModel` / `SttRates` /
  `NseCashEquitySchedule` still carry pre-2026 STT; new consumers should use `IndiaFeeSchedule`.
- Downstream fee copies (tantra-agent `calc.rs`, tantra-ui-core, tantra-ui-web `indian-charges.ts`) are
  retired by their own plans (tantra-agent 0022, tantra-ui 0012, tantra-ui-web 0019), not here.
- Option structure fees are a conservative round trip at entry prices. Undefined-risk structures have no
  capital estimate until broker SPAN (tantra-exec gap 0013 `estimate_basket_margin`). The f64
  `MarginModel` was not extended.
- Pre-existing DAG smell: L1 `tantra-ledger-journal` depends on `tantra-market-finance` (segment tables).
- Pricing keeps the documented f64 exception inside Black-Scholes only; `structure.rs` is pure Decimal.

## Immediate Next Step

- Design-review plan 0006 gaps 0011–0016, or gap 0019 (MCX agri commodity class; needs a
  `tantra-core` `FeeEstimateRequest` field).

## Operating Invariants

- Canonical build profile is `prod` (`make prod`, `cargo test --workspace --profile prod`).
- No `#[test]` in `src/`; tests live in `tests/`. Zero floats across crate boundaries.
