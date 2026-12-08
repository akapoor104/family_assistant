//! What the plugin stores, and the helpers that read and write it.
//!
//! Collections, all for the member (`ctx.subject`) and all `sensitive`
//! (CLAUDE.md rule 5: health data), stored sealed by the host:
//!
//! | Collection | Id | Holds |
//! |---|---|---|
//! | `habits` | `hb1`, ... | One habit: kind, target, schedule, the last wording |
//! | `checkins` | `<habit>_<date>` | What was done on one day for one habit |
//! | `meta` | `counter`, `settings`, `state` | Id counter, preferences, bookkeeping |
//! | `summary_files`, `summary_drafts` | | The health summary file (SDK module) |
//!
//! Tasks are found again by `source_ref` (`checkin:<date>`). Their titles are
//! generic: no habit, measure or number ever goes into a task title, an event
//! payload, a log line or the summary card.

use fa_plugin_sdk::prelude::*;

use crate::dates;

pub const HABITS: &str = "habits";
pub const CHECKINS: &str = "checkins";
const META: &str = "meta";

pub const TOPIC_DAILY: &str = "schedule.health-coach.daily";
pub const TOPIC_RESULT: &str = "decide.result";
pub const TOPIC_MISSED: &str = "health.checkin.missed";
pub const TOPIC_MILESTONE: &str = "goal.milestone.reached";

/// Most records of each collection a query reads.
pub const QUERY_LIMIT: u32 = 1000;
/// Most habits a member keeps.
pub const MAX_HABITS: usize = 8;
/// The only title that leaves the server for a check-in task.
pub const GENERIC_TITLE: &str = "Health check-in";

/// What a habit is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Walking,
    Sleep,
    Water,
    Strength,
    /// Kid: active play.
    Play,
    /// Kid: going to bed on time.
    Bedtime,
    Custom,
}

impl Kind {
    /// Every kind, in the order they are offered.
    pub const ALL: [Kind; 7] = [
        Kind::Walking,
        Kind::Sleep,
        Kind::Water,
        Kind::Strength,
        Kind::Play,
        Kind::Bedtime,
        Kind::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Walking => "walking",
            Self::Sleep => "sleep",
            Self::Water => "water",
            Self::Strength => "strength",
            Self::Play => "play",
            Self::Bedtime => "bedtime",
            Self::Custom => "custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Walking => "Walking",
            Self::Sleep => "Sleep",
            Self::Water => "Water",
            Self::Strength => "Strength",
            Self::Play => "Active play",
            Self::Bedtime => "Bedtime on time",
            Self::Custom => "My own habit",
        }
    }

    /// Whether a child may keep this habit (no measures of the body).
    pub fn kid_ok(self) -> bool {
        matches!(self, Self::Play | Self::Water | Self::Bedtime)
    }

    /// Whether an adult may keep this habit.
    pub fn adult_ok(self) -> bool {
        !matches!(self, Self::Play | Self::Bedtime)
    }

    /// The unit of the amount, plural.
    pub fn unit(self) -> &'static str {
        match self {
            Self::Walking | Self::Play => "minutes",
            Self::Sleep => "hours",
            Self::Water => "glasses",
            Self::Strength => "sessions",
            Self::Bedtime => "nights",
            Self::Custom => "times",
        }
    }

    /// A starting amount for one day. Modest and always editable; these are
    /// starting points, not recommendations (DECISIONS 553).
    pub fn default_target(self, kid: bool) -> f64 {
        match self {
            Self::Walking => 20.0,
            Self::Sleep => 7.0,
            Self::Water if kid => 4.0,
            Self::Water => 6.0,
            Self::Play => 30.0,
            Self::Strength | Self::Bedtime | Self::Custom => 1.0,
        }
    }

    /// Strength is a few days a week; everything else is daily.
    pub fn default_schedule(self) -> (Schedule, u8) {
        match self {
            Self::Strength => (Schedule::Weekly, 2),
            _ => (Schedule::Daily, 7),
        }
    }

    /// Whether a second entry on the same day adds to the first (glasses,
    /// minutes) or replaces it (hours slept, a night).
    pub fn adds_up(self) -> bool {
        !matches!(self, Self::Sleep | Self::Bedtime)
    }

    /// The plain word used in a request for wording. Fixed text: a custom
    /// habit's own name is never used.
    pub fn word(self) -> &'static str {
        match self {
            Self::Walking => "walking",
            Self::Sleep => "a sleep routine",
            Self::Water => "drinking water",
            Self::Strength => "gentle strength exercises",
            Self::Play => "active play",
            Self::Bedtime => "going to bed on time",
            Self::Custom => "a healthy habit",
        }
    }
}

/// How often a habit is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    Daily,
    Weekly,
}

impl Schedule {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            _ => None,
        }
    }
}

/// A request for wording that has not answered yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub request: String,
    pub day: String,
}

/// Wording the local model wrote, kept with the day it was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Wording {
    pub text: String,
    pub day: String,
}

/// One habit.
#[derive(Debug, Clone, PartialEq)]
pub struct Habit {
    pub id: String,
    pub kind: Kind,
    /// The member's own name for a custom habit; empty otherwise.
    pub name: String,
    /// The amount that makes a day count.
    pub target: f64,
    pub schedule: Schedule,
    /// Days a week that make a weekly habit's week count (1 to 7).
    pub per_week: u8,
    pub created: String,
    /// The streak length last announced as a milestone (0 for none).
    pub milestone: u32,
    pub pending: Option<Pending>,
    pub wording: Option<Wording>,
    /// The day wording was last asked for.
    pub asked_day: String,
}

fn opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl Habit {
    pub fn from_record(r: &Record) -> Option<Self> {
        let b = &r.body;
        let pending = b.get("pending").filter(|p| p.is_object()).map(|p| Pending {
            request: opt_str(p, "request").unwrap_or_default(),
            day: opt_str(p, "day").unwrap_or_default(),
        });
        let wording = b
            .get("wording")
            .filter(|p| p.is_object())
            .map(|p| Wording {
                text: opt_str(p, "text").unwrap_or_default(),
                day: opt_str(p, "day").unwrap_or_default(),
            })
            .filter(|w| !w.text.is_empty());
        Some(Self {
            id: r.id.clone(),
            kind: Kind::parse(r.str("kind"))?,
            name: r.str("name").to_owned(),
            target: b.get("target").and_then(Value::as_f64).unwrap_or(1.0),
            schedule: Schedule::parse(r.str("schedule")).unwrap_or(Schedule::Daily),
            per_week: b
                .get("per_week")
                .and_then(Value::as_u64)
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| (1..=7).contains(n))
                .unwrap_or(7),
            created: r.str("created").to_owned(),
            milestone: b
                .get("milestone")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            pending,
            wording,
            asked_day: r.str("asked_day").to_owned(),
        })
    }

    pub fn body(&self) -> Value {
        json!({
            "kind": self.kind.as_str(),
            "name": self.name,
            "target": self.target,
            "schedule": self.schedule.as_str(),
            "per_week": self.per_week,
            "created": self.created,
            "milestone": self.milestone,
            "pending": self.pending.as_ref().map(|p| json!({ "request": p.request, "day": p.day })),
            "wording": self.wording.as_ref().map(|w| json!({ "text": w.text, "day": w.day })),
            "asked_day": self.asked_day,
        })
    }

    /// The name shown to the member.
    pub fn title(&self) -> String {
        if self.kind == Kind::Custom && !self.name.is_empty() {
            self.name.clone()
        } else {
            self.kind.label().to_owned()
        }
    }

    /// `20 minutes`, `1 session`, or nothing for a plain yes-or-no habit.
    pub fn target_text(&self) -> String {
        let unit = if (self.target - 1.0).abs() < f64::EPSILON {
            self.kind.unit().trim_end_matches('s')
        } else {
            self.kind.unit()
        };
        format!("{} {unit}", number(self.target))
    }

    pub fn tag(&self) -> String {
        format!("msg:{}", self.id)
    }
}

/// One day of one habit.
#[derive(Debug, Clone, PartialEq)]
pub struct Checkin {
    pub habit: String,
    pub date: String,
    pub amount: f64,
}

impl Checkin {
    fn from_record(r: &Record) -> Option<Self> {
        Some(Self {
            habit: r.str("habit").to_owned(),
            date: r.str("date").to_owned(),
            amount: r.body.get("amount").and_then(Value::as_f64)?,
        })
    }

    pub fn id(habit: &str, date: &str) -> String {
        format!("{habit}_{date}")
    }
}

/// The member's preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// A daily "Health check-in" task.
    pub reminders: bool,
    /// Publish `health.checkin.missed` after this many days with no check-in
    /// at all (0 for never).
    pub missed_after: u8,
    /// Ask the local model for friendlier wording.
    pub ai_wording: bool,
    /// Set once a child has used the plugin: a guardian then sees the
    /// child-suitable habits too.
    pub kid: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            reminders: true,
            missed_after: 0,
            ai_wording: false,
            kid: false,
        }
    }
}

// ----- reading --------------------------------------------------------------

pub fn habits() -> Result<Vec<Habit>> {
    let rows = store::query(
        HABITS,
        &Filter::new().order_by("created").limit(QUERY_LIMIT),
    )?;
    Ok(rows.iter().filter_map(Habit::from_record).collect())
}

pub fn habit(id: &str) -> Result<Option<Habit>> {
    Ok(store::get(HABITS, id)?
        .as_ref()
        .and_then(Habit::from_record))
}

pub fn checkins(habit: &str) -> Result<Vec<Checkin>> {
    let rows = store::query(
        CHECKINS,
        &Filter::new()
            .eq("habit", habit)
            .order_by("date")
            .limit(QUERY_LIMIT),
    )?;
    Ok(rows.iter().filter_map(Checkin::from_record).collect())
}

pub fn all_checkins() -> Result<Vec<Checkin>> {
    let rows = store::query(CHECKINS, &Filter::new().order_by("date").limit(QUERY_LIMIT))?;
    Ok(rows.iter().filter_map(Checkin::from_record).collect())
}

pub fn settings() -> Result<Settings> {
    let d = Settings::default();
    let Some(r) = store::get(META, "settings")? else {
        return Ok(d);
    };
    let b = &r.body;
    Ok(Settings {
        reminders: b
            .get("reminders")
            .and_then(Value::as_bool)
            .unwrap_or(d.reminders),
        missed_after: b
            .get("missed_after")
            .and_then(Value::as_u64)
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| *n <= 7)
            .unwrap_or(0),
        ai_wording: b
            .get("ai_wording")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        kid: b.get("kid").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn save_settings(s: &Settings) -> Result<()> {
    store::put(
        META,
        "settings",
        &json!({
            "reminders": s.reminders,
            "missed_after": s.missed_after,
            "ai_wording": s.ai_wording,
            "kid": s.kid,
        }),
        Put::sensitive(),
    )
}

/// The day a lapse was last reported for, so it is reported once.
pub fn missed_for() -> Result<String> {
    Ok(store::get(META, "state")?
        .map(|r| r.str("missed_for").to_owned())
        .unwrap_or_default())
}

pub fn save_missed_for(day: &str) -> Result<()> {
    store::put(
        META,
        "state",
        &json!({ "missed_for": day }),
        Put::sensitive(),
    )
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
        Put::sensitive(),
    )?;
    Ok(format!("{prefix}{next}"))
}

pub fn save_habit(h: &Habit) -> Result<()> {
    store::put(HABITS, &h.id, &h.body(), Put::sensitive())
}

pub fn save_checkin(c: &Checkin, via: &str) -> Result<()> {
    store::put(
        CHECKINS,
        &Checkin::id(&c.habit, &c.date),
        &json!({ "habit": c.habit, "date": c.date, "amount": c.amount, "via": via }),
        Put::sensitive(),
    )
}

/// Deletes a habit with its check-ins.
pub fn remove_habit(h: &Habit) -> Result<()> {
    for c in checkins(&h.id)? {
        store::delete(CHECKINS, &Checkin::id(&c.habit, &c.date))?;
    }
    store::delete(HABITS, &h.id)?;
    Ok(())
}

// ----- tasks ----------------------------------------------------------------

/// `checkin:<date>`.
pub fn task_ref(date: &str) -> String {
    format!("checkin:{date}")
}

/// The check-in task of a day: a `sensitive` task with a generic title in
/// both places, so nothing about the habits can leave the server.
pub fn checkin_task(date: &str, due: &str) -> Value {
    json!({
        "source_ref": task_ref(date),
        "title": GENERIC_TITLE,
        "public_title": GENERIC_TITLE,
        "data_class": "sensitive",
        "due": due,
        "link": { "plugin": "health-coach", "view": "home", "params": {} },
    })
}

pub fn sync_task(task: &Value) {
    if let Err(e) = tasks::upsert(task) {
        log::warn(&format!("could not save a task: {e}"));
    }
}

/// Completes (or with `remove` deletes) the task with this `source_ref`.
pub fn finish_task(source_ref: &str, remove: bool) {
    let Ok(found) = tasks::list(&Filter::new().eq("source_ref", source_ref).limit(5)) else {
        return;
    };
    for t in found {
        let Some(id) = t["id"].as_str() else { continue };
        let result = if remove {
            tasks::remove(id)
        } else if t["state"] == "done" {
            Ok(())
        } else {
            tasks::complete(id)
        };
        if let Err(e) = result {
            log::warn(&format!("could not update a task: {e}"));
        }
    }
}

// ----- shared formatting ----------------------------------------------------

/// A number as plain digits: `20`, `7.5`.
pub fn number(x: f64) -> String {
    let tenths = (x * 10.0).round();
    if (tenths % 10.0).abs() < f64::EPSILON {
        format!("{:.0}", tenths / 10.0)
    } else {
        format!("{:.1}", tenths / 10.0)
    }
}

/// The offset of `ctx.now` (`-08:00`, `Z`), for a timestamp due time.
pub fn offset_of(now: &str) -> &str {
    now.get(19..)
        .map(|rest| rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit()))
        .filter(|o| !o.is_empty())
        .unwrap_or("Z")
}

/// The day number of `ctx.today()`.
pub fn today_number(cx: &Ctx) -> i64 {
    dates::day_of(cx.today()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.as_str()), Some(k));
        }
        assert_eq!(Kind::parse("yoga"), None);
    }

    #[test]
    fn kid_and_adult_kinds_do_not_overlap_by_accident() {
        assert!(Kind::Play.kid_ok() && !Kind::Play.adult_ok());
        assert!(Kind::Water.kid_ok() && Kind::Water.adult_ok());
        assert!(!Kind::Custom.kid_ok(), "a child has no free-text habits");
        assert!(!Kind::Sleep.kid_ok(), "a child has no hours-slept measure");
        assert!(!Kind::Strength.kid_ok());
    }

    #[test]
    fn numbers_and_offsets() {
        assert_eq!(number(20.0), "20");
        assert_eq!(number(7.5), "7.5");
        assert_eq!(offset_of("2027-01-04T08:15:00-08:00"), "-08:00");
        assert_eq!(offset_of("2027-01-04T08:15:00Z"), "Z");
        assert_eq!(offset_of("2027-01-04T08:15:00.250+01:00"), "+01:00");
    }

    #[test]
    fn target_text_uses_the_singular_for_one() {
        let h = Habit {
            id: "hb1".into(),
            kind: Kind::Strength,
            name: String::new(),
            target: 1.0,
            schedule: Schedule::Weekly,
            per_week: 2,
            created: "2027-01-01".into(),
            milestone: 0,
            pending: None,
            wording: None,
            asked_day: String::new(),
        };
        assert_eq!(h.target_text(), "1 session");
    }
}
