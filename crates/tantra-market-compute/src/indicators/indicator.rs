//! The `Indicator` trait shared by every technical indicator, plus object-safe
//! dynamic dispatch ([`DynIndicator`]) and declarative specifications
//! ([`IndicatorSpec`]) for runtime/WASM indicator pipelines (Plan 0006 R3).

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::adx::Adx;
use crate::indicators::atr::Atr;
use crate::indicators::bollinger::{BollingerBands, BollingerValue};
use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::macd::{Macd, MacdValue};
use crate::indicators::rma::Rma;
use crate::indicators::rsi::Rsi;
use crate::indicators::sma::Sma;
use crate::indicators::stochastic::{Stochastic, StochasticValue};
use crate::indicators::supertrend::Supertrend;
use crate::indicators::wma::Wma;

/// An incremental, single-pass indicator.
///
/// Implementors consume a stream of inputs and produce an output once enough
/// history has accumulated. Before that point, [`Indicator::update`] returns
/// `None`.
///
/// `Input` is a generic associated type so implementations can borrow from
/// the caller — e.g. ATR reads `&Bar` without cloning.
pub trait Indicator {
    /// The type fed to [`Indicator::update`]. May borrow from the caller.
    type Input<'a>;

    /// The type produced once the indicator is primed.
    ///
    /// Must be `Copy` so `update` can return it by value without allocation.
    type Output: Copy;

    /// Feeds one input and returns the indicator's value, if defined.
    fn update(&mut self, input: Self::Input<'_>) -> Option<Self::Output>;

    /// Returns the most recent output without consuming new input.
    ///
    /// Returns `None` before the indicator has produced its first value.
    fn value(&self) -> Option<Self::Output>;

    /// Clears all internal state.
    fn reset(&mut self);

    /// Returns `true` if [`Indicator::value`] would return `Some`.
    fn is_ready(&self) -> bool {
        self.value().is_some()
    }
}

/// A constructor argument or dynamic input was outside the indicator's valid domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamError(pub &'static str);

impl std::fmt::Display for ParamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid indicator parameter: {}", self.0)
    }
}

impl std::error::Error for ParamError {}

/// Unified dynamic input accepted by [`DynIndicator`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IndicatorInput<'a> {
    /// Scalar price / series value.
    Scalar(Decimal),
    /// Full OHLCV bar.
    Bar(&'a Bar),
}

impl IndicatorInput<'_> {
    fn scalar_or_close(self) -> Decimal {
        match self {
            Self::Scalar(v) => v,
            Self::Bar(b) => b.close.value(),
        }
    }
}

/// Unified exact-`Decimal` output produced by [`DynIndicator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndicatorOutput {
    /// Single `Decimal` output (SMA, EMA, RMA, WMA, RSI, ATR, ADX, Supertrend).
    Scalar(Decimal),
    /// Upper / middle / lower bands.
    Bollinger(BollingerValue),
    /// MACD line, signal line, histogram.
    Macd(MacdValue),
    /// Stochastic %K and optional %D.
    Stochastic(StochasticValue),
}

impl IndicatorOutput {
    /// Returns the primary `Decimal` scalar if this output is a scalar or middle/main line.
    #[must_use]
    pub const fn as_scalar(self) -> Option<Decimal> {
        match self {
            Self::Scalar(v) => Some(v),
            Self::Bollinger(b) => Some(b.middle),
            Self::Macd(m) => Some(m.macd),
            Self::Stochastic(s) => Some(s.k),
        }
    }
}

/// Declarative indicator specification built via [`build_indicator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndicatorSpec {
    /// Simple moving average.
    Sma { period: usize },
    /// Exponential moving average.
    Ema { period: usize, seed: EmaSeed },
    /// Wilder's running moving average.
    Rma { period: usize },
    /// Linearly weighted moving average.
    Wma { period: usize },
    /// Wilder's Relative Strength Index.
    Rsi { period: usize },
    /// Average True Range.
    Atr { period: usize },
    /// Average Directional Index.
    Adx { period: usize },
    /// Bollinger Bands (`period`, `k` stddev multiplier).
    Bollinger { period: usize, k: Decimal },
    /// MACD (`fast`, `slow`, `signal`, `seed`).
    Macd {
        fast: usize,
        slow: usize,
        signal: usize,
        seed: EmaSeed,
    },
    /// Stochastic oscillator (`period`, `d_period`).
    Stochastic { period: usize, d_period: usize },
    /// Supertrend (`period`, `multiplier`).
    Supertrend { period: usize, multiplier: Decimal },
}

/// Object-safe dynamic indicator trait usable via `Box<dyn DynIndicator>`.
pub trait DynIndicator: Send {
    /// Short indicator identifier (e.g. `"sma"`, `"rsi"`, `"bollinger"`).
    fn name(&self) -> &'static str;

    /// Feeds one input and returns `Ok(Some(output))` once primed.
    ///
    /// Returns [`Err(ParamError)`] if a bar-only indicator receives a scalar input.
    fn update_dyn(
        &mut self,
        input: IndicatorInput<'_>,
    ) -> Result<Option<IndicatorOutput>, ParamError>;

    /// Returns the latest value without consuming new input.
    fn value_dyn(&self) -> Option<IndicatorOutput>;

    /// Clears internal state.
    fn reset_dyn(&mut self);

    /// Returns `true` if [`DynIndicator::value_dyn`] is `Some`.
    fn is_ready_dyn(&self) -> bool {
        self.value_dyn().is_some()
    }
}

/// Builds a boxed [`DynIndicator`] from an [`IndicatorSpec`], validating parameters.
pub fn build_indicator(spec: &IndicatorSpec) -> Result<Box<dyn DynIndicator>, ParamError> {
    match *spec {
        IndicatorSpec::Sma { period } => Ok(Box::new(Sma::try_new(period)?)),
        IndicatorSpec::Ema { period, seed } => Ok(Box::new(Ema::try_with_seed(period, seed)?)),
        IndicatorSpec::Rma { period } => Ok(Box::new(Rma::try_new(period)?)),
        IndicatorSpec::Wma { period } => Ok(Box::new(Wma::try_new(period)?)),
        IndicatorSpec::Rsi { period } => Ok(Box::new(Rsi::try_new(period)?)),
        IndicatorSpec::Atr { period } => Ok(Box::new(Atr::try_new(period)?)),
        IndicatorSpec::Adx { period } => Ok(Box::new(Adx::try_new(period)?)),
        IndicatorSpec::Bollinger { period, k } => Ok(Box::new(BollingerBands::try_new(period, k)?)),
        IndicatorSpec::Macd {
            fast,
            slow,
            signal,
            seed,
        } => Ok(Box::new(Macd::try_with_seed(fast, slow, signal, seed)?)),
        IndicatorSpec::Stochastic { period, d_period } => {
            Ok(Box::new(Stochastic::try_new(period, d_period)?))
        }
        IndicatorSpec::Supertrend { period, multiplier } => {
            Ok(Box::new(Supertrend::try_new(period, multiplier)?))
        }
    }
}

macro_rules! impl_dyn_scalar {
    ($ty:ty, $name:expr) => {
        impl DynIndicator for $ty {
            fn name(&self) -> &'static str {
                $name
            }

            fn update_dyn(
                &mut self,
                input: IndicatorInput<'_>,
            ) -> Result<Option<IndicatorOutput>, ParamError> {
                Ok(Indicator::update(self, input.scalar_or_close()).map(IndicatorOutput::Scalar))
            }

            fn value_dyn(&self) -> Option<IndicatorOutput> {
                Indicator::value(self).map(IndicatorOutput::Scalar)
            }

            fn reset_dyn(&mut self) {
                Indicator::reset(self);
            }
        }
    };
}

macro_rules! impl_dyn_bar_scalar {
    ($ty:ty, $name:expr) => {
        impl DynIndicator for $ty {
            fn name(&self) -> &'static str {
                $name
            }

            fn update_dyn(
                &mut self,
                input: IndicatorInput<'_>,
            ) -> Result<Option<IndicatorOutput>, ParamError> {
                match input {
                    IndicatorInput::Bar(bar) => {
                        Ok(Indicator::update(self, bar).map(IndicatorOutput::Scalar))
                    }
                    IndicatorInput::Scalar(_) => {
                        Err(ParamError("indicator requires OHLC Bar input"))
                    }
                }
            }

            fn value_dyn(&self) -> Option<IndicatorOutput> {
                Indicator::value(self).map(IndicatorOutput::Scalar)
            }

            fn reset_dyn(&mut self) {
                Indicator::reset(self);
            }
        }
    };
}

impl_dyn_scalar!(Sma, "sma");
impl_dyn_scalar!(Ema, "ema");
impl_dyn_scalar!(Rma, "rma");
impl_dyn_scalar!(Wma, "wma");
impl_dyn_scalar!(Rsi, "rsi");
impl_dyn_bar_scalar!(Atr, "atr");
impl_dyn_bar_scalar!(Adx, "adx");
impl_dyn_bar_scalar!(Supertrend, "supertrend");

impl DynIndicator for BollingerBands {
    fn name(&self) -> &'static str {
        "bollinger"
    }

    fn update_dyn(
        &mut self,
        input: IndicatorInput<'_>,
    ) -> Result<Option<IndicatorOutput>, ParamError> {
        Ok(Indicator::update(self, input.scalar_or_close()).map(IndicatorOutput::Bollinger))
    }

    fn value_dyn(&self) -> Option<IndicatorOutput> {
        Indicator::value(self).map(IndicatorOutput::Bollinger)
    }

    fn reset_dyn(&mut self) {
        Indicator::reset(self);
    }
}

impl DynIndicator for Macd {
    fn name(&self) -> &'static str {
        "macd"
    }

    fn update_dyn(
        &mut self,
        input: IndicatorInput<'_>,
    ) -> Result<Option<IndicatorOutput>, ParamError> {
        Ok(Indicator::update(self, input.scalar_or_close()).map(IndicatorOutput::Macd))
    }

    fn value_dyn(&self) -> Option<IndicatorOutput> {
        Indicator::value(self).map(IndicatorOutput::Macd)
    }

    fn reset_dyn(&mut self) {
        Indicator::reset(self);
    }
}

impl DynIndicator for Stochastic {
    fn name(&self) -> &'static str {
        "stochastic"
    }

    fn update_dyn(
        &mut self,
        input: IndicatorInput<'_>,
    ) -> Result<Option<IndicatorOutput>, ParamError> {
        match input {
            IndicatorInput::Bar(bar) => {
                Ok(Indicator::update(self, bar).map(IndicatorOutput::Stochastic))
            }
            IndicatorInput::Scalar(_) => Err(ParamError("stochastic requires OHLC Bar input")),
        }
    }

    fn value_dyn(&self) -> Option<IndicatorOutput> {
        Indicator::value(self).map(IndicatorOutput::Stochastic)
    }

    fn reset_dyn(&mut self) {
        Indicator::reset(self);
    }
}
