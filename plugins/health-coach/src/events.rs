//! `handle_event`: the daily schedule and the answer to a wording request,
//! and the only place the payloads of published events are built.
//!
//! Events carry facts, never detail (DATA_FORMATS section 2; CLAUDE.md rule
//! 6): `health.checkin.missed` has an empty payload, and
//! `goal.milestone.reached` has the plugin and a generic title such as
//! "Habit streak: 30 days", never the habit, a measure or an amount.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Schedule};
use crate::{daily, wording};

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        model::TOPIC_DAILY => daily::run(cx),
        model::TOPIC_RESULT => wording::handle_result(cx, event),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

/// The payload of `health.checkin.missed`: nothing beyond the fact.
pub fn missed_payload() -> Value {
    json!({})
}

/// The payload of `goal.milestone.reached` for a streak of `n` days (a daily
/// habit) or weeks (a weekly one).
pub fn milestone_payload(schedule: Schedule, n: u32) -> Value {
    let unit = match schedule {
        Schedule::Daily => "days",
        Schedule::Weekly => "weeks",
    };
    json!({ "plugin": "health-coach", "title": format!("Habit streak: {n} {unit}") })
}

/// Publishes `health.checkin.missed` (class `personal`).
pub fn publish_missed() {
    if let Err(e) = bus::publish(
        model::TOPIC_MISSED,
        &missed_payload(),
        DataClass::Personal,
    ) {
        log::warn(&format!("could not publish an event: {e}"));
    }
}

/// Publishes `goal.milestone.reached` (class `personal`).
pub fn publish_milestone(schedule: Schedule, n: u32) {
    if let Err(e) = bus::publish(
        model::TOPIC_MILESTONE,
        &milestone_payload(schedule, n),
        DataClass::Personal,
    ) {
        log::warn(&format!("could not publish an event: {e}"));
    }
}
