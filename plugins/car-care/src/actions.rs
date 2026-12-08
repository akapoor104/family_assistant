//! Actions: what happens when a member submits a form or presses a button.
//!
//! Every action validates its input first (lengths, ids, dates, readings,
//! intervals), then writes records with a data class through `model`.
//! Consent is not checked here: the server decides who may call an action
//! (CLAUDE.md rule 4).

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Unit, Vehicle};
use crate::pack::Pack;

/// Longest vehicle name, in characters. A name, not a plate number.
pub const MAX_NAME_CHARS: usize = 60;
/// Longest service title, in characters.
pub const MAX_TITLE_CHARS: usize = 100;
/// Longest note on a completed service, in characters.
const MAX_NOTE_CHARS: usize = 200;
/// Most vehicles a household keeps.
const MAX_VEHICLES: usize = 10;
/// Most service rules on one vehicle.
const MAX_SERVICES_PER_VEHICLE: usize = 20;
/// Largest odometer reading accepted (km or miles).
pub const MAX_ODOMETER: i64 = 2_000_000;
/// Longest interval: ten years.
const MAX_MONTHS: u32 = 120;
/// Largest distance interval accepted (km or miles).
const MAX_DISTANCE: i64 = 1_000_000;

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    match name {
        "add_vehicle" => add_vehicle(cx, payload),
        "update_vehicle" => update_vehicle(payload),
        "update_odometer" => update_odometer(cx, payload),
        "mark_done" => mark_done(cx, payload),
        "add_service" => add_service(cx, payload),
        "remove_service" => remove_service(payload),
        "remove_vehicle" => remove_vehicle(payload),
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

/// A whole number sent as a number or as text. `None` when absent or empty.
fn whole(payload: &Value, key: &str) -> Result<Option<i64>> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| Error::invalid(format!("{key} is not a whole number"))),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => s
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| Error::invalid(format!("{key} is not a whole number"))),
        Some(_) => Err(Error::invalid(format!("{key} is not a whole number"))),
    }
}

/// An optional date field: `""` is none, anything else must be a real date.
fn date_field(payload: &Value, key: &str) -> Result<Option<String>> {
    match text(payload, key, 10)? {
        "" => Ok(None),
        d => Date::parse(d)
            .map(|d| Some(d.text()))
            .ok_or_else(|| Error::invalid(format!("{key} is not a date"))),
    }
}

/// Today as a date.
fn today_date(cx: &Ctx) -> Result<Date> {
    Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))
}

/// The member the new service goes to: whoever is acting. A schedule or
/// event has no member, and never adds services.
fn assignee(cx: &Ctx) -> Result<&str> {
    if cx.is_system() {
        return Err(Error::invalid("a member must do this"));
    }
    Ok(&cx.viewer)
}

fn vehicle_field(payload: &Value) -> Result<Vehicle> {
    let id = id_field(payload, "vehicle")?;
    model::vehicle(id)?.ok_or_else(|| Error::invalid("no such vehicle"))
}

// ----- actions --------------------------------------------------------------

fn add_vehicle(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let pack = Pack::load()?;
    let today = today_date(cx)?;
    let name = text(payload, "name", MAX_NAME_CHARS)?;
    if name.is_empty() {
        return Err(Error::invalid("name is required"));
    }
    let unit = match text(payload, "unit", 16)? {
        "" => Unit::Km,
        u => Unit::parse(u).ok_or_else(|| Error::invalid("unit must be km or miles"))?,
    };
    let odometer =
        whole(payload, "odometer")?.ok_or_else(|| Error::invalid("odometer is required"))?;
    if !(0..=MAX_ODOMETER).contains(&odometer) {
        return Err(Error::invalid("the odometer reading is out of range"));
    }
    let read_on = match date_field(payload, "read_on")? {
        None => today.text(),
        Some(d) => d,
    };
    if read_on > today.text() {
        return Err(Error::invalid("the reading cannot be in the future"));
    }
    let purchased = date_field(payload, "purchased")?;
    let battery_installed = date_field(payload, "battery_installed")?;
    let registration_expiry = date_field(payload, "registration_expiry")?;
    for d in [&purchased, &battery_installed].into_iter().flatten() {
        if d > &today.text() {
            return Err(Error::invalid("a date cannot be in the future"));
        }
    }
    if model::vehicles()?.len() >= MAX_VEHICLES {
        return Err(Error::invalid("too many vehicles"));
    }

    let vehicle = Vehicle {
        id: model::next_id("v")?,
        name: name.to_owned(),
        unit,
        odometer,
        read_on: read_on.clone(),
        first_odometer: odometer,
        first_on: read_on,
        purchased,
        battery_installed,
        registration_expiry,
    };
    model::save_vehicle(&vehicle)?;
    for service in model::default_services(&pack, &vehicle, &today.text(), who)? {
        model::save_service(&service)?;
        model::sync_task(&service, &vehicle.name);
    }
    Ok(ui::done_then(
        "Added",
        "vehicle",
        json!({ "id": vehicle.id }),
    ))
}

fn update_vehicle(payload: &Value) -> Result<Value> {
    let mut vehicle = vehicle_field(payload)?;
    let name = text(payload, "name", MAX_NAME_CHARS)?;
    if name.is_empty() {
        return Err(Error::invalid("name is required"));
    }
    let purchased = date_field(payload, "purchased")?;
    let battery_installed = date_field(payload, "battery_installed")?;
    let registration_expiry = date_field(payload, "registration_expiry")?;
    vehicle.name = name.to_owned();
    vehicle.purchased = purchased;
    vehicle.battery_installed = battery_installed;
    vehicle.registration_expiry = registration_expiry;
    model::save_vehicle(&vehicle)?;
    let mut services = model::services_of(&vehicle.id)?;
    model::refresh(&vehicle, &mut services, &vehicle.name)?;
    Ok(ui::done("Saved"))
}

fn update_odometer(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut vehicle = vehicle_field(payload)?;
    let odometer =
        whole(payload, "odometer")?.ok_or_else(|| Error::invalid("odometer is required"))?;
    if !(vehicle.odometer..=MAX_ODOMETER).contains(&odometer) {
        return Err(Error::invalid(
            "the reading is lower than the last one or out of range",
        ));
    }
    let read_on = match date_field(payload, "odometer_at")? {
        None => today_date(cx)?.text(),
        Some(d) => d,
    };
    if read_on.as_str() > cx.today() || read_on < vehicle.read_on {
        return Err(Error::invalid("the reading date is out of order"));
    }
    vehicle.odometer = odometer;
    vehicle.read_on = read_on;
    model::save_vehicle(&vehicle)?;
    // The average rate changed, so distance rules move.
    let mut services = model::services_of(&vehicle.id)?;
    model::refresh(&vehicle, &mut services, &vehicle.name)?;
    Ok(ui::done("Odometer saved"))
}

fn mark_done(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut service = model::service(id_field(payload, "service")?)?
        .ok_or_else(|| Error::invalid("no such service"))?;
    let mut vehicle =
        model::vehicle(&service.vehicle)?.ok_or_else(|| Error::invalid("no such vehicle"))?;
    let note = text(payload, "note", MAX_NOTE_CHARS)?;
    let today = today_date(cx)?;
    let expiry = if service.needs_new_date() {
        let d = date_field(payload, "expiry")?
            .ok_or_else(|| Error::invalid("the new expiry date is required"))?;
        if d.as_str() <= today.text().as_str() {
            return Err(Error::invalid("the new expiry date must be in the future"));
        }
        Some(d)
    } else {
        None
    };
    model::complete(
        &today.text(),
        &mut vehicle,
        &mut service,
        expiry.as_deref(),
        note,
        "manual",
    )?;
    Ok(match &service.next_due {
        Some(due) => ui::done(&format!("Done. Next due {}", model::due_label(due))),
        None => ui::done("Done"),
    })
}

fn add_service(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let vehicle = vehicle_field(payload)?;
    let title = text(payload, "title", MAX_TITLE_CHARS)?;
    if title.is_empty() {
        return Err(Error::invalid("title is required"));
    }
    let months = whole(payload, "months")?;
    if let Some(m) = months
        && !(1..=i64::from(MAX_MONTHS)).contains(&m)
    {
        return Err(Error::invalid("the interval is out of range"));
    }
    let distance = whole(payload, "distance")?;
    if let Some(d) = distance
        && !(1..=MAX_DISTANCE).contains(&d)
    {
        return Err(Error::invalid("the distance is out of range"));
    }
    if months.is_none() && distance.is_none() {
        return Err(Error::invalid("give a time, a distance or both"));
    }
    if model::services_of(&vehicle.id)?.len() >= MAX_SERVICES_PER_VEHICLE {
        return Err(Error::invalid("too many services on this vehicle"));
    }

    let today = today_date(cx)?.text();
    let mut service = model::Service {
        id: model::next_id("s")?,
        vehicle: vehicle.id.clone(),
        key: "custom".into(),
        title: title.to_owned(),
        months: months.and_then(|m| u32::try_from(m).ok()),
        distance,
        anchor: None,
        part: None,
        base_date: today,
        base_odo: distance.map(|_| vehicle.odometer),
        last_done: None,
        next_due: None,
        notified_due: None,
        assignee: who.to_owned(),
    };
    service.next_due = service.computed_due(&vehicle);
    model::save_service(&service)?;
    model::sync_task(&service, &vehicle.name);
    Ok(ui::done_then(
        "Service added",
        "vehicle",
        json!({ "id": vehicle.id }),
    ))
}

/// A one-off reminder from the intake box: a task on Home for one vehicle,
/// with no service rule.
fn add_reminder(cx: &Ctx, payload: &Value) -> Result<Value> {
    let who = assignee(cx)?;
    let vehicle = vehicle_field(payload)?;
    let title = text(payload, "title", MAX_TITLE_CHARS)?;
    if title.is_empty() {
        return Err(Error::invalid("title is required"));
    }
    let due = date_field(payload, "due")?;
    let full: String = format!("{title} ({})", vehicle.name)
        .chars()
        .take(200)
        .collect();
    let mut task = json!({
        "source_ref": format!("note:{}", model::next_id("n")?),
        "title": full,
        "severity": "info",
        "data_class": "personal",
        "assignee": who,
        "link": { "plugin": "car-care", "view": "vehicle", "params": { "id": vehicle.id } },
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

fn remove_service(payload: &Value) -> Result<Value> {
    let service = model::service(id_field(payload, "service")?)?
        .ok_or_else(|| Error::invalid("no such service"))?;
    let vehicle = service.vehicle.clone();
    model::remove_service(&service)?;
    Ok(ui::done_then(
        "Service removed",
        "vehicle",
        json!({ "id": vehicle }),
    ))
}

fn remove_vehicle(payload: &Value) -> Result<Value> {
    let vehicle = vehicle_field(payload)?;
    model::remove_vehicle(&vehicle)?;
    Ok(ui::done_then("Vehicle removed", "home", json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_checked() {
        assert!(check_id("v1").is_ok());
        assert!(check_id("../v1").is_err());
        assert!(check_id("").is_err());
    }

    #[test]
    fn whole_numbers_come_as_numbers_or_text() {
        let p = json!({ "a": 42, "b": " 7 ", "c": "", "d": "x", "e": 1.5 });
        assert_eq!(whole(&p, "a").unwrap(), Some(42));
        assert_eq!(whole(&p, "b").unwrap(), Some(7));
        assert_eq!(whole(&p, "c").unwrap(), None);
        assert_eq!(whole(&p, "missing").unwrap(), None);
        assert!(whole(&p, "d").is_err());
        assert!(whole(&p, "e").is_err());
    }
}
