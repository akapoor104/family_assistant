//! Screens: `render` builds a JSON tree from records; the shared renderer
//! draws it in the viewer's mode.
//!
//! Mode rules used here (as in the reference plugin):
//! - The plugin is for adults, so Kid never opens it. Kid is still handled
//!   (`hide_in`) because a household screen can be shown on a shared device.
//! - Senior mode keeps the list of what to do, the "Done" buttons and the
//!   odometer and date forms, with plainer wording (`simple_text`), and hides
//!   everything that changes the setup: adding and removing vehicles and
//!   services.
//! - Hub mode is read-only; the renderer draws no buttons or forms there.

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Service, Vehicle};
use crate::pack::Pack;

/// Modes in which setup forms and remove buttons are hidden.
const SETUP_HIDDEN: [&str; 2] = ["kid", "senior"];

/// Services due within this many days count as "coming up".
const SOON_DAYS: u32 = 14;
/// Most history lines on the vehicle screen; the history view shows more.
const VEHICLE_HISTORY: u32 = 5;
const HISTORY_VIEW: u32 = 200;

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    match view {
        "home" => home(cx),
        "vehicle" => vehicle_view(cx, params),
        "history" => history_view(params),
        _ => Err(Error::invalid("unknown view")),
    }
}

/// The service's due date as a short sentence.
fn when(service: &Service, today: &str) -> String {
    match service.next_due.as_deref() {
        None => "Set a date or add a reading to plan this".to_owned(),
        Some(due) if due < today => format!("Overdue since {}", model::due_label(due)),
        Some(due) if due == today => "Due today".to_owned(),
        Some(due) => format!("Due {}", model::due_label(due)),
    }
}

fn service_status(service: &Service, today: &str) -> Status {
    match service.next_due.as_deref() {
        Some(due) if due < today => Status::Urgent,
        Some(due) => match Date::parse(due).zip(Date::parse(today)) {
            Some((due, now)) if now.days_until(due) <= 7 => Status::Attention,
            _ => Status::None,
        },
        None => Status::None,
    }
}

/// How often the service repeats, for a list row.
fn describe(service: &Service) -> String {
    let mut parts = Vec::new();
    if let Some(a) = &service.anchor {
        return if a.field == "registration_expiry" {
            "At the expiry date".to_owned()
        } else {
            format!("{} months after the battery is fitted", a.months)
        };
    }
    if let Some(m) = service.months {
        parts.push(match m {
            12 => "Every year".to_owned(),
            1 => "Every month".to_owned(),
            m => format!("Every {m} months"),
        });
    }
    if let Some(d) = service.distance {
        parts.push(format!("every {d} on the odometer"));
    }
    if parts.is_empty() {
        "Custom".to_owned()
    } else {
        parts.join(" or ")
    }
}

/// A list row for a service. `vehicle_name` adds the vehicle to the
/// subtitle (on the home screen, where services of many vehicles are mixed).
fn service_row(service: &Service, vehicle_name: Option<&str>, today: &str) -> Value {
    let mut subtitle = when(service, today);
    if let Some(name) = vehicle_name {
        subtitle = format!("{name} · {subtitle}");
    }
    ui::with(
        ui::item(&service.id, &service.title),
        json!({
            "subtitle": subtitle,
            "note": describe(service),
            "status": service_status(service, today).as_str(),
            "view": "vehicle",
            "params": { "id": service.vehicle },
            "actions": [ui::with(
                ui::action_button("Done", "mark_done", json!({ "service": service.id })),
                json!({ "style": "primary" }),
            )],
        }),
    )
}

fn home(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let pack = Pack::load()?;
    let vehicles = model::vehicles()?;
    let services = model::services()?;

    let mut children = Vec::new();
    if let Some(notice) = pack.notice() {
        children.push(notice);
    }
    if vehicles.is_empty() {
        children.push(ui::with(
            ui::empty("Nothing here yet", None),
            json!({ "text": "Add a vehicle with its odometer reading, and its services will appear here." }),
        ));
        children.push(add_vehicle_form());
        return Ok(page(children));
    }

    let name_of = |id: &str| {
        vehicles
            .iter()
            .find(|v| v.id == id)
            .map(|v| v.name.as_str())
    };
    let overdue = services.iter().filter(|s| s.is_overdue(today)).count();
    let horizon = Date::parse(today).map(|d| d.add_days(SOON_DAYS).text());
    let soon: Vec<&Service> = services
        .iter()
        .filter(|s| match (s.next_due.as_deref(), &horizon) {
            (Some(due), Some(h)) => due <= h.as_str(),
            _ => false,
        })
        .collect();
    children.push(ui::with(
        ui::stat("Overdue", overdue),
        json!({ "status": if overdue > 0 { "urgent" } else { "ok" }, "hide_in": ["kid"] }),
    ));
    children.push(ui::with(
        ui::section(
            "Coming up",
            vec![ui::list(
                soon.iter()
                    .map(|s| service_row(s, name_of(&s.vehicle), today))
                    .collect(),
                "Nothing is due in the next two weeks.",
            )],
        ),
        json!({ "simple_text": "To do soon" }),
    ));

    let rows = vehicles
        .iter()
        .map(|v| {
            let n = services.iter().filter(|s| s.vehicle == v.id).count();
            ui::with(
                ui::item(&v.id, &v.name),
                json!({
                    "subtitle": if n == 1 { "1 service".to_owned() } else { format!("{n} services") },
                    "view": "vehicle",
                    "params": { "id": v.id },
                }),
            )
        })
        .collect();
    children.push(ui::section("Vehicles", vec![ui::list(rows, "No vehicles")]));
    children.push(ui::view_button("What was done", "history", json!({})));
    children.push(add_vehicle_form());
    Ok(page(children))
}

fn page(children: Vec<Value>) -> Value {
    ui::with(
        ui::page("Car care", children),
        json!({ "subtitle": "Keeping the vehicles on schedule", "simple_text": "Your cars" }),
    )
}

/// The form that adds a vehicle.
fn add_vehicle_form() -> Value {
    ui::with(
        ui::form(
            "add_vehicle",
            "Add",
            vec![
                ui::with(
                    ui::field("name", "Name", "text"),
                    json!({
                        "required": true,
                        "max_length": crate::actions::MAX_NAME_CHARS,
                        "placeholder": "Family car",
                        "help": "A name for the household, not a plate number.",
                    }),
                ),
                ui::with(
                    ui::field("unit", "Distance unit", "select"),
                    json!({
                        "options": [
                            { "value": "km", "label": "Kilometres" },
                            { "value": "miles", "label": "Miles" },
                        ],
                        "value": "km",
                    }),
                ),
                ui::with(
                    ui::field("odometer", "Odometer reading", "number"),
                    json!({ "required": true, "min": 0, "max": crate::actions::MAX_ODOMETER, "step": 1 }),
                ),
                ui::with(
                    ui::field("read_on", "Read on", "date"),
                    json!({ "help": "Leave empty for today." }),
                ),
                ui::with(ui::field("purchased", "Bought on", "date"), json!({})),
                ui::with(
                    ui::field("battery_installed", "Battery fitted on", "date"),
                    json!({ "help": "Leave empty if not known; the battery check then waits for a date." }),
                ),
                ui::with(
                    ui::field("registration_expiry", "Registration expires on", "date"),
                    json!({ "help": "From the registration document. The renewal check waits for a date." }),
                ),
            ],
        ),
        json!({ "title": "Add a vehicle", "hide_in": SETUP_HIDDEN }),
    )
}

fn missing(what: &str) -> Value {
    ui::page(
        what,
        vec![ui::empty(
            "That is gone",
            Some(ui::view_button("Back", "home", json!({}))),
        )],
    )
}

fn vehicle_view(cx: &Ctx, params: &Value) -> Result<Value> {
    let today = cx.today();
    // Opened with no (or a malformed) id: say so, like a deleted vehicle.
    let Some(id) = crate::actions::id_field(params, "id").ok() else {
        return Ok(missing("Vehicle"));
    };
    let Some(vehicle) = model::vehicle(id)? else {
        return Ok(missing("Vehicle"));
    };
    let services: Vec<Service> = model::services_of(id)?;
    let mut children = Vec::new();

    children.push(ui::stat(
        "Odometer",
        format!("{} {}", vehicle.odometer, vehicle.unit.as_str()),
    ));
    children.push(odometer_form(&vehicle));

    let rows = services
        .iter()
        .map(|s| {
            let mut row = service_row(s, None, today);
            let last = s
                .last_done
                .as_deref()
                .map_or("Not done yet".to_owned(), |d| format!("Last done {}", model::due_label(d)));
            row["note"] = json!(format!("{} · {last}", describe(s)));
            // The row opens this same vehicle, so drop the self-link.
            if let Some(r) = row.as_object_mut() {
                r.remove("view");
                r.remove("params");
            }
            // A registration is renewed with its own form (it needs the new date).
            let mut actions = Vec::new();
            if !s.needs_new_date() {
                actions.push(ui::with(
                    ui::action_button("Done", "mark_done", json!({ "service": s.id })),
                    json!({ "style": "primary" }),
                ));
            }
            actions.push(ui::with(
                ui::action_button("Remove", "remove_service", json!({ "service": s.id })),
                json!({ "style": "danger", "confirm": "Remove this service?", "hide_in": SETUP_HIDDEN }),
            ));
            row["actions"] = json!(actions);
            row
        })
        .collect();
    children.push(ui::section(
        "Services",
        vec![ui::list(rows, "No services yet. Add one below.")],
    ));

    for s in services.iter().filter(|s| s.needs_new_date()) {
        children.push(renew_form(s));
    }

    let entries = model::history(Some(id), VEHICLE_HISTORY)?;
    if !entries.is_empty() {
        children.push(ui::with(
            ui::section("Recently done", vec![timeline(&entries, false)]),
            json!({ "hide_in": ["kid"] }),
        ));
        children.push(ui::view_button(
            "Everything done for this vehicle",
            "history",
            json!({ "vehicle": id }),
        ));
    }

    children.push(details_form(&vehicle));
    children.push(add_service_form(&vehicle));
    children.push(ui::with(
        ui::action_button("Remove this vehicle", "remove_vehicle", json!({ "vehicle": id })),
        json!({
            "style": "danger",
            "confirm": "Remove this vehicle and all of its services? What was done stays in the history.",
            "hide_in": SETUP_HIDDEN,
        }),
    ));
    children.push(ui::view_button("Back", "home", json!({})));
    Ok(ui::with(
        ui::page(&vehicle.name, children),
        json!({ "subtitle": format!("Odometer read {}", model::due_label(&vehicle.read_on)) }),
    ))
}

/// The form that records a new odometer reading and its date.
fn odometer_form(vehicle: &Vehicle) -> Value {
    ui::with(
        ui::form(
            "update_odometer",
            "Save reading",
            vec![
                ui::with(
                    ui::field("odometer", "New odometer reading", "number"),
                    json!({
                        "required": true,
                        "value": vehicle.odometer,
                        "min": vehicle.odometer,
                        "max": crate::actions::MAX_ODOMETER,
                        "step": 1,
                        "help": "Distance services are estimated from the average since the first reading.",
                    }),
                ),
                ui::with(
                    ui::field("odometer_at", "Read on", "date"),
                    json!({ "help": "Leave empty for today." }),
                ),
            ],
        ),
        json!({ "title": "Update the odometer", "payload": { "vehicle": vehicle.id } }),
    )
}

/// The form that renews a registration: the new expiry date is required.
fn renew_form(service: &Service) -> Value {
    ui::with(
        ui::form(
            "mark_done",
            "Renewed",
            vec![ui::with(
                ui::field("expiry", "New expiry date", "date"),
                json!({ "required": true, "help": "From the new registration document." }),
            )],
        ),
        json!({ "title": service.title, "payload": { "service": service.id } }),
    )
}

/// The form that edits the vehicle's name and dates.
fn details_form(vehicle: &Vehicle) -> Value {
    let date = |v: &Option<String>| v.clone().map_or(Value::Null, Value::from);
    ui::with(
        ui::form(
            "update_vehicle",
            "Save details",
            vec![
                ui::with(
                    ui::field("name", "Name", "text"),
                    json!({ "required": true, "max_length": crate::actions::MAX_NAME_CHARS, "value": vehicle.name }),
                ),
                ui::with(
                    ui::field("purchased", "Bought on", "date"),
                    json!({ "value": date(&vehicle.purchased) }),
                ),
                ui::with(
                    ui::field("battery_installed", "Battery fitted on", "date"),
                    json!({ "value": date(&vehicle.battery_installed) }),
                ),
                ui::with(
                    ui::field("registration_expiry", "Registration expires on", "date"),
                    json!({ "value": date(&vehicle.registration_expiry) }),
                ),
            ],
        ),
        json!({ "title": "Vehicle details", "payload": { "vehicle": vehicle.id }, "hide_in": SETUP_HIDDEN }),
    )
}

fn add_service_form(vehicle: &Vehicle) -> Value {
    let unit = vehicle.unit.as_str();
    ui::with(
        ui::form(
            "add_service",
            "Add service",
            vec![
                ui::with(
                    ui::field("title", "What needs doing?", "text"),
                    json!({ "required": true, "max_length": crate::actions::MAX_TITLE_CHARS, "placeholder": "Check the coolant" }),
                ),
                ui::with(
                    ui::field("months", "Every (months)", "number"),
                    json!({ "min": 1, "max": 120, "step": 1, "help": "Leave empty if it is counted by distance only." }),
                ),
                ui::with(
                    ui::field("distance", &format!("Every (distance in {unit})"), "number"),
                    json!({ "min": 1, "step": 1, "help": "Whichever comes first with the months." }),
                ),
            ],
        ),
        json!({ "title": "Add a service", "payload": { "vehicle": vehicle.id }, "hide_in": SETUP_HIDDEN }),
    )
}

fn timeline(entries: &[model::Entry], with_vehicle: bool) -> Value {
    let items: Vec<Value> = entries
        .iter()
        .map(|e| {
            let title = if with_vehicle && !e.vehicle_name.is_empty() {
                format!("{} ({})", e.title, e.vehicle_name)
            } else {
                e.title.clone()
            };
            let mut line =
                json!({ "date": e.done_on, "title": title, "done": true, "status": "ok" });
            if !e.note.is_empty() {
                line["note"] = json!(e.note);
            }
            line
        })
        .collect();
    json!({ "type": "timeline", "items": items })
}

fn history_view(params: &Value) -> Result<Value> {
    let vehicle = params.get("vehicle").and_then(Value::as_str);
    if let Some(id) = vehicle {
        crate::actions::check_id(id)?;
    }
    let entries = model::history(vehicle, HISTORY_VIEW)?;
    let body = if entries.is_empty() {
        ui::empty("Nothing has been done yet", None)
    } else {
        timeline(&entries, vehicle.is_none())
    };
    let back = match vehicle {
        Some(id) => ui::view_button("Back", "vehicle", json!({ "id": id })),
        None => ui::view_button("Back", "home", json!({})),
    };
    Ok(ui::page("What was done", vec![body, back]))
}
