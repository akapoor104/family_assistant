//! Builders for screen descriptions (`schemas/view.schema.json`), summary
//! cards and action results.
//!
//! They return plain JSON, so anything not covered here can be written with
//! [`json!`](crate::json) directly. Optional properties (`hide_in`,
//! `simple_text`, `status`, ...) are added with [`with`].

use serde_json::{Map, Value, json};

/// Summary and card status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// All fine.
    Ok,
    /// Something to look at.
    Attention,
    /// Needs action now.
    Urgent,
    /// Nothing to report.
    None,
}

impl Status {
    /// The JSON value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Attention => "attention",
            Self::Urgent => "urgent",
            Self::None => "none",
        }
    }
}

/// Adds or replaces properties on a component, for example
/// `with(stat("Walks", 4), json!({ "hide_in": ["kid"] }))`.
#[must_use]
pub fn with(mut component: Value, extra: Value) -> Value {
    if let (Some(target), Value::Object(extra)) = (component.as_object_mut(), extra) {
        for (k, v) in extra {
            target.insert(k, v);
        }
    }
    component
}

/// The root of every screen.
#[must_use]
pub fn page(title: &str, children: Vec<Value>) -> Value {
    json!({ "type": "page", "title": title, "children": children })
}

/// A titled group.
#[must_use]
pub fn section(title: &str, children: Vec<Value>) -> Value {
    json!({ "type": "section", "title": title, "children": children })
}

/// A box with an optional title and a status colour.
#[must_use]
pub fn card(title: Option<&str>, status: Status, children: Vec<Value>) -> Value {
    let mut c = json!({ "type": "card", "status": status.as_str(), "children": children });
    if let Some(title) = title {
        c["title"] = json!(title);
    }
    c
}

/// One number or short value with a label.
#[must_use]
pub fn stat(label: &str, value: impl Into<Value>) -> Value {
    json!({ "type": "stat", "label": label, "value": value.into() })
}

/// Rows of items. Build items with [`item`].
#[must_use]
pub fn list(items: Vec<Value>, empty_text: &str) -> Value {
    json!({ "type": "list", "items": items, "empty_text": empty_text })
}

/// A list row. Add `subtitle`, `status`, `view`/`params` or `actions` with [`with`].
#[must_use]
pub fn item(id: &str, title: &str) -> Value {
    json!({ "id": id, "title": title })
}

/// A button that runs an action with a payload.
#[must_use]
pub fn action_button(label: &str, action: &str, payload: Value) -> Value {
    json!({ "type": "button", "label": label, "action": action, "payload": payload })
}

/// A button that opens another view of this plugin.
#[must_use]
pub fn view_button(label: &str, view: &str, params: Value) -> Value {
    json!({ "type": "button", "label": label, "view": view, "params": params })
}

/// A form that submits its fields (plus `payload`) to `action`. Build fields
/// with [`field`].
#[must_use]
pub fn form(action: &str, submit_label: &str, fields: Vec<Value>) -> Value {
    json!({ "type": "form", "action": action, "submit_label": submit_label, "fields": fields })
}

/// A form field. `kind` is one of `text`, `number`, `money`, `date`,
/// `select`, `toggle`, `slider`, `longtext`, `upload`.
#[must_use]
pub fn field(name: &str, label: &str, kind: &str) -> Value {
    json!({ "name": name, "label": label, "kind": kind })
}

/// Tickable items; ticking runs `action` with `item` and `checked`.
/// Items are `(id, label, checked)`.
#[must_use]
pub fn checklist(action: &str, items: &[(&str, &str, bool)]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|(id, label, checked)| json!({ "id": id, "label": label, "checked": checked }))
        .collect();
    json!({ "type": "checklist", "action": action, "items": items })
}

/// Info, tip, warning or disclaimer text.
#[must_use]
pub fn callout(kind: &str, text: &str) -> Value {
    json!({ "type": "callout", "kind": kind, "text": text })
}

/// A friendly empty state, with an optional first button.
#[must_use]
pub fn empty(title: &str, button: Option<Value>) -> Value {
    let mut e = json!({ "type": "empty", "title": title });
    if let Some(button) = button {
        e["button"] = button;
    }
    e
}

/// Progress toward a goal.
#[must_use]
pub fn progress(label: &str, value: f64, max: f64) -> Value {
    json!({ "type": "progress", "label": label, "value": value, "max": max })
}

/// "Working on it" while an asynchronous result is pending.
#[must_use]
pub fn pending(text: &str) -> Value {
    json!({ "type": "pending", "text": text })
}

/// A short action result: saved, with a message.
#[must_use]
pub fn done(message: &str) -> Value {
    json!({ "ok": true, "message": message })
}

/// A short action result that then opens a view.
#[must_use]
pub fn done_then(message: &str, view: &str, params: Value) -> Value {
    json!({ "ok": true, "message": message, "view": view, "params": params })
}

/// A summary card. Metrics are `(label, value)`; only `safe_fields` content.
#[must_use]
pub fn summary(status: Status, headline: &str, metrics: Vec<(&str, String)>) -> Value {
    let metrics: Vec<Value> = metrics
        .into_iter()
        .map(|(label, value)| json!({ "label": label, "value": value }))
        .collect();
    let mut card = Map::new();
    card.insert("status".into(), json!(status.as_str()));
    card.insert("headline".into(), json!(headline));
    if !metrics.is_empty() {
        card.insert("metrics".into(), Value::Array(metrics));
    }
    Value::Object(card)
}

#[cfg(test)]
mod tests {
    use fa_contract::{Schema, validate};

    use super::*;

    #[test]
    fn builders_produce_valid_screens() {
        let screen = page(
            "Notes",
            vec![
                section(
                    "Open",
                    vec![
                        with(stat("Open notes", 2), json!({ "hide_in": ["hub"] })),
                        list(
                            vec![with(
                                item("n1", "Buy milk"),
                                json!({ "actions": [action_button("Done", "toggle", json!({ "id": "n1" }))] }),
                            )],
                            "No notes",
                        ),
                    ],
                ),
                card(
                    Some("Add"),
                    Status::None,
                    vec![form(
                        "add_note",
                        "Add",
                        vec![with(
                            field("text", "Note", "text"),
                            json!({ "required": true }),
                        )],
                    )],
                ),
                checklist("tick", &[("a", "First", false)]),
                callout("tip", "Notes are private to you unless shared."),
                empty("Nothing yet", Some(view_button("Start", "home", json!({})))),
                progress("Done", 1.0, 3.0),
                pending("Thinking…"),
            ],
        );
        validate(Schema::View, &screen).unwrap();
        validate(Schema::ActionResult, &done("Saved")).unwrap();
        validate(Schema::ActionResult, &done_then("Saved", "home", json!({}))).unwrap();
        validate(Schema::ActionResult, &screen).unwrap();
        validate(
            Schema::SummaryCard,
            &summary(Status::Attention, "2 open", vec![("Open", "2".into())]),
        )
        .unwrap();
        validate(
            Schema::SummaryCard,
            &summary(Status::Ok, "None open", vec![]),
        )
        .unwrap();
    }
}
