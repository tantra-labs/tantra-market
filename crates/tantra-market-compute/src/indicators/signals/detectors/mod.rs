//! The detector families (ADR 0031 §4). Each is a small, stateless scan over [`Series`].

pub mod cpr_breakout;
pub mod levels;
pub mod momentum;
pub mod orb;
pub mod price_action;
pub mod trend;
pub mod volume;
pub mod vwap_cross;

use crate::indicators::signals::catalog::Params;
use crate::indicators::signals::detector::Detector;

/// Builds the detector instances for these parameters, in catalogue order.
pub fn instances(params: &Params) -> Vec<Box<dyn Detector>> {
    vec![
        Box::new(trend::EmaCross {
            fast: params.ema_fast,
            slow: params.ema_slow,
        }),
        Box::new(momentum::RsiTurn {
            period: params.rsi_period,
            oversold: params.rsi_oversold,
            overbought: params.rsi_overbought,
        }),
        Box::new(momentum::MacdCross),
        Box::new(volume::RelativeVolume {
            window: params.vol_window,
            multiple: params.rel_volume,
        }),
        Box::new(price_action::Candlestick),
        Box::new(price_action::MultiBarCandlestick),
        Box::new(price_action::BreakOfStructure {
            window: params.breakout_window,
        }),
        Box::new(price_action::FractalPivot {
            span: params.pivot_span,
        }),
        Box::new(levels::Levels {
            range_52w: params.range_52w,
        }),
        Box::new(vwap_cross::VwapCross),
        Box::new(cpr_breakout::CprBreakout),
        Box::new(orb::OrbBreakout {
            orb_minutes: params.orb_minutes,
        }),
    ]
}
