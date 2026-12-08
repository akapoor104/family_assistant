//! Calendar dates without a clock.
//!
//! A plugin has no clock and no time-zone database: it gets today's date
//! from `ctx.today()` and does its own arithmetic on `YYYY-MM-DD` strings.
//! Dates in this form sort correctly as plain strings, so comparisons
//! elsewhere in the plugin use `<` and `>` on `&str` directly.

/// A calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    /// Parses `YYYY-MM-DD`; `None` for anything else, including 30 February.
    pub fn parse(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let digits = |s: &str| -> Option<u32> {
            if s.bytes().all(|c| c.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        let year = i32::try_from(digits(text.get(0..4)?)?).ok()?;
        let month = digits(text.get(5..7)?)?;
        let day = digits(text.get(8..10)?)?;
        let ok = (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month);
        ok.then_some(Self { year, month, day })
    }

    /// `YYYY-MM-DD`.
    pub fn text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Days since 1970-01-01 (negative before).
    pub fn day_number(self) -> i64 {
        // Howard Hinnant's days-from-civil algorithm.
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (i64::from(self.month) + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_day_number(n: i64) -> Self {
        let z = n + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
        let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
        let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).unwrap_or(1970);
        Self { year, month, day }
    }

    /// Day of the week, Monday 0 to Sunday 6. 1970-01-01 was a Thursday.
    pub fn weekday(self) -> i64 {
        (self.day_number() + 3).rem_euclid(7)
    }

    /// The Monday of this date's week, as a day number.
    pub fn week_start(self) -> i64 {
        self.day_number() - self.weekday()
    }

    /// The first date on or after `self` that falls on `weekday` (Monday 0).
    pub fn next_on_or_after(self, weekday: i64) -> Self {
        let ahead = (weekday - self.weekday()).rem_euclid(7);
        Self::from_day_number(self.day_number() + ahead)
    }

    /// Whole days from `self` to `other` (negative when `other` is earlier).
    pub fn days_until(self, other: Self) -> i64 {
        other.day_number() - self.day_number()
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A friendly label such as `3 March`, for summaries and lists.
pub fn label(date: Date) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let month = MONTHS.get(date.month as usize - 1).copied().unwrap_or("");
    format!("{} {month}", date.day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    #[test]
    fn parses_only_real_dates() {
        assert!(Date::parse("2027-02-29").is_none());
        assert!(Date::parse("2028-02-29").is_some());
        assert!(Date::parse("2027-13-01").is_none());
        assert!(Date::parse("27-01-01").is_none());
        assert!(Date::parse("2027-1-011").is_none());
    }

    #[test]
    fn weeks_start_on_monday() {
        // 2027-01-04 is a Monday.
        assert_eq!(d("2027-01-04").weekday(), 0);
        assert_eq!(d("2027-01-10").weekday(), 6);
        assert_eq!(d("2027-01-10").week_start(), d("2027-01-04").day_number());
        assert_eq!(d("2027-01-11").week_start(), d("2027-01-11").day_number());
        assert_eq!(d("2027-01-05").next_on_or_after(5).text(), "2027-01-09");
        assert_eq!(d("2027-01-09").next_on_or_after(5).text(), "2027-01-09");
        assert_eq!(d("2027-01-10").next_on_or_after(5).text(), "2027-01-16");
    }

    #[test]
    fn days_round_trip() {
        assert_eq!(d("1970-01-01").day_number(), 0);
        assert_eq!(
            Date::from_day_number(d("2027-02-28").day_number() + 1).text(),
            "2027-03-01"
        );
        assert_eq!(
            Date::from_day_number(d("2027-12-31").day_number() + 1).text(),
            "2028-01-01"
        );
        assert_eq!(d("2027-01-04").days_until(d("2027-01-10")), 6);
        assert_eq!(d("2027-01-10").days_until(d("2027-01-04")), -6);
    }
}
