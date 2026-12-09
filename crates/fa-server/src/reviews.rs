//! Review periods and the "your review is ready" notices (WP-6.1; DECISIONS
//! 700-729). The review itself is assembled in `reviews_api`.
//!
//! A period is a month (`2026-11`), a quarter (`2026-Q4`) or a year (`2026`),
//! the same text the plugins' `report` export receives.

use std::fmt;

use chrono::{Datelike, NaiveDate};
use chrono_tz::Tz;
use fa_core::Timestamp;
use fa_notify::{Notification, Notifier, Severity};
use fa_store::Store;
use serde_json::json;

/// Earliest and latest year a period may name.
const YEARS: std::ops::RangeInclusive<i32> = 2000..=2200;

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

/// A review period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Period {
    /// Year and month (1 to 12).
    Month(i32, u32),
    /// Year and quarter (1 to 4).
    Quarter(i32, u32),
    /// A calendar year.
    Year(i32),
}

impl Period {
    /// Parses `2026-11`, `2026-Q4` or `2026`; anything else is `None`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (year, rest) = match text.split_once('-') {
            Some((y, r)) => (y, Some(r)),
            None => (text, None),
        };
        if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year: i32 = year.parse().ok()?;
        if !YEARS.contains(&year) {
            return None;
        }
        let Some(rest) = rest else {
            return Some(Self::Year(year));
        };
        if let Some(q) = rest.strip_prefix('Q') {
            return match q {
                "1" | "2" | "3" | "4" => Some(Self::Quarter(year, q.parse().ok()?)),
                _ => None,
            };
        }
        if rest.len() == 2 && rest.bytes().all(|b| b.is_ascii_digit()) {
            let m: u32 = rest.parse().ok()?;
            return (1..=12).contains(&m).then_some(Self::Month(year, m));
        }
        None
    }

    /// The first day of the period.
    pub(crate) fn start(self) -> NaiveDate {
        let (y, m) = match self {
            Self::Month(y, m) => (y, m),
            Self::Quarter(y, q) => (y, (q - 1) * 3 + 1),
            Self::Year(y) => (y, 1),
        };
        NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(NaiveDate::MIN)
    }

    /// The kind's name as the API spells it.
    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::Month(..) => "month",
            Self::Quarter(..) => "quarter",
            Self::Year(_) => "year",
        }
    }

    /// Words for a person: `November 2026`, `Q4 2026`, `2026`.
    pub(crate) fn label(self) -> String {
        match self {
            Self::Month(y, m) => format!("{} {y}", MONTHS[(m - 1) as usize]),
            Self::Quarter(y, q) => format!("Q{q} {y}"),
            Self::Year(y) => y.to_string(),
        }
    }

    /// The same kind of period, `back` periods earlier.
    fn earlier(self, back: u32) -> Self {
        let back_i = i32::try_from(back).unwrap_or(0);
        match self {
            Self::Month(y, m) => {
                let n = y * 12 + (i32::try_from(m).unwrap_or(1) - 1) - back_i;
                Self::Month(
                    n.div_euclid(12),
                    u32::try_from(n.rem_euclid(12)).unwrap_or(0) + 1,
                )
            }
            Self::Quarter(y, q) => {
                let n = y * 4 + (i32::try_from(q).unwrap_or(1) - 1) - back_i;
                Self::Quarter(
                    n.div_euclid(4),
                    u32::try_from(n.rem_euclid(4)).unwrap_or(0) + 1,
                )
            }
            Self::Year(y) => Self::Year(y - back_i),
        }
    }

    /// The period of this kind that contains `date`.
    fn containing(self, date: NaiveDate) -> Self {
        match self {
            Self::Month(..) => Self::Month(date.year(), date.month()),
            Self::Quarter(..) => Self::Quarter(date.year(), (date.month() - 1) / 3 + 1),
            Self::Year(_) => Self::Year(date.year()),
        }
    }
}

impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Month(y, m) => write!(f, "{y}-{m:02}"),
            Self::Quarter(y, q) => write!(f, "{y}-Q{q}"),
            Self::Year(y) => write!(f, "{y}"),
        }
    }
}

/// The periods to offer on `today`: this month and the 11 before, this
/// quarter and the 3 before, this year and the 2 before; newest first.
pub(crate) fn available(today: NaiveDate) -> Vec<(Period, Vec<Period>)> {
    [
        (Period::Month(2000, 1), 12),
        (Period::Quarter(2000, 1), 4),
        (Period::Year(2000), 3),
    ]
    .into_iter()
    .map(|(kind, count)| {
        let now = kind.containing(today);
        (kind, (0..count).map(|i| now.earlier(i)).collect())
    })
    .collect()
}

/// The periods that ended just before `today`, when `today` is the first day
/// of one: always the month, in January, April, July and October the
/// quarter, and in January the year.
pub(crate) fn just_ended(today: NaiveDate) -> Vec<Period> {
    if today.day() != 1 {
        return Vec::new();
    }
    let mut out = vec![Period::Month(2000, 1).containing(today).earlier(1)];
    if today.month() % 3 == 1 {
        out.push(Period::Quarter(2000, 1).containing(today).earlier(1));
    }
    if today.month() == 1 {
        out.push(Period::Year(2000).containing(today).earlier(1));
    }
    out
}

/// On the first day of a month, quarter or year, tells every member that
/// the review of the period that just ended is ready. Generic text, no
/// content (rule 6): the notice says nothing about what is in the review.
/// Each member is told once per period (`review_notices`), so running this
/// every few minutes is safe. Returns how many notices were sent.
pub async fn announce_due(store: &Store, notifier: &Notifier, now: Timestamp, tz: Tz) -> usize {
    let today = now.with_timezone(&tz).date_naive();
    let periods = just_ended(today);
    if periods.is_empty() {
        return 0;
    }
    let members = match store.members().list().await {
        Ok(m) => m,
        Err(e) => {
            tracing::error!(error = %e, "review notices: could not list members");
            return 0;
        }
    };
    let mut sent = 0;
    for period in periods {
        let text = period.to_string();
        let mut n = Notification::core(
            Severity::Info,
            format!("Your {} review is ready", period.label()),
            "Open Reviews to read it.",
            fa_core::DataClass::Public,
        );
        n.link = Some(json!({ "plugin": "core", "view": "reviews" }));
        for m in &members {
            match store.review_notices().claim(&m.id, &text, now).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    tracing::error!(error = %e, "review notices: could not record a notice");
                    continue;
                }
            }
            match notifier.notify(&m.id, &n).await {
                Ok(_) => sent += 1,
                Err(e) => {
                    tracing::warn!(error = %e, "could not send a review notice");
                    let _ = store.review_notices().release(&m.id, &text).await;
                }
            }
        }
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_the_three_forms_and_nothing_else() {
        assert_eq!(Period::parse("2026-11"), Some(Period::Month(2026, 11)));
        assert_eq!(Period::parse("2026-Q4"), Some(Period::Quarter(2026, 4)));
        assert_eq!(Period::parse("2026"), Some(Period::Year(2026)));
        for bad in [
            "",
            "26",
            "2026-13",
            "2026-00",
            "2026-Q5",
            "2026-Q0",
            "2026-1",
            "2026-q1",
            "2026-11-01",
            "20266",
            "abcd",
            " 2026",
            "1999",
            "2026-Q",
            "+026",
        ] {
            assert_eq!(Period::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn prints_what_it_parsed() {
        for t in ["2026-01", "2026-Q3", "2026"] {
            assert_eq!(Period::parse(t).unwrap().to_string(), t);
        }
        assert_eq!(Period::Month(2026, 11).label(), "November 2026");
        assert_eq!(Period::Quarter(2026, 4).label(), "Q4 2026");
    }

    #[test]
    fn offers_current_and_earlier_periods_across_year_ends() {
        let all = available(d(2027, 1, 4));
        assert_eq!(all[0].1[0], Period::Month(2027, 1));
        assert_eq!(all[0].1[1], Period::Month(2026, 12));
        assert_eq!(all[0].1.len(), 12);
        assert_eq!(
            all[1].1[..2],
            [Period::Quarter(2027, 1), Period::Quarter(2026, 4)]
        );
        assert_eq!(
            all[2].1,
            [Period::Year(2027), Period::Year(2026), Period::Year(2025)]
        );
    }

    #[test]
    fn notices_are_due_on_the_first_day_only() {
        assert!(just_ended(d(2026, 11, 2)).is_empty());
        assert_eq!(just_ended(d(2026, 12, 1)), [Period::Month(2026, 11)]);
        assert_eq!(
            just_ended(d(2026, 10, 1)),
            [Period::Month(2026, 9), Period::Quarter(2026, 3)]
        );
        assert_eq!(
            just_ended(d(2027, 1, 1)),
            [
                Period::Month(2026, 12),
                Period::Quarter(2026, 4),
                Period::Year(2026)
            ]
        );
    }
}
