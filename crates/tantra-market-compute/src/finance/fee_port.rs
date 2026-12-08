//! Generic helpers over the L0 `FeeSchedulePort`: a zero-fee schedule and
//! multi-leg round-trip fee estimation.

use rust_decimal::Decimal;
use tantra_core::options_suitability::fee_drag_bps;
use tantra_core::{
    Currency, FeeBreakdown, FeeEstimateRequest, FeeSchedulePort, Money, PortError, PortResult,
    Price,
};

/// Zero-cost schedule (tests, frictionless research baselines).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZeroFeeSchedule;

impl FeeSchedulePort for ZeroFeeSchedule {
    fn schedule_id(&self) -> &str {
        "zero"
    }

    fn estimate_order_fees(&self, _request: &FeeEstimateRequest) -> PortResult<FeeBreakdown> {
        Ok(FeeBreakdown::zero(Currency::Inr))
    }
}

/// One leg of a multi-leg structure to cost round-trip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundTripLeg {
    /// Entry order.
    pub entry: FeeEstimateRequest,
    /// Exit price; zero means the leg expires worthless (no exit order,
    /// because a zero price gives zero notional and therefore zero fees).
    pub exit_price: Price,
}

/// Round-trip fee estimate across legs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundTripFeeEstimate {
    /// Schedule that produced the estimate.
    pub schedule_id: String,
    /// Summed component breakdown.
    pub breakdown: FeeBreakdown,
    /// Total of all components.
    pub total: Money,
    /// Total as bps of `capital` (`None` when capital not given).
    pub fee_drag_bps_of_capital: Option<Decimal>,
}

/// Sums `port.estimate_round_trip_fees` over every leg.
///
/// Errors: empty legs yield `CalculationFailed("no legs")`; currency mismatch
/// or overflow yields `CalculationFailed`; `capital <= 0` yields
/// `CalculationFailed`; port errors propagate.
pub fn estimate_structure_round_trip(
    port: &dyn FeeSchedulePort,
    legs: &[RoundTripLeg],
    capital: Option<Money>,
) -> PortResult<RoundTripFeeEstimate> {
    if legs.is_empty() {
        return Err(PortError::CalculationFailed("no legs".into()));
    }
    let mut sum = FeeBreakdown::zero(Currency::Inr);
    for leg in legs {
        let fees = port.estimate_round_trip_fees(&leg.entry, leg.exit_price)?;
        sum = sum
            .checked_add(&fees)
            .map_err(|e| PortError::CalculationFailed(e.to_string()))?;
    }
    let total = sum
        .total()
        .map_err(|e| PortError::CalculationFailed(e.to_string()))?;
    let drag = match capital {
        None => None,
        Some(cap) => Some(
            fee_drag_bps(total, cap).map_err(|e| PortError::CalculationFailed(e.to_string()))?,
        ),
    };
    Ok(RoundTripFeeEstimate {
        schedule_id: port.schedule_id().to_string(),
        breakdown: sum,
        total,
        fee_drag_bps_of_capital: drag,
    })
}
