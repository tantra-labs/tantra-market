# tantra-market

**L2 Eye (Rust).** Broker feeds, tick coalescing, 100+ indicators, Parquet lakehouse.

## Invariants
* Feeds implement `MarketDataFeed`; broker ticks/tokens map to canonical `tantra_core::Tick`/`Bar` at the anti-corruption layer.
* Bounded channels with coalescing backpressure; no allocations in indicator hot paths.
* Indicator crates are wasm-targetable; golden vectors against StockSharp references.

## Required skills & rules
* Skills: `simplify` and `code-review` (reviewing subagent, after non-trivial implementation).
* Rules (`.agents/rules/`, read when touching matching files): build-discipline (`--profile prod`, `make prod` before finishing), testing-and-verification (tests only in `tests/`), architecture-and-coupling, interface-first-and-modularity, coding-and-ddd, scalability-and-concurrency, security-and-secrets.
* Always `gap-tracking` / `handoff-hygiene` when touching `docs/{gaps,plans}` or `HANDOFF.md`; `subagent-discipline` when delegating.
* Verify: `make -C tantra-market check`, `make -C tantra-market test`, `make -C tantra-market prod`.
