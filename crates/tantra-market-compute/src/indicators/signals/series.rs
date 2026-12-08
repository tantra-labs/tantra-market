//! Indicator series computed once per evaluation and shared by every detector.
//!
//! Each series is a `Vec<Option<f64>>` of the same length as the bars: `None` until the
//! indicator has primed, so a detector naturally cannot fire before its inputs are warm. Built
//! with the incremental indicators in `tantra-indicators`, so the computation is causal.

use crate::indicators::{Atr, Cpr, Ema, EmaSeed, Indicator, Macd, MacdValue, Rsi, Sma, Vwap};
use rust_decimal::prelude::ToPrimitive;
use tantra_core::Bar;

use crate::indicators::signals::catalog::Params;

/// The bar columns plus the indicator series the detectors read.
pub struct Series {
    /// Open prices, one per bar.
    pub open: Vec<f64>,
    /// High prices.
    pub high: Vec<f64>,
    /// Low prices.
    pub low: Vec<f64>,
    /// Close prices.
    pub close: Vec<f64>,
    /// Volumes.
    pub volume: Vec<f64>,
    /// UTC day number of each bar (`ts_event / 1 day`), for session grouping.
    pub days: Vec<i64>,
    /// Fast EMA of close.
    pub ema_fast: Vec<Option<f64>>,
    /// Slow EMA of close.
    pub ema_slow: Vec<Option<f64>>,
    /// RSI of close.
    pub rsi: Vec<Option<f64>>,
    /// MACD of close.
    pub macd: Vec<Option<MacdValue>>,
    /// Simple moving average of volume.
    pub vol_sma: Vec<Option<f64>>,
    /// VWAP of close.
    pub vwap: Vec<Option<f64>>,
    /// CPR Pivot value.
    #[allow(dead_code)]
    pub cpr_pivot: Vec<Option<f64>>,
    /// CPR Bottom Central Pivot.
    pub cpr_bc: Vec<Option<f64>>,
    /// CPR Top Central Pivot.
    pub cpr_tc: Vec<Option<f64>>,
    /// ATR (Average True Range).
    pub atr: Vec<Option<f64>>,
}

impl Series {
    /// Computes every series over a closed bar window.
    pub fn compute(bars: &[Bar], params: &Params) -> Self {
        let n = bars.len();
        let mut open = Vec::with_capacity(n);
        let mut high = Vec::with_capacity(n);
        let mut low = Vec::with_capacity(n);
        let mut close = Vec::with_capacity(n);
        let mut volume = Vec::with_capacity(n);
        let mut days = Vec::with_capacity(n);
        let mut ema_fast = Vec::with_capacity(n);
        let mut ema_slow = Vec::with_capacity(n);
        let mut rsi = Vec::with_capacity(n);
        let mut macd = Vec::with_capacity(n);
        let mut vol_sma = Vec::with_capacity(n);
        let mut vwap = Vec::with_capacity(n);
        let mut cpr_pivot = Vec::with_capacity(n);
        let mut cpr_bc = Vec::with_capacity(n);
        let mut cpr_tc = Vec::with_capacity(n);
        let mut atr = Vec::with_capacity(n);

        let mut ema_fast_ind = Ema::with_seed(params.ema_fast, EmaSeed::Sma);
        let mut ema_slow_ind = Ema::with_seed(params.ema_slow, EmaSeed::Sma);
        let mut rsi_ind = Rsi::new(params.rsi_period);
        let mut macd_ind = Macd::with_seed(
            params.macd_fast,
            params.macd_slow,
            params.macd_signal,
            EmaSeed::Sma,
        );
        let mut vol_sma_ind = Sma::new(params.vol_window);
        let mut vwap_ind = Vwap::new();
        let mut cpr_ind = Cpr::new();
        let mut atr_ind = Atr::new(params.rsi_period);

        for bar in bars {
            let c_dec = bar.close.value();
            let v_dec = bar.volume.value();
            open.push(bar.open.value().to_f64().unwrap_or(0.0));
            high.push(bar.high.value().to_f64().unwrap_or(0.0));
            low.push(bar.low.value().to_f64().unwrap_or(0.0));
            close.push(c_dec.to_f64().unwrap_or(0.0));
            volume.push(v_dec.to_f64().unwrap_or(0.0));
            days.push(bar.timestamp.timestamp_millis() / 86_400_000);
            ema_fast.push(ema_fast_ind.update(c_dec).and_then(|v| v.to_f64()));
            ema_slow.push(ema_slow_ind.update(c_dec).and_then(|v| v.to_f64()));
            rsi.push(rsi_ind.update(c_dec).and_then(|v| v.to_f64()));
            macd.push(macd_ind.update(c_dec));
            vol_sma.push(vol_sma_ind.update(v_dec).and_then(|v| v.to_f64()));
            vwap.push(vwap_ind.update(bar).and_then(|v| v.to_f64()));
            cpr_pivot.push(cpr_ind.update(bar).and_then(|v| v.to_f64()));
            cpr_bc.push(cpr_ind.bc().and_then(|v| v.to_f64()));
            cpr_tc.push(cpr_ind.tc().and_then(|v| v.to_f64()));
            atr.push(atr_ind.update(bar).and_then(|v| v.to_f64()));
        }

        Self {
            open,
            high,
            low,
            close,
            volume,
            days,
            ema_fast,
            ema_slow,
            rsi,
            macd,
            vol_sma,
            vwap,
            cpr_pivot,
            cpr_bc,
            cpr_tc,
            atr,
        }
    }

    /// Number of bars.
    pub fn len(&self) -> usize {
        self.close.len()
    }

    /// Whether the series is empty.
    pub fn is_empty(&self) -> bool {
        self.close.is_empty()
    }
}
