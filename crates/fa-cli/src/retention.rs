//! Which backups to keep: 7 daily, 4 weekly, 12 monthly (ARCHITECTURE
//! section 11).
//!
//! For each rule, walking from newest to oldest, the newest backup of each
//! of the last N days (ISO weeks, months) that have any backup is kept. A
//! backup kept by any rule stays. Days, weeks and months are in UTC, the
//! time zone of backup file names.

use std::collections::BTreeSet;

use chrono::{DateTime, Datelike, Utc};

/// How many of each period to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub daily: usize,
    pub weekly: usize,
    pub monthly: usize,
}

impl Policy {
    /// The policy from ARCHITECTURE section 11.
    pub const DEFAULT: Self = Self {
        daily: 7,
        weekly: 4,
        monthly: 12,
    };
}

/// The period a time falls in, as (year, day, week or month number).
type Period = fn(&DateTime<Utc>) -> (i32, u32);

/// Returns the indexes into `times` of the backups to keep. `times` may be in
/// any order.
#[must_use]
pub fn keep(times: &[DateTime<Utc>], policy: Policy) -> BTreeSet<usize> {
    let mut order: Vec<usize> = (0..times.len()).collect();
    order.sort_by(|a, b| times[*b].cmp(&times[*a]));

    let mut kept = BTreeSet::new();
    let rules: [(usize, Period); 3] = [
        (policy.daily, |t| (t.year(), t.ordinal())),
        (policy.weekly, |t| {
            let w = t.iso_week();
            (w.year(), w.week())
        }),
        (policy.monthly, |t| (t.year(), t.month())),
    ];
    for (count, period) in rules {
        let mut last = None;
        let mut taken = 0;
        for &i in &order {
            if taken == count {
                break;
            }
            let p = period(&times[i]);
            if last != Some(p) {
                last = Some(p);
                taken += 1;
                kept.insert(i);
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    fn at(y: i32, m: u32, d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap()
    }

    fn kept_times(times: &[DateTime<Utc>], policy: Policy) -> Vec<DateTime<Utc>> {
        let mut v: Vec<_> = keep(times, policy).into_iter().map(|i| times[i]).collect();
        v.sort();
        v
    }

    #[test]
    fn a_year_of_nightly_backups() {
        // 2 a.m. every night from 2026-01-01 to 2026-12-06 (Sunday).
        let first = at(2026, 1, 1, 2);
        let times: Vec<_> = (0..340).map(|d| first + Duration::days(d)).collect();
        let last = *times.last().unwrap();
        assert_eq!(last, at(2026, 12, 6, 2));
        let kept = kept_times(&times, Policy::DEFAULT);

        // The last seven nights.
        for d in 0..7 {
            assert!(kept.contains(&(last - Duration::days(d))));
        }
        // Newest of each of the last four ISO weeks: Sundays 6 Dec, 29 Nov,
        // 22 Nov, 15 Nov.
        for day in [
            at(2026, 11, 29, 2),
            at(2026, 11, 22, 2),
            at(2026, 11, 15, 2),
        ] {
            assert!(kept.contains(&day));
        }
        // Newest of each month back to January: month ends, plus December.
        for (m, d) in [(1, 31), (2, 28), (6, 30), (10, 31), (11, 30)] {
            assert!(kept.contains(&at(2026, m, d, 2)), "{m}-{d}");
        }
        // 7 daily (30 Nov to 6 Dec); 3 more weekly (6 Dec is already kept);
        // 10 more monthly (6 Dec and 30 Nov are already kept).
        assert_eq!(kept.len(), 7 + 3 + 10);
        assert!(!kept.contains(&at(2026, 11, 28, 2)));
        assert!(!kept.contains(&at(2026, 3, 15, 2)));
    }

    #[test]
    fn several_backups_in_a_day_keep_the_newest() {
        let times = [at(2026, 12, 6, 2), at(2026, 12, 6, 14), at(2026, 12, 6, 9)];
        assert_eq!(kept_times(&times, Policy::DEFAULT), [at(2026, 12, 6, 14)]);
    }

    #[test]
    fn gaps_do_not_use_up_the_count() {
        // Backups only every tenth day: the last seven of them are kept daily.
        let first = at(2026, 1, 1, 2);
        let times: Vec<_> = (0..20).map(|n| first + Duration::days(n * 10)).collect();
        let daily_only = Policy {
            daily: 7,
            weekly: 0,
            monthly: 0,
        };
        let kept = kept_times(&times, daily_only);
        assert_eq!(kept, times[13..]);
    }

    #[test]
    fn nothing_to_keep_from_nothing() {
        assert!(keep(&[], Policy::DEFAULT).is_empty());
    }
}
