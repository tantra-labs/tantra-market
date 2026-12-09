//! Incremental technical indicators for the Tantra platform.
//!
//! Every indicator implements [`Indicator`] and consumes inputs one at a
//! time in exact `Decimal` arithmetic. Nothing buffers the full series; each
//! indicator holds only the state it needs, so it can run over an unbounded
//! live stream.
//!
//! # Example
//!
//! ```
//! use rust_decimal::Decimal;
//! use tantra_market_compute::indicators::{BollingerBands, Indicator, Rsi, Sma};
//!
//! let mut sma = Sma::new(20);
//! let mut rsi = Rsi::new(14);
//! let mut bb  = BollingerBands::new(20, Decimal::TWO);
//!
//! for px in [100, 101, 99, 102, 104] {
//!     let d = Decimal::from(px);
//!     let _ = sma.update(d);
//!     let _ = rsi.update(d);
//!     let _ = bb.update(d);
//! }
//! ```

pub mod accumulation_distribution;
pub mod adr_pct;
pub mod adx;
pub mod alma;
pub mod aroon;
pub mod atr;
pub mod awesome_oscillator;
pub mod bollinger;
pub mod bollinger_derived;
pub mod breadth;
pub mod cci;
pub mod chaikin_money_flow;
pub mod chaikin_volatility;
pub mod chande_kroll_stop;
pub mod chandelier;
pub mod choppiness_index;
pub mod cmo;
pub mod connors_rsi;
pub mod coppock_curve;
pub mod correlation;
pub mod cpr;
pub mod dema;
pub mod donchian;
pub mod elder_ray;
pub mod elephant_zones;
pub mod ema;
pub mod fibonacci_retracement;
pub mod fisher_transform;
pub mod force_index;
pub mod futures_cycle;
pub mod gamma_profile;
pub mod historical_volatility;
pub mod hull_ma;
pub mod hurst_exponent;
pub mod ichimoku;
pub mod indicator;
pub mod kama;
pub mod kdj;
pub mod keltner_channels;
pub mod klinger_oscillator;
pub mod kst;
pub mod linear_regression;
pub mod lsma;
pub mod macd;
pub mod mass_index;
pub mod mcginley_dynamic;
pub mod mfi;
pub mod momentum_ind;
pub mod obv;
pub mod oi_levels;
pub mod order_block;
pub mod parabolic_sar;
pub mod pivot_points;
pub mod price_volume_trend;
pub mod relative_vigor_index;
pub mod render;
pub mod rma;
pub mod roc;
pub mod rsi;
pub mod screener;
pub mod signals;
pub mod sma;
pub mod smart_oi;
pub mod statistics;
pub mod stoch_rsi;
pub mod stochastic;
pub mod supertrend;
pub mod tema;
pub mod trix;
pub mod tsi;
pub mod ultimate_oscillator;
pub mod volatility_stop;
pub mod volume_ind;
pub mod vortex;
pub mod vwap;
pub mod vwma;
pub mod williams_fractals;
pub mod williams_r;
pub mod wma;

pub use accumulation_distribution::AccumulationDistribution;
pub use adr_pct::AdrPct;
pub use adx::Adx;
pub use alma::Alma;
pub use aroon::{Aroon, AroonValue};
pub use atr::Atr;
pub use awesome_oscillator::AwesomeOscillator;
pub use bollinger::{BollingerBands, BollingerValue};
pub use bollinger_derived::{BollingerBandwidth, BollingerPercentB, Envelope, EnvelopeValue};
pub use breadth::{AdvanceDeclineLine, McClellanOscillator, PutCallRatio, Trin, UpDownVolumeRatio};
pub use cci::Cci;
pub use chaikin_money_flow::ChaikinMoneyFlow;
pub use chaikin_volatility::ChaikinVolatility;
pub use chande_kroll_stop::{ChandeKrollStop, ChandeKrollValue};
pub use chandelier::{ChandelierExit, ChandelierExitValue};
pub use choppiness_index::ChoppinessIndex;
pub use cmo::Cmo;
pub use connors_rsi::ConnorsRsi;
pub use coppock_curve::CoppockCurve;
pub use correlation::Correlation;
pub use cpr::{Cpr, CprValue};
pub use dema::Dema;
pub use donchian::{Donchian, DonchianValue};
pub use elder_ray::{ElderRay, ElderRayValue};
pub use elephant_zones::{ElephantMode, ElephantZones, ElephantZonesValue};
pub use ema::{Ema, EmaSeed};
pub use fibonacci_retracement::{FIBONACCI_RATIOS, FibonacciRetracement, FibonacciValue};
pub use fisher_transform::{FisherTransform, FisherValue};
pub use force_index::ForceIndex;
pub use futures_cycle::{
    BuildupQuadrant, FuturesCycleRegime, FuturesCycleReport, FuturesCycleScanner,
    FuturesSessionInput,
};
pub use gamma_profile::{GammaInput, GammaProfile, GammaProfileValue, StrikeGammaInput};
pub use historical_volatility::HistoricalVolatility;
pub use hull_ma::HullMa;
pub use hurst_exponent::HurstExponent;
pub use ichimoku::{Ichimoku, IchimokuCloud, IchimokuValue};
pub use indicator::{
    DynIndicator, Indicator, IndicatorInput, IndicatorOutput, IndicatorSpec, ParamError,
    build_indicator,
};
pub use kama::Kama;
pub use kdj::{Kdj, KdjMa, KdjValue};
pub use keltner_channels::{KeltnerChannels, KeltnerValue};
pub use klinger_oscillator::{KlingerOscillator, KlingerValue};
pub use kst::{Kst, KstValue};
pub use linear_regression::{LinearRegression, LinearRegressionValue};
pub use lsma::Lsma;
pub use macd::{Macd, MacdValue};
pub use mass_index::MassIndex;
pub use mcginley_dynamic::McGinleyDynamic;
pub use mfi::Mfi;
pub use momentum_ind::Momentum;
pub use obv::Obv;
pub use oi_levels::{OiLevels, OiLevelsInput, OiLevelsValue, OiWall, StrikeOi};
pub use order_block::{OrderBlock, OrderBlockValue};
pub use parabolic_sar::ParabolicSar;
pub use pivot_points::{PivotPoints, PivotStyle, PivotValue};
pub use price_volume_trend::PriceVolumeTrend;
pub use relative_vigor_index::{RelativeVigorIndex, RvgiValue};
pub use rma::Rma;
pub use roc::Roc;
pub use rsi::Rsi;
pub use sma::Sma;
pub use smart_oi::{
    SmartOiBreakout, SmartOiConfig, SmartOiReport, SmartOiSide, SmartOiZone, SmartOiZoneDetector,
    UnwindBreakoutDirection,
};
pub use statistics::{Beta, Covariance, StandardDeviation, ZScore};
pub use stoch_rsi::{StochRsi, StochRsiValue};
pub use stochastic::{Stochastic, StochasticValue};
pub use supertrend::Supertrend;
pub use tema::Tema;
pub use trix::Trix;
pub use tsi::{Tsi, TsiValue};
pub use ultimate_oscillator::UltimateOscillator;
pub use volatility_stop::{VolatilityStop, VolatilityStopValue};
pub use volume_ind::{ChaikinOscillator, EaseOfMovement, VolumeOscillator};
pub use vortex::{Vortex, VortexValue};
pub use vwap::{Vwap, VwapValue};
pub use vwma::Vwma;
pub use williams_fractals::{WilliamsFractals, WilliamsFractalsValue};
pub use williams_r::WilliamsR;
pub use wma::Wma;
