//! Recurrence and due dates for tasks, as pure functions over a time zone so
//! tests can cover month ends and daylight-saving changes without a clock.
//!
//! A recurrence is `daily`, `weekly`, `monthly`, `yearly` or
//! `every:<n><d|w|m|y>` (DATA_FORMATS section 4). Occurrences are counted from
//! the first occurrence (the anchor), not from the previous one, so a task due
//! on the 31st returns to the 31st after a short month. Dates are calendar
//! dates in the family's time zone; a due with a time keeps its local time of
//! day across clock changes (a time in the skipped hour moves an hour later).

use chrono::{
    DateTime, Days, Months, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone,
};
use chrono_tz::Tz;
use fa_core::Timestamp;

/// How often a task repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recurrence {
    n: u32,
    unit: Unit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Day,
    Week,
    Month,
    Year,
}

impl Recurrence {
    /// Parses the schema's recurrence form.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (n, unit) = match text {
            "daily" => (1, Unit::Day),
            "weekly" => (1, Unit::Week),
            "monthly" => (1, Unit::Month),
            "yearly" => (1, Unit::Year),
            _ => {
                let rest = text.strip_prefix("every:")?;
                let unit = match rest.chars().last()? {
                    'd' => Unit::Day,
                    'w' => Unit::Week,
                    'm' => Unit::Month,
                    'y' => Unit::Year,
                    _ => return None,
                };
                let digits = &rest[..rest.len() - 1];
                if digits.is_empty() || digits.len() > 3 || digits.starts_with('0') {
                    return None;
                }
                (digits.parse().ok()?, unit)
            }
        };
        Some(Self { n, unit })
    }

    /// `anchor` plus `k` steps.
    fn add(self, anchor: NaiveDate, k: u32) -> Option<NaiveDate> {
        let steps = u64::from(self.n) * u64::from(k);
        match self.unit {
            Unit::Day => anchor.checked_add_days(Days::new(steps)),
            Unit::Week => anchor.checked_add_days(Days::new(steps * 7)),
            Unit::Month => anchor.checked_add_months(Months::new(u32::try_from(steps).ok()?)),
            Unit::Year => anchor.checked_add_months(Months::new(u32::try_from(steps * 12).ok()?)),
        }
    }
}

/// A due value split into local calendar date and optional local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    /// The calendar date in the family's time zone.
    pub date: NaiveDate,
    /// The local time of day, when the due has one.
    pub time: Option<NaiveTime>,
}

/// Parses a task `due` (a date, or a timestamp with offset) into local terms.
#[must_use]
pub fn parse_due(text: &str, tz: Tz) -> Option<Due> {
    if text.len() == 10 {
        let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
        return Some(Due { date, time: None });
    }
    let instant = parse_timestamp(text)?;
    let local = instant.with_timezone(&tz).naive_local();
    Some(Due {
        date: local.date(),
        time: Some(local.time()),
    })
}

fn parse_timestamp(text: &str) -> Option<Timestamp> {
    DateTime::parse_from_rfc3339(text).ok().or_else(|| {
        // The schema allows a missing seconds part.
        let (head, zone) = match text.strip_suffix('Z') {
            Some(h) => (h, "+00:00"),
            None => text.split_at(text.len().checked_sub(6)?),
        };
        DateTime::parse_from_str(&format!("{head}{zone}"), "%Y-%m-%dT%H:%M%:z").ok()
    })
}

/// The instant a due falls: a date counts from the start of its local day.
#[must_use]
pub fn due_instant(due: Due, tz: Tz) -> Option<Timestamp> {
    local_to_instant(due.date.and_time(due.time.unwrap_or_default()), tz)
}

fn local_to_instant(naive: NaiveDateTime, tz: Tz) -> Option<Timestamp> {
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            tz.from_local_datetime(&(naive + chrono::Duration::hours(1)))
                .earliest()
        })
        .map(|t| t.fixed_offset())
}

fn format_due(date: NaiveDate, time: Option<NaiveTime>, tz: Tz) -> Option<String> {
    match time {
        None => Some(date.format("%Y-%m-%d").to_string()),
        Some(t) => local_to_instant(date.and_time(t), tz)
            .map(|i| i.to_rfc3339_opts(SecondsFormat::Secs, false)),
    }
}

/// The next occurrence's due after a completion at `now`, as `(due, anchor)`.
///
/// It is the first step from the anchor that is later than both the current
/// due and today, so a task completed late skips the occurrences it missed
/// instead of piling them up (DECISIONS 163). Without a due the next one is
/// one step after today and becomes the anchor.
#[must_use]
pub fn next_due(
    rec: Recurrence,
    anchor: Option<&str>,
    current: Option<&str>,
    now: Timestamp,
    tz: Tz,
) -> Option<(String, String)> {
    let today = now.with_timezone(&tz).date_naive();
    let cur = current.and_then(|c| parse_due(c, tz));
    let Some(cur) = cur else {
        let date = rec.add(today, 1)?;
        let text = format_due(date, None, tz)?;
        return Some((text.clone(), text));
    };
    let anc = anchor.and_then(|a| parse_due(a, tz)).unwrap_or(cur);
    for k in 1..=100_000u32 {
        let date = rec.add(anc.date, k)?;
        if date > cur.date && date > today {
            let text = format_due(date, cur.time, tz)?;
            let anchor_text =
                anchor.map_or_else(|| current.unwrap_or_default().to_owned(), str::to_owned);
            return Some((text, anchor_text));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    #[test]
    fn parses_the_documented_forms() {
        assert!(Recurrence::parse("daily").is_some());
        assert!(Recurrence::parse("every:2w").is_some());
        assert!(Recurrence::parse("every:365d").is_some());
        for bad in [
            "every:0d",
            "every:1x",
            "every:",
            "hourly",
            "every:1000d",
            "Daily",
        ] {
            assert!(Recurrence::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn month_end_returns_to_the_anchor_day() {
        let tz = chrono_tz::UTC;
        let m = Recurrence::parse("monthly").unwrap();
        let now = at("2027-01-31T08:00:00Z");
        let (d1, a) = next_due(m, None, Some("2027-01-31"), now, tz).unwrap();
        assert_eq!(d1, "2027-02-28");
        assert_eq!(a, "2027-01-31");
        // Completed on 28 Feb; the anchor keeps March on the 31st.
        let (d2, _) = next_due(m, Some(&a), Some(&d1), at("2027-02-28T08:00:00Z"), tz).unwrap();
        assert_eq!(d2, "2027-03-31");
        let (d3, _) = next_due(m, Some(&a), Some(&d2), at("2027-03-31T08:00:00Z"), tz).unwrap();
        assert_eq!(d3, "2027-04-30");
    }

    #[test]
    fn yearly_from_leap_day() {
        let y = Recurrence::parse("yearly").unwrap();
        let tz = chrono_tz::UTC;
        let (d, a) = next_due(y, None, Some("2028-02-29"), at("2028-02-29T10:00:00Z"), tz).unwrap();
        assert_eq!(d, "2029-02-28");
        let (d, _) = next_due(y, Some(&a), Some(&d), at("2029-02-28T10:00:00Z"), tz).unwrap();
        let (d, _) = next_due(y, Some(&a), Some(&d), at("2030-02-28T10:00:00Z"), tz).unwrap();
        let (d, _) = next_due(y, Some(&a), Some(&d), at("2031-02-28T10:00:00Z"), tz).unwrap();
        assert_eq!(d, "2032-02-29");
    }

    #[test]
    fn late_completion_skips_missed_occurrences() {
        let tz = chrono_tz::UTC;
        let w = Recurrence::parse("weekly").unwrap();
        let (d, _) = next_due(w, None, Some("2027-01-04"), at("2027-01-20T10:00:00Z"), tz).unwrap();
        assert_eq!(d, "2027-01-25");
        // Early completion: next is the following step, not earlier than the due.
        let (d, _) = next_due(w, None, Some("2027-01-11"), at("2027-01-05T10:00:00Z"), tz).unwrap();
        assert_eq!(d, "2027-01-18");
    }

    #[test]
    fn no_due_counts_from_today() {
        let tz = chrono_tz::UTC;
        let d = Recurrence::parse("every:3d").unwrap();
        let (due, anchor) = next_due(d, None, None, at("2027-01-10T10:00:00Z"), tz).unwrap();
        assert_eq!(
            (due.as_str(), anchor.as_str()),
            ("2027-01-13", "2027-01-13")
        );
    }

    #[test]
    fn local_time_survives_daylight_saving() {
        let tz: Tz = "America/New_York".parse().unwrap();
        let d = Recurrence::parse("daily").unwrap();
        // 09:00 EST on the day before the 2027 spring change (14 March).
        let (due, _) = next_due(
            d,
            None,
            Some("2027-03-13T09:00:00-05:00"),
            at("2027-03-13T15:00:00Z"),
            tz,
        )
        .unwrap();
        assert_eq!(due, "2027-03-14T09:00:00-04:00");
        // A time in the skipped hour moves an hour later.
        let (due, _) = next_due(
            d,
            None,
            Some("2027-03-13T02:30:00-05:00"),
            at("2027-03-13T12:00:00Z"),
            tz,
        )
        .unwrap();
        assert_eq!(due, "2027-03-14T03:30:00-04:00");
        // Autumn: 7 Nov 2027, the repeated hour takes the first (earlier) time.
        let (due, _) = next_due(
            d,
            None,
            Some("2027-11-06T01:30:00-04:00"),
            at("2027-11-06T12:00:00Z"),
            tz,
        )
        .unwrap();
        assert_eq!(due, "2027-11-07T01:30:00-04:00");
        let (due, _) = next_due(
            d,
            None,
            Some("2027-11-07T09:00:00-05:00"),
            at("2027-11-07T15:00:00Z"),
            tz,
        )
        .unwrap();
        assert_eq!(due, "2027-11-08T09:00:00-05:00");
    }

    #[test]
    fn due_in_local_terms() {
        let tz: Tz = "America/New_York".parse().unwrap();
        // 03:30 UTC on the 2nd is still the 1st in New York.
        let due = parse_due("2027-01-02T03:30Z", tz).unwrap();
        assert_eq!(due.date, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert!(parse_due("tomorrow", tz).is_none());
    }
}
