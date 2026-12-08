//! Actions: what happens when a member submits a form or presses a button.
//!
//! Every action validates its input first (ids, lengths, numbers, dates),
//! then writes records with a data class. Consent is not checked here: the
//! server decides who may call an action (CLAUDE.md rule 4). The one rule
//! kept here is about the plugin's own design: a child keeps a wish list and
//! nothing else (DECISIONS 520).

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::model::{self, Mode, Need, Price, ShortItem};
use crate::outbound;
use crate::research;

const MAX_LABEL_CHARS: usize = 60;
const MAX_TITLE_CHARS: usize = 100;
const MAX_TEXT_CHARS: usize = 300;
const MAX_NEEDS: usize = 200;
const MAX_OPTIONS_PER_NEED: usize = 50;
const MAX_PRICES_PER_NEED: usize = 200;
const MAX_MONEY: f64 = 1_000_000.0;
/// A gift is due this many days before the date it is needed.
const GIFT_LEAD_DAYS: i64 = 5;

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    if cx.is_system() {
        return Err(Error::invalid("actions need a member"));
    }
    let child = cx.role == "child";
    // A child keeps a wish list: adding a wish, and removing or closing one.
    let allowed_for_child = matches!(name, "add_need" | "close_need" | "remove_need");
    if child && !allowed_for_child {
        return Err(Error::Denied(
            "a wish list is all a child keeps here".into(),
        ));
    }
    match name {
        "add_need" => add_need(cx, payload, child),
        "update_need" => update_need(cx, payload),
        "add_option" => add_option(cx, payload),
        "remove_option" => remove_option(payload),
        "choose_option" => choose_option(cx, payload),
        "add_price" => add_price(cx, payload),
        "request_research" => request_research(cx, payload),
        "plan_buy" => plan_buy(cx, payload),
        "mark_bought" => mark_bought(cx, payload),
        "close_need" => close_need(payload),
        "remove_need" => remove_need(payload),
        _ => Err(Error::invalid("unknown action")),
    }
}

// ----- input checks ---------------------------------------------------------

fn id_field<'a>(payload: &'a Value, key: &str) -> Result<&'a str> {
    let id = payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("{key} is required")))?;
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::invalid("id is malformed"));
    }
    Ok(id)
}

/// A trimmed text field, `""` when absent.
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

/// A number sent as a number or as text; absent or empty is `None`.
fn number(payload: &Value, key: &str) -> Result<Option<f64>> {
    let n = match payload.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(None),
        Some(Value::String(s)) => s.trim().trim_start_matches('$').parse().ok(),
        Some(_) => None,
    };
    match n {
        Some(n) if n.is_finite() && n > 0.0 && n <= MAX_MONEY => Ok(Some(n)),
        _ => Err(Error::invalid(format!("{key} is not a usable amount"))),
    }
}

fn age(payload: &Value) -> Result<Option<u32>> {
    let raw = match payload.get("age") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(None),
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(_) => None,
    };
    match raw.and_then(|a| u32::try_from(a).ok()) {
        Some(a) if a <= 120 => Ok(Some(a)),
        _ => Err(Error::invalid("age must be a whole number up to 120")),
    }
}

/// An optional date, `YYYY-MM-DD`.
fn date_field(payload: &Value, key: &str) -> Result<Option<String>> {
    let s = text(payload, key, 10)?;
    if s.is_empty() {
        return Ok(None);
    }
    Date::parse(s)
        .map(|d| Some(d.text()))
        .ok_or_else(|| Error::invalid(format!("{key} is not a date")))
}

fn category_field(payload: &Value) -> Result<Option<&'static str>> {
    let c = text(payload, "category", 20)?;
    if c.is_empty() || c == "auto" {
        return Ok(None);
    }
    outbound::CATEGORIES
        .iter()
        .copied()
        .find(|k| *k == c)
        .map(Some)
        .ok_or_else(|| Error::invalid("category is not one of the list"))
}

fn load_need(payload: &Value, key: &str) -> Result<Need> {
    model::need(id_field(payload, key)?)?.ok_or_else(|| Error::invalid("that need is gone"))
}

// ----- needs ----------------------------------------------------------------

/// The date a "Choose a gift" task falls due: a few days before the date
/// it is needed, but never in the past.
pub fn gift_due(needed_by: &str, today: &str) -> String {
    match (Date::parse(needed_by), Date::parse(today)) {
        (Some(by), Some(today)) => {
            let due = Date::from_day_number(by.day_number() - GIFT_LEAD_DAYS);
            due.max(today).text()
        }
        _ => needed_by.to_owned(),
    }
}

/// Creates or updates the gift's tasks to match the need.
pub fn sync_gift_tasks(cx: &Ctx, need: &Need) {
    if need.mode != Mode::Gift {
        return;
    }
    let src = format!("need:{}", need.id);
    match (need.status.as_str(), need.needed_by.as_deref()) {
        ("open", by) => model::sync_task(
            &src,
            "Choose a gift",
            by.map(|b| gift_due(b, cx.today())).as_deref(),
            &need.id,
        ),
        ("chosen", by) => {
            model::finish_task(&src, false);
            model::sync_task(&format!("buy:{}", need.id), "Buy the gift", by, &need.id);
        }
        _ => {}
    }
}

fn add_need(cx: &Ctx, payload: &Value, child: bool) -> Result<Value> {
    let mode = if child {
        Mode::Wish
    } else {
        Mode::parse(text(payload, "mode", 10)?).ok_or_else(|| Error::invalid("mode is required"))?
    };
    if model::needs()?.len() >= MAX_NEEDS {
        return Err(Error::invalid("too many needs; close some first"));
    }
    let item = text(payload, "item", MAX_TITLE_CHARS)?;
    if mode != Mode::Gift && item.is_empty() {
        return Err(Error::invalid("say what it is"));
    }
    let source = match text(payload, "source", 10)? {
        "intake" => "intake",
        _ => "manual",
    };
    let needed_by = date_field(payload, "needed_by")?;
    if let Some(d) = &needed_by
        && d.as_str() < cx.today()
    {
        return Err(Error::invalid("needed_by is in the past"));
    }
    let need = Need {
        id: model::next_id("n")?,
        mode,
        label: text(payload, "label", MAX_LABEL_CHARS)?.to_owned(),
        person: None,
        plan: None,
        occasion_date: None,
        age: if mode == Mode::Gift {
            age(payload)?
        } else {
            None
        },
        interests: text(payload, "interests", MAX_TEXT_CHARS)?.to_owned(),
        budget_max: number(payload, "budget")?,
        category: category_field(payload)?.unwrap_or("other").to_owned(),
        item: item.to_owned(),
        note: text(payload, "note", MAX_TEXT_CHARS)?.to_owned(),
        target: number(payload, "target")?,
        needed_by,
        status: "open".to_owned(),
        source: source.to_owned(),
        created: cx.today().to_owned(),
        pending: None,
        research: None,
        research_note: String::new(),
        question: String::new(),
    };
    model::save_need(&need)?;
    sync_gift_tasks(cx, &need);
    Ok(ui::done_then("Added", "need", json!({ "id": need.id })))
}

fn update_need(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut need = load_need(payload, "id")?;
    let has = |k: &str| payload.get(k).is_some();
    if has("label") {
        need.label = text(payload, "label", MAX_LABEL_CHARS)?.to_owned();
    }
    if has("age") && need.mode == Mode::Gift {
        need.age = age(payload)?;
    }
    if has("interests") {
        need.interests = text(payload, "interests", MAX_TEXT_CHARS)?.to_owned();
    }
    if has("budget") {
        need.budget_max = number(payload, "budget")?;
    }
    if has("target") {
        need.target = number(payload, "target")?;
    }
    if has("category") {
        need.category = category_field(payload)?.unwrap_or("other").to_owned();
    }
    if has("item") && need.mode != Mode::Gift {
        let item = text(payload, "item", MAX_TITLE_CHARS)?;
        if item.is_empty() {
            return Err(Error::invalid("say what it is"));
        }
        need.item = item.to_owned();
    }
    if has("note") {
        need.note = text(payload, "note", MAX_TEXT_CHARS)?.to_owned();
    }
    if has("needed_by") {
        need.needed_by = date_field(payload, "needed_by")?;
    }
    model::save_need(&need)?;
    sync_gift_tasks(cx, &need);
    Ok(ui::done("Saved"))
}

fn request_research(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut need = load_need(payload, "need")?;
    if !need.is_open() || need.mode == Mode::Wish {
        return Err(Error::invalid("nothing to research for this"));
    }
    research::request(cx, &mut need)
}

fn close_need(payload: &Value) -> Result<Value> {
    let mut need = load_need(payload, "id")?;
    need.status = "closed".to_owned();
    need.pending = None;
    model::save_need(&need)?;
    model::finish_task(&format!("need:{}", need.id), true);
    model::finish_task(&format!("buy:{}", need.id), true);
    Ok(ui::done_then("Closed", "home", json!({})))
}

fn remove_need(payload: &Value) -> Result<Value> {
    let need = load_need(payload, "id")?;
    model::remove_need(&need)?;
    Ok(ui::done_then("Removed", "home", json!({})))
}

// ----- shortlist and prices -------------------------------------------------

/// The category of a shortlist item: the member's choice, else the decision
/// ladder (given only the cleaned item words), else `other`.
fn category_of(payload: &Value, title: &str, need: &Need) -> Result<String> {
    if let Some(c) = category_field(payload)? {
        return Ok(c.to_owned());
    }
    if need.category != "other" {
        return Ok(need.category.clone());
    }
    let words = outbound::clean_phrase(title, &outbound::forbidden_words(&[&need.label]));
    if words.is_empty() {
        return Ok("other".to_owned());
    }
    let picked = decide::classify(
        "Which category fits this item?",
        &outbound::CATEGORIES,
        &json!({ "item": words }),
        DataClass::Public,
    );
    Ok(match picked {
        Ok(c) => outbound::category_or_other(&c).to_owned(),
        Err(e) if e.is_unavailable() => "other".to_owned(),
        Err(e) => return Err(e),
    })
}

fn add_option(cx: &Ctx, payload: &Value) -> Result<Value> {
    let need = load_need(payload, "need")?;
    if need.mode != Mode::Gift || !need.is_open() {
        return Err(Error::invalid("ideas go on an open gift"));
    }
    let title = text(payload, "title", MAX_TITLE_CHARS)?;
    if title.is_empty() {
        return Err(Error::invalid("title is required"));
    }
    if model::options(&need.id)?.len() >= MAX_OPTIONS_PER_NEED {
        return Err(Error::invalid("too many ideas on this gift"));
    }
    let found_on = date_field(payload, "found_on")?;
    if found_on.as_deref().is_some_and(|d| d > cx.today()) {
        return Err(Error::invalid("found_on is in the future"));
    }
    let price = number(payload, "price")?;
    let item = ShortItem {
        id: model::next_id("o")?,
        need: need.id.clone(),
        title: title.to_owned(),
        reason: text(payload, "reason", MAX_TEXT_CHARS)?.to_owned(),
        price,
        place: text(payload, "place", MAX_LABEL_CHARS)?.to_owned(),
        // A price is "found on" a day; with a price and no day it is today.
        found_on: found_on.or_else(|| price.map(|_| cx.today().to_owned())),
        category: category_of(payload, title, &need)?,
        chosen: false,
        bought_on: None,
    };
    model::save_option(&need, &item)?;
    Ok(ui::done_then(
        "Idea added",
        "need",
        json!({ "id": need.id }),
    ))
}

fn remove_option(payload: &Value) -> Result<Value> {
    let item = model::option(id_field(payload, "id")?)?
        .ok_or_else(|| Error::invalid("that idea is gone"))?;
    store::delete(model::OPTIONS, &item.id)?;
    Ok(ui::done_then("Removed", "need", json!({ "id": item.need })))
}

fn add_price(cx: &Ctx, payload: &Value) -> Result<Value> {
    let need = load_need(payload, "need")?;
    if need.mode != Mode::Bargain || !need.is_open() {
        return Err(Error::invalid("prices go on an open bargain watch"));
    }
    let price = number(payload, "price")?.ok_or_else(|| Error::invalid("price is required"))?;
    let date = date_field(payload, "date")?.unwrap_or_else(|| cx.today().to_owned());
    if date.as_str() > cx.today() {
        return Err(Error::invalid("a price cannot be seen in the future"));
    }
    if model::prices(&need.id)?.len() >= MAX_PRICES_PER_NEED {
        return Err(Error::invalid("too many prices; close this watch"));
    }
    let p = Price {
        id: model::next_id("p")?,
        need: need.id.clone(),
        date,
        price,
        place: text(payload, "place", MAX_LABEL_CHARS)?.to_owned(),
    };
    model::save_price(&need, &p)?;
    Ok(ui::done_then(
        "Price saved",
        "need",
        json!({ "id": need.id }),
    ))
}

// ----- buying ---------------------------------------------------------------

/// The item as it goes into an event: plain lowercase words only, or the
/// category when none are left. Never a name (DECISIONS 522).
fn event_item(title: &str, category: &str, need: &Need) -> String {
    let words = outbound::clean_phrase(title, &outbound::forbidden_words(&[&need.label]));
    if words.is_empty() {
        category.to_owned()
    } else {
        words
    }
}

fn publish_planned(item: &str, category: &str, band: Option<&str>, needed_by: Option<&str>) {
    let mut payload = json!({ "item": item, "category": category });
    if let Some(b) = band {
        payload["estimate_band"] = json!(b);
    }
    if let Some(d) = needed_by {
        payload["needed_by"] = json!(d);
    }
    if let Err(e) = bus::publish(model::TOPIC_PLANNED, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {}: {e}", model::TOPIC_PLANNED));
    }
}

fn choose_option(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut item = model::option(id_field(payload, "id")?)?
        .ok_or_else(|| Error::invalid("that idea is gone"))?;
    let mut need = model::need(&item.need)?.ok_or_else(|| Error::invalid("that need is gone"))?;
    if need.mode != Mode::Gift || !need.is_open() {
        return Err(Error::invalid("this gift is already settled"));
    }
    if item.chosen {
        return Ok(ui::done("Already chosen"));
    }
    for other in model::options(&need.id)? {
        if other.chosen {
            let mut other = other;
            other.chosen = false;
            model::save_option(&need, &other)?;
        }
    }
    item.chosen = true;
    model::save_option(&need, &item)?;
    need.status = "chosen".to_owned();
    model::save_need(&need)?;
    sync_gift_tasks(cx, &need);
    let band = item
        .price
        .or(need.budget_max)
        .map(|p| outbound::budget_band(p));
    publish_planned(
        &event_item(&item.title, &item.category, &need),
        &item.category,
        band,
        need.needed_by.as_deref(),
    );
    Ok(ui::done_then("Chosen", "need", json!({ "id": need.id })))
}

fn plan_buy(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut need = load_need(payload, "need")?;
    if need.mode != Mode::Bargain || !need.is_open() {
        return Err(Error::invalid("nothing to plan for this"));
    }
    if need.status == "chosen" {
        return Ok(ui::done("Already planned"));
    }
    need.status = "chosen".to_owned();
    model::save_need(&need)?;
    let _ = cx;
    let category = outbound::category_or_other(&need.category);
    publish_planned(
        &event_item(&need.item, category, &need),
        category,
        need.target.map(|t| outbound::budget_band(t)),
        need.needed_by.as_deref(),
    );
    Ok(ui::done("Planned"))
}

fn mark_bought(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut need = load_need(payload, "need")?;
    if !need.is_open() {
        return Err(Error::invalid("already settled"));
    }
    let paid = number(payload, "price")?;
    let (title, category, price) = if need.mode == Mode::Gift {
        let options = model::options(&need.id)?;
        let wanted = payload.get("option").and_then(Value::as_str);
        let mut item = options
            .into_iter()
            .find(|o| wanted.map_or(o.chosen, |w| o.id == w))
            .ok_or_else(|| Error::invalid("choose an idea first"))?;
        item.bought_on = Some(cx.today().to_owned());
        item.chosen = true;
        model::save_option(&need, &item)?;
        (
            item.title.clone(),
            item.category.clone(),
            paid.or(item.price),
        )
    } else {
        (
            need.item.clone(),
            outbound::category_or_other(&need.category).to_owned(),
            paid,
        )
    };
    let id = model::next_id("b")?;
    store::put(
        model::BOUGHT,
        &id,
        &json!({ "need": need.id, "item": title, "category": category, "date": cx.today(), "price": price }),
        need.put_opts(),
    )?;
    need.status = "bought".to_owned();
    need.pending = None;
    model::save_need(&need)?;
    model::finish_task(&format!("need:{}", need.id), false);
    model::finish_task(&format!("buy:{}", need.id), false);
    let payload = json!({ "item": event_item(&title, &category, &need), "category": category, "date": cx.today() });
    if let Err(e) = bus::publish(model::TOPIC_MADE, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {}: {e}", model::TOPIC_MADE));
    }
    Ok(ui::done_then("Marked as bought", "home", json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gift_falls_due_a_few_days_before_and_never_in_the_past() {
        assert_eq!(gift_due("2027-03-14", "2027-03-01"), "2027-03-09");
        assert_eq!(gift_due("2027-03-14", "2027-03-12"), "2027-03-12");
        assert_eq!(gift_due("2027-03-03", "2027-02-20"), "2027-02-26");
        assert_eq!(gift_due("2027-03-03", "2027-02-27"), "2027-02-27");
    }

    #[test]
    fn amounts_are_checked() {
        assert_eq!(number(&json!({ "p": "$12.5" }), "p").unwrap(), Some(12.5));
        assert_eq!(number(&json!({ "p": "" }), "p").unwrap(), None);
        assert_eq!(number(&json!({}), "p").unwrap(), None);
        assert!(number(&json!({ "p": -1 }), "p").is_err());
        assert!(number(&json!({ "p": 0 }), "p").is_err());
        assert!(number(&json!({ "p": "lots" }), "p").is_err());
        assert!(number(&json!({ "p": 2_000_000 }), "p").is_err());
    }

    #[test]
    fn ages_are_checked() {
        assert_eq!(age(&json!({ "age": "10" })).unwrap(), Some(10));
        assert_eq!(age(&json!({ "age": 0 })).unwrap(), Some(0));
        assert_eq!(age(&json!({})).unwrap(), None);
        assert!(age(&json!({ "age": 200 })).is_err());
        assert!(age(&json!({ "age": -3 })).is_err());
    }
}
