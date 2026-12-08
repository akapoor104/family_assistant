//! `intake`: free text from the intake box ("rotate the tires in March").
//!
//! The plugin claims text about cars (the manifest's intent keywords) when
//! the household has a vehicle, asks "Which car?" when there are several and
//! the text does not name one, and answers with a confirm card for the
//! `add_reminder` action. Nothing is saved here: the member confirms, and
//! then the action runs (PLUGIN_SDK section 7, rule 6). Dates come from
//! `ctx.today()` only. A follow-up answer arrives as `original\nanswer`
//! (DECISIONS 390); the title and date come from the first line.

use fa_plugin_sdk::prelude::*;

use crate::actions::MAX_TITLE_CHARS;
use crate::dates::{self, Date};
use crate::model;

/// Words that make the text ours. The manifest's `[[intents]]` keywords,
/// less the ones that are about readings rather than reminders.
const KEYWORDS: &[&str] = &[
    "tire",
    "oil change",
    "battery",
    "car",
    "vehicle",
    "registration",
];

const MONTHS: [(&str, u32); 12] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("may", 5),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
];

const LEADING: &[&str] = &[
    "please",
    "remind me to",
    "remember to",
    "i need to",
    "we need to",
    "need to",
    "don't forget to",
    "add",
];

pub fn intake(cx: &Ctx, text: &str) -> Result<Value> {
    if cx.is_system() || !is_ours(text) {
        return Ok(json!({ "claim": false }));
    }
    let vehicles = model::vehicles()?;
    if vehicles.is_empty() {
        return Ok(json!({ "claim": false }));
    }
    let named: Vec<&model::Vehicle> = vehicles
        .iter()
        .filter(|v| contains_phrase(text, &v.name))
        .collect();
    let vehicle = match (named.as_slice(), vehicles.as_slice()) {
        ([one], _) => *one,
        ([], [only]) => only,
        _ => {
            let options: Vec<&str> = vehicles.iter().take(8).map(|v| v.name.as_str()).collect();
            return Ok(json!({ "ask": "Which car?", "options": options }));
        }
    };
    let today = Date::parse(cx.today()).ok_or_else(|| Error::failed("today is malformed"))?;
    let first_line = text.lines().next().unwrap_or("");
    let (title, due) = split(first_line, today);
    if title.is_empty() {
        return Ok(json!({ "claim": false }));
    }
    let when = due.map_or_else(|| "no date".to_owned(), |d| label(d, today));
    let mut payload = json!({ "vehicle": vehicle.id, "title": title });
    if let Some(d) = due {
        payload["due"] = json!(d.text());
    }
    Ok(json!({
        "type": "confirm",
        "title": clip(&format!("Add \"{title}\" for {}, {when}?", vehicle.name), 120),
        "lines": [
            { "label": "Reminder", "value": clip(&title, 80) },
            { "label": "Car", "value": clip(&vehicle.name, 80) },
            { "label": "Due", "value": when },
        ],
        "action": "add_reminder",
        "payload": payload,
        "confirm_label": "Add",
    }))
}

/// The date as `3 March`, with the year when it is not this year.
fn label(date: Date, today: Date) -> String {
    if date.year == today.year {
        dates::label(date)
    } else {
        format!("{} {}", dates::label(date), date.year)
    }
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Lowercased words, punctuation dropped.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether the words of `phrase` appear in order in `text`.
fn contains_phrase(text: &str, phrase: &str) -> bool {
    let (t, p) = (words(text), words(phrase));
    !p.is_empty() && t.windows(p.len()).any(|w| w == p.as_slice())
}

fn is_ours(text: &str) -> bool {
    let w = words(text);
    // A plural counts ("tires").
    let plain = |w: &String| w.strip_suffix('s').unwrap_or(w).to_owned();
    let w: Vec<String> = w.iter().map(plain).collect();
    KEYWORDS.iter().any(|k| {
        let k: Vec<String> = words(k).iter().map(plain).collect();
        w.windows(k.len()).any(|win| win == k.as_slice())
    })
}

fn clean(token: &str) -> String {
    token
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

fn day_number(token: &str) -> Option<u32> {
    let t = clean(token);
    let digits = t
        .strip_suffix("st")
        .or_else(|| t.strip_suffix("nd"))
        .or_else(|| t.strip_suffix("rd"))
        .or_else(|| t.strip_suffix("th"))
        .unwrap_or(&t);
    digits.parse().ok().filter(|d| (1..=31).contains(d))
}

/// The title (the text without its date words) and the date, if any.
pub fn split(text: &str, today: Date) -> (String, Option<Date>) {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut drop = vec![false; tokens.len()];
    let mut due = None;
    for i in 0..tokens.len() {
        if due.is_some() {
            break;
        }
        let word = clean(tokens[i]);
        let found = if word == "tomorrow" {
            Some(today.add_days(1))
        } else if word == "today" {
            Some(today)
        } else if let Some(d) = Date::parse(tokens[i].trim_matches(|c: char| c == ',' || c == '.'))
        {
            Some(d)
        } else if let Some(&(_, month)) = MONTHS.iter().find(|(n, _)| *n == word) {
            let after = tokens.get(i + 1).and_then(|t| day_number(t));
            let before = (i > 0 && !drop[i - 1])
                .then(|| day_number(tokens[i - 1]))
                .flatten();
            let day = after.or(before);
            if after.is_some() {
                drop[i + 1] = true;
            } else if before.is_some() {
                drop[i - 1] = true;
            }
            Some(match day {
                Some(day) => on_or_after(today, month, day),
                None if month == today.month => today,
                None => on_or_after(today, month, 1),
            })
        } else {
            None
        };
        if let Some(d) = found {
            due = Some(d);
            drop[i] = true;
            let start = if i > 0 && drop[i - 1] { i - 1 } else { i };
            if start > 0
                && matches!(
                    clean(tokens[start - 1]).as_str(),
                    "in" | "on" | "by" | "before"
                )
            {
                drop[start - 1] = true;
            }
        }
    }
    let kept: Vec<&str> = tokens
        .iter()
        .zip(&drop)
        .filter(|(_, d)| !**d)
        .map(|(t, _)| *t)
        .collect();
    let mut title = kept.join(" ");
    title = title
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_owned();
    let lower = title.to_lowercase();
    for lead in LEADING {
        if let Some(rest) = lower.strip_prefix(lead)
            && rest.starts_with(' ')
        {
            title = title[lead.len()..].trim().to_owned();
            break;
        }
    }
    let mut chars = title.chars();
    let title = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
        None => String::new(),
    };
    (clip(&title, MAX_TITLE_CHARS), due)
}

/// The first `month`/`day` on or after `today` (a day that does not exist
/// in the month, 30 February, is left to the next year that has it).
fn on_or_after(today: Date, month: u32, day: u32) -> Date {
    for year in today.year..today.year + 5 {
        if let Some(d) = Date::parse(&format!("{year:04}-{month:02}-{day:02}"))
            && d >= today
        {
            return d;
        }
    }
    today
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> Date {
        Date::parse("2027-01-12").unwrap()
    }

    #[test]
    fn splits_a_month_off_the_title() {
        let (title, due) = split("rotate the tires in March", today());
        assert_eq!(title, "Rotate the tires");
        assert_eq!(due.unwrap().text(), "2027-03-01");
    }

    #[test]
    fn day_and_month_either_way_round() {
        assert_eq!(
            split("oil change on 3 March", today()).1.unwrap().text(),
            "2027-03-03"
        );
        assert_eq!(
            split("oil change March 3rd", today()).1.unwrap().text(),
            "2027-03-03"
        );
        assert_eq!(
            split("oil change on 5 January", today()).1.unwrap().text(),
            "2028-01-05"
        );
    }

    #[test]
    fn only_car_text_is_ours() {
        assert!(is_ours("Rotate the tires"));
        assert!(is_ours("book an oil change"));
        assert!(!is_ours("clean the dryer vent in March"));
        assert!(!is_ours("buy milk"));
    }

    #[test]
    fn vehicle_names_match_whole_words() {
        assert!(contains_phrase("tires on the Civic", "civic"));
        assert!(!contains_phrase("tires on the civics", "civic"));
    }
}
