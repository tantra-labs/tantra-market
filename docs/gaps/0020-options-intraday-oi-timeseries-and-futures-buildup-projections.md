# 0020 — Missing minute-level option-chain OI/straddle timeseries reader and 50-session futures buildup/cycle projections

**Status**: open
**Area**: `crates/tantra-market-store` (`ManifestResolver`, `OpenInterestStore`), `crates/tantra-market-indicators` (`oi_levels`, `buildup`)
**Related**: `tantra-data/docs/gaps/0037-intraday-chain-timeseries-and-rolling-futures-oi-cycle-projections.md`, `tantra-runtime/docs/gaps/0046-derivatives-lab-oi-timeseries-and-futures-cycle-endpoints.md`, `tantra-ui-web` design `0003` (`Options Lab` & `Futures Lab`)

## What's missing

1. **Minute-level intraday option-chain OI & straddle timeseries reader (`tantra-market-store`)**:
   - `ParquetOpenInterestStore` (closed gap `0002` / `0008`) reads daily `derivatives/open_interest` snapshots, and `ChainReader` (closed gap `0001`) enumerates point-in-time option chains, but there is no `IntradayChainTimeseriesReader` port/adapter reading minute-by-minute (`09:15`–`15:30` IST) `PE − CE` OI difference, PCR trajectory, ATM/wing straddle premium decay, or expired weekly session snapshots from Lakehouse v3 (`derivatives/intraday_chain`) or live broker tick streams (`LiveQuoteStore`).
2. **Continuous near-month 50-session futures buildup & cycle scanner (`tantra-market-store` + `tantra-market-indicators`)**:
   - `BuildupAnalyzer` classifies single-step four-quadrant buildup (`Long Buildup`, `Short Buildup`, `Short Covering`, `Long Unwinding`), but lacks:
     - a Lakehouse v3 reader over continuous near-month futures (`derivatives/futures_continuous_oi`) returning 50-session `(spot_close, fut_close, price_chg_pct, oi_contracts, oi_chg_pct, basis_pct, annualized_carry_pct)`, and
     - WASM-targetable pure-`Decimal` `SmartOiZone` (`3`-strike contiguous support/resistance clustering + unwind-breakout detection) and `FuturesOiCycleScanner` (`|LB_days - SB_days| <= 5` range-bound option-sell regime vs sustained accumulation/distribution) in `tantra-market-indicators`.

## Why

`tantra-ui-web` shipped `Options Lab` (`src/lib/options-lab.ts`) and `Futures Lab` (`src/lib/futures-lab.ts`) with pure-`Decimal` client analytics and explicit `ShieldCheck` provenance banners citing this gap whenever minute-by-minute intraday OI history or 50-session continuous futures OI bhavcopy data is absent.

## How to close it

1. Define `IntradayChainTimeseriesReader` and `FuturesContinuousOiReader` ports in `tantra-market-store` backed by `ManifestResolver` (`derivatives/intraday_chain` & `derivatives/futures_continuous_oi` from `tantra-data` gap `0037`) plus an in-memory ring-buffer accumulator on `LiveQuoteStore` during live sessions.
2. Add pure-`Decimal`, zero-I/O, `wasm32-unknown-unknown`-clean `SmartOiZoneDetector` and `FuturesCycleScanner` in `crates/tantra-market-indicators` (with `proptest` invariants in `tests/`) so Rust runtime, WASM UI, and AI agents share a single canonical implementation.
3. Expose both readers to `tantra-runtime` (`tantra-runtime/docs/gaps/0046-derivatives-lab-oi-timeseries-and-futures-cycle-endpoints.md`).
