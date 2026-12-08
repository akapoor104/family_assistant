//! The daily schedule (07:00): the day's check-in task, a missed check-in,
//! and streak bookkeeping.
//!
//! The decisions are made by [`plan`], a pure function of the member's
//! settings, habits and check-ins, so they are unit-tested without a host;
//! [`run`] reads the data, applies the plan and writes what it says.
//!
//! * A **task** "Health check-in" is made for today, `sensitive`, with a
//!   generic title that is also its `public_title`. Old days' tasks are
//!   removed so they do not pile up.
//! * `health.checkin.missed` is published once per lapse, when the member has
//!   asked for it and there has been no check-in at all for that many full
//!   days. Its payload is empty.
//! * A habit whose streak broke may announce its next milestone again.
//!
//! A schedule that fires late or twice finds the same answers: the task is
//! upserted by `source_ref`, and a lapse is remembered by the day of the last
//! activity.

use fa_plugin_sdk::prelude::*;

use crate::dates::{day_of, text_of};
use crate::events;
use crate::model::{self, Checkin, Habit, Settings, offset_of};
use crate::stats;

/// What to do today.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Today's task, if one is wanted.
    pub task: Option<Value>,
    /// Publish `health.checkin.missed`, and remember this day as the
    /// lapse's start.
    pub missed: Option<String>,
    /// Habits whose milestone announcement is cleared (the streak broke).
    pub reset: Vec<String>,
}

/// The day of the latest check-in or, before any, the day the oldest habit
/// began.
pub fn last_activity(habits: &[Habit], checkins: &[Checkin]) -> Option<i64> {
    let latest = stats::any_days(checkins).into_iter().next_back();
    let began = habits.iter().filter_map(|h| day_of(&h.created)).min();
    latest.max(began)
}

/// `checkin_time` is the member's preferred `HH:MM`, if the health file has
/// one; `now` is `ctx.now`.
pub fn plan(
    now: &str,
    settings: &Settings,
    habits: &[Habit],
    checkins: &[Checkin],
    missed_for: &str,
    checkin_time: Option<&str>,
) -> Plan {
    let today_text = now.get(..10).unwrap_or(now);
    let Some(today) = day_of(today_text) else {
        return Plan {
            task: None,
            missed: None,
            reset: Vec::new(),
        };
    };
    if habits.is_empty() {
        return Plan {
            task: None,
            missed: None,
            reset: Vec::new(),
        };
    }
    let any_today = stats::any_days(checkins).contains(&today);

    let task = (settings.reminders && !any_today).then(|| {
        let due = match checkin_time.filter(|t| valid_time(t)) {
            Some(t) => format!("{today_text}T{t}:00{}", offset_of(now)),
            None => today_text.to_owned(),
        };
        model::checkin_task(today_text, &due)
    });

    let missed = last_activity(habits, checkins).and_then(|last| {
        let full_days_missed = today - last - 1;
        let lapse = text_of(last);
        (settings.missed_after > 0
            && full_days_missed >= i64::from(settings.missed_after)
            && missed_for != lapse)
            .then_some(lapse)
    });

    let reset = habits
        .iter()
        .filter(|h| h.milestone > 0)
        .filter(|h| {
            let met = stats::met_days(h, checkins);
            stats::compute(h, &met, today).streak < h.milestone
        })
        .map(|h| h.id.clone())
        .collect();

    Plan {
        task,
        missed,
        reset,
    }
}

fn valid_time(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && t[..2].parse::<u8>().is_ok_and(|h| h < 24)
        && t[3..].parse::<u8>().is_ok_and(|m| m < 60)
}

pub fn run(cx: &Ctx) -> Result<()> {
    let settings = model::settings()?;
    let habits = model::habits()?;
    let checkins = model::all_checkins()?;
    let time = crate::sf()
        .latest_health()?
        .and_then(|s| s.file.data.preferences)
        .and_then(|p| p.checkin_time);
    let p = plan(
        &cx.now,
        &settings,
        &habits,
        &checkins,
        &model::missed_for()?,
        time.as_deref(),
    );

    // Yesterday's and older reminders go; today's is made or updated.
    let keep = model::task_ref(cx.today());
    if let Ok(found) = tasks::list(&Filter::new().limit(200)) {
        for t in found {
            let stale = t["source_ref"]
                .as_str()
                .is_some_and(|r| r.starts_with("checkin:") && r != keep);
            if let (true, Some(id)) = (stale, t["id"].as_str())
                && let Err(e) = tasks::remove(id)
            {
                log::warn(&format!("could not remove a task: {e}"));
            }
        }
    }
    if let Some(task) = &p.task {
        model::sync_task(task);
    }
    if let Some(lapse) = &p.missed {
        events::publish_missed();
        model::save_missed_for(lapse)?;
    }
    for id in &p.reset {
        if let Some(mut h) = model::habit(id)? {
            h.milestone = 0;
            model::save_habit(&h)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Schedule};

    fn habit(created: &str, milestone: u32) -> Habit {
        Habit {
            id: "hb1".into(),
            kind: Kind::Walking,
            name: String::new(),
            target: 20.0,
            schedule: Schedule::Daily,
            per_week: 7,
            created: created.into(),
            milestone,
            pending: None,
            wording: None,
            asked_day: String::new(),
        }
    }

    fn checkin(date: &str) -> Checkin {
        Checkin {
            habit: "hb1".into(),
            date: date.into(),
            amount: 20.0,
        }
    }

    fn settings(missed_after: u8) -> Settings {
        Settings {
            missed_after,
            ..Settings::default()
        }
    }

    const NOW: &str = "2027-01-04T07:00:00-08:00";

    #[test]
    fn no_habits_no_task() {
        let p = plan(NOW, &settings(1), &[], &[], "", None);
        assert_eq!(p.task, None);
        assert_eq!(p.missed, None);
    }

    #[test]
    fn the_task_title_is_generic_and_sensitive() {
        let p = plan(NOW, &settings(0), &[habit("2027-01-01", 0)], &[], "", None);
        let t = p.task.unwrap();
        assert_eq!(t["title"], "Health check-in");
        assert_eq!(t["public_title"], "Health check-in");
        assert_eq!(t["data_class"], "sensitive");
        assert_eq!(t["source_ref"], "checkin:2027-01-04");
        assert_eq!(t["due"], "2027-01-04");
    }

    #[test]
    fn the_preferred_time_becomes_the_due_time() {
        let p = plan(
            NOW,
            &settings(0),
            &[habit("2027-01-01", 0)],
            &[],
            "",
            Some("09:00"),
        );
        assert_eq!(p.task.unwrap()["due"], "2027-01-04T09:00:00-08:00");
        let p = plan(
            NOW,
            &settings(0),
            &[habit("2027-01-01", 0)],
            &[],
            "",
            Some("99:00"),
        );
        assert_eq!(p.task.unwrap()["due"], "2027-01-04");
    }

    #[test]
    fn no_task_when_reminders_are_off_or_today_is_done() {
        let h = [habit("2027-01-01", 0)];
        let off = Settings {
            reminders: false,
            ..Settings::default()
        };
        assert_eq!(plan(NOW, &off, &h, &[], "", None).task, None);
        let done = [checkin("2027-01-04")];
        assert_eq!(plan(NOW, &settings(0), &h, &done, "", None).task, None);
    }

    #[test]
    fn a_lapse_is_reported_once_when_the_member_asked_for_it() {
        let h = [habit("2026-12-20", 0)];
        // Last activity 1 January; 2 and 3 January were missed.
        let c = [checkin("2027-01-01")];
        assert_eq!(plan(NOW, &settings(0), &h, &c, "", None).missed, None);
        assert_eq!(plan(NOW, &settings(3), &h, &c, "", None).missed, None);
        let p = plan(NOW, &settings(2), &h, &c, "", None);
        assert_eq!(p.missed.as_deref(), Some("2027-01-01"));
        // Remembered: the same lapse is not reported again.
        assert_eq!(
            plan(NOW, &settings(2), &h, &c, "2027-01-01", None).missed,
            None
        );
        // A new check-in starts a new lapse later.
        let c = [checkin("2027-01-01"), checkin("2027-01-02")];
        assert_eq!(
            plan(NOW, &settings(2), &h, &c, "2027-01-01", None).missed,
            None
        );
    }

    #[test]
    fn a_new_habit_has_not_missed_anything_yet() {
        let h = [habit("2027-01-03", 0)];
        assert_eq!(plan(NOW, &settings(1), &h, &[], "", None).missed, None);
        let h = [habit("2027-01-01", 0)];
        assert_eq!(
            plan(NOW, &settings(1), &h, &[], "", None).missed.as_deref(),
            Some("2027-01-01")
        );
    }

    #[test]
    fn a_broken_streak_clears_the_announced_milestone() {
        let h = [habit("2026-12-01", 7)];
        let p = plan(NOW, &settings(0), &h, &[checkin("2027-01-01")], "", None);
        assert_eq!(p.reset, vec!["hb1".to_owned()]);
    }
}
