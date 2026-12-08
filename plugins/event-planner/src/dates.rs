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

    /// Adds calendar months; a day that does not exist in the target month
    /// (31 January plus one month) moves to the month's last day.
    pub fn add_months(self, months: u32) -> Self {
        let index = i64::from(self.year) * 12 + i64::from(self.month) - 1 + i64::from(months);
        let year = i32::try_from(index.div_euclid(12)).unwrap_or(self.year);
        let month = u32::try_from(index.rem_euclid(12)).unwrap_or(0) + 1;
        Self {
            year,
            month,
            day: self.day.min(days_in_month(year, month)),
        }
    }

    /// Adds days.
    pub fn add_days(self, days: u32) -> Self {
        Self::from_day_number(self.day_number() + i64::from(days))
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

    fn from_day_number(n: i64) -> Self {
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

/// The first `month`/`day` on or after `from`. A 29 February birthday falls
/// on 28 February in a year that has no 29th.
pub fn birthday_on_or_after(from: Date, month: u32, day: u32) -> Option<Date> {
    for year in from.year..from.year + 9 {
        let date = Date::parse(&format!("{year:04}-{month:02}-{day:02}")).or_else(|| {
            (month == 2 && day == 29).then_some(Date {
                year,
                month: 2,
                day: 28,
            })
        })?;
        if date >= from {
            return Some(date);
        }
    }
    None
}

/// The month name, `June`.
pub fn month_name(date: Date) -> String {
    label(date)
        .split_once(' ')
        .map_or_else(String::new, |(_, m)| m.to_owned())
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
    fn months_clamp_to_month_end() {
        assert_eq!(d("2027-01-31").add_months(1).text(), "2027-02-28");
        assert_eq!(d("2027-11-15").add_months(3).text(), "2028-02-15");
        assert_eq!(d("2027-06-10").add_months(12).text(), "2028-06-10");
    }

    #[test]
    fn days_round_trip() {
        assert_eq!(d("1970-01-01").day_number(), 0);
        assert_eq!(d("2027-02-28").add_days(1).text(), "2027-03-01");
        assert_eq!(d("2027-12-31").add_days(1).text(), "2028-01-01");
        assert_eq!(d("2027-01-04").days_until(d("2027-01-10")), 6);
        assert_eq!(d("2027-01-10").days_until(d("2027-01-04")), -6);
    }

    #[test]
    fn birthdays_roll_and_leap_days_fall_back() {
        let on = |from: &str, m, d| birthday_on_or_after(d_(from), m, d).unwrap().text();
        assert_eq!(on("2027-01-04", 3, 3), "2027-03-03");
        assert_eq!(on("2027-03-03", 3, 3), "2027-03-03");
        assert_eq!(on("2027-03-04", 3, 3), "2028-03-03");
        assert_eq!(on("2027-03-01", 2, 29), "2028-02-29");
        assert_eq!(on("2028-03-01", 2, 29), "2029-02-28");
        assert_eq!(month_name(d_("2027-06-10")), "June");
    }

    fn d_(s: &str) -> Date {
        Date::parse(s).unwrap()
    }
}
