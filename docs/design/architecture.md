# `tantra-market` — Market Data Bounded Context Architecture

> Tier 2A "Eye" of the Tantra event pipeline: ingest, normalize, and compute
> on Indian market data. Ported from `honba-me`; now a pure-Rust workspace of
> **7 crates** (`tantra-market` facade, `core`, `finance` incl. `pricing` and
> `normalizer`, `indicators` incl. `signals`, `store`, `zerodha`, `dhan`).

## 1. Bounded Context & Responsibility

`tantra-market` owns everything between the broker wire and the domain crates:

```mermaid
flowchart LR
    Broker["Broker WS (Kite / Upstox / Fyers / Angel One / Dhan)"] --> ACL["Broker ACL crates (stubs)"]
    ACL --> Core["tantra-market-core (MarketDataFeed, WsClient)"]
    Core --> Store["tantra-market-store (Lakehouse, readers)"]
    Store --> Domain["tantra-core (Tick / Bar) → tantra-ledger / tantra-runtime"]
    Core --> Finance["tantra-market-compute::finance (calendar, costs, F&O grammar)"]
    Finance --> Pricing["tantra-market-compute::finance::pricing (Black-Scholes)"]
    Store --> Indicators["tantra-market-compute::indicators"]
    Indicators --> Signals["tantra-market-compute::indicators::signals"]
```

It provides: canonical feed ports (`MarketDataFeed`), shared WebSocket
transport (`WsClient`), tick coalescing and reconnection management, the
instrument-master and corporate-actions normalizer, a streaming indicator
catalog, explainable signal detectors, Black-Scholes pricing with exact
`Decimal` Greeks, and a Hive-partitioned Parquet lakehouse.

## 2. Workspace Topology — 7 Crates

Root plan `0025` Phase 1 (2026-12-01) folded `tantra-market-pricing` and `tantra-market-normalizer` into `tantra-market-finance`, and `tantra-market-signals` into `tantra-market-indicators`; plan 0026 Phase 1 then merged `tantra-market-finance` and `tantra-market-indicators` into the single `tantra-market-compute` crate (modules `finance`, `indicators`).

| Sub-Crate | Role | Status |
| :--- | :--- | :--- |
| `tantra-market` | Thin re-export facade (`normalizer`, `pricing`, `signals`, ...) | **Implemented** |
| `tantra-market-core` | Canonical feed ports & shared machinery: `MarketDataFeed`, `Subscription`/`Mode`, `SymbolMapper`, `CoalescingTickBuffer`, `ReconnectionManager`, `MarketDataEnricher`, `FeedHealth`, `WsClient` + `ws_client.rs` transport | **Implemented** |
| `tantra-market-compute::finance` | Generic market contracts (`MarketCalendar`, `CostSchedule`, `InstrumentRules`, `SymbolGrammar`, `ExpiryRules`, `MarginModel`, `SettlementRules`, `MarketProfile`/`MarketRegistry`, `SessionBarAggregator`) + the `india` market pack (`NseCalendar`, `CostModel`/`SttRates`, `FnoContract` grammar, `Nifty50`, `IndiaMarketProfile`) + `null` offline test pack; `pricing` (`PricingModel` + `BlackScholesModel`, f64 internally, exact `Decimal` at the boundary, five Greeks, IV bisection, multi-leg option structures); `normalizer` (`InstrumentMaster` loaders for Zerodha CSV / Upstox JSON / NSE equity CSV + `CorporateActions` price adjustment) | **Implemented** |
| `tantra-market-compute::indicators` | `Indicator` trait (GAT) + streaming indicators + `screener` AST predicates + `render` contract; `signals` (frozen reason catalogue `REASON_CODES`, detector specs, `signals/day:v1` and `signals/swing:v1` rulesets, causal confluence `engine::compute`) | **Implemented** |
| `tantra-market-store` | Parquet lakehouse v2 (`Decimal128(18,4)`), immutable `Dataset`/`ColumnarSlice`, `DatasetReader`, dated `CatalogInstrumentMaster`, `ParquetTickStore`, `LiveQuoteStore`, `BhavcopyConnector`, `TickRecorder`, `InMemoryTickReader`, `ReportWriter` exporters, legacy→canonical bridge | **Implemented** |
| `tantra-market-zerodha` | Kite Connect 3 binary WebSocket `MarketDataFeed` | **Implemented** |
| `tantra-market-dhan` | Dhan WebSocket feed adapter | **Skeleton** — `DhanFeed` struct + `MarketDataFeed` impl returning an empty stream; no Dhan wire protocol |

## 3. Dependency & Layering

```text
pure compute (WASM-portable)          async / I/O
────────────────────────────          ─────────────
tantra-market-compute                tantra-market-core     (tokio, tokio-tungstenite)
  (finance + indicators,             tantra-market-store    (arrow, parquet, tokio)
   pricing, normalizer, signals)     tantra-market-{zerodha,dhan}
```

* **Pure compute crates** (`indicators`, `signals`, `normalizer`, `finance`)
  depend only on `tantra-core` + serde/chrono/rust_decimal — no `tokio`, no
  I/O, compiles cleanly to `wasm32-unknown-unknown`.
* **I/O crates** (`core`, `store`) depend on `tokio`/`arrow`/`parquet`.
  `tantra-market-store` additionally depends on `tantra-agent-analytics`
  for the `PerformanceReport` type used by its `ReportWriter` exporters.
* Everything depends on the canonical `tantra-core` types (`Tick`, `Bar`,
  `InstrumentId`, `Price`, `Quantity`).

## 4. Domain Purity & Determinism

* **Zero floats in financial paths**: prices, quantities, and streaming
  indicator internals (`tantra-market-compute::indicators`) use `tantra_core`
  `Price`/`Quantity` and exact `rust_decimal::Decimal`. The documented
  exceptions — Black-Scholes internals (`pricing`, f64 isolated behind the
  `Decimal` boundary) and the legacy `store::wire` types — never cross a
  public financial API as floats.
* **Causal, clock-free signals**: `tantra-market-compute::indicators::signals::engine::compute`
  reads only bars `<= N` for the signal at bar `N`; no clock, no I/O, no
  lookahead.
* **Point-in-time data**: `CatalogInstrumentMaster` and `Lakehouse` partition
  by IST calendar date; `read_ticks_range`/`read_bars_range` are pure
  functions of the stored parquet.
* **Explicit clocks only at the boundary**: feed/reconnection code takes
  `DateTime<Utc>` explicitly; domain math never queries the wall clock.

## 5. Zero-I/O / WASM Retargetability

The four pure-compute crates declare no `tokio` dependency and compile to
`wasm32-unknown-unknown`. `tantra-market-store`'s file loaders accept raw
bytes (`InstrumentMaster::load_*_csv`) so callers can memory-map master files
without touching the filesystem on the WASM target.

## 6. Testing

All tests live in `tests/` parallel to each crate's `src/` (no in-file
`#[test]`). Coverage includes: feed-trait and enricher tests (`core`),
calendar/costs/expiry/F&O-grammar/India-pack tests (`finance`), per-indicator
unit tests + golden vector batches + screener conformance (`indicators`),
catalog/detector/engine/levels/price-action tests (`signals`),
Black-Scholes + implied-vol tests (`pricing`), normalizer instrument-master
tests, and lakehouse/dataset/reader/bhavcopy integration tests (`store`).

## 7. Known Gaps & Plans

* Broker WebSocket feed crates are empty stubs → `docs/gaps/0003-*`
  (cross-ref root gap 0001). `feed`/`loaders` are empty stubs →
  `docs/gaps/0004-*` (cross-ref root gap 0002). Options-chain enumeration and
  open-interest history are open gaps `0001`/`0002`.
* Plan `0001` (indicator breadth + pricing + wire-mapping verification) is
  implemented and recorded in `docs/plans/README.md`.

## Related

* `tantra-core` — canonical `Tick`/`Bar`/`InstrumentId` and the sync port traits.
* `tantra-risk`, `tantra-ledger`, `tantra-runtime` — downstream consumers of market data.
* `tantra-agent-analytics` — `PerformanceReport` consumed by `store::export`.
