//! The summary card and the review report.
//!
//! What other people see (Home, Family, Summary-level sharing) is a status
//! and a few status words, never a habit, a number or a measure: the
//! manifest's only `safe_fields` entry is `status` (CLAUDE.md rule 6). The
//! report gives counts of check-ins and streaks and nothing about what they
//! were.

use fa_plugin_sdk::prelude::*;

use crate::daily::last_activity;
use crate::model::{self, Checkin, Habit, today_number};
use crate::stats;

/// The card, as a function of the habits and check-ins. `today` is a day
/// number.
pub fn card(habits: &[Habit], checkins: &[Checkin], today: i64) -> Value {
    let (status, headline) = match last_activity(habits, checkins) {
        None => (Status::None, "No habits yet"),
        Some(last) if today - last <= 1 => (Status::Ok, "On track"),
        Some(_) => (Status::Attention, "Needs a check-in"),
    };
    ui::summary(status, headline, vec![])
}

pub fn summary(cx: &Ctx) -> Result<Value> {
    Ok(card(
        &model::habits()?,
        &model::all_checkins()?,
        today_number(cx),
    ))
}

/// The first and last day of a review period: a month (`2027-03`), a
/// quarter (`2027-Q1`) or a year (`2027`).
fn range(period: &str) -> Option<(String, String)> {
    let year: u32 = period.get(0..4)?.parse().ok()?;
    let rest = period.get(4..)?;
    let (first, last) = if rest.is_empty() {
        (1, 12)
    } else if let Some(q) = rest.strip_prefix("-Q") {
        let q: u32 = q.parse().ok().filter(|q| (1..=4).contains(q))?;
        (q * 3 - 2, q * 3)
    } else {
        let m: u32 = rest
            .strip_prefix('-')?
            .parse()
            .ok()
            .filter(|m| (1..=12).contains(m))?;
        (m, m)
    };
    Some((
        format!("{year:04}-{first:02}-01"),
        format!("{year:04}-{last:02}-31"),
    ))
}

/// The report: how many check-ins, on how many days, and the longest streak
/// running now. Counts only.
pub fn build_report(
    period: &str,
    habits: &[Habit],
    checkins: &[Checkin],
    today: i64,
) -> Result<Value> {
    let (from, to) =
        range(period).ok_or_else(|| Error::invalid("period is not a month, quarter or year"))?;
    let inside: Vec<&Checkin> = checkins
        .iter()
        .filter(|c| c.amount > 0.0 && c.date >= from && c.date <= to)
        .collect();
    let days: std::collections::BTreeSet<&str> = inside.iter().map(|c| c.date.as_str()).collect();
    let best = habits
        .iter()
        .map(|h| {
            let met = stats::met_days(h, checkins);
            (stats::compute(h, &met, today).streak, h.schedule)
        })
        .max_by_key(|(n, _)| *n);

    let mut highlights = Vec::new();
    let mut numbers = vec![
        json!({ "label": "Check-ins", "value": inside.len().to_string() }),
        json!({ "label": "Days with a check-in", "value": days.len().to_string() }),
    ];
    if !inside.is_empty() {
        highlights.push(format!("{} check-ins were made", inside.len()));
    }
    if let Some((n, schedule)) = best.filter(|(n, _)| *n > 0) {
        let unit = match schedule {
            model::Schedule::Daily => "days",
            model::Schedule::Weekly => "weeks",
        };
        numbers.push(json!({ "label": "Longest streak now", "value": format!("{n} {unit}") }));
        if n >= 3 {
            highlights.push(format!("A streak of {n} {unit} is running"));
        }
    }
    let next_steps = if inside.is_empty() && !habits.is_empty() {
        vec!["Try one small check-in this week".to_owned()]
    } else {
        Vec::new()
    };
    Ok(json!({
        "period": period,
        "title": "Health habits",
        "highlights": highlights,
        "numbers": numbers,
        "next_steps": next_steps,
    }))
}

pub fn report(cx: &Ctx, period: &str) -> Result<Value> {
    build_report(
        period,
        &model::habits()?,
        &model::all_checkins()?,
        today_number(cx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::day_of;
    use crate::model::{Kind, Schedule};

    fn day(date: &str) -> i64 {
        day_of(date).unwrap()
    }

    fn habit(created: &str) -> Habit {
        Habit {
            id: "hb1".into(),
            kind: Kind::Custom,
            name: "Evening stretch".into(),
            target: 15.0,
            schedule: Schedule::Daily,
            per_week: 7,
            created: created.into(),
            milestone: 0,
            pending: None,
            wording: None,
            asked_day: String::new(),
        }
    }

    fn checkin(date: &str) -> Checkin {
        Checkin {
            habit: "hb1".into(),
            date: date.into(),
            amount: 15.0,
        }
    }

    #[test]
    fn periods() {
        assert_eq!(
            range("2027"),
            Some(("2027-01-01".into(), "2027-12-31".into()))
        );
        assert_eq!(
            range("2027-Q2"),
            Some(("2027-04-01".into(), "2027-06-31".into()))
        );
        assert_eq!(range("2027-13"), None);
        assert_eq!(range("soon"), None);
    }

    #[test]
    fn the_card_is_status_words_only() {
        let h = [habit("2026-12-01")];
        let c = [checkin("2027-01-03")];
        let ok = card(&h, &c, day("2027-01-04"));
        assert_eq!(ok["status"], "ok");
        assert_eq!(ok["headline"], "On track");
        assert!(ok.get("metrics").is_none());
        let late = card(&h, &c, day("2027-01-09"));
        assert_eq!(late["status"], "attention");
        assert_eq!(late["headline"], "Needs a check-in");
        let none = card(&[], &[], day("2027-01-04"));
        assert_eq!(none["headline"], "No habits yet");
    }

    #[test]
    fn the_report_has_counts_and_no_habit_detail() {
        let h = [habit("2026-12-01")];
        let c = [
            checkin("2027-01-01"),
            checkin("2027-01-02"),
            checkin("2027-01-03"),
            checkin("2026-12-31"),
        ];
        let r = build_report("2027-01", &h, &c, day("2027-01-03")).unwrap();
        assert_eq!(r["numbers"][0]["value"], "3");
        assert_eq!(r["numbers"][1]["value"], "3");
        assert_eq!(r["numbers"][2]["value"], "4 days");
        let text = r.to_string().to_lowercase();
        assert!(!text.contains("stretch") && !text.contains("15"));
        assert!(build_report("later", &h, &c, 0).is_err());
    }
}
