//! Multi-leg option structure evaluator (tantra-market gap 0017 / plan 0007 Phase B): exact-Decimal
//! expiry payoff net of round-trip fees, piecewise-linear break-evens, max profit/loss with
//! unbounded-tail detection, net Greeks, IV 1σ expected move, and a defined-risk capital estimate.
//! All legs are assumed to share one underlying. Money is INR.

use crate::finance::{RoundTripFeeEstimate, RoundTripLeg, estimate_structure_round_trip};
use rust_decimal::{Decimal, MathematicalOps};
use tantra_core::{
    CoreError, FeeEstimateRequest, FeeProduct, FeeSchedulePort, InstrumentId, InstrumentKind,
    Money, OptionType, OrderSide, PortError, Price, Quantity,
};
use tantra_research::{PayoffCurveSpec, PayoffCurveSpecParts, PayoffPoint};

use crate::finance::pricing::{BlackScholesModel, PriceParams, PricingError, PricingModel};

/// Payoff shape of one leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegInstrument {
    /// Call at strike.
    Call {
        /// Strike price.
        strike: Price,
    },
    /// Put at strike.
    Put {
        /// Strike price.
        strike: Price,
    },
    /// Linear future on the underlying.
    Future,
}

/// One leg of a structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructureLeg {
    /// Instrument identifier (used for fee estimation).
    pub instrument: InstrumentId,
    /// Payoff shape.
    pub kind: LegInstrument,
    /// Buy or sell.
    pub side: OrderSide,
    /// Units (lot_size × lots), > 0.
    pub quantity: Quantity,
    /// Entry premium (options) or entry price (future) per unit.
    pub entry_price: Price,
    /// Fee product class.
    pub product: FeeProduct,
}

/// Implied-volatility lookup per strike.
pub trait VolLookup {
    /// Volatility (annualised, decimal fraction) for the strike and option type, if known.
    fn volatility(&self, strike: Price, option_type: OptionType) -> Option<Decimal>;
}

/// Flat volatility for every strike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatVol(pub Decimal);

impl VolLookup for FlatVol {
    fn volatility(&self, _strike: Price, _option_type: OptionType) -> Option<Decimal> {
        Some(self.0)
    }
}

/// Market inputs shared by all legs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructureMarket {
    /// Underlying spot.
    pub spot: Price,
    /// Years to expiry, > 0.
    pub time_to_expiry: Decimal,
    /// Continuously-compounded risk-free rate.
    pub risk_free_rate: Decimal,
    /// Continuous dividend yield.
    pub dividend_yield: Decimal,
}

/// Underlying-price grid for the payoff curve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayoffGrid {
    /// Lowest underlying price.
    pub lower: Price,
    /// Highest underlying price.
    pub upper: Price,
    /// 1..=1000 intervals.
    pub steps: u32,
    /// Optional T+k theoretical curve horizon in calendar days.
    pub horizon_days: Option<u32>,
}

/// Coarse risk classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureRiskProfile {
    /// Only bought options: risk is the premium paid.
    LongPremium,
    /// Bounded loss with covered short options.
    DefinedRisk,
    /// Potentially unbounded or uncovered risk.
    UndefinedRisk,
}

/// Net position Greeks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetGreeks {
    /// Net delta in underlying units.
    pub delta: Decimal,
    /// Net gamma.
    pub gamma: Decimal,
    /// theta / 365 × signed qty, INR per calendar day.
    pub theta_per_day: Money,
    /// vega / 100 × signed qty (per 1 vol point).
    pub vega_per_vol_point: Decimal,
}

/// Evaluation result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionStructureReport {
    /// Expiry P&L net of round-trip fees, on the grid with every strike inserted (strictly ascending).
    pub expiry_payoff: PayoffCurveSpec,
    /// T+horizon theoretical P&L (net of fees) at grid points with price > 0; None when
    /// `horizon_days` is None or horizon >= expiry.
    pub theoretical_payoff: Option<Vec<PayoffPoint>>,
    /// Round-trip fee estimate at entry prices.
    pub fees: RoundTripFeeEstimate,
    /// Signed net premium: + = debit paid, − = credit received (option legs only).
    pub net_premium: Money,
    /// |net_premium|.
    pub premium_notional: Money,
    /// Maximum profit (net of fees); None when unbounded.
    pub max_profit: Option<Money>,
    /// Maximum loss magnitude (net of fees); None when unbounded.
    pub max_loss: Option<Money>,
    /// Break-even underlying prices, ascending.
    pub breakevens: Vec<Price>,
    /// Net Greeks at spot.
    pub net_greeks: NetGreeks,
    /// σ_ATM × √T × 100 (σ looked up at strike = spot, Call).
    pub iv_expected_move_1sigma_pct: Decimal,
    /// 0 when P&L at spot ≥ 0; else min |b − spot| / spot × 100 over breakevens; None when
    /// there are no breakevens.
    pub breakeven_move_pct: Option<Decimal>,
    /// Risk classification.
    pub risk_profile: StructureRiskProfile,
    /// Capital needed: LongPremium → net debit; DefinedRisk → max(gross max loss, net debit);
    /// UndefinedRisk → None (needs broker SPAN).
    // stand-in for tantra-exec/docs/gaps/0013 — basket margin
    pub required_capital_estimate: Option<Money>,
}

/// Structure evaluation errors.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum StructureError {
    /// Input failed validation.
    #[error("invalid structure input: {0}")]
    InvalidInput(String),
    /// Pricing model failure.
    #[error(transparent)]
    Pricing(#[from] PricingError),
    /// Fee estimation failure.
    #[error("fee estimation failed: {0}")]
    Fees(PortError),
    /// Payoff curve construction failure.
    #[error("invalid payoff curve: {0}")]
    Curve(String),
}

fn overflow() -> StructureError {
    StructureError::InvalidInput("overflow".into())
}

fn ck(v: Option<Decimal>) -> Result<Decimal, StructureError> {
    v.ok_or_else(overflow)
}

fn price_of(v: Decimal) -> Result<Price, StructureError> {
    Price::try_new(v).map_err(|e: CoreError| StructureError::InvalidInput(e.to_string()))
}

fn sign(side: OrderSide) -> Decimal {
    match side {
        OrderSide::Buy => Decimal::ONE,
        OrderSide::Sell => -Decimal::ONE,
    }
}

/// Signed quantity (+ buy, − sell).
fn sq(leg: &StructureLeg) -> Result<Decimal, StructureError> {
    ck(sign(leg.side).checked_mul(leg.quantity.value()))
}

fn intrinsic(kind: LegInstrument, s: Decimal) -> Option<Decimal> {
    match kind {
        LegInstrument::Call { strike } => Some((s.checked_sub(strike.value())?).max(Decimal::ZERO)),
        LegInstrument::Put { strike } => Some((strike.value().checked_sub(s)?).max(Decimal::ZERO)),
        LegInstrument::Future => Some(s),
    }
}

fn gross_at(legs: &[StructureLeg], s: Decimal) -> Result<Decimal, StructureError> {
    let mut total = Decimal::ZERO;
    for leg in legs {
        let v = ck(intrinsic(leg.kind, s))?;
        let d = ck(v.checked_sub(leg.entry_price.value()))?;
        let p = ck(sq(leg)?.checked_mul(d))?;
        total = ck(total.checked_add(p))?;
    }
    Ok(total)
}

fn option_parts(kind: LegInstrument) -> Option<(Price, OptionType)> {
    match kind {
        LegInstrument::Call { strike } => Some((strike, OptionType::Call)),
        LegInstrument::Put { strike } => Some((strike, OptionType::Put)),
        LegInstrument::Future => None,
    }
}

fn require_vol(
    vols: &dyn VolLookup,
    strike: Price,
    ot: OptionType,
) -> Result<Decimal, StructureError> {
    vols.volatility(strike, ot).ok_or_else(|| {
        StructureError::InvalidInput(format!("missing volatility for strike {}", strike.value()))
    })
}

fn max_min(values: &[Decimal]) -> (Decimal, Decimal) {
    let mut hi = values.first().copied().unwrap_or(Decimal::ZERO);
    let mut lo = hi;
    for v in values {
        hi = hi.max(*v);
        lo = lo.min(*v);
    }
    (hi, lo)
}

fn bounds(values: &[Decimal], s_tail: Decimal) -> (Option<Decimal>, Option<Decimal>) {
    let (hi, lo) = max_min(values);
    let profit = if s_tail > Decimal::ZERO {
        None
    } else {
        Some(hi.max(Decimal::ZERO))
    };
    let loss = if s_tail < Decimal::ZERO {
        None
    } else {
        Some((-lo).max(Decimal::ZERO))
    };
    (profit, loss)
}

/// Evaluates a multi-leg option structure. Fees are estimated as a conservative round trip
/// at entry prices (exit price = entry price).
pub fn evaluate_option_structure(
    legs: &[StructureLeg],
    market: &StructureMarket,
    vols: &dyn VolLookup,
    fee_port: &dyn FeeSchedulePort,
    grid: &PayoffGrid,
) -> Result<OptionStructureReport, StructureError> {
    let bad = |m: &str| Err(StructureError::InvalidInput(m.into()));
    if legs.is_empty() {
        return bad("legs must be non-empty");
    }
    if legs.iter().any(|l| l.quantity.value() <= Decimal::ZERO) {
        return bad("leg quantity must be > 0");
    }
    if market.spot.value() <= Decimal::ZERO {
        return bad("spot must be > 0");
    }
    if market.time_to_expiry <= Decimal::ZERO {
        return bad("time_to_expiry must be > 0");
    }
    if grid.lower.value() >= grid.upper.value() {
        return bad("grid lower must be < upper");
    }
    if grid.steps == 0 || grid.steps > 1000 {
        return bad("grid steps must be in 1..=1000");
    }

    // Fees.
    let rt_legs: Vec<RoundTripLeg> = legs
        .iter()
        .map(|l| RoundTripLeg {
            entry: FeeEstimateRequest {
                instrument: l.instrument.clone(),
                instrument_kind: match l.kind {
                    LegInstrument::Future => InstrumentKind::Future,
                    _ => InstrumentKind::Option,
                },
                side: l.side,
                price: l.entry_price,
                quantity: l.quantity,
                product: l.product,
            },
            exit_price: l.entry_price,
        })
        .collect();
    let fees =
        estimate_structure_round_trip(fee_port, &rt_legs, None).map_err(StructureError::Fees)?;
    let fee_total = fees.total.amount();
    let net_at = |s: Decimal| -> Result<Decimal, StructureError> {
        ck(gross_at(legs, s)?.checked_sub(fee_total))
    };

    // Breakpoints and tail slope.
    let mut bps = vec![Decimal::ZERO];
    for l in legs {
        if let Some((k, _)) = option_parts(l.kind) {
            bps.push(k.value());
        }
    }
    bps.sort();
    bps.dedup();
    let mut s_tail = Decimal::ZERO;
    for l in legs {
        if !matches!(l.kind, LegInstrument::Put { .. }) {
            s_tail = ck(s_tail.checked_add(sq(l)?))?;
        }
    }
    let net_bp: Vec<Decimal> = bps.iter().map(|b| net_at(*b)).collect::<Result<_, _>>()?;
    let gross_bp: Vec<Decimal> = bps
        .iter()
        .map(|b| gross_at(legs, *b))
        .collect::<Result<_, _>>()?;

    // Breakevens.
    let mut raw: Vec<Decimal> = Vec::new();
    for i in 0..bps.len() {
        let (b, n) = (bps[i], net_bp[i]);
        if n.is_zero() {
            raw.push(b);
        } else if let (Some(&b2), Some(&n2)) = (bps.get(i + 1), net_bp.get(i + 1)) {
            if n.is_sign_negative() != n2.is_sign_negative() && !n2.is_zero() {
                let width = ck(b2.checked_sub(b))?;
                let frac = ck((-n).checked_div(ck(n2.checked_sub(n))?))?;
                raw.push(ck(b.checked_add(ck(width.checked_mul(frac))?))?);
            }
        } else if !s_tail.is_zero() && n.is_sign_negative() != s_tail.is_sign_negative() {
            raw.push(ck(b.checked_sub(ck(n.checked_div(s_tail))?))?);
        }
    }
    let mut be_vals: Vec<Decimal> = raw.iter().map(|v| v.round_dp(4)).collect();
    be_vals.sort();
    be_vals.dedup();
    let breakevens: Vec<Price> = be_vals
        .iter()
        .map(|v| price_of(*v))
        .collect::<Result<_, _>>()?;

    // Max profit / loss.
    let (mp, ml) = bounds(&net_bp, s_tail);
    let (_, gross_ml) = bounds(&gross_bp, s_tail);
    let max_profit = mp.map(|v| Money::inr(v.round_dp(2)));
    let max_loss = ml.map(|v| Money::inr(v.round_dp(2)));

    // Grid.
    let span = ck(grid.upper.value().checked_sub(grid.lower.value()))?;
    let step = ck(span.checked_div(Decimal::from(grid.steps)))?;
    let mut xs: Vec<Decimal> = Vec::new();
    for i in 0..=grid.steps {
        let off = ck(step.checked_mul(Decimal::from(i)))?;
        xs.push(ck(grid.lower.value().checked_add(off))?.round_dp(2));
    }
    for k in &bps {
        if *k >= grid.lower.value() && *k <= grid.upper.value() {
            xs.push(k.round_dp(2));
        }
    }
    xs.sort();
    xs.dedup();
    let mut points = Vec::with_capacity(xs.len());
    for x in &xs {
        points.push(PayoffPoint {
            underlying_price: price_of(*x)?,
            pnl: Money::inr(net_at(*x)?.round_dp(2)),
        });
    }
    let expiry_payoff = PayoffCurveSpec::try_new(PayoffCurveSpecParts {
        points,
        breakevens: breakevens.clone(),
        max_profit,
        max_loss,
    })
    .map_err(|e| StructureError::Curve(e.to_string()))?;

    // Greeks.
    let model = BlackScholesModel;
    let mut delta = Decimal::ZERO;
    let mut gamma = Decimal::ZERO;
    let mut theta = Decimal::ZERO;
    let mut vega = Decimal::ZERO;
    let mut opt_params: Vec<(PriceParams, &StructureLeg)> = Vec::new();
    for l in legs {
        let q = sq(l)?;
        match option_parts(l.kind) {
            None => delta = ck(delta.checked_add(q))?,
            Some((strike, ot)) => {
                let sigma = require_vol(vols, strike, ot)?;
                let p = PriceParams {
                    spot: market.spot,
                    strike,
                    time_to_expiry: market.time_to_expiry,
                    risk_free_rate: market.risk_free_rate,
                    dividend_yield: market.dividend_yield,
                    volatility: sigma,
                    option_type: ot,
                };
                let g = model.greeks(&p)?;
                delta = ck(delta.checked_add(ck(q.checked_mul(g.delta))?))?;
                gamma = ck(gamma.checked_add(ck(q.checked_mul(g.gamma))?))?;
                theta = ck(theta.checked_add(ck(q.checked_mul(g.theta))?))?;
                vega = ck(vega.checked_add(ck(q.checked_mul(g.vega))?))?;
                opt_params.push((p, l));
            }
        }
    }
    let net_greeks = NetGreeks {
        delta: delta.round_dp(6),
        gamma: gamma.round_dp(6),
        theta_per_day: Money::inr((theta / Decimal::from(365)).round_dp(2)),
        vega_per_vol_point: (vega / Decimal::from(100)).round_dp(4),
    };

    // Theoretical curve.
    let mut theoretical_payoff = None;
    if let Some(k) = grid.horizon_days {
        let t2 = ck(market
            .time_to_expiry
            .checked_sub(Decimal::from(k) / Decimal::from(365)))?;
        if t2 > Decimal::ZERO {
            let mut out = Vec::new();
            for x in xs.iter().filter(|x| **x > Decimal::ZERO) {
                let mut total = ck(Decimal::ZERO.checked_sub(fee_total))?;
                for l in legs {
                    let q = sq(l)?;
                    let v = match option_parts(l.kind) {
                        None => *x,
                        Some(_) => {
                            let Some((p, _)) =
                                opt_params.iter().find(|(_, ol)| std::ptr::eq(*ol, l))
                            else {
                                return Err(overflow());
                            };
                            let mut p2 = p.clone();
                            p2.spot = price_of(*x)?;
                            p2.time_to_expiry = t2;
                            model.price(&p2)?
                        }
                    };
                    let d = ck(v.checked_sub(l.entry_price.value()))?;
                    total = ck(total.checked_add(ck(q.checked_mul(d))?))?;
                }
                out.push(PayoffPoint {
                    underlying_price: price_of(*x)?,
                    pnl: Money::inr(total.round_dp(2)),
                });
            }
            theoretical_payoff = Some(out);
        }
    }

    // Expected move.
    let sigma_atm = require_vol(vols, market.spot, OptionType::Call)?;
    let sqrt_t = market
        .time_to_expiry
        .sqrt()
        .ok_or_else(|| StructureError::InvalidInput("sqrt of time_to_expiry failed".into()))?;
    let iv_expected_move_1sigma_pct =
        ck(ck(sigma_atm.checked_mul(sqrt_t))?.checked_mul(Decimal::ONE_HUNDRED))?.round_dp(4);

    // Break-even move.
    let spot = market.spot.value();
    let breakeven_move_pct = if be_vals.is_empty() {
        None
    } else if net_at(spot)? >= Decimal::ZERO {
        Some(Decimal::ZERO)
    } else {
        let mut best: Option<Decimal> = None;
        for b in &be_vals {
            let d = (*b - spot).abs();
            best = Some(best.map_or(d, |c| c.min(d)));
        }
        let d = best.unwrap_or(Decimal::ZERO);
        Some(ck(ck(d.checked_div(spot))?.checked_mul(Decimal::ONE_HUNDRED))?.round_dp(4))
    };

    // Premium and risk.
    let mut net_premium = Decimal::ZERO;
    let (mut bought_c, mut sold_c, mut bought_p, mut sold_p) =
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    let mut has_sell = false;
    let mut has_future = false;
    for l in legs {
        let sell = l.side == OrderSide::Sell;
        has_sell |= sell;
        match l.kind {
            LegInstrument::Future => has_future = true,
            LegInstrument::Call { .. } => {
                let q = l.quantity.value();
                if sell { sold_c += q } else { bought_c += q }
            }
            LegInstrument::Put { .. } => {
                let q = l.quantity.value();
                if sell { sold_p += q } else { bought_p += q }
            }
        }
        if option_parts(l.kind).is_some() {
            net_premium =
                ck(net_premium.checked_add(ck(sq(l)?.checked_mul(l.entry_price.value()))?))?;
        }
    }
    let risk_profile = if !has_sell && !has_future {
        StructureRiskProfile::LongPremium
    } else if gross_ml.is_some() && !has_future && bought_c >= sold_c && bought_p >= sold_p {
        StructureRiskProfile::DefinedRisk
    } else {
        StructureRiskProfile::UndefinedRisk
    };
    let debit = net_premium.max(Decimal::ZERO);
    let required_capital_estimate = match risk_profile {
        StructureRiskProfile::LongPremium => Some(Money::inr(debit)),
        StructureRiskProfile::DefinedRisk => {
            Some(Money::inr(gross_ml.unwrap_or(Decimal::ZERO).max(debit)))
        }
        StructureRiskProfile::UndefinedRisk => None,
    };

    Ok(OptionStructureReport {
        expiry_payoff,
        theoretical_payoff,
        fees,
        net_premium: Money::inr(net_premium),
        premium_notional: Money::inr(net_premium.abs()),
        max_profit,
        max_loss,
        breakevens,
        net_greeks,
        iv_expected_move_1sigma_pct,
        breakeven_move_pct,
        risk_profile,
        required_capital_estimate,
    })
}
