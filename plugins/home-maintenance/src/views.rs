//! Screens: `render` builds a JSON tree from records; the shared renderer
//! draws it in the viewer's mode.
//!
//! Mode rules used here:
//! - The plugin is for adults, so Kid never opens it. Kid is still handled
//!   (`hide_in`) because a household screen can be shown on a shared device.
//! - Senior mode keeps the list of what to do and the "Done" buttons, with
//!   plainer wording (`simple_text`), and hides everything that edits the
//!   setup: the add and remove forms and buttons.
//! - Hub mode is read-only; the renderer draws no buttons or forms there.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Item, Job};
use crate::pack::Pack;

/// Modes in which setup forms and remove buttons are hidden.
const SETUP_HIDDEN: [&str; 2] = ["kid", "senior"];

/// Jobs due within this many days count as "coming up".
const SOON_DAYS: i64 = 14;
/// Most history lines on the item screen; the history view shows more.
const ITEM_HISTORY: u32 = 5;
const HISTORY_VIEW: u32 = 200;

pub fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
    match view {
        "home" => home(cx),
        "item" => item_view(cx, params),
        "history" => history_view(params),
        _ => Err(Error::invalid("unknown view")),
    }
}

/// The job's due date as a short sentence.
fn when(job: &Job, today: &str) -> String {
    match job.days_left(today) {
        Some(d) if d < 0 => format!("Overdue since {}", model::due_label(&job.next_due)),
        Some(0) => "Due today".to_owned(),
        _ => format!("Due {}", model::due_label(&job.next_due)),
    }
}

fn job_status(job: &Job, today: &str) -> Status {
    match job.days_left(today) {
        Some(d) if d < 0 => Status::Urgent,
        Some(d) if d <= 7 => Status::Attention,
        _ => Status::None,
    }
}

/// A list row for a job. `item_name` adds the item's name to the subtitle
/// (on the home screen, where jobs of many items are mixed).
fn job_row(job: &Job, item_name: Option<&str>, today: &str) -> Value {
    let mut subtitle = when(job, today);
    if let Some(name) = item_name {
        subtitle = format!("{name} · {subtitle}");
    }
    ui::with(
        ui::item(&job.id, &job.title),
        json!({
            "subtitle": subtitle,
            "note": job.schedule.describe(),
            "status": job_status(job, today).as_str(),
            "view": "item",
            "params": { "id": job.item },
            "actions": [ui::with(
                ui::action_button("Done", "mark_done", json!({ "job": job.id })),
                json!({ "style": "primary" }),
            )],
        }),
    )
}

fn home(cx: &Ctx) -> Result<Value> {
    let today = cx.today();
    let pack = Pack::load()?;
    let items = model::items()?;
    let jobs = model::jobs()?;
    let name_of = |id: &str| items.iter().find(|i| i.id == id).map(|i| i.name.as_str());

    let mut children = Vec::new();
    if let Some(notice) = pack.notice() {
        children.push(notice);
    }
    if items.is_empty() {
        children.push(ui::with(
            ui::empty("Nothing here yet", None),
            json!({ "text": "Add the things you look after, like the furnace or the dryer, and the care jobs will appear here." }),
        ));
        children.push(add_item_form(&pack));
        return Ok(page(children));
    }

    let overdue = jobs.iter().filter(|j| j.is_overdue(today)).count();
    let soon: Vec<&Job> = jobs
        .iter()
        .filter(|j| j.days_left(today).is_some_and(|d| d <= SOON_DAYS))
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
                    .map(|j| job_row(j, name_of(&j.item), today))
                    .collect(),
                "Nothing is due in the next two weeks.",
            )],
        ),
        json!({ "simple_text": "To do soon" }),
    ));

    let rows = items
        .iter()
        .map(|i| {
            let n = jobs.iter().filter(|j| j.item == i.id).count();
            ui::with(
                ui::item(&i.id, &i.name),
                json!({
                    "subtitle": if n == 1 { "1 job".to_owned() } else { format!("{n} jobs") },
                    "view": "item",
                    "params": { "id": i.id },
                }),
            )
        })
        .collect();
    children.push(ui::section(
        "Around the house",
        vec![ui::list(rows, "No items")],
    ));
    children.push(ui::view_button("What was done", "history", json!({})));
    children.push(add_item_form(&pack));
    Ok(page(children))
}

fn page(children: Vec<Value>) -> Value {
    ui::with(
        ui::page("Home maintenance", children),
        json!({ "subtitle": "Keeping the house in good shape", "simple_text": "Jobs around the house" }),
    )
}

/// The form that adds an item, with the data pack's kinds to start from.
fn add_item_form(pack: &Pack) -> Value {
    let mut options =
        vec![json!({ "value": "custom", "label": "Something else (no suggested jobs)" })];
    options.extend(
        pack.presets
            .iter()
            .map(|p| json!({ "value": p.key, "label": p.name })),
    );
    ui::with(
        ui::form(
            "add_item",
            "Add",
            vec![
                ui::with(
                    ui::field("kind", "What is it?", "select"),
                    json!({
                        "options": options,
                        "required": true,
                        "value": "custom",
                        "help": "Choosing a kind adds its usual care jobs. You can change or remove them.",
                    }),
                ),
                ui::with(
                    ui::field("name", "Name", "text"),
                    json!({
                        "max_length": crate::actions::MAX_NAME_CHARS,
                        "placeholder": "Hallway air conditioner",
                        "help": "Leave empty to use the kind's name.",
                    }),
                ),
            ],
        ),
        json!({ "title": "Add something to look after", "hide_in": SETUP_HIDDEN }),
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

fn item_view(cx: &Ctx, params: &Value) -> Result<Value> {
    let today = cx.today();
    // Opened with no (or a malformed) id: say so, like a deleted item.
    let Some(id) = crate::actions::id_field(params, "id").ok() else {
        return Ok(missing("Home item"));
    };
    let Some(item) = model::item(id)? else {
        return Ok(missing("Home item"));
    };
    let pack = Pack::load()?;
    let jobs: Vec<Job> = model::jobs()?
        .into_iter()
        .filter(|j| j.item == id)
        .collect();

    let mut children = Vec::new();
    let rows = jobs
        .iter()
        .map(|j| {
            let mut row = job_row(j, None, today);
            let last = j
                .last_done
                .as_deref()
                .map_or("Not done yet".to_owned(), |d| format!("Last done {}", model::due_label(d)));
            row["note"] = json!(format!("{} · {last}", j.schedule.describe()));
            // The row opens this same item, so drop the self-link.
            if let Some(r) = row.as_object_mut() {
                r.remove("view");
                r.remove("params");
            }
            row["actions"] = json!([
                ui::with(
                    ui::action_button("Done", "mark_done", json!({ "job": j.id })),
                    json!({ "style": "primary" }),
                ),
                ui::with(
                    ui::action_button("Remove", "remove_job", json!({ "job": j.id })),
                    json!({ "style": "danger", "confirm": "Remove this job?", "hide_in": SETUP_HIDDEN }),
                ),
            ]);
            row
        })
        .collect();
    children.push(ui::section(
        "Jobs",
        vec![ui::list(rows, "No jobs yet. Add one below.")],
    ));

    let entries = model::history(Some(id), ITEM_HISTORY)?;
    if !entries.is_empty() {
        children.push(ui::with(
            ui::section("Recently done", vec![timeline(&entries, false)]),
            json!({ "hide_in": ["kid"] }),
        ));
        children.push(ui::view_button(
            "Everything done for this item",
            "history",
            json!({ "item": id }),
        ));
    }

    children.push(add_job_form(&item, &pack));
    children.push(ui::with(
        ui::action_button("Remove this item", "remove_item", json!({ "item": id })),
        json!({
            "style": "danger",
            "confirm": "Remove this item and all of its jobs? What was done stays in the history.",
            "hide_in": SETUP_HIDDEN,
        }),
    ));
    children.push(ui::view_button("Back", "home", json!({})));
    Ok(ui::page(&item.name, children))
}

fn add_job_form(item: &Item, pack: &Pack) -> Value {
    let seasons: Vec<Value> = std::iter::once(json!({ "value": "none", "label": "Not seasonal" }))
        .chain(pack.seasons.iter().map(
            |(s, _)| json!({ "value": s, "label": format!("Once a year, at the start of {s}") }),
        ))
        .collect();
    ui::with(
        ui::form(
            "add_job",
            "Add job",
            vec![
                ui::with(
                    ui::field("title", "What needs doing?", "text"),
                    json!({ "required": true, "max_length": crate::actions::MAX_TITLE_CHARS, "placeholder": "Replace the filter" }),
                ),
                ui::with(
                    ui::field("count", "Repeat every", "number"),
                    json!({ "value": 3, "min": 1, "max": 120, "step": 1 }),
                ),
                ui::with(
                    ui::field("unit", "Weeks or months", "select"),
                    json!({
                        "options": [
                            { "value": "months", "label": "Months" },
                            { "value": "weeks", "label": "Weeks" },
                        ],
                        "value": "months",
                    }),
                ),
                ui::with(
                    ui::field("season", "Or by season", "select"),
                    json!({
                        "options": seasons,
                        "value": "none",
                        "help": "A season replaces the interval above.",
                    }),
                ),
                ui::with(
                    ui::field("first_due", "First due", "date"),
                    json!({ "help": "Leave empty to start one interval from today." }),
                ),
            ],
        ),
        json!({ "title": "Add a job", "payload": { "item": item.id }, "hide_in": SETUP_HIDDEN }),
    )
}

fn timeline(entries: &[model::Entry], with_item: bool) -> Value {
    let items: Vec<Value> = entries
        .iter()
        .map(|e| {
            let title = if with_item && !e.item_name.is_empty() {
                format!("{} ({})", e.title, e.item_name)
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
    let item = params.get("item").and_then(Value::as_str);
    if let Some(id) = item {
        crate::actions::check_id(id)?;
    }
    let entries = model::history(item, HISTORY_VIEW)?;
    let body = if entries.is_empty() {
        ui::empty("Nothing has been done yet", None)
    } else {
        timeline(&entries, item.is_none())
    };
    let back = match item {
        Some(id) => ui::view_button("Back", "item", json!({ "id": id })),
        None => ui::view_button("Back", "home", json!({})),
    };
    Ok(ui::page("What was done", vec![body, back]))
}
