//! Events: the daily check (`schedule.event-planner.daily`, manifest
//! `[[schedules]]`) and `decide.result`.
//!
//! The daily check runs for the subject with viewer `system`, so it adds no
//! plans. It keeps checklist tasks in step, moves a birthday that has passed
//! on to next year, and announces each birthday that is inside its lead time
//! once.

use fa_plugin_sdk::prelude::*;

use crate::dates::{self, Date};
use crate::ideas;
use crate::model::{self, Kind, Plan};

pub const DAILY: &str = "schedule.event-planner.daily";
const RESULT: &str = "decide.result";

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        DAILY => daily(cx),
        RESULT => ideas::handle_result(event),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

fn daily(cx: &Ctx) -> Result<()> {
    let today = cx.today();
    let tasks = match tasks::list(&Filter::new().limit(model::QUERY_LIMIT)) {
        Ok(tasks) => Some(tasks),
        Err(e) => {
            log::warn(&format!("could not read tasks: {e}"));
            None
        }
    };
    for mut plan in model::plans()? {
        let mut changed = false;

        // 1. Keep the host's tasks in step with the checklist. An item whose
        //    task was ticked off on Home counts as done; a dated item whose
        //    task is missing gets it back.
        if let Some(tasks) = &tasks {
            changed |= sync_with_tasks(&mut plan, tasks, today);
        }

        // 2. A birthday that has passed is next year's birthday.
        if plan.kind == Kind::Birthday && plan.date.as_str() < today {
            roll_forward(&mut plan, today);
            changed = true;
        }

        // 3. Announce each birthday once.
        if plan.kind == Kind::Birthday
            && plan.notified_for.as_deref() != Some(plan.date.as_str())
            && let Some(payload) = birthday_payload(&plan, today)
        {
            match bus::publish(model::TOPIC_BIRTHDAY, &payload, DataClass::Personal) {
                Ok(_) => {
                    plan.notified_for = Some(plan.date.clone());
                    changed = true;
                }
                Err(e) => log::warn(&format!("could not publish {}: {e}", model::TOPIC_BIRTHDAY)),
            }
        }

        if changed {
            model::save_plan(&plan)?;
        }
    }
    Ok(())
}

/// The payload of `event.birthday.upcoming` when the birthday is inside its
/// lead time (today counts): the plan's own `p_` reference, never a name
/// (DECISIONS 463). `age_turning` is left out when no birth year is known.
pub fn birthday_payload(plan: &Plan, today: &str) -> Option<Value> {
    if plan.kind != Kind::Birthday || plan.person_ref.is_empty() {
        return None;
    }
    let days = plan.days_left(today)?;
    if !(0..=i64::from(plan.lead_days)).contains(&days) {
        return None;
    }
    let mut payload = json!({
        "person": plan.person_ref,
        "date": plan.date,
        "days_ahead": days,
        "plan": plan.id,
    });
    if let Some(age) = plan.age_turning() {
        payload["age_turning"] = json!(age);
    }
    Some(payload)
}

/// Marks items done whose task is done, and restores missing tasks.
/// Returns whether the plan changed.
fn sync_with_tasks(plan: &mut Plan, tasks: &[Value], today: &str) -> bool {
    let mut changed = false;
    let snapshot = plan.clone();
    for item in &mut plan.items {
        if item.done || item.due.is_none() {
            continue;
        }
        let source_ref = snapshot.item_ref(item);
        let found: Vec<&Value> = tasks
            .iter()
            .filter(|t| t["source_ref"] == source_ref.as_str())
            .collect();
        if found.iter().any(|t| t["state"] == "done") {
            item.done = true;
            item.done_on = Some(today.to_owned());
            changed = true;
        } else if found.is_empty() {
            model::sync_task(&snapshot, item);
        }
    }
    changed
}

/// Moves a birthday plan that has passed to its next date: the checklist
/// starts again, dated items move a year, and last year's ideas go.
fn roll_forward(plan: &mut Plan, today: &str) {
    let (Some(old), Some(now)) = (plan.date_parsed(), Date::parse(today)) else {
        return;
    };
    let Some(new) = dates::birthday_on_or_after(now, old.month, old.day) else {
        return;
    };
    let years = u32::try_from(new.year - old.year).unwrap_or(1).max(1);
    let before = plan.clone();
    for item in &mut plan.items {
        item.done = false;
        item.done_on = None;
        if let Some(due) = item.due.as_deref().and_then(Date::parse) {
            item.due = Some(due.add_months(12 * years).text());
        }
    }
    plan.date = new.text();
    for (old_item, item) in before.items.iter().zip(&plan.items) {
        if old_item.due.is_some() {
            model::remove_task(&before, old_item);
            model::sync_task(plan, item);
        }
    }
    if let Err(e) = store::delete(model::IDEAS, &plan.id) {
        log::warn(&format!("could not clear old ideas: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::sample;

    #[test]
    fn the_payload_is_inside_the_lead_time_only() {
        let p = sample();
        // 21 days before 3 March 2027 is 10 February.
        assert!(birthday_payload(&p, "2027-02-09").is_none());
        let on_the_day = birthday_payload(&p, "2027-02-10").unwrap();
        assert_eq!(on_the_day["days_ahead"], 21);
        assert_eq!(birthday_payload(&p, "2027-03-03").unwrap()["days_ahead"], 0);
        assert!(birthday_payload(&p, "2027-03-04").is_none());
    }

    #[test]
    fn the_payload_has_the_documented_keys_and_never_a_name() {
        let p = sample();
        let payload = birthday_payload(&p, "2027-02-20").unwrap();
        assert_eq!(
            payload,
            json!({
                "person": "p_1", "date": "2027-03-03", "age_turning": 11,
                "days_ahead": 11, "plan": "pl1",
            })
        );
        let text = payload.to_string().to_lowercase();
        assert!(!text.contains("maya"), "{text}");
        assert!(!text.contains(&p.who.to_lowercase()));
        // Not even when the title and the person are all names.
        let mut p = sample();
        p.title = "Grandpa Joe's 70th".into();
        p.who = "Joe Smith".into();
        let text = birthday_payload(&p, "2027-02-20")
            .unwrap()
            .to_string()
            .to_lowercase();
        for name in ["grandpa", "joe", "smith"] {
            assert!(!text.contains(name), "{text}");
        }
    }

    #[test]
    fn age_is_left_out_without_a_birth_year() {
        let mut p = sample();
        p.birth_year = None;
        let payload = birthday_payload(&p, "2027-02-20").unwrap();
        assert!(payload.get("age_turning").is_none());
    }

    #[test]
    fn a_trip_has_no_birthday_payload() {
        let mut p = sample();
        p.kind = Kind::Trip;
        assert!(birthday_payload(&p, "2027-02-20").is_none());
    }
}
