# 0011 — Dhan/Kite decode prices via `from_f64_retain`; snapshots forge `exchange_ts = now`

**Status**: open
**Filed**: 2026-11-23 — workspace design review (root plan 0021) · **Kind**: design-flaw · **Severity**: high
**Plan**: [0006](../plans/0006-design-review-2026-11.md)

## What's stubbed or hardcoded

Line numbers refreshed 2026-12-03 (after the gap 0016 snapshot-client refactor, `a35f767`).

- **Dhan WS binary feed**: `crates/tantra-market-dhan/src/lib.rs:633-640` `to_price(value: f64)` uses `Decimal::from_f64_retain(value).unwrap_or(Decimal::ZERO)` on an f64 that is a widened f32 (`crates/tantra-market-dhan/src/protocol.rs:20-22`, decoders at `protocol.rs:346,349,391`; `TickerData`/`QuoteData::last_price: f64` at `protocol.rs:191,209`). `f32 2450.1` becomes `2450.100097656...`: the exact binary expansion is kept and never rounded to the instrument tick (0.05 / 0.01). The f32 is the broker's wire format, so this needs tick rounding (step 1 below).
- **REST LTP snapshots read JSON `last_price` as `f64`**: Kite `crates/tantra-market-zerodha/src/lib.rs:512` (`as_f64()` then `from_f64_retain` at `:518`) and Dhan `crates/tantra-market-dhan/src/lib.rs:546` (`as_f64()` then `to_price`). These are JSON *text*, so no float is needed at all: parse the number token exactly (step 2 below). The Kite WS binary path is already exact (integer paise, `zerodha/src/lib.rs:608` `to_price(paise: i32, ..)`).
- `unwrap_or(Decimal::ZERO)` (Dhan `to_price`) turns NaN/inf into a price of 0 instead of an error; the Kite snapshot silently drops the quote instead.
- Ticks stamp `exchange_ts: now`: snapshots at `crates/tantra-market-dhan/src/lib.rs:557` and `crates/tantra-market-zerodha/src/lib.rs:526`, with `Utc::now()` at `crates/tantra-market-dhan/src/lib.rs:528` and `crates/tantra-market-zerodha/src/lib.rs:500`. Kite WS LTP ticks also use `received_at` as `exchange_ts` (`zerodha/src/lib.rs:549-555`). Snapshot ticks therefore pass the `CoalescingTickBuffer` monotonicity guard, and the recorder partitions them (it keys on `exchange_ts`, `crates/tantra-market-store/src/lakehouse.rs`) under the wrong IST date/time.

## Why

Non-tick-aligned prices flow into risk price bands/collars and recorded history: `2450.100097656` vs `2450.10` breaks equality, joins and golden vectors against the Python lakehouse. A zero price from NaN can pass a band check as a "reduce". Violates the exact-decimal intent of `.agents/rules/interface-first-and-modularity.md` §2.3 and the zero-clock rule for domain timestamps.

## How to close it

1. Add `round_to_tick(Decimal, tick_size)` (or `Decimal::from_f32_retain` then `round_dp(2/4)` per segment, currency 4 dp) in a shared `tantra-market-core` `wire` helper used by both brokers.
2. REST snapshots: decode `last_price` into `Decimal` directly from the JSON number text (`serde_json` `arbitrary_precision` + `rust_decimal` `serde-with-arbitrary-precision`, or a typed response struct with `#[serde(with = "rust_decimal::serde::arbitrary_precision")]`) so no `f64` touches the price; drop `as_f64()` / `from_f64_retain` from both snapshot paths.
3. Return `MdError::Decode` on non-finite input; remove `unwrap_or(Decimal::ZERO)`.
4. Use the broker `last_trade_time` / response timestamp for snapshot `exchange_ts` (or make it `Option`).
5. Inject the clock (`Arc<dyn Clock>`) instead of calling `Utc::now()`.

**Verification**: golden-vector tests in the dhan and zerodha crates' `tests/` with f32 wire bytes; proptest that `round_to_tick` output is a tick multiple; REST snapshot golden JSON with a non-binary-exact price (e.g. `2450.10`) decoding to the exact `Decimal`; NaN/inf negative tests. Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `make check`, targeted `cargo test -p tantra-market-dhan --profile prod`, `make prod`.

## Related

- Gap 0009 (closed 2026-11-24; see [`README.md`](README.md#closed-gaps)) covered indicators, not feed decode.
- [0012](0012-coalescer-tick-loss.md) (monotonicity guard keyed on receive time).
- Lakehouse partition date depends on a correct `exchange_ts`; see [0014](0014-lakehouse-writer-ref-cas.md).
