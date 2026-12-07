//! The daily check, run when the core's `schedule.home-maintenance.daily`
//! event arrives (manifest `[[schedules]]`). It runs for the household with
//! viewer `system`, so it adds no jobs: it only keeps the tasks in step and
//! announces what has come due.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Job};
use crate::pack::Pack;

pub const DAILY: &str = "schedule.home-maintenance.daily";

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        DAILY => daily(cx),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

fn daily(cx: &Ctx) -> Result<()> {
    let today = cx.today();
    let pack = Pack::load()?;
    let items = model::items()?;
    let name_of = |id: &str| {
        items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.name.clone())
            .unwrap_or_default()
    };
    let mut jobs = model::jobs()?;

    // 1. Keep the host's tasks in step with the jobs. A task ticked off on
    //    Home counts as done; a job whose task is missing gets it back.
    match tasks::list(&Filter::new().limit(model::QUERY_LIMIT)) {
        Ok(tasks) => {
            for job in &mut jobs {
                if was_ticked(&tasks, job) {
                    model::complete(today, &pack, job, &name_of(&job.item), "", "tasks")?;
                } else if !has_task(&tasks, job) {
                    model::sync_task(job, &name_of(&job.item));
                }
            }
        }
        Err(e) => log::warn(&format!("could not read tasks: {e}")),
    }

    // 2. Announce each due date once.
    for job in &mut jobs {
        if job.next_due.as_str() <= today && job.notified_due.as_deref() != Some(&job.next_due) {
            announce_due(job, &name_of(&job.item));
            job.notified_due = Some(job.next_due.clone());
            model::save_job(job)?;
        }
    }
    Ok(())
}

/// Publishes `home.task.due`: the item, the task and the date. Reminders
/// to people come from the task itself, so nothing is sent from here.
fn announce_due(job: &Job, item_name: &str) {
    let payload = json!({ "item": item_name, "task": job.title, "due": job.next_due });
    if let Err(e) = bus::publish(model::TOPIC_DUE, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {}: {e}", model::TOPIC_DUE));
    }
}

/// Whether the task for the job's current due date has been ticked off
/// (on Home or the calendar) since the plugin last moved the date.
fn was_ticked(tasks: &[Value], job: &Job) -> bool {
    let source_ref = job.source_ref();
    tasks.iter().any(|t| {
        t["source_ref"] == source_ref.as_str()
            && t["state"] == "done"
            && t["due"] == job.next_due.as_str()
    })
}

/// Whether the host has any task (open or done) for the job.
fn has_task(tasks: &[Value], job: &Job) -> bool {
    let source_ref = job.source_ref();
    tasks.iter().any(|t| t["source_ref"] == source_ref.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Schedule, Unit};

    fn job() -> Job {
        Job {
            id: "j1".into(),
            item: "i1".into(),
            title: "Clean filter".into(),
            schedule: Schedule::Every {
                count: 1,
                unit: Unit::Months,
            },
            next_due: "2027-02-01".into(),
            last_done: None,
            assignee: "m_parent1".into(),
            notified_due: None,
        }
    }

    #[test]
    fn a_done_task_for_the_current_due_date_counts_as_ticked() {
        let done = json!({ "source_ref": "job:j1", "state": "done", "due": "2027-02-01" });
        let open = json!({ "source_ref": "job:j1", "state": "open", "due": "2027-03-01" });
        let other = json!({ "source_ref": "job:j2", "state": "done", "due": "2027-02-01" });
        assert!(was_ticked(&[done.clone(), open.clone()], &job()));
        assert!(!was_ticked(&[open.clone(), other.clone()], &job()));
        assert!(has_task(&[open], &job()));
        assert!(!has_task(&[other], &job()));
    }
}
