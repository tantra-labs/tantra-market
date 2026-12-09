# 0019 — Wire MCX agricultural commodity class into `tantra_core::FeeEstimateRequest`

**Status**: open (**partially implemented 2026-12-09**, `62519a5`)
**Area**: `tantra-core` (`FeeEstimateRequest`), `tantra-market-compute` (`india::costs::fee_schedule`), `tantra-data` metadata
**Follows**: gap `0018` (closed `b582ae5`)

## Implemented (`62519a5`)

- Added `CommodityClass::{Agri, NonAgri}` and `IndiaFeeSchedule::estimate_order_fees_with_class` (`crates/tantra-market-compute/src/finance/india/costs/fee_schedule.rs`):
  - MCX `Agri` applies 0% CTT, `₹1/crore` (`1e-7`) SEBI turnover fee, and MCX/F&A/631/2024 agri futures rate (`0.00175%` / `₹1.75/lakh`), verified by golden tests in `tests/fee_schedule_tests.rs`.
  - `FeeSchedulePort::estimate_order_fees` defaults conservatively to `CommodityClass::NonAgri` while `FeeEstimateRequest` lacks the field.

## What remains (upstream `tantra-core` + `tantra-data`)

1. Add `commodity_class: Option<CommodityClass>` (defaulting to `None` -> `NonAgri`) to `tantra_core::FeeEstimateRequest` so callers through `FeeSchedulePort::estimate_order_fees` automatically pick agri rates.
2. Populate the class from `tantra-data` MCX contract metadata.
