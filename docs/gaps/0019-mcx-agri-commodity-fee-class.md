# 0019 — MCX agricultural commodities priced at non-agri statutory rates

**Status**: open
**Area**: `crates/tantra-market-finance` (`india::costs::fee_schedule`); request shape in `tantra-core` (`FeeEstimateRequest`)
**Follows**: gap `0018` (MCX/CDS statutory fee schedule)

## What's hardcoded

`IndiaFeeSchedule` prices every MCX future and option at the **non-agricultural** statutory rates:

- CTT 0.01% on the sell side of a future (agricultural futures are exempt from CTT);
- SEBI turnover fee ₹10/crore (agricultural commodity derivatives pay ₹1/crore);
- the non-agri MCX transaction charge (`segments::mcx_futures_rate` / `mcx_options_rate`).

## Why

`tantra_core::FeeEstimateRequest` carries `instrument`, `instrument_kind`, `side`, `price`, `quantity`
and `product`. Nothing in it says whether an MCX contract's underlying is a notified agricultural
commodity, so the schedule cannot pick the agri rates. Non-agri is the conservative default: it
can only overstate fees on agri contracts (cotton, mentha oil, cardamom, …), never understate them.
The volume on MCX is overwhelmingly non-agri (bullion, energy, base metals).

## How to close it

1. Add a commodity class to the fee request in `tantra-core`, for example
   `FeeEstimateRequest::commodity_class: Option<CommodityClass { Agri, NonAgri }>`, defaulting to
   `None`. `None` keeps today's non-agri pricing.
2. Source the MCX agri transaction charge from the current MCX circular, and branch CTT, the SEBI
   fee and the exchange charge on the class.
3. Populate the class from the instrument master (`tantra-data` MCX contract metadata).
4. Add a golden contract-note test for one agri future (no CTT, ₹1/crore SEBI fee).
