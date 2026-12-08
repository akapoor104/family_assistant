//! What the plugin stores, and the helpers that read and write it.
//!
//! Collections, all for the member (`ctx.subject`) and all `personal`:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `plans` | `p1`, ... | One skill plan: practice items, milestones, streak, research |
//! | `profile` | `me` | The interview's answers about the person (adult path) |
//! | `drafts` | `interview-adult`, `interview-child` | A paused interview |
//! | `log` | `l1`, ... | One line per practice the member reported |
//! | `meta` | `counter` | The next number for ids |
//!
//! Tasks are found again by `source_ref`: `practice:<plan>:<n>`
//! (`streak.rs`). Their titles carry the practice and its length only.

use fa_plugin_sdk::prelude::*;
use serde::{Deserialize, Serialize};

use crate::dates::Date;
use crate::skills::{self, MilestoneKind, Skill};
use crate::streak;

pub const PLANS: &str = "plans";
pub const PROFILE: &str = "profile";
pub const DRAFTS: &str = "drafts";
pub const LOG: &str = "log";
const META: &str = "meta";

pub const TOPIC_MILESTONE: &str = "goal.milestone.reached";
pub const PLUGIN_ID: &str = "career-skill-coach";

/// Most records of each collection a query reads.
pub const QUERY_LIMIT: u32 = 1000;
/// Most plans a member keeps.
pub const MAX_PLANS: usize = 3;

/// Which path a plan is on.
pub const ADULT: &str = "adult";
pub const CHILD: &str = "child";

/// An asynchronous request that has not answered yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub request: String,
    pub asked_on: String,
}

/// The last research answer, kept with its sources and the day it was found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Research {
    pub text: String,
    pub sources: Vec<Value>,
    pub found_on: String,
}

/// One weekly practice item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub minutes: u32,
}

/// One milestone of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mile {
    pub id: String,
    pub label: String,
    /// `manual`, or `streak` (reached by itself after `weeks` in a row).
    pub kind: String,
    #[serde(default)]
    pub weeks: u32,
    /// The member typed the label, so it is never shown to anyone else.
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub reached_on: Option<String>,
}

impl Mile {
    /// What a summary may say about it: the built-in wording, never a
    /// member's own.
    pub fn public_label(&self) -> &str {
        if self.custom {
            "Reach the target"
        } else {
            &self.label
        }
    }
}

/// One skill plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Plan {
    #[serde(skip)]
    pub id: String,
    pub skill: String,
    /// `adult` or `child`.
    pub path: String,
    /// `new`, `some` or `good`.
    pub level: String,
    #[serde(default)]
    pub age: Option<u32>,
    /// What the adult wants to be able to do, as typed. Shown only to them.
    #[serde(default)]
    pub target: String,
    /// The practice day, Monday 0 to Sunday 6.
    pub day: u32,
    #[serde(default)]
    pub started: String,
    /// The guardian who confirms the practice (DECISIONS 589).
    #[serde(default)]
    pub approver: Option<String>,
    pub practice: Vec<Item>,
    pub milestones: Vec<Mile>,
    #[serde(default)]
    pub streak_weeks: u32,
    #[serde(default)]
    pub best_streak: u32,
    #[serde(default)]
    pub research: Option<Research>,
    #[serde(default)]
    pub research_pending: Option<Pending>,
    /// `unavailable` or `failed` after a request that got no answer.
    #[serde(default)]
    pub research_note: String,
    /// The last question sent out, kept so the member can see what left.
    #[serde(default)]
    pub question: String,
    /// The last generated encouragement (adult path only).
    #[serde(default)]
    pub feedback: String,
    #[serde(default)]
    pub feedback_pending: Option<Pending>,
    /// The streak the last feedback request was made for.
    #[serde(default)]
    pub feedback_streak: u32,
}

impl Plan {
    pub fn is_child(&self) -> bool {
        self.path == CHILD
    }

    pub fn skill(&self) -> Option<&'static Skill> {
        skills::skill(&self.skill)
    }

    /// The skill's name as this path says it.
    pub fn skill_label(&self) -> String {
        match self.skill() {
            Some(s) if self.is_child() => s.child_label.to_owned(),
            Some(s) => capital(s.label),
            None => "Skill".to_owned(),
        }
    }

    pub fn reached(&self) -> usize {
        self.milestones
            .iter()
            .filter(|m| m.reached_on.is_some())
            .count()
    }

    pub fn next_milestone(&self) -> Option<&Mile> {
        self.milestones.iter().find(|m| m.reached_on.is_none())
    }

    pub fn is_active(&self) -> bool {
        self.next_milestone().is_some()
    }

    /// The generic title of an event: no target, no label the member typed.
    pub fn event_title(&self) -> String {
        match self.skill() {
            Some(s) => format!("{} milestone", capital(s.label)),
            None => "Skill milestone".to_owned(),
        }
    }

    /// The first practice due date on or after `today`.
    pub fn first_due(&self, today: &str) -> Option<String> {
        Date::parse(today).map(|d| d.next_on_or_after(i64::from(self.day)).text())
    }

    pub fn body(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn put_opts() -> Put {
        Put::personal()
    }
}

/// The first letter upper case.
#[must_use]
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase().collect::<String>() + c.as_str()
    })
}

/// The member's answers about themselves (adult path). Never leaves the
/// server and is shown only on the adult's own plan screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Profile {
    pub path: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub strengths: String,
    #[serde(default)]
    pub interests: String,
}

/// A paused interview: the step to resume at and the answers so far.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub step: String,
    pub values: serde_json::Map<String, Value>,
}

// ----- reading --------------------------------------------------------------

pub fn plans() -> Result<Vec<Plan>> {
    let rows = store::query(PLANS, &Filter::new().order_by("started").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(plan_of).collect())
}

fn plan_of(r: &Record) -> Option<Plan> {
    let mut p: Plan = r.body_as().ok()?;
    p.id.clone_from(&r.id);
    Some(p)
}

pub fn plan(id: &str) -> Result<Option<Plan>> {
    Ok(store::get(PLANS, id)?.as_ref().and_then(plan_of))
}

pub fn profile() -> Result<Option<Profile>> {
    Ok(store::get(PROFILE, "me")?.and_then(|r| r.body_as().ok()))
}

pub fn draft(path: &str) -> Result<Option<Draft>> {
    let Some(r) = store::get(DRAFTS, &format!("interview-{path}"))? else {
        return Ok(None);
    };
    Ok(Some(Draft {
        step: r.str("step").to_owned(),
        values: r
            .body
            .get("values")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
    }))
}

/// One practice report: the date and, when given, the minutes.
#[derive(Debug, Clone, PartialEq)]
pub struct Practised {
    pub plan: String,
    pub date: String,
    pub minutes: Option<u32>,
}

pub fn practised() -> Result<Vec<Practised>> {
    let rows = store::query(LOG, &Filter::new().order_by_desc("date").limit(QUERY_LIMIT))?;
    Ok(rows
        .iter()
        .map(|r| Practised {
            plan: r.str("plan").to_owned(),
            date: r.str("date").to_owned(),
            minutes: r
                .body
                .get("minutes")
                .and_then(Value::as_u64)
                .and_then(|m| u32::try_from(m).ok()),
        })
        .collect())
}

// ----- writing --------------------------------------------------------------

/// The next free id with this prefix. A plugin has no random source or
/// clock, so ids come from a counter record.
pub fn next_id(prefix: &str) -> Result<String> {
    let next = store::get(META, "counter")?
        .and_then(|r| r.body.get("next").and_then(Value::as_u64))
        .unwrap_or(1);
    store::put(
        META,
        "counter",
        &json!({ "next": next + 1 }),
        Put::personal(),
    )?;
    Ok(format!("{prefix}{next}"))
}

pub fn save_plan(plan: &Plan) -> Result<()> {
    store::put(PLANS, &plan.id, &plan.body(), Plan::put_opts())
}

pub fn save_profile(profile: &Profile) -> Result<()> {
    store::put(
        PROFILE,
        "me",
        &serde_json::to_value(profile)?,
        Put::personal(),
    )
}

pub fn save_draft(path: &str, step: &str, values: &serde_json::Map<String, Value>) -> Result<()> {
    store::put(
        DRAFTS,
        &format!("interview-{path}"),
        &json!({ "step": step, "values": values }),
        Put::personal(),
    )
}

pub fn add_log(plan: &str, date: &str, minutes: Option<u32>) -> Result<()> {
    let id = next_id("l")?;
    store::put(
        LOG,
        &id,
        &json!({ "plan": plan, "date": date, "minutes": minutes }),
        Put::personal(),
    )
}

/// Deletes a plan, its log and its tasks.
pub fn remove_plan(plan: &Plan) -> Result<()> {
    for n in 1..=plan.practice.len() {
        remove_tasks(&streak::source_ref(&plan.id, n));
    }
    for r in store::query(
        LOG,
        &Filter::new()
            .eq("plan", plan.id.as_str())
            .limit(QUERY_LIMIT),
    )? {
        store::delete(LOG, &r.id)?;
    }
    store::delete(PLANS, &plan.id)?;
    Ok(())
}

// ----- milestones -----------------------------------------------------------

/// The starter milestones of a skill, with the member's own target last.
#[must_use]
pub fn starter_milestones(skill: &Skill, target: &str) -> Vec<Mile> {
    let mut out: Vec<Mile> = skill
        .milestones
        .iter()
        .enumerate()
        .map(|(i, m)| Mile {
            id: format!("m{}", i + 1),
            label: m.label.to_owned(),
            kind: match m.kind {
                MilestoneKind::Manual => "manual".to_owned(),
                MilestoneKind::Streak(_) => "streak".to_owned(),
            },
            weeks: match m.kind {
                MilestoneKind::Streak(w) => w,
                MilestoneKind::Manual => 0,
            },
            custom: false,
            reached_on: None,
        })
        .collect();
    if !target.is_empty() {
        out.push(Mile {
            id: format!("m{}", out.len() + 1),
            label: format!("Reach your target: {target}"),
            kind: "manual".to_owned(),
            weeks: 0,
            custom: true,
            reached_on: None,
        });
    }
    out
}

/// The payload of `goal.milestone.reached`: the plugin and a generic title.
/// Nothing the member typed (target, role, a label of their own) is in it.
#[must_use]
pub fn milestone_payload(plan: &Plan) -> Value {
    json!({ "plugin": PLUGIN_ID, "title": plan.event_title() })
}

/// Marks a milestone reached and says so to the bus. The mark is kept only
/// when the event went out, so a failed publish is tried again by the daily
/// check. The payload is the plugin and a generic title (DECISIONS 590).
pub fn reach(plan: &mut Plan, index: usize, today: &str) -> bool {
    let payload = milestone_payload(plan);
    match bus::publish(TOPIC_MILESTONE, &payload, DataClass::Personal) {
        Ok(_) => {
            if let Some(m) = plan.milestones.get_mut(index) {
                m.reached_on = Some(today.to_owned());
            }
            true
        }
        Err(e) => {
            log::warn(&format!("could not publish {TOPIC_MILESTONE}: {e}"));
            false
        }
    }
}

// ----- tasks ----------------------------------------------------------------

/// The title of a practice task: what to do and for how long.
#[must_use]
pub fn task_title(item: &Item) -> String {
    format!("{} ({} min)", item.title, item.minutes)
}

/// The input for the plan's `n`th (from 1) weekly practice task, due on `due`.
#[must_use]
pub fn task_input(plan: &Plan, n: usize, item: &Item, due: Option<String>) -> Value {
    let mut task = json!({
        "source_ref": streak::source_ref(&plan.id, n),
        "title": task_title(item),
        "data_class": "personal",
        "recurrence": "weekly",
        "link": { "plugin": PLUGIN_ID, "view": "plan", "params": { "id": plan.id } },
    });
    if let Some(due) = due {
        task["due"] = json!(due);
    }
    if let Some(a) = &plan.approver {
        task["approver"] = json!(a);
    }
    task
}

/// Creates or updates the plan's weekly practice tasks. A task that already
/// exists keeps its own due date (the host moves it on after each finish),
/// so changing the approver never reopens a finished week. The host refuses
/// an approver who is not the child's guardian or housemate; that error is
/// passed on so the plan is not left claiming an approval that is not there.
pub fn sync_tasks(plan: &Plan, today: &str, existing: &[Value]) -> Result<()> {
    for (i, item) in plan.practice.iter().enumerate() {
        let source_ref = streak::source_ref(&plan.id, i + 1);
        let due = existing
            .iter()
            .filter(|t| t["source_ref"] == source_ref.as_str())
            .filter_map(|t| t["due"].as_str())
            .max()
            .map(str::to_owned)
            .or_else(|| plan.first_due(today));
        tasks::upsert(&task_input(plan, i + 1, item, due))?;
    }
    Ok(())
}

/// Every task of this plugin for the subject. An error is passed on rather
/// than read as "no tasks", which would look like a lost streak.
pub fn all_tasks() -> Result<Vec<Value>> {
    tasks::list(&Filter::new().limit(QUERY_LIMIT))
}

/// Removes every occurrence of the task with this `source_ref`.
pub fn remove_tasks(source_ref: &str) {
    let Ok(found) = tasks::list(&Filter::new().eq("source_ref", source_ref).limit(5)) else {
        return;
    };
    for t in found {
        let Some(id) = t["id"].as_str() else { continue };
        if let Err(e) = tasks::remove(id) {
            log::warn(&format!("could not remove a task: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_survives_a_round_trip_and_older_records_still_load() {
        let plan = Plan {
            id: "p1".into(),
            skill: "typing".into(),
            path: CHILD.into(),
            level: "new".into(),
            age: Some(9),
            day: 5,
            practice: vec![Item {
                title: "Typing lesson".into(),
                minutes: 15,
            }],
            milestones: starter_milestones(skills::skill("typing").unwrap(), ""),
            ..Plan::default()
        };
        let back: Plan = serde_json::from_value(plan.body()).unwrap();
        assert_eq!(back.skill, "typing");
        assert_eq!(back.milestones.len(), 4);
        let minimal: Plan = serde_json::from_value(
            json!({ "skill": "coding", "path": "adult", "level": "some", "day": 2, "practice": [], "milestones": [] }),
        )
        .unwrap();
        assert_eq!(minimal.streak_weeks, 0);
        assert!(!minimal.is_active());
    }

    #[test]
    fn a_typed_target_is_a_custom_milestone_with_a_generic_public_label() {
        let m = starter_milestones(skills::skill("data").unwrap(), "Become analyst at Acme");
        let last = m.last().unwrap();
        assert!(last.custom && last.label.contains("Acme"));
        assert_eq!(last.public_label(), "Reach the target");
        assert_eq!(m[0].public_label(), m[0].label);
    }

    #[test]
    fn event_titles_use_only_the_built_in_skill_wording() {
        let mut p = Plan {
            skill: "communication".into(),
            path: ADULT.into(),
            target: "Win the Acme account".into(),
            ..Plan::default()
        };
        assert_eq!(
            p.event_title(),
            "Workplace communication and public speaking milestone"
        );
        p.skill = "unknown".into();
        assert_eq!(p.event_title(), "Skill milestone");
    }

    #[test]
    fn a_practice_task_names_the_approver_only_when_there_is_one() {
        let mut p = Plan {
            id: "p1".into(),
            day: 5,
            practice: vec![Item {
                title: "Typing lesson".into(),
                minutes: 10,
            }],
            ..Plan::default()
        };
        let t = task_input(&p, 1, &p.practice[0], Some("2027-01-09".into()));
        assert_eq!(t["source_ref"], "practice:p1:1");
        assert_eq!(t["title"], "Typing lesson (10 min)");
        assert_eq!(t["recurrence"], "weekly");
        assert_eq!(t["data_class"], "personal");
        assert_eq!(t["due"], "2027-01-09");
        assert!(t.get("approver").is_none());
        p.approver = Some("m_parent1".into());
        let t = task_input(&p, 1, &p.practice[0], None);
        assert_eq!(t["approver"], "m_parent1");
        assert!(t.get("due").is_none());
    }

    #[test]
    fn the_milestone_event_carries_two_fields_and_nothing_the_member_typed() {
        let target = "Become team lead at Mercy Hospital";
        let p = Plan {
            skill: "leadership".into(),
            path: ADULT.into(),
            target: target.into(),
            milestones: starter_milestones(skills::skill("leadership").unwrap(), target),
            ..Plan::default()
        };
        let payload = milestone_payload(&p);
        assert_eq!(payload.as_object().map(serde_json::Map::len), Some(2));
        assert_eq!(payload["plugin"], "career-skill-coach");
        assert_eq!(payload["title"], "Leading and managing a team milestone");
        assert!(!payload.to_string().contains("Mercy"));
    }

    #[test]
    fn the_first_due_is_the_practice_day_on_or_after_today() {
        let p = Plan {
            day: 5,
            ..Plan::default()
        };
        assert_eq!(p.first_due("2027-01-04").as_deref(), Some("2027-01-09"));
        assert_eq!(p.first_due("2027-01-09").as_deref(), Some("2027-01-09"));
        assert_eq!(p.first_due("2027-01-10").as_deref(), Some("2027-01-16"));
    }
}
