//! Shared fixtures for the extracted in-crate tests (ported from
//! `honba-me-market/src/tests/mod.rs`).

use chrono::NaiveDate;

use tantra_market_compute::finance::NseCalendar;

pub fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// A weekday calendar with an explicit holiday list (regular 09:15-15:30 session).
pub fn holidays(days: Vec<NaiveDate>) -> NseCalendar {
    NseCalendar::from_holidays(days)
}
