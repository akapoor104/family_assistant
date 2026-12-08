//! Screens: `render` builds a JSON tree from records; the shared renderer
//! draws it in the viewer's mode.
//!
//! Mode rules used here:
//! - Kid mode keeps the lists and the tick boxes, in simpler words. It hides
//!   every form, the budget, the ideas and the buttons that change a plan
//!   (a child plans through a guardian).
//! - Senior mode keeps the lists, the checklist and the ideas, with plainer
//!   wording (`simple_text`). Forms stay but their optional fields (budget,
//!   birth year, lead time, interests) are hidden, and so is the "manage"
//!   list.
//! - Hub mode is read-only; the renderer draws no buttons or forms there.
//! - The budget is a `money` field and a `stat` hidden in Kid mode, so it
//!   follows the renderer's money rules.

use fa_plugin_sdk::prelude::*;

use crate::actions::{MAX_ITEM_CHARS, MAX_TITLE_CHARS};
use crate::model::{self, Ideas, Kind, Plan};

const KID: [&str; 1] = ["kid"];
const KID_SENIOR: [&str; 2] = ["kid", "senior"];

/// A plan with an open item this close counts as "close".
const SOON_DAYS: i64 = 7;
/// Longest piece of research text in one callout (the schema allows 2000).
const CHUNK_CHARS: usize = 1800;
const MAX_CHUNKS: usize = 4;

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    match view {
        "home" => home(cx),
        "plan" => plan_view(cx, params),
        _ => Err(Error::invalid("unknown view")),
    }
}

/// "today", "tomorrow", "in 12 days", "3 days ago".
fn days_text(days: i64) -> String {
    match days {
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        2.. => format!("in {days} days"),
        -1 => "yesterday".to_owned(),
        _ => format!("{} days ago", -days),
    }
}

/// The plan's dates as text: `3 March`, or `10 June to 14 June`.
fn when(plan: &Plan) -> String {
    match plan.end_date.as_deref() {
        Some(end) if end != plan.date => format!(
            "{} to {}",
            model::date_label(&plan.date),
            model::date_label(end)
        ),
        _ => model::date_label(&plan.date),
    }
}

fn plan_status(plan: &Plan, today: &str) -> Status {
    let open = plan.done_count() < plan.items.len();
    match plan.days_left(today) {
        Some(d) if (0..=SOON_DAYS).contains(&d) && open => Status::Attention,
        _ => Status::None,
    }
}

fn plan_row(plan: &Plan, today: &str) -> Value {
    let mut subtitle = format!("{} · {}", plan.kind.label(), when(plan));
    if let Some(d) = plan.days_left(today) {
        subtitle.push_str(&format!(" · {}", days_text(d)));
    }
    ui::with(
        ui::item(&plan.id, &plan.title),
        json!({
            "subtitle": subtitle,
            "note": format!("{} of {} done", plan.done_count(), plan.items.len()),
            "status": plan_status(plan, today).as_str(),
            "view": "plan",
            "params": { "id": plan.id },
        }),
    )
}

fn home(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let plans = model::plans()?;
    let (up, earlier): (Vec<&Plan>, Vec<&Plan>) = plans.iter().partition(|p| p.is_upcoming(today));

    let mut children = Vec::new();
    if plans.is_empty() {
        children.push(ui::with(
            ui::empty("No plans yet", None),
            json!({
                "text": "Plan a birthday or a trip: a date, a budget and a checklist, with reminders for the dated steps.",
                "simple_text": "Nothing planned yet.",
            }),
        ));
    } else {
        children.push(ui::with(
            ui::stat("Coming up", up.len()),
            json!({ "hide_in": KID }),
        ));
        children.push(ui::with(
            ui::section(
                "Coming up",
                vec![ui::list(
                    up.iter().map(|p| plan_row(p, today)).collect(),
                    "Nothing is planned.",
                )],
            ),
            json!({ "simple_text": "What is coming" }),
        ));
        if !earlier.is_empty() {
            children.push(ui::with(
                ui::section(
                    "Earlier",
                    vec![ui::list(
                        earlier.iter().rev().map(|p| plan_row(p, today)).collect(),
                        "Nothing earlier.",
                    )],
                ),
                json!({ "hide_in": KID }),
            ));
        }
    }
    children.push(birthday_card(cx));
    children.push(trip_card());
    Ok(ui::with(
        ui::page("Plans", children),
        json!({ "subtitle": "Birthdays and trips", "simple_text": "Birthdays and trips" }),
    ))
}

// ----- forms ----------------------------------------------------------------

/// Sets a field's starting value when there is one.
fn prefill(field: Value, value: Option<Value>) -> Value {
    match value {
        Some(v) => ui::with(field, json!({ "value": v })),
        None => field,
    }
}

fn optional(field: Value) -> Value {
    ui::with(field, json!({ "hide_in": KID_SENIOR }))
}

fn text_field(
    name: &str,
    label: &str,
    max: usize,
    placeholder: &str,
    value: Option<&str>,
) -> Value {
    prefill(
        ui::with(
            ui::field(name, label, "text"),
            json!({ "max_length": max, "placeholder": placeholder }),
        ),
        value.filter(|v| !v.is_empty()).map(|v| json!(v)),
    )
}

fn birthday_fields(plan: Option<&Plan>) -> Vec<Value> {
    vec![
        text_field(
            "who",
            "Whose birthday?",
            60,
            "Maya",
            plan.map(|p| p.who.as_str()),
        ),
        prefill(
            ui::with(
                ui::field("date", "Date", "date"),
                json!({ "required": true, "help": "The birthday, or the day of the party." }),
            ),
            plan.map(|p| json!(p.date)),
        ),
        text_field(
            "title",
            "Name of the plan",
            MAX_TITLE_CHARS,
            "Maya's birthday party",
            plan.map(|p| p.title.as_str()),
        ),
        optional(prefill(
            ui::with(
                ui::field("budget", "Budget", "money"),
                json!({ "min": 0, "help": "In your own currency. It stays in this plan." }),
            ),
            plan.and_then(|p| p.budget).map(|b| json!(b)),
        )),
        optional(prefill(
            ui::with(
                ui::field("birth_year", "Year of birth", "number"),
                json!({ "min": 1900, "step": 1, "help": "Optional. Gives the age being turned." }),
            ),
            plan.and_then(|p| p.birth_year).map(|y| json!(y)),
        )),
        optional(prefill(
            ui::with(
                ui::field(
                    "lead_days",
                    "Tell other plugins this many days before",
                    "number",
                ),
                json!({ "min": 1, "max": 120, "step": 1, "value": model::DEFAULT_LEAD_DAYS }),
            ),
            plan.map(|p| json!(p.lead_days)),
        )),
        optional(text_field(
            "interests",
            "What do they like?",
            100,
            "robotics, drawing",
            plan.map(|p| p.interests.as_str()),
        )),
    ]
}

fn trip_fields(plan: Option<&Plan>) -> Vec<Value> {
    let modes: Vec<Value> = [
        ("unknown", "Not decided"),
        ("car", "Car"),
        ("plane", "Plane"),
        ("train", "Train"),
        ("bus", "Bus"),
        ("boat", "Boat"),
        ("other", "Something else"),
    ]
    .iter()
    .map(|(v, l)| json!({ "value": v, "label": l }))
    .collect();
    vec![
        prefill(
            ui::with(
                ui::field("destination", "Where to?", "text"),
                json!({ "required": true, "max_length": 80, "placeholder": "Yosemite" }),
            ),
            plan.map(|p| json!(p.destination)),
        ),
        prefill(
            ui::with(
                ui::field("date", "First day", "date"),
                json!({ "required": true }),
            ),
            plan.map(|p| json!(p.date)),
        ),
        prefill(
            ui::field("end_date", "Last day", "date"),
            plan.and_then(|p| p.end_date.clone()).map(|d| json!(d)),
        ),
        prefill(
            ui::with(
                ui::field("travel_mode", "How will you travel?", "select"),
                json!({ "options": modes, "value": "unknown" }),
            ),
            plan.map(|p| json!(p.travel_mode)),
        ),
        text_field(
            "title",
            "Name of the plan",
            MAX_TITLE_CHARS,
            "Leave empty to use the place",
            plan.map(|p| p.title.as_str()),
        ),
        optional(prefill(
            ui::with(
                ui::field("budget", "Budget", "money"),
                json!({ "min": 0, "help": "In your own currency. It stays in this plan." }),
            ),
            plan.and_then(|p| p.budget).map(|b| json!(b)),
        )),
        optional(prefill(
            ui::field("with_child", "A child is coming", "toggle"),
            plan.map(|p| json!(p.with_child)),
        )),
    ]
}

/// Where a birthday plan is created: says which plans gift ideas follow
/// (DECISIONS 463). Gift ideas react to a plan kept by a member, not to a
/// household plan.
fn gift_note(cx: &Ctx) -> Value {
    if cx.subject.starts_with("h_") {
        ui::with(
            ui::callout(
                "info",
                "Gift ideas follow plans you keep for yourself, not household plans. To get gift ideas for this birthday, add the plan under your own name.",
            ),
            json!({ "hide_in": KID }),
        )
    } else {
        ui::with(
            ui::callout(
                "tip",
                "This plan is kept for yourself, so gift ideas can follow it when the birthday is near.",
            ),
            json!({ "hide_in": KID }),
        )
    }
}

fn birthday_card(cx: &Ctx) -> Value {
    ui::with(
        ui::card(
            Some("Plan a birthday"),
            Status::None,
            vec![
                gift_note(cx),
                ui::with(
                    ui::form("add_plan", "Add birthday", birthday_fields(None)),
                    json!({ "payload": { "kind": "birthday" } }),
                ),
            ],
        ),
        json!({ "hide_in": KID }),
    )
}

fn trip_card() -> Value {
    ui::with(
        ui::card(
            Some("Plan a trip"),
            Status::None,
            vec![ui::with(
                ui::form("add_plan", "Add trip", trip_fields(None)),
                json!({ "payload": { "kind": "trip" } }),
            )],
        ),
        json!({ "hide_in": KID }),
    )
}

// ----- one plan -------------------------------------------------------------

fn missing() -> Value {
    ui::page(
        "Plan",
        vec![ui::empty(
            "That is gone",
            Some(ui::view_button("Back", "home", json!({}))),
        )],
    )
}

fn plan_view(cx: &Ctx, params: &Value) -> Result<Value> {
    let today = cx.today();
    // Opened with no (or a malformed) id: say so, like a deleted plan.
    let Some(id) = crate::actions::id_field(params, "id").ok() else {
        return Ok(missing());
    };
    let Some(plan) = model::plan(id)? else {
        return Ok(missing());
    };

    let mut facts = vec![ui::stat("When", when(&plan))];
    if let Some(d) = plan.days_left(today) {
        facts.push(ui::with(
            ui::stat("Days to go", d.max(0)),
            json!({ "simple_text": days_text(d) }),
        ));
    }
    if plan.kind == Kind::Trip {
        facts.push(ui::stat("Where", plan.destination.as_str()));
    }
    if let Some(budget) = plan.budget {
        facts.push(ui::with(
            ui::stat("Budget", budget),
            json!({ "hide_in": KID }),
        ));
    }
    let mut children = vec![ui::card(None, plan_status(&plan, today), facts)];

    if !plan.items.is_empty() {
        children.push(ui::progress(
            "Done",
            plan.done_count() as f64,
            plan.items.len() as f64,
        ));
    }
    let rows: Vec<Value> = plan
        .items
        .iter()
        .map(|i| {
            let mut row = json!({ "id": i.id, "label": i.text, "checked": i.done });
            if let Some(due) = &i.due {
                row["note"] = json!(format!("Due {}", model::date_label(due)));
            }
            row
        })
        .collect();
    children.push(ui::with(
        json!({
            "type": "checklist", "title": "Checklist", "action": "tick",
            "payload": { "plan": plan.id }, "items": rows,
        }),
        json!({ "simple_text": "To do" }),
    ));

    // Setting up: hidden from Kid, and from Senior where it adds clutter.
    if !plan.items.is_empty() {
        let manage: Vec<Value> = plan
            .items
            .iter()
            .map(|i| {
                ui::with(
                    ui::item(&i.id, &i.text),
                    json!({ "actions": [ui::with(
                        ui::action_button(
                            "Remove",
                            "remove_item",
                            json!({ "plan": plan.id, "item": i.id }),
                        ),
                        json!({ "style": "danger", "confirm": "Remove this item?" }),
                    )] }),
                )
            })
            .collect();
        children.push(ui::with(
            ui::section("Remove items", vec![ui::list(manage, "No items")]),
            json!({ "hide_in": KID_SENIOR }),
        ));
    }
    children.push(ui::with(
        ui::form(
            "add_item",
            "Add to the checklist",
            vec![
                ui::with(
                    ui::field("text", "What needs doing?", "text"),
                    json!({ "required": true, "max_length": MAX_ITEM_CHARS }),
                ),
                ui::with(
                    ui::field("due", "Do it by", "date"),
                    json!({ "help": "A date adds a reminder to Home and your calendar." }),
                ),
            ],
        ),
        json!({ "title": "Add a step", "payload": { "plan": plan.id }, "hide_in": KID_SENIOR }),
    ));

    children.push(ideas_section(&plan, model::ideas(&plan.id)?));

    let fields = match plan.kind {
        Kind::Birthday => birthday_fields(Some(&plan)),
        Kind::Trip => trip_fields(Some(&plan)),
    };
    children.push(ui::with(
        ui::form("update_plan", "Save", fields),
        json!({ "title": "Change the plan", "payload": { "plan": plan.id }, "hide_in": KID_SENIOR }),
    ));
    children.push(ui::with(
        ui::action_button(
            "Remove this plan",
            "remove_plan",
            json!({ "plan": plan.id }),
        ),
        json!({
            "style": "danger",
            "confirm": "Remove this plan, its checklist and its reminders?",
            "hide_in": KID_SENIOR,
        }),
    ));
    children.push(ui::view_button("Back", "home", json!({})));
    Ok(ui::page(&plan.title, children))
}

/// Splits research text into pieces a callout can hold, at paragraph breaks.
fn chunks(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let para: String = para.chars().take(CHUNK_CHARS).collect();
        match out.last_mut() {
            Some(last) if last.chars().count() + para.chars().count() + 2 <= CHUNK_CHARS => {
                last.push_str("\n\n");
                last.push_str(&para);
            }
            _ => out.push(para),
        }
    }
    out.truncate(MAX_CHUNKS);
    out
}

fn ideas_section(plan: &Plan, ideas: Option<Ideas>) -> Value {
    let ask = |label: &str| ui::action_button(label, "ask_ideas", json!({ "plan": plan.id }));
    let what = match plan.kind {
        Kind::Birthday => "party ideas",
        Kind::Trip => "an itinerary",
    };
    let body = match ideas {
        None => vec![
            ui::callout(
                "info",
                &format!(
                    "Search the web for {what}. Only general facts are sent, such as an age, what they like, a place, a month and a rounded budget. Never a name."
                ),
            ),
            ask("Find ideas"),
        ],
        Some(i) if i.state == "pending" => {
            vec![ui::pending("Looking for ideas. This can take a minute.")]
        }
        Some(ideas) if ideas.state == "ok" => {
            let mut v: Vec<Value> = chunks(&ideas.text)
                .iter()
                .map(|c| ui::callout("info", c))
                .collect();
            if ideas.sources.is_empty() {
                v.push(ui::callout(
                    "warning",
                    "No sources came with this answer, so treat it as unchecked.",
                ));
            } else {
                v.push(json!({
                    "type": "sources", "title": "Where this came from",
                    "items": ideas.sources.iter()
                        .map(|(title, url)| json!({ "title": title, "url": url }))
                        .collect::<Vec<_>>(),
                }));
            }
            v.push(ui::callout(
                "disclaimer",
                "Check prices, opening times and dates at the source before you rely on them.",
            ));
            v.push(ask("Ask again"));
            v
        }
        Some(_) => vec![
            ui::callout(
                "info",
                "Ideas from the web are not available right now. The checklist above still works.",
            ),
            ask("Try again"),
        ],
    };
    ui::with(
        ui::section("Ideas", body),
        json!({ "hide_in": KID, "simple_text": "Ideas" }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_research_text_is_split_at_paragraphs() {
        let para = "x".repeat(1000);
        let text = format!("{para}\n\n{para}\n\nshort");
        let c = chunks(&text);
        assert_eq!(c.len(), 2);
        assert!(c.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        assert!(chunks("").is_empty());
    }

    #[test]
    fn days_read_plainly() {
        assert_eq!(days_text(0), "today");
        assert_eq!(days_text(1), "tomorrow");
        assert_eq!(days_text(12), "in 12 days");
        assert_eq!(days_text(-3), "3 days ago");
    }
}
