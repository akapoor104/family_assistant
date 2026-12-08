//! The daily check, run when the core's `schedule.car-care.daily` event
//! arrives (manifest `[[schedules]]`). It runs for every household with
//! viewer `system`, so it adds no services: it keeps the due dates and the
//! tasks in step, does what a ticked-off task means, and announces what has
//! come due.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Service, Vehicle};

pub const DAILY: &str = "schedule.car-care.daily";

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        DAILY => daily(cx),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

fn daily(cx: &Ctx) -> Result<()> {
    let today = cx.today();
    if Date::parse(today).is_none() {
        return Err(Error::failed("today is malformed"));
    }
    // One read of the host's tasks for everything. If it fails, the check
    // still refreshes dates and announces; the tasks are tried again tomorrow.
    let ticked = match tasks::list(&Filter::new().limit(model::QUERY_LIMIT)) {
        Ok(list) => Some(list),
        Err(e) => {
            log::warn(&format!("could not read tasks: {e}"));
            None
        }
    };
    let services = model::services()?;

    for mut vehicle in model::vehicles()? {
        let mut mine: Vec<Service> = services
            .iter()
            .filter(|s| s.vehicle == vehicle.id)
            .cloned()
            .collect();

        // 1. A task ticked off on Home counts as done (except a registration,
        //    whose new expiry date only the person can give).
        if let Some(list) = &ticked {
            for service in &mut mine {
                if !service.needs_new_date() && was_ticked(list, service) {
                    model::complete(today, &mut vehicle, service, None, "", "tasks")?;
                }
            }
        }

        // 2. Keep due dates and tasks in step. A missing task is put back.
        for service in &mut mine {
            let due = service.computed_due(&vehicle);
            if due != service.next_due {
                service.next_due = due;
                service.notified_due = None;
                model::save_service(service)?;
                model::sync_task(service, &vehicle.name);
            } else if ticked.as_ref().is_some_and(|list| !has_task(list, service)) {
                model::sync_task(service, &vehicle.name);
            }
        }

        // 3. Announce each due date once.
        for service in &mut mine {
            announce(today, &vehicle, service)?;
        }
    }
    Ok(())
}

/// Publishes `vehicle.service.due` (and `purchase.planned` for a part) once
/// per due date, once it has come. Ids and service keys only: no names.
fn announce(today: &str, vehicle: &Vehicle, service: &mut Service) -> Result<()> {
    let Some(due) = service.next_due.clone() else {
        return Ok(());
    };
    if due.as_str() > today || service.notified_due.as_deref() == Some(due.as_str()) {
        return Ok(());
    }
    let payload = json!({ "vehicle": vehicle.id, "service": service.key, "due": due });
    if let Err(e) = bus::publish(model::TOPIC_DUE, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {}: {e}", model::TOPIC_DUE));
    }
    if let Some(part) = &service.part {
        let payload = json!({
            "vehicle": vehicle.id,
            "item": part.item,
            "category": part.category,
            "needed_by": due,
        });
        if let Err(e) = bus::publish(model::TOPIC_PURCHASE, &payload, DataClass::Personal) {
            log::warn(&format!("could not publish {}: {e}", model::TOPIC_PURCHASE));
        }
    }
    service.notified_due = Some(due);
    model::save_service(service)
}

/// Whether the service's task for its current due date has been ticked off
/// (on Home or the calendar) since the plugin last moved the date.
fn was_ticked(tasks: &[Value], service: &Service) -> bool {
    let source_ref = service.source_ref();
    tasks.iter().any(|t| {
        t["source_ref"] == source_ref.as_str()
            && t["state"] == "done"
            && service
                .next_due
                .as_deref()
                .is_some_and(|due| t["due"] == due)
    })
}

/// Whether the host has any task (open or done) for the service.
fn has_task(tasks: &[Value], service: &Service) -> bool {
    let source_ref = service.source_ref();
    tasks.iter().any(|t| t["source_ref"] == source_ref.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> Service {
        Service {
            id: "s1".into(),
            vehicle: "v1".into(),
            key: "oil_change".into(),
            title: "Change the engine oil and filter".into(),
            months: Some(6),
            distance: None,
            anchor: None,
            part: None,
            base_date: "2027-01-04".into(),
            base_odo: None,
            last_done: None,
            next_due: Some("2027-07-04".into()),
            notified_due: None,
            assignee: "m_parent1".into(),
        }
    }

    #[test]
    fn a_done_task_for_the_current_due_date_counts_as_ticked() {
        let s = service();
        let done = json!({ "source_ref": "service:s1", "state": "done", "due": "2027-07-04" });
        let open = json!({ "source_ref": "service:s1", "state": "open", "due": "2027-08-04" });
        let other = json!({ "source_ref": "service:s2", "state": "done", "due": "2027-07-04" });
        assert!(was_ticked(&[done.clone(), open.clone()], &s));
        assert!(!was_ticked(&[open.clone(), other.clone()], &s));
        assert!(has_task(&[open], &s));
        assert!(!has_task(&[other], &s));
    }

    #[test]
    fn a_service_with_no_estimate_is_never_ticked() {
        let mut s = service();
        s.next_due = None;
        let done = json!({ "source_ref": "service:s1", "state": "done", "due": "2027-07-04" });
        assert!(!was_ticked(&[done], &s));
    }
}
