//! What the plugin stores, and the helpers that read and write it.
//!
//! Three collections, all for the household (`ctx.subject`) and all
//! `personal`:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `items` | `i1`, `i2`, ... | Something in the house: a name and its kind |
//! | `jobs` | `j1`, ... | A recurring care task of one item and when it is next due |
//! | `history` | `h1`, ... | One line per completed job, kept after the job is removed |
//! | `meta` | `counter` | The next number for ids |
//!
//! Every body carries what it needs and nothing sensitive: a home item is
//! about the house, not about a person's money or health.
//!
//! The host's `tasks` service holds the reminders. Each job has one task,
//! found again by its `source_ref` (`job:<id>`), so upserting twice
//! updates it. The plugin's job record is the source of truth for the due
//! date; the task is how it reaches Home, the calendar and reminders.

use fa_plugin_sdk::prelude::*;

use crate::dates::{self, Date};
use crate::pack::Pack;

pub const ITEMS: &str = "items";
pub const JOBS: &str = "jobs";
pub const HISTORY: &str = "history";
const META: &str = "meta";

/// Topic published when a job has come due (PLUGIN_CATALOG section 4).
pub const TOPIC_DUE: &str = "home.task.due";
/// Topic published when a job has been done.
pub const TOPIC_DONE: &str = "home.task.done";

/// Most records of each collection a query reads. Far above what a family
/// keeps; queries are always bounded.
pub const QUERY_LIMIT: u32 = 1000;

/// A unit of an interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Weeks,
    Months,
}

/// When a job repeats: on an interval, or once a year at the start of a
/// season (the season's date comes from the data pack).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    Every { count: u32, unit: Unit },
    Season(String),
}

impl Schedule {
    /// Reads `{"every": {"count": 3, "unit": "months"}}` or
    /// `{"season": "spring"}`: the shape used in the data pack and in job
    /// records.
    pub fn from_json(v: &Value) -> Option<Self> {
        if let Some(season) = v.get("season").and_then(Value::as_str) {
            return Some(Self::Season(season.to_owned()));
        }
        let every = v.get("every")?;
        let count = u32::try_from(every.get("count")?.as_u64()?).ok()?;
        let unit = match every.get("unit")?.as_str()? {
            "weeks" => Unit::Weeks,
            "months" => Unit::Months,
            _ => return None,
        };
        (count >= 1).then_some(Self::Every { count, unit })
    }

    /// The stored form, the inverse of [`Schedule::from_json`].
    pub fn to_json(&self) -> Value {
        match self {
            Self::Season(s) => json!({ "season": s }),
            Self::Every { count, unit } => {
                let unit = match unit {
                    Unit::Weeks => "weeks",
                    Unit::Months => "months",
                };
                json!({ "every": { "count": count, "unit": unit } })
            }
        }
    }

    /// The task service's recurrence for this schedule, so a task ticked
    /// off on Home comes back on its own.
    pub fn recurrence(&self) -> String {
        match self {
            Self::Season(_) => "yearly".to_owned(),
            Self::Every {
                count,
                unit: Unit::Weeks,
            } => format!("every:{count}w"),
            Self::Every {
                count,
                unit: Unit::Months,
            } => format!("every:{count}m"),
        }
    }

    /// For lists: "Every 3 months", "Every spring".
    pub fn describe(&self) -> String {
        match self {
            Self::Season(s) => format!("Every {s}"),
            Self::Every {
                count: 1,
                unit: Unit::Weeks,
            } => "Every week".to_owned(),
            Self::Every {
                count: 1,
                unit: Unit::Months,
            } => "Every month".to_owned(),
            Self::Every {
                count,
                unit: Unit::Weeks,
            } => format!("Every {count} weeks"),
            Self::Every {
                count,
                unit: Unit::Months,
            } => format!("Every {count} months"),
        }
    }

    /// The first due date of a job added today.
    pub fn first_due(&self, today: Date, pack: &Pack) -> Option<Date> {
        match self {
            Self::Every { .. } => self.after(today),
            Self::Season(s) => dates::next_on_or_after(today, pack.season_start(s)?),
        }
    }

    /// The next due date once a job due on `due` is done on `today`.
    /// An interval counts from the day it was done; a season moves to the
    /// next start after both today and the old due date, so doing a job
    /// early or late never doubles it up.
    pub fn next_due(&self, today: Date, due: Date, pack: &Pack) -> Option<Date> {
        match self {
            Self::Every { .. } => self.after(today),
            Self::Season(s) => {
                let from = today.max(due).add_days(1);
                dates::next_on_or_after(from, pack.season_start(s)?)
            }
        }
    }

    fn after(&self, from: Date) -> Option<Date> {
        match self {
            Self::Every {
                count,
                unit: Unit::Weeks,
            } => Some(from.add_days(count.checked_mul(7)?)),
            Self::Every {
                count,
                unit: Unit::Months,
            } => Some(from.add_months(*count)),
            Self::Season(_) => None,
        }
    }
}

/// Something in the house.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// A data pack preset key, or `custom`.
    pub kind: String,
}

impl Item {
    fn from_record(r: &Record) -> Self {
        Self {
            id: r.id.clone(),
            name: r.str("name").to_owned(),
            kind: r.str("kind").to_owned(),
        }
    }
}

/// A recurring care task of an item.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub item: String,
    pub title: String,
    pub schedule: Schedule,
    /// `YYYY-MM-DD`.
    pub next_due: String,
    pub last_done: Option<String>,
    /// The member the task is assigned to. A household's task needs one
    /// (task-input schema), so it is the adult who added the job.
    pub assignee: String,
    /// The due date `home.task.due` was last published for, so the daily
    /// check announces each due date once.
    pub notified_due: Option<String>,
}

impl Job {
    fn from_record(r: &Record) -> Option<Self> {
        let text = |f: &str| r.body.get(f).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            id: r.id.clone(),
            item: text("item")?,
            title: text("title")?,
            schedule: Schedule::from_json(r.body.get("schedule")?)?,
            next_due: text("next_due")?,
            last_done: text("last_done"),
            assignee: text("assignee").unwrap_or_default(),
            notified_due: text("notified_due"),
        })
    }

    fn body(&self) -> Value {
        json!({
            "item": self.item,
            "title": self.title,
            "schedule": self.schedule.to_json(),
            "next_due": self.next_due,
            "last_done": self.last_done,
            "assignee": self.assignee,
            "notified_due": self.notified_due,
        })
    }

    /// The task's `source_ref`.
    pub fn source_ref(&self) -> String {
        format!("job:{}", self.id)
    }

    /// Days from `today` until the job is due; negative when overdue.
    pub fn days_left(&self, today: &str) -> Option<i64> {
        Some(Date::parse(today)?.days_until(Date::parse(&self.next_due)?))
    }

    /// Whether the due date is before `today`.
    pub fn is_overdue(&self, today: &str) -> bool {
        self.next_due.as_str() < today
    }
}

/// One line of history.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub item_id: String,
    pub item_name: String,
    pub title: String,
    pub done_on: String,
    pub note: String,
}

impl Entry {
    fn from_record(r: &Record) -> Self {
        Self {
            id: r.id.clone(),
            item_id: r.str("item").to_owned(),
            item_name: r.str("item_name").to_owned(),
            title: r.str("title").to_owned(),
            done_on: r.str("done_on").to_owned(),
            note: r.str("note").to_owned(),
        }
    }
}

// ----- reading --------------------------------------------------------------

/// Every item, by name.
pub fn items() -> Result<Vec<Item>> {
    let rows = store::query(ITEMS, &Filter::new().order_by("name").limit(QUERY_LIMIT))?;
    Ok(rows.iter().map(Item::from_record).collect())
}

/// One item.
pub fn item(id: &str) -> Result<Option<Item>> {
    Ok(store::get(ITEMS, id)?.as_ref().map(Item::from_record))
}

/// Every job, soonest due first. A record that no longer parses is skipped
/// rather than failing the whole screen.
pub fn jobs() -> Result<Vec<Job>> {
    let rows = store::query(JOBS, &Filter::new().order_by("next_due").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(Job::from_record).collect())
}

/// One job.
pub fn job(id: &str) -> Result<Option<Job>> {
    Ok(store::get(JOBS, id)?.as_ref().and_then(Job::from_record))
}

/// The most recent history, newest first, optionally of one item.
pub fn history(item: Option<&str>, limit: u32) -> Result<Vec<Entry>> {
    let mut filter = Filter::new()
        .order_by_desc("done_on")
        .order_by_desc("$created_at")
        .limit(limit);
    if let Some(item) = item {
        filter = filter.eq("item", item);
    }
    let rows = store::query(HISTORY, &filter)?;
    Ok(rows.iter().map(Entry::from_record).collect())
}

/// How many jobs an item has.
pub fn job_count(item: &str) -> Result<usize> {
    Ok(store::query(JOBS, &Filter::new().eq("item", item).limit(QUERY_LIMIT))?.len())
}

// ----- writing --------------------------------------------------------------

/// The next free id with this prefix (`i`, `j`, `h`). Plugins have no random
/// source or clock of their own, so ids come from a counter record.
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

/// Creates an item.
pub fn add_item(name: &str, kind: &str, today: &str) -> Result<Item> {
    let id = next_id("i")?;
    store::put(
        ITEMS,
        &id,
        &json!({ "name": name, "kind": kind, "added": today }),
        Put::personal(),
    )?;
    Ok(Item {
        id,
        name: name.to_owned(),
        kind: kind.to_owned(),
    })
}

/// Creates a job on `item` and its task.
pub fn add_job(
    item: &Item,
    title: &str,
    schedule: Schedule,
    first_due: &Date,
    assignee: &str,
) -> Result<Job> {
    let job = Job {
        id: next_id("j")?,
        item: item.id.clone(),
        title: title.to_owned(),
        schedule,
        next_due: first_due.text(),
        last_done: None,
        assignee: assignee.to_owned(),
        notified_due: None,
    };
    save_job(&job)?;
    sync_task(&job, &item.name);
    Ok(job)
}

/// Writes a job record.
pub fn save_job(job: &Job) -> Result<()> {
    store::put(JOBS, &job.id, &job.body(), Put::personal())
}

/// Removes a job and its task. History stays.
pub fn remove_job(job: &Job) -> Result<()> {
    remove_task(job);
    store::delete(JOBS, &job.id)?;
    Ok(())
}

/// Marks a job done today: writes a history line, moves the due date on,
/// updates the task and tells the bus. Shared by the "Done" button and by
/// the daily check that notices a task ticked off on Home (`via` says which).
pub fn complete(
    today: &str,
    pack: &Pack,
    job: &mut Job,
    item_name: &str,
    note: &str,
    via: &str,
) -> Result<()> {
    let (Some(now), Some(due)) = (Date::parse(today), Date::parse(&job.next_due)) else {
        return Err(Error::failed("a date is malformed"));
    };
    let next = job
        .schedule
        .next_due(now, due, pack)
        .ok_or_else(|| Error::failed("no next due date"))?;
    store::put(
        HISTORY,
        &next_id("h")?,
        &json!({
            "job": job.id, "item": job.item, "item_name": item_name, "title": job.title,
            "done_on": today, "note": note, "via": via,
        }),
        Put::personal(),
    )?;
    job.last_done = Some(today.to_owned());
    job.next_due = next.text();
    job.notified_due = None;
    save_job(job)?;
    sync_task(job, item_name);
    // The record is saved; a bus problem must not make the person redo it.
    let payload = json!({ "item": item_name, "task": job.title, "done_on": today });
    if let Err(e) = bus::publish(TOPIC_DONE, &payload, DataClass::Personal) {
        log::warn(&format!("could not publish {TOPIC_DONE}: {e}"));
    }
    Ok(())
}

// ----- the task service -----------------------------------------------------

/// Creates or updates the job's task. The job is already saved, so a task
/// service problem is logged and the daily check tries again.
pub fn sync_task(job: &Job, item_name: &str) {
    if job.assignee.is_empty() {
        return;
    }
    let title: String = format!("{} ({item_name})", job.title)
        .chars()
        .take(200)
        .collect();
    let task = json!({
        "source_ref": job.source_ref(),
        "title": title,
        "due": job.next_due,
        "recurrence": job.schedule.recurrence(),
        "severity": "info",
        // Home upkeep is about the house, not about money or health.
        "data_class": "personal",
        "assignee": job.assignee,
        "link": { "plugin": "home-maintenance", "view": "item", "params": { "id": job.item } },
    });
    if let Err(e) = tasks::upsert(&task) {
        log::warn(&format!("could not update the task for {}: {e}", job.id));
    }
}

/// Removes the job's task, if there is one.
pub fn remove_task(job: &Job) {
    let found = tasks::list(&Filter::new().eq("source_ref", job.source_ref()).limit(1));
    match found {
        Ok(rows) => {
            if let Some(id) = rows.first().and_then(|t| t["id"].as_str())
                && let Err(e) = tasks::remove(id)
            {
                log::warn(&format!("could not remove the task for {}: {e}", job.id));
            }
        }
        Err(e) => log::warn(&format!("could not look up the task for {}: {e}", job.id)),
    }
}

/// A date as `3 March`, for lists and the summary.
pub fn due_label(date: &str) -> String {
    Date::parse(date).map_or_else(|| date.to_owned(), dates::label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> Pack {
        Pack::load().unwrap()
    }

    fn d(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    #[test]
    fn schedule_round_trips() {
        for s in [
            Schedule::Every {
                count: 3,
                unit: Unit::Months,
            },
            Schedule::Every {
                count: 2,
                unit: Unit::Weeks,
            },
            Schedule::Season("autumn".into()),
        ] {
            assert_eq!(Schedule::from_json(&s.to_json()), Some(s));
        }
        assert!(
            Schedule::from_json(&json!({ "every": { "count": 0, "unit": "months" } })).is_none()
        );
        assert!(Schedule::from_json(&json!({})).is_none());
    }

    #[test]
    fn recurrence_matches_the_task_schema() {
        assert_eq!(
            Schedule::Every {
                count: 3,
                unit: Unit::Months
            }
            .recurrence(),
            "every:3m"
        );
        assert_eq!(
            Schedule::Every {
                count: 2,
                unit: Unit::Weeks
            }
            .recurrence(),
            "every:2w"
        );
        assert_eq!(Schedule::Season("spring".into()).recurrence(), "yearly");
    }

    #[test]
    fn interval_counts_from_the_day_it_was_done() {
        let s = Schedule::Every {
            count: 3,
            unit: Unit::Months,
        };
        assert_eq!(
            s.first_due(d("2027-01-04"), &pack()).unwrap().text(),
            "2027-04-04"
        );
        assert_eq!(
            s.next_due(d("2027-05-01"), d("2027-04-04"), &pack())
                .unwrap()
                .text(),
            "2027-08-01"
        );
    }

    #[test]
    fn season_moves_to_the_next_start_after_today_and_the_old_due_date() {
        let s = Schedule::Season("spring".into());
        let p = pack();
        assert_eq!(
            s.first_due(d("2027-01-04"), &p).unwrap().text(),
            "2027-04-01"
        );
        // Done on time, and done early: both wait for next year.
        assert_eq!(
            s.next_due(d("2027-04-01"), d("2027-04-01"), &p)
                .unwrap()
                .text(),
            "2028-04-01"
        );
        assert_eq!(
            s.next_due(d("2027-03-20"), d("2027-04-01"), &p)
                .unwrap()
                .text(),
            "2028-04-01"
        );
        // Done very late: still the next spring ahead.
        assert_eq!(
            s.next_due(d("2027-09-01"), d("2027-04-01"), &p)
                .unwrap()
                .text(),
            "2028-04-01"
        );
    }

    #[test]
    fn overdue_means_before_today() {
        let job = Job {
            id: "j1".into(),
            item: "i1".into(),
            title: "t".into(),
            schedule: Schedule::Season("spring".into()),
            next_due: "2027-01-04".into(),
            last_done: None,
            assignee: String::new(),
            notified_due: None,
        };
        assert!(!job.is_overdue("2027-01-04"));
        assert!(job.is_overdue("2027-01-05"));
        assert_eq!(job.days_left("2027-01-01"), Some(3));
    }
}
