//! Exact-`Decimal` Indian statutory fee schedule behind the L0 `FeeSchedulePort`.
//!
//! This is the single implementation L1/L3/L5 consume (tantra-market gap 0017 /
//! plan 0007 Phase A); the f64 `CostModel` in this module tree is legacy.

use rust_decimal::Decimal;
use tantra_core::{
    Currency, Exchange, FeeBreakdown, FeeEstimateRequest, FeeProduct, FeeSchedulePort,
    InstrumentKind, Money, OrderSide, PortError, PortResult,
};

use super::segments::{SegmentProduct, exchange_turnover_charge, round_inr};
use super::statutory::{
    cds_stamp_buy_rate, mcx_ctt_futures_sell_rate, mcx_ctt_options_sell_rate,
    mcx_stamp_futures_buy_rate, mcx_stamp_options_buy_rate, sebi_turnover_fee_rate,
};

/// Commodity classification for MCX contracts (gap 0019).
///
/// Until `tantra_core::FeeEstimateRequest` carries `commodity_class`, callers
/// with contract metadata can invoke [`IndiaFeeSchedule::estimate_order_fees_with_class`];
/// the default [`FeeSchedulePort::estimate_order_fees`] uses [`CommodityClass::NonAgri`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommodityClass {
    /// Notified agricultural commodity derivatives on MCX: exempt from CTT (`0%`),
    /// SEBI turnover fee `₹1/crore` (`1e-7`), and MCX agri futures exchange rate
    /// `0.00175%` (`₹1.75/lakh`, MCX/F&A/631/2024 agri slab).
    Agri,
    /// Non-agricultural commodities (bullion, energy, base metals; conservative default).
    #[default]
    NonAgri,
}

/// Brokerage rule for one product class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrokerageRule {
    /// No brokerage.
    Zero,
    /// Flat amount per executed order (INR).
    Flat {
        /// Amount charged per order.
        amount: Decimal,
    },
    /// Fraction of notional, capped per order (INR).
    PercentCapped {
        /// Fraction of notional (e.g. `0.0003` for 0.03%).
        rate: Decimal,
        /// Maximum charge per order.
        cap: Decimal,
    },
}

impl BrokerageRule {
    /// Brokerage for an order of the given notional, rounded to 2dp.
    /// Zero when `notional <= 0`.
    pub fn charge(&self, notional: Decimal) -> Decimal {
        if notional <= Decimal::ZERO {
            return Decimal::ZERO;
        }
        match *self {
            Self::Zero => Decimal::ZERO,
            Self::Flat { amount } => round_inr(amount),
            Self::PercentCapped { rate, cap } => {
                let pct = notional.checked_mul(rate).unwrap_or(cap);
                round_inr(pct.min(cap))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Product {
    Delivery,
    Intraday,
    /// Futures on the given derivatives venue (NFO, MCX or CDS).
    Futures(Exchange),
    /// Options on the given derivatives venue (NFO, MCX or CDS).
    Options(Exchange),
}

/// Indian (NSE/BSE cash, NFO, MCX, CDS) statutory + brokerage schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndiaFeeSchedule {
    id: String,
    equity_brokerage: BrokerageRule,
    futures_brokerage: BrokerageRule,
    options_brokerage: BrokerageRule,
}

impl IndiaFeeSchedule {
    /// Discount-broker 2026 profile, id `india-discount-2026-04`: equity and
    /// futures 0.03% capped at INR 20, options flat INR 20.
    pub fn discount_broker_2026() -> Self {
        Self::with_brokerage(
            "india-discount-2026-04",
            BrokerageRule::PercentCapped {
                rate: Decimal::new(3, 4),
                cap: Decimal::new(20, 0),
            },
            BrokerageRule::PercentCapped {
                rate: Decimal::new(3, 4),
                cap: Decimal::new(20, 0),
            },
            BrokerageRule::Flat {
                amount: Decimal::new(20, 0),
            },
        )
    }

    /// Custom brokerage with the same statutory legs.
    pub fn with_brokerage(
        id: impl Into<String>,
        equity: BrokerageRule,
        futures: BrokerageRule,
        options: BrokerageRule,
    ) -> Self {
        Self {
            id: id.into(),
            equity_brokerage: equity,
            futures_brokerage: futures,
            options_brokerage: options,
        }
    }

    /// Estimates statutory and brokerage fees for an order with an explicit [`CommodityClass`].
    ///
    /// On [`Exchange::Mcx`] with [`CommodityClass::Agri`]:
    /// - CTT is `0%` (exempt under Finance Act 2013 Chapter VII for notified agri commodities);
    /// - SEBI turnover fee is `₹1/crore` (`0.00001%`);
    /// - MCX agri futures exchange turnover rate is `0.00175%` (`₹1.75/lakh`, MCX/F&A/631/2024).
    pub fn estimate_order_fees_with_class(
        &self,
        request: &FeeEstimateRequest,
        commodity_class: CommodityClass,
    ) -> PortResult<FeeBreakdown> {
        let product = resolve_product(request)?;
        let zero = FeeBreakdown::zero(Currency::Inr);
        let notional = request
            .price
            .value()
            .checked_mul(request.quantity.value())
            .ok_or_else(|| PortError::CalculationFailed("notional overflow".into()))?;
        if notional <= Decimal::ZERO {
            return Ok(zero);
        }
        let sell = request.side == OrderSide::Sell;
        let is_mcx_agri = commodity_class == CommodityClass::Agri
            && matches!(
                product,
                Product::Futures(Exchange::Mcx) | Product::Options(Exchange::Mcx)
            );

        let rule = match product {
            Product::Delivery | Product::Intraday => &self.equity_brokerage,
            Product::Futures(_) => &self.futures_brokerage,
            Product::Options(_) => &self.options_brokerage,
        };
        let brokerage = rule.charge(notional);

        // STT on NFO/cash, CTT on MCX (0% on agri commodities), nothing on CDS.
        let stt_rate = match (product, sell) {
            (Product::Delivery, _) => Decimal::new(1, 3),
            (Product::Intraday, true) => Decimal::new(25, 5),
            (Product::Futures(Exchange::Mcx) | Product::Options(Exchange::Mcx), _)
                if is_mcx_agri =>
            {
                Decimal::ZERO
            }
            (Product::Futures(Exchange::Mcx), true) => mcx_ctt_futures_sell_rate(),
            (Product::Options(Exchange::Mcx), true) => mcx_ctt_options_sell_rate(),
            (Product::Futures(Exchange::Cds) | Product::Options(Exchange::Cds), _) => Decimal::ZERO,
            (Product::Futures(_), true) => Decimal::new(5, 4),
            (Product::Options(_), true) => Decimal::new(15, 4),
            _ => Decimal::ZERO,
        };
        let stt = pct(notional, stt_rate)?;

        let stamp_rate = match (product, sell) {
            (_, true) => Decimal::ZERO,
            (Product::Delivery, false) => Decimal::new(15, 5),
            (Product::Intraday, false) => Decimal::new(3, 5),
            (Product::Futures(Exchange::Mcx), false) => mcx_stamp_futures_buy_rate(),
            (Product::Options(Exchange::Mcx), false) => mcx_stamp_options_buy_rate(),
            (Product::Futures(Exchange::Cds) | Product::Options(Exchange::Cds), false) => {
                cds_stamp_buy_rate()
            }
            (Product::Futures(_), false) => Decimal::new(2, 5),
            (Product::Options(_), false) => Decimal::new(3, 5),
        };
        let stamp = pct(notional, stamp_rate)?;

        let exchange_charges = match product {
            Product::Futures(Exchange::Mcx) if is_mcx_agri => {
                // MCX/F&A/631/2024 agricultural commodity futures slab: ₹1.75/lakh (0.00175%).
                pct(notional, Decimal::new(175, 7))?
            }
            Product::Futures(venue) => {
                exchange_turnover_charge(venue, SegmentProduct::Futures, notional)
            }
            Product::Options(venue) => {
                exchange_turnover_charge(venue, SegmentProduct::Options, notional)
            }
            Product::Delivery | Product::Intraday => {
                if request.instrument.exchange() == Exchange::Bse {
                    pct(notional, Decimal::new(375, 7))?
                } else {
                    pct(notional, Decimal::new(297, 7))?
                }
            }
        };
        let sebi_rate = if is_mcx_agri {
            // ₹1 per crore for agricultural commodity derivatives.
            Decimal::new(1, 7)
        } else {
            sebi_turnover_fee_rate()
        };
        let sebi = pct(notional, sebi_rate)?;
        let gst = round_inr((brokerage + exchange_charges + sebi) * Decimal::new(18, 2));

        Ok(FeeBreakdown {
            brokerage: Money::inr(brokerage),
            stt: Money::inr(stt),
            exchange_charges: Money::inr(exchange_charges),
            gst: Money::inr(gst),
            stamp_duty: Money::inr(stamp),
            sebi_charges: Money::inr(sebi),
        })
    }
}

impl Default for IndiaFeeSchedule {
    fn default() -> Self {
        Self::discount_broker_2026()
    }
}

fn resolve_product(request: &FeeEstimateRequest) -> PortResult<Product> {
    let exchange = request.instrument.exchange();
    let derivatives_venue = matches!(exchange, Exchange::Nfo | Exchange::Mcx | Exchange::Cds);
    match request.instrument_kind {
        InstrumentKind::Index => Err(PortError::Unsupported("index is not tradable".into())),
        InstrumentKind::Equity => {
            if derivatives_venue {
                return Err(PortError::CalculationFailed(
                    "equity trades on NSE or BSE".into(),
                ));
            }
            match request.product {
                FeeProduct::Delivery => Ok(Product::Delivery),
                FeeProduct::Intraday => Ok(Product::Intraday),
                FeeProduct::Carryforward => Err(PortError::CalculationFailed(
                    "carry-forward product is invalid for cash equity".into(),
                )),
            }
        }
        InstrumentKind::Future | InstrumentKind::Option => {
            if !derivatives_venue {
                return Err(PortError::CalculationFailed(
                    "derivatives trade on NFO, MCX or CDS".into(),
                ));
            }
            if request.instrument_kind == InstrumentKind::Future {
                Ok(Product::Futures(exchange))
            } else {
                Ok(Product::Options(exchange))
            }
        }
    }
}

fn pct(notional: Decimal, rate: Decimal) -> PortResult<Decimal> {
    notional
        .checked_mul(rate)
        .map(round_inr)
        .ok_or_else(|| PortError::CalculationFailed("fee arithmetic overflow".into()))
}

impl FeeSchedulePort for IndiaFeeSchedule {
    fn schedule_id(&self) -> &str {
        &self.id
    }

    fn estimate_order_fees(&self, request: &FeeEstimateRequest) -> PortResult<FeeBreakdown> {
        self.estimate_order_fees_with_class(request, CommodityClass::NonAgri)
    }
}
