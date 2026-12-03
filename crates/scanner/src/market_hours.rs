//! US equity session check. Tokenized stocks trade 24/7 on-chain, but when NYSE/Nasdaq
//! are closed there is no fresh price discovery for the underlying, so on-chain pools
//! drift and "spreads" are often stale quotes waiting to be picked off. We demand a
//! fatter edge then.

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc, Weekday};
use chrono_tz::America::New_York;

/// NYSE full-day closures around the hackathon window. Extend as needed.
const HOLIDAYS: &[(i32, u32, u32)] = &[
    (2026, 11, 26), // Thanksgiving
    (2026, 12, 25), // Christmas
    (2027, 1, 1),   // New Year's Day
    (2027, 1, 18),  // MLK Day
    (2027, 2, 15),  // Presidents' Day
];

pub fn us_market_open(now: DateTime<Utc>) -> bool {
    let ny = now.with_timezone(&New_York); // handles EST/EDT
    if matches!(ny.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let d = ny.date_naive();
    if HOLIDAYS
        .iter()
        .any(|&(y, m, day)| NaiveDate::from_ymd_opt(y, m, day) == Some(d))
    {
        return false;
    }
    let t = ny.time();
    t >= NaiveTime::from_hms_opt(9, 30, 0).unwrap()
        && t < NaiveTime::from_hms_opt(16, 0, 0).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn winter_session_is_1430_to_2100_utc() {
        // Thu 2026-12-03 (EST, UTC-5)
        assert!(!us_market_open(
            Utc.with_ymd_and_hms(2026, 12, 3, 14, 29, 0).unwrap()
        ));
        assert!(us_market_open(
            Utc.with_ymd_and_hms(2026, 12, 3, 14, 30, 0).unwrap()
        ));
        assert!(!us_market_open(
            Utc.with_ymd_and_hms(2026, 12, 3, 21, 0, 0).unwrap()
        ));
    }

    #[test]
    fn summer_session_shifts_with_dst() {
        // Wed 2026-07-15 (EDT, UTC-4): opens 13:30 UTC
        assert!(us_market_open(
            Utc.with_ymd_and_hms(2026, 7, 15, 13, 45, 0).unwrap()
        ));
    }

    #[test]
    fn weekends_and_holidays_closed() {
        assert!(!us_market_open(
            Utc.with_ymd_and_hms(2026, 12, 5, 16, 0, 0).unwrap()
        )); // Sat
        assert!(!us_market_open(
            Utc.with_ymd_and_hms(2026, 12, 25, 16, 0, 0).unwrap()
        ));
    }
}
