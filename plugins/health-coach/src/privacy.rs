//! The rule that matters (CLAUDE.md rule 6): no habit name, measure or number
//! of a member's health reaches an event payload, a task title, the summary
//! card or the report. The test builds every one of them from a member whose
//! habits and answers are full of recognisable detail, and looks for it.

use crate::coach;
use crate::daily;
use crate::events;
use crate::model::{Checkin, Habit, Kind, Schedule, Settings};
use crate::summary;

/// Strings and numbers that must never appear in anything that leaves the
/// member's own screen.
const DETAIL: [&str; 14] = [
    "zumba",
    "knee",
    "walking",
    "walk",
    "sleep",
    "water",
    "strength",
    "minutes",
    "glasses",
    "hours",
    "37",
    "6.5",
    "elevated",
    "blood",
];

fn habits() -> Vec<Habit> {
    let mk = |id: &str, kind, name: &str, target, milestone| Habit {
        id: id.into(),
        kind,
        name: name.into(),
        target,
        schedule: Schedule::Daily,
        per_week: 7,
        created: "2026-12-01".into(),
        milestone,
        pending: None,
        wording: None,
        asked_day: String::new(),
    };
    vec![
        mk("hb1", Kind::Custom, "Zumba for my knee", 37.0, 7),
        mk("hb2", Kind::Walking, "", 37.0, 0),
        mk("hb3", Kind::Sleep, "", 6.5, 0),
    ]
}

fn checkins() -> Vec<Checkin> {
    ["hb1", "hb2", "hb3"]
        .iter()
        .flat_map(|h| {
            ["2027-01-01", "2027-01-02", "2027-01-03"]
                .iter()
                .map(move |d| Checkin {
                    habit: (*h).into(),
                    date: (*d).into(),
                    amount: 37.0,
                })
        })
        .collect()
}

fn assert_clean(what: &str, text: &str) {
    let lower = text.to_lowercase();
    for d in DETAIL {
        assert!(!lower.contains(d), "{what} contains {d:?}: {text}");
    }
}

#[test]
fn no_habit_name_or_number_reaches_an_event_a_task_or_the_summary() {
    // Events: the missed fact and every milestone, for both schedules.
    assert_eq!(events::missed_payload(), fa_plugin_sdk::json!({}));
    for schedule in [Schedule::Daily, Schedule::Weekly] {
        for n in [4, 7, 12, 26, 30, 100] {
            let p = events::milestone_payload(schedule, n);
            let keys: Vec<&String> = p.as_object().unwrap().keys().collect();
            assert_eq!(keys, ["plugin", "title"]);
            assert_clean("a milestone event", &p.to_string());
            assert!(
                p["title"].as_str().unwrap().starts_with("Habit streak: "),
                "{p}"
            );
        }
    }

    // The daily task, with and without a preferred time and a lapse.
    let settings = Settings {
        missed_after: 1,
        ..Settings::default()
    };
    for time in [None, Some("09:30")] {
        let plan = daily::plan(
            "2027-01-09T07:00:00-08:00",
            &settings,
            &habits(),
            &checkins(),
            "",
            time,
        );
        let task = plan.task.expect("a task");
        assert_eq!(task["title"], task["public_title"]);
        assert_eq!(task["data_class"], "sensitive");
        assert_clean("a task", &task.to_string().replace("sensitive", ""));
        assert!(plan.missed.is_some(), "a lapse of several days");
    }

    // The summary card, in every state, and the report.
    for today in ["2027-01-04", "2027-01-20"] {
        let day = crate::dates::day_of(today).unwrap();
        let card = summary::card(&habits(), &checkins(), day);
        assert_clean("the summary", &card.to_string());
        assert!(card.get("metrics").is_none());
        let report = summary::build_report("2027-01", &habits(), &checkins(), day).unwrap();
        assert_clean("the report", &report.to_string());
    }
}

#[test]
fn the_request_for_wording_names_no_custom_habit_and_no_measure() {
    let p = coach::prompt(
        Kind::Custom,
        coach::Voice::Gentle,
        coach::Audience::Adult,
        5,
        "days",
        true,
    );
    for d in ["zumba", "knee", "37", "6.5", "blood", "elevated"] {
        assert!(!p.to_lowercase().contains(d), "{d} in {p}");
    }
}
