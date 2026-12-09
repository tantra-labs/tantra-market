# 0003 — Real broker WebSocket feed implementations

**Status**: open — **feature tracker, 2 of 5 shipped 2026-11-13 (T3.3); hardened 2026-12-09 (`45df1d8`)**.

Cross-reference: root gap `docs/gaps/0001-market-broker-feed-stubs.md`
(provider repo `tantra-market`).

## What's real

Two broker adapters are real `MarketDataFeed` implementations built on
`tantra-market-core`'s `WsClient`/`SymbolMapper`/`ReconnectionManager`, each with
golden-byte-tested wire decoders, exact-`Decimal` JSON snapshot parsing,
tick-rounded binary decode, injected `FeedClock`/`FeedCancellation`,
per-subscriber `CoalescingTickBuffer` fan-out, and per-broker `QuoteRateLimiter`
with `429 Retry-After` backoff (`45df1d8`):

| Broker | Crate | Wire protocol | Commits |
|---|---|---|---|
| Dhan | `tantra-market-dhan` | DhanHQ v2 Live Market Feed (LE binary ticker/quote/OI/prev-close/full/disconnect + REST LTP snapshot) | `fb82571`, `45df1d8` |
| Zerodha | `tantra-market-zerodha` | Kite Connect 3 ticker (binary frames: ltp 8 / quote 44 / full 184, index quote 28 / full 32 + REST LTP snapshot) | `ad79205`, `45df1d8` |

## What remains

Empty stub crates for **Upstox**, **Fyers**, and **Angel One** were removed
2026-11-13 (root plan 0003 Phase 1) and are re-added only when their WS wire
protocols + REST snapshot paths are implemented:

1. **Upstox** — binary WebSocket feed (ticker/quote/full modes).
2. **Fyers** — v3 Data Socket (`sf`/`if` JSON-text payloads; raw subscribe request captured from `fyers_apiv3`).
3. **Angel One** — SmartAPI 2.0 WebSocket (compressed/JSON tick payloads).
