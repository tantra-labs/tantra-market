//! Generic trading session, market calendar, and holiday contracts.

use chrono::{NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use std::fmt;

pub use tantra_core::TradingCalendar;

use crate::finance::Result;

/// A trading session window on a given day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    open: NaiveTime,
    close: NaiveTime,
}

impl Session {
    /// Creates a session between the given times.
    pub fn new(open: NaiveTime, close: NaiveTime) -> Self {
        debug_assert!(close > open, "session close must be after open");
        Self { open, close }
    }

    /// The default 24-hour continuous session (e.g. for crypto or null pack).
    pub fn continuous_24h() -> Self {
        Self {
            open: NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
            close: NaiveTime::from_hms_opt(23, 59, 59).unwrap(),
        }
    }

    /// The regular equity session (09:15 to 15:30).
    pub fn regular() -> Self {
        Self {
            open: NaiveTime::from_hms_opt(9, 15, 0).unwrap(),
            close: NaiveTime::from_hms_opt(15, 30, 0).unwrap(),
        }
    }

    /// The opening time.
    pub fn open(&self) -> NaiveTime {
        self.open
    }

    /// The closing time.
    pub fn close(&self) -> NaiveTime {
        self.close
    }

    /// Returns `true` if the time falls within `[open, close)`.
    pub fn contains(&self, t: NaiveTime) -> bool {
        t >= self.open && t < self.close
    }
}

impl fmt::Display for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.open, self.close)
    }
}

/// A source of declared trading-holiday dates.
pub trait HolidaySource {
    /// Returns every declared trading holiday known to the source.
    fn holidays(&self) -> Result<Vec<NaiveDate>>;
}

/// Market-level calendar view: a core [`TradingCalendar`] plus the market's
/// primary session window and settlement-day rule.
///
/// Holiday, trading-day and date arithmetic come from the single-source
/// [`TradingCalendar`] port in `tantra-core`; this trait only adds what that
/// port does not model.
pub trait MarketCalendar: TradingCalendar {
    /// Returns the primary session window used on regular trading days.
    fn session(&self) -> Session;

    /// Returns `true` if the given date is a settlement day.
    /// By default, settlement days match trading days.
    fn is_settlement_day(&self, date: NaiveDate) -> bool {
        self.is_trading_day(date)
    }
}

impl<T: MarketCalendar + ?Sized> MarketCalendar for std::sync::Arc<T> {
    fn session(&self) -> Session {
        (**self).session()
    }
    fn is_settlement_day(&self, date: NaiveDate) -> bool {
        (**self).is_settlement_day(date)
    }
}

impl<T: MarketCalendar + ?Sized> MarketCalendar for Box<T> {
    fn session(&self) -> Session {
        (**self).session()
    }
    fn is_settlement_day(&self, date: NaiveDate) -> bool {
        (**self).is_settlement_day(date)
    }
}
