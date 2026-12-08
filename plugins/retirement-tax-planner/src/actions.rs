//! `action`: the plugin's own actions, and the summary file actions it
//! delegates.
//!
//! After a summary file action saves a new version, `finance.plan.updated`
//! is published: the fact, class `personal`, an empty payload. No figure,
//! no version number, no date.

use fa_plugin_sdk::prelude::*;

use crate::pack::Pack;
use crate::{checklist, model, people};

/// The event announced when the plan's file changes.
pub const TOPIC_UPDATED: &str = "finance.plan.updated";

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    model::guard(cx)?;
    people::remember(cx)?;
    let sf = model::sf()?;

    // The summary file's own actions. A new version means the plan changed.
    let before = sf.list()?.len();
    if let Some(result) = sf.action(cx, name, payload)? {
        if sf.list()?.len() > before {
            announce_update();
        }
        return Ok(result);
    }

    match name {
        "set_label" => {
            let member = text(payload, "member")?;
            people::set_label(member, text(payload, "label")?)?;
            Ok(ui::done_then("Saved", "home", json!({})))
        }
        "remove_person" => {
            people::forget(text(payload, "member")?)?;
            Ok(ui::done_then("Taken out of the plan", "home", json!({})))
        }
        "sync_tasks" => {
            let assignee =
                people::assignee()?.ok_or_else(|| Error::invalid("nobody is in the plan yet"))?;
            let pack = Pack::load().ok();
            let made = checklist::sync(cx.today(), &assignee, pack.as_ref())?;
            let message = if made == 0 {
                "Your tasks are already up to date"
            } else {
                "Added to your tasks"
            };
            Ok(ui::done_then(message, "checklist", json!({})))
        }
        _ => Err(Error::invalid("unknown action")),
    }
}

fn text<'a>(payload: &'a Value, key: &str) -> Result<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("{key} is missing")))
}

/// Publishes the fact that the plan's file changed. A failure is logged and
/// does not undo the save.
fn announce_update() {
    if let Err(e) = bus::publish(TOPIC_UPDATED, &json!({}), DataClass::Personal) {
        log::warn(&format!("could not publish {TOPIC_UPDATED}: {e}"));
    }
}
