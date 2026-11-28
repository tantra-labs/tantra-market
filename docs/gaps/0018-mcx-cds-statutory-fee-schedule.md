# 0018 — MCX / CDS statutory fee schedule not sourced for `FeeSchedulePort`

**Status**: open
**Area**: `crates/tantra-market-finance` (`india::costs::fee_schedule`)
**Plan**: follow-up to [`0007`](../plans/0007-canonical-fee-margin-and-options-payoff-services.md) (gap [`0017`](0017-single-source-fee-and-options-breakeven-calculator.md))

## What's stubbed

`IndiaFeeSchedule` (the Decimal `FeeSchedulePort` implementation) prices NSE/BSE cash equity
and NFO futures/options. For `Exchange::Mcx` and `Exchange::Cds` it returns
`PortError::Unavailable { capability: "india_fee_schedule_mcx_cds", gap_ref: "tantra-market/docs/gaps/0018" }`.

## Why

Only the exchange turnover rates for MCX/CDS are researched (`india::costs::segments`). The other
legs differ from equity F&O and are unverified: MCX charges Commodity Transaction Tax (CTT: 0.01%
sell on non-agri futures, 0.05% on options premium) instead of STT, CDS has no STT, and stamp duty
and SEBI fee rates differ by segment. Applying the equity-F&O rates would silently misprice fees.

## How to close it

1. Source the current CTT, stamp duty and SEBI fee rates for MCX and CDS (exchange circulars),
   with effective dates, as exact `Decimal` constants next to `segments.rs`.
2. Extend `IndiaFeeSchedule::estimate_order_fees` for both exchanges; book CTT in the `stt` field.
3. Add golden contract-note tests for one MCX futures, one MCX options and one CDS futures fill.
