# व्यापार・行情 tantra-market

> *Market Data: Multi-broker binary WebSockets, tick coalescing, 100+ technical indicators, and Parquet data loaders.*

High-throughput market data ingestion, normalization, and indicator calculation engine.

## Subcrates

- `tantra-market-core` — Feed ports (`MarketDataFeed`), `WsClient` transport, tick coalescing, reconnection
- `tantra-market-compute` — Pure compute: `finance` (calendars, costs/fee schedule, F&O grammar, India market pack, `pricing` Black-Scholes, `normalizer` instrument master/corporate actions) and `indicators` (streaming technical indicators, screener predicates, `signals` detectors and rulesets)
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
