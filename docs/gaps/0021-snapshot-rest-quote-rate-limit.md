# 0021 — Snapshot REST calls are not rate-limited per broker

**Status**: open
**Filed**: 2026-12-03 — split out of closed gap 0016 (root gap 0011) · **Kind**: design-flaw · **Severity**: low

## What's stubbed or hardcoded

`KiteFeed::fetch_snapshot` and `DhanFeed::fetch_snapshot` (and the reconnect gap-fill hook that
calls them) send REST quote requests with no client-side budget. Kite and Dhan publish per-second
quote limits; a burst of reconnects across feeds can exceed them. A 429 now surfaces as
`MdError::RateLimited { retry_after }` (gap 0016), but nothing waits on `Retry-After` or throttles
ahead of the limit.

## Why

The `tantra-exec` token bucket cannot be reused directly: `tantra-market` and `tantra-exec` are
both L2, and a lateral edge breaks the tier DAG. The limiter belongs in `tantra-market-core`
(or a shared port in `tantra-core` if both repos need the same contract).

## How to close it

1. Add a small async token bucket (or a `QuoteRateLimiter` port) in `tantra-market-core` with
   per-broker default rates, injected into `KiteFeed` / `DhanFeed`.
2. On `MdError::RateLimited { retry_after: Some(d) }` in the gap-fill hook, wait `d` once and retry.
3. Tests with paused tokio time: burst of N snapshots is spread to the configured rate; 429 with
   `Retry-After` retries once.

## Related

- Root gap 0011 (closed); `tantra-exec` gap 0010 (exec-side rate limiter design).
