//! Events: the daily check (`schedule.career-skill-coach.daily`, manifest
//! `[[schedules]]`) and `decide.result`.
//!
//! The daily check runs for the subject with viewer `system`, so it adds no
//! plans. It keeps the practice tasks in step (a missing one comes back),
//! counts the streak from the tasks that were done (DECISIONS 243, 587),
//! reaches streak milestones, and asks the local model for one line of
//! encouragement when an adult's streak has changed.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Plan};
use crate::research;
use crate::streak;

pub const DAILY: &str = "schedule.career-skill-coach.daily";
const RESULT: &str = "decide.result";

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        DAILY => daily(cx),
        RESULT => research::handle_result(cx, event),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

fn daily(cx: &Ctx) -> Result<()> {
    let today = cx.today();
    let tasks = match model::all_tasks() {
        Ok(t) => t,
        Err(e) => {
            // Without the tasks a streak cannot be counted; keep what was.
            log::warn(&format!("could not read tasks: {e}"));
            return Ok(());
        }
    };
    for mut plan in model::plans()?.into_iter().filter(Plan::is_active) {
        if (1..=plan.practice.len())
            .any(|n| !streak::has_task(&tasks, &streak::source_ref(&plan.id, n)))
        {
            if let Err(e) = model::sync_tasks(&plan, today, &tasks) {
                log::warn(&format!("could not restore a task: {e}"));
            }
        }
        let before = (plan.streak_weeks, plan.best_streak, plan.milestones.clone());
        let reached = refresh(&mut plan, &tasks, today);
        announce(&mut plan, &reached, today);
        if plan.streak_weeks > 0 && plan.streak_weeks != plan.feedback_streak {
            research::request_feedback(cx, &mut plan);
            model::save_plan(&plan)?;
        } else if before != (plan.streak_weeks, plan.best_streak, plan.milestones.clone()) {
            model::save_plan(&plan)?;
        }
        end_if_complete(&plan);
    }
    Ok(())
}

/// Counts the streak from the tasks and returns the positions of the streak
/// milestones that the streak has now reached. Pure: nothing is written.
#[must_use]
pub fn refresh(plan: &mut Plan, tasks: &[Value], today: &str) -> Vec<usize> {
    let done = streak::done_weeks(tasks, &plan.id);
    plan.streak_weeks = streak::weeks_in_a_row(&done, today);
    plan.best_streak = plan.best_streak.max(plan.streak_weeks);
    plan.milestones
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m.kind == "streak" && m.reached_on.is_none() && plan.streak_weeks >= m.weeks
        })
        .map(|(i, _)| i)
        .collect()
}

/// Publishes each milestone in `reached`.
fn announce(plan: &mut Plan, reached: &[usize], today: &str) {
    for &i in reached {
        model::reach(plan, i, today);
    }
}

/// Counts the streak after a practice was reported, announces what it
/// reached and saves the plan.
pub fn refresh_and_announce(cx: &Ctx, plan: &mut Plan) -> Result<()> {
    match model::all_tasks() {
        Ok(tasks) => {
            let reached = refresh(plan, &tasks, cx.today());
            announce(plan, &reached, cx.today());
        }
        Err(e) => log::warn(&format!("could not read tasks: {e}")),
    }
    model::save_plan(plan)?;
    end_if_complete(plan);
    Ok(())
}

/// A plan with every milestone reached stops asking for practice.
pub fn end_if_complete(plan: &Plan) {
    if plan.is_active() {
        return;
    }
    for n in 1..=plan.practice.len() {
        model::remove_tasks(&streak::source_ref(&plan.id, n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, starter_milestones};
    use crate::skills;

    fn plan() -> Plan {
        Plan {
            id: "p1".into(),
            skill: "typing".into(),
            path: "child".into(),
            level: "new".into(),
            day: 5,
            practice: vec![Item {
                title: "Typing lesson".into(),
                minutes: 15,
            }],
            milestones: starter_milestones(skills::skill("typing").unwrap(), ""),
            ..Plan::default()
        }
    }

    fn done(due: &str) -> Value {
        json!({ "source_ref": "practice:p1:1", "state": "done", "due": due })
    }

    #[test]
    fn a_streak_counted_from_done_tasks_reaches_the_streak_milestones() {
        let mut p = plan();
        // One week (of 2027-01-11) is done; today is Wednesday the 13th.
        let tasks = vec![done("2027-01-16")];
        let reached = refresh(&mut p, &tasks, "2027-01-13");
        assert_eq!(p.streak_weeks, 1);
        assert!(reached.is_empty());

        // The next Saturday's task is done too: two weeks in a row.
        let tasks = vec![done("2027-01-09"), done("2027-01-16"), done("2027-01-23")];
        let reached = refresh(&mut p, &tasks, "2027-01-25");
        assert_eq!(p.streak_weeks, 3);
        // "Two weeks in a row" (the first milestone) is reached; the
        // four-week one and the manual ones are not.
        assert_eq!(reached, vec![0]);
        assert_eq!(p.best_streak, 3);
    }

    #[test]
    fn tasks_waiting_for_approval_or_open_adds_nothing_and_best_streak_is_kept() {
        let mut p = plan();
        p.best_streak = 5;
        let tasks = vec![
            json!({ "source_ref": "practice:p1:1", "state": "awaiting_approval", "due": "2027-01-09" }),
            json!({ "source_ref": "practice:p1:1", "state": "open", "due": "2027-01-16" }),
        ];
        let reached = refresh(&mut p, &tasks, "2027-01-13");
        assert_eq!((p.streak_weeks, p.best_streak), (0, 5));
        assert!(reached.is_empty());
    }

    #[test]
    fn a_reached_milestone_is_not_reached_again() {
        let mut p = plan();
        p.milestones[0].reached_on = Some("2027-01-20".into());
        let tasks = vec![done("2027-01-09"), done("2027-01-16")];
        assert!(refresh(&mut p, &tasks, "2027-01-18").is_empty());
    }
}
