//! Actions: what happens when a member submits a form or presses a button.
//!
//! Every action validates its input first (ids, lengths, numbers), then
//! writes records with a data class. Consent is not checked here: the server
//! decides who may call an action (CLAUDE.md rule 4). The rules kept here
//! are the plugin's own design: a child keeps a skills path and nothing
//! else, and approval is turned on by the guardian who acts for the child
//! (DECISIONS 589).

use fa_plugin_sdk::prelude::*;

use crate::dates::Date;
use crate::events;
use crate::model::{self, ADULT, CHILD, Item, MAX_PLANS, Plan, Profile};
use crate::research;
use crate::skills;
use crate::streak;

const MAX_ROLE_CHARS: usize = 100;
const MAX_STRENGTHS_CHARS: usize = 400;
const MAX_INTERESTS_CHARS: usize = 150;
const MAX_TARGET_CHARS: usize = 150;
const MAX_MINUTES: u32 = 600;

pub const DAYS: [(&str, &str); 7] = [
    ("mon", "Monday"),
    ("tue", "Tuesday"),
    ("wed", "Wednesday"),
    ("thu", "Thursday"),
    ("fri", "Friday"),
    ("sat", "Saturday"),
    ("sun", "Sunday"),
];

pub fn run(cx: &Ctx, name: &str, payload: &Value) -> Result<Value> {
    if cx.is_system() {
        return Err(Error::invalid("actions need a member"));
    }
    // A child keeps a skills path: the interview, practice and milestones.
    let child = cx.role == "child";
    let allowed_for_child = matches!(
        name,
        "save_step" | "finish_interview" | "log_practice" | "milestone_reached"
    );
    if child && !allowed_for_child {
        return Err(Error::Denied(
            "a skills path is all a child keeps here".into(),
        ));
    }
    match name {
        "save_step" => save_step(cx, payload),
        "finish_interview" => finish_interview(cx, payload),
        "log_practice" => log_practice(cx, payload),
        "milestone_reached" => milestone_reached(cx, payload),
        "set_approval" => set_approval(cx, payload),
        "request_research" => request_research(cx, payload),
        "remove_plan" => remove_plan(payload),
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

/// A whole number sent as a number or as text; absent or empty is `None`.
fn whole(payload: &Value, key: &str, min: u32, max: u32) -> Result<Option<u32>> {
    let raw = match payload.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(None),
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(_) => None,
    };
    match raw.and_then(|a| u32::try_from(a).ok()) {
        Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
        _ => Err(Error::invalid(format!(
            "{key} must be a whole number from {min} to {max}"
        ))),
    }
}

fn plan_of(payload: &Value) -> Result<Plan> {
    let id = id_field(payload, "plan")?;
    model::plan(id)?.ok_or_else(|| Error::invalid("that plan is gone"))
}

/// The path of this call: a child's own session is always the child path.
#[must_use]
pub fn path_of(cx: &Ctx, payload: &Value) -> &'static str {
    if cx.role == "child" || cx.mode == "kid" {
        return CHILD;
    }
    match payload.get("path").and_then(Value::as_str) {
        Some(CHILD) => CHILD,
        _ => ADULT,
    }
}

// ----- the interview --------------------------------------------------------

/// The interview's own field names, so a draft holds nothing else.
const ANSWER_FIELDS: [&str; 10] = [
    "role",
    "strengths",
    "interests",
    "skill",
    "level",
    "target",
    "age",
    "day",
    "approval",
    "path",
];

fn save_step(cx: &Ctx, payload: &Value) -> Result<Value> {
    let path = path_of(cx, payload);
    let step = text(payload, "step", 64)?;
    let mut values = serde_json::Map::new();
    if let Some(sent) = payload.get("values").and_then(Value::as_object) {
        for (k, v) in sent {
            // Short values only: a draft is for resuming, not for storing.
            let short = match v {
                Value::String(s) => s.chars().count() <= MAX_STRENGTHS_CHARS,
                Value::Number(_) | Value::Bool(_) => true,
                _ => false,
            };
            if ANSWER_FIELDS.contains(&k.as_str()) && short {
                values.insert(k.clone(), v.clone());
            }
        }
    }
    let resume =
        crate::views::resume_step(path, step).ok_or_else(|| Error::invalid("unknown step"))?;
    model::save_draft(path, &resume, &values)?;
    Ok(ui::done("Saved. You can come back to this later."))
}

fn day_index(payload: &Value) -> Result<u32> {
    let d = text(payload, "day", 10)?;
    if d.is_empty() {
        return Ok(5);
    }
    DAYS.iter()
        .position(|(k, _)| *k == d)
        .and_then(|i| u32::try_from(i).ok())
        .ok_or_else(|| Error::invalid("day is not a day of the week"))
}

fn finish_interview(cx: &Ctx, payload: &Value) -> Result<Value> {
    let path = path_of(cx, payload);
    let child = path == CHILD;
    let skill = skills::skill(text(payload, "skill", 40)?)
        .filter(|s| !child || s.child_ok)
        .ok_or_else(|| Error::invalid("pick one of the skills"))?;
    let level = match text(payload, "level", 10)? {
        "" => "new",
        l @ ("new" | "some" | "good") => l,
        _ => return Err(Error::invalid("level is not one of the choices")),
    };
    let day = day_index(payload)?;
    let (age, target) = if child {
        let age = whole(payload, "age", 5, 17)?
            .ok_or_else(|| Error::invalid("a child's age is needed, from 5 to 17"))?;
        (Some(age), "")
    } else {
        let target = text(payload, "target", MAX_TARGET_CHARS)?;
        if target.is_empty() {
            return Err(Error::invalid("say what you want to be able to do"));
        }
        (None, target)
    };
    let role = text(payload, "role", MAX_ROLE_CHARS)?;
    let strengths = text(payload, "strengths", MAX_STRENGTHS_CHARS)?;
    let interests = text(payload, "interests", MAX_INTERESTS_CHARS)?;

    let existing = model::plans()?;
    if existing.len() >= MAX_PLANS {
        return Err(Error::invalid(format!(
            "you can keep {MAX_PLANS} plans; remove one first"
        )));
    }
    if existing
        .iter()
        .any(|p| p.skill == skill.key && p.is_active())
    {
        return Err(Error::invalid("there is already a plan for that skill"));
    }

    // A guardian acting for the child may ask to confirm the practice: the
    // approver is the viewer, who is the one member the plugin can name.
    let approver = (child
        && is_guardian_view(cx)
        && payload.get("approval").and_then(Value::as_bool) == Some(true))
    .then(|| cx.viewer.clone());

    let plan = Plan {
        id: model::next_id("p")?,
        skill: skill.key.to_owned(),
        path: path.to_owned(),
        level: level.to_owned(),
        age,
        target: target.to_owned(),
        day,
        started: cx.today().to_owned(),
        approver,
        practice: skill
            .practice
            .iter()
            .map(|p| Item {
                title: p.title.to_owned(),
                minutes: skills::minutes_for(p.minutes, age),
            })
            .collect(),
        milestones: model::starter_milestones(skill, target),
        ..Plan::default()
    };
    // Tasks first: if the host refuses them (an approver who is not this
    // child's guardian), nothing is left half made.
    if let Err(e) = model::sync_tasks(&plan, cx.today(), &[]) {
        for n in 1..=plan.practice.len() {
            model::remove_tasks(&streak::source_ref(&plan.id, n));
        }
        return Err(e);
    }
    model::save_plan(&plan)?;
    if !child {
        model::save_profile(&Profile {
            path: ADULT.to_owned(),
            role: role.to_owned(),
            strengths: strengths.to_owned(),
            interests: interests.to_owned(),
        })?;
    }
    store::delete(model::DRAFTS, &format!("interview-{path}"))?;
    Ok(ui::done_then(
        "Your plan is ready",
        "plan",
        json!({ "id": plan.id }),
    ))
}

/// Whether an adult is looking at someone else's data: a guardian for a
/// child, or a helper for a grandparent.
#[must_use]
pub fn is_guardian_view(cx: &Ctx) -> bool {
    !cx.is_system() && cx.viewer != cx.subject && cx.role != "child"
}

// ----- practice and milestones ----------------------------------------------

/// What reporting a practice did to the tasks.
#[derive(Debug, PartialEq, Eq)]
enum Marked {
    Done,
    Awaiting,
    Nothing,
    /// The host would not tick the task; the practice is still noted.
    Failed,
}

/// The oldest open practice task that is due this week or earlier.
fn pick_open(rows: &[Value], this_week: i64) -> Option<&str> {
    rows.iter()
        .filter(|t| t["state"] == "open")
        .filter(|t| {
            t["due"]
                .as_str()
                .and_then(streak::week_of)
                .is_some_and(|w| w <= this_week)
        })
        .min_by_key(|t| t["due"].as_str().map(str::to_owned))
        .and_then(|t| t["id"].as_str())
}

/// Completes one open practice task of the plan that is due this week or
/// earlier. A second report in the same week finds none, which is fine: it
/// still counts as minutes practised.
fn mark_task(plan: &Plan, today: &str) -> Marked {
    let Some(this_week) = Date::parse(today).map(Date::week_start) else {
        return Marked::Nothing;
    };
    for n in 1..=plan.practice.len() {
        let source_ref = streak::source_ref(&plan.id, n);
        let rows = match tasks::list(
            &Filter::new()
                .eq("source_ref", source_ref.as_str())
                .limit(20),
        ) {
            Ok(rows) => rows,
            Err(e) => {
                log::warn(&format!("could not read tasks: {e}"));
                return Marked::Failed;
            }
        };
        let Some(id) = pick_open(&rows, this_week) else {
            continue;
        };
        return match tasks::complete(id) {
            Ok(()) if plan.approver.is_some() => Marked::Awaiting,
            Ok(()) => Marked::Done,
            Err(e) => {
                log::warn(&format!("could not complete a task: {e}"));
                Marked::Failed
            }
        };
    }
    Marked::Nothing
}

fn log_practice(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut plan = plan_of(payload)?;
    let minutes = whole(payload, "minutes", 1, MAX_MINUTES)?;
    let marked = mark_task(&plan, cx.today());
    model::add_log(&plan.id, cx.today(), minutes)?;
    events::refresh_and_announce(cx, &mut plan)?;
    let kid = cx.mode == "kid";
    let message = match (marked, kid) {
        (Marked::Done, true) => "Great job! That counts for this week.",
        (Marked::Done, false) => "Practice marked. That counts for this week.",
        (Marked::Awaiting, true) => "Great job! A grown-up will say yes soon.",
        (Marked::Awaiting, false) => "Practice marked. It counts once the guardian confirms it.",
        (Marked::Nothing, true) => "Nice! You already did this week's practice.",
        (Marked::Nothing, false) => "Noted. This week's practice was already marked.",
        (Marked::Failed, true) => "Nice! Ask a grown-up to tick it on your list.",
        (Marked::Failed, false) => {
            "Noted. The task could not be ticked here: tick it on your Home list."
        }
    };
    Ok(ui::done(message))
}

fn milestone_reached(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut plan = plan_of(payload)?;
    // A tick box sends `item` and `checked`; a button sends `milestone`.
    let id = id_field(payload, "milestone").or_else(|_| id_field(payload, "item"))?;
    if payload.get("checked").and_then(Value::as_bool) == Some(false) {
        return Ok(ui::done("A milestone stays reached."));
    }
    let Some(index) = plan.milestones.iter().position(|m| m.id == id) else {
        return Err(Error::invalid("that milestone is not in this plan"));
    };
    let m = &plan.milestones[index];
    if m.reached_on.is_some() {
        return Ok(ui::done("Already reached"));
    }
    if m.kind != "manual" {
        return Err(Error::invalid(
            "this milestone is reached by practising week after week",
        ));
    }
    if !model::reach(&mut plan, index, cx.today()) {
        return Err(Error::Failed("could not record the milestone".into()));
    }
    model::save_plan(&plan)?;
    events::end_if_complete(&plan);
    Ok(ui::done(if cx.mode == "kid" {
        "You did it! That is a milestone."
    } else {
        "Milestone reached"
    }))
}

// ----- approval, research, removal ------------------------------------------

/// A guardian turns approval on or off. The plugin cannot list members
/// (contract 0.1), so the approver is the guardian who is acting for the
/// child: `ctx.viewer` when it is not `ctx.subject`.
fn set_approval(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut plan = plan_of(payload)?;
    if !plan.is_child() {
        return Err(Error::invalid("approval is for a child's practice"));
    }
    if !is_guardian_view(cx) {
        return Err(Error::Denied(
            "a guardian turns approval on, from the child's page".into(),
        ));
    }
    let on = payload.get("on").and_then(Value::as_bool) == Some(true);
    plan.approver = on.then(|| cx.viewer.clone());
    // The host decides whether this member may approve; if it refuses, the
    // plan keeps the approver it had.
    model::sync_tasks(&plan, cx.today(), &model::all_tasks()?)?;
    model::save_plan(&plan)?;
    Ok(ui::done(if on {
        "Practice will wait for your OK"
    } else {
        "Approval is off"
    }))
}

fn request_research(cx: &Ctx, payload: &Value) -> Result<Value> {
    let mut plan = plan_of(payload)?;
    research::request(cx, &mut plan)
}

fn remove_plan(payload: &Value) -> Result<Value> {
    let plan = plan_of(payload)?;
    model::remove_plan(&plan)?;
    Ok(ui::done_then("Plan removed", "home", json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, state: &str, due: &str) -> Value {
        json!({ "id": id, "state": state, "due": due })
    }

    #[test]
    fn the_oldest_open_task_due_this_week_or_earlier_is_the_one_ticked() {
        // This week starts Monday 2027-01-04.
        let this_week = streak::week_of("2027-01-04").unwrap();
        let rows = vec![
            row("a", "done", "2027-01-09"),
            row("b", "open", "2027-01-16"),
            row("c", "open", "2027-01-09"),
            row("d", "open", "2027-01-02"),
            row("e", "awaiting_approval", "2027-01-03"),
        ];
        assert_eq!(pick_open(&rows, this_week), Some("d"));
        assert_eq!(pick_open(&rows[..3], this_week), Some("c"));
        // Only next week's task is open: this week's practice was done.
        assert_eq!(pick_open(&rows[..2], this_week), None);
        assert_eq!(pick_open(&[], this_week), None);
    }

    #[test]
    fn a_child_session_is_always_the_child_path() {
        let mut cx = Ctx {
            viewer: "m_kid1".into(),
            subject: "m_kid1".into(),
            role: "child".into(),
            mode: "kid".into(),
            now: "2027-01-04T09:00:00Z".into(),
            timezone: "UTC".into(),
        };
        assert_eq!(path_of(&cx, &json!({ "path": "adult" })), CHILD);
        cx.role = "adult".into();
        cx.mode = "standard".into();
        assert_eq!(path_of(&cx, &json!({ "path": "adult" })), ADULT);
        assert_eq!(path_of(&cx, &json!({ "path": "child" })), CHILD);
        assert_eq!(path_of(&cx, &json!({})), ADULT);
        assert!(!is_guardian_view(&cx));
        cx.viewer = "m_parent1".into();
        assert!(is_guardian_view(&cx));
        cx.role = "child".into();
        assert!(!is_guardian_view(&cx));
    }
}
