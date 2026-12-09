//! Streaks, counted from the host's tasks.
//!
//! A plugin may not subscribe to `task.*` topics (DECISIONS 73), so it reads
//! `tasks.list` on its daily check, as DECISIONS 243 does for
//! `home-maintenance`. A week (Monday to Sunday) counts when at least one of
//! the plan's practice tasks that was due in it is `done`. A task waiting for
//! a guardian (`awaiting_approval`) does not count until they approve it.
//! The week of a task is the week of its `due`, so finishing last week's
//! task late still counts for last week.

use std::collections::BTreeSet;

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;

/// The `source_ref` prefix of one plan's practice tasks.
#[must_use]
pub fn prefix(plan_id: &str) -> String {
    format!("practice:{plan_id}:")
}

/// The `source_ref` of the `n`th (from 1) practice task of a plan.
#[must_use]
pub fn source_ref(plan_id: &str, n: usize) -> String {
    format!("practice:{plan_id}:{n}")
}

/// The Monday (as a day number) of the week a due date or timestamp is in.
#[must_use]
pub fn week_of(due: &str) -> Option<i64> {
    Date::parse(due.get(..10)?).map(Date::week_start)
}

fn rows<'a>(tasks: &'a [Value], plan_id: &str) -> impl Iterator<Item = &'a Value> {
    let prefix = prefix(plan_id);
    tasks.iter().filter(move |t| {
        t["source_ref"]
            .as_str()
            .is_some_and(|r| r.starts_with(&prefix))
    })
}

/// The weeks in which a practice task of the plan was done.
#[must_use]
pub fn done_weeks(tasks: &[Value], plan_id: &str) -> BTreeSet<i64> {
    rows(tasks, plan_id)
        .filter(|t| t["state"] == "done")
        .filter_map(|t| t["due"].as_str().and_then(week_of))
        .collect()
}

/// How many practice tasks of the plan wait for a guardian.
#[must_use]
pub fn awaiting(tasks: &[Value], plan_id: &str) -> usize {
    rows(tasks, plan_id)
        .filter(|t| t["state"] == "awaiting_approval")
        .count()
}

/// Whether the host has any task, open or done, for this `source_ref`.
#[must_use]
pub fn has_task(tasks: &[Value], source_ref: &str) -> bool {
    tasks.iter().any(|t| t["source_ref"] == source_ref)
}

/// Weeks in a row ending this week, or last week while this week is still
/// to be done (a week in progress never breaks a streak).
#[must_use]
pub fn weeks_in_a_row(done: &BTreeSet<i64>, today: &str) -> u32 {
    let Some(this) = Date::parse(today).map(Date::week_start) else {
        return 0;
    };
    let mut week = if done.contains(&this) { this } else { this - 7 };
    let mut count = 0;
    while done.contains(&week) {
        count += 1;
        week -= 7;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(r: &str, state: &str, due: &str) -> Value {
        json!({ "source_ref": r, "state": state, "due": due })
    }

    #[test]
    fn weeks_in_a_row_ends_this_week_or_last() {
        // 2027-01-04 is a Monday; weeks start 12-28, 01-04, 01-11, 01-18.
        let w = |d: &str| week_of(d).unwrap();
        let done: BTreeSet<i64> = [w("2026-12-28"), w("2027-01-04"), w("2027-01-11")].into();
        assert_eq!(weeks_in_a_row(&done, "2027-01-13"), 3);
        // This week not done yet: last week's run still stands.
        assert_eq!(weeks_in_a_row(&done, "2027-01-20"), 3);
        // A whole missed week breaks it.
        assert_eq!(weeks_in_a_row(&done, "2027-01-27"), 0);
        let gap: BTreeSet<i64> = [w("2026-12-28"), w("2027-01-11")].into();
        assert_eq!(weeks_in_a_row(&gap, "2027-01-13"), 1);
        assert_eq!(weeks_in_a_row(&BTreeSet::new(), "2027-01-13"), 0);
        assert_eq!(weeks_in_a_row(&done, "not a date"), 0);
    }

    #[test]
    fn only_done_tasks_of_this_plan_count_by_the_week_they_were_due() {
        let tasks = vec![
            task("practice:p1:1", "done", "2027-01-09"),
            task("practice:p1:2", "done", "2027-01-09T18:00:00-08:00"),
            task("practice:p1:1", "done", "2027-01-16"),
            task("practice:p1:1", "awaiting_approval", "2027-01-23"),
            task("practice:p1:1", "open", "2027-01-30"),
            task("practice:p2:1", "done", "2027-01-23"),
            task("other:p1:1", "done", "2027-01-23"),
            json!({ "source_ref": "practice:p1:1", "state": "done", "due": null }),
        ];
        let weeks = done_weeks(&tasks, "p1");
        assert_eq!(weeks.len(), 2);
        assert_eq!(weeks_in_a_row(&weeks, "2027-01-20"), 2);
        // The week of the 23rd is still waiting for a guardian.
        assert_eq!(awaiting(&tasks, "p1"), 1);
        assert_eq!(weeks_in_a_row(&weeks, "2027-01-25"), 0);
        assert!(has_task(&tasks, "practice:p1:2"));
        assert!(!has_task(&tasks, "practice:p1:3"));
        // Plan ids that share a prefix are not confused (`p1` and `p10`).
        assert!(done_weeks(&[task("practice:p10:1", "done", "2027-01-09")], "p1").is_empty());
    }
}
