//! Template plugin: a short list of notes.
//!
//! Shows the shape every plugin follows: `render` builds screens from
//! records, `action` validates input and writes records with a data class,
//! `summary` reports only the manifest's `safe_fields`. Copy this folder to
//! start a new plugin (see README.md).

use fa_plugin_sdk::prelude::*;

/// Longest note, in characters.
const MAX_NOTE_CHARS: usize = 300;
/// Most notes kept per member.
const MAX_NOTES: usize = 200;

const NOTES: &str = "notes";

struct Template;

impl Plugin for Template {
    const NAME: &'static str = "Notes";

    fn render(cx: &Ctx, view: &str, params: &Value) -> Result<Value> {
        match view {
            "home" => home(cx),
            "note" => note(params),
            _ => Err(Error::invalid("unknown view")),
        }
    }

    fn action(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
        match name {
            "add_note" => add_note(cx, payload),
            "toggle_note" => toggle_note(cx, payload),
            "delete_note" => {
                let id = note_id(payload)?;
                store::delete(NOTES, id)?;
                Ok(ui::done_then("Note deleted", "home", json!({})))
            }
            _ => Err(Error::invalid("unknown action")),
        }
    }

    fn summary(_cx: &Ctx) -> Result<Value> {
        // Only the count (the manifest's safe field), never the note text.
        let open = store::query(NOTES, &Filter::new().eq("done", false).limit(1000))?.len();
        let (status, headline) = match open {
            0 => (Status::Ok, "No open notes".to_owned()),
            1 => (Status::Attention, "1 open note".to_owned()),
            n => (Status::Attention, format!("{n} open notes")),
        };
        Ok(ui::summary(
            status,
            &headline,
            vec![("Open notes", open.to_string())],
        ))
    }
}

fa_plugin_sdk::plugin!(Template);

fn home(cx: &Ctx) -> Result<Value> {
    let notes = store::query(
        NOTES,
        &Filter::new().order_by("done").order_by_desc("$created_at"),
    )?;
    let add = ui::form(
        "add_note",
        "Add",
        vec![ui::with(
            ui::field("text", "New note", "text"),
            json!({ "required": true, "max_length": MAX_NOTE_CHARS, "placeholder": "Buy milk" }),
        )],
    );
    if notes.is_empty() {
        return Ok(ui::page(
            "Notes",
            vec![ui::empty("No notes yet", None), add],
        ));
    }
    let items = notes
        .iter()
        .map(|n| {
            let done = n.body.get("done").and_then(Value::as_bool).unwrap_or(false);
            let toggle = if done { "Reopen" } else { "Done" };
            ui::with(
                ui::item(&n.id, n.str("text")),
                json!({
                    "status": if done { "ok" } else { "none" },
                    "subtitle": if done { "Done" } else { "Open" },
                    "view": "note",
                    "params": { "id": n.id },
                    "actions": [ui::action_button(toggle, "toggle_note", json!({ "id": n.id }))]
                }),
            )
        })
        .collect();
    let open = notes
        .iter()
        .filter(|n| n.body.get("done") == Some(&json!(false)))
        .count();
    let simple = if cx.wants_simple() {
        "Your list"
    } else {
        "Notes, newest first"
    };
    Ok(ui::page(
        "Notes",
        vec![
            ui::with(ui::stat("Open notes", open), json!({ "hide_in": ["kid"] })),
            ui::with(
                ui::section(simple, vec![ui::list(items, "No notes")]),
                json!({}),
            ),
            add,
        ],
    ))
}

fn note(params: &Value) -> Result<Value> {
    let id = note_id(params)?;
    let Some(n) = store::get(NOTES, id)? else {
        return Ok(ui::page(
            "Note",
            vec![ui::empty(
                "That note is gone",
                Some(ui::view_button("Back to notes", "home", json!({}))),
            )],
        ));
    };
    Ok(ui::page(
        "Note",
        vec![
            ui::card(None, Status::None, vec![ui::stat("Note", n.str("text"))]),
            ui::with(
                ui::action_button("Delete", "delete_note", json!({ "id": id })),
                json!({ "style": "danger", "confirm": "Delete this note?" }),
            ),
            ui::view_button("Back to notes", "home", json!({})),
        ],
    ))
}

fn note_id(payload: &Value) -> Result<&str> {
    let id = payload
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("id is required"))?;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::invalid("id is malformed"));
    }
    Ok(id)
}

fn add_note(cx: &Ctx, payload: &Value) -> Result<Value> {
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if text.is_empty() {
        return Err(Error::invalid("text is required"));
    }
    if text.chars().count() > MAX_NOTE_CHARS {
        return Err(Error::invalid("text is too long"));
    }
    if store::query(NOTES, &Filter::new().limit(1000))?.len() >= MAX_NOTES {
        return Err(Error::invalid("too many notes"));
    }
    // Ids come from a counter record: plugins have no random source or
    // clock of their own beyond ctx.now.
    let mut counter = store::get("meta", "counter")?
        .and_then(|r| r.body.get("next").and_then(Value::as_u64))
        .unwrap_or(1);
    let id = format!("n{counter}");
    counter += 1;
    store::put(
        "meta",
        "counter",
        &json!({ "next": counter }),
        Put::personal(),
    )?;
    store::put(
        NOTES,
        &id,
        &json!({ "text": text, "done": false, "added": cx.today() }),
        Put::personal(),
    )?;
    Ok(ui::done("Note added"))
}

fn toggle_note(cx: &Ctx, payload: &Value) -> Result<Value> {
    let id = note_id(payload)?;
    let Some(mut n) = store::get(NOTES, id)? else {
        return Err(Error::invalid("no such note"));
    };
    let done = n.body.get("done").and_then(Value::as_bool).unwrap_or(false);
    n.body["done"] = json!(!done);
    if done {
        n.body.as_object_mut().map(|b| b.remove("done_on"));
    } else {
        n.body["done_on"] = json!(cx.today());
    }
    store::put(NOTES, id, &n.body, Put::personal())?;
    Ok(ui::done(if done { "Note reopened" } else { "Note done" }))
}
