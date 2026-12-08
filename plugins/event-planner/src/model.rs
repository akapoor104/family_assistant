//! What the plugin stores, and the helpers that read and write it.
//!
//! Collections, all for `ctx.subject` (a member, or a household) and all
//! `personal`:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `plans` | `pl1`, `pl2`, ... | One birthday or trip, with its checklist |
//! | `ideas` | the plan's id | The research asked for that plan and its answer |
//! | `meta` | `counter` | The next number for ids |
//!
//! A plan holds names (a title like "Maya's birthday", who it is for). They
//! stay in these records, on screens and in task titles; they are never put
//! in an event, a summary or a research question (see `daily.rs`,
//! `summary.rs` and `ideas.rs`).
//!
//! The host's `tasks` service holds the reminders. Each checklist item with a
//! date has one task, found again by its `source_ref`
//! (`plan:<plan>:<item>`), so upserting twice updates it.

use fa_plugin_sdk::prelude::*;

use crate::dates::{self, Date};

pub const PLANS: &str = "plans";
pub const IDEAS: &str = "ideas";
const META: &str = "meta";

pub const TOPIC_BIRTHDAY: &str = "event.birthday.upcoming";
pub const TOPIC_TRIP: &str = "event.trip.planned";

/// Most records of a collection a query reads; queries are always bounded.
pub const QUERY_LIMIT: u32 = 1000;
/// Days before a birthday that `event.birthday.upcoming` is published.
pub const DEFAULT_LEAD_DAYS: u32 = 21;
/// Most checklist items on one plan.
pub const MAX_ITEMS: usize = 40;

/// Travel modes a trip may have. `unknown` is the default.
pub const TRAVEL_MODES: [&str; 7] = ["car", "plane", "train", "bus", "boat", "other", "unknown"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Birthday,
    Trip,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "birthday" => Some(Self::Birthday),
            "trip" => Some(Self::Trip),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Birthday => "birthday",
            Self::Trip => "trip",
        }
    }

    /// For lists and the summary: `Birthday`, `Trip`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Birthday => "Birthday",
            Self::Trip => "Trip",
        }
    }
}

/// One checklist item.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// `c1`, `c2`, ... within the plan.
    pub id: String,
    pub text: String,
    pub done: bool,
    pub done_on: Option<String>,
    /// `YYYY-MM-DD`; an item with a date has a task.
    pub due: Option<String>,
}

impl Item {
    fn from_json(v: &Value) -> Option<Self> {
        let text = |f: &str| v.get(f).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            id: text("id")?,
            text: text("text")?,
            done: v.get("done").and_then(Value::as_bool).unwrap_or(false),
            done_on: text("done_on"),
            due: text("due"),
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "text": self.text, "done": self.done,
            "done_on": self.done_on, "due": self.due,
        })
    }
}

/// A birthday or a trip.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// Birthday: whose it is. Kept only for display and to keep names out of
    /// research questions.
    pub who: String,
    /// The birthday (or party) day, or the first day of the trip.
    pub date: String,
    /// Trip: the last day.
    pub end_date: Option<String>,
    pub destination: String,
    pub travel_mode: String,
    /// A planning figure in the family's own currency.
    pub budget: Option<f64>,
    /// Birthday: what the person likes, for research. No names.
    pub interests: String,
    /// Trip: a child is travelling, for research.
    pub with_child: bool,
    pub birth_year: Option<i32>,
    /// Birthday: days before `date` the event is published.
    pub lead_days: u32,
    pub items: Vec<Item>,
    /// The number the next item id comes from.
    pub next_item: u32,
    /// `p_<n>`: what other plugins call the person. Not a name.
    pub person_ref: String,
    /// The date `event.birthday.upcoming` was last published for.
    pub notified_for: Option<String>,
    /// What `event.trip.planned` last said, so only a change publishes.
    pub published_sig: Option<String>,
    /// The member tasks of a household plan go to.
    pub assignee: String,
}

impl Plan {
    fn from_record(r: &Record) -> Option<Self> {
        let b = &r.body;
        let text = |f: &str| b.get(f).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            id: r.id.clone(),
            kind: Kind::parse(b.get("kind")?.as_str()?)?,
            title: text("title")?,
            who: text("who").unwrap_or_default(),
            date: text("date")?,
            end_date: text("end_date"),
            destination: text("destination").unwrap_or_default(),
            travel_mode: text("travel_mode").unwrap_or_else(|| "unknown".to_owned()),
            budget: b.get("budget").and_then(Value::as_f64),
            interests: text("interests").unwrap_or_default(),
            with_child: b
                .get("with_child")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            birth_year: b
                .get("birth_year")
                .and_then(Value::as_i64)
                .and_then(|y| i32::try_from(y).ok()),
            lead_days: b
                .get("lead_days")
                .and_then(Value::as_u64)
                .and_then(|d| u32::try_from(d).ok())
                .unwrap_or(DEFAULT_LEAD_DAYS),
            items: b
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Item::from_json).collect())
                .unwrap_or_default(),
            next_item: b
                .get("next_item")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(1),
            person_ref: text("person_ref").unwrap_or_default(),
            notified_for: text("notified_for"),
            published_sig: text("published_sig"),
            assignee: text("assignee").unwrap_or_default(),
        })
    }

    fn body(&self) -> Value {
        json!({
            "kind": self.kind.as_str(),
            "title": self.title,
            "who": self.who,
            "date": self.date,
            "end_date": self.end_date,
            "destination": self.destination,
            "travel_mode": self.travel_mode,
            "budget": self.budget,
            "interests": self.interests,
            "with_child": self.with_child,
            "birth_year": self.birth_year,
            "lead_days": self.lead_days,
            "items": self.items.iter().map(Item::to_json).collect::<Vec<_>>(),
            "next_item": self.next_item,
            "person_ref": self.person_ref,
            "notified_for": self.notified_for,
            "published_sig": self.published_sig,
            "assignee": self.assignee,
        })
    }

    pub fn date_parsed(&self) -> Option<Date> {
        Date::parse(&self.date)
    }

    /// Days from `today` to the plan's date (negative when past).
    pub fn days_left(&self, today: &str) -> Option<i64> {
        Some(Date::parse(today)?.days_until(self.date_parsed()?))
    }

    /// Whether the plan is still ahead: a birthday always is (it rolls to
    /// next year), a trip until its last day has passed.
    pub fn is_upcoming(&self, today: &str) -> bool {
        match self.kind {
            Kind::Birthday => true,
            Kind::Trip => self.end_date.as_deref().unwrap_or(&self.date) >= today,
        }
    }

    /// The age being turned on `date`, when a birth year is known.
    pub fn age_turning(&self) -> Option<i32> {
        let age = self.date_parsed()?.year - self.birth_year?;
        (1..=130).contains(&age).then_some(age)
    }

    pub fn done_count(&self) -> usize {
        self.items.iter().filter(|i| i.done).count()
    }

    pub fn item_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.id == id)
    }

    /// Appends an item with the next free id.
    pub fn push_item(&mut self, text: &str, due: Option<String>) -> &Item {
        let id = format!("c{}", self.next_item);
        self.next_item += 1;
        self.items.push(Item {
            id,
            text: text.to_owned(),
            done: false,
            done_on: None,
            due,
        });
        &self.items[self.items.len() - 1]
    }

    /// The task `source_ref` of one of the plan's items.
    pub fn item_ref(&self, item: &Item) -> String {
        format!("plan:{}:{}", self.id, item.id)
    }
}

/// The checklist a new plan starts with, so it is useful with no AI.
pub fn starter_items(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Birthday => &[
            "Decide the guest list",
            "Pick a place and a time",
            "Send the invitations",
            "Plan the food and the cake",
            "Plan games or activities",
            "Choose a gift",
            "Get decorations",
            "Check who is coming",
        ],
        Kind::Trip => &[
            "Choose the dates and the place",
            "Book the travel",
            "Book where to stay",
            "Plan the days",
            "Check documents and tickets",
            "Plan what to pack",
            "Arrange care for the house and pets",
            "Share the plan with the family",
        ],
    }
}

// ----- reading --------------------------------------------------------------

/// Every plan, soonest first. A record that no longer parses is skipped
/// rather than failing the whole screen.
pub fn plans() -> Result<Vec<Plan>> {
    let rows = store::query(PLANS, &Filter::new().order_by("date").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(Plan::from_record).collect())
}

pub fn plan(id: &str) -> Result<Option<Plan>> {
    Ok(store::get(PLANS, id)?.as_ref().and_then(Plan::from_record))
}

/// The research for a plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Ideas {
    /// `pending`, `ok`, `unavailable` or `failed`.
    pub state: String,
    pub request: String,
    pub asked_on: String,
    pub text: String,
    pub sources: Vec<(String, String)>,
}

impl Ideas {
    fn body(&self) -> Value {
        json!({
            "state": self.state,
            "request": self.request,
            "asked_on": self.asked_on,
            "text": self.text,
            "sources": self.sources.iter()
                .map(|(title, url)| json!({ "title": title, "url": url }))
                .collect::<Vec<_>>(),
        })
    }
}

pub fn ideas(plan_id: &str) -> Result<Option<Ideas>> {
    let Some(r) = store::get(IDEAS, plan_id)? else {
        return Ok(None);
    };
    let sources = r
        .body
        .get("sources")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    Some((
                        s["title"].as_str()?.to_owned(),
                        s["url"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(Ideas {
        state: r.str("state").to_owned(),
        request: r.str("request").to_owned(),
        asked_on: r.str("asked_on").to_owned(),
        text: r.str("text").to_owned(),
        sources,
    }))
}

// ----- writing --------------------------------------------------------------

/// The next number for ids. Plugins have no random source or clock, so ids
/// come from a counter record.
pub fn next_number() -> Result<u64> {
    let next = store::get(META, "counter")?
        .and_then(|r| r.body.get("next").and_then(Value::as_u64))
        .unwrap_or(1);
    store::put(
        META,
        "counter",
        &json!({ "next": next + 1 }),
        Put::personal(),
    )?;
    Ok(next)
}

pub fn save_plan(plan: &Plan) -> Result<()> {
    store::put(PLANS, &plan.id, &plan.body(), Put::personal())
}

pub fn save_ideas(plan_id: &str, ideas: &Ideas) -> Result<()> {
    store::put(IDEAS, plan_id, &ideas.body(), Put::personal())
}

/// Removes a plan, its research and its tasks.
pub fn remove_plan(plan: &Plan) -> Result<()> {
    for item in &plan.items {
        remove_task(plan, item);
    }
    store::delete(IDEAS, &plan.id)?;
    store::delete(PLANS, &plan.id)?;
    Ok(())
}

// ----- the task service -----------------------------------------------------

/// Creates or updates the task of a dated, unfinished item. The plan is
/// already saved, so a task service problem is logged and the daily check
/// tries again.
pub fn sync_task(plan: &Plan, item: &Item) {
    let Some(due) = item.due.as_deref().filter(|_| !item.done) else {
        return;
    };
    let title: String = format!("{} ({})", item.text, plan.title)
        .chars()
        .take(200)
        .collect();
    let mut task = json!({
        "source_ref": plan.item_ref(item),
        "title": title,
        "due": due,
        "severity": "info",
        // A plan is about a party or a trip, not money or health.
        "data_class": "personal",
        "link": { "plugin": "event-planner", "view": "plan", "params": { "id": plan.id } },
    });
    // A household's task needs a member; a member's defaults to the member.
    if !plan.assignee.is_empty() {
        task["assignee"] = json!(plan.assignee);
    }
    if let Err(e) = tasks::upsert(&task) {
        log::warn(&format!("could not update the task for {}: {e}", plan.id));
    }
}

fn task_id(plan: &Plan, item: &Item) -> Option<String> {
    let found = tasks::list(&Filter::new().eq("source_ref", plan.item_ref(item)).limit(1));
    match found {
        Ok(rows) => rows
            .first()
            .and_then(|t| t["id"].as_str())
            .map(str::to_owned),
        Err(e) => {
            log::warn(&format!("could not look up a task for {}: {e}", plan.id));
            None
        }
    }
}

/// Removes the item's task, if there is one.
pub fn remove_task(plan: &Plan, item: &Item) {
    if let Some(id) = task_id(plan, item)
        && let Err(e) = tasks::remove(&id)
    {
        log::warn(&format!("could not remove a task for {}: {e}", plan.id));
    }
}

/// Marks the item's task done, if there is one.
pub fn complete_task(plan: &Plan, item: &Item) {
    if let Some(id) = task_id(plan, item)
        && let Err(e) = tasks::complete(&id)
    {
        log::warn(&format!("could not complete a task for {}: {e}", plan.id));
    }
}

/// A date as `3 March`.
pub fn date_label(date: &str) -> String {
    Date::parse(date).map_or_else(|| date.to_owned(), dates::label)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn sample() -> Plan {
        Plan {
            id: "pl1".into(),
            kind: Kind::Birthday,
            title: "Maya's birthday party".into(),
            who: "Maya".into(),
            date: "2027-03-03".into(),
            end_date: None,
            destination: String::new(),
            travel_mode: "unknown".into(),
            budget: Some(200.0),
            interests: "robotics".into(),
            with_child: false,
            birth_year: Some(2016),
            lead_days: 21,
            items: Vec::new(),
            next_item: 1,
            person_ref: "p_1".into(),
            notified_for: None,
            published_sig: None,
            assignee: String::new(),
        }
    }

    #[test]
    fn age_needs_a_birth_year_and_a_sensible_result() {
        let mut p = sample();
        assert_eq!(p.age_turning(), Some(11));
        p.birth_year = None;
        assert_eq!(p.age_turning(), None);
        p.birth_year = Some(2027);
        assert_eq!(p.age_turning(), None);
    }

    #[test]
    fn items_get_increasing_ids() {
        let mut p = sample();
        assert_eq!(p.push_item("Cake", None).id, "c1");
        assert_eq!(p.push_item("Balloons", Some("2027-03-01".into())).id, "c2");
        assert_eq!(p.item_ref(&p.items[1]), "plan:pl1:c2");
    }

    #[test]
    fn a_trip_is_upcoming_until_its_last_day_passes() {
        let mut p = sample();
        p.kind = Kind::Trip;
        p.date = "2027-06-10".into();
        p.end_date = Some("2027-06-14".into());
        assert!(p.is_upcoming("2027-06-14"));
        assert!(!p.is_upcoming("2027-06-15"));
    }
}
