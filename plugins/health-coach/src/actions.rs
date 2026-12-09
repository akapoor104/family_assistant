//! Actions: what happens when a member taps a button or submits a form.
//!
//! Every action validates its input first (ids, lengths, numbers, dates),
//! then writes records labelled `sensitive`. Consent is not checked here: the
//! server decides who may call an action (CLAUDE.md rule 4). The rules kept
//! here are the plugin's own design: a child's profile keeps kid-suitable
//! habits only.

use fa_plugin_sdk::prelude::*;

use crate::dates::{day_of, text_of};
use crate::events;
use crate::model::{
    self, Checkin, Habit, Kind, MAX_HABITS, Schedule, Settings, number, today_number,
};
use crate::stats;
use crate::who::Who;
use crate::wording;

const MAX_NAME_CHARS: usize = 40;
const MAX_AMOUNT: f64 = 1000.0;
/// A check-in may be added for today and this many days before it.
const CATCH_UP_DAYS: i64 = 6;

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    if let Some(result) = crate::sf().action(cx, name, payload)? {
        return Ok(result);
    }
    if cx.is_system() {
        return Err(Error::invalid("actions need a member"));
    }
    // A child using the plugin marks the profile as a child's, so a guardian
    // helping later sees the kid-suitable habits too.
    if cx.role == "child" && cx.is_own() {
        let s = model::settings()?;
        if !s.kid {
            model::save_settings(&Settings { kid: true, ..s })?;
        }
    }
    match name {
        "add_habit" => add_habit(cx, payload),
        "update_habit" => update_habit(payload),
        "remove_habit" => remove_habit(payload),
        "checkin" => checkin(cx, payload),
        "undo_checkin" => undo_checkin(cx, payload),
        "toggle_day" => toggle_day(cx, payload),
        "log_checkin" => log_checkin(cx, payload),
        "save_settings" => save_settings(cx, payload),
        _ => Err(Error::invalid("unknown action")),
    }
}

// ----- input checks ---------------------------------------------------------

fn current(cx: &Ctx) -> Result<(Settings, Who)> {
    let settings = model::settings()?;
    let health = crate::sf().latest_health()?.map(|s| s.file.data);
    let who = Who::new(cx, &settings, health.as_ref());
    Ok((settings, who))
}

fn id_field<'a>(payload: &'a Value, key: &str) -> Result<&'a str> {
    let id = payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("{key} is required")))?;
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(id)
    } else {
        Err(Error::invalid(format!("{key} is not valid")))
    }
}

/// A number from a JSON number or a typed number; `None` when absent or
/// empty.
fn num(payload: &Value, key: &str) -> Result<Option<f64>> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| Error::invalid(format!("{key} must be a number"))),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| Error::invalid(format!("{key} must be a number"))),
    }
}

fn amount(payload: &Value, key: &str) -> Result<Option<f64>> {
    match num(payload, key)? {
        Some(n) if n > 0.0 && n <= MAX_AMOUNT => Ok(Some(n)),
        Some(_) => Err(Error::invalid(format!("{key} is out of range"))),
        None => Ok(None),
    }
}

fn flag(payload: &Value, key: &str) -> Option<bool> {
    match payload.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => Some(matches!(s.as_str(), "true" | "on" | "yes")),
        _ => None,
    }
}

fn per_week(payload: &Value) -> Result<Option<u8>> {
    match num(payload, "per_week")? {
        Some(n) if (1.0..=7.0).contains(&n) && n.fract() == 0.0 => Ok(Some(n as u8)),
        Some(_) => Err(Error::invalid("days a week must be 1 to 7")),
        None => Ok(None),
    }
}

fn schedule(payload: &Value) -> Result<Option<Schedule>> {
    match payload.get("schedule").and_then(Value::as_str) {
        None | Some("") => Ok(None),
        Some(s) => Schedule::parse(s)
            .map(Some)
            .ok_or_else(|| Error::invalid("how often must be daily or weekly")),
    }
}

/// A habit's own name: short, one line, no control characters.
fn clean_name(s: &str) -> Result<String> {
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() || s.chars().count() > MAX_NAME_CHARS || s.chars().any(char::is_control) {
        return Err(Error::invalid("give the habit a short name"));
    }
    Ok(s)
}

fn check_kind(who: &Who, kind: Kind) -> Result<()> {
    let ok = if who.kid {
        kind.kid_ok()
    } else {
        kind.adult_ok()
    };
    if ok {
        Ok(())
    } else {
        Err(Error::invalid("that habit is not offered here"))
    }
}

/// A new habit with the kind's starting numbers, overridden by `payload`.
fn build(cx: &Ctx, who: &Who, kind: Kind, payload: &Value) -> Result<Habit> {
    check_kind(who, kind)?;
    let name = if kind == Kind::Custom {
        clean_name(payload.get("name").and_then(Value::as_str).unwrap_or(""))?
    } else {
        String::new()
    };
    let (default_schedule, default_per_week) = kind.default_schedule();
    let target = amount(payload, "target")?.unwrap_or_else(|| kind.default_target(who.kid));
    if kind == Kind::Sleep && target > 24.0 {
        return Err(Error::invalid("hours must be 24 or fewer"));
    }
    let sched = schedule(payload)?.unwrap_or(default_schedule);
    let days = match sched {
        Schedule::Daily => 7,
        Schedule::Weekly => per_week(payload)?.unwrap_or(if default_per_week < 7 {
            default_per_week
        } else {
            3
        }),
    };
    // A child's habit is always a plain yes-or-no each day or a few days.
    Ok(Habit {
        id: model::next_id("hb")?,
        kind,
        name,
        target,
        schedule: sched,
        per_week: days,
        created: cx.today().to_owned(),
        milestone: 0,
        pending: None,
        wording: None,
        asked_day: String::new(),
    })
}

// ----- habits ---------------------------------------------------------------

fn add_habit(cx: &Ctx, payload: &Value) -> Result<Value> {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .and_then(Kind::parse)
        .ok_or_else(|| Error::invalid("kind is required"))?;
    let (_, who) = current(cx)?;
    let have = model::habits()?;
    if have.len() >= MAX_HABITS {
        return Err(Error::invalid("that is plenty of habits; remove one first"));
    }
    if kind != Kind::Custom && have.iter().any(|h| h.kind == kind) {
        return Ok(ui::done("You already have that habit"));
    }
    let h = build(cx, &who, kind, payload)?;
    model::save_habit(&h)?;
    Ok(ui::done_then("Habit added", "home", json!({})))
}

fn update_habit(payload: &Value) -> Result<Value> {
    let id = id_field(payload, "id")?;
    let mut h = model::habit(id)?.ok_or_else(|| Error::invalid("that habit is not here"))?;
    if let Some(t) = amount(payload, "target")? {
        if h.kind == Kind::Sleep && t > 24.0 {
            return Err(Error::invalid("hours must be 24 or fewer"));
        }
        h.target = t;
    }
    if let Some(s) = schedule(payload)? {
        h.schedule = s;
    }
    match h.schedule {
        Schedule::Daily => h.per_week = 7,
        Schedule::Weekly => {
            if let Some(d) = per_week(payload)? {
                h.per_week = d;
            } else if h.per_week == 7 {
                h.per_week = 3;
            }
        }
    }
    model::save_habit(&h)?;
    Ok(ui::done_then("Saved", "habit", json!({ "id": h.id })))
}

fn remove_habit(payload: &Value) -> Result<Value> {
    let id = id_field(payload, "id")?;
    let h = model::habit(id)?.ok_or_else(|| Error::invalid("that habit is not here"))?;
    model::remove_habit(&h)?;
    Ok(ui::done_then("Removed", "home", json!({})))
}

// ----- check-ins ------------------------------------------------------------

/// The day a check-in is for: today, or up to six days back.
fn day_for(cx: &Ctx, payload: &Value, key: &str) -> Result<String> {
    let today = today_number(cx);
    let Some(text) = payload.get(key).and_then(Value::as_str) else {
        return Ok(cx.today().to_owned());
    };
    let day = day_of(text).ok_or_else(|| Error::invalid("that is not a date"))?;
    if day > today || day < today - CATCH_UP_DAYS {
        return Err(Error::invalid("check-ins can be added for the last week"));
    }
    Ok(text_of(day))
}

fn existing(habit: &str, date: &str) -> Result<Option<f64>> {
    Ok(store::get(model::CHECKINS, &Checkin::id(habit, date))?
        .and_then(|r| r.body.get("amount").and_then(Value::as_f64)))
}

/// Records `amount` for a habit on a day and does what follows from it.
fn record(cx: &Ctx, h: &mut Habit, date: &str, amount: f64, via: &str) -> Result<()> {
    model::save_checkin(
        &Checkin {
            habit: h.id.clone(),
            date: date.to_owned(),
            amount,
        },
        via,
    )?;
    after_checkin(cx, h, date)
}

/// A check-in is in: complete today's reminder task, announce a streak
/// milestone once, and (if the member asked for it) ask for wording.
fn after_checkin(cx: &Ctx, h: &mut Habit, date: &str) -> Result<()> {
    if date == cx.today() {
        model::finish_task(&model::task_ref(date), false);
    }
    let all = model::checkins(&h.id)?;
    let met = stats::met_days(h, &all);
    let s = stats::compute(h, &met, today_number(cx));
    let reached = stats::milestone_reached(h.schedule, s.streak);
    if reached > h.milestone {
        events::publish_milestone(h.schedule, reached);
        h.milestone = reached;
        model::save_habit(h)?;
    }
    if date == cx.today() {
        let (settings, who) = current(cx)?;
        wording::maybe_request(cx, &settings, &who, h);
    }
    Ok(())
}

fn habit_of(payload: &Value) -> Result<Habit> {
    let id = id_field(payload, "habit")?;
    model::habit(id)?.ok_or_else(|| Error::invalid("that habit is not here"))
}

/// The tap on the home screen: the day counts as done.
fn checkin(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut h = habit_of(payload)?;
    let date = day_for(cx, payload, "date")?;
    let amount = existing(&h.id, &date)?.unwrap_or(0.0).max(h.target);
    record(cx, &mut h, &date, amount, "tap")?;
    Ok(ui::done("Well done"))
}

fn undo_checkin(cx: &Ctx, payload: &Value) -> Result<Value> {
    let h = habit_of(payload)?;
    let date = day_for(cx, payload, "date")?;
    store::delete(model::CHECKINS, &Checkin::id(&h.id, &date))?;
    Ok(ui::done("Undone"))
}

/// A tick on the last-week checklist.
fn toggle_day(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut h = habit_of(payload)?;
    let item = json!({ "date": payload.get("item").cloned().unwrap_or(Value::Null) });
    let date = day_for(cx, &item, "date")?;
    if flag(payload, "checked").unwrap_or(false) {
        let amount = existing(&h.id, &date)?.unwrap_or(0.0).max(h.target);
        record(cx, &mut h, &date, amount, "tap")?;
        Ok(ui::done("Saved"))
    } else {
        store::delete(model::CHECKINS, &Checkin::id(&h.id, &date))?;
        Ok(ui::done("Saved"))
    }
}

/// The confirm card of `intake` ("walked 20 minutes"): adds to the habit of
/// that kind, or makes the habit first (the card said so).
fn log_checkin(cx: &Ctx, payload: &Value) -> Result<Value> {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .and_then(Kind::parse)
        .filter(|k| *k != Kind::Custom)
        .ok_or_else(|| Error::invalid("kind is required"))?;
    let amount = amount(payload, "amount")?.ok_or_else(|| Error::invalid("amount is required"))?;
    if kind == Kind::Sleep && amount > 24.0 {
        return Err(Error::invalid("hours must be 24 or fewer"));
    }
    let (_, who) = current(cx)?;
    check_kind(&who, kind)?;
    let habits = model::habits()?;
    let mut h = if let Some(h) = habits.into_iter().find(|h| h.kind == kind) {
        h
    } else {
        if model::habits()?.len() >= MAX_HABITS {
            return Err(Error::invalid("that is plenty of habits; remove one first"));
        }
        let h = build(cx, &who, kind, &json!({}))?;
        model::save_habit(&h)?;
        h
    };
    let date = cx.today().to_owned();
    let total = if kind.adds_up() {
        existing(&h.id, &date)?.unwrap_or(0.0) + amount
    } else {
        amount
    };
    record(cx, &mut h, &date, total.min(MAX_AMOUNT), "intake")?;
    Ok(ui::done_then(
        &format!("Saved {}", number(amount)),
        "home",
        json!({}),
    ))
}

// ----- settings -------------------------------------------------------------

fn save_settings(cx: &Ctx, payload: &Value) -> Result<Value> {
    // Reminders, sharing of missed check-ins and the child's profile are a
    // grown-up's to set.
    if cx.role == "child" {
        return Err(Error::Denied("a grown-up sets these".into()));
    }
    let old = model::settings()?;
    let missed_after = match num(payload, "missed_after")? {
        Some(n) if (0.0..=7.0).contains(&n) && n.fract() == 0.0 => n as u8,
        Some(_) => return Err(Error::invalid("missed_after must be 0 to 7")),
        None => old.missed_after,
    };
    model::save_settings(&Settings {
        reminders: flag(payload, "reminders").unwrap_or(old.reminders),
        missed_after,
        ai_wording: flag(payload, "ai_wording").unwrap_or(old.ai_wording),
        kid: flag(payload, "kid").unwrap_or(old.kid),
    })?;
    Ok(ui::done_then("Saved", "home", json!({})))
}
