//! Volume-based oscillators: Chaikin oscillator, volume oscillator and ease of movement.

use rust_decimal::Decimal;
use tantra_core::Bar;

use crate::indicators::accumulation_distribution::AccumulationDistribution;
use crate::indicators::ema::{Ema, EmaSeed};
use crate::indicators::indicator::Indicator;
use crate::indicators::sma::Sma;

/// Chaikin oscillator, in `Decimal`: `EMA(A/D, fast) - EMA(A/D, slow)` with SMA-seeded EMAs.
/// The first value appears after `max(fast, slow)` bars.
#[derive(Clone, Debug)]
pub struct ChaikinOscillator {
    ad: AccumulationDistribution,
    fast: Ema,
    slow: Ema,
    last: Option<Decimal>,
}

impl ChaikinOscillator {
    /// Creates a Chaikin oscillator.
    ///
    /// # Panics
    ///
    /// Panics if `fast` or `slow` is zero.
    pub fn new(fast: usize, slow: usize) -> Self {
        Self {
            ad: AccumulationDistribution::new(),
            fast: Ema::with_seed(fast, EmaSeed::Sma),
            slow: Ema::with_seed(slow, EmaSeed::Sma),
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` values.
    pub fn update_hlcv(
        &mut self,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
    ) -> Option<Decimal> {
        let ad = self.ad.update_hlcv(high, low, close, volume);
        let (f, s) = (self.fast.update(ad), self.slow.update(ad));
        let v = f? - s?;
        self.last = Some(v);
        self.last
    }
}

impl Indicator for ChaikinOscillator {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_hlcv(
            bar.high.value(),
            bar.low.value(),
            bar.close.value(),
            bar.volume.value(),
        )
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.ad.reset();
        self.fast.reset();
        self.slow.reset();
        self.last = None;
    }
}

/// Volume oscillator, in `Decimal`: `100 * (EMA(volume, short) - EMA(volume, long)) / EMA(volume, long)`
/// (SMA-seeded EMAs); `0` if the long EMA is zero.
#[derive(Clone, Debug)]
pub struct VolumeOscillator {
    short: Ema,
    long: Ema,
    last: Option<Decimal>,
}

impl VolumeOscillator {
    /// Creates a volume oscillator.
    ///
    /// # Panics
    ///
    /// Panics if `short` or `long` is zero.
    pub fn new(short: usize, long: usize) -> Self {
        Self {
            short: Ema::with_seed(short, EmaSeed::Sma),
            long: Ema::with_seed(long, EmaSeed::Sma),
            last: None,
        }
    }
}

impl Indicator for VolumeOscillator {
    type Input<'a> = Decimal;
    type Output = Decimal;

    fn update(&mut self, volume: Decimal) -> Option<Decimal> {
        let (s, l) = (self.short.update(volume), self.long.update(volume));
        let (s, l) = (s?, l?);
        let v = if l.is_zero() {
            Decimal::ZERO
        } else {
            Decimal::ONE_HUNDRED * (s - l) / l
        };
        self.last = Some(v);
        self.last
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.short.reset();
        self.long.reset();
        self.last = None;
    }
}

/// Ease of movement, in `Decimal`: `SMA(period)` of `divisor * change(hl2) * (high - low) / volume`;
/// a zero-volume bar contributes `0`. The first value appears after `period + 1` bars.
#[derive(Clone, Debug)]
pub struct EaseOfMovement {
    divisor: Decimal,
    sma: Sma,
    prev_hl2: Option<Decimal>,
    last: Option<Decimal>,
}

impl EaseOfMovement {
    /// Creates an ease-of-movement indicator.
    ///
    /// # Panics
    ///
    /// Panics if `period` is zero or `divisor` is not positive.
    pub fn new(period: usize, divisor: Decimal) -> Self {
        assert!(
            divisor > Decimal::ZERO,
            "EaseOfMovement divisor must be > 0"
        );
        Self {
            divisor,
            sma: Sma::new(period),
            prev_hl2: None,
            last: None,
        }
    }

    /// Feeds one bar as raw `Decimal` `high`/`low`/`volume`.
    pub fn update_hlv(&mut self, high: Decimal, low: Decimal, volume: Decimal) -> Option<Decimal> {
        let hl2 = (high + low) / Decimal::TWO;
        let prev = self.prev_hl2.replace(hl2)?;
        let eom = if volume.is_zero() {
            Decimal::ZERO
        } else {
            self.divisor * (hl2 - prev) * (high - low) / volume
        };
        let v = self.sma.update(eom)?;
        self.last = Some(v);
        self.last
    }
}

impl Indicator for EaseOfMovement {
    type Input<'a> = &'a Bar;
    type Output = Decimal;

    fn update(&mut self, bar: &Bar) -> Option<Decimal> {
        self.update_hlv(bar.high.value(), bar.low.value(), bar.volume.value())
    }

    fn value(&self) -> Option<Decimal> {
        self.last
    }

    fn reset(&mut self) {
        self.sma.reset();
        self.prev_hl2 = None;
        self.last = None;
    }
}
