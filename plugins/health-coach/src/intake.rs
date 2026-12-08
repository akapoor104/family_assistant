//! `intake`: text from the intake box.
//!
//! "walked 20 minutes", "slept 7 hours" and "drank 6 glasses" become a
//! confirm card for `log_checkin`; nothing is saved here (PLUGIN_SDK section
//! 7). Matching is by plain words and numbers, locally, with no AI. Only a
//! kind and an amount are taken from the text. A child is offered only what a
//! child's profile keeps: play, water and bedtime.

use fa_plugin_sdk::prelude::*;

use crate::model::{self, Kind, number};
use crate::who::Who;

const MINUTES: [&str; 4] = ["min", "mins", "minute", "minutes"];
const HOURS: [&str; 5] = ["h", "hr", "hrs", "hour", "hours"];
const GLASSES: [&str; 4] = ["glass", "glasses", "cup", "cups"];
const SESSIONS: [&str; 2] = ["session", "sessions"];

pub fn intake(cx: &Ctx, text: &str) -> Result<Value> {
    if cx.is_system() {
        return Ok(json!({ "claim": false }));
    }
    let settings = model::settings()?;
    let who = Who::new(cx, &settings, None);
    let lower = text.trim().to_lowercase();
    let Some(found) = parse(&lower, who.kid) else {
        return Ok(json!({ "claim": false }));
    };
    let (kind, amount) = match found {
        Parsed::Amount(kind, amount) => (kind, amount),
        Parsed::Ask(question) => return Ok(json!({ "ask": question })),
    };
    let known = model::habits()
        .map(|h| h.iter().any(|h| h.kind == kind))
        .unwrap_or(true);
    let mut lines = vec![
        json!({ "label": "Habit", "value": kind.label() }),
        json!({ "label": "Today", "value": format!("{} {}", number(amount), kind.unit()) }),
    ];
    if !known {
        lines.push(json!({ "label": "Note", "value": "This adds the habit too" }));
    }
    Ok(json!({
        "type": "confirm",
        "title": "Save this check-in?",
        "lines": lines,
        "action": "log_checkin",
        "payload": { "kind": kind.as_str(), "amount": amount, "source": "intake" },
        "confirm_label": "Save",
    }))
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Amount(Kind, f64),
    Ask(&'static str),
}

/// A kind and an amount from lowercase text, or a question, or nothing.
fn parse(lower: &str, kid: bool) -> Option<Parsed> {
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if kid {
        if has(&["bed on time", "bedtime on time", "went to bed on time"]) {
            return Some(Parsed::Amount(Kind::Bedtime, 1.0));
        }
        if has(&["played", "play outside", "playing"]) {
            return Some(
                minutes(lower).map_or(Parsed::Ask("How many minutes did you play?"), |m| {
                    Parsed::Amount(Kind::Play, m)
                }),
            );
        }
        if has(&["glass", "cup"]) && has(&["drank", "water", "drink"]) {
            return Some(
                number_before(lower, &GLASSES)
                    .map_or(Parsed::Ask("How many glasses of water?"), |n| {
                        Parsed::Amount(Kind::Water, n)
                    }),
            );
        }
        return None;
    }
    if has(&["slept", "sleep"]) {
        return Some(
            number_before(lower, &HOURS)
                .map_or(Parsed::Ask("How many hours did you sleep?"), |n| {
                    Parsed::Amount(Kind::Sleep, n)
                }),
        );
    }
    if has(&["glass", "cup"]) && has(&["drank", "water", "drink"]) {
        return Some(
            number_before(lower, &GLASSES).map_or(Parsed::Ask("How many glasses of water?"), |n| {
                Parsed::Amount(Kind::Water, n)
            }),
        );
    }
    if has(&["walk"]) {
        return Some(
            minutes(lower).map_or(Parsed::Ask("How many minutes did you walk?"), |m| {
                Parsed::Amount(Kind::Walking, m)
            }),
        );
    }
    if has(&["strength", "weights"]) {
        let n = number_before(lower, &SESSIONS).unwrap_or(1.0);
        return Some(Parsed::Amount(Kind::Strength, n));
    }
    None
}

/// Minutes from "20 minutes", "1 hour" or "1.5 hours".
fn minutes(lower: &str) -> Option<f64> {
    number_before(lower, &MINUTES).or_else(|| number_before(lower, &HOURS).map(|h| h * 60.0))
}

/// The first number followed by one of `units`, as in `20 minutes` or `20min`.
fn number_before(lower: &str, units: &[&str]) -> Option<f64> {
    let words: Vec<&str> = lower.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let w = w.trim_matches(|c: char| ",.;:!?()".contains(c));
        let digits: String = w
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let Ok(n) = digits.parse::<f64>() else {
            continue;
        };
        let attached = &w[digits.len()..];
        let unit = if attached.is_empty() {
            words
                .get(i + 1)
                .map_or("", |u| u.trim_matches(|c: char| ",.;:!?()".contains(c)))
        } else {
            attached
        };
        if units.contains(&unit) && n > 0.0 && n <= 1000.0 {
            return Some(n);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adults_say_it_in_plain_words() {
        assert_eq!(
            parse("walked 20 minutes", false),
            Some(Parsed::Amount(Kind::Walking, 20.0))
        );
        assert_eq!(
            parse("went for a walk for 1.5 hours", false),
            Some(Parsed::Amount(Kind::Walking, 90.0))
        );
        assert_eq!(
            parse("slept 7 hours", false),
            Some(Parsed::Amount(Kind::Sleep, 7.0))
        );
        assert_eq!(
            parse("slept 7.5h", false),
            Some(Parsed::Amount(Kind::Sleep, 7.5))
        );
        assert_eq!(
            parse("drank 6 glasses of water", false),
            Some(Parsed::Amount(Kind::Water, 6.0))
        );
        assert_eq!(
            parse("did strength training", false),
            Some(Parsed::Amount(Kind::Strength, 1.0))
        );
        assert_eq!(
            parse("walked", false),
            Some(Parsed::Ask("How many minutes did you walk?"))
        );
        assert_eq!(parse("buy milk", false), None);
    }

    #[test]
    fn a_child_is_offered_play_water_and_bedtime_only() {
        assert_eq!(
            parse("played 30 minutes", true),
            Some(Parsed::Amount(Kind::Play, 30.0))
        );
        assert_eq!(
            parse("went to bed on time", true),
            Some(Parsed::Amount(Kind::Bedtime, 1.0))
        );
        assert_eq!(
            parse("drank 3 glasses", true),
            Some(Parsed::Amount(Kind::Water, 3.0))
        );
        assert_eq!(parse("slept 9 hours", true), None);
        assert_eq!(parse("walked 20 minutes", true), None);
    }
}
