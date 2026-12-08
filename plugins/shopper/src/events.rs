//! `handle_event`: a birthday coming up, and a research answer.
//!
//! `event.birthday.upcoming` is published by `event-planner` for the owner
//! of a birthday plan and reaches that member's shopper (DECISIONS 463). Its
//! payload names no one: `person` (a member id, or the plan's own `p_`
//! reference), `date`, `age_turning` (optional), `days_ahead` and `plan`.
//! The plugin turns it into a gift need and a "Choose a gift" task. Delivery
//! is at least once, so a gift need is created once per person and date.

use fa_plugin_sdk::prelude::*;

use crate::actions;
use crate::dates::Date;
use crate::model::{self, Mode, Need};
use crate::research;

pub fn handle(cx: &Ctx, event: &Event) -> Result<()> {
    match event.topic.as_str() {
        model::TOPIC_BIRTHDAY => birthday(cx, event),
        model::TOPIC_RESULT => research::handle_result(cx, event),
        // Subscribed to nothing else; ignore anything unexpected.
        _ => Ok(()),
    }
}

/// A reference as the event carries it: a member id or a `p_` reference.
fn clean_ref(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    let ok =
        !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ok.then(|| s.to_owned())
}

fn birthday(cx: &Ctx, event: &Event) -> Result<()> {
    let p = &event.payload;
    let (Some(person), Some(date)) = (
        clean_ref(p.get("person")),
        p.get("date")
            .and_then(Value::as_str)
            .and_then(Date::parse)
            .map(Date::text),
    ) else {
        log::warn("a birthday event had no usable person or date");
        return Ok(());
    };
    // Nobody buys their own birthday gift, and a date gone by needs none.
    if person == cx.subject || date.as_str() < cx.today() {
        return Ok(());
    }
    // The same person and date once only, whatever the event id.
    let existing = model::needs()?;
    if existing.iter().any(|n| {
        n.mode == Mode::Gift
            && n.person.as_deref() == Some(person.as_str())
            && n.occasion_date.as_deref() == Some(date.as_str())
    }) {
        return Ok(());
    }
    // The payload says `age_turning`; the catalogue's example says `turning`.
    let age = ["age_turning", "turning"]
        .iter()
        .find_map(|k| p.get(*k).and_then(Value::as_u64))
        .and_then(|a| u32::try_from(a).ok())
        .filter(|a| *a <= 120);
    let need = Need {
        id: model::next_id("n")?,
        mode: Mode::Gift,
        label: String::new(),
        person: Some(person),
        plan: clean_ref(p.get("plan")),
        occasion_date: Some(date.clone()),
        age,
        interests: String::new(),
        budget_max: None,
        category: "other".to_owned(),
        item: String::new(),
        note: String::new(),
        target: None,
        needed_by: Some(date),
        status: "open".to_owned(),
        source: "birthday".to_owned(),
        created: cx.today().to_owned(),
        pending: None,
        research: None,
        research_note: String::new(),
        question: String::new(),
    };
    model::save_need(&need)?;
    actions::sync_gift_tasks(cx, &need);
    Ok(())
}
