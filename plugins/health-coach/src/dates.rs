//! Calendar dates without a clock.
//!
//! A plugin has no clock and no time-zone database: it gets today's date
//! from `ctx.today()` and does its own arithmetic. Days are counted as whole
//! numbers since 1970-01-01 so that streaks and weeks are plain integer maths.

/// Days since 1970-01-01 of a `YYYY-MM-DD` text; `None` for anything else,
/// including 30 February.
pub fn day_of(text: &str) -> Option<i64> {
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
    ok.then(|| days_from_civil(year, month, day))
}

/// The `YYYY-MM-DD` text of a day number.
pub fn text_of(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The number of the Monday-based week a day falls in (1970-01-01 was a
/// Thursday). Consecutive weeks have consecutive numbers.
pub fn week_of(day: i64) -> i64 {
    (day + 3).div_euclid(7)
}

/// The first day (a Monday) of week `week`.
#[cfg(test)]
pub fn week_start(week: i64) -> i64 {
    week * 7 - 3
}

/// `Mon 4 Jan`.
pub fn short_label(day: i64) -> String {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, d) = civil_from_days(day);
    let wd = usize::try_from((day + 3).rem_euclid(7)).unwrap_or(0);
    let m = MONTHS.get(month as usize - 1).copied().unwrap_or("");
    format!("{} {d} {m}", DAYS.get(wd).copied().unwrap_or(""))
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Howard Hinnant's days-from-civil algorithm.
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(n: i64) -> (i32, u32, u32) {
    let z = n + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).unwrap_or(1970);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> i64 {
        day_of(s).unwrap()
    }

    #[test]
    fn parses_only_real_dates() {
        assert!(day_of("2027-02-29").is_none());
        assert!(day_of("2028-02-29").is_some());
        assert!(day_of("2027-13-01").is_none());
        assert!(day_of("27-01-01").is_none());
        assert!(day_of("2027-1-011").is_none());
    }

    #[test]
    fn days_round_trip() {
        assert_eq!(d("1970-01-01"), 0);
        assert_eq!(text_of(d("2027-02-28") + 1), "2027-03-01");
        assert_eq!(text_of(d("2027-12-31") + 1), "2028-01-01");
        assert_eq!(d("2027-01-10") - d("2027-01-04"), 6);
    }

    #[test]
    fn weeks_start_on_monday() {
        // 2027-01-04 is a Monday, 2027-01-10 the Sunday after it.
        let mon = d("2027-01-04");
        assert_eq!(week_start(week_of(mon)), mon);
        assert_eq!(week_of(mon), week_of(mon + 6));
        assert_eq!(week_of(mon + 7), week_of(mon) + 1);
        assert_eq!(short_label(mon), "Mon 4 Jan");
        assert_eq!(short_label(mon + 6), "Sun 10 Jan");
    }
}
