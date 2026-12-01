# व्यापार・行情 tantra-market

> *Market Data: Multi-broker binary WebSockets, tick coalescing, 100+ technical indicators, and Parquet data loaders.*

High-throughput market data ingestion, normalization, and indicator calculation engine.

## Subcrates

- `tantra-market` — Thin re-export facade (`tantra_market::{normalizer, pricing, signals, ...}`)
- `tantra-market-core` — Feed ports (`MarketDataFeed`), `WsClient` transport, tick coalescing, reconnection
- `tantra-market-finance` — Calendars, costs/fee schedule, F&O grammar, India market pack, plus `pricing` (Black-Scholes, option structures) and `normalizer` (instrument master, corporate actions)
- `tantra-market-indicators` — Streaming technical indicators, screener predicates, plus `signals` (explainable signal detectors and rulesets)
- `tantra-market-store` — Parquet lakehouse, dataset readers, tick store and recorders
- `tantra-market-zerodha` — Zerodha Kite binary WebSocket feed
- `tantra-market-dhan` — Dhan WebSocket feed adapter (skeleton)

## Build & Test

```bash
make prod
make check
make test
```

License: AGPL-3.0.
