//! Actions: what happens when a member submits a form or presses a button.
//!
//! Every action validates its input first (lengths, ids, dates, intervals),
//! then writes records with a data class through `model`. Consent is not
//! checked here: the server decides who may call an action (CLAUDE.md
//! rule 4).

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Schedule, Unit};
use crate::pack::Pack;

/// Longest item name, in characters.
pub const MAX_NAME_CHARS: usize = 60;
/// Longest job title, in characters.
pub const MAX_TITLE_CHARS: usize = 100;
/// Longest note on a completed job, in characters.
const MAX_NOTE_CHARS: usize = 200;
/// Most items a household keeps.
const MAX_ITEMS: usize = 100;
/// Most jobs on one item.
const MAX_JOBS_PER_ITEM: usize = 30;
/// Longest interval: ten years.
const MAX_MONTHS: u32 = 120;
const MAX_WEEKS: u32 = 520;

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    match name {
        "add_item" => add_item(cx, payload),
        "add_job" => add_job(cx, payload),
        "mark_done" => mark_done(cx, payload),
        "remove_job" => remove_job(payload),
        "remove_item" => remove_item(payload),
        "add_reminder" => add_reminder(cx, payload),
        _ => Err(Error::invalid("unknown action")),
    }
}

// ----- input checks ---------------------------------------------------------

/// A record id from a payload or view params: letters, digits and `_`.
pub fn id_field<'a>(payload: &'a Value, key: &str) -> Result<&'a str> {
    let id = payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("{key} is required")))?;
    check_id(id)?;
    Ok(id)
}

/// Rejects an id that could not be one of ours.
pub fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::invalid("id is malformed"));
    }
    Ok(())
}

/// A trimmed text field, `""` when absent. Too long is an error.
fn text<'a>(payload: &'a Value, key: &str, max_chars: usize) -> Result<&'a str> {
    let value = payload
        .get(key)
        .and_then(Value::as_str)
        .map_or("", str::trim);
    if value.chars().count() > max_chars {
        return Err(Error::invalid(format!("{key} is too long")));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::invalid(format!("{key} has control characters")));
    }
    Ok(value)
}

/// A whole number sent as a number or as text.
fn whole(payload: &Value, key: &str) -> Option<u32> {
    match payload.get(key)? {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The member the new task goes to: whoever is acting. A schedule or event
/// has no member, and never adds jobs.
fn assignee(cx: &Ctx) -> Result<&str> {
    if cx.is_system() {
        return Err(Error::invalid("a member must do this"));
    }
    Ok(&cx.viewer)
}

// ----- actions --------------------------------------------------------------

fn add_item(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let pack = Pack::load()?;
    let kind = match text(payload, "kind", 64)? {
        "" => "custom",
        k => k,
    };
    let preset = match kind {
        "custom" => None,
        key => Some(
            pack.preset(key)
                .ok_or_else(|| Error::invalid("unknown kind"))?,
        ),
    };
    let name = match (text(payload, "name", MAX_NAME_CHARS)?, preset) {
        ("", Some(p)) => p.name.as_str(),
        ("", None) => return Err(Error::invalid("name is required")),
        (n, _) => n,
    };
    if model::items()?.len() >= MAX_ITEMS {
        return Err(Error::invalid("too many items"));
    }
    let today = Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))?;

    let item = model::add_item(name, kind, cx.today())?;
    for task in preset.map(|p| p.tasks.as_slice()).unwrap_or_default() {
        let first = task
            .schedule
            .first_due(today, &pack)
            .ok_or_else(|| Error::failed("the data pack has a bad schedule"))?;
        model::add_job(&item, &task.title, task.schedule.clone(), &first, who)?;
    }
    Ok(ui::done_then("Added", "item", json!({ "id": item.id })))
}

fn add_job(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let pack = Pack::load()?;
    let item_id = id_field(payload, "item")?;
    let item = model::item(item_id)?.ok_or_else(|| Error::invalid("no such item"))?;
    let title = text(payload, "title", MAX_TITLE_CHARS)?;
    if title.is_empty() {
        return Err(Error::invalid("title is required"));
    }
    if model::job_count(item_id)? >= MAX_JOBS_PER_ITEM {
        return Err(Error::invalid("too many jobs on this item"));
    }

    let schedule = match text(payload, "season", 32)? {
        "" | "none" => {
            let count =
                whole(payload, "count").ok_or_else(|| Error::invalid("count is required"))?;
            let unit = match text(payload, "unit", 16)? {
                "weeks" => Unit::Weeks,
                "months" | "" => Unit::Months,
                _ => return Err(Error::invalid("unit must be weeks or months")),
            };
            let max = if unit == Unit::Weeks {
                MAX_WEEKS
            } else {
                MAX_MONTHS
            };
            if !(1..=max).contains(&count) {
                return Err(Error::invalid("the interval is out of range"));
            }
            Schedule::Every { count, unit }
        }
        season => {
            if pack.season_start(season).is_none() {
                return Err(Error::invalid("unknown season"));
            }
            Schedule::Season(season.to_owned())
        }
    };

    let today = Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))?;
    let first_due = match text(payload, "first_due", 10)? {
        "" => schedule
            .first_due(today, &pack)
            .ok_or_else(|| Error::failed("no first due date"))?,
        d => Date::parse(d).ok_or_else(|| Error::invalid("first_due is not a date"))?,
    };
    model::add_job(&item, title, schedule, &first_due, who)?;
    Ok(ui::done_then("Job added", "item", json!({ "id": item.id })))
}

fn mark_done(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut job =
        model::job(id_field(payload, "job")?)?.ok_or_else(|| Error::invalid("no such job"))?;
    let note = text(payload, "note", MAX_NOTE_CHARS)?;
    let item_name = model::item(&job.item)?.map(|i| i.name).unwrap_or_default();
    let pack = Pack::load()?;
    model::complete(cx.today(), &pack, &mut job, &item_name, note, "manual")?;
    Ok(ui::done(&format!(
        "Done. Next due {}",
        model::due_label(&job.next_due)
    )))
}

/// A one-off reminder from the intake box: a task on Home, no item or job.
fn add_reminder(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let title = text(payload, "title", MAX_TITLE_CHARS)?;
    if title.is_empty() {
        return Err(Error::invalid("title is required"));
    }
    let due = match text(payload, "due", 10)? {
        "" => None,
        d => Some(
            Date::parse(d)
                .ok_or_else(|| Error::invalid("due is not a date"))?
                .text(),
        ),
    };
    let mut task = json!({
        "source_ref": format!("note:{}", model::next_id("n")?),
        "title": title,
        "severity": "info",
        "data_class": "personal",
        "assignee": who,
        "link": { "plugin": "home-maintenance", "view": "home", "params": {} },
    });
    if let Some(due) = due {
        if due.as_str() < cx.today() {
            return Err(Error::invalid("due is in the past"));
        }
        task["due"] = json!(due);
    }
    tasks::upsert(&task)?;
    Ok(ui::done("Reminder added"))
}

fn remove_job(payload: &Value) -> Result<Value> {
    let job =
        model::job(id_field(payload, "job")?)?.ok_or_else(|| Error::invalid("no such job"))?;
    model::remove_job(&job)?;
    Ok(ui::done_then(
        "Job removed",
        "item",
        json!({ "id": job.item }),
    ))
}

fn remove_item(payload: &Value) -> Result<Value> {
    let id = id_field(payload, "item")?;
    model::item(id)?.ok_or_else(|| Error::invalid("no such item"))?;
    for job in model::jobs()?.iter().filter(|j| j.item == id) {
        model::remove_job(job)?;
    }
    store::delete(model::ITEMS, id)?;
    Ok(ui::done_then("Item removed", "home", json!({})))
}
