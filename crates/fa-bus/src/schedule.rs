//! When schedules fire. Pure functions over a time zone, so tests can check
//! daylight-saving changes without a clock.
//!
//! Two kinds of cadence (DECISIONS 133):
//!
//! - **Wall-clock**: a schedule with `at`. Fires at that local time of day
//!   in the family's time zone, every N days (`every` in days or weeks). The
//!   local time is recomputed for each day, so it does not drift when the
//!   clocks change.
//! - **Elapsed**: a schedule without `at`. Fires every `every` of real time,
//!   counted from when it was registered.

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use fa_core::Timestamp;

/// How a schedule repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cadence {
    /// Every `minutes` of real time.
    Elapsed {
        /// Interval length.
        minutes: u32,
    },
    /// Every `days` days at a local time of day.
    Daily {
        /// Days between fires.
        days: u32,
        /// Local time of day.
        at: NaiveTime,
    },
}

impl Cadence {
    /// Reads a manifest's `every` and `at`. `None` when either is malformed
    /// (the manifest check normally prevents that).
    #[must_use]
    pub fn parse(every: &str, at: Option<&str>) -> Option<Self> {
        let (number, unit) = every.split_at(every.len().checked_sub(1)?);
        let n: u32 = number.parse().ok().filter(|n| *n > 0)?;
        let minutes = match unit {
            "m" => n,
            "h" => n.checked_mul(60)?,
            "d" => n.checked_mul(60 * 24)?,
            "w" => n.checked_mul(60 * 24 * 7)?,
            _ => return None,
        };
        match at {
            Some(text) => {
                let at = NaiveTime::parse_from_str(text, "%H:%M").ok()?;
                Some(Self::Daily {
                    days: (minutes / (60 * 24)).max(1),
                    at,
                })
            }
            None => Some(Self::Elapsed { minutes }),
        }
    }

    /// The first fire time after `now`, for a schedule just registered.
    #[must_use]
    pub fn first(self, tz: Tz, now: Timestamp) -> Timestamp {
        match self {
            Self::Elapsed { minutes } => now + Duration::minutes(i64::from(minutes)),
            Self::Daily { at, .. } => {
                let mut date = now.with_timezone(&tz).date_naive();
                loop {
                    let slot = local_at(tz, date, at);
                    if slot > now {
                        return slot;
                    }
                    date = date.succ_opt().unwrap_or(date);
                }
            }
        }
    }

    /// The first slot after `now` in the run that `slot` belongs to. A
    /// schedule that missed several slots while the server was down gets one
    /// fire, then continues from the next slot ahead (DECISIONS 134).
    #[must_use]
    pub fn after(self, tz: Tz, slot: Timestamp, now: Timestamp) -> Timestamp {
        match self {
            Self::Elapsed { minutes } => {
                let step = Duration::minutes(i64::from(minutes));
                let behind = (now - slot).num_seconds().max(0);
                let k = behind / step.num_seconds() + 1;
                slot + step * i32::try_from(k).unwrap_or(i32::MAX)
            }
            Self::Daily { days, at } => {
                let mut date = slot.with_timezone(&tz).date_naive();
                loop {
                    date = date
                        .checked_add_days(chrono::Days::new(u64::from(days)))
                        .unwrap_or(date);
                    let next = local_at(tz, date, at);
                    if next > now {
                        return next;
                    }
                }
            }
        }
    }
}

/// `date` at `time` in `tz`. In the hour that does not exist when the clocks
/// go forward, the same wall time an hour later; when it happens twice, the
/// first time.
fn local_at(tz: Tz, date: NaiveDate, time: NaiveTime) -> Timestamp {
    let naive = date.and_time(time);
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            tz.from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(
            || DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc).fixed_offset(),
            |t| t.fixed_offset(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NY: Tz = chrono_tz::America::New_York;

    fn t(s: &str) -> Timestamp {
        DateTime::parse_from_rfc3339(s).unwrap()
    }

    fn utc(ts: Timestamp) -> String {
        ts.with_timezone(&Utc).to_rfc3339()
    }

    #[test]
    fn parses_manifest_forms() {
        assert_eq!(
            Cadence::parse("30m", None),
            Some(Cadence::Elapsed { minutes: 30 })
        );
        assert_eq!(
            Cadence::parse("6h", None),
            Some(Cadence::Elapsed { minutes: 360 })
        );
        assert_eq!(
            Cadence::parse("2w", Some("07:00")),
            Some(Cadence::Daily {
                days: 14,
                at: NaiveTime::from_hms_opt(7, 0, 0).unwrap()
            })
        );
        assert_eq!(Cadence::parse("0d", None), None);
        assert_eq!(Cadence::parse("d", None), None);
        assert_eq!(Cadence::parse("1x", None), None);
        assert_eq!(Cadence::parse("1d", Some("7am")), None);
    }

    #[test]
    fn daily_keeps_local_time_across_spring_forward() {
        let c = Cadence::parse("1d", Some("07:00")).unwrap();
        // Saturday 2027-03-13 07:00 EST is 12:00Z; the clocks go forward on the 14th.
        let first = c.first(NY, t("2027-03-13T00:00:00Z"));
        assert_eq!(utc(first), "2027-03-13T12:00:00+00:00");
        let second = c.after(NY, first, first);
        assert_eq!(utc(second), "2027-03-14T11:00:00+00:00");
        let third = c.after(NY, second, second);
        assert_eq!(utc(third), "2027-03-15T11:00:00+00:00");
    }

    #[test]
    fn daily_keeps_local_time_across_fall_back() {
        let c = Cadence::parse("1d", Some("07:00")).unwrap();
        let first = c.first(NY, t("2027-11-06T00:00:00Z"));
        assert_eq!(utc(first), "2027-11-06T11:00:00+00:00");
        let second = c.after(NY, first, first);
        assert_eq!(utc(second), "2027-11-07T12:00:00+00:00");
    }

    #[test]
    fn time_in_the_skipped_hour_moves_an_hour_later() {
        let c = Cadence::parse("1d", Some("02:30")).unwrap();
        let first = c.first(NY, t("2027-03-14T00:00:00Z"));
        // 02:30 does not exist on 2027-03-14; 03:30 EDT is 07:30Z.
        assert_eq!(utc(first), "2027-03-14T07:30:00+00:00");
    }

    #[test]
    fn time_in_the_repeated_hour_uses_the_first() {
        let c = Cadence::parse("1d", Some("01:30")).unwrap();
        let first = c.first(NY, t("2027-11-07T00:00:00Z"));
        // 01:30 happens twice on 2027-11-07; the first is EDT, 05:30Z.
        assert_eq!(utc(first), "2027-11-07T05:30:00+00:00");
    }

    #[test]
    fn first_is_today_if_still_ahead_else_tomorrow() {
        let c = Cadence::parse("1d", Some("07:00")).unwrap();
        // 06:00 New York in winter is 11:00Z.
        assert_eq!(
            utc(c.first(NY, t("2027-01-10T11:00:00Z"))),
            "2027-01-10T12:00:00+00:00"
        );
        assert_eq!(
            utc(c.first(NY, t("2027-01-10T12:00:00Z"))),
            "2027-01-11T12:00:00+00:00"
        );
    }

    #[test]
    fn missed_slots_collapse_to_the_next_one_ahead() {
        let c = Cadence::parse("1d", Some("07:00")).unwrap();
        let slot = t("2027-01-10T12:00:00Z");
        let next = c.after(NY, slot, t("2027-01-14T20:00:00Z"));
        assert_eq!(utc(next), "2027-01-15T12:00:00+00:00");
        let weekly = Cadence::parse("1w", Some("07:00")).unwrap();
        let next = weekly.after(NY, slot, t("2027-01-14T20:00:00Z"));
        assert_eq!(utc(next), "2027-01-17T12:00:00+00:00");
    }

    #[test]
    fn elapsed_steps_from_the_slot_and_skips_missed_ones() {
        let c = Cadence::parse("30m", None).unwrap();
        let slot = t("2027-01-10T12:00:00Z");
        assert_eq!(utc(c.first(NY, slot)), "2027-01-10T12:30:00+00:00");
        assert_eq!(
            utc(c.after(NY, slot, t("2027-01-10T12:00:05Z"))),
            "2027-01-10T12:30:00+00:00"
        );
        assert_eq!(
            utc(c.after(NY, slot, t("2027-01-10T14:10:00Z"))),
            "2027-01-10T14:30:00+00:00"
        );
    }
}
