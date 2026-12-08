//! When a service is due: by time, by distance, or from a vehicle date.
//!
//! Pure arithmetic on [`Date`] and whole distances, so it is unit-tested on
//! the host. Nothing here reads a clock or a store.
//!
//! Distance is estimated, not measured. The plugin knows the first odometer
//! reading it was given and the latest one, so it uses the average distance
//! per day between them: `(latest - first) / days between them`. Integer
//! arithmetic only: days left = `remaining * span_days / total_distance`,
//! rounded down. Until the two readings are at least [`MIN_SPAN_DAYS`]
//! apart, the average is not trusted and a distance rule has no estimated
//! date (only its time rule, if it has one). A distance rule that is already
//! passed is due on the day of the latest reading.
//!
//! The estimate is anchored on the latest reading, so it does not move from
//! day to day; it moves only when the odometer or a service changes. That
//! keeps "due" events announced once per due date.

use crate::dates::Date;

/// Fewest days between the first and latest reading before the average is used.
pub const MIN_SPAN_DAYS: i64 = 14;

/// The odometer as the plugin knows it: the latest reading and the first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Odometer {
    /// Latest reading, in the vehicle's unit (km or miles).
    pub reading: i64,
    /// The day the latest reading was taken.
    pub read_on: Date,
    /// The first reading the plugin was given for the vehicle.
    pub first: i64,
    /// The day of the first reading.
    pub first_on: Date,
}

impl Odometer {
    /// Whole days from `remaining` distance, at the average rate between
    /// the first and latest readings. `None` while that average is not
    /// trusted (too few days, or no distance covered yet).
    pub fn days_for(&self, remaining: i64) -> Option<i64> {
        let total = self.reading - self.first;
        let span = self.first_on.days_until(self.read_on);
        if total <= 0 || span < MIN_SPAN_DAYS || remaining < 0 {
            return None;
        }
        remaining.checked_mul(span).map(|n| n / total)
    }

    /// The date a distance target (an odometer value) is reached.
    pub fn due_at(&self, target: i64) -> Option<Date> {
        let remaining = target - self.reading;
        if remaining <= 0 {
            return Some(self.read_on);
        }
        let days = u32::try_from(self.days_for(remaining)?).ok()?;
        Some(self.read_on.add_days(days))
    }
}

/// How a service's due date is worked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// Counted from when the service was last done (or added): by time, by
    /// distance, or by whichever comes first.
    Interval {
        base: Date,
        /// The odometer at `base`, needed for a distance rule.
        base_odo: Option<i64>,
        months: Option<u32>,
        distance: Option<i64>,
    },
    /// A fixed number of months after a vehicle date (battery installed,
    /// registration expiry). With `months` 0 the date is the due date.
    Anchored { anchor: Option<Date>, months: u32 },
}

/// The next due date, or `None` when it cannot be estimated yet.
pub fn next_due(basis: &Basis, odo: &Odometer) -> Option<Date> {
    match basis {
        Basis::Interval {
            base,
            base_odo,
            months,
            distance,
        } => {
            let by_time = months.map(|m| base.add_months(m));
            let by_distance = match (distance, base_odo) {
                (Some(d), Some(b)) => odo.due_at(b + d),
                _ => None,
            };
            [by_time, by_distance].into_iter().flatten().min()
        }
        Basis::Anchored { anchor, months } => anchor.map(|a| a.add_months(*months)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    /// 40 000 at 2027-01-04, 47 000 at 2027-04-04 (90 days): 77.8 per day.
    fn odo() -> Odometer {
        Odometer {
            reading: 47_000,
            read_on: d("2027-04-04"),
            first: 40_000,
            first_on: d("2027-01-04"),
        }
    }

    #[test]
    fn average_is_used_only_after_enough_days() {
        let short = Odometer {
            reading: 41_000,
            read_on: d("2027-01-10"),
            first: 40_000,
            first_on: d("2027-01-04"),
        };
        assert_eq!(short.days_for(1_000), None);
        assert_eq!(odo().days_for(1_000), Some(12)); // 1000 * 90 / 7000
    }

    #[test]
    fn no_distance_moved_means_no_estimate() {
        let still = Odometer {
            reading: 40_000,
            read_on: d("2027-04-04"),
            first: 40_000,
            first_on: d("2027-01-04"),
        };
        assert_eq!(still.days_for(100), None);
        // Still a passed target is known without a rate.
        assert_eq!(still.due_at(39_000), Some(d("2027-04-04")));
    }

    #[test]
    fn distance_estimate_is_anchored_on_the_reading() {
        // Target 48 000: 1 000 km left, about 12 days after 4 April.
        assert_eq!(odo().due_at(48_000), Some(d("2027-04-16")));
        // Already past the target: due on the reading day.
        assert_eq!(odo().due_at(46_000), Some(d("2027-04-04")));
    }

    #[test]
    fn interval_takes_whichever_comes_first() {
        let base = d("2027-01-04");
        let both = Basis::Interval {
            base,
            base_odo: Some(40_000),
            months: Some(12),
            distance: Some(8_000),
        };
        // Distance 48 000 comes before the yearly date.
        assert_eq!(next_due(&both, &odo()), Some(d("2027-04-16")));

        let time_only = Basis::Interval {
            base,
            base_odo: None,
            months: Some(6),
            distance: None,
        };
        assert_eq!(next_due(&time_only, &odo()), Some(d("2027-07-04")));

        let distance_only_unknown = Basis::Interval {
            base,
            base_odo: None,
            months: None,
            distance: Some(8_000),
        };
        assert_eq!(next_due(&distance_only_unknown, &odo()), None);
    }

    #[test]
    fn anchored_dates_add_months() {
        let battery = Basis::Anchored {
            anchor: Some(d("2025-03-01")),
            months: 48,
        };
        assert_eq!(next_due(&battery, &odo()), Some(d("2029-03-01")));
        let registration = Basis::Anchored {
            anchor: Some(d("2027-08-31")),
            months: 0,
        };
        assert_eq!(next_due(&registration, &odo()), Some(d("2027-08-31")));
        let missing = Basis::Anchored {
            anchor: None,
            months: 0,
        };
        assert_eq!(next_due(&missing, &odo()), None);
    }
}
