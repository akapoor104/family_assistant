//! The health summary, version 1 (DATA_FORMATS section 1.2): types, checks,
//! interview steps and the conversion between answers and the file.
//!
//! Built from self-report. Measures are bands, never readings. Nothing here
//! needs a diagnosis, and nothing here names a person.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::check::{Problem, check_label, is_clock_time, is_member_id, is_year_month};
use super::financial::{Taken, take};
use super::screens::{
    PreviewSection, Step, StepProblem, decimal, help, placeholder, plain, row, select, simple,
    step_for, text_field, whole,
};
use super::{Envelope, number, string_enum, text};

/// A health summary file.
pub type HealthFile = Envelope<Health>;

/// Interview slots for limitations.
pub const LIMITATION_SLOTS: usize = 3;
/// Interview slots for goals.
pub const GOAL_SLOTS: usize = 3;

string_enum! {
    /// How well someone gets around.
    Mobility {
        Unaided => ("walks_unaided", "Walks without help"),
        WithAid => ("walks_with_aid", "Walks with a cane or walker"),
        Wheelchair => ("uses_wheelchair", "Uses a wheelchair"),
        Limited => ("limited_mobility", "Gets around only a little"),
    }
}

string_enum! {
    /// A self-rating.
    Rating {
        Poor => ("poor", "Poor"),
        Fair => ("fair", "Fair"),
        Good => ("good", "Good"),
        Excellent => ("excellent", "Excellent"),
    }
}

string_enum! {
    /// Which way weight is going.
    WeightTrend {
        Losing => ("losing", "Going down"),
        Stable => ("stable", "Staying the same"),
        Gaining => ("gaining", "Going up"),
    }
}

string_enum! {
    /// A reading's band, never the reading.
    Band {
        Low => ("low", "Low"),
        Normal => ("normal", "Normal"),
        Elevated => ("elevated", "A little high"),
        High => ("high", "High"),
    }
}

string_enum! {
    /// How check-ins should sound.
    Tone {
        Gentle => ("gentle", "Gentle"),
        Direct => ("direct", "Straight to the point"),
        Cheerful => ("cheerful", "Cheerful"),
    }
}

/// Movement.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    /// Minutes of activity in a typical week.
    pub active_minutes_per_week: Option<u32>,
    /// Strength sessions in a typical week.
    pub strength_sessions_per_week: Option<u8>,
    /// How well they get around.
    pub mobility: Option<Mobility>,
}

/// Sleep.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sleep {
    /// Hours in a typical night.
    pub typical_hours: Option<f64>,
    /// How well they sleep.
    pub quality: Option<Rating>,
}

/// Eating and drinking.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Nutrition {
    /// How they rate their eating.
    pub self_rating: Option<Rating>,
    /// Cups of water a day.
    pub water_cups_per_day: Option<u8>,
}

/// Bands, not readings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measures {
    /// Weight direction.
    pub weight_trend: Option<WeightTrend>,
    /// Blood pressure band.
    pub blood_pressure_band: Option<Band>,
    /// Resting heart rate band.
    pub resting_heart_rate_band: Option<Band>,
}

/// Last routine visits, as year and month.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineCare {
    /// Last check-up, `YYYY-MM`.
    pub last_physical: Option<String>,
    /// Last dental visit, `YYYY-MM`.
    pub last_dental: Option<String>,
    /// Last eye exam, `YYYY-MM`.
    pub last_eye: Option<String>,
}

/// A goal in the person's words, with an order of importance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthGoal {
    /// Short label.
    pub label: String,
    /// 1 is the most important.
    pub priority: u8,
}

/// How the coach should talk.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    /// Time of day for check-ins, `HH:MM`.
    pub checkin_time: Option<String>,
    /// Tone.
    pub tone: Option<Tone>,
}

/// The `data` of a health summary, version 1. Only `member` is required.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    /// Member id of the person.
    pub member: String,
    /// Year of birth (never a full date).
    pub birth_year: Option<u16>,
    /// Movement.
    pub activity: Option<Activity>,
    /// Sleep.
    pub sleep: Option<Sleep>,
    /// Eating and drinking.
    pub nutrition: Option<Nutrition>,
    /// Bands.
    pub measures: Option<Measures>,
    /// Things that limit them, in a few words each.
    pub limitations: Option<Vec<String>>,
    /// Routine care.
    pub routine_care: Option<RoutineCare>,
    /// Goals.
    pub goals: Option<Vec<HealthGoal>>,
    /// Preferences.
    pub preferences: Option<Preferences>,
}

/// Section keys with titles and whether they are required.
pub(crate) const SECTIONS: &[(&str, &str, bool)] = &[
    ("member", "Person", true),
    ("birth_year", "Year of birth", false),
    ("activity", "Activity", false),
    ("sleep", "Sleep", false),
    ("nutrition", "Eating and drinking", false),
    ("measures", "Measures", false),
    ("limitations", "Limitations", false),
    ("routine_care", "Routine care", false),
    ("goals", "Goals", false),
    ("preferences", "Preferences", false),
];

fn range(path: &str, n: Option<u64>, hi: u64, out: &mut Vec<Problem>) {
    if n.is_some_and(|n| n > hi) {
        out.push(Problem::new(
            path,
            "is outside the range this format allows",
        ));
    }
}

pub(crate) fn check_member(
    member: &str,
    owner: &str,
    members: &[String],
    path: &str,
    out: &mut Vec<Problem>,
) {
    if !is_member_id(member) || member != owner || members != [owner.to_owned()] {
        out.push(Problem::new(path, "must be the member this file is for"));
    }
}

pub(crate) fn check_birth_year(v: u16, path: &str, out: &mut Vec<Problem>) {
    if !(1900..=2200).contains(&v) {
        out.push(Problem::new(path, "is not a year"));
    }
}

pub(crate) fn check_activity(v: &Activity, path: &str, out: &mut Vec<Problem>) {
    range(
        &format!("{path}.active_minutes_per_week"),
        v.active_minutes_per_week.map(u64::from),
        10_080,
        out,
    );
    range(
        &format!("{path}.strength_sessions_per_week"),
        v.strength_sessions_per_week.map(u64::from),
        21,
        out,
    );
}

pub(crate) fn check_sleep(v: &Sleep, path: &str, out: &mut Vec<Problem>) {
    if v.typical_hours
        .is_some_and(|h| !h.is_finite() || !(0.0..=24.0).contains(&h))
    {
        out.push(Problem::new(
            format!("{path}.typical_hours"),
            "must be from 0 to 24",
        ));
    }
}

pub(crate) fn check_nutrition(v: &Nutrition, path: &str, out: &mut Vec<Problem>) {
    range(
        &format!("{path}.water_cups_per_day"),
        v.water_cups_per_day.map(u64::from),
        30,
        out,
    );
}

pub(crate) fn check_limitations(v: &[String], path: &str, out: &mut Vec<Problem>) {
    if v.len() > 10 {
        out.push(Problem::new(
            path,
            "has more entries than this format allows",
        ));
    }
    for (i, s) in v.iter().enumerate() {
        check_label(s, &format!("{path}[{i}]"), out);
    }
}

pub(crate) fn check_routine_care(v: &RoutineCare, path: &str, out: &mut Vec<Problem>) {
    for (name, value) in [
        ("last_physical", &v.last_physical),
        ("last_dental", &v.last_dental),
        ("last_eye", &v.last_eye),
    ] {
        if value.as_deref().is_some_and(|s| !is_year_month(s)) {
            out.push(Problem::new(
                format!("{path}.{name}"),
                "must be a year and month (YYYY-MM)",
            ));
        }
    }
}

pub(crate) fn check_goals(v: &[HealthGoal], path: &str, out: &mut Vec<Problem>) {
    if v.len() > 10 {
        out.push(Problem::new(path, "has more goals than this format allows"));
    }
    for (i, g) in v.iter().enumerate() {
        check_label(&g.label, &format!("{path}[{i}].label"), out);
        if !(1..=10).contains(&g.priority) {
            out.push(Problem::new(
                format!("{path}[{i}].priority"),
                "must be from 1 to 10",
            ));
        }
    }
}

pub(crate) fn check_preferences(v: &Preferences, path: &str, out: &mut Vec<Problem>) {
    if v.checkin_time.as_deref().is_some_and(|s| !is_clock_time(s)) {
        out.push(Problem::new(
            format!("{path}.checkin_time"),
            "must be a time (HH:MM)",
        ));
    }
}

impl Health {
    /// Every check of the format, for a file whose envelope names `members`
    /// and `owner`.
    pub fn check_with(&self, members: &[String], owner: &str, path: &str, out: &mut Vec<Problem>) {
        let p = |s: &str| format!("{path}.{s}");
        check_member(&self.member, owner, members, &p("member"), out);
        if let Some(v) = self.birth_year {
            check_birth_year(v, &p("birth_year"), out);
        }
        if let Some(v) = &self.activity {
            check_activity(v, &p("activity"), out);
        }
        if let Some(v) = &self.sleep {
            check_sleep(v, &p("sleep"), out);
        }
        if let Some(v) = &self.nutrition {
            check_nutrition(v, &p("nutrition"), out);
        }
        if let Some(v) = &self.limitations {
            check_limitations(v, &p("limitations"), out);
        }
        if let Some(v) = &self.routine_care {
            check_routine_care(v, &p("routine_care"), out);
        }
        if let Some(v) = &self.goals {
            check_goals(v, &p("goals"), out);
        }
        if let Some(v) = &self.preferences {
            check_preferences(v, &p("preferences"), out);
        }
    }

    /// Whether the interview and the manual form hold every entry.
    #[must_use]
    pub fn fits_interview(&self) -> bool {
        self.limitations
            .as_ref()
            .is_none_or(|v| v.len() <= LIMITATION_SLOTS)
            && self.goals.as_ref().is_none_or(|v| v.len() <= GOAL_SLOTS)
    }
}

// ---- import ---------------------------------------------------------------

/// Reads the `data` object of an imported health file one section at a time.
pub(crate) fn import(
    data: Value,
    members: &[String],
    owner: &str,
) -> (Option<Health>, Vec<super::SectionStatus>, bool) {
    use super::{SectionState, SectionStatus};
    let Value::Object(mut map) = data else {
        return (None, Vec::new(), true);
    };
    let member = take::<String>(&mut map, "member", |v, o| {
        check_member(v, owner, members, "member", o)
    });
    let birth_year = take::<u16>(&mut map, "birth_year", |v, o| {
        check_birth_year(*v, "birth_year", o)
    });
    let activity = take::<Activity>(&mut map, "activity", |v, o| {
        check_activity(v, "activity", o)
    });
    let sleep = take::<Sleep>(&mut map, "sleep", |v, o| check_sleep(v, "sleep", o));
    let nutrition = take::<Nutrition>(&mut map, "nutrition", |v, o| {
        check_nutrition(v, "nutrition", o)
    });
    let measures = take::<Measures>(&mut map, "measures", |_, _| {});
    let limitations = take::<Vec<String>>(&mut map, "limitations", |v, o| {
        check_limitations(v, "limitations", o)
    });
    let care = take::<RoutineCare>(&mut map, "routine_care", |v, o| {
        check_routine_care(v, "routine_care", o)
    });
    let goals = take::<Vec<HealthGoal>>(&mut map, "goals", |v, o| check_goals(v, "goals", o));
    let preferences = take::<Preferences>(&mut map, "preferences", |v, o| {
        check_preferences(v, "preferences", o)
    });
    let unknown = !map.is_empty();

    fn state<T>(t: &Taken<T>) -> SectionState {
        match t {
            Taken::Missing => SectionState::Missing,
            Taken::Read(_) => SectionState::Read,
            Taken::Refused(why) => SectionState::NotRead(why),
        }
    }
    let statuses = SECTIONS
        .iter()
        .map(|(key, title, _)| SectionStatus {
            key,
            title,
            state: match *key {
                "member" => state(&member),
                "birth_year" => state(&birth_year),
                "activity" => state(&activity),
                "sleep" => state(&sleep),
                "nutrition" => state(&nutrition),
                "measures" => state(&measures),
                "limitations" => state(&limitations),
                "routine_care" => state(&care),
                "goals" => state(&goals),
                _ => state(&preferences),
            },
        })
        .collect();
    fn read<T>(t: Taken<T>) -> Option<T> {
        match t {
            Taken::Read(v) => Some(v),
            _ => None,
        }
    }
    let data = read(member).map(|member| Health {
        member,
        birth_year: read(birth_year),
        activity: read(activity),
        sleep: read(sleep),
        nutrition: read(nutrition),
        measures: read(measures),
        limitations: read(limitations),
        routine_care: read(care),
        goals: read(goals),
        preferences: read(preferences),
    });
    (data, statuses, unknown)
}

// ---- preview --------------------------------------------------------------

fn lines(items: Vec<Option<(String, String)>>) -> Vec<(String, String)> {
    items.into_iter().flatten().collect()
}

impl Health {
    /// Every section that is present, as rows to show.
    pub(crate) fn preview(&self) -> Vec<PreviewSection> {
        let mut out = vec![PreviewSection::new("member", "Person").entry(
            "Person",
            lines(vec![
                Some(row("Member", self.member.clone())),
                self.birth_year.map(|y| row("Born in", y.to_string())),
            ]),
        )];
        if let Some(a) = &self.activity {
            out.push(PreviewSection::new("activity", "Activity").entry(
                "Activity",
                lines(vec![
                        a.active_minutes_per_week
                            .map(|v| row("Active minutes a week", v.to_string())),
                        a.strength_sessions_per_week
                            .map(|v| row("Strength sessions a week", v.to_string())),
                        a.mobility.map(|v| row("Getting around", v.label())),
                    ]),
            ));
        }
        if let Some(s) = &self.sleep {
            out.push(PreviewSection::new("sleep", "Sleep").entry(
                "Sleep",
                lines(vec![
                    s.typical_hours.map(|v| row("Hours a night", plain(v))),
                    s.quality.map(|v| row("Quality", v.label())),
                ]),
            ));
        }
        if let Some(n) = &self.nutrition {
            out.push(
                PreviewSection::new("nutrition", "Eating and drinking").entry(
                    "Eating and drinking",
                    lines(vec![
                        n.self_rating.map(|v| row("Eating", v.label())),
                        n.water_cups_per_day
                            .map(|v| row("Cups of water a day", v.to_string())),
                    ]),
                ),
            );
        }
        if let Some(m) = &self.measures {
            out.push(PreviewSection::new("measures", "Measures").entry(
                "Measures",
                lines(vec![
                    m.weight_trend.map(|v| row("Weight", v.label())),
                    m.blood_pressure_band.map(|v| row("Blood pressure", v.label())),
                    m.resting_heart_rate_band.map(|v| row("Resting heart rate", v.label())),
                ]),
            ));
        }
        if let Some(l) = &self.limitations {
            let mut sec = PreviewSection::new("limitations", "Limitations");
            for (i, s) in l.iter().enumerate() {
                sec = sec.entry(
                    &format!("Limitation {}", i + 1),
                    vec![row("In their words", s.clone())],
                );
            }
            out.push(sec);
        }
        if let Some(c) = &self.routine_care {
            out.push(PreviewSection::new("routine_care", "Routine care").entry(
                "Last visits",
                lines(vec![
                    c.last_physical.as_ref().map(|v| row("Check-up", v.clone())),
                    c.last_dental.as_ref().map(|v| row("Dentist", v.clone())),
                    c.last_eye.as_ref().map(|v| row("Eye exam", v.clone())),
                ]),
            ));
        }
        if let Some(g) = &self.goals {
            let mut sec = PreviewSection::new("goals", "Goals");
            for (i, goal) in g.iter().enumerate() {
                sec = sec.entry(
                    &format!("Goal {}", i + 1),
                    vec![
                        row("Goal", goal.label.clone()),
                        row("Importance", goal.priority.to_string()),
                    ],
                );
            }
            out.push(sec);
        }
        if let Some(p) = &self.preferences {
            out.push(PreviewSection::new("preferences", "Preferences").entry(
                "Check-ins",
                lines(vec![
                    p.checkin_time.as_ref().map(|v| row("Time of day", v.clone())),
                    p.tone.map(|v| row("Tone", v.label())),
                ]),
            ));
        }
        out
    }
}

// ---- interview ------------------------------------------------------------

macro_rules! opts {
    ($ty:ty) => {
        <$ty>::ALL
            .iter()
            .map(|t| (t.as_str().to_owned(), t.label().to_owned()))
            .collect::<Vec<_>>()
    };
}

/// The interview steps. `for_other` is true when someone is filling it in
/// for the person (a guardian for a child, a helper for a grandparent): the
/// wording then speaks of "them" rather than "you".
pub(crate) fn steps(for_other: bool) -> Vec<Step> {
    let you = if for_other { "they" } else { "you" };
    let your = if for_other { "their" } else { "your" };
    let intro = if for_other {
        "You are answering for someone else. Answer as best you can for them. "
    } else {
        ""
    };
    let mut limits = Step::new(
        "limitations",
        "Things that get in the way",
        &format!("{intro}A few words each, such as knee pain on stairs. No names, no long numbers, no dates."),
    )
    .simple("Is there anything that makes moving or daily life harder?");
    for n in 1..=LIMITATION_SLOTS {
        limits = limits.field(text_field(
            &format!("lim_{n}"),
            &format!("Limitation {n}"),
            80,
        ));
    }
    let mut goals = Step::new(
        "goals",
        "What would be good to work on?",
        &format!("{intro}Short goals in {your} own words. The first is the most important."),
    )
    .simple("What would you like to do more of?");
    for n in 1..=GOAL_SLOTS {
        goals = goals.field(placeholder(
            text_field(&format!("hg_{n}"), &format!("Goal {n}"), 80),
            "For example: Walk 20 minutes daily",
        ));
    }
    vec![
        Step::new(
            "about",
            "About the person",
            &format!("{intro}Only the year of birth, not the full date."),
        )
        .simple("What year were they born?")
        .field(whole("birth_year", "Year of birth", 1900, 2200)),
        Step::new(
            "activity",
            "Moving around",
            &format!("{intro}In a usual week, how active {you} are."),
        )
        .simple("How much do they move in a week?")
        .fields(vec![
            help(
                whole("act_minutes", "Minutes of activity in a week", 0, 10_080),
                "Walking, sports, gardening, playing: anything that gets the heart going a bit.",
            ),
            whole("act_strength", "Days with strength exercise", 0, 7),
            select("act_mobility", "Getting around", &opts!(Mobility)),
        ]),
        Step::new("sleep", "Sleep", &format!("{intro}On a usual night."))
            .simple("How do they sleep?")
            .fields(vec![
                decimal("sleep_hours", "Hours of sleep", 0.0, 24.0, 0.5),
                select("sleep_quality", "How well", &opts!(Rating)),
            ]),
        Step::new(
            "nutrition",
            "Eating and drinking",
            &format!("{intro}A general feeling is enough."),
        )
        .simple("How do they eat and drink?")
        .fields(vec![
            select("nut_rating", "How is the eating", &opts!(Rating)),
            whole("nut_water", "Cups of water a day", 0, 30),
        ]),
        Step::new(
            "measures",
            "Checks you know about",
            &format!("{intro}Choose a band, never a number. Skip any you do not know."),
        )
        .simple("Skip anything you are not sure of.")
        .fields(vec![
            select("me_weight", "Weight lately", &opts!(WeightTrend)),
            simple(
                select("me_bp", "Blood pressure", &opts!(Band)),
                "As the doctor described it",
            ),
            select("me_hr", "Resting heart rate", &opts!(Band)),
        ]),
        limits,
        Step::new(
            "care",
            "Check-ups",
            &format!(
                "{intro}Year and month of the last visit, like 2026-05. Skip any you do not know."
            ),
        )
        .simple("When was the last visit? Year and month.")
        .fields(vec![
            placeholder(text_field("care_physical", "Last check-up", 7), "YYYY-MM"),
            placeholder(
                text_field("care_dental", "Last dentist visit", 7),
                "YYYY-MM",
            ),
            placeholder(text_field("care_eye", "Last eye exam", 7), "YYYY-MM"),
        ]),
        goals,
        Step::new(
            "preferences",
            "How to check in",
            &format!("{intro}When and how check-ins should sound."),
        )
        .simple("When should we check in, and how?")
        .fields(vec![
            placeholder(
                text_field("pref_time", "Time of day", 5),
                "HH:MM, for example 09:00",
            ),
            select("pref_tone", "Tone", &opts!(Tone)),
        ]),
    ]
}

fn step_of_section(root: &str) -> String {
    match root {
        "member" | "birth_year" => "about",
        "routine_care" => "care",
        "preferences" => "preferences",
        other => other,
    }
    .to_owned()
}

/// Turns the answers into the file's data.
pub(crate) fn build(
    answers: &Map<String, Value>,
    member: &str,
) -> Result<Health, Vec<StepProblem>> {
    let mut bad: Vec<StepProblem> = Vec::new();
    let mut int = |key: &str, step: &str, hi: f64| -> Option<u32> {
        number(answers, key).and_then(|n| {
            if n.is_finite() && (0.0..=hi).contains(&n) {
                // Range checked just above.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                Some(n.round() as u32)
            } else {
                bad.push(StepProblem::new(
                    step,
                    "A number is outside what is allowed.",
                ));
                None
            }
        })
    };
    let birth_year = int("birth_year", "about", 2200.0).map(|v| u16::try_from(v).unwrap_or(0));
    let minutes = int("act_minutes", "activity", 10_080.0);
    let strength = int("act_strength", "activity", 21.0).map(|v| u8::try_from(v).unwrap_or(0));
    let water = int("nut_water", "nutrition", 30.0).map(|v| u8::try_from(v).unwrap_or(0));
    let hours = number(answers, "sleep_hours").filter(|h| (0.0..=24.0).contains(h));
    if answers.contains_key("sleep_hours") && hours.is_none() {
        bad.push(StepProblem::new(
            "sleep",
            "Hours of sleep must be from 0 to 24.",
        ));
    }
    let activity = Activity {
        active_minutes_per_week: minutes,
        strength_sessions_per_week: strength,
        mobility: text(answers, "act_mobility").and_then(Mobility::parse),
    };
    let sleep = Sleep {
        typical_hours: hours,
        quality: text(answers, "sleep_quality").and_then(Rating::parse),
    };
    let nutrition = Nutrition {
        self_rating: text(answers, "nut_rating").and_then(Rating::parse),
        water_cups_per_day: water,
    };
    let measures = Measures {
        weight_trend: text(answers, "me_weight").and_then(WeightTrend::parse),
        blood_pressure_band: text(answers, "me_bp").and_then(Band::parse),
        resting_heart_rate_band: text(answers, "me_hr").and_then(Band::parse),
    };
    let limitations: Vec<String> = (1..=LIMITATION_SLOTS)
        .filter_map(|n| text(answers, &format!("lim_{n}")).map(str::to_owned))
        .collect();
    let care = RoutineCare {
        last_physical: text(answers, "care_physical").map(str::to_owned),
        last_dental: text(answers, "care_dental").map(str::to_owned),
        last_eye: text(answers, "care_eye").map(str::to_owned),
    };
    let goals: Vec<HealthGoal> = (1..=GOAL_SLOTS)
        .filter_map(|n| text(answers, &format!("hg_{n}")).map(str::to_owned))
        .enumerate()
        .map(|(i, label)| HealthGoal {
            label,
            priority: u8::try_from(i + 1).unwrap_or(10),
        })
        .collect();
    let preferences = Preferences {
        checkin_time: text(answers, "pref_time").map(str::to_owned),
        tone: text(answers, "pref_tone").and_then(Tone::parse),
    };
    let data = Health {
        member: member.to_owned(),
        birth_year,
        activity: (activity != Activity::default()).then_some(activity),
        sleep: (sleep != Sleep::default()).then_some(sleep),
        nutrition: (nutrition != Nutrition::default()).then_some(nutrition),
        measures: (measures != Measures::default()).then_some(measures),
        limitations: (!limitations.is_empty()).then_some(limitations),
        routine_care: (care != RoutineCare::default()).then_some(care),
        goals: (!goals.is_empty()).then_some(goals),
        preferences: (preferences != Preferences::default()).then_some(preferences),
    };
    if bad.is_empty() {
        let mut problems = Vec::new();
        data.check_with(&[member.to_owned()], member, "data", &mut problems);
        bad.extend(problems.iter().map(|p| step_for(p, &step_of_section)));
    }
    if bad.is_empty() { Ok(data) } else { Err(bad) }
}

/// The answers that would produce `data`.
pub(crate) fn answers(data: &Health) -> Map<String, Value> {
    let mut a = Map::new();
    let mut put = |k: &str, v: Value| {
        a.insert(k.to_owned(), v);
    };
    if let Some(v) = data.birth_year {
        put("birth_year", json!(v));
    }
    if let Some(x) = &data.activity {
        if let Some(v) = x.active_minutes_per_week {
            put("act_minutes", json!(v));
        }
        if let Some(v) = x.strength_sessions_per_week {
            put("act_strength", json!(v));
        }
        if let Some(v) = x.mobility {
            put("act_mobility", json!(v.as_str()));
        }
    }
    if let Some(x) = &data.sleep {
        if let Some(v) = x.typical_hours {
            put("sleep_hours", json!(v));
        }
        if let Some(v) = x.quality {
            put("sleep_quality", json!(v.as_str()));
        }
    }
    if let Some(x) = &data.nutrition {
        if let Some(v) = x.self_rating {
            put("nut_rating", json!(v.as_str()));
        }
        if let Some(v) = x.water_cups_per_day {
            put("nut_water", json!(v));
        }
    }
    if let Some(x) = &data.measures {
        if let Some(v) = x.weight_trend {
            put("me_weight", json!(v.as_str()));
        }
        if let Some(v) = x.blood_pressure_band {
            put("me_bp", json!(v.as_str()));
        }
        if let Some(v) = x.resting_heart_rate_band {
            put("me_hr", json!(v.as_str()));
        }
    }
    for (i, s) in data
        .limitations
        .iter()
        .flatten()
        .take(LIMITATION_SLOTS)
        .enumerate()
    {
        put(&format!("lim_{}", i + 1), json!(s));
    }
    if let Some(x) = &data.routine_care {
        for (k, v) in [
            ("care_physical", &x.last_physical),
            ("care_dental", &x.last_dental),
            ("care_eye", &x.last_eye),
        ] {
            if let Some(v) = v {
                put(k, json!(v));
            }
        }
    }
    let mut goals: Vec<&HealthGoal> = data.goals.iter().flatten().collect();
    goals.sort_by_key(|g| g.priority);
    for (i, g) in goals.into_iter().take(GOAL_SLOTS).enumerate() {
        put(&format!("hg_{}", i + 1), json!(g.label));
    }
    if let Some(x) = &data.preferences {
        if let Some(v) = &x.checkin_time {
            put("pref_time", json!(v));
        }
        if let Some(v) = x.tone {
            put("pref_tone", json!(v.as_str()));
        }
    }
    a
}
