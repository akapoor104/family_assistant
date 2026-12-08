//! Streaks and weekly progress. Pure functions of a habit, its check-ins and
//! today's day number, so they are unit-tested without a host.

use std::collections::BTreeSet;

use crate::dates::{day_of, week_of};
use crate::model::{Checkin, Habit, Schedule};

/// How a habit stands today.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Days (daily habit) or weeks (weekly habit) in a row.
    pub streak: u32,
    pub done_today: bool,
    /// Days this week that count.
    pub week_done: u32,
    /// Days this week that are asked for (7 for a daily habit).
    pub week_goal: u32,
}

/// The days (as day numbers) on which the habit's amount was reached.
pub fn met_days(h: &Habit, checkins: &[Checkin]) -> BTreeSet<i64> {
    checkins
        .iter()
        .filter(|c| c.habit == h.id && c.amount + 1e-9 >= h.target)
        .filter_map(|c| day_of(&c.date))
        .collect()
}

/// Any check-in at all, met or not, as day numbers.
pub fn any_days(checkins: &[Checkin]) -> BTreeSet<i64> {
    checkins
        .iter()
        .filter(|c| c.amount > 0.0)
        .filter_map(|c| day_of(&c.date))
        .collect()
}

pub fn compute(h: &Habit, met: &BTreeSet<i64>, today: i64) -> Stats {
    let week = week_of(today);
    let week_done = u32::try_from(met.iter().filter(|d| week_of(**d) == week).count()).unwrap_or(0);
    let done_today = met.contains(&today);
    let (streak, week_goal) = match h.schedule {
        Schedule::Daily => {
            let mut day = if done_today { today } else { today - 1 };
            let mut n = 0;
            while met.contains(&day) {
                n += 1;
                day -= 1;
            }
            (n, 7)
        }
        Schedule::Weekly => {
            let need = u32::from(h.per_week);
            let weeks_met = |w: i64| {
                u32::try_from(met.iter().filter(|d| week_of(**d) == w).count()).unwrap_or(0) >= need
            };
            let mut w = if weeks_met(week) { week } else { week - 1 };
            let mut n = 0;
            while weeks_met(w) {
                n += 1;
                w -= 1;
            }
            (n, need)
        }
    };
    Stats {
        streak,
        done_today,
        week_done,
        week_goal,
    }
}

/// The word for a streak's unit.
pub fn streak_unit(h: &Habit, n: u32) -> &'static str {
    match (h.schedule, n == 1) {
        (Schedule::Daily, true) => "day",
        (Schedule::Daily, false) => "days",
        (Schedule::Weekly, true) => "week",
        (Schedule::Weekly, false) => "weeks",
    }
}

/// Streak lengths announced as milestones: days for a daily habit, weeks for
/// a weekly one.
pub fn milestones(s: Schedule) -> &'static [u32] {
    match s {
        Schedule::Daily => &[7, 30, 100],
        Schedule::Weekly => &[4, 12, 26],
    }
}

/// The largest milestone `streak` has reached.
pub fn milestone_reached(s: Schedule, streak: u32) -> u32 {
    milestones(s)
        .iter()
        .copied()
        .filter(|m| streak >= *m)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn habit(schedule: Schedule, per_week: u8) -> Habit {
        Habit {
            id: "hb1".into(),
            kind: Kind::Walking,
            name: String::new(),
            target: 20.0,
            schedule,
            per_week,
            created: "2027-01-01".into(),
            milestone: 0,
            pending: None,
            wording: None,
            asked_day: String::new(),
        }
    }

    fn days(list: &[&str]) -> BTreeSet<i64> {
        list.iter().map(|d| day_of(d).unwrap()).collect()
    }

    #[test]
    fn a_daily_streak_counts_back_from_today_or_yesterday() {
        let h = habit(Schedule::Daily, 7);
        let today = day_of("2027-01-06").unwrap();
        let met = days(&["2027-01-03", "2027-01-04", "2027-01-05"]);
        let s = compute(&h, &met, today);
        assert_eq!((s.streak, s.done_today), (3, false));
        let met = days(&["2027-01-03", "2027-01-04", "2027-01-05", "2027-01-06"]);
        let s = compute(&h, &met, today);
        assert_eq!((s.streak, s.done_today), (4, true));
        // A gap breaks it.
        let met = days(&["2027-01-02", "2027-01-04", "2027-01-05"]);
        assert_eq!(compute(&h, &met, today).streak, 2);
        // Nothing yesterday or today: no streak.
        let met = days(&["2027-01-01", "2027-01-02"]);
        assert_eq!(compute(&h, &met, today).streak, 0);
    }

    #[test]
    fn a_weekly_streak_counts_whole_weeks_that_reached_the_goal() {
        let h = habit(Schedule::Weekly, 2);
        // 2027-01-04 is a Monday. Weeks: 28 Dec-3 Jan, 4-10 Jan, 11-17 Jan.
        let met = days(&[
            "2026-12-29",
            "2026-12-31",
            "2027-01-05",
            "2027-01-07",
            "2027-01-12",
        ]);
        let today = day_of("2027-01-13").unwrap();
        let s = compute(&h, &met, today);
        // This week has 1 of 2 so far; the two weeks before it count.
        assert_eq!((s.streak, s.week_done, s.week_goal), (2, 1, 2));
        let met = days(&["2027-01-12", "2027-01-13"]);
        assert_eq!(compute(&h, &met, today).streak, 1);
    }

    #[test]
    fn only_amounts_that_reach_the_target_count() {
        let h = habit(Schedule::Daily, 7);
        let c = |date: &str, amount: f64| Checkin {
            habit: "hb1".into(),
            date: date.into(),
            amount,
        };
        let met = met_days(&h, &[c("2027-01-04", 19.0), c("2027-01-05", 20.0)]);
        assert_eq!(met, days(&["2027-01-05"]));
        let other = Checkin {
            habit: "hb2".into(),
            date: "2027-01-06".into(),
            amount: 99.0,
        };
        assert!(met_days(&h, &[other]).is_empty());
    }

    #[test]
    fn milestones_are_the_largest_reached() {
        assert_eq!(milestone_reached(Schedule::Daily, 6), 0);
        assert_eq!(milestone_reached(Schedule::Daily, 7), 7);
        assert_eq!(milestone_reached(Schedule::Daily, 45), 30);
        assert_eq!(milestone_reached(Schedule::Weekly, 4), 4);
    }
}
