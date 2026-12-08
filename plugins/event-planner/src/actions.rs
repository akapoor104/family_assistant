//! Actions: what happens when a member submits a form or presses a button.
//!
//! Every action validates its input first (lengths, ids, dates, ranges),
//! then writes records with a data class through `model`. Consent is not
//! checked here: the server decides who may call an action (CLAUDE.md
//! rule 4).

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::ideas;
use crate::model::{self, Kind, Plan};

/// Longest plan title, in characters.
pub const MAX_TITLE_CHARS: usize = 100;
pub const MAX_ITEM_CHARS: usize = 100;
const MAX_NAME_CHARS: usize = 60;
const MAX_PLACE_CHARS: usize = 80;
const MAX_INTERESTS_CHARS: usize = 100;
/// Most plans a subject keeps.
const MAX_PLANS: usize = 100;
const MAX_BUDGET: f64 = 10_000_000.0;
const MAX_LEAD_DAYS: u32 = 120;

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    match name {
        "add_plan" => add_plan(cx, payload),
        "update_plan" => update_plan(cx, payload),
        "remove_plan" => remove_plan(payload),
        "add_item" => add_item(cx, payload),
        "tick" => tick(cx, payload),
        "remove_item" => remove_item(payload),
        "ask_ideas" => ideas::ask(cx, payload),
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

/// A trimmed text field when the payload has the key; too long or with
/// control characters is an error.
fn opt_text<'a>(payload: &'a Value, key: &str, max_chars: usize) -> Result<Option<&'a str>> {
    let Some(v) = payload.get(key) else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(Some(""));
    }
    let value = v
        .as_str()
        .ok_or_else(|| Error::invalid(format!("{key} must be text")))?
        .trim();
    if value.chars().count() > max_chars {
        return Err(Error::invalid(format!("{key} is too long")));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::invalid(format!("{key} has control characters")));
    }
    Ok(Some(value))
}

/// A number sent as a number or as text; `Some(None)` when present but empty.
fn opt_number(payload: &Value, key: &str) -> Result<Option<Option<f64>>> {
    match payload.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(|n| Some(Some(n)))
            .ok_or_else(|| Error::invalid(format!("{key} is not a number"))),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| Some(Some(n)))
            .ok_or_else(|| Error::invalid(format!("{key} is not a number"))),
        Some(_) => Err(Error::invalid(format!("{key} is not a number"))),
    }
}

fn opt_flag(payload: &Value, key: &str) -> Result<Option<bool>> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(Error::invalid(format!("{key} must be true or false"))),
    }
}

/// A date field: `Some(None)` when present but empty.
fn opt_date(payload: &Value, key: &str) -> Result<Option<Option<Date>>> {
    match opt_text(payload, key, 10)? {
        None => Ok(None),
        Some("") => Ok(Some(None)),
        Some(d) => Date::parse(d)
            .map(|d| Some(Some(d)))
            .ok_or_else(|| Error::invalid(format!("{key} is not a date"))),
    }
}

/// Who the plan's tasks go to. A schedule or event never adds plans.
fn member(cx: &Ctx) -> Result<&str> {
    if cx.is_system() {
        return Err(Error::invalid("a member must do this"));
    }
    Ok(&cx.viewer)
}

fn today(cx: &Ctx) -> Result<Date> {
    Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))
}

// ----- plans ----------------------------------------------------------------

/// Writes what the payload says onto the plan. A key that is absent leaves
/// the field alone; a key that is empty clears it. Checks the result.
fn apply(plan: &mut Plan, payload: &Value, today: Date) -> Result<()> {
    if let Some(v) = opt_text(payload, "title", MAX_TITLE_CHARS)? {
        plan.title = v.to_owned();
    }
    if let Some(v) = opt_text(payload, "who", MAX_NAME_CHARS)? {
        plan.who = v.to_owned();
    }
    if let Some(v) = opt_text(payload, "destination", MAX_PLACE_CHARS)? {
        plan.destination = v.to_owned();
    }
    if let Some(v) = opt_text(payload, "interests", MAX_INTERESTS_CHARS)? {
        plan.interests = v.to_owned();
    }
    if let Some(v) = opt_text(payload, "travel_mode", 16)? {
        let v = if v.is_empty() { "unknown" } else { v };
        if !model::TRAVEL_MODES.contains(&v) {
            return Err(Error::invalid("travel_mode is not one of the choices"));
        }
        plan.travel_mode = v.to_owned();
    }
    if let Some(v) = opt_flag(payload, "with_child")? {
        plan.with_child = v;
    }
    if let Some(v) = opt_number(payload, "budget")? {
        if let Some(b) = v
            && !(0.0..=MAX_BUDGET).contains(&b)
        {
            return Err(Error::invalid("budget is out of range"));
        }
        plan.budget = v.map(|b| (b * 100.0).round() / 100.0);
    }
    if let Some(v) = opt_number(payload, "birth_year")? {
        plan.birth_year = match v {
            None => None,
            Some(y) if y.fract() == 0.0 && (1900.0..=f64::from(today.year)).contains(&y) => {
                Some(y as i32)
            }
            Some(_) => return Err(Error::invalid("birth_year is out of range")),
        };
    }
    if let Some(v) = opt_number(payload, "lead_days")? {
        plan.lead_days = match v {
            None => model::DEFAULT_LEAD_DAYS,
            Some(d) if d.fract() == 0.0 && (1.0..=f64::from(MAX_LEAD_DAYS)).contains(&d) => {
                d as u32
            }
            Some(_) => return Err(Error::invalid("lead_days is out of range")),
        };
    }
    // Dates: a changed date must not be in the past.
    if let Some(v) = opt_date(payload, "date")? {
        let d = v.ok_or_else(|| Error::invalid("date is required"))?;
        if d.text() != plan.date && d < today {
            return Err(Error::invalid("date is in the past"));
        }
        plan.date = d.text();
    }
    if let Some(v) = opt_date(payload, "end_date")? {
        let end = v.map(|d| d.text());
        if end != plan.end_date && end.as_deref().is_some_and(|e| e < today.text().as_str()) {
            return Err(Error::invalid("end_date is in the past"));
        }
        plan.end_date = end;
    }

    // The finished plan must make sense.
    if Date::parse(&plan.date).is_none() {
        return Err(Error::invalid("date is required"));
    }
    match plan.kind {
        Kind::Birthday => {
            plan.end_date = None;
            if plan.title.is_empty() {
                plan.title = match plan.who.as_str() {
                    "" => "Birthday".to_owned(),
                    w => format!("{w}'s birthday"),
                };
            }
        }
        Kind::Trip => {
            if plan.destination.is_empty() {
                return Err(Error::invalid("destination is required"));
            }
            if plan
                .end_date
                .as_deref()
                .is_some_and(|e| e < plan.date.as_str())
            {
                return Err(Error::invalid("end_date is before the start"));
            }
            if plan.title.is_empty() {
                plan.title = format!("Trip to {}", plan.destination);
            }
        }
    }
    Ok(())
}

fn add_plan(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = member(cx)?;
    let kind = opt_text(payload, "kind", 16)?
        .and_then(Kind::parse)
        .ok_or_else(|| Error::invalid("kind must be birthday or trip"))?;
    if model::plans()?.len() >= MAX_PLANS {
        return Err(Error::invalid("too many plans"));
    }
    let n = model::next_number()?;
    let mut plan = Plan {
        id: format!("pl{n}"),
        kind,
        title: String::new(),
        who: String::new(),
        date: String::new(),
        end_date: None,
        destination: String::new(),
        travel_mode: "unknown".to_owned(),
        budget: None,
        interests: String::new(),
        with_child: false,
        birth_year: None,
        lead_days: model::DEFAULT_LEAD_DAYS,
        items: Vec::new(),
        next_item: 1,
        person_ref: if kind == Kind::Birthday {
            format!("p_{n}")
        } else {
            String::new()
        },
        notified_for: None,
        published_sig: None,
        // Only a household plan needs a member for its tasks.
        assignee: if cx.subject.starts_with("h_") {
            who.to_owned()
        } else {
            String::new()
        },
    };
    apply(&mut plan, payload, today(cx)?)?;
    for text in model::starter_items(kind) {
        plan.push_item(text, None);
    }
    model::save_plan(&plan)?;
    publish_trip(cx, &mut plan)?;
    Ok(ui::done_then(
        "Plan added",
        "plan",
        json!({ "id": plan.id }),
    ))
}

fn update_plan(cx: &Ctx, payload: &Value) -> Result<Value> {
    member(cx)?;
    let mut plan =
        model::plan(id_field(payload, "plan")?)?.ok_or_else(|| Error::invalid("no such plan"))?;
    let old_date = plan.date.clone();
    let old_title = plan.title.clone();
    apply(&mut plan, payload, today(cx)?)?;
    // A birthday moved to another day is a new birthday for the dedupe.
    if plan.date != old_date {
        plan.notified_for = None;
    }
    model::save_plan(&plan)?;
    if plan.title != old_title {
        for item in &plan.items {
            model::sync_task(&plan, item);
        }
    }
    publish_trip(cx, &mut plan)?;
    Ok(ui::done_then("Saved", "plan", json!({ "id": plan.id })))
}

/// What `event.trip.planned` last said about a trip.
fn trip_signature(plan: &Plan) -> String {
    format!(
        "{}|{}|{}|{}",
        plan.destination,
        plan.date,
        plan.end_date.as_deref().unwrap_or(""),
        plan.travel_mode
    )
}

/// Publishes `event.trip.planned`: dates, destination and travel mode, once
/// per change, and not for a trip that is already over. No title, no names.
fn publish_trip(cx: &Ctx, plan: &mut Plan) -> Result<()> {
    if plan.kind != Kind::Trip || !plan.is_upcoming(cx.today()) {
        return Ok(());
    }
    let sig = trip_signature(plan);
    if plan.published_sig.as_deref() == Some(sig.as_str()) {
        return Ok(());
    }
    let mut payload = json!({
        "plan": plan.id,
        "destination": plan.destination,
        "start": plan.date,
        "travel_mode": plan.travel_mode,
    });
    if let Some(end) = &plan.end_date {
        payload["end"] = json!(end);
    }
    // The record is saved; a bus problem must not make the person redo it.
    match bus::publish(model::TOPIC_TRIP, &payload, DataClass::Personal) {
        Ok(_) => {
            plan.published_sig = Some(sig);
            model::save_plan(plan)?;
        }
        Err(e) => log::warn(&format!("could not publish {}: {e}", model::TOPIC_TRIP)),
    }
    Ok(())
}

fn remove_plan(payload: &Value) -> Result<Value> {
    let plan =
        model::plan(id_field(payload, "plan")?)?.ok_or_else(|| Error::invalid("no such plan"))?;
    model::remove_plan(&plan)?;
    Ok(ui::done_then("Plan removed", "home", json!({})))
}

// ----- the checklist --------------------------------------------------------

fn add_item(cx: &Ctx, payload: &Value) -> Result<Value> {
    member(cx)?;
    let mut plan =
        model::plan(id_field(payload, "plan")?)?.ok_or_else(|| Error::invalid("no such plan"))?;
    let text = opt_text(payload, "text", MAX_ITEM_CHARS)?.unwrap_or("");
    if text.is_empty() {
        return Err(Error::invalid("text is required"));
    }
    if plan.items.len() >= model::MAX_ITEMS {
        return Err(Error::invalid("too many items on this plan"));
    }
    let due = match opt_date(payload, "due")? {
        Some(Some(d)) => {
            if d < today(cx)? {
                return Err(Error::invalid("due is in the past"));
            }
            Some(d.text())
        }
        _ => None,
    };
    let item = plan.push_item(text, due).clone();
    model::save_plan(&plan)?;
    model::sync_task(&plan, &item);
    Ok(ui::done_then("Added", "plan", json!({ "id": plan.id })))
}

/// The checklist's tick: runs with the plan, `item` and `checked`.
fn tick(cx: &Ctx, payload: &Value) -> Result<Value> {
    member(cx)?;
    let mut plan =
        model::plan(id_field(payload, "plan")?)?.ok_or_else(|| Error::invalid("no such plan"))?;
    let item_id = id_field(payload, "item")?.to_owned();
    let checked = opt_flag(payload, "checked")?.unwrap_or(true);
    let today = cx.today().to_owned();
    let item = plan
        .item_mut(&item_id)
        .ok_or_else(|| Error::invalid("no such item"))?;
    item.done = checked;
    item.done_on = checked.then_some(today);
    let item = item.clone();
    model::save_plan(&plan)?;
    if checked {
        model::complete_task(&plan, &item);
    } else {
        model::sync_task(&plan, &item);
    }
    Ok(ui::done(if checked {
        "Ticked off"
    } else {
        "Back on the list"
    }))
}

fn remove_item(payload: &Value) -> Result<Value> {
    let mut plan =
        model::plan(id_field(payload, "plan")?)?.ok_or_else(|| Error::invalid("no such plan"))?;
    let item_id = id_field(payload, "item")?;
    let at = plan
        .items
        .iter()
        .position(|i| i.id == item_id)
        .ok_or_else(|| Error::invalid("no such item"))?;
    let item = plan.items.remove(at);
    model::remove_task(&plan, &item);
    model::save_plan(&plan)?;
    Ok(ui::done_then("Removed", "plan", json!({ "id": plan.id })))
}
