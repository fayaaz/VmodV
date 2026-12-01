//! Calendar date helpers shared by the desktop-only clock users.
//!
//! `compositor::isf_wall_clock_date`, `window::wall_clock_date` and
//! `logging::DateTime::from_unix_utc` used to carry three copies of Howard
//! Hinnant's `civil_from_days`. Keeping one implementation means the time
//! shader uniform, the ISF `DATE` uniform and the daily log file name cannot
//! drift apart (and the algorithm is tested once).

/// Gregorian date `(year, month 1-12, day 1-31)` from days since 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`, valid for the whole `i64` range with
/// Euclidean day counts (negative days are before the Unix epoch).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

/// JavaScript `Date.getDay()`-style weekday (`0` = Sunday) from Unix days.
pub(crate) fn weekday_from_days(days: i64) -> u32 {
    // 1970-01-01 was a Thursday (4).
    (days + 4).rem_euclid(7) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_from_days_matches_known_calendar_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(1), (1970, 1, 2));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        // 2000-02-29 (leap day) is 11016 days after the epoch.
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }

    #[test]
    fn weekday_is_zero_on_sunday() {
        assert_eq!(weekday_from_days(0), 4, "1970-01-01 was a Thursday");
        assert_eq!(weekday_from_days(3), 0, "1970-01-04 was a Sunday");
        assert_eq!(weekday_from_days(4), 1, "1970-01-05 was a Monday");
        assert_eq!(weekday_from_days(2), 6, "1970-01-03 was a Saturday");
        assert_eq!(weekday_from_days(6), 3, "1970-01-07 was a Wednesday");
        assert_eq!(weekday_from_days(-1), 3, "1969-12-31 was a Wednesday");
    }
}
