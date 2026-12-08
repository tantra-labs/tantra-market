//! Ichimoku Cloud.

use std::collections::VecDeque;

use rust_decimal::Decimal;

use crate::indicators::indicator::{Indicator, ParamError};

/// The five Ichimoku lines as of the latest bar, computed in `Decimal`.
///
/// The 26-period *displacement* of the Senkou/Chikou spans is a charting
/// concern; a streaming indicator reports the current values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IchimokuValue {
    /// Tenkan-sen: midpoint of the 9-bar high/low range.
    pub tenkan: Decimal,
    /// Kijun-sen: midpoint of the 26-bar high/low range.
    pub kijun: Decimal,
    /// Senkou Span A: `(tenkan + kijun) / 2`.
    pub senkou_a: Decimal,
    /// Senkou Span B: midpoint of the 52-bar high/low range.
    pub senkou_b: Decimal,
    /// Chikou Span: the latest close (the 26-bar back-shift is charting).
    pub chikou: Decimal,
}

/// The displaced Ichimoku cloud as plotted on the current bar (wheel semantics).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct IchimokuCloud {
    /// Senkou Span A computed `displacement - 1` bars earlier.
    pub span_a: Decimal,
    /// Senkou Span B computed `displacement - 1` bars earlier.
    pub span_b: Decimal,
}

/// Ichimoku Cloud (default 9/26/52 periods), computed in `Decimal`.
///
/// The first value of the [`Indicator`] path appears after 52 bars (the Senkou B window).
/// The separate displaced-cloud path ([`Ichimoku::update_hl`]) keeps its own state and
/// matches the wheel/TradingView-Jesse semantics.
#[derive(Clone, Debug)]
pub struct Ichimoku {
    tenkan_period: usize,
    kijun_period: usize,
    senkou_b_period: usize,
    highs: VecDeque<Decimal>,
    lows: VecDeque<Decimal>,
    last: Option<IchimokuValue>,
    displacement: usize,
    cloud_highs: VecDeque<Decimal>,
    cloud_lows: VecDeque<Decimal>,
    spans: VecDeque<(Decimal, Decimal)>,
}

impl Ichimoku {
    /// Creates an Ichimoku for the displaced-cloud path ([`Ichimoku::update_hl`]); periods
    /// need no ordering, only `>= 1`, and `displacement >= 1`.
    ///
    /// # Errors
    ///
    /// Returns [`ParamError`] if any period or the displacement is zero.
    pub fn with_displacement(
        tenkan_period: usize,
        kijun_period: usize,
        senkou_b_period: usize,
        displacement: usize,
    ) -> Result<Self, ParamError> {
        if tenkan_period == 0 || kijun_period == 0 || senkou_b_period == 0 {
            return Err(ParamError("Ichimoku periods must be >= 1"));
        }
        if displacement == 0 {
            return Err(ParamError("Ichimoku displacement must be >= 1"));
        }
        Ok(Self {
            tenkan_period,
            kijun_period,
            senkou_b_period,
            highs: VecDeque::new(),
            lows: VecDeque::new(),
            last: None,
            displacement,
            cloud_highs: VecDeque::new(),
            cloud_lows: VecDeque::new(),
            spans: VecDeque::new(),
        })
    }

    /// Feeds one `high`/`low`; returns the cloud (spans computed `displacement - 1` bars
    /// earlier) once the longest period and the displacement window are both full.
    pub fn update_hl(&mut self, high: Decimal, low: Decimal) -> Option<IchimokuCloud> {
        let window = self
            .tenkan_period
            .max(self.kijun_period)
            .max(self.senkou_b_period);
        self.cloud_highs.push_back(high);
        self.cloud_lows.push_back(low);
        if self.cloud_highs.len() > window {
            self.cloud_highs.pop_front();
            self.cloud_lows.pop_front();
        }
        if self.cloud_highs.len() < window {
            return None;
        }
        let tenkan = Self::mid_or_zero(&self.cloud_highs, &self.cloud_lows, self.tenkan_period);
        let kijun = Self::mid_or_zero(&self.cloud_highs, &self.cloud_lows, self.kijun_period);
        let senkou_b = Self::mid_or_zero(&self.cloud_highs, &self.cloud_lows, self.senkou_b_period);
        self.spans
            .push_back(((tenkan + kijun) / Decimal::TWO, senkou_b));
        if self.spans.len() > self.displacement {
            self.spans.pop_front();
        }
        if self.spans.len() < self.displacement {
            return None;
        }
        self.spans
            .front()
            .map(|&(span_a, span_b)| IchimokuCloud { span_a, span_b })
    }

    /// Midpoint of the last `period` entries; zero for an empty window (unreachable once warm).
    fn mid_or_zero(highs: &VecDeque<Decimal>, lows: &VecDeque<Decimal>, period: usize) -> Decimal {
        let hi = highs.iter().rev().take(period).copied().max();
        let lo = lows.iter().rev().take(period).copied().min();
        match (hi, lo) {
            (Some(h), Some(l)) => (h + l) / Decimal::TWO,
            _ => Decimal::ZERO,
        }
    }

    /// Creates an Ichimoku with the given Tenkan, Kijun and Senkou B periods.
    ///
    /// # Panics
    ///
    /// Panics if any period is zero or `kijun <= tenkan` or `senkou_b <= kijun`.
    pub fn new(tenkan_period: usize, kijun_period: usize, senkou_b_period: usize) -> Self {
        assert!(tenkan_period > 0, "Ichimoku Tenkan period must be positive");
        assert!(kijun_period > 0, "Ichimoku Kijun period must be positive");
        assert!(
            senkou_b_period > 0,
            "Ichimoku Senkou B period must be positive"
        );
        assert!(
            tenkan_period < kijun_period && kijun_period < senkou_b_period,
            "Ichimoku periods must satisfy tenkan < kijun < senkou_b"
        );
        Self {
            tenkan_period,
            kijun_period,
            senkou_b_period,
            highs: VecDeque::with_capacity(senkou_b_period),
            lows: VecDeque::with_capacity(senkou_b_period),
            last: None,
            displacement: 26,
            cloud_highs: VecDeque::new(),
            cloud_lows: VecDeque::new(),
            spans: VecDeque::new(),
        }
    }

    /// Midpoint of the last `period` bars: `(max high + min low) / 2`.
    fn midpoint(highs: &VecDeque<Decimal>, lows: &VecDeque<Decimal>, period: usize) -> Decimal {
        let hi = highs
            .iter()
            .rev()
            .take(period)
            .copied()
            .max()
            .expect("non-empty window");
        let lo = lows
            .iter()
            .rev()
            .take(period)
            .copied()
            .min()
            .expect("non-empty window");
        (hi + lo) / Decimal::TWO
    }
}

impl Indicator for Ichimoku {
    type Input<'a> = &'a tantra_core::Bar;
    type Output = IchimokuValue;

    fn update(&mut self, bar: &tantra_core::Bar) -> Option<IchimokuValue> {
        let high = bar.high.value();
        let low = bar.low.value();
        let close = bar.close.value();
        self.highs.push_back(high);
        self.lows.push_back(low);
        if self.highs.len() > self.senkou_b_period {
            self.highs.pop_front();
            self.lows.pop_front();
        }
        if self.highs.len() < self.senkou_b_period {
            return None;
        }

        let tenkan = Self::midpoint(&self.highs, &self.lows, self.tenkan_period);
        let kijun = Self::midpoint(&self.highs, &self.lows, self.kijun_period);
        let senkou_a = (tenkan + kijun) / Decimal::TWO;
        let senkou_b = Self::midpoint(&self.highs, &self.lows, self.senkou_b_period);

        let v = IchimokuValue {
            tenkan,
            kijun,
            senkou_a,
            senkou_b,
            chikou: close,
        };
        self.last = Some(v);
        Some(v)
    }

    fn value(&self) -> Option<IchimokuValue> {
        self.last
    }

    fn reset(&mut self) {
        self.highs.clear();
        self.lows.clear();
        self.last = None;
        self.cloud_highs.clear();
        self.cloud_lows.clear();
        self.spans.clear();
    }
}
